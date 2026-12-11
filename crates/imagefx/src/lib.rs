//! Colour quantisation, dithering, animated GIF and APNG encoding and
//! decoding, and PNG, written from scratch.
//!
//! ```
//! use imagefx::{AnimEncoder, AnimOptions};
//! let (w, h) = (32u16, 16u16);
//! let mut gif = AnimEncoder::new(AnimOptions { width: w, height: h, ..Default::default() });
//! for t in 0..3u8 {
//!     let frame: Vec<u8> = (0..w as usize * h as usize)
//!         .flat_map(|i| [(i % 256) as u8, t * 80, 128, 255])
//!         .collect();
//!     gif.push(&frame, 100);
//! }
//! let bytes = gif.finish();
//! assert!(bytes.starts_with(b"GIF89a"));
//! ```
//!
//! The parts, each with the details in its source:
//!
//! - `histogram`: the colours of one image or many frames, at full
//!   precision until there are too many, with exact mean colours.
//! - `quantize`: up to 256 colours chosen in Oklab by variance-minimising
//!   splits, refined by k-means; exact when there are few enough colours.
//! - `remap`: pixels to palette indices through a cached exact nearest-
//!   colour search, with Floyd–Steinberg, Atkinson, Bayer or blue-noise
//!   dithering, and, for animations, temporal stability (keep what is on
//!   screen when it is good enough).
//! - `gif` and `lzw`: the GIF89a writer, frame by frame, writing only
//!   changed rectangles, with a trie-based LZW.
//! - `anim`: all of it for RGBA frames.
//! - `deflate` and `inflate`: DEFLATE and zlib both ways, with effort
//!   levels up to optimal parsing.
//! - `png`: a lossless PNG and APNG encoder (palette with `tRNS`, grey,
//!   RGB, RGBA; frame-difference optimisation with the APNG disposal and
//!   blend operations).
//! - `gifdec`, `pngdec` and `decode`: GIF, PNG and APNG decoders that
//!   composite frames as browsers do, robust to broken files.
//! - `codec`: the one door to the file formats (GIF, PNG, APNG). They are
//!   TEMPORARY(sublime): Sublime will own them, and this seam is where its
//!   codecs will plug in.
//!
//! The crate is `no_std` (it needs `alloc`) and has no dependencies.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;
#[cfg(any(test, feature = "testkit"))]
extern crate std;

pub mod anim;
pub mod codec;
pub mod color;
pub mod decode;
pub mod deflate;
pub mod dither;
pub mod gif;
pub mod gifdec;
pub mod histogram;
pub mod inflate;
pub mod lzw;
mod math;
pub mod palette;
pub mod png;
pub mod pngdec;
pub mod quantize;
pub mod remap;
mod sort;
#[cfg(any(test, feature = "testkit"))]
pub mod testkit;

pub use anim::{AnimEncoder, AnimOptions, PaletteMode};
pub use codec::{DecodeError, Decoder, FrameMeta, Kind};
pub use codec::{GifEncoder, GifOptions};
pub use codec::{PngEncoder, PngOptions, PngPalette, encode_png};
pub use dither::Dither;
pub use histogram::Histogram;
pub use palette::Palette;
pub use quantize::{QuantizeOptions, quantize};
pub use remap::{CLEAR, KEEP, RemapOptions, Remapper, Temporal};

use alloc::vec;
use alloc::vec::Vec;
use color::Srgb;

/// A palette-indexed image.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Indexed {
    /// The colours; when `transparent` is set, its entry is the last one.
    pub palette: Vec<[u8; 3]>,
    /// One index a pixel.
    pub indices: Vec<u8>,
    /// The index of transparent pixels (alpha below 128), if there were any.
    pub transparent: Option<u8>,
    /// Every colour of the image is in the palette (nothing was lost).
    pub exact: bool,
}

/// Quantises one RGBA image (`width * height * 4` bytes) to at most
/// `options.max_colors` colours (one fewer when it has transparent pixels).
pub fn quantize_rgba(
    rgba: &[u8],
    width: usize,
    height: usize,
    options: &QuantizeOptions,
    remap: &RemapOptions,
) -> Indexed {
    let n = width * height;
    assert!(rgba.len() >= n * 4, "image smaller than width * height * 4");
    let srgb = Srgb::new();
    let mut hist = Histogram::new(options.histogram_limit());
    hist.add_rgba(&rgba[..n * 4], 1);
    let mut q = *options;
    if hist.has_transparent() {
        q.max_colors = q.max_colors.clamp(2, 256) - 1;
    }
    let (palette, exact) = quantize(&hist, &q, &srgb);
    let mut remapper = Remapper::new(palette, exact, options.speed <= 2);
    finish_indexed(&mut remapper, rgba, width, height, remap)
}

/// Remaps one RGBA image to a given palette (at most 256 colours, 255 if
/// the image has transparent pixels; the transparent index is then
/// `palette.len()`). Pixels whose colour is in the palette map to it
/// exactly when `remap.dither` is `None`.
pub fn remap_rgba(
    rgba: &[u8],
    width: usize,
    height: usize,
    palette: &[[u8; 3]],
    remap: &RemapOptions,
) -> Indexed {
    let n = width * height;
    assert!(rgba.len() >= n * 4, "image smaller than width * height * 4");
    let palette = Palette::new(palette, &Srgb::new());
    let exact = remap.dither == Dither::None;
    let mut remapper = Remapper::new(palette, exact, false);
    finish_indexed(&mut remapper, rgba, width, height, remap)
}

fn finish_indexed(
    remapper: &mut Remapper,
    rgba: &[u8],
    width: usize,
    height: usize,
    remap: &RemapOptions,
) -> Indexed {
    let n = width * height;
    let mut codes = vec![0u16; n];
    remapper.remap(rgba, width, height, remap, None, &mut codes);
    let mut palette = remapper.palette().colors().to_vec();
    let has_clear = codes.contains(&CLEAR);
    let transparent = if has_clear && palette.len() < 256 {
        palette.push([0, 0, 0]);
        Some((palette.len() - 1) as u8)
    } else {
        None
    };
    let t = transparent.unwrap_or(0);
    let indices: Vec<u8> = codes
        .iter()
        .map(|&c| if c == CLEAR { t } else { c as u8 })
        .collect();
    let exact = codes
        .iter()
        .zip(rgba.chunks_exact(4))
        .all(|(&c, p)| c == CLEAR || palette[c as usize] == [p[0], p[1], p[2]]);
    Indexed {
        palette,
        indices,
        transparent,
        exact,
    }
}
