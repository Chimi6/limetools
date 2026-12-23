//! From RGBA pixels to a network's input: the whole picture made smaller,
//! or a turned square cut out of it. Buffers are kept, so frame after frame
//! of one size allocates nothing.

/// What one line of samples reads: for each, the first source sample and the
/// share of each from there on.
type Shares = Vec<(usize, Vec<f32>)>;

/// Scales whole pictures to `w` x `h`, over white.
pub struct Scaler {
    w: usize,
    h: usize,
    from: (usize, usize),
    across: Shares,
    down: Shares,
    line: Vec<f32>,
    /// `w * h` pixels of RGB in 0..1.
    pub rgb: Vec<f32>,
}

impl Scaler {
    pub fn new(w: usize, h: usize) -> Scaler {
        Scaler {
            w,
            h,
            from: (0, 0),
            across: Vec::new(),
            down: Vec::new(),
            line: Vec::new(),
            rgb: Vec::new(),
        }
    }

    pub fn bytes(&self) -> usize {
        4 * (self.rgb.capacity() + self.line.capacity())
    }

    /// Takes a picture of `w` x `h` RGBA pixels (the caller has checked).
    pub fn scale(&mut self, rgba: &[u8], w: usize, h: usize) {
        if self.from != (w, h) {
            self.from = (w, h);
            self.across = shares(w, self.w);
            self.down = shares(h, self.h);
            self.line.resize(self.w * 3, 0.0);
        }
        self.rgb.clear();
        self.rgb.resize(self.w * self.h * 3, 0.0);
        // The source row `line` holds: outputs that share a row at their seam
        // read it once.
        let mut held: Option<usize> = None;
        for (to, (y0, part)) in self.rgb.chunks_exact_mut(self.w * 3).zip(&self.down) {
            for (k, &share) in part.iter().enumerate() {
                let row = y0 + k;
                if held != Some(row) {
                    let src = &rgba[row * w * 4..(row + 1) * w * 4];
                    for (o, (x0, px)) in self.line.chunks_exact_mut(3).zip(&self.across) {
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
                for (o, l) in to.iter_mut().zip(&self.line) {
                    *o += share * l;
                }
            }
        }
    }
}

/// `to` samples of a line of `n`. Smaller: each is the mean of what it
/// covers. Larger: linear between centres.
fn shares(n: usize, to: usize) -> Shares {
    let scale = n as f64 / to as f64;
    (0..to)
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

/// A square on a picture, in its pixels: the centre, the side, and the turn
/// (radians, clockwise as seen).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Square {
    pub cx: f32,
    pub cy: f32,
    pub side: f32,
    pub turn: f32,
}

impl Square {
    /// A point of the square (0..1 across and down) on the picture.
    pub fn at(&self, u: f32, v: f32) -> (f32, f32) {
        let (s, c) = self.turn.sin_cos();
        let (x, y) = ((u - 0.5) * self.side, (v - 0.5) * self.side);
        (self.cx + x * c - y * s, self.cy + x * s + y * c)
    }
}

/// Fills `out` with `n` x `n` pixels of RGB in 0..1 from the square. Read
/// between pixels, with as many samples a pixel as the square is larger than
/// `n` (at most 4 x 4); past the picture's edge its edge goes on, except
/// `black`, which is what one of the networks was taught with.
pub fn cut(rgba: &[u8], w: usize, h: usize, sq: &Square, n: usize, black: bool, out: &mut [f32]) {
    let whole = [sq.cx, sq.cy, sq.side, sq.turn]
        .iter()
        .all(|v| v.is_finite());
    let sq = if whole { *sq } else { Square::default() };
    let many = ((sq.side / n as f32).ceil() as usize).clamp(1, 4);
    let (sin, cos) = sq.turn.sin_cos();
    let step = sq.side / (n * many) as f32;
    let (dx, dy) = (cos * step, sin * step);
    let scale = 1.0 / (255.0 * (many * many) as f32);
    let (mx, my) = ((w - 1) as f32, (h - 1) as f32);
    out.fill(0.0);
    let half = (n * many) as f32 / 2.0;
    for y in 0..n * many {
        let v = y as f32 + 0.5 - half;
        let to = &mut out[(y / many) * n * 3..(y / many + 1) * n * 3];
        for x in 0..n * many {
            let u = x as f32 + 0.5 - half;
            // Where pixel centres are whole numbers.
            let px = sq.cx + u * dx - v * dy - 0.5;
            let py = sq.cy + u * dy + v * dx - 0.5;
            if black && !(px >= -0.5 && py >= -0.5 && px <= mx + 0.5 && py <= my + 0.5) {
                continue;
            }
            let (px, py) = (px.clamp(0.0, mx), py.clamp(0.0, my));
            let (x0, y0) = (px as usize, py as usize);
            let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
            let (fx, fy) = (px - x0 as f32, py - y0 as f32);
            let at = |x: usize, y: usize| -> &[u8] { &rgba[(y * w + x) * 4..][..3] };
            let (a, b, c, d) = (at(x0, y0), at(x1, y0), at(x0, y1), at(x1, y1));
            let o = &mut to[(x / many) * 3..][..3];
            for k in 0..3 {
                let top = a[k] as f32 * (1.0 - fx) + b[k] as f32 * fx;
                let bot = c[k] as f32 * (1.0 - fx) + d[k] as f32 * fx;
                o[k] += (top * (1.0 - fy) + bot * fy) * scale;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_flat_picture_stays_flat_at_any_size() {
        let mut s = Scaler::new(512, 512);
        for (w, h) in [(1, 1), (3, 700), (511, 513), (512, 512), (1300, 37)] {
            let rgba: Vec<u8> = [51, 102, 204, 255].repeat(w * h);
            s.scale(&rgba, w, h);
            for p in s.rgb.chunks_exact(3) {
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
        let mut s = Scaler::new(512, 512);
        s.scale(&rgba, w, h);
        assert!((s.rgb[0] - 0.5).abs() < 1e-5 && (s.rgb[3 * 512 * 400] - 1.0).abs() < 1e-5);
    }

    /// Red is the column, green the row.
    fn ramp(w: usize, h: usize) -> Vec<u8> {
        (0..w * h)
            .flat_map(|i| [(i % w) as u8, (i / w) as u8, 7, 255])
            .collect()
    }

    #[test]
    fn a_square_reads_where_its_points_are() {
        let rgba = ramp(200, 160);
        for (side, turn) in [(64.0, 0.0), (64.0, 0.6), (30.0, -2.0), (120.0, 1.2)] {
            let sq = Square {
                cx: 100.0,
                cy: 80.0,
                side,
                turn,
            };
            let mut out = vec![0.0; 32 * 32 * 3];
            cut(&rgba, 200, 160, &sq, 32, false, &mut out);
            for (i, p) in out.chunks_exact(3).enumerate() {
                let (u, v) = ((i % 32) as f32 + 0.5, (i / 32) as f32 + 0.5);
                let (x, y) = sq.at(u / 32.0, v / 32.0);
                let (r, g) = (p[0] * 255.0 + 0.5, p[1] * 255.0 + 0.5);
                assert!(
                    (r - x).abs() < 0.05 && (g - y).abs() < 0.05,
                    "{r} {g} {x} {y}"
                );
            }
        }
    }

    #[test]
    fn odd_squares_are_harmless() {
        let rgba = ramp(20, 10);
        let mut out = vec![0.0; 8 * 8 * 3];
        for v in [0.0, -5.0, 1e30, f32::NAN, f32::INFINITY] {
            for black in [false, true] {
                let sq = Square {
                    cx: v,
                    cy: 3.0,
                    side: v,
                    turn: v,
                };
                cut(&rgba, 20, 10, &sq, 8, black, &mut out);
                assert!(out.iter().all(|v| (0.0..=1.01).contains(v)));
            }
        }
    }
}
