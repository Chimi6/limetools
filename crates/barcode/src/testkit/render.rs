//! Synthetic scenes: barcodes drawn onto a background at any angle and in
//! perspective, then blurred, lit unevenly and made noisy, the way a camera
//! sees them. Deterministic from a seed.

use std::vec::Vec;

/// A tiny deterministic generator (xorshift64*).
#[derive(Clone)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1)
    }

    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    /// Uniform in `[0, 1)`.
    pub fn unit(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / (1u64 << 24) as f32
    }

    pub fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.unit()
    }

    pub fn below(&mut self, n: usize) -> usize {
        (self.next_u64() % n as u64) as usize
    }

    /// Standard normal, by Box-Muller.
    pub fn normal(&mut self) -> f32 {
        let u = self.unit().max(1e-7);
        let v = self.unit();
        (-2.0 * u.ln()).sqrt() * (core::f32::consts::TAU * v).cos()
    }
}

/// How a barcode sits in the scene.
#[derive(Clone, Copy, Debug)]
pub struct Placement {
    /// Centre, pixels.
    pub cx: f32,
    pub cy: f32,
    /// Narrow module width, pixels.
    pub module: f32,
    /// Bar height, pixels.
    pub height: f32,
    /// Rotation, radians, clockwise on screen (y down).
    pub angle: f32,
    /// Quiet zone each side, modules.
    pub quiet: f32,
    /// Perspective: the far end's height and module shrink by this
    /// fraction (0 none, 0.4 strong).
    pub perspective: f32,
    /// Bar and label levels, 0 to 255.
    pub dark: f32,
    pub light: f32,
    /// Print gain: bars wider by this many modules (spaces narrower).
    pub spread: f32,
}

impl Default for Placement {
    fn default() -> Self {
        Placement {
            cx: 0.0,
            cy: 0.0,
            module: 3.0,
            height: 80.0,
            angle: 0.0,
            quiet: 10.0,
            perspective: 0.0,
            dark: 25.0,
            light: 235.0,
            spread: 0.0,
        }
    }
}

/// A grayscale scene, values 0 to 255 as floats until saved.
pub struct Scene {
    pub width: usize,
    pub height: usize,
    pub px: Vec<f32>,
}

impl Scene {
    /// A flat background.
    pub fn plain(width: usize, height: usize, level: f32) -> Scene {
        Scene {
            width,
            height,
            px: std::vec![level; width * height],
        }
    }

    /// A background with soft blotches and a few hard-edged shapes and
    /// strokes (something for the locator to ignore).
    pub fn cluttered(width: usize, height: usize, rng: &mut Rng) -> Scene {
        let mut s = Scene::plain(width, height, 0.0);
        // Value noise on a coarse grid, smoothly interpolated.
        let cell = 48.0;
        let gw = (width as f32 / cell) as usize + 2;
        let gh = (height as f32 / cell) as usize + 2;
        let grid: Vec<f32> = (0..gw * gh).map(|_| rng.range(70.0, 190.0)).collect();
        for y in 0..height {
            for x in 0..width {
                let fx = x as f32 / cell;
                let fy = y as f32 / cell;
                let (ix, iy) = (fx as usize, fy as usize);
                let (ax, ay) = (smooth(fx - ix as f32), smooth(fy - iy as f32));
                let g = |i: usize, j: usize| grid[j * gw + i];
                let top = g(ix, iy) + (g(ix + 1, iy) - g(ix, iy)) * ax;
                let bottom = g(ix, iy + 1) + (g(ix + 1, iy + 1) - g(ix, iy + 1)) * ax;
                s.px[y * width + x] = top + (bottom - top) * ay;
            }
        }
        // Rectangles and a few short strokes, like print and edges.
        for _ in 0..6 {
            let w = rng.range(10.0, width as f32 / 4.0);
            let h = rng.range(10.0, height as f32 / 4.0);
            let x0 = rng.range(0.0, width as f32 - w);
            let y0 = rng.range(0.0, height as f32 - h);
            let v = rng.range(20.0, 240.0);
            for y in y0 as usize..(y0 + h) as usize {
                for x in x0 as usize..(x0 + w) as usize {
                    s.px[y * width + x] = v;
                }
            }
        }
        for _ in 0..30 {
            let x0 = rng.range(0.0, width as f32);
            let y0 = rng.range(0.0, height as f32);
            let a = rng.range(0.0, core::f32::consts::PI);
            let len = rng.range(5.0, 25.0);
            let v = rng.range(0.0, 255.0);
            for k in 0..(len as usize * 2) {
                let t = k as f32 * 0.5;
                let x = (x0 + t * a.cos()) as isize;
                let y = (y0 + t * a.sin()) as isize;
                for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    let (x, y) = (x + dx, y + dy);
                    if x >= 0 && y >= 0 && (x as usize) < width && (y as usize) < height {
                        s.px[y as usize * width + x as usize] = v;
                    }
                }
            }
        }
        s
    }

    /// Draws a barcode (`widths` in modules, first a bar) with its label
    /// and quiet zones. Each pixel is the mean of 4 by 4 samples. Returns
    /// the label's corners.
    pub fn draw(&mut self, widths: &[f32], p: &Placement) -> [(f32, f32); 4] {
        // Edges in modules from the first bar, with print gain.
        let mut edges = Vec::with_capacity(widths.len() + 1);
        let mut at = 0.0;
        edges.push(0.0);
        for &w in widths {
            at += w;
            edges.push(at);
        }
        let total = at;
        let label_w = (total + 2.0 * p.quiet) * p.module;
        let label_h = p.height;
        // The label's corners: left edge full height, right edge shrunk by
        // the perspective, then rotated about the centre.
        let shrink = 1.0 - p.perspective;
        let local = [
            (-label_w / 2.0, -label_h / 2.0),
            (
                label_w / 2.0 * (0.5 + 0.5 * shrink),
                -label_h / 2.0 * shrink,
            ),
            (label_w / 2.0 * (0.5 + 0.5 * shrink), label_h / 2.0 * shrink),
            (-label_w / 2.0, label_h / 2.0),
        ];
        let (s, c) = p.angle.sin_cos();
        let quad: [(f32, f32); 4] =
            local.map(|(x, y)| (p.cx + x * c - y * s, p.cy + x * s + y * c));
        let to_unit = invert(square_to_quad(&quad));
        let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for &(x, y) in &quad {
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
        }
        let xs = (x0.floor().max(0.0) as usize)..((x1.ceil() as usize).min(self.width));
        let ys = (y0.floor().max(0.0) as usize)..((y1.ceil() as usize).min(self.height));
        const SS: usize = 4;
        let half_spread = 0.5 * p.spread;
        for y in ys {
            for x in xs.clone() {
                let (mut inside, mut dark) = (0, 0);
                for sy in 0..SS {
                    for sx in 0..SS {
                        let fx = x as f32 + (sx as f32 + 0.5) / SS as f32;
                        let fy = y as f32 + (sy as f32 + 0.5) / SS as f32;
                        let (u, v) = apply(&to_unit, fx, fy);
                        if !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&v) {
                            continue;
                        }
                        inside += 1;
                        let m = u * (total + 2.0 * p.quiet) - p.quiet;
                        if m < -half_spread || m > total + half_spread {
                            continue;
                        }
                        // Index of the last edge at or before m.
                        let i = edges.partition_point(|&e| e <= m);
                        let in_bar = |k: usize| k % 2 == 0;
                        let bar = if i == 0 {
                            m >= -half_spread
                        } else if i >= edges.len() {
                            m <= total + half_spread
                        } else {
                            let k = i - 1;
                            in_bar(k)
                                || (m - edges[k] < half_spread)
                                || (edges[k + 1] - m < half_spread)
                        };
                        if bar {
                            dark += 1;
                        }
                    }
                }
                if inside > 0 {
                    let n = (SS * SS) as f32;
                    let label =
                        (dark as f32 * p.dark + (inside - dark) as f32 * p.light) / inside as f32;
                    let cover = inside as f32 / n;
                    let i = y * self.width + x;
                    self.px[i] = self.px[i] * (1.0 - cover) + label * cover;
                }
            }
        }
        quad
    }

    /// Gaussian blur with standard deviation `sigma` pixels.
    pub fn blur(&mut self, sigma: f32) {
        if sigma <= 0.05 {
            return;
        }
        let r = (3.0 * sigma).ceil() as isize;
        let k: Vec<f32> = (-r..=r)
            .map(|i| (-(i * i) as f32 / (2.0 * sigma * sigma)).exp())
            .collect();
        let sum: f32 = k.iter().sum();
        let k: Vec<f32> = k.iter().map(|v| v / sum).collect();
        let (w, h) = (self.width as isize, self.height as isize);
        let mut tmp = std::vec![0.0f32; self.px.len()];
        for y in 0..h {
            for x in 0..w {
                let mut acc = 0.0;
                for (j, &kv) in k.iter().enumerate() {
                    let xx = (x + j as isize - r).clamp(0, w - 1);
                    acc += kv * self.px[(y * w + xx) as usize];
                }
                tmp[(y * w + x) as usize] = acc;
            }
        }
        for y in 0..h {
            for x in 0..w {
                let mut acc = 0.0;
                for (j, &kv) in k.iter().enumerate() {
                    let yy = (y + j as isize - r).clamp(0, h - 1);
                    acc += kv * tmp[(yy * w + x) as usize];
                }
                self.px[(y * w + x) as usize] = acc;
            }
        }
    }

    /// Light falling off along a direction (angle in radians) to `1 -
    /// strength` of itself, plus a mild vignette.
    pub fn uneven_light(&mut self, strength: f32, angle: f32) {
        let (s, c) = angle.sin_cos();
        let (w, h) = (self.width as f32, self.height as f32);
        let half = 0.5 * (w * c.abs() + h * s.abs());
        for y in 0..self.height {
            for x in 0..self.width {
                let dx = x as f32 - 0.5 * w;
                let dy = y as f32 - 0.5 * h;
                let t = ((dx * c + dy * s) / half * 0.5 + 0.5).clamp(0.0, 1.0);
                let r2 = (dx * dx + dy * dy) / (0.25 * (w * w + h * h));
                let f = (1.0 - strength * t) * (1.0 - 0.15 * r2);
                self.px[y * self.width + x] *= f;
            }
        }
    }

    /// Scales the contrast around mid-grey by `factor` (0.2 is very flat).
    pub fn contrast(&mut self, factor: f32, mid: f32) {
        for v in &mut self.px {
            *v = mid + (*v - mid) * factor;
        }
    }

    /// Adds Gaussian noise of standard deviation `sigma`.
    pub fn noise(&mut self, sigma: f32, rng: &mut Rng) {
        for v in &mut self.px {
            *v += sigma * rng.normal();
        }
    }

    pub fn to_gray(&self) -> Vec<u8> {
        self.px
            .iter()
            .map(|&v| v.round().clamp(0.0, 255.0) as u8)
            .collect()
    }

    pub fn to_rgba(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.px.len() * 4);
        for &v in &self.px {
            let g = v.round().clamp(0.0, 255.0) as u8;
            out.extend_from_slice(&[g, g, g, 255]);
        }
        out
    }

    /// A binary PGM (P5) file.
    pub fn to_pgm(&self) -> Vec<u8> {
        let mut out = std::format!("P5\n{} {}\n255\n", self.width, self.height).into_bytes();
        out.extend(self.to_gray());
        out
    }
}

/// Reads a binary PGM (P5, 8-bit) file: `(width, height, pixels)`.
pub fn read_pgm(bytes: &[u8]) -> Option<(usize, usize, Vec<u8>)> {
    let mut fields = Vec::new();
    let mut i = 0;
    while fields.len() < 4 {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i < bytes.len() && bytes[i] == b'#' {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        let start = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if start == i {
            return None;
        }
        fields.push(core::str::from_utf8(&bytes[start..i]).ok()?);
    }
    if fields[0] != "P5" || fields[3] != "255" {
        return None;
    }
    let w: usize = fields[1].parse().ok()?;
    let h: usize = fields[2].parse().ok()?;
    let data = bytes.get(i + 1..i + 1 + w * h)?;
    Some((w, h, data.to_vec()))
}

fn smooth(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

pub(crate) type M3 = [[f32; 3]; 3];

/// The projective map from the unit square to `q` (corners in order
/// (0,0), (1,0), (1,1), (0,1)), after Heckbert's derivation.
pub(crate) fn square_to_quad(q: &[(f32, f32); 4]) -> M3 {
    let [(x0, y0), (x1, y1), (x2, y2), (x3, y3)] = *q;
    let sx = x0 - x1 + x2 - x3;
    let sy = y0 - y1 + y2 - y3;
    if sx.abs() < 1e-6 && sy.abs() < 1e-6 {
        return [
            [x1 - x0, x2 - x1, x0],
            [y1 - y0, y2 - y1, y0],
            [0.0, 0.0, 1.0],
        ];
    }
    let (dx1, dx2, dy1, dy2) = (x1 - x2, x3 - x2, y1 - y2, y3 - y2);
    let den = dx1 * dy2 - dx2 * dy1;
    let g = (sx * dy2 - dx2 * sy) / den;
    let h = (dx1 * sy - sx * dy1) / den;
    [
        [x1 - x0 + g * x1, x3 - x0 + h * x3, x0],
        [y1 - y0 + g * y1, y3 - y0 + h * y3, y0],
        [g, h, 1.0],
    ]
}

pub(crate) fn invert(m: M3) -> M3 {
    let [[a, b, c], [d, e, f], [g, h, i]] = m;
    let det = a * (e * i - f * h) - b * (d * i - f * g) + c * (d * h - e * g);
    let s = 1.0 / det;
    [
        [
            (e * i - f * h) * s,
            (c * h - b * i) * s,
            (b * f - c * e) * s,
        ],
        [
            (f * g - d * i) * s,
            (a * i - c * g) * s,
            (c * d - a * f) * s,
        ],
        [
            (d * h - e * g) * s,
            (b * g - a * h) * s,
            (a * e - b * d) * s,
        ],
    ]
}

pub(crate) fn apply(m: &M3, x: f32, y: f32) -> (f32, f32) {
    let w = m[2][0] * x + m[2][1] * y + m[2][2];
    (
        (m[0][0] * x + m[0][1] * y + m[0][2]) / w,
        (m[1][0] * x + m[1][1] * y + m[1][2]) / w,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn homography_round_trip() {
        let q = [(10.0, 5.0), (90.0, 15.0), (80.0, 60.0), (5.0, 50.0)];
        let m = square_to_quad(&q);
        let corners = [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)];
        for (k, &(u, v)) in corners.iter().enumerate() {
            let (x, y) = apply(&m, u, v);
            assert!(
                (x - q[k].0).abs() < 1e-3 && (y - q[k].1).abs() < 1e-3,
                "{k}: {x} {y}"
            );
        }
        let inv = invert(m);
        let (u, v) = apply(&inv, 80.0, 60.0);
        assert!((u - 1.0).abs() < 1e-4 && (v - 1.0).abs() < 1e-4);
    }
}
