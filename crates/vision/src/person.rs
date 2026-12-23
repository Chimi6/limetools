//! The people in a picture, as a mask. Runs MediaPipe's selfie segmenter,
//! landscape (Google, Apache-2.0): 256 x 144, RGB in 0..1.

use crate::format::{Net, Op, Shape};
use crate::image::Scaler;
use crate::{Error, Runner, check};

pub const WIDTH: usize = 256;
pub const HEIGHT: usize = 144;

pub struct Person {
    runner: Runner,
    small: Scaler,
    out: Vec<f32>,
}

impl Person {
    /// Takes a `.ltnet` file and keeps what it needs of it.
    pub fn new(file: &[u8]) -> Result<Person, Error> {
        let net = Net::parse(file)?;
        let want = |c| Shape {
            h: HEIGHT,
            w: WIDTH,
            c,
        };
        let ends = matches!(net.ops[net.outputs[0] - 1], Op::Sigmoid { .. });
        if net.shapes[0] != want(3) || net.outputs.len() != 1 || net.output(0) != want(1) || !ends {
            return Err(Error::BadModel("not a person network"));
        }
        Ok(Person {
            runner: Runner::new(&net)?,
            small: Scaler::new(WIDTH, HEIGHT),
            out: Vec::new(),
        })
    }

    /// Bytes held between runs.
    pub fn bytes(&self) -> usize {
        self.runner.bytes() + self.small.bytes() + 4 * self.out.capacity()
    }

    /// The mask of the people in an RGBA picture, which is squeezed to the
    /// network's size: `WIDTH * HEIGHT` bytes into `mask`.
    pub fn run(
        &mut self,
        rgba: &[u8],
        w: usize,
        h: usize,
        mask: &mut Vec<u8>,
    ) -> Result<(), Error> {
        check(rgba, w, h)?;
        self.small.scale(rgba, w, h);
        let rgb = &self.small.rgb;
        let mut fill = |y: usize, to: &mut [f32]| {
            to.copy_from_slice(&rgb[y * WIDTH * 3..(y + 1) * WIDTH * 3]);
        };
        self.runner.run(&mut fill);
        self.runner.read(0, &mut self.out);
        mask.clear();
        // `as` holds a value that is not a number, or out of range, to 0..255.
        mask.extend(self.out.iter().map(|&v| (v * 255.0 + 0.5) as u8));
        Ok(())
    }
}
