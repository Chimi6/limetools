//! Test-only tools (feature `testkit`, never in the shipped module): a
//! builder that writes models in the weights format with random weights,
//! and a plain reference interpreter (NCHW, f64, the textbook loops) to
//! check the kernels against.

use crate::format::{Model, Op};

/// A small deterministic random generator (xorshift64*).
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1)
    }
    pub fn next_u64(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }
    /// Uniform in [-1, 1).
    pub fn signed(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / (1u64 << 23) as f32 - 1.0
    }
    pub fn below(&mut self, n: usize) -> usize {
        (self.next_u64() % n as u64) as usize
    }
}

/// float32 to fp16 bits, round to nearest even.
pub fn f32_to_f16(v: f32) -> u16 {
    let x = v.to_bits();
    let sign = ((x >> 16) & 0x8000) as u16;
    let exp = ((x >> 23) & 0xff) as i32;
    let mut mant = x & 0x7f_ffff;
    if exp == 0xff {
        return sign | 0x7c00 | if mant != 0 { 0x200 } else { 0 };
    }
    let e = exp - 127 + 15;
    if e >= 0x1f {
        return sign | 0x7c00;
    }
    if e <= 0 {
        if e < -10 {
            return sign;
        }
        mant |= 0x80_0000;
        let shift = (14 - e) as u32;
        let mut half = mant >> shift;
        let rest = mant & ((1 << shift) - 1);
        let mid = 1 << (shift - 1);
        if rest > mid || (rest == mid && half & 1 == 1) {
            half += 1;
        }
        return sign | half as u16;
    }
    let mut half = ((e as u32) << 10) | (mant >> 13);
    let rest = mant & 0x1fff;
    if rest > 0x1000 || (rest == 0x1000 && half & 1 == 1) {
        half += 1;
    }
    sign | half as u16
}

/// Builds a model file op by op, with random fp16 weights.
pub struct Builder {
    channels: Vec<usize>,
    ops: Vec<[u32; 16]>,
    weights: Vec<u16>,
    rng: Rng,
    pub train_size: usize,
}

impl Builder {
    /// A model whose input (tensor 0) has 3 channels.
    pub fn new(seed: u64, train_size: usize) -> Builder {
        Builder {
            channels: vec![3],
            ops: Vec::new(),
            weights: Vec::new(),
            rng: Rng::new(seed),
            train_size,
        }
    }

    fn tensor(&mut self, c: usize) -> usize {
        self.channels.push(c);
        self.channels.len() - 1
    }

    pub fn channels(&self, t: usize) -> usize {
        self.channels[t]
    }

    #[allow(clippy::too_many_arguments)]
    pub fn conv(
        &mut self,
        x: usize,
        cout: usize,
        k: usize,
        stride: usize,
        dilation: usize,
        pad: usize,
        relu: bool,
    ) -> usize {
        let cin = self.channels[x];
        let fan = (cin * k * k) as f32;
        let w = self.weights.len();
        for _ in 0..cout * cin * k * k {
            let v = self.rng.signed() * (3.0 / fan).sqrt();
            self.weights.push(f32_to_f16(v));
        }
        let b = self.weights.len();
        for _ in 0..cout {
            let v = self.rng.signed() * 0.1;
            self.weights.push(f32_to_f16(v));
        }
        let out = self.tensor(cout);
        let mut op = [0u32; 16];
        let words = [
            1,
            out,
            x,
            0,
            cin,
            cout,
            k,
            stride,
            dilation,
            pad,
            relu as usize,
            w,
            b,
        ];
        for (o, v) in op.iter_mut().zip(words) {
            *o = v as u32;
        }
        self.ops.push(op);
        out
    }

    fn simple(&mut self, kind: u32, a: usize, b: usize, c: usize) -> usize {
        let out = self.tensor(c);
        let mut op = [0u32; 16];
        op[0] = kind;
        op[1] = out as u32;
        op[2] = a as u32;
        op[3] = b as u32;
        self.ops.push(op);
        out
    }

    pub fn maxpool(&mut self, x: usize) -> usize {
        let c = self.channels[x];
        self.simple(2, x, 0, c)
    }
    pub fn resize(&mut self, x: usize, like: usize) -> usize {
        let c = self.channels[x];
        self.simple(3, x, like, c)
    }
    pub fn add(&mut self, a: usize, b: usize) -> usize {
        let c = self.channels[a];
        self.simple(4, a, b, c)
    }
    pub fn sigmoid(&mut self, x: usize) -> usize {
        let c = self.channels[x];
        self.simple(5, x, 0, c)
    }
    pub fn concat(&mut self, a: usize, b: usize) -> usize {
        let c = self.channels[a] + self.channels[b];
        self.simple(6, a, b, c)
    }
    pub fn relu(&mut self, x: usize) -> usize {
        let c = self.channels[x];
        self.simple(7, x, 0, c)
    }

    /// The file, with `output` as the model's output.
    pub fn finish(&self, output: usize) -> Vec<u8> {
        let mut header: Vec<u32> = vec![
            1,
            self.train_size as u32,
            self.channels.len() as u32,
            self.ops.len() as u32,
            0,
            output as u32,
        ];
        for m in [128f32, 128.0, 128.0] {
            header.push(m.to_bits());
        }
        for s in [256f32, 256.0, 256.0] {
            header.push(s.to_bits());
        }
        let words = header.len() + 2 + self.channels.len() + 16 * self.ops.len();
        let header_bytes = 12 + 4 * words;
        let woff = header_bytes.div_ceil(64) * 64;
        let mut out = Vec::with_capacity(woff + 2 * self.weights.len());
        out.extend_from_slice(b"LTMATTE1");
        out.extend_from_slice(&(words as u32).to_le_bytes());
        for v in header {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.extend_from_slice(&(woff as u32).to_le_bytes());
        out.extend_from_slice(&((2 * self.weights.len()) as u32).to_le_bytes());
        for &c in &self.channels {
            out.extend_from_slice(&(c as u32).to_le_bytes());
        }
        for op in &self.ops {
            for v in op {
                out.extend_from_slice(&v.to_le_bytes());
            }
        }
        out.resize(woff, 0);
        for w in &self.weights {
            out.extend_from_slice(&w.to_le_bytes());
        }
        out
    }
}

/// A miniature IS-Net: a stride-2 stem, a residual U-block with pooling,
/// dilated convolutions, resizes and concatenations, a one-channel side
/// output resized to the input and a sigmoid. Every op type appears.
pub fn mini_isnet(seed: u64, train_size: usize) -> Vec<u8> {
    let mut b = Builder::new(seed, train_size);
    let x = 0;
    let stem = b.conv(x, 16, 3, 2, 1, 1, false);
    let hin = b.conv(stem, 16, 3, 1, 1, 1, true);
    let h1 = b.conv(hin, 8, 3, 1, 1, 1, true);
    let p1 = b.maxpool(h1);
    let h2 = b.conv(p1, 8, 3, 1, 1, 1, true);
    let p2 = b.maxpool(h2);
    let h3 = b.conv(p2, 8, 3, 1, 1, 1, true);
    let h4 = b.conv(h3, 8, 3, 1, 2, 2, true);
    let h5 = b.conv(h4, 12, 3, 1, 4, 4, true);
    let c4 = b.concat(h5, h3);
    let d3 = b.conv(c4, 8, 3, 1, 1, 1, true);
    let u3 = b.resize(d3, h2);
    let c3 = b.concat(u3, h2);
    let d2 = b.conv(c3, 8, 3, 1, 1, 1, true);
    let u2 = b.resize(d2, h1);
    let c2 = b.concat(u2, h1);
    let d1 = b.conv(c2, 16, 3, 1, 1, 1, false);
    let r1 = b.relu(d1);
    let res = b.add(r1, hin);
    // A concatenation read by something other than a convolution is copied.
    let both = b.concat(res, res);
    let both = b.maxpool(both);
    let both = b.resize(both, res);
    let mixed = b.conv(both, 4, 1, 1, 1, 0, true);
    let side = b.conv(mixed, 1, 3, 1, 1, 1, false);
    let up = b.resize(side, x);
    let out = b.sigmoid(up);
    b.finish(out)
}

/// A tensor in NCHW, f64.
#[derive(Clone)]
pub struct Tensor {
    pub c: usize,
    pub h: usize,
    pub w: usize,
    pub d: Vec<f64>,
}

impl Tensor {
    fn new(c: usize, h: usize, w: usize) -> Tensor {
        Tensor {
            c,
            h,
            w,
            d: vec![0.0; c * h * w],
        }
    }
    fn at(&self, c: usize, y: usize, x: usize) -> f64 {
        self.d[(c * self.h + y) * self.w + x]
    }
}

fn resize_coord(o: usize, inn: usize, outn: usize) -> (usize, usize, f64) {
    // In f32, as the runtime (and PyTorch, ONNX Runtime) compute it.
    let scale = inn as f32 / outn as f32;
    let s = ((o as f32 + 0.5) * scale - 0.5).max(0.0);
    let i0 = (s as usize).min(inn - 1);
    let i1 = (i0 + 1).min(inn - 1);
    (i0, i1, (s - i0 as f32) as f64)
}

/// Runs `model` on an NCHW input the textbook way; returns every tensor.
pub fn reference(model: &Model, input: &Tensor) -> Vec<Option<Tensor>> {
    let mut t: Vec<Option<Tensor>> = vec![None; model.channels.len()];
    t[0] = Some(input.clone());
    for op in &model.ops {
        let out = match *op {
            Op::Conv {
                input,
                cin,
                cout,
                k,
                stride,
                dilation,
                pad,
                relu,
                w,
                b,
                ..
            } => {
                let x = t[input].as_ref().unwrap();
                let oh = (x.h + 2 * pad - dilation * (k - 1) - 1) / stride + 1;
                let ow = (x.w + 2 * pad - dilation * (k - 1) - 1) / stride + 1;
                let mut wt = vec![0f32; cout * cin * k * k];
                model.weights_into(w, &mut wt);
                let mut bias = vec![0f32; cout];
                if let Some(b) = b {
                    model.weights_into(b, &mut bias);
                }
                let mut o = Tensor::new(cout, oh, ow);
                for co in 0..cout {
                    for y in 0..oh {
                        for xx in 0..ow {
                            let mut s = bias[co] as f64;
                            for ci in 0..cin {
                                for ky in 0..k {
                                    for kx in 0..k {
                                        let iy =
                                            (y * stride + ky * dilation) as isize - pad as isize;
                                        let ix =
                                            (xx * stride + kx * dilation) as isize - pad as isize;
                                        if iy < 0
                                            || ix < 0
                                            || iy >= x.h as isize
                                            || ix >= x.w as isize
                                        {
                                            continue;
                                        }
                                        s += wt[((co * cin + ci) * k + ky) * k + kx] as f64
                                            * x.at(ci, iy as usize, ix as usize);
                                    }
                                }
                            }
                            if relu && s < 0.0 {
                                s = 0.0;
                            }
                            o.d[(co * oh + y) * ow + xx] = s;
                        }
                    }
                }
                o
            }
            Op::MaxPool { input, .. } => {
                let x = t[input].as_ref().unwrap();
                let mut o = Tensor::new(x.c, x.h / 2, x.w / 2);
                for c in 0..x.c {
                    for y in 0..o.h {
                        for xx in 0..o.w {
                            let m = x
                                .at(c, 2 * y, 2 * xx)
                                .max(x.at(c, 2 * y, 2 * xx + 1))
                                .max(x.at(c, 2 * y + 1, 2 * xx))
                                .max(x.at(c, 2 * y + 1, 2 * xx + 1));
                            o.d[(c * o.h + y) * o.w + xx] = m;
                        }
                    }
                }
                o
            }
            Op::Resize { input, like, .. } => {
                let x = t[input].as_ref().unwrap();
                let l = t[like].as_ref().unwrap();
                let mut o = Tensor::new(x.c, l.h, l.w);
                for c in 0..x.c {
                    for y in 0..o.h {
                        let (y0, y1, ly) = resize_coord(y, x.h, o.h);
                        for xx in 0..o.w {
                            let (x0, x1, lx) = resize_coord(xx, x.w, o.w);
                            let top = x.at(c, y0, x0) * (1.0 - lx) + x.at(c, y0, x1) * lx;
                            let bot = x.at(c, y1, x0) * (1.0 - lx) + x.at(c, y1, x1) * lx;
                            o.d[(c * o.h + y) * o.w + xx] = top * (1.0 - ly) + bot * ly;
                        }
                    }
                }
                o
            }
            Op::Add { a, b, .. } => {
                let (a, b) = (t[a].as_ref().unwrap(), t[b].as_ref().unwrap());
                let mut o = a.clone();
                for (o, b) in o.d.iter_mut().zip(&b.d) {
                    *o += b;
                }
                o
            }
            Op::Sigmoid { input, .. } => {
                let mut o = t[input].clone().unwrap();
                for v in &mut o.d {
                    *v = 1.0 / (1.0 + (-*v).exp());
                }
                o
            }
            Op::Relu { input, .. } => {
                let mut o = t[input].clone().unwrap();
                for v in &mut o.d {
                    *v = v.max(0.0);
                }
                o
            }
            Op::Concat { a, b, .. } => {
                let (a, b) = (t[a].as_ref().unwrap(), t[b].as_ref().unwrap());
                let mut o = Tensor::new(a.c + b.c, a.h, a.w);
                o.d[..a.d.len()].copy_from_slice(&a.d);
                o.d[a.d.len()..].copy_from_slice(&b.d);
                o
            }
        };
        t[op.out()] = Some(out);
    }
    t
}

/// A random normalised input, `[3][h][w]`, smooth enough to look like a
/// picture to the network, as f32.
pub fn random_input(seed: u64, h: usize, w: usize) -> Vec<f32> {
    let mut rng = Rng::new(seed);
    let mut v = vec![0f32; 3 * h * w];
    let (fx, fy) = (rng.signed() * 0.2, rng.signed() * 0.2);
    for c in 0..3 {
        for y in 0..h {
            for x in 0..w {
                let s =
                    ((x as f32 * fx + y as f32 * fy + c as f32).sin() * 0.4) + rng.signed() * 0.1;
                v[(c * h + y) * w + x] = s;
            }
        }
    }
    v
}

/// An NCHW reference tensor from an f32 input.
pub fn tensor_of(input: &[f32], h: usize, w: usize) -> Tensor {
    Tensor {
        c: 3,
        h,
        w,
        d: input.iter().map(|&v| v as f64).collect(),
    }
}
