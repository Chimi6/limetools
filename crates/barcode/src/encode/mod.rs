//! Barcode and QR code encoding, written from scratch.
//!
//! - [`qr`]: QR codes, versions 1 to 40 and levels L, M, Q and H, from text
//!   in the fewest bits any mix of numeric, alphanumeric, byte and Kanji
//!   segments can take (an exact dynamic programme, not a heuristic), with
//!   ECI, the standard's mask penalties or a fixed mask, and every module
//!   labelled with what it is (finder, alignment, timing, ...) so a
//!   renderer can style them.
//! - [`linear`]: EAN-13, EAN-8, UPC-A, UPC-E, Code 128 (the fewest symbol
//!   characters over sets A, B and C, GS1-128), Code 39 (check character,
//!   Full ASCII), ITF and Codabar, as bar and space widths in modules.
//!
//! Every symbol this module writes is read back by the crate's own decoder
//! in the tests, and by zxing-cpp at test time (`bench/encode.py`).

pub mod linear;
pub mod qr;

pub use linear::{Linear, LinearOptions, encode_linear};
pub use qr::{
    Kind, QrCode, QrOptions, Segment, encode_qr, encode_qr_bytes, encode_qr_segments,
    encode_qr_utf8,
};

/// Why a symbol could not be written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EncodeError {
    /// More data than the largest symbol allowed holds.
    TooLong,
    /// A character the format cannot hold, a wrong length, or a check
    /// digit that does not match.
    Invalid,
}

impl EncodeError {
    pub fn message(self) -> &'static str {
        match self {
            EncodeError::TooLong => "too much data for the symbol",
            EncodeError::Invalid => "the text cannot be written in this format",
        }
    }
}
