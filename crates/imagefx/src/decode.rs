//! One decoder for animated GIF, APNG and PNG: what the file is, its
//! frames composited as browsers show them, and its loop count.
//!
//! TEMPORARY(sublime): a codec; Sublime will own it (see `codec`).

use crate::gifdec::{GifDecoder, GifError};
use crate::pngdec::{PngDecoder, PngError};

/// Why a file could not be read at all.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecodeError {
    /// Neither a GIF nor a PNG.
    Unknown,
    /// The header is missing or impossible.
    BadHeader,
    /// No image in the file.
    NoFrames,
    /// The picture is larger than the limit given.
    TooLarge,
}

/// The kind of file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Gif,
    Png,
}

/// A frame's place and timing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameMeta {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    /// As written in the file (GIF: centiseconds times ten; a delay of 0
    /// stays 0, browsers play it as 100 ms).
    pub delay_ms: u32,
    /// GIF: 0 to 3; APNG: 0 none, 1 background, 2 previous.
    pub dispose: u8,
    /// APNG: 0 source, 1 over. GIF: 1.
    pub blend: u8,
    /// GIF: the transparent index.
    pub transparent: Option<u8>,
}

/// An opened file.
pub enum Decoder {
    Gif(GifDecoder),
    Png(PngDecoder),
}

impl Decoder {
    /// Opens a GIF or PNG/APNG; `max_pixels` bounds the canvas and frames.
    pub fn open(data: &[u8], max_pixels: usize) -> Result<Self, DecodeError> {
        if data.starts_with(b"GIF") {
            return GifDecoder::open(data, max_pixels)
                .map(Decoder::Gif)
                .map_err(|e| match e {
                    GifError::NotGif => DecodeError::Unknown,
                    GifError::NoFrames => DecodeError::NoFrames,
                    GifError::TooLarge => DecodeError::TooLarge,
                });
        }
        PngDecoder::open(data, max_pixels)
            .map(Decoder::Png)
            .map_err(|e| match e {
                PngError::NotPng => DecodeError::Unknown,
                PngError::BadHeader => DecodeError::BadHeader,
                PngError::NoFrames => DecodeError::NoFrames,
                PngError::TooLarge => DecodeError::TooLarge,
            })
    }

    pub fn kind(&self) -> Kind {
        match self {
            Decoder::Gif(_) => Kind::Gif,
            Decoder::Png(_) => Kind::Png,
        }
    }

    pub fn width(&self) -> usize {
        match self {
            Decoder::Gif(g) => g.width,
            Decoder::Png(p) => p.width,
        }
    }

    pub fn height(&self) -> usize {
        match self {
            Decoder::Gif(g) => g.height,
            Decoder::Png(p) => p.height,
        }
    }

    pub fn frame_count(&self) -> usize {
        match self {
            Decoder::Gif(g) => g.frames.len(),
            Decoder::Png(p) => p.frames.len(),
        }
    }

    /// The loop setting as the GIF writer takes it: `0` forever, `-1` play
    /// once (no loop given), `n` repeat `n` more times. APNG `num_plays`
    /// `n` is `n - 1`.
    pub fn repeat(&self) -> i32 {
        match self {
            Decoder::Gif(g) => g.repeat.map_or(-1, |r| r as i32),
            Decoder::Png(p) => match p.plays {
                Some(0) => 0,
                Some(n) => (n.min(i32::MAX as u32) - 1) as i32,
                None => -1,
            },
        }
    }

    /// The frame `k`'s place and timing.
    pub fn meta(&self, k: usize) -> Option<FrameMeta> {
        match self {
            Decoder::Gif(g) => g.frames.get(k).map(|f| FrameMeta {
                x: f.left as u32,
                y: f.top as u32,
                width: f.width as u32,
                height: f.height as u32,
                delay_ms: f.delay_cs as u32 * 10,
                dispose: f.disposal,
                blend: 1,
                transparent: f.transparent,
            }),
            Decoder::Png(p) => p.frames.get(k).map(|f| FrameMeta {
                x: f.x,
                y: f.y,
                width: f.width,
                height: f.height,
                delay_ms: f.delay_ms(),
                dispose: f.dispose,
                blend: f.blend,
                transparent: None,
            }),
        }
    }

    /// Decodes the next frame; `canvas()` then shows it. `None` at the end.
    pub fn next_frame(&mut self) -> Option<usize> {
        match self {
            Decoder::Gif(g) => g.next_frame(),
            Decoder::Png(p) => p.next_frame(),
        }
    }

    /// The composited picture, RGBA.
    pub fn canvas(&self) -> &[u8] {
        match self {
            Decoder::Gif(g) => g.canvas(),
            Decoder::Png(p) => p.canvas(),
        }
    }

    pub fn rewind(&mut self) {
        match self {
            Decoder::Gif(g) => g.rewind(),
            Decoder::Png(p) => p.rewind(),
        }
    }
}
