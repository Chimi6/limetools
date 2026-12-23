//! # vision
//!
//! Small vision networks on the CPU, from scratch, on the kernels of the
//! `matte` crate. This version has one job, [`Press`]: given a picture and
//! the point somebody pressed, the mask of the thing under it.
//!
//! ```no_run
//! # fn main() -> Result<(), vision::Error> {
//! # let (file, rgba, w, h) = (Vec::new(), Vec::new(), 1, 1);
//! let mut press = vision::Press::new(&file)?; // a .ltnet file from convert.mjs
//! let mask = press.run(&rgba, w, h, 0.5, 0.4)?; // 512 x 512 bytes
//! # Ok(()) }
//! ```
//!
//! A model file is untrusted input. [`format::Net::parse`] checks every
//! index and size, works out every shape itself, and bounds the memory and
//! the arithmetic a file can ask for before anything of that size is made.

pub mod format;
pub mod plan;
pub mod press;
pub mod run;
#[cfg(feature = "testkit")]
pub mod testkit;

pub use format::Net;
pub use press::Press;
pub use run::Runner;

/// What can go wrong.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// The model file is not one this runtime reads; says what is wrong.
    BadModel(&'static str),
    /// The pixels do not match the size given, or the point is not in 0..1.
    BadInput,
    /// Memory could not be had.
    OutOfMemory,
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Error::BadModel(why) => write!(f, "bad model: {why}"),
            Error::BadInput => f.write_str("the pixels or the point do not match the size given"),
            Error::OutOfMemory => f.write_str("out of memory"),
        }
    }
}

impl std::error::Error for Error {}
