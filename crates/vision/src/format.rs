//! The network file, version 2 of limetools' weights format (version 1 is
//! `matte::format`). Little-endian; written by `wasm/vision/convert.mjs`.
//!
//! ```text
//! 0   "LTNET002"
//! 8   u32 height, width, channels of the input (tensor 0)
//! 20  u32 op count N
//! 24  u32 weight count (fp16 values)
//! 28  u32 named output count X; 0: the last op's tensor is the one output
//! 32  u32 op[N][10]     kind, a, b, p0, p1, p2, p3, act, w, bias
//!     u32 output[X]     tensors, in the order the network gives them
//! ... fp16 weights, to the end of the file
//! ```
//!
//! Op `i` makes tensor `i + 1`, and reads only tensors `0..=i`, so a file
//! cannot name a tensor that is not there yet. `act` is 0 none, 1 ReLU, 2
//! ReLU6, 3 hard swish (`x * relu6(x + 3) / 6`), 4 GELU (the exact one), 5
//! hard sigmoid (`x / 6 + 0.5` held to 0..1), 6 the steeper one (`x / 5 +
//! 0.5`). Words an op does not use are zero.
//!
//! | kind | op | words |
//! |--:|---|---|
//! | 1 | convolution of `a` | p0 channels out, p1 kernel, p2 stride, p3 1 for "same" padding, 2 for `k / 2` zeros on every side; weights `[out][in][k][k]` at `w`, bias `[out]` at `bias` |
//! | 2 | depthwise convolution of `a` | p0 zero, p1 to p3 as above, a stride of 3 being 2 down and 1 across; weights `[channels][k][k]` |
//! | 3 | `a + b` | |
//! | 4 | `a * b`, `b` of `a`'s size or 1 x 1 | |
//! | 5 | mean of `a` over the picture | |
//! | 6 | logistic function of `a` | |
//! | 7 | bilinear resizing of `a`, half-pixel centres | p0 height, p1 width |
//! | 8 | channels of `a`, then of `b` | |
//! | 9 | PReLU of `a`: below zero, times a slope per channel | slopes `[channels]` at `w` |
//! | 10 | `a` with channels of zeros after its own | p0 channels out |
//! | 11 | the largest of each 2 x 2, stride 2; even sizes only | |
//! | 12 | transposed convolution of `a`, 2 x 2, stride 2 | p0 channels out; weights `[out][in][2][2]`, bias `[out]` |
//! | 13 | each value of `a` repeated `p0` times across and down | p0 2 to 8 |
//! | 14 | mean of each `p0` x `p1` (down, across), side by side; what is left over at the end is dropped | |
//! | 15 | the largest of each 2 x 2, stride 1, "same" | |
//!
//! "Same" padding is TensorFlow's: `ceil(size / stride)` out, and of an odd
//! padding the smaller half first.

use crate::Error;

/// A tensor's size.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Shape {
    pub h: usize,
    pub w: usize,
    pub c: usize,
}

/// What follows an op.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    None,
    Relu,
    Relu6,
    HardSwish,
    Gelu,
    HardSigmoid,
    SteepSigmoid,
}

/// Kernel, stride and the padding before the first row and column.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Window {
    pub k: usize,
    /// Across; down too, unless `down` says otherwise.
    pub stride: usize,
    pub down: usize,
    pub top: usize,
    pub left: usize,
}

/// One operator; it makes the tensor after those of the ops before it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Conv {
        a: usize,
        win: Window,
        act: Act,
        w: usize,
        bias: usize,
    },
    Depthwise {
        a: usize,
        win: Window,
        act: Act,
        w: usize,
        bias: usize,
    },
    Add {
        a: usize,
        b: usize,
        act: Act,
    },
    Mul {
        a: usize,
        b: usize,
        act: Act,
    },
    Mean {
        a: usize,
    },
    Sigmoid {
        a: usize,
    },
    Resize {
        a: usize,
    },
    Concat {
        a: usize,
        b: usize,
    },
    Prelu {
        a: usize,
        w: usize,
    },
    /// Channels of zeros after `a`'s own.
    Widen {
        a: usize,
    },
    MaxPool {
        a: usize,
    },
    /// Transposed convolution, 2 x 2 with stride 2.
    Double {
        a: usize,
        act: Act,
        w: usize,
        bias: usize,
    },
    /// Each value `by` times across and down.
    Repeat {
        a: usize,
        by: usize,
    },
    /// The mean of `h` x `w` values, windows side by side.
    Pool {
        a: usize,
        h: usize,
        w: usize,
    },
    /// The largest of a value and its neighbours right and below.
    Spread {
        a: usize,
    },
}

impl Op {
    /// The tensors the op reads.
    pub fn inputs(&self) -> ([usize; 2], usize) {
        match *self {
            Op::Conv { a, .. }
            | Op::Depthwise { a, .. }
            | Op::Mean { a }
            | Op::Sigmoid { a }
            | Op::Resize { a }
            | Op::Prelu { a, .. }
            | Op::Widen { a }
            | Op::MaxPool { a }
            | Op::Repeat { a, .. }
            | Op::Pool { a, .. }
            | Op::Spread { a }
            | Op::Double { a, .. } => ([a, 0], 1),
            Op::Add { a, b, .. } | Op::Mul { a, b, .. } | Op::Concat { a, b } => ([a, b], 2),
        }
    }
}

pub const MAGIC: &[u8; 8] = b"LTNET002";
pub const HEAD: usize = 32;
pub const OP_WORDS: usize = 10;
/// The most a file may ask for. The networks in use stay far below: the
/// press network has 101 ops, sides of 512 and 1152 channels, and does 2.1
/// thousand million multiply-adds.
pub const MAX_OPS: usize = 1024;
pub const MAX_SIDE: usize = 4096;
pub const MAX_CHANNELS: usize = 4096;
pub const MAX_WORK: u64 = 60_000_000_000;
pub const MAX_OUTPUTS: usize = 8;

/// A checked network. `shapes[i + 1]` is what `ops[i]` makes.
pub struct Net<'a> {
    pub ops: Vec<Op>,
    pub shapes: Vec<Shape>,
    /// The tensors the network gives, in order. Never empty.
    pub outputs: Vec<usize>,
    /// Multiply-adds of one run (at least one per value made).
    pub work: u64,
    weights: &'a [u8],
}

impl<'a> Net<'a> {
    /// Reads and checks a file. Nothing larger than the op table is
    /// allocated here, and that only once the file is known to hold it.
    pub fn parse(data: &'a [u8]) -> Result<Net<'a>, Error> {
        Net::sized(data, None)
    }

    /// The same network for a picture of another size, height then width.
    /// Weights are the file's; only shapes change, and all are checked anew.
    pub fn sized(data: &'a [u8], size: Option<(usize, usize)>) -> Result<Net<'a>, Error> {
        let bad = |what: &'static str| Error::BadModel(what);
        if data.len() < HEAD || &data[..8] != MAGIC {
            return Err(bad("not a limetools network (magic)"));
        }
        let word = |i: usize| -> usize {
            let at = 8 + 4 * i;
            u32::from_le_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]]) as usize
        };
        let (h, w) = size.unwrap_or((word(0), word(1)));
        let input = Shape { h, w, c: word(2) };
        let (n, count, named) = (word(3), word(4), word(5));
        if n == 0 || n > MAX_OPS {
            return Err(bad("op count"));
        }
        // n is small now; the weights' length is checked in 64 bits.
        if named > MAX_OUTPUTS {
            return Err(bad("output count"));
        }
        let weights_at = HEAD + (n * OP_WORDS + named) * 4;
        if data.len() as u64 != weights_at as u64 + 2 * count as u64 {
            return Err(bad("file length"));
        }
        let weights = &data[weights_at..];
        // Exponent bits all ones: infinity or not a number.
        // Looked at once, when the file is first read.
        if size.is_none() && weights.chunks_exact(2).any(|b| b[1] & 0x7c == 0x7c) {
            return Err(bad("a weight is not a number"));
        }
        let fits = |s: Shape| {
            (1..=MAX_SIDE).contains(&s.h)
                && (1..=MAX_SIDE).contains(&s.w)
                && (1..=MAX_CHANNELS).contains(&s.c)
        };
        if !fits(input) {
            return Err(bad("input size"));
        }
        let mut shapes = Vec::with_capacity(n + 1);
        shapes.push(input);
        let mut ops = Vec::with_capacity(n);
        let mut work = 0u64;
        for i in 0..n {
            let v = |k: usize| word(6 + i * OP_WORDS + k);
            let (kind, a, b) = (v(0), v(1), v(2));
            if a > i || b > i {
                return Err(bad("an op reads a tensor not made before it"));
            }
            let (sa, sb) = (shapes[a], shapes[b]);
            let act = match v(7) {
                0 => Act::None,
                1 => Act::Relu,
                2 => Act::Relu6,
                3 => Act::HardSwish,
                4 => Act::Gelu,
                5 => Act::HardSigmoid,
                6 => Act::SteepSigmoid,
                _ => return Err(bad("activation")),
            };
            // Every word the op has no use for must be zero.
            let unused = |ks: &[usize]| ks.iter().all(|&k| v(k) == 0);
            let window = || -> Result<(Window, usize, usize), Error> {
                let (k, steps, pad) = (v(4), v(5), v(6));
                let uneven = steps == 3 && kind == 2;
                if !matches!(k, 1 | 2 | 3 | 5) || !(matches!(steps, 1 | 2) || uneven) || pad > 2 {
                    return Err(bad("kernel, stride or padding"));
                }
                let (down, across) = if uneven { (2, 1) } else { (steps, steps) };
                let side = |n: usize, stride: usize| -> Option<(usize, usize)> {
                    match pad {
                        1 => {
                            let out = n.div_ceil(stride);
                            Some((out, ((out - 1) * stride + k).saturating_sub(n) / 2))
                        }
                        2 => Some(((n + k / 2 * 2).checked_sub(k)? / stride + 1, k / 2)),
                        _ => Some((n.checked_sub(k)? / stride + 1, 0)),
                    }
                };
                let small = bad("a picture smaller than its kernel");
                let (h, top) = side(sa.h, down).ok_or(small)?;
                let (w, left) = side(sa.w, across).ok_or(small)?;
                let win = Window {
                    k,
                    stride: across,
                    down,
                    top,
                    left,
                };
                Ok((win, h, w))
            };
            // `len` values from `at`, all inside the file.
            let inside = |at: usize, len: u64| at as u64 + len <= count as u64;
            let (op, shape, macs) = match kind {
                1 | 2 => {
                    let (win, h, w) = window()?;
                    let c = if kind == 1 { v(3) } else { sa.c };
                    let out = Shape { h, w, c };
                    if !unused(&[2]) || (kind == 2 && !unused(&[3])) || !fits(out) {
                        return Err(bad("convolution"));
                    }
                    let (at, bias) = (v(8), v(9));
                    let per = if kind == 1 { sa.c } else { 1 } as u64 * (win.k * win.k) as u64;
                    if !inside(at, per * c as u64) || !inside(bias, c as u64) {
                        return Err(bad("weights out of range"));
                    }
                    let macs = per * (h * w) as u64 * c as u64;
                    let op = if kind == 1 {
                        Op::Conv {
                            a,
                            win,
                            act,
                            w: at,
                            bias,
                        }
                    } else {
                        Op::Depthwise {
                            a,
                            win,
                            act,
                            w: at,
                            bias,
                        }
                    };
                    (op, out, macs)
                }
                3 | 4 => {
                    let whole = sa == sb;
                    let broadcast = kind == 4 && sb.h == 1 && sb.w == 1 && sb.c == sa.c;
                    if !unused(&[3, 4, 5, 6, 8, 9]) || !(whole || broadcast) {
                        return Err(bad("sizes of a sum or product"));
                    }
                    let op = if kind == 3 {
                        Op::Add { a, b, act }
                    } else {
                        Op::Mul { a, b, act }
                    };
                    (op, sa, 0)
                }
                5 if unused(&[2, 3, 4, 5, 6, 7, 8, 9]) => (
                    Op::Mean { a },
                    Shape {
                        h: 1,
                        w: 1,
                        c: sa.c,
                    },
                    0,
                ),
                6 if unused(&[2, 3, 4, 5, 6, 7, 8, 9]) => (Op::Sigmoid { a }, sa, 0),
                7 if unused(&[2, 5, 6, 7, 8, 9]) => {
                    let s = Shape {
                        h: v(3),
                        w: v(4),
                        c: sa.c,
                    };
                    (Op::Resize { a }, s, 0)
                }
                8 if unused(&[3, 4, 5, 6, 7, 8, 9]) && (sa.h, sa.w) == (sb.h, sb.w) => {
                    let s = Shape {
                        c: sa.c + sb.c,
                        ..sa
                    };
                    (Op::Concat { a, b }, s, 0)
                }
                9 if unused(&[2, 3, 4, 5, 6, 7, 9]) => {
                    if !inside(v(8), sa.c as u64) {
                        return Err(bad("weights out of range"));
                    }
                    (Op::Prelu { a, w: v(8) }, sa, 0)
                }
                10 if unused(&[2, 4, 5, 6, 7, 8, 9]) && v(3) >= sa.c => {
                    (Op::Widen { a }, Shape { c: v(3), ..sa }, 0)
                }
                11 if unused(&[2, 3, 4, 5, 6, 7, 8, 9]) && sa.h % 2 == 0 && sa.w % 2 == 0 => {
                    let s = Shape {
                        h: sa.h / 2,
                        w: sa.w / 2,
                        c: sa.c,
                    };
                    (Op::MaxPool { a }, s, 0)
                }
                12 if unused(&[2, 4, 5, 6]) => {
                    let s = Shape {
                        h: sa.h * 2,
                        w: sa.w * 2,
                        c: v(3),
                    };
                    // Before the weights' extent is worked out from them.
                    if !fits(s) {
                        return Err(bad("tensor size"));
                    }
                    let (w, bias) = (v(8), v(9));
                    if !inside(w, 4 * sa.c as u64 * s.c as u64) || !inside(bias, s.c as u64) {
                        return Err(bad("weights out of range"));
                    }
                    let macs = (s.h * s.w) as u64 * sa.c as u64 * s.c as u64;
                    (Op::Double { a, act, w, bias }, s, macs)
                }
                13 if unused(&[2, 4, 5, 6, 7, 8, 9]) && (2..=8).contains(&v(3)) => {
                    let s = Shape {
                        h: sa.h * v(3),
                        w: sa.w * v(3),
                        c: sa.c,
                    };
                    (Op::Repeat { a, by: v(3) }, s, 0)
                }
                14 if unused(&[2, 5, 6, 7, 8, 9])
                    && (1..=sa.h.min(8)).contains(&v(3))
                    && (1..=sa.w.min(8)).contains(&v(4)) =>
                {
                    let (h, w) = (v(3), v(4));
                    let s = Shape {
                        h: sa.h / h,
                        w: sa.w / w,
                        c: sa.c,
                    };
                    (Op::Pool { a, h, w }, s, 0)
                }
                15 if unused(&[2, 3, 4, 5, 6, 7, 8, 9]) => (Op::Spread { a }, sa, 0),
                _ => return Err(bad("unknown op, or a word it does not use")),
            };
            if !fits(shape) {
                return Err(bad("tensor size"));
            }
            // A tensor has at most 2^34 values and a kernel 4096 * 25 taps,
            // so neither this sum nor a product above can pass 64 bits.
            work += macs.max((shape.h * shape.w) as u64 * shape.c as u64);
            if work > MAX_WORK {
                return Err(bad("more work than any network here needs"));
            }
            ops.push(op);
            shapes.push(shape);
        }
        let mut outputs = Vec::with_capacity(named.max(1));
        for i in 0..named {
            let t = word(6 + n * OP_WORDS + i);
            if t == 0 || t > n || outputs.contains(&t) {
                return Err(bad("output"));
            }
            outputs.push(t);
        }
        if named == 0 {
            outputs.push(n);
        }
        Ok(Net {
            ops,
            shapes,
            outputs,
            work,
            weights,
        })
    }

    /// The size of the network's output number `k`.
    pub fn output(&self, k: usize) -> Shape {
        self.shapes[self.outputs[k]]
    }

    /// `out.len()` weights from `at`, as float32.
    pub fn weights_into(&self, at: usize, out: &mut [f32]) {
        let bytes = &self.weights[2 * at..2 * (at + out.len())];
        for (o, b) in out.iter_mut().zip(bytes.chunks_exact(2)) {
            *o = matte::f16::to_f32(u16::from_le_bytes([b[0], b[1]]));
        }
    }
}
