//! Press on a thing in a picture, get its mask. Runs MagicTouch v1
//! (Google, Apache-2.0): 512 x 512, RGB in 0..1 and a fourth channel that is
//! 1 in a small disc round the press.

use crate::format::{Net, Op, Shape};
use crate::{Error, Runner};

/// The network's side.
pub const SIDE: usize = 512;
/// The disc's radius, as a share of the side.
const DISC: f32 = 0.012;

pub struct Press {
    runner: Runner,
    /// The picture at the network's size, RGB in 0..1.
    small: Vec<f32>,
    out: Vec<f32>,
}

impl Press {
    /// Takes a `.ltnet` file and keeps what it needs of it.
    pub fn new(file: &[u8]) -> Result<Press, Error> {
        let net = Net::parse(file)?;
        let want = |c| Shape {
            h: SIDE,
            w: SIDE,
            c,
        };
        // It ends in the logistic function, so its output is a share.
        let ends = matches!(net.ops[net.ops.len() - 1], Op::Sigmoid { .. });
        if net.shapes[0] != want(4) || net.output() != want(1) || !ends {
            return Err(Error::BadModel("not a press network"));
        }
        Ok(Press {
            runner: Runner::new(&net)?,
            small: Vec::new(),
            out: Vec::new(),
        })
    }

    /// Bytes held between runs.
    pub fn bytes(&self) -> usize {
        self.runner.bytes() + 4 * (self.small.capacity() + self.out.capacity())
    }

    /// Takes the picture that will be pressed on: RGBA, not premultiplied.
    /// It is squeezed to the network's square; clear pixels count as white.
    pub fn picture(&mut self, rgba: &[u8], w: usize, h: usize) -> Result<(), Error> {
        let bytes = w.checked_mul(h).and_then(|n| n.checked_mul(4));
        if w == 0 || h == 0 || bytes != Some(rgba.len()) {
            return Err(Error::BadInput);
        }
        self.small = squeeze(rgba, w, h);
        Ok(())
    }

    /// The mask of the thing at (x, y), both in 0..1: `SIDE * SIDE` bytes.
    pub fn at(&mut self, x: f32, y: f32) -> Result<Vec<u8>, Error> {
        let inside = |v: f32| (0.0..=1.0).contains(&v);
        if self.small.is_empty() || !inside(x) || !inside(y) {
            return Err(Error::BadInput);
        }
        let (px, py, r) = (x * SIDE as f32, y * SIDE as f32, DISC * SIDE as f32);
        let small = &self.small;
        let mut fill = |row: usize, to: &mut [f32]| {
            let from = &small[row * SIDE * 3..(row + 1) * SIDE * 3];
            let dy = row as f32 + 0.5 - py;
            for (i, (o, c)) in to.chunks_exact_mut(4).zip(from.chunks_exact(3)).enumerate() {
                o[..3].copy_from_slice(c);
                let dx = i as f32 + 0.5 - px;
                o[3] = if dx * dx + dy * dy < r * r { 1.0 } else { 0.0 };
            }
        };
        self.runner.run(&mut fill, &mut self.out);
        // `as` holds a value that is not a number, or out of range, to 0..255.
        Ok(self.out.iter().map(|&v| (v * 255.0 + 0.5) as u8).collect())
    }

    /// `picture`, then `at`.
    pub fn run(
        &mut self,
        rgba: &[u8],
        w: usize,
        h: usize,
        x: f32,
        y: f32,
    ) -> Result<Vec<u8>, Error> {
        self.picture(rgba, w, h)?;
        self.at(x, y)
    }
}

/// For each of `SIDE` samples of a line of `n`: the first source sample and
/// the share of each from there on. Smaller: each sample is the mean of what
/// it covers. Larger: linear between centres.
fn shares(n: usize) -> Vec<(usize, Vec<f32>)> {
    let scale = n as f64 / SIDE as f64;
    (0..SIDE)
        .map(|i| {
            if scale <= 1.0 {
                let s = ((i as f64 + 0.5) * scale - 0.5).clamp(0.0, (n - 1) as f64);
                let i0 = s as usize;
                let f = (s - i0 as f64) as f32;
                return if i0 + 1 < n {
                    (i0, vec![1.0 - f, f])
                } else {
                    (i0, vec![1.0])
                };
            }
            let (a, b) = (i as f64 * scale, ((i + 1) as f64 * scale).min(n as f64));
            let first = (a as usize).min(n - 1);
            let last = (b.ceil() as usize).clamp(first + 1, n);
            let part = (first..last)
                .map(|k| (((k + 1) as f64).min(b) - (k as f64).max(a)).max(0.0) / (b - a))
                .map(|v| v as f32)
                .collect();
            (first, part)
        })
        .collect()
}

/// The picture as `SIDE` x `SIDE` RGB in 0..1, over white.
fn squeeze(rgba: &[u8], w: usize, h: usize) -> Vec<f32> {
    let (across, down) = (shares(w), shares(h));
    let mut out = vec![0f32; SIDE * SIDE * 3];
    let mut line = vec![0f32; SIDE * 3];
    // The source row `line` holds: outputs that share a row at their seam
    // read it once.
    let mut held: Option<usize> = None;
    for (y, (y0, part)) in down.iter().enumerate() {
        let to = &mut out[y * SIDE * 3..(y + 1) * SIDE * 3];
        for (k, &share) in part.iter().enumerate() {
            let row = y0 + k;
            if held != Some(row) {
                let src = &rgba[row * w * 4..(row + 1) * w * 4];
                for (o, (x0, px)) in line.chunks_exact_mut(3).zip(&across) {
                    let mut sum = [0f32; 3];
                    for (p, s) in src[x0 * 4..].chunks_exact(4).zip(px) {
                        let a = p[3] as f32 / 255.0;
                        for c in 0..3 {
                            sum[c] += s * (p[c] as f32 / 255.0 * a + 1.0 - a);
                        }
                    }
                    o.copy_from_slice(&sum);
                }
                held = Some(row);
            }
            for (o, l) in to.iter_mut().zip(&line) {
                *o += share * l;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_flat_picture_stays_flat_at_any_size() {
        for (w, h) in [(1, 1), (3, 700), (511, 513), (512, 512), (1300, 37)] {
            let rgba: Vec<u8> = [51, 102, 204, 255].repeat(w * h);
            for p in squeeze(&rgba, w, h).chunks_exact(3) {
                for (v, want) in p.iter().zip([0.2, 0.4, 0.8]) {
                    assert!((v - want).abs() < 1e-5, "{w} x {h}: {v} for {want}");
                }
            }
        }
    }

    #[test]
    fn halving_takes_the_mean_and_clear_is_white() {
        let (w, h) = (1024, 1024);
        let mut rgba = vec![0u8; w * h * 4];
        for (i, p) in rgba.chunks_exact_mut(4).enumerate() {
            let (x, y) = (i % w, i / w);
            let v = if (x + y) % 2 == 0 { 255 } else { 0 };
            p.copy_from_slice(&[v, v, v, if y < 512 { 255 } else { 0 }]);
        }
        let s = squeeze(&rgba, w, h);
        assert!((s[0] - 0.5).abs() < 1e-5 && (s[3 * SIDE * 400] - 1.0).abs() < 1e-5);
    }
}
