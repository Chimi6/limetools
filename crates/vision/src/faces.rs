//! Where faces are in a picture. Runs MediaPipe's BlazeFace (Google,
//! Apache-2.0), one network or both: the short-range one sees 128 x 128 and
//! finds faces that fill a good part of the picture, turned ones too; the
//! full-range one sees 192 x 192 and finds small ones. RGB in -1..1, the
//! picture whole, with black beside it.
//!
//! Both give, for each of their places, a box and six points as offsets
//! from the place, in their own pixels, and a score before the logistic
//! function.

use crate::format::{Net, Shape};
use crate::image::{Square, cut};
use crate::{Error, Runner, check};

/// The most faces given.
pub const MOST: usize = 16;
/// Boxes that share more than this of their joint area are one face.
const SAME: f32 = 0.3;

/// A face, in the picture's pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Face {
    pub score: f32,
    /// The box's middle and size.
    pub cx: f32,
    pub cy: f32,
    pub w: f32,
    pub h: f32,
    /// As the viewer sees them: left eye, right eye, nose tip, mouth, left
    /// ear, right ear.
    pub points: [(f32, f32); 6],
}

impl Face {
    /// The square to look for this face's mesh in: its box, half as large
    /// again, turned with the eyes.
    pub fn square(&self) -> Square {
        let (a, b) = (self.points[0], self.points[1]);
        Square {
            cx: self.cx,
            cy: self.cy,
            side: 1.5 * self.w.max(self.h),
            turn: (b.1 - a.1).atan2(b.0 - a.0),
        }
    }

    fn overlap(&self, o: &Face) -> f32 {
        let over = |c: f32, s: f32, d: f32, t: f32| {
            ((c + s / 2.0).min(d + t / 2.0) - (c - s / 2.0).max(d - t / 2.0)).max(0.0)
        };
        let both = over(self.cx, self.w, o.cx, o.w) * over(self.cy, self.h, o.cy, o.h);
        both / (self.w * self.h + o.w * o.h - both).max(1e-9)
    }
}

/// One grid of places: `side` x `side`, `each` boxes a place.
struct Grid {
    side: usize,
    each: usize,
}

struct Finder {
    runner: Runner,
    side: usize,
    grids: Vec<Grid>,
    rgb: Vec<f32>,
    boxes: Vec<f32>,
    scores: Vec<f32>,
    found: Vec<Face>,
}

impl Finder {
    fn new(file: &[u8], side: usize, grids: Vec<Grid>) -> Result<Finder, Error> {
        let net = Net::parse(file)?;
        // The boxes of each grid, then the scores of each.
        let n = grids.len();
        let shape = |g: &Grid, c| Shape {
            h: g.side,
            w: g.side,
            c: g.each * c,
        };
        let input = Shape {
            h: side,
            w: side,
            c: 3,
        };
        let right = net.shapes[0] == input
            && net.outputs.len() == 2 * n
            && grids
                .iter()
                .enumerate()
                .all(|(i, g)| net.output(i) == shape(g, 16) && net.output(n + i) == shape(g, 1));
        if !right {
            return Err(Error::BadModel("not a network for faces at this range"));
        }
        Ok(Finder {
            runner: Runner::new(&net)?,
            side,
            grids,
            rgb: vec![0.0; side * side * 3],
            boxes: Vec::new(),
            scores: Vec::new(),
            found: Vec::new(),
        })
    }

    fn bytes(&self) -> usize {
        let buffers = self.rgb.len() + self.boxes.capacity() + self.scores.capacity();
        self.runner.bytes() + 4 * buffers
    }

    /// Faces of at least `least`, best first, each the mean of the boxes
    /// that agree on it, by their scores.
    fn run(&mut self, rgba: &[u8], w: usize, h: usize, least: f32) -> &[Face] {
        let n = self.side;
        let all = Square {
            cx: w as f32 / 2.0,
            cy: h as f32 / 2.0,
            side: w.max(h) as f32,
            turn: 0.0,
        };
        cut(rgba, w, h, &all, n, true, &mut self.rgb);
        let rgb = &self.rgb;
        self.runner.run(&mut |y, to| {
            for (o, v) in to.iter_mut().zip(&rgb[y * n * 3..]) {
                *o = v * 2.0 - 1.0;
            }
        });
        self.found.clear();
        let k = all.side / n as f32;
        for (i, g) in self.grids.iter().enumerate() {
            self.runner.read(i, &mut self.boxes);
            self.runner.read(self.grids.len() + i, &mut self.scores);
            let step = n as f32 / g.side as f32;
            for (j, (b, s)) in self.boxes.chunks_exact(16).zip(&self.scores).enumerate() {
                let score = 1.0 / (1.0 + (-s.clamp(-100.0, 100.0)).exp());
                // False too for a score that is no number.
                if score.is_nan() || score < least || !b.iter().all(|v| v.is_finite()) {
                    continue;
                }
                let place = j / g.each;
                let ax = ((place % g.side) as f32 + 0.5) * step;
                let ay = ((place / g.side) as f32 + 0.5) * step;
                let on = |x: f32, y: f32| {
                    let (u, v) = ((ax + x) / n as f32, (ay + y) / n as f32);
                    all.at(u, v)
                };
                let (cx, cy) = on(b[0], b[1]);
                let mut points = [(0.0, 0.0); 6];
                for (q, p) in points.iter_mut().enumerate() {
                    *p = on(b[4 + 2 * q], b[5 + 2 * q]);
                }
                self.found.push(Face {
                    score,
                    cx,
                    cy,
                    w: b[2] * k,
                    h: b[3] * k,
                    points,
                });
            }
        }
        join(&mut self.found);
        &self.found
    }
}

/// Boxes on one face become one: the best one's score, and the mean of all
/// of them, weighted by score, for the rest. Best first.
fn join(found: &mut Vec<Face>) {
    found.sort_unstable_by(|a, b| b.score.total_cmp(&a.score));
    let mut kept = 0;
    while kept < found.len() {
        let best = found[kept];
        let mut sum = Face::default();
        // Those that are this face leave the list; the rest keep their order.
        let mut end = kept + 1;
        for i in kept..found.len() {
            let f = found[i];
            if i > kept && f.overlap(&best) <= SAME {
                found[end] = f;
                end += 1;
                continue;
            }
            sum.score += f.score;
            sum.cx += f.cx * f.score;
            sum.cy += f.cy * f.score;
            sum.w += f.w * f.score;
            sum.h += f.h * f.score;
            for (s, p) in sum.points.iter_mut().zip(f.points) {
                *s = (s.0 + p.0 * f.score, s.1 + p.1 * f.score);
            }
        }
        let k = 1.0 / sum.score;
        found[kept] = Face {
            score: best.score,
            cx: sum.cx * k,
            cy: sum.cy * k,
            w: sum.w * k,
            h: sum.h * k,
            points: sum.points.map(|p| (p.0 * k, p.1 * k)),
        };
        found.truncate(end);
        kept += 1;
    }
}

/// Finds faces with whichever networks it was given.
#[derive(Default)]
pub struct Faces {
    near: Option<Finder>,
    far: Option<Finder>,
    all: Vec<Face>,
}

impl Faces {
    /// Takes the short-range network's `.ltnet` file.
    pub fn load_near(&mut self, file: &[u8]) -> Result<(), Error> {
        let grids = vec![Grid { side: 16, each: 2 }, Grid { side: 8, each: 6 }];
        self.near = None;
        self.near = Some(Finder::new(file, 128, grids)?);
        Ok(())
    }

    /// Takes the full-range network's `.ltnet` file.
    pub fn load_far(&mut self, file: &[u8]) -> Result<(), Error> {
        self.far = None;
        self.far = Some(Finder::new(file, 192, vec![Grid { side: 48, each: 1 }])?);
        Ok(())
    }

    /// Bytes held between runs.
    pub fn bytes(&self) -> usize {
        let of = |f: &Option<Finder>| f.as_ref().map_or(0, Finder::bytes);
        of(&self.near) + of(&self.far)
    }

    /// The faces in an RGBA picture that score at least `least` (0..1; 0.5
    /// is usual), best first, at most `MOST`.
    pub fn run(&mut self, rgba: &[u8], w: usize, h: usize, least: f32) -> Result<&[Face], Error> {
        check(rgba, w, h)?;
        if self.near.is_none() && self.far.is_none() {
            return Err(Error::BadModel("none is loaded"));
        }
        self.all.clear();
        for f in [&mut self.near, &mut self.far].into_iter().flatten() {
            self.all.extend_from_slice(f.run(rgba, w, h, least));
        }
        // A face both found is the better score's: the two draw their boxes
        // a little differently, and a mean of them would fit neither.
        self.all
            .sort_unstable_by(|a, b| b.score.total_cmp(&a.score));
        let mut kept = 0;
        for i in 0..self.all.len() {
            let f = self.all[i];
            if self.all[..kept].iter().all(|k| k.overlap(&f) <= SAME) {
                self.all[kept] = f;
                kept += 1;
            }
        }
        self.all.truncate(kept.min(MOST));
        Ok(&self.all)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn face(score: f32, cx: f32, w: f32) -> Face {
        Face {
            score,
            cx,
            cy: 50.0,
            w,
            h: w,
            points: [(cx, 40.0); 6],
        }
    }

    #[test]
    fn boxes_on_one_face_become_one() {
        let mut f = vec![
            face(0.6, 104.0, 40.0),
            face(0.9, 300.0, 50.0),
            face(0.9, 100.0, 40.0),
            face(0.7, 302.0, 50.0),
            face(0.5, 500.0, 30.0),
        ];
        join(&mut f);
        assert_eq!(f.len(), 3);
        assert!((f[0].cx - (300.0 * 0.9 + 302.0 * 0.7) / 1.6).abs() < 1e-3);
        assert!((f[1].cx - (100.0 * 0.9 + 104.0 * 0.6) / 1.5).abs() < 1e-3);
        assert_eq!((f[0].score, f[1].score, f[2].score), (0.9, 0.9, 0.5));
        assert!((f[1].points[3].0 - f[1].cx).abs() < 1e-3);
    }

    #[test]
    fn the_square_turns_with_the_eyes() {
        let mut f = face(1.0, 100.0, 40.0);
        f.points[0] = (90.0, 40.0);
        f.points[1] = (110.0, 60.0);
        let s = f.square();
        assert!((s.turn - core::f32::consts::FRAC_PI_4).abs() < 1e-6 && s.side == 60.0);
    }
}
