//! The weights format: a graph of a few operators and its fp16 weights, in
//! one little-endian file written by `wasm/matte/convert.mjs`.
//!
//! ```text
//! 0   "LTMATTE1"
//! 8   u32 W: the number of u32 words that follow, up to the tensor and op tables' end
//! 12  u32 version (1), train size, tensor count T, op count N, input tensor, output tensor
//!     f32 mean[3], f32 std[3]            input normalisation, on 0..255 values
//!     u32 weights offset, weights length (bytes)
//!     u32 channels[T]                    tensor 0 is the input (3 channels)
//!     u32 op[N][16]                      kind, out, in0, in1, then per kind (below)
//! ... fp16 weights at the offset (a multiple of 64)
//! ```
//!
//! Op words: `conv` (1) `cin cout k stride dilation pad relu w b`, where `w`
//! is the first fp16 of the weights `[cout][cin][k][k]` and `b` of the bias
//! `[cout]` (all ones for none); `maxpool` (2) 2x2 with stride 2; `resize`
//! (3) bilinear with half-pixel centres to the size of tensor `in1`; `add`
//! (4); `sigmoid` (5); `concat` (6) along channels, `in0` first; `relu` (7).
//! Every op's inputs are tensors made by earlier ops (or the input), and each
//! tensor is made once, so the op list is the order to run them in.
//!
//! Nothing here is specific to a backend: weights stay in ONNX's layout and
//! each backend packs them its own way (the CPU kernels per layer, as they
//! run; a GPU backend would upload them once).

use crate::Error;

/// One operator of the graph. Tensor ids index [`Model::channels`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    /// A convolution, with ReLU fused when `relu`. Weights are fp16 at
    /// `w` (index in fp16 units) in `[cout][cin][k][k]` order; bias at `b`.
    Conv {
        out: usize,
        input: usize,
        cin: usize,
        cout: usize,
        k: usize,
        stride: usize,
        dilation: usize,
        pad: usize,
        relu: bool,
        w: usize,
        b: Option<usize>,
    },
    /// 2x2 max-pooling, stride 2, rounding the size down.
    MaxPool { out: usize, input: usize },
    /// Bilinear resizing (half-pixel centres, edges clamped) to the height
    /// and width of tensor `like`.
    Resize {
        out: usize,
        input: usize,
        like: usize,
    },
    /// Element-wise sum of two tensors of one shape.
    Add { out: usize, a: usize, b: usize },
    /// Element-wise logistic function.
    Sigmoid { out: usize, input: usize },
    /// `a`'s channels then `b`'s, of tensors of one height and width.
    Concat { out: usize, a: usize, b: usize },
    /// Element-wise max(x, 0).
    Relu { out: usize, input: usize },
}

impl Op {
    /// The tensor the op makes.
    pub fn out(&self) -> usize {
        match *self {
            Op::Conv { out, .. }
            | Op::MaxPool { out, .. }
            | Op::Resize { out, .. }
            | Op::Add { out, .. }
            | Op::Sigmoid { out, .. }
            | Op::Concat { out, .. }
            | Op::Relu { out, .. } => out,
        }
    }

    /// The tensors the op reads (a resize's `like` is read for its size only).
    pub fn inputs(&self) -> ([usize; 2], usize) {
        match *self {
            Op::Conv { input, .. }
            | Op::MaxPool { input, .. }
            | Op::Resize { input, .. }
            | Op::Sigmoid { input, .. }
            | Op::Relu { input, .. } => ([input, 0], 1),
            Op::Add { a, b, .. } | Op::Concat { a, b, .. } => ([a, b], 2),
        }
    }
}

/// A parsed model. It owns the file's bytes and reads weights in place.
pub struct Model {
    data: Vec<u8>,
    /// The input size the model was trained (and exported) at.
    pub train_size: usize,
    /// Per-channel normalisation of 0..255 input values: `(v - mean) / std`.
    pub mean: [f32; 3],
    /// See `mean`.
    pub std: [f32; 3],
    /// Channels of each tensor; tensor 0 is the input.
    pub channels: Vec<usize>,
    /// The ops, in the order they run.
    pub ops: Vec<Op>,
    /// The tensor that is the model's output (one channel).
    pub output: usize,
    weights_offset: usize,
    weights_len: usize,
}

const MAGIC: &[u8; 8] = b"LTMATTE1";
const OP_WORDS: usize = 16;
const NO_BIAS: u32 = u32::MAX;

impl Model {
    /// Parses and checks a model file. Every index is checked here, so the
    /// kernels can trust the graph.
    pub fn parse(data: Vec<u8>) -> Result<Model, Error> {
        let bad = |what: &'static str| Error::BadModel(what);
        if data.len() < 12 || &data[..8] != MAGIC {
            return Err(bad("not a matte model (magic)"));
        }
        let word = |i: usize| -> Result<u32, Error> {
            let at = 12 + 4 * i;
            data.get(at..at + 4)
                .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
                .ok_or(bad("truncated header"))
        };
        let words = u32::from_le_bytes([data[8], data[9], data[10], data[11]]) as usize;
        if 12 + 4 * words > data.len() {
            return Err(bad("truncated header"));
        }
        if word(0)? != 1 {
            return Err(bad("unsupported format version"));
        }
        let train_size = word(1)? as usize;
        if !(1..=1 << 14).contains(&train_size) {
            return Err(bad("train size"));
        }
        let n_tensors = word(2)? as usize;
        let n_ops = word(3)? as usize;
        let input = word(4)? as usize;
        let output = word(5)? as usize;
        let f = |i| word(i).map(f32::from_bits);
        let mean = [f(6)?, f(7)?, f(8)?];
        let std = [f(9)?, f(10)?, f(11)?];
        let weights_offset = word(12)? as usize;
        let weights_len = word(13)? as usize;
        let table = 14;
        if words != table + n_tensors + n_ops * OP_WORDS {
            return Err(bad("header size does not match its tables"));
        }
        if input != 0 || n_tensors == 0 || output >= n_tensors {
            return Err(bad("input or output tensor"));
        }
        if weights_offset % 64 != 0
            || weights_len % 2 != 0
            || weights_offset < 12 + 4 * words
            || weights_offset.checked_add(weights_len) != Some(data.len())
        {
            return Err(bad("weights section"));
        }
        if std.iter().any(|s| !s.is_normal()) || mean.iter().any(|m| !m.is_finite()) {
            return Err(bad("normalisation"));
        }
        let channels = (0..n_tensors)
            .map(|i| word(table + i).map(|c| c as usize))
            .collect::<Result<Vec<_>, _>>()?;
        if channels[0] != 3 || channels.iter().any(|&c| c == 0 || c > 1 << 16) {
            return Err(bad("tensor channels"));
        }
        let n_weights = weights_len / 2;
        let mut defined = vec![false; n_tensors];
        defined[0] = true;
        let mut ops = Vec::with_capacity(n_ops);
        for k in 0..n_ops {
            let base = table + n_tensors + k * OP_WORDS;
            let w = |i: usize| word(base + i).map(|v| v as usize);
            let (kind, out, in0, in1) = (w(0)?, w(1)?, w(2)?, w(3)?);
            let tensor = |t: usize| -> Result<usize, Error> {
                if t < n_tensors && defined[t] {
                    Ok(t)
                } else {
                    Err(bad("an op reads a tensor not made before it"))
                }
            };
            if out >= n_tensors || defined[out] {
                return Err(bad("an op's output is not a new tensor"));
            }
            let op = match kind {
                1 => {
                    let (cin, cout, kk, stride, dilation, pad, relu) =
                        (w(4)?, w(5)?, w(6)?, w(7)?, w(8)?, w(9)?, w(10)?);
                    let wo = w(11)?;
                    let bo = word(base + 12)?;
                    let input = tensor(in0)?;
                    if channels[input] != cin || channels[out] != cout {
                        return Err(bad("convolution channels"));
                    }
                    if !(1..=7).contains(&kk)
                        || !(1..=4).contains(&stride)
                        || !(1..=64).contains(&dilation)
                        || pad > 64
                        || relu > 1
                    {
                        return Err(bad("convolution parameters"));
                    }
                    let count = cout.checked_mul(cin).and_then(|n| n.checked_mul(kk * kk));
                    if count
                        .and_then(|c| wo.checked_add(c))
                        .is_none_or(|end| end > n_weights)
                    {
                        return Err(bad("convolution weights out of range"));
                    }
                    let b = if bo == NO_BIAS {
                        None
                    } else {
                        let bo = bo as usize;
                        if bo.checked_add(cout).is_none_or(|end| end > n_weights) {
                            return Err(bad("convolution bias out of range"));
                        }
                        Some(bo)
                    };
                    Op::Conv {
                        out,
                        input,
                        cin,
                        cout,
                        k: kk,
                        stride,
                        dilation,
                        pad,
                        relu: relu == 1,
                        w: wo,
                        b,
                    }
                }
                2 => Op::MaxPool {
                    out,
                    input: tensor(in0)?,
                },
                3 => Op::Resize {
                    out,
                    input: tensor(in0)?,
                    like: tensor(in1)?,
                },
                4 => Op::Add {
                    out,
                    a: tensor(in0)?,
                    b: tensor(in1)?,
                },
                5 => Op::Sigmoid {
                    out,
                    input: tensor(in0)?,
                },
                6 => Op::Concat {
                    out,
                    a: tensor(in0)?,
                    b: tensor(in1)?,
                },
                7 => Op::Relu {
                    out,
                    input: tensor(in0)?,
                },
                _ => return Err(bad("unknown op")),
            };
            let ok = match op {
                Op::Conv { .. } => true,
                Op::MaxPool { input, .. }
                | Op::Resize { input, .. }
                | Op::Sigmoid { input, .. }
                | Op::Relu { input, .. } => channels[input] == channels[out],
                Op::Add { a, b, .. } => {
                    channels[a] == channels[out] && channels[b] == channels[out]
                }
                Op::Concat { a, b, .. } => channels[a] + channels[b] == channels[out],
            };
            if !ok {
                return Err(bad("op channels"));
            }
            defined[out] = true;
            ops.push(op);
        }
        if !defined[output] || channels[output] != 1 {
            return Err(bad("the output must be one channel made by an op"));
        }
        Ok(Model {
            data,
            train_size,
            mean,
            std,
            channels,
            ops,
            output,
            weights_offset,
            weights_len,
        })
    }

    /// `count` fp16 weights from index `at`, as float32, into `out`.
    pub fn weights_into(&self, at: usize, out: &mut [f32]) {
        let start = self.weights_offset + 2 * at;
        let bytes = &self.data[start..start + 2 * out.len()];
        for (o, b) in out.iter_mut().zip(bytes.chunks_exact(2)) {
            *o = crate::f16::to_f32(u16::from_le_bytes([b[0], b[1]]));
        }
    }

    /// The number of fp16 parameters.
    pub fn parameters(&self) -> usize {
        self.weights_len / 2
    }

    /// Multiply-accumulates of one run at `size` x `size`, per conv op (0
    /// for other ops): the measure progress is reported in.
    pub fn macs(&self, shapes: &[(usize, usize)]) -> Vec<u64> {
        self.ops
            .iter()
            .map(|op| match *op {
                Op::Conv {
                    out, cin, cout, k, ..
                } => {
                    let (h, w) = shapes[out];
                    (h * w * cin * cout * k * k) as u64
                }
                _ => 0,
            })
            .collect()
    }
}
