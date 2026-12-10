//! # matte
//!
//! A small neural-network runtime for image matting, written from scratch:
//! it runs IS-Net (Qin et al., "Highly Accurate Dichotomous Image
//! Segmentation", ECCV 2022) and models built from the same few operators
//! (convolutions with ReLU, 2x2 max-pooling, bilinear resizing, channel
//! concatenation, addition, a sigmoid), from fp16 weights in its own small
//! format (`format`), on the CPU with SIMD and threads.
//!
//! ```no_run
//! # fn main() -> Result<(), matte::Error> {
//! # let (bytes, rgba, w, h) = (Vec::new(), Vec::new(), 1, 1);
//! let model = matte::Model::parse(bytes)?; // a .matte file from convert.mjs
//! let mut session = matte::Session::new(model, 4); // 4 threads
//! let alpha = session.mask_rgba(&rgba, w, h, 0, &mut |done, total| true)?;
//! # Ok(()) }
//! ```
//!
//! How it is fast: tensors are NHWC with zero borders, so a 3x3
//! convolution reads each tap's input channels contiguously with no
//! bounds checks; most convolutions run as Winograd F(4x4, 3x3), the rest
//! as an implicit GEMM, both on one register-blocked micro-kernel; a
//! concatenation read only by convolutions is never copied; tensors share
//! one arena, placed by lifetime. `crates/matte/README.md` has the design
//! and the measurements.

pub mod f16;
pub mod format;
pub mod image;
pub mod kernels;
pub mod plan;
pub mod pool;
pub mod session;
pub mod simd;
#[cfg(feature = "testkit")]
pub mod testkit;

pub use format::Model;
pub use session::Session;

/// What can go wrong.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// The model file is not one this runtime reads; says what is wrong.
    BadModel(&'static str),
    /// The pixels do not match the size given.
    BadInput,
    /// The input is too small for the model's downsampling.
    TooSmall,
    /// Memory for the tensors could not be had.
    OutOfMemory,
    /// The progress callback asked to stop.
    Cancelled,
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Error::BadModel(why) => write!(f, "bad model: {why}"),
            Error::BadInput => f.write_str("the pixels do not match the size given"),
            Error::TooSmall => f.write_str("the input is too small for the model"),
            Error::OutOfMemory => f.write_str("out of memory"),
            Error::Cancelled => f.write_str("cancelled"),
        }
    }
}

impl std::error::Error for Error {}
