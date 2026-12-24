//! For tests: writes network files, and runs one plainly in f64, the way
//! the format's table reads, to compare the kernels with.

use crate::format::{MAGIC, Net, Op, Shape};

/// Pseudo-random numbers (xorshift64*).
pub struct Rng(pub u64);

impl Rng {
    pub fn bits(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }
    pub fn below(&mut self, n: usize) -> usize {
        (self.bits() >> 33) as usize % n
    }
    /// An fp16 of size up to about 1.
    pub fn half(&mut self) -> u16 {
        let r = self.bits();
        ((r as u16) & 0x83ff) | (((r >> 20) % 5 + 10) as u16) << 10
    }
}

/// Builds a file op by op.
pub struct Writer {
    pub input: Shape,
    pub ops: Vec<[u32; 10]>,
    pub weights: Vec<u16>,
    /// Named outputs; none: the last tensor.
    pub outputs: Vec<u32>,
}

impl Writer {
    pub fn new(h: usize, w: usize, c: usize) -> Writer {
        Writer {
            input: Shape { h, w, c },
            ops: Vec::new(),
            weights: Vec::new(),
            outputs: Vec::new(),
        }
    }
    /// Adds an op, returns its tensor.
    pub fn op(&mut self, words: [u32; 10]) -> u32 {
        self.ops.push(words);
        self.ops.len() as u32
    }
    /// A convolution (`out` channels) or, with `out` 0, a depthwise one,
    /// with random weights.
    #[allow(clippy::too_many_arguments)]
    pub fn conv(
        &mut self,
        rng: &mut Rng,
        a: u32,
        cin: usize,
        out: usize,
        k: u32,
        stride: u32,
        same: u32,
        act: u32,
    ) -> u32 {
        let per = (k * k) as usize;
        let n = if out == 0 { cin * per } else { out * cin * per };
        let w = self.weights.len() as u32;
        self.weights.extend((0..n).map(|_| rng.half()));
        let bias = self.weights.len() as u32;
        let nb = if out == 0 { cin } else { out };
        self.weights.extend((0..nb).map(|_| rng.half()));
        let kind = if out == 0 { 2 } else { 1 };
        self.op([kind, a, 0, out as u32, k, stride, same, act, w, bias])
    }
    /// PReLU with random slopes for `c` channels.
    pub fn prelu(&mut self, rng: &mut Rng, a: u32, c: usize) -> u32 {
        let w = self.weights.len() as u32;
        self.weights.extend((0..c).map(|_| rng.half()));
        self.op([9, a, 0, 0, 0, 0, 0, 0, w, 0])
    }
    /// A 2 x 2 transposed convolution with random weights.
    pub fn double(&mut self, rng: &mut Rng, a: u32, cin: usize, out: usize, act: u32) -> u32 {
        let w = self.weights.len() as u32;
        self.weights.extend((0..out * cin * 4).map(|_| rng.half()));
        let bias = self.weights.len() as u32;
        self.weights.extend((0..out).map(|_| rng.half()));
        self.op([12, a, 0, out as u32, 0, 0, 0, act, w, bias])
    }
    pub fn file(&self) -> Vec<u8> {
        let mut f = MAGIC.to_vec();
        let i = self.input;
        let (n, w) = (self.ops.len(), self.weights.len());
        for v in [i.h, i.w, i.c, n, w, self.outputs.len()] {
            f.extend((v as u32).to_le_bytes());
        }
        for v in self.ops.iter().flatten().chain(&self.outputs) {
            f.extend(v.to_le_bytes());
        }
        for v in &self.weights {
            f.extend(v.to_le_bytes());
        }
        f
    }
}

/// The error function, by Simpson's rule.
fn erf(x: f64) -> f64 {
    let x = x.clamp(-7.0, 7.0);
    let (n, f) = (400, |t: f64| (-t * t).exp());
    let part = |i: usize| {
        let share = if i == 0 || i == n {
            1.0
        } else {
            2.0 + 2.0 * (i % 2) as f64
        };
        share * f(x * i as f64 / n as f64)
    };
    (0..=n).map(part).sum::<f64>() * x / (3 * n) as f64 * std::f64::consts::FRAC_2_SQRT_PI
}

/// The network's outputs for `input` (rows of pixels of channels), in f64.
pub fn reference(net: &Net, input: &[f32]) -> Vec<Vec<f64>> {
    let mut made: Vec<Vec<f64>> = vec![input.iter().map(|&v| v as f64).collect()];
    for (i, op) in net.ops.iter().enumerate() {
        let o = net.shapes[i + 1];
        let mut out = vec![0f64; o.h * o.w * o.c];
        let (ins, _) = op.inputs();
        let (sa, a, b) = (net.shapes[ins[0]], &made[ins[0]], &made[ins[1]]);
        let get = |y: isize, x: isize, c: usize| -> f64 {
            if y < 0 || x < 0 || y >= sa.h as isize || x >= sa.w as isize {
                return 0.0;
            }
            a[(y as usize * sa.w + x as usize) * sa.c + c]
        };
        let act = |v: f64, act: crate::format::Act| match act {
            crate::format::Act::None => v,
            crate::format::Act::Relu => v.max(0.0),
            crate::format::Act::Relu6 => v.clamp(0.0, 6.0),
            crate::format::Act::HardSwish => v * (v + 3.0).clamp(0.0, 6.0) / 6.0,
            crate::format::Act::Gelu => 0.5 * v * (1.0 + erf(v / 2f64.sqrt())),
            crate::format::Act::HardSigmoid => (v / 6.0 + 0.5).clamp(0.0, 1.0),
            crate::format::Act::SteepSigmoid => (v / 5.0 + 0.5).clamp(0.0, 1.0),
        };
        let mut row = vec![0f32; 4096 * 25];
        for c in 0..o.c {
            let mut bias = [0f32];
            if let Op::Conv {
                win, w, bias: b, ..
            } = *op
            {
                let n = sa.c * win.k * win.k;
                net.weights_into(w + c * n, &mut row[..n]);
                net.weights_into(b + c, &mut bias);
            } else if let Op::Depthwise {
                win, w, bias: b, ..
            } = *op
            {
                let n = win.k * win.k;
                net.weights_into(w + c * n, &mut row[..n]);
                net.weights_into(b + c, &mut bias);
            } else if let Op::Double { w, bias: b, .. } = *op {
                net.weights_into(w + c * sa.c * 4, &mut row[..sa.c * 4]);
                net.weights_into(b + c, &mut bias);
            } else if let Op::Prelu { w, .. } = *op {
                net.weights_into(w + c, &mut row[..1]);
            }
            for y in 0..o.h {
                for x in 0..o.w {
                    let at = (y * o.w + x) * o.c + c;
                    out[at] = match *op {
                        Op::Conv { win, act: f, .. } | Op::Depthwise { win, act: f, .. } => {
                            let deep = matches!(op, Op::Conv { .. });
                            let mut s = bias[0] as f64;
                            for ci in 0..if deep { sa.c } else { 1 } {
                                for t in 0..win.k * win.k {
                                    let iy = (y * win.down + t / win.k) as isize - win.top as isize;
                                    let ix =
                                        (x * win.stride + t % win.k) as isize - win.left as isize;
                                    s += get(iy, ix, if deep { ci } else { c })
                                        * row[ci * win.k * win.k + t] as f64;
                                }
                            }
                            act(s, f)
                        }
                        Op::Add { act: f, .. } => act(a[at] + b[at], f),
                        Op::Mul { act: f, .. } => {
                            act(a[at] * if b.len() == a.len() { b[at] } else { b[c] }, f)
                        }
                        Op::Mean { .. } => {
                            a[c..].iter().step_by(sa.c).sum::<f64>() / (sa.h * sa.w) as f64
                        }
                        Op::Sigmoid { .. } => 1.0 / (1.0 + (-a[at]).exp()),
                        Op::Resize { .. } => {
                            let side = |i: usize, inn: usize, outn: usize| {
                                let s = (i as f64 + 0.5) * inn as f64 / outn as f64 - 0.5;
                                let s = s.max(0.0);
                                let lo = (s as usize).min(inn - 1);
                                (lo as isize, (lo + 1).min(inn - 1) as isize, s - lo as f64)
                            };
                            let (y0, y1, v) = side(y, sa.h, o.h);
                            let (x0, x1, u) = side(x, sa.w, o.w);
                            (get(y0, x0, c) * (1.0 - u) + get(y0, x1, c) * u) * (1.0 - v)
                                + (get(y1, x0, c) * (1.0 - u) + get(y1, x1, c) * u) * v
                        }
                        Op::Prelu { .. } if a[at] < 0.0 => a[at] * row[0] as f64,
                        Op::Prelu { .. } => a[at],
                        Op::Widen { .. } if c >= sa.c => 0.0,
                        Op::Widen { .. } => a[(y * o.w + x) * sa.c + c],
                        Op::MaxPool { .. } => {
                            let (y, x) = (2 * y as isize, 2 * x as isize);
                            let top = get(y, x, c).max(get(y, x + 1, c));
                            top.max(get(y + 1, x, c)).max(get(y + 1, x + 1, c))
                        }
                        Op::Repeat { by, .. } => get((y / by) as isize, (x / by) as isize, c),
                        Op::Pool { h, w, .. } => {
                            let part = |t: usize| {
                                get((y * h + t / w) as isize, (x * w + t % w) as isize, c)
                            };
                            (0..h * w).map(part).sum::<f64>() / (h * w) as f64
                        }
                        Op::Spread { .. } => {
                            let (y1, x1) = ((y + 1).min(sa.h - 1), (x + 1).min(sa.w - 1));
                            let [y, x, y1, x1] = [y, x, y1, x1].map(|v| v as isize);
                            let top = get(y, x, c).max(get(y, x1, c));
                            top.max(get(y1, x, c)).max(get(y1, x1, c))
                        }
                        Op::Double { act: f, .. } => {
                            // Each input pixel is spread over 2 x 2 outputs.
                            let mut s = bias[0] as f64;
                            for ci in 0..sa.c {
                                s += get((y / 2) as isize, (x / 2) as isize, ci)
                                    * row[ci * 4 + (y % 2) * 2 + x % 2] as f64;
                            }
                            act(s, f)
                        }
                        Op::Concat { .. } => {
                            let pixel = y * o.w + x;
                            if c < sa.c {
                                a[pixel * sa.c + c]
                            } else {
                                b[pixel * (o.c - sa.c) + c - sa.c]
                            }
                        }
                    };
                }
            }
        }
        made.push(out);
    }
    net.outputs.iter().map(|&t| made[t].clone()).collect()
}
