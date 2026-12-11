//! Plane geometry for the content interpreter: PDF matrices, points,
//! axis-aligned rectangles and convex quadrilaterals, with the overlap
//! tests redaction needs.

/// `[a b c d e f]`: x' = a x + c y + e, y' = b x + d y + f.
pub type Matrix = [f64; 6];

pub const IDENTITY: Matrix = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// `first` then `second`, as PDF composes transforms (`cm` premultiplies).
pub fn multiply(first: &Matrix, second: &Matrix) -> Matrix {
    [
        first[0] * second[0] + first[1] * second[2],
        first[0] * second[1] + first[1] * second[3],
        first[2] * second[0] + first[3] * second[2],
        first[2] * second[1] + first[3] * second[3],
        first[4] * second[0] + first[5] * second[2] + second[4],
        first[4] * second[1] + first[5] * second[3] + second[5],
    ]
}

pub fn apply(m: &Matrix, x: f64, y: f64) -> [f64; 2] {
    [m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]]
}

pub fn invert(m: &Matrix) -> Option<Matrix> {
    let det = m[0] * m[3] - m[1] * m[2];
    if det.abs() < 1e-12 || !det.is_finite() {
        return None;
    }
    let (a, b, c, d) = (m[3] / det, -m[1] / det, -m[2] / det, m[0] / det);
    Some([a, b, c, d, -(m[4] * a + m[5] * c), -(m[4] * b + m[5] * d)])
}

/// The factor by which `m` scales lengths, on average (the square root of
/// its determinant's magnitude).
pub fn scale_of(m: &Matrix) -> f64 {
    (m[0] * m[3] - m[1] * m[2]).abs().sqrt()
}

/// An axis-aligned rectangle, `x0 <= x1`, `y0 <= y1`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x0: f64,
    pub y0: f64,
    pub x1: f64,
    pub y1: f64,
}

impl Rect {
    pub fn new(x0: f64, y0: f64, x1: f64, y1: f64) -> Rect {
        Rect {
            x0: x0.min(x1),
            y0: y0.min(y1),
            x1: x0.max(x1),
            y1: y0.max(y1),
        }
    }

    pub fn empty() -> Rect {
        Rect {
            x0: f64::INFINITY,
            y0: f64::INFINITY,
            x1: f64::NEG_INFINITY,
            y1: f64::NEG_INFINITY,
        }
    }

    pub fn is_empty(&self) -> bool {
        !(self.x0 < self.x1 && self.y0 < self.y1)
    }

    pub fn add(&mut self, p: [f64; 2]) {
        self.x0 = self.x0.min(p[0]);
        self.y0 = self.y0.min(p[1]);
        self.x1 = self.x1.max(p[0]);
        self.y1 = self.y1.max(p[1]);
    }

    pub fn grow(&self, by: f64) -> Rect {
        Rect {
            x0: self.x0 - by,
            y0: self.y0 - by,
            x1: self.x1 + by,
            y1: self.y1 + by,
        }
    }

    pub fn intersects(&self, other: &Rect) -> bool {
        self.x0 < other.x1 && other.x0 < self.x1 && self.y0 < other.y1 && other.y0 < self.y1
    }

    pub fn contains(&self, other: &Rect) -> bool {
        other.x0 >= self.x0 && other.x1 <= self.x1 && other.y0 >= self.y0 && other.y1 <= self.y1
    }

    pub fn corners(&self) -> Quad {
        [
            [self.x0, self.y0],
            [self.x1, self.y0],
            [self.x1, self.y1],
            [self.x0, self.y1],
        ]
    }

    /// The bounding box of `m` applied to this rectangle.
    pub fn transform(&self, m: &Matrix) -> Rect {
        let mut out = Rect::empty();
        for p in self.corners() {
            out.add(apply(m, p[0], p[1]));
        }
        out
    }
}

/// Four corners in order around a convex quadrilateral (a transformed
/// rectangle: a glyph's box or an image's unit square on the page).
pub type Quad = [[f64; 2]; 4];

pub fn quad_bounds(q: &Quad) -> Rect {
    let mut r = Rect::empty();
    for p in q {
        r.add(*p);
    }
    r
}

/// `m` applied to the rectangle (x0, y0)-(x1, y1), corners in order.
pub fn quad_of(m: &Matrix, x0: f64, y0: f64, x1: f64, y1: f64) -> Quad {
    [
        apply(m, x0, y0),
        apply(m, x1, y0),
        apply(m, x1, y1),
        apply(m, x0, y1),
    ]
}

/// Whether a convex quadrilateral and a rectangle overlap with positive
/// area (separating axes: the rectangle's two and the quad's edges).
pub fn quad_meets_rect(q: &Quad, r: &Rect) -> bool {
    let b = quad_bounds(q);
    if !b.intersects(r) {
        return false;
    }
    let rc = r.corners();
    for i in 0..4 {
        let (p, n) = (q[i], q[(i + 1) % 4]);
        let axis = [-(n[1] - p[1]), n[0] - p[0]];
        if axis[0] == 0.0 && axis[1] == 0.0 {
            continue;
        }
        let project = |pt: &[f64; 2]| pt[0] * axis[0] + pt[1] * axis[1];
        let (mut qa, mut qb) = (f64::INFINITY, f64::NEG_INFINITY);
        for pt in q {
            let v = project(pt);
            qa = qa.min(v);
            qb = qb.max(v);
        }
        let (mut ra, mut rb) = (f64::INFINITY, f64::NEG_INFINITY);
        for pt in &rc {
            let v = project(pt);
            ra = ra.min(v);
            rb = rb.max(v);
        }
        if qb <= ra || rb <= qa {
            return false;
        }
    }
    true
}

/// A quad shrunk towards its centre: pulled in by `along` of its extent
/// at each end along the baseline (corners 0 to 1) and by `up` of its
/// extent at the bottom and top (corners 0 to 3).
pub fn inset(q: &Quad, along: f64, up: f64) -> Quad {
    let a = [q[1][0] - q[0][0], q[1][1] - q[0][1]];
    let u = [q[3][0] - q[0][0], q[3][1] - q[0][1]];
    let o = [
        q[0][0] + a[0] * along + u[0] * up,
        q[0][1] + a[1] * along + u[1] * up,
    ];
    let (sa, su) = (1.0 - 2.0 * along, 1.0 - 2.0 * up);
    let a = [a[0] * sa, a[1] * sa];
    let u = [u[0] * su, u[1] * su];
    [
        o,
        [o[0] + a[0], o[1] + a[1]],
        [o[0] + a[0] + u[0], o[1] + a[1] + u[1]],
        [o[0] + u[0], o[1] + u[1]],
    ]
}

/// The rectangles' union as rectangles that do not overlap (vertical
/// strips between every distinct x, merged runs of y in each), so an
/// even-odd path of them has no holes where two overlapped.
pub fn disjoint_union(rects: &[Rect]) -> Vec<Rect> {
    let rects: Vec<Rect> = rects.iter().filter(|r| !r.is_empty()).copied().collect();
    let mut xs: Vec<f64> = rects.iter().flat_map(|r| [r.x0, r.x1]).collect();
    xs.sort_by(f64::total_cmp);
    xs.dedup();
    let mut strips: Vec<Rect> = Vec::new();
    for w in xs.windows(2) {
        let (a, b) = (w[0], w[1]);
        let mut spans: Vec<(f64, f64)> = rects
            .iter()
            .filter(|r| r.x0 <= a && r.x1 >= b)
            .map(|r| (r.y0, r.y1))
            .collect();
        spans.sort_by(|p, q| p.0.total_cmp(&q.0));
        let mut merged: Vec<(f64, f64)> = Vec::new();
        for (y0, y1) in spans {
            match merged.last_mut() {
                Some(last) if y0 <= last.1 => last.1 = last.1.max(y1),
                _ => merged.push((y0, y1)),
            }
        }
        for (y0, y1) in merged {
            // Join with the strip to the left when it is the same span.
            if let Some(prev) = strips
                .iter_mut()
                .find(|s| s.x1 == a && s.y0 == y0 && s.y1 == y1)
            {
                prev.x1 = b;
            } else {
                strips.push(Rect {
                    x0: a,
                    y0,
                    x1: b,
                    y1,
                });
            }
        }
    }
    strips
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inverse_round_trips() {
        let m = [2.0, 1.0, -1.0, 3.0, 10.0, 20.0];
        let i = invert(&m).unwrap();
        let p = apply(&m, 3.0, 4.0);
        let back = apply(&i, p[0], p[1]);
        assert!((back[0] - 3.0).abs() < 1e-9 && (back[1] - 4.0).abs() < 1e-9);
    }

    #[test]
    fn rotated_quad_overlap() {
        let r = Rect::new(0.0, 0.0, 10.0, 10.0);
        // A diamond whose bounding box overlaps the square's corner but
        // which does not.
        let q = [[12.0, 5.0], [17.0, 10.0], [12.0, 15.0], [7.0, 10.0]];
        assert!(!quad_meets_rect(
            &[[11.0, 12.0], [14.0, 9.0], [17.0, 12.0], [14.0, 15.0]],
            &r
        ));
        assert!(quad_meets_rect(&q, &r));
        // Touching edges is not overlap.
        assert!(!quad_meets_rect(
            &Rect::new(10.0, 0.0, 20.0, 10.0).corners(),
            &r
        ));
    }

    #[test]
    fn union_has_no_overlaps() {
        let u = disjoint_union(&[
            Rect::new(0.0, 0.0, 10.0, 10.0),
            Rect::new(5.0, 5.0, 15.0, 15.0),
        ]);
        let area: f64 = u.iter().map(|r| (r.x1 - r.x0) * (r.y1 - r.y0)).sum();
        assert!((area - 175.0).abs() < 1e-9);
        for (i, a) in u.iter().enumerate() {
            for b in &u[i + 1..] {
                assert!(!a.intersects(b));
            }
        }
    }
}
