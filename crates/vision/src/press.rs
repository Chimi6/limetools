//! Press on a thing in a picture, get its mask. Runs MagicTouch v1
//! (Google, Apache-2.0): 512 x 512, RGB in 0..1 and a fourth channel that is
//! 1 in a small disc round the press.

use crate::format::{Net, Op, Shape};
use crate::image::Scaler;
use crate::{Error, Runner};

/// The network's side.
pub const SIDE: usize = 512;
/// The disc's radius, as a share of the side.
const DISC: f32 = 0.012;

pub struct Press {
    runner: Runner,
    /// The picture at the network's size.
    small: Scaler,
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
        let ends = matches!(net.ops[net.outputs[0] - 1], Op::Sigmoid { .. });
        if net.shapes[0] != want(4) || net.outputs.len() != 1 || net.output(0) != want(1) || !ends {
            return Err(Error::BadModel("not a press network"));
        }
        Ok(Press {
            runner: Runner::new(&net)?,
            small: Scaler::new(SIDE, SIDE),
            out: Vec::new(),
        })
    }

    /// Bytes held between runs.
    pub fn bytes(&self) -> usize {
        self.runner.bytes() + self.small.bytes() + 4 * self.out.capacity()
    }

    /// Takes the picture that will be pressed on: RGBA, not premultiplied.
    /// It is squeezed to the network's square; clear pixels count as white.
    pub fn picture(&mut self, rgba: &[u8], w: usize, h: usize) -> Result<(), Error> {
        crate::check(rgba, w, h)?;
        self.small.scale(rgba, w, h);
        Ok(())
    }

    /// The mask of the thing at (x, y), both in 0..1: `SIDE * SIDE` bytes.
    pub fn at(&mut self, x: f32, y: f32) -> Result<Vec<u8>, Error> {
        let inside = |v: f32| (0.0..=1.0).contains(&v);
        if self.small.rgb.is_empty() || !inside(x) || !inside(y) {
            return Err(Error::BadInput);
        }
        let (px, py, r) = (x * SIDE as f32, y * SIDE as f32, DISC * SIDE as f32);
        let small = &self.small.rgb;
        let mut fill = |row: usize, to: &mut [f32]| {
            let from = &small[row * SIDE * 3..(row + 1) * SIDE * 3];
            let dy = row as f32 + 0.5 - py;
            for (i, (o, c)) in to.chunks_exact_mut(4).zip(from.chunks_exact(3)).enumerate() {
                o[..3].copy_from_slice(c);
                let dx = i as f32 + 0.5 - px;
                o[3] = if dx * dx + dy * dy < r * r { 1.0 } else { 0.0 };
            }
        };
        self.runner.run(&mut fill);
        self.runner.read(0, &mut self.out);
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
