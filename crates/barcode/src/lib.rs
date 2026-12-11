//! A one-dimensional barcode decoder, written from scratch.
//!
//! Reads EAN-13, EAN-8, UPC-A, UPC-E, Code 128, Code 39, ITF (Interleaved
//! 2 of 5) and Codabar from 8-bit RGBA or grayscale pixels, in any
//! orientation, several to an image.
//!
//! ```
//! use barcode::{decode_rgba, Options};
//! let (width, height) = (4, 4);
//! let rgba = vec![255u8; width * height * 4];
//! let found = decode_rgba(&rgba, width, height, &Options::default());
//! assert!(found.is_empty());
//! ```
//!
//! How it works, in four steps (each source module has the details):
//!
//! 1. `image`: RGBA to luma, once per frame.
//! 2. `locate`: the image is cut into tiles and each tile's gradient
//!    structure tensor says whether it holds many parallel edges and at
//!    which angle. Neighbouring tiles that agree are joined into candidate
//!    regions, so the scan direction of every barcode is known before any
//!    line is read, whatever its rotation.
//! 3. `scan`: lines are sampled across each region (and, when the
//!    locator finds nothing decodable, across the whole image at fixed
//!    angles). Each line becomes a list of bar and space widths with
//!    sub-pixel edges, from a threshold that follows the local contrast
//!    along the line, so uneven lighting and blur are handled per edge.
//! 4. `decode`: each symbology reads the widths in both directions
//!    (upside-down codes read backwards), with edge-to-similar-edge
//!    measurements where the symbology allows them. Results from many lines
//!    are merged, and a symbology without a mandatory check digit needs two
//!    lines that agree.
//!
//! The crate is `no_std` (it needs `alloc`) and has no dependencies.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;
#[cfg(any(test, feature = "testkit"))]
extern crate std;

mod collect;
mod decode;
#[cfg(feature = "encode")]
pub mod encode;
mod image;
mod locate;
mod math;
mod qr;
mod scan;
#[cfg(any(test, feature = "testkit"))]
pub mod testkit;

#[cfg(feature = "encode")]
pub use encode::EncodeError;
pub use qr::symbol::Ec;

use alloc::string::String;
use alloc::vec::Vec;

/// A barcode symbology. Names follow the Shape Detection API's
/// `BarcodeDetector` (`ean_13`, `code_128`, ...).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Format {
    Ean13,
    Ean8,
    UpcA,
    UpcE,
    Code128,
    Code39,
    Itf,
    Codabar,
    QrCode,
}

impl Format {
    /// Every format, in the order of their bits in [`Formats`].
    pub const ALL: [Format; 9] = [
        Format::Ean13,
        Format::Ean8,
        Format::UpcA,
        Format::UpcE,
        Format::Code128,
        Format::Code39,
        Format::Itf,
        Format::Codabar,
        Format::QrCode,
    ];

    /// The `BarcodeDetector` name: `ean_13`, `ean_8`, `upc_a`, `upc_e`,
    /// `code_128`, `code_39`, `itf`, `codabar`, `qr_code`.
    pub fn name(self) -> &'static str {
        match self {
            Format::Ean13 => "ean_13",
            Format::Ean8 => "ean_8",
            Format::UpcA => "upc_a",
            Format::UpcE => "upc_e",
            Format::Code128 => "code_128",
            Format::Code39 => "code_39",
            Format::Itf => "itf",
            Format::Codabar => "codabar",
            Format::QrCode => "qr_code",
        }
    }

    /// The format for a `BarcodeDetector` name, or `None`.
    pub fn from_name(name: &str) -> Option<Format> {
        Format::ALL.into_iter().find(|f| f.name() == name)
    }

    fn bit(self) -> u16 {
        1 << (self as u16)
    }

    /// Whether the symbology itself guards against misreads (a mandatory
    /// check digit, or one that is part of the standard's structure). The
    /// others need agreement between two scan lines before a result is
    /// reported.
    fn self_checking(self) -> bool {
        matches!(
            self,
            Format::Ean13
                | Format::Ean8
                | Format::UpcA
                | Format::UpcE
                | Format::Code128
                | Format::QrCode
        )
    }
}

/// A set of formats, as a bit mask over [`Format::ALL`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Formats(pub u16);

impl Formats {
    /// Every supported format.
    pub const ALL: Formats = Formats(0x1ff);

    /// No format.
    pub const NONE: Formats = Formats(0);

    pub fn contains(self, format: Format) -> bool {
        self.0 & format.bit() != 0
    }

    #[must_use]
    pub fn with(self, format: Format) -> Formats {
        Formats(self.0 | format.bit())
    }

    /// Any of the one-dimensional formats.
    fn any_linear(self) -> bool {
        self.0 & 0xff != 0
    }

    fn any_upc_ean(self) -> bool {
        self.contains(Format::Ean13)
            || self.contains(Format::Ean8)
            || self.contains(Format::UpcA)
            || self.contains(Format::UpcE)
    }
}

impl Default for Formats {
    fn default() -> Self {
        Formats::ALL
    }
}

impl FromIterator<Format> for Formats {
    fn from_iter<I: IntoIterator<Item = Format>>(iter: I) -> Self {
        iter.into_iter().fold(Formats::NONE, Formats::with)
    }
}

/// What to look for and how hard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    /// The formats to report. Fewer formats is a little faster and can only
    /// lower the chance of a misread.
    pub formats: Formats,
    /// Spend more time: more candidate regions, scan lines at eight angles
    /// over the whole image when the regions give nothing, and a second
    /// pass at slightly turned angles. For still images; a live camera
    /// frame should leave it off and rely on the next frame.
    pub try_harder: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            formats: Formats::ALL,
            try_harder: false,
        }
    }
}

/// A point in pixel coordinates (x right, y down, origin at the top-left
/// corner of the top-left pixel).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}

/// One decoded barcode.
#[derive(Clone, Debug, PartialEq)]
pub struct Barcode {
    pub format: Format,
    /// The decoded text. EAN/UPC: the digits with the check digit (UPC-E as
    /// its eight digits). Code 128: the data with FNC1 after the first
    /// position as ASCII GS (29), bytes above 127 read as Latin-1. Code 39:
    /// the data without the `*` start and stop (no check digit or Full
    /// ASCII interpretation is applied). Codabar: the data without its
    /// start and stop letters.
    pub text: String,
    /// The decoded bytes (the same as `text` for every format but Code 128
    /// with characters above 127).
    pub bytes: Vec<u8>,
    /// Code 128 only: the symbol began with FNC1 (a GS1-128 code).
    pub gs1: bool,
    /// The barcode's corners, in the direction it reads: start of the first
    /// scan line that read it, end of that line, end of the last line, start
    /// of the last line. From the scan lines, so it spans the bars (guards
    /// included) and the height the lines covered, not the quiet zones.
    pub corners: [Point; 4],
    /// How many scan lines read it. More lines, more certainty. 1 for a
    /// QR code.
    pub lines: u32,
    /// QR codes: what the symbol said about itself.
    pub qr: Option<QrInfo>,
}

/// The details of a QR symbol.
#[derive(Clone, Debug, PartialEq)]
pub struct QrInfo {
    /// 1 to 40.
    pub version: u8,
    /// Error correction level: `L`, `M`, `Q` or `H`.
    pub ec: char,
    /// Data mask, 0 to 7.
    pub mask: u8,
    /// Read transposed: printed mirrored, or seen through the back.
    pub mirrored: bool,
    /// Light modules on a dark ground.
    pub inverted: bool,
    /// Structured append: index of this symbol, count of symbols, parity.
    pub sequence: Option<(u8, u8, u8)>,
    /// The character set of each run of [`Barcode::bytes`]: `(label,
    /// start, end)`, labels as `TextDecoder` takes them (`latin1` for
    /// ISO-8859-1 proper). [`Barcode::text`] is exact for `utf-8` and
    /// `latin1`; other sets (Shift JIS for Kanji, ECI-named sets) are in
    /// it as ISO-8859-1 for a host to decode.
    pub chunks: Vec<(&'static str, usize, usize)>,
    /// Codewords Reed-Solomon corrected.
    pub corrected: u32,
}

impl Barcode {
    /// The axis-aligned box around [`Barcode::corners`]: `(x, y, width,
    /// height)`.
    pub fn bbox(&self) -> (f32, f32, f32, f32) {
        let mut min = self.corners[0];
        let mut max = self.corners[0];
        for p in &self.corners[1..] {
            min.x = min.x.min(p.x);
            min.y = min.y.min(p.y);
            max.x = max.x.max(p.x);
            max.y = max.y.max(p.y);
        }
        (min.x, min.y, max.x - min.x, max.y - min.y)
    }
}

/// A decoder that keeps its buffers between frames: for a camera, make one
/// and call it for every frame, so no frame allocates a new image.
#[derive(Default)]
pub struct Decoder {
    gray: Vec<u8>,
    work: collect::Workspace,
    qr: qr::Workspace,
}

impl Decoder {
    pub fn new() -> Decoder {
        Decoder::default()
    }

    /// Decodes 8-bit RGBA pixels, row by row from the top, `width * height *
    /// 4` bytes (an `ImageData`'s `data`). Alpha is ignored. A buffer of the
    /// wrong size gives no results.
    pub fn decode_rgba(
        &mut self,
        rgba: &[u8],
        width: usize,
        height: usize,
        options: &Options,
    ) -> Vec<Barcode> {
        let Some(len) = width.checked_mul(height) else {
            return Vec::new();
        };
        if len.checked_mul(4) != Some(rgba.len()) {
            return Vec::new();
        }
        let mut gray = core::mem::take(&mut self.gray);
        image::rgba_to_luma(rgba, &mut gray);
        let found = self.decode_luma(&gray, width, height, options);
        self.gray = gray;
        found
    }

    /// Decodes 8-bit grayscale pixels, `width * height` bytes.
    pub fn decode_luma(
        &mut self,
        gray: &[u8],
        width: usize,
        height: usize,
        options: &Options,
    ) -> Vec<Barcode> {
        if width.checked_mul(height) != Some(gray.len()) || width < 8 || height < 1 {
            return Vec::new();
        }
        if width > i32::MAX as usize / 4 || height > i32::MAX as usize / 4 {
            return Vec::new();
        }
        let img = image::Gray {
            data: gray,
            width,
            height,
        };
        let mut found = if options.formats.any_linear() {
            collect::run(&img, options, &mut self.work)
        } else {
            Vec::new()
        };
        if options.formats.contains(Format::QrCode) {
            found.extend(qr::run(&img, options, &mut self.qr));
        }
        found
    }
}

/// Decodes 8-bit RGBA pixels (see [`Decoder::decode_rgba`]).
pub fn decode_rgba(rgba: &[u8], width: usize, height: usize, options: &Options) -> Vec<Barcode> {
    Decoder::new().decode_rgba(rgba, width, height, options)
}

/// Decodes 8-bit grayscale pixels (see [`Decoder::decode_luma`]).
pub fn decode_luma(gray: &[u8], width: usize, height: usize, options: &Options) -> Vec<Barcode> {
    Decoder::new().decode_luma(gray, width, height, options)
}
