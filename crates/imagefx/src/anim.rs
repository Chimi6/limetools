//! RGBA frames to an animated GIF: palette, remapping and encoding in one
//! streaming object.

use crate::codec::{GifEncoder, GifOptions};
use crate::color::Srgb;
use crate::dither::Dither;
use crate::histogram::Histogram;
use crate::palette::Palette;
use crate::quantize::{QuantizeOptions, quantize};
use crate::remap::{RemapOptions, Remapper, Temporal};
use alloc::vec;
use alloc::vec::Vec;

/// Where frames get their colours.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum PaletteMode {
    /// One palette for the whole animation, from the frames passed to
    /// `observe` (or the first frame): no flicker, a smaller file.
    #[default]
    Global,
    /// A palette per frame (local colour tables): best for clips whose
    /// colours change completely from scene to scene.
    PerFrame,
}

/// Settings for an animation.
#[derive(Clone, Debug)]
pub struct AnimOptions {
    pub width: u16,
    pub height: u16,
    /// Colours per palette, 2 to 256 (one is kept back for transparency
    /// when frames have any, or with `optimize`).
    pub colors: usize,
    /// 1 (slowest, best palette) to 10 (fastest).
    pub speed: u8,
    /// 1 to 100. Below 100, a pixel keeps the colour already on screen when
    /// that is nearly as good as a new one: smaller files, steadier dither.
    pub quality: u8,
    pub dither: Dither,
    /// 0 to 1.
    pub dither_strength: f32,
    pub palette: PaletteMode,
    /// `-1` once, `0` forever, `n` repeat n more times.
    pub repeat: i32,
    /// Frame-difference optimisation (on by default).
    pub optimize: bool,
}

impl Default for AnimOptions {
    fn default() -> Self {
        AnimOptions {
            width: 1,
            height: 1,
            colors: 256,
            speed: 4,
            quality: 90,
            dither: Dither::FloydSteinberg,
            dither_strength: 1.0,
            palette: PaletteMode::Global,
            repeat: 0,
            optimize: true,
        }
    }
}

impl AnimOptions {
    /// How much worse (sRGB units) a displayed colour may be than the best
    /// new one and still be kept, from `quality`.
    pub fn tolerance(&self) -> f32 {
        (100 - self.quality.clamp(1, 100) as u32) as f32 * 0.3
    }

    fn quantize_options(&self, transparent: bool) -> QuantizeOptions {
        let reserve = transparent || self.optimize;
        let max = self.colors.clamp(2, 256);
        QuantizeOptions {
            max_colors: if reserve { max.min(255) } else { max },
            speed: self.speed.clamp(1, 10),
        }
    }

    fn sample_step(&self) -> usize {
        if self.speed >= 7 { 2 } else { 1 }
    }
}

/// The animation encoder.
pub struct AnimEncoder {
    options: AnimOptions,
    srgb: Srgb,
    hist: Histogram,
    observed: bool,
    remapper: Option<Remapper>,
    palette: Option<Palette>,
    gif: GifEncoder,
    codes: Vec<u16>,
    frames: usize,
}

impl AnimEncoder {
    pub fn new(options: AnimOptions) -> Self {
        let q = options.quantize_options(false);
        let gif = GifEncoder::new(GifOptions {
            width: options.width,
            height: options.height,
            repeat: options.repeat,
            global_palette: None,
            optimize: options.optimize,
        });
        AnimEncoder {
            hist: Histogram::new(q.histogram_limit()),
            srgb: Srgb::new(),
            observed: false,
            remapper: None,
            palette: None,
            codes: vec![0; gif.width() * gif.height()],
            gif,
            frames: 0,
            options,
        }
    }

    fn pixels(&self) -> usize {
        self.gif.width() * self.gif.height()
    }

    pub fn width(&self) -> usize {
        self.gif.width()
    }

    pub fn height(&self) -> usize {
        self.gif.height()
    }

    /// Adds a frame's colours to the global palette. Call it for every frame
    /// (or a sample) before the first `push`; ignored after it, and in
    /// per-frame mode.
    pub fn observe(&mut self, rgba: &[u8]) {
        if self.palette.is_some() || self.options.palette == PaletteMode::PerFrame {
            return;
        }
        let n = self.pixels() * 4;
        self.hist
            .add_rgba(&rgba[..n.min(rgba.len())], self.options.sample_step());
        self.observed = true;
    }

    /// The global palette, once chosen (after the first `push`).
    pub fn palette(&self) -> Option<&Palette> {
        self.palette.as_ref()
    }

    /// Adds a frame of RGBA pixels (`width * height * 4` bytes), shown for
    /// `delay_ms` milliseconds.
    pub fn push(&mut self, rgba: &[u8], delay_ms: u32) {
        let n = self.pixels();
        assert!(rgba.len() >= n * 4, "frame smaller than width * height * 4");
        let rgba = &rgba[..n * 4];
        let per_frame = self.options.palette == PaletteMode::PerFrame;
        if per_frame || self.palette.is_none() {
            if per_frame || !self.observed {
                self.hist.clear();
                self.hist.add_rgba(rgba, self.options.sample_step());
            }
            let q = self
                .options
                .quantize_options(self.hist.has_transparent() || per_frame);
            let (palette, exact) = quantize(&self.hist, &q, &self.srgb);
            match &mut self.remapper {
                Some(r) => r.set_palette(palette.clone(), exact),
                None => {
                    self.remapper = Some(Remapper::new(
                        palette.clone(),
                        exact,
                        self.options.speed <= 2,
                    ))
                }
            }
            if !per_frame {
                // The global colour table goes into the header.
                let mut gif = GifEncoder::new(GifOptions {
                    width: self.options.width,
                    height: self.options.height,
                    repeat: self.options.repeat,
                    global_palette: Some(palette.colors().to_vec()),
                    optimize: self.options.optimize,
                });
                core::mem::swap(&mut self.gif, &mut gif);
            }
            self.palette = Some(palette);
        }
        let (w, h) = (self.gif.width(), self.gif.height());
        let remapper = self.remapper.as_mut().expect("a palette was chosen");
        let base = self.gif.prepare(|i| rgba[i * 4 + 3] < 128);
        let temporal = Temporal {
            base,
            tolerance: self.options.tolerance(),
        };
        let remap = RemapOptions {
            dither: self.options.dither,
            strength: self.options.dither_strength,
        };
        remapper.remap(
            rgba,
            w,
            h,
            &remap,
            if self.options.optimize {
                Some(&temporal)
            } else {
                None
            },
            &mut self.codes,
        );
        let local = if per_frame {
            Some(remapper.palette().colors())
        } else {
            None
        };
        self.gif.push(&self.codes, local, delay_ms);
        self.frames += 1;
    }

    /// Frames pushed so far.
    pub fn frames(&self) -> usize {
        self.frames
    }

    /// The GIF bytes written since the last `take`.
    pub fn take(&mut self) -> Vec<u8> {
        self.gif.take()
    }

    /// Ends the GIF; returns the bytes not yet taken.
    pub fn finish(&mut self) -> Vec<u8> {
        self.gif.finish()
    }
}
