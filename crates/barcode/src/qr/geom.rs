//! Plane geometry for the detector: points, lines fitted to edge points,
//! and the homography (projective map) from module coordinates to pixels,
//! fitted by weighted least squares to any number of correspondences.

use crate::math::sqrt;
use alloc::vec::Vec;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pt {
    pub x: f32,
    pub y: f32,
}

impl Pt {
    pub const fn new(x: f32, y: f32) -> Pt {
        Pt { x, y }
    }

    #[inline]
    pub fn sub(self, o: Pt) -> Pt {
        Pt::new(self.x - o.x, self.y - o.y)
    }

    #[inline]
    pub fn add(self, o: Pt) -> Pt {
        Pt::new(self.x + o.x, self.y + o.y)
    }

    #[inline]
    pub fn scale(self, k: f32) -> Pt {
        Pt::new(self.x * k, self.y * k)
    }

    #[inline]
    pub fn dot(self, o: Pt) -> f32 {
        self.x * o.x + self.y * o.y
    }

    #[inline]
    pub fn cross(self, o: Pt) -> f32 {
        self.x * o.y - self.y * o.x
    }

    #[inline]
    pub fn len(self) -> f32 {
        sqrt(self.dot(self))
    }

    #[inline]
    pub fn dist(self, o: Pt) -> f32 {
        self.sub(o).len()
    }
}

/// `cos(2πk/64)` and `sin(2πk/64)`, for the 64 rays cast around a finder.
pub const RAYS: usize = 64;

pub const COS: [f32; RAYS] = {
    let mut t = [0f32; RAYS];
    let mut k = 0;
    while k < RAYS {
        t[k] = cos_series(k as f64 * core::f64::consts::TAU / RAYS as f64) as f32;
        k += 1;
    }
    t
};

#[inline]
pub fn sin_k(k: usize) -> f32 {
    COS[(k + RAYS - RAYS / 4) % RAYS]
}

#[inline]
pub fn cos_k(k: usize) -> f32 {
    COS[k % RAYS]
}

/// cos x by its Taylor series around the nearest multiple of 2π (enough
/// terms for f32 precision on [-π, π]).
const fn cos_series(x: f64) -> f64 {
    let tau = core::f64::consts::TAU;
    let mut x = x;
    while x > core::f64::consts::PI {
        x -= tau;
    }
    let x2 = x * x;
    let mut term = 1.0;
    let mut sum = 1.0;
    let mut n = 1;
    while n < 14 {
        term = -term * x2 / ((2 * n - 1) * (2 * n)) as f64;
        sum += term;
        n += 1;
    }
    sum
}

/// A line through `p` along the unit vector `d`.
#[derive(Clone, Copy, Debug)]
pub struct Line {
    pub p: Pt,
    pub d: Pt,
}

impl Line {
    /// The total least squares line through points (their centroid, along
    /// the principal axis), or `None` for fewer than two distinct points.
    pub fn fit(points: &[Pt]) -> Option<Line> {
        if points.len() < 2 {
            return None;
        }
        let n = points.len() as f32;
        let mut c = Pt::default();
        for p in points {
            c = c.add(*p);
        }
        c = c.scale(1.0 / n);
        let (mut sxx, mut sxy, mut syy) = (0.0f32, 0.0f32, 0.0f32);
        for p in points {
            let q = p.sub(c);
            sxx += q.x * q.x;
            sxy += q.x * q.y;
            syy += q.y * q.y;
        }
        let half = 0.5 * (sxx - syy);
        let lambda = 0.5 * (sxx + syy) + sqrt(half * half + sxy * sxy);
        let (a, b) = (Pt::new(sxy, lambda - sxx), Pt::new(lambda - syy, sxy));
        let d = if a.dot(a) > b.dot(b) { a } else { b };
        let len = d.len();
        if len <= 1e-9 {
            return None;
        }
        Some(Line {
            p: c,
            d: d.scale(1.0 / len),
        })
    }

    pub fn intersect(&self, o: &Line) -> Option<Pt> {
        let den = self.d.cross(o.d);
        if den.abs() < 1e-6 {
            return None;
        }
        let t = o.p.sub(self.p).cross(o.d) / den;
        Some(self.p.add(self.d.scale(t)))
    }
}

/// A projective map, `[[a, b, c], [d, e, f], [g, h, 1]]`.
#[derive(Clone, Copy, Debug)]
pub struct Homography(pub [f64; 8]);

impl Homography {
    #[inline]
    pub fn map(&self, x: f32, y: f32) -> Pt {
        let m = &self.0;
        let (x, y) = (x as f64, y as f64);
        let w = m[6] * x + m[7] * y + 1.0;
        Pt::new(
            ((m[0] * x + m[1] * y + m[2]) / w) as f32,
            ((m[3] * x + m[4] * y + m[5]) / w) as f32,
        )
    }

    /// The least squares map taking each `src` to its `dst`, weighted.
    /// Coordinates are normalised first (Hartley), so the normal equations
    /// stay well conditioned. `None` for a degenerate set.
    pub fn fit(pairs: &[(Pt, Pt, f32)]) -> Option<Homography> {
        if pairs.len() < 4 {
            return None;
        }
        let norm = |sel: fn(&(Pt, Pt, f32)) -> Pt| {
            let (mut cx, mut cy, mut wsum) = (0f64, 0f64, 0f64);
            for p in pairs {
                let q = sel(p);
                cx += q.x as f64 * p.2 as f64;
                cy += q.y as f64 * p.2 as f64;
                wsum += p.2 as f64;
            }
            cx /= wsum;
            cy /= wsum;
            let mut spread = 0f64;
            for p in pairs {
                let q = sel(p);
                let (dx, dy) = (q.x as f64 - cx, q.y as f64 - cy);
                spread += sqrt((dx * dx + dy * dy) as f32) as f64 * p.2 as f64;
            }
            let s = if spread > 0.0 {
                core::f64::consts::SQRT_2 * wsum / spread
            } else {
                1.0
            };
            (cx, cy, s)
        };
        let (sx, sy, ss) = norm(|p| p.0);
        let (dx, dy, ds) = norm(|p| p.1);
        let mut ata = [[0f64; 9]; 8];
        for p in pairs {
            let (x, y) = ((p.0.x as f64 - sx) * ss, (p.0.y as f64 - sy) * ss);
            let (u, v) = ((p.1.x as f64 - dx) * ds, (p.1.y as f64 - dy) * ds);
            let w = p.2 as f64;
            let rows = [
                [x, y, 1.0, 0.0, 0.0, 0.0, -x * u, -y * u, u],
                [0.0, 0.0, 0.0, x, y, 1.0, -x * v, -y * v, v],
            ];
            for r in &rows {
                for i in 0..8 {
                    for j in 0..9 {
                        ata[i][j] += w * r[i] * r[j];
                    }
                }
            }
        }
        // Gaussian elimination with partial pivoting.
        for col in 0..8 {
            let mut piv = col;
            for r in col + 1..8 {
                if ata[r][col].abs() > ata[piv][col].abs() {
                    piv = r;
                }
            }
            if ata[piv][col].abs() < 1e-12 {
                return None;
            }
            ata.swap(col, piv);
            for r in 0..8 {
                if r != col {
                    let f = ata[r][col] / ata[col][col];
                    if f != 0.0 {
                        for j in col..9 {
                            ata[r][j] -= f * ata[col][j];
                        }
                    }
                }
            }
        }
        let mut h = [0f64; 9];
        for i in 0..8 {
            h[i] = ata[i][8] / ata[i][i];
        }
        h[8] = 1.0;
        // Undo the normalisations: H = D⁻¹ · Hn · S.
        let hn = [[h[0], h[1], h[2]], [h[3], h[4], h[5]], [h[6], h[7], h[8]]];
        let s = [[ss, 0.0, -ss * sx], [0.0, ss, -ss * sy], [0.0, 0.0, 1.0]];
        let dinv = [[1.0 / ds, 0.0, dx], [0.0, 1.0 / ds, dy], [0.0, 0.0, 1.0]];
        let m = mat3(&dinv, &mat3(&hn, &s));
        let k = m[2][2];
        if k.abs() < 1e-12 {
            return None;
        }
        Some(Homography([
            m[0][0] / k,
            m[0][1] / k,
            m[0][2] / k,
            m[1][0] / k,
            m[1][1] / k,
            m[1][2] / k,
            m[2][0] / k,
            m[2][1] / k,
        ]))
    }
}

fn mat3(a: &[[f64; 3]; 3], b: &[[f64; 3]; 3]) -> [[f64; 3]; 3] {
    let mut m = [[0f64; 3]; 3];
    for i in 0..3 {
        for j in 0..3 {
            m[i][j] = a[i][0] * b[0][j] + a[i][1] * b[1][j] + a[i][2] * b[2][j];
        }
    }
    m
}

/// Correspondences being gathered for a fit.
pub type Pairs = Vec<(Pt, Pt, f32)>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trig_table() {
        assert!((cos_k(0) - 1.0).abs() < 1e-6);
        assert!(cos_k(16).abs() < 1e-6);
        assert!((sin_k(16) - 1.0).abs() < 1e-6);
        assert!((cos_k(8) - core::f32::consts::FRAC_1_SQRT_2).abs() < 1e-6);
    }

    #[test]
    fn fits_a_perspective_map() {
        let truth = Homography([2.0, 0.3, 50.0, -0.2, 1.8, 30.0, 0.001, -0.0005]);
        let mut pairs = Pairs::new();
        for (x, y) in [
            (0.0, 0.0),
            (25.0, 0.0),
            (25.0, 25.0),
            (0.0, 25.0),
            (12.0, 7.0),
            (3.0, 19.0),
        ] {
            pairs.push((Pt::new(x, y), truth.map(x, y), 1.0));
        }
        let h = Homography::fit(&pairs).unwrap();
        for (x, y) in [(5.0, 5.0), (20.0, 13.0)] {
            assert!(h.map(x, y).dist(truth.map(x, y)) < 1e-2);
        }
    }

    #[test]
    fn line_fit_and_intersection() {
        let a = Line::fit(&[Pt::new(0.0, 1.0), Pt::new(2.0, 1.0), Pt::new(5.0, 1.0)]).unwrap();
        let b = Line::fit(&[Pt::new(3.0, -4.0), Pt::new(3.0, 9.0)]).unwrap();
        let p = a.intersect(&b).unwrap();
        assert!((p.x - 3.0).abs() < 1e-4 && (p.y - 1.0).abs() < 1e-4);
    }
}
