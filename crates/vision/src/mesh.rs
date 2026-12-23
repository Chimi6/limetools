//! 478 points on one face. Runs MediaPipe's Face Mesh V2 (Google,
//! Apache-2.0): 256 x 256, RGB in 0..1, the face upright in the square.

use crate::format::{Net, Shape};
use crate::image::{Square, cut};
use crate::{Error, Runner, check};

pub const SIDE: usize = 256;
pub const POINTS: usize = 478;
/// The outer corners of the eyes.
const EYES: (usize, usize) = (33, 263);

pub struct Mesh {
    runner: Runner,
    rgb: Vec<f32>,
    raw: Vec<f32>,
    flag: Vec<f32>,
    /// Of the last run: x and y in the picture's pixels, and z on the same
    /// scale, less is nearer.
    pub points: Vec<[f32; 3]>,
    /// How sure it is that the square held a face, 0..1.
    pub score: f32,
    /// Where to look for this face in the next frame.
    pub next: Square,
}

impl Mesh {
    /// Takes a `.ltnet` file and keeps what it needs of it.
    pub fn new(file: &[u8]) -> Result<Mesh, Error> {
        let net = Net::parse(file)?;
        let one = |c| Shape { h: 1, w: 1, c };
        let input = Shape {
            h: SIDE,
            w: SIDE,
            c: 3,
        };
        // Points, then the score before the logistic function; the file may
        // have more.
        if net.shapes[0] != input
            || net.outputs.len() < 2
            || net.output(0) != one(POINTS * 3)
            || net.output(1) != one(1)
        {
            return Err(Error::BadModel("not a face mesh network"));
        }
        Ok(Mesh {
            runner: Runner::new(&net)?,
            rgb: vec![0.0; SIDE * SIDE * 3],
            raw: Vec::new(),
            flag: Vec::new(),
            points: Vec::new(),
            score: 0.0,
            next: Square::default(),
        })
    }

    /// Bytes held between runs.
    pub fn bytes(&self) -> usize {
        let buffers = self.rgb.len() + self.raw.capacity() + 3 * self.points.capacity();
        self.runner.bytes() + 4 * buffers
    }

    /// Finds the points of the face in `square` of an RGBA picture.
    pub fn run(&mut self, rgba: &[u8], w: usize, h: usize, square: &Square) -> Result<(), Error> {
        check(rgba, w, h)?;
        let good = [square.cx, square.cy, square.side, square.turn];
        if !good.iter().all(|v| v.is_finite()) || square.side < 1.0 {
            return Err(Error::BadInput);
        }
        cut(rgba, w, h, square, SIDE, false, &mut self.rgb);
        let rgb = &self.rgb;
        self.runner.run(&mut |y, to| {
            to.copy_from_slice(&rgb[y * SIDE * 3..(y + 1) * SIDE * 3]);
        });
        self.runner.read(0, &mut self.raw);
        self.runner.read(1, &mut self.flag);
        self.score = 1.0 / (1.0 + (-self.flag[0].clamp(-100.0, 100.0)).exp());
        let k = 1.0 / SIDE as f32;
        self.points.clear();
        self.points.extend(self.raw.chunks_exact(3).map(|p| {
            let (x, y) = square.at(p[0] * k, p[1] * k);
            [x, y, p[2] * k * square.side]
        }));
        self.next = around(&self.points);
        Ok(())
    }
}

/// The box of all points, half as large again on its longer side, turned
/// with the eyes.
fn around(points: &[[f32; 3]]) -> Square {
    let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
    for p in points {
        for k in 0..2 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    let (a, b) = (points[EYES.0], points[EYES.1]);
    Square {
        cx: (lo[0] + hi[0]) / 2.0,
        cy: (lo[1] + hi[1]) / 2.0,
        side: 1.5 * (hi[0] - lo[0]).max(hi[1] - lo[1]),
        turn: (b[1] - a[1]).atan2(b[0] - a[0]),
    }
}
