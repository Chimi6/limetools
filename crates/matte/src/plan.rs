//! Turns the graph into steps for one input size: tensor shapes, which
//! concatenations need no copy (a convolution reads both halves in place),
//! the zero border each tensor needs for the convolutions that read it,
//! and where every tensor lives in one arena of memory, reusing space as
//! soon as a tensor's last reader has run.

use crate::format::{Model, Op};
use crate::kernels::{ConvMethod, conv_method};

/// Where a tensor lives: `h` rows of `w` pixels of `c` floats (NHWC), with
/// a border of `pad` zero pixels on every side, starting at `off` floats
/// into the arena.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct View {
    pub off: usize,
    pub h: usize,
    pub w: usize,
    pub c: usize,
    pub pad: usize,
}

impl View {
    /// Floats from one row to the next.
    #[inline(always)]
    pub fn row(&self) -> usize {
        (self.w + 2 * self.pad) * self.c
    }
    /// Index of channel 0 of pixel (y, x); y and x may reach `pad` outside.
    #[inline(always)]
    pub fn at(&self, y: isize, x: isize) -> usize {
        let yy = (y + self.pad as isize) as usize;
        let xx = (x + self.pad as isize) as usize;
        self.off + (yy * (self.w + 2 * self.pad) + xx) * self.c
    }
    /// Floats the view spans, border included.
    pub fn len(&self) -> usize {
        (self.h + 2 * self.pad) * self.row()
    }
    /// Whether the view holds no pixels.
    pub fn is_empty(&self) -> bool {
        self.h == 0 || self.w == 0
    }
}

/// One thing to run.
#[derive(Clone, Debug)]
pub enum Step {
    Conv {
        op: usize,
        srcs: [View; 2],
        nsrc: usize,
        out: View,
        method: ConvMethod,
    },
    MaxPool {
        src: View,
        out: View,
    },
    Resize {
        src: View,
        out: View,
    },
    Add {
        a: View,
        b: View,
        out: View,
    },
    Sigmoid {
        src: View,
        out: View,
    },
    Relu {
        src: View,
        out: View,
    },
    Concat {
        a: View,
        b: View,
        out: View,
    },
}

/// The steps and the memory for one input size.
pub struct Plan {
    pub size: (usize, usize),
    pub steps: Vec<Step>,
    /// The op each step runs (for progress).
    pub step_op: Vec<usize>,
    pub input: View,
    pub output: View,
    /// Floats for the tensors.
    pub tensors_len: usize,
    /// Floats for packed weights (shared by all threads), after the tensors.
    pub packed_off: usize,
    pub packed_len: usize,
    /// Floats of scratch per thread, after the packed weights.
    pub scratch_off: usize,
    pub scratch_len: usize,
    /// Floats in all, for `threads` threads.
    pub total_len: usize,
    pub shapes: Vec<(usize, usize)>,
}

fn round_up(v: usize, m: usize) -> usize {
    v.div_ceil(m) * m
}

impl Plan {
    pub fn new(
        model: &Model,
        h: usize,
        w: usize,
        threads: usize,
        winograd: usize,
    ) -> Result<Plan, crate::Error> {
        let n = model.channels.len();
        let ops = &model.ops;
        // Shapes.
        let mut shapes = vec![(0usize, 0usize); n];
        shapes[0] = (h, w);
        for op in ops {
            let s = match *op {
                Op::Conv {
                    input,
                    k,
                    stride,
                    dilation,
                    pad,
                    ..
                } => {
                    let (ih, iw) = shapes[input];
                    let span = dilation * (k - 1) + 1;
                    if ih + 2 * pad < span || iw + 2 * pad < span {
                        return Err(crate::Error::TooSmall);
                    }
                    (
                        (ih + 2 * pad - span) / stride + 1,
                        (iw + 2 * pad - span) / stride + 1,
                    )
                }
                Op::MaxPool { input, .. } => {
                    let (ih, iw) = shapes[input];
                    (ih / 2, iw / 2)
                }
                Op::Resize { like, .. } => shapes[like],
                Op::Add { a, b, .. } => {
                    if shapes[a] != shapes[b] {
                        return Err(crate::Error::TooSmall);
                    }
                    shapes[a]
                }
                Op::Concat { a, b, .. } => {
                    if shapes[a] != shapes[b] {
                        return Err(crate::Error::TooSmall);
                    }
                    shapes[a]
                }
                Op::Sigmoid { input, .. } | Op::Relu { input, .. } => shapes[input],
            };
            if s.0 == 0 || s.1 == 0 {
                return Err(crate::Error::TooSmall);
            }
            shapes[op.out()] = s;
        }

        // Readers of each tensor.
        let mut readers: Vec<Vec<usize>> = vec![Vec::new(); n];
        for (i, op) in ops.iter().enumerate() {
            let (ins, k) = op.inputs();
            for &t in &ins[..k] {
                readers[t].push(i);
            }
        }
        // A concatenation read only by convolutions is never made: they
        // read its two halves where they are.
        let mut virtual_concat = vec![false; n];
        for op in ops {
            if let Op::Concat { out, .. } = *op {
                let only_convs = !readers[out].is_empty()
                    && readers[out]
                        .iter()
                        .all(|&r| matches!(ops[r], Op::Conv { input, .. } if input == out));
                virtual_concat[out] = only_convs && out != model.output;
            }
        }
        let parts = |t: usize| -> ([usize; 2], usize) {
            match ops.iter().find(|op| op.out() == t) {
                Some(&Op::Concat { a, b, .. }) if virtual_concat[t] => ([a, b], 2),
                _ => ([t, 0], 1),
            }
        };

        // Methods and borders.
        let mut pad = vec![0usize; n];
        let mut methods = vec![ConvMethod::Gemm; ops.len()];
        for (i, op) in ops.iter().enumerate() {
            if let Op::Conv {
                input,
                out,
                cin,
                cout,
                k,
                stride,
                dilation,
                pad: p,
                ..
            } = *op
            {
                let mut m = conv_method(cin, cout, k, stride, dilation, winograd);
                let (srcs, sk) = parts(input);
                if matches!(m, ConvMethod::Winograd(_))
                    && srcs[..sk].iter().any(|&s| model.channels[s] % 4 != 0)
                {
                    // Its input transform reads four channels at a time per source.
                    m = ConvMethod::Gemm;
                }
                methods[i] = m;
                let (oh, ow) = shapes[out];
                let (ih, iw) = shapes[input];
                // Reads reach `p` before the start and, at the far end,
                // the last output's window.
                let mut need = p;
                let far_h = (oh - 1) * stride + dilation * (k - 1);
                let far_w = (ow - 1) * stride + dilation * (k - 1);
                need = need.max((far_h + 1).saturating_sub(ih + p));
                need = need.max((far_w + 1).saturating_sub(iw + p));
                if let ConvMethod::Winograd(tile) = m {
                    // Whole tiles: the last one reads past the end.
                    let th = round_up(oh, tile);
                    let tw = round_up(ow, tile);
                    need = need.max((th + 2).saturating_sub(ih + p));
                    need = need.max((tw + 2).saturating_sub(iw + p));
                }
                for &s in &srcs[..sk] {
                    pad[s] = pad[s].max(need);
                }
            }
        }

        // Lifetimes over op indices; the input is made "before" op 0.
        let mut first = vec![usize::MAX; n];
        let mut last = vec![0usize; n];
        first[0] = 0;
        for (i, op) in ops.iter().enumerate() {
            let o = op.out();
            if !virtual_concat[o] {
                first[o] = i;
                last[o] = last[o].max(i);
            }
            let (ins, k) = op.inputs();
            for &t in &ins[..k] {
                let (srcs, sk) = parts(t);
                for &s in &srcs[..sk] {
                    last[s] = last[s].max(i);
                }
            }
        }
        last[model.output] = ops.len();

        // Sizes in u64 until the total is known to fit: usize is 32 bits in
        // WebAssembly, and an input too large must fail cleanly. After the
        // check, every offset and index below the total fits in usize.
        let limit = (usize::MAX as u64) / 8;
        let size_of = |t: usize| -> u64 {
            let (th, tw) = shapes[t];
            let p = pad[t] as u64;
            ((th as u64 + 2 * p) * (tw as u64 + 2 * p) * model.channels[t] as u64).div_ceil(16) * 16
        };
        if (0..n).any(|t| size_of(t) > limit) {
            return Err(crate::Error::OutOfMemory);
        }

        // Place tensors: largest first, each at the lowest offset clear of
        // every placed tensor whose lifetime overlaps.
        let mut order: Vec<usize> = (0..n)
            .filter(|&t| first[t] != usize::MAX && !virtual_concat[t])
            .collect();
        order.sort_by_key(|&t| (core::cmp::Reverse(size_of(t)), t));
        let mut offset64 = vec![0u64; n];
        let mut placed: Vec<usize> = Vec::new();
        let mut tensors_len64 = 0u64;
        for &t in &order {
            let len = size_of(t);
            let mut taken: Vec<(u64, u64)> = placed
                .iter()
                .filter(|&&u| first[u] <= last[t] && first[t] <= last[u])
                .map(|&u| (offset64[u], offset64[u] + size_of(u)))
                .collect();
            taken.sort_unstable();
            let mut at = 0;
            for (s, e) in taken {
                if at + len <= s {
                    break;
                }
                at = at.max(e);
            }
            offset64[t] = at;
            tensors_len64 = tensors_len64.max(at + len);
            placed.push(t);
            if tensors_len64 > limit {
                return Err(crate::Error::OutOfMemory);
            }
        }
        // Packed weights and per-thread scratch, also in u64.
        let mut extra = 0u64;
        for op in ops {
            if let Op::Conv { cin, cout, k, .. } = *op {
                let (cin, coutp, taps) =
                    (cin as u64, round_up(cout, 8) as u64, (k * k).max(36) as u64);
                extra = extra.max(
                    coutp + taps * cin * coutp + taps * 128 * (cin + coutp) * threads as u64 + 64,
                );
            }
        }
        if tensors_len64 + extra > limit {
            return Err(crate::Error::OutOfMemory);
        }
        let offset: Vec<usize> = offset64.iter().map(|&o| o as usize).collect();
        let tensors_len = tensors_len64 as usize;
        let view = |t: usize| View {
            off: offset[t],
            h: shapes[t].0,
            w: shapes[t].1,
            c: model.channels[t],
            pad: pad[t],
        };

        // Steps, and the packed-weight and scratch sizes they need.
        let mut steps = Vec::new();
        let mut step_op = Vec::new();
        let mut packed_len = 0;
        let mut scratch_len = 0;
        for (i, op) in ops.iter().enumerate() {
            let step = match *op {
                Op::Conv {
                    input,
                    out,
                    cin,
                    cout,
                    k,
                    ..
                } => {
                    let (srcs, sk) = parts(input);
                    let mut v = [View::default(); 2];
                    for j in 0..sk {
                        v[j] = view(srcs[j]);
                    }
                    let m = methods[i];
                    let (p, s) = crate::kernels::conv_memory(m, cin, cout, k, threads);
                    packed_len = packed_len.max(p);
                    scratch_len = scratch_len.max(s);
                    Step::Conv {
                        op: i,
                        srcs: v,
                        nsrc: sk,
                        out: view(out),
                        method: m,
                    }
                }
                Op::MaxPool { out, input } => Step::MaxPool {
                    src: view(input),
                    out: view(out),
                },
                Op::Resize { out, input, .. } => Step::Resize {
                    src: view(input),
                    out: view(out),
                },
                Op::Add { out, a, b } => Step::Add {
                    a: view(a),
                    b: view(b),
                    out: view(out),
                },
                Op::Sigmoid { out, input } => Step::Sigmoid {
                    src: view(input),
                    out: view(out),
                },
                Op::Relu { out, input } => Step::Relu {
                    src: view(input),
                    out: view(out),
                },
                Op::Concat { out, a, b } => {
                    if virtual_concat[out] {
                        continue;
                    }
                    Step::Concat {
                        a: view(a),
                        b: view(b),
                        out: view(out),
                    }
                }
            };
            steps.push(step);
            step_op.push(i);
        }
        let packed_off = round_up(tensors_len, 16);
        let scratch_off = round_up(packed_off + packed_len, 16);
        let scratch_len = round_up(scratch_len, 16);
        let total_len = scratch_off + scratch_len * threads;
        Ok(Plan {
            size: (h, w),
            steps,
            step_op,
            input: view(0),
            output: view(model.output),
            tensors_len,
            packed_off,
            packed_len,
            scratch_off,
            scratch_len,
            total_len,
            shapes,
        })
    }
}
