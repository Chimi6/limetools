//! The codec seam: everything that reads or writes a GIF, PNG or APNG file
//! is reached through here, and nothing else in the crate or the
//! WebAssembly module names the codec modules directly.
//!
//! TEMPORARY(sublime): file formats belong to Sublime, the owner's
//! converter (github.com/Chimi6/Sublime), as PDF does for the pdf module:
//! Sublime will own animated GIF and APNG decoding and encoding (frames,
//! timing, disposal, palettes) behind its `images` feature, and imagefx
//! will depend on it and keep the editor side (quantising, dithering,
//! palette-exact frames for Pixel Studio, frame tools). Until Sublime ships
//! that API, these codecs are ours, written from scratch: `gif` and `lzw`
//! (writer), `gifdec` (reader), `png` (PNG and APNG writer), `pngdec`
//! (reader), `deflate` and `inflate` (zlib), `decode` (one reader for all
//! three). When Sublime's API exists, this module re-exports adapters over
//! it with the same names and those modules go; `AnimEncoder`, the
//! WebAssembly exports and `imagefx.js` (`createIndexedGif`,
//! `createApng`, `decode` and its raw frames) do not change.

pub use crate::decode::{DecodeError, Decoder, FrameMeta, Kind};
pub use crate::gif::{GifEncoder, GifOptions};
pub use crate::png::{PngEncoder, PngOptions, PngPalette, encode_png};
