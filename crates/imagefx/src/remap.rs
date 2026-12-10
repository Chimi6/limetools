//! Remapping: turning RGBA pixels into palette indices, with dithering,
//! and for animations, with temporal stability.
//!
//! Nearest colours are found in Oklab through a cache: sRGB space is cut
//! into 64³ cells (128³ at the slowest speeds), and the first pixel that
//! lands in a cell computes the cell's nearest palette entry (Orchard
//! search from the previous answer, so a few distance tests); every later
//! pixel in the cell is one table read. The cell is two sRGB levels either
//! way, far below the gap between palette entries, and much finer than the
//! 5-6-5 bit caches of gifenc and others.
//!
//! **Temporal stability.** Error diffusion in an animation makes static
//! areas shimmer: a tiny change anywhere upstream reroutes the error and
//! flips the dither pattern of every pixel after it, which looks like
//! crawling noise and defeats the GIF's frame-difference compression. With
//! a `Temporal` context (the colours the viewer sees from the frames
//! before), a pixel keeps the colour already on screen whenever that colour
//! is within `tolerance` of the best new choice, and the error that choice
//! leaves is diffused as usual, so the dither stays correct around it. A
//! kept pixel is marked `KEEP`, which the encoder writes as transparent
//! ("leave what is there"): unchanged areas cost almost nothing, and they
//! do not shimmer.

use crate::color::Srgb;
use crate::dither::{Dither, ThresholdMap};
use crate::math::clamp;
use crate::palette::{ColorIndex, Palette};
use alloc::vec;
use alloc::vec::Vec;

/// In remapped output: leave the pixel already displayed.
pub const KEEP: u16 = 0x100;
/// In remapped output: a transparent pixel.
pub const CLEAR: u16 = 0x101;

/// How to remap.
#[derive(Clone, Copy, Debug)]
pub struct RemapOptions {
    pub dither: Dither,
    /// How much of the error is diffused (or how wide the ordered threshold
    /// spreads), 0 to 1. 1 is the textbook amount.
    pub strength: f32,
}

impl Default for RemapOptions {
    fn default() -> Self {
        RemapOptions {
            dither: Dither::FloydSteinberg,
            strength: 1.0,
        }
    }
}

/// What the viewer sees before the frame being remapped.
pub struct Temporal<'a> {
    /// Per pixel, the displayed colour: `0` for transparent, else
    /// `0xff00_0000 | r << 16 | g << 8 | b`.
    pub base: &'a [u32],
    /// How much worse (in sRGB units, 0 to 255 a channel) the displayed
    /// colour may be than the best new choice and still be kept.
    pub tolerance: f32,
}

/// Largest error carried to a neighbour, per channel. Unlimited error lets
/// a saturated area push streaks of wrong colour far into its neighbours
/// (worst where the palette cannot reach the colour at all).
const MAX_ERROR: f32 = 64.0;
/// An error larger than `LIMIT` times the palette's typical spacing (as a
/// colour distance) is passed on cut to `DAMP` of itself: a big error means
/// the palette has nothing near this colour, and passing all of it on is
/// what makes isolated far-off pixels (speckles). Tuned on the bench clips:
/// 1.2 to 2.8 dB of PSNR and a lower CIEDE2000 than textbook diffusion.
const LIMIT: f32 = 0.5;
const DAMP: f32 = 0.75;

/// Remaps images to one palette at a time. Keep one remapper across the
/// frames of an animation: its cache and threshold maps are reused.
pub struct Remapper {
    srgb: Srgb,
    palette: Palette,
    /// Every image colour is in the palette: exact lookups, no dithering.
    exact: Option<ColorIndex>,
    bits: u32,
    lut: Vec<u16>,
    last: usize,
    bayer: Option<ThresholdMap>,
    blue: Option<ThresholdMap>,
    spacing: f32,
    err: [Vec<[f32; 3]>; 3],
}

const UNKNOWN: u16 = u16::MAX;

impl Remapper {
    /// A remapper for `palette`. `exact` says every colour of the images to
    /// come is in the palette (as `quantize` reports), so lookups are exact
    /// and dithering is skipped. `fine` uses a cache with 128 levels a
    /// channel instead of 64 (8 MB instead of 0.5 MB, slower to fill).
    pub fn new(palette: Palette, exact: bool, fine: bool) -> Self {
        let bits = if fine { 7 } else { 6 };
        let mut r = Remapper {
            srgb: Srgb::new(),
            palette: Palette::new(&[], &Srgb::new()),
            exact: None,
            bits,
            lut: vec![UNKNOWN; 1 << (3 * bits)],
            last: 0,
            bayer: None,
            blue: None,
            spacing: 1.0,
            err: [Vec::new(), Vec::new(), Vec::new()],
        };
        r.set_palette(palette, exact);
        r
    }

    /// Switches to another palette (a new frame's), keeping the memory.
    pub fn set_palette(&mut self, palette: Palette, exact: bool) {
        self.lut.iter_mut().for_each(|v| *v = UNKNOWN);
        self.exact = if exact {
            Some(ColorIndex::new(palette.colors()))
        } else {
            None
        };
        self.spacing = palette.typical_spacing();
        self.last = 0;
        self.palette = palette;
    }

    pub fn palette(&self) -> &Palette {
        &self.palette
    }

    /// The palette index nearest to a colour (channels in `[0, 255]`).
    #[inline(always)]
    fn lookup(&mut self, c: [f32; 3]) -> usize {
        let shift = 8 - self.bits;
        let r = (c[0] as u32) >> shift;
        let g = (c[1] as u32) >> shift;
        let b = (c[2] as u32) >> shift;
        let key = ((r << self.bits | g) << self.bits | b) as usize;
        let v = self.lut[key];
        if v != UNKNOWN {
            return v as usize;
        }
        let half = (1u32 << shift) as f32 * 0.5 - 0.5;
        let center = [
            (r << shift) as f32 + half,
            (g << shift) as f32 + half,
            (b << shift) as f32 + half,
        ];
        let (j, _) = self.palette.nearest(self.srgb.lab_f(center), self.last);
        self.last = j;
        self.lut[key] = j as u16;
        j
    }

    /// Remaps `width` x `height` RGBA pixels into `out` (one value a pixel):
    /// a palette index, `CLEAR` for alpha below 128, or (with `temporal`)
    /// `KEEP`. Exact palettes ignore the dither setting.
    pub fn remap(
        &mut self,
        rgba: &[u8],
        width: usize,
        height: usize,
        options: &RemapOptions,
        temporal: Option<&Temporal>,
        out: &mut [u16],
    ) {
        let n = width * height;
        assert!(
            rgba.len() >= n * 4 && out.len() >= n,
            "buffers smaller than the image"
        );
        if self.palette.is_empty() {
            out[..n]
                .iter_mut()
                .zip(rgba.chunks_exact(4))
                .for_each(|(o, p)| *o = if p[3] < 128 { CLEAR } else { 0 });
            return;
        }
        if let Some(exact) = &self.exact {
            let exact = exact.clone();
            self.remap_exact(&exact, rgba, n, temporal, out);
            return;
        }
        match options.dither {
            Dither::None => self.remap_ordered(rgba, width, height, None, 0.0, temporal, out),
            Dither::Bayer => {
                let map = self.bayer.get_or_insert_with(ThresholdMap::bayer8).clone();
                let spread = self.spacing * clamp(options.strength, 0.0, 1.0);
                self.remap_ordered(rgba, width, height, Some(&map), spread, temporal, out)
            }
            Dither::BlueNoise => {
                let map = self
                    .blue
                    .get_or_insert_with(ThresholdMap::blue_noise)
                    .clone();
                let spread = self.spacing * clamp(options.strength, 0.0, 1.0);
                self.remap_ordered(rgba, width, height, Some(&map), spread, temporal, out)
            }
            Dither::FloydSteinberg | Dither::Atkinson => {
                self.remap_diffuse(rgba, width, height, options, temporal, out)
            }
        }
    }

    fn remap_exact(
        &mut self,
        exact: &ColorIndex,
        rgba: &[u8],
        n: usize,
        temporal: Option<&Temporal>,
        out: &mut [u16],
    ) {
        for i in 0..n {
            let p = &rgba[i * 4..i * 4 + 4];
            if p[3] < 128 {
                out[i] = CLEAR;
                continue;
            }
            let rgb = (p[0] as u32) << 16 | (p[1] as u32) << 8 | p[2] as u32;
            if temporal.is_some_and(|t| t.base[i] == 0xff00_0000 | rgb) {
                out[i] = KEEP;
                continue;
            }
            out[i] = match exact.get(rgb) {
                Some(j) => j as u16,
                None => self.lookup([p[0] as f32, p[1] as f32, p[2] as f32]) as u16,
            };
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn remap_ordered(
        &mut self,
        rgba: &[u8],
        width: usize,
        height: usize,
        map: Option<&ThresholdMap>,
        spread: f32,
        temporal: Option<&Temporal>,
        out: &mut [u16],
    ) {
        let tol2 = temporal.map_or(0.0, |t| t.tolerance * t.tolerance);
        for y in 0..height {
            for x in 0..width {
                let i = y * width + x;
                let p = &rgba[i * 4..i * 4 + 4];
                if p[3] < 128 {
                    out[i] = CLEAR;
                    continue;
                }
                let offset = match map {
                    Some(m) => (m.at(x, y) - 0.5) * spread,
                    None => 0.0,
                };
                let t = [
                    clamp(p[0] as f32 + offset, 0.0, 255.0),
                    clamp(p[1] as f32 + offset, 0.0, 255.0),
                    clamp(p[2] as f32 + offset, 0.0, 255.0),
                ];
                let j = self.lookup(t);
                out[i] = j as u16;
                if let Some(tc) = temporal {
                    let b = tc.base[i];
                    if b != 0 {
                        let c = self.palette.colors()[j];
                        let dn = d2(t, c);
                        let db = d2(t, unpack(b));
                        if db <= dn + tol2 {
                            out[i] = KEEP;
                        }
                    }
                }
            }
        }
    }

    fn remap_diffuse(
        &mut self,
        rgba: &[u8],
        width: usize,
        height: usize,
        options: &RemapOptions,
        temporal: Option<&Temporal>,
        out: &mut [u16],
    ) {
        let atkinson = options.dither == Dither::Atkinson;
        let limit2 = 3.0 * (self.spacing * LIMIT) * (self.spacing * LIMIT);
        let strength = clamp(options.strength, 0.0, 1.0);
        let tol2 = temporal.map_or(0.0, |t| t.tolerance * t.tolerance);
        // Rows of carried error, two pixels of margin each side.
        let w2 = width + 4;
        for e in self.err.iter_mut() {
            e.clear();
            e.resize(w2, [0.0; 3]);
        }
        let mut err = core::mem::take(&mut self.err);
        for y in 0..height {
            let forward = y % 2 == 0;
            for k in 0..width {
                let x = if forward { k } else { width - 1 - k };
                let i = y * width + x;
                let p = &rgba[i * 4..i * 4 + 4];
                let ex = x + 2;
                if p[3] < 128 {
                    out[i] = CLEAR;
                    continue;
                }
                let e = err[0][ex];
                let t = [
                    clamp(p[0] as f32 + e[0], 0.0, 255.0),
                    clamp(p[1] as f32 + e[1], 0.0, 255.0),
                    clamp(p[2] as f32 + e[2], 0.0, 255.0),
                ];
                let j = self.lookup(t);
                let mut chosen = self.palette.colors()[j];
                out[i] = j as u16;
                if let Some(tc) = temporal {
                    let b = tc.base[i];
                    if b != 0 {
                        let cb = unpack(b);
                        if d2(t, cb) <= d2(t, chosen) + tol2 {
                            out[i] = KEEP;
                            chosen = cb;
                        }
                    }
                }
                let mut q = [
                    clamp((t[0] - chosen[0] as f32) * strength, -MAX_ERROR, MAX_ERROR),
                    clamp((t[1] - chosen[1] as f32) * strength, -MAX_ERROR, MAX_ERROR),
                    clamp((t[2] - chosen[2] as f32) * strength, -MAX_ERROR, MAX_ERROR),
                ];
                let qq = q[0] * q[0] + q[1] * q[1] + q[2] * q[2];
                if qq > limit2 {
                    let f = DAMP;
                    q = [q[0] * f, q[1] * f, q[2] * f];
                }
                let (fwd, back) = if forward {
                    (ex + 1, ex - 1)
                } else {
                    (ex - 1, ex + 1)
                };
                if atkinson {
                    let fwd2 = if forward { ex + 2 } else { ex - 2 };
                    let s = 1.0 / 8.0;
                    for c in 0..3 {
                        let v = q[c] * s;
                        err[0][fwd][c] += v;
                        err[0][fwd2][c] += v;
                        err[1][back][c] += v;
                        err[1][ex][c] += v;
                        err[1][fwd][c] += v;
                        err[2][ex][c] += v;
                    }
                } else {
                    for c in 0..3 {
                        err[0][fwd][c] += q[c] * (7.0 / 16.0);
                        err[1][back][c] += q[c] * (3.0 / 16.0);
                        err[1][ex][c] += q[c] * (5.0 / 16.0);
                        err[1][fwd][c] += q[c] * (1.0 / 16.0);
                    }
                }
            }
            err.rotate_left(1);
            err[2].iter_mut().for_each(|e| *e = [0.0; 3]);
        }
        self.err = err;
    }
}

#[inline(always)]
fn unpack(c: u32) -> [u8; 3] {
    [(c >> 16) as u8, (c >> 8) as u8, c as u8]
}

#[inline(always)]
fn d2(t: [f32; 3], c: [u8; 3]) -> f32 {
    let a = t[0] - c[0] as f32;
    let b = t[1] - c[1] as f32;
    let d = t[2] - c[2] as f32;
    a * a + b * b + d * d
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bw() -> Palette {
        Palette::new(&[[0, 0, 0], [255, 255, 255]], &Srgb::new())
    }

    #[test]
    fn nearest_without_dither() {
        let mut r = Remapper::new(bw(), false, false);
        let px = [10, 10, 10, 255, 240, 250, 245, 255, 0, 0, 0, 0];
        let mut out = [0u16; 3];
        r.remap(
            &px,
            3,
            1,
            &RemapOptions {
                dither: Dither::None,
                strength: 1.0,
            },
            None,
            &mut out,
        );
        assert_eq!(out, [0, 1, CLEAR]);
    }

    fn white_share(dither: Dither, grey: u8) -> f32 {
        let mut r = Remapper::new(bw(), false, false);
        let (w, h) = (64, 64);
        let px = [grey, grey, grey, 255].repeat(w * h);
        let mut out = vec![0u16; w * h];
        r.remap(
            &px,
            w,
            h,
            &RemapOptions {
                dither,
                strength: 1.0,
            },
            None,
            &mut out,
        );
        out.iter().filter(|&&v| v == 1).count() as f32 / (w * h) as f32
    }

    #[test]
    fn diffusion_reproduces_mean_grey() {
        // Error diffusion works on sRGB values: 50% grey (128) dithered to
        // black and white keeps its mean sRGB value.
        let fs = white_share(Dither::FloydSteinberg, 128);
        assert!((fs - 128.0 / 255.0).abs() < 0.02, "{fs}");
        // Ordered dithers pick the nearest colour in Oklab around a
        // threshold, so their share follows lightness: it rises with the
        // input and stays in range.
        for dither in [Dither::Bayer, Dither::BlueNoise] {
            let shares: Vec<f32> = [32u8, 96, 160, 224]
                .iter()
                .map(|&g| white_share(dither, g))
                .collect();
            assert!(
                shares.windows(2).all(|w| w[0] < w[1]),
                "{dither:?}: {shares:?}"
            );
            assert!(shares[0] > 0.0 && shares[3] < 1.0, "{dither:?}: {shares:?}");
        }
        // Atkinson drops a quarter of the error by design: near-black and
        // near-white go flat, the middle is dithered.
        let mid = white_share(Dither::Atkinson, 128);
        assert!(
            white_share(Dither::Atkinson, 16) == 0.0 && (0.3..0.7).contains(&mid),
            "{mid}"
        );
    }

    #[test]
    fn temporal_keeps_the_displayed_colour() {
        let palette = Palette::new(&[[0, 0, 0], [100, 100, 100], [255, 255, 255]], &Srgb::new());
        let mut r = Remapper::new(palette, false, false);
        let px = [96u8, 96, 96, 255].repeat(16);
        let mut first = vec![0u16; 16];
        let options = RemapOptions {
            dither: Dither::FloydSteinberg,
            strength: 1.0,
        };
        r.remap(&px, 4, 4, &options, None, &mut first);
        let base: Vec<u32> = first
            .iter()
            .map(|&j| 0xff00_0000 | [0u32, 0x646464, 0xffffff][j as usize])
            .collect();
        let mut again = vec![0u16; 16];
        r.remap(
            &px,
            4,
            4,
            &options,
            Some(&Temporal {
                base: &base,
                tolerance: 2.0,
            }),
            &mut again,
        );
        assert!(again.iter().all(|&v| v == KEEP), "{again:?}");
    }

    #[test]
    fn exact_palettes_map_exactly() {
        let colors = [[1, 2, 3], [1, 2, 4], [200, 0, 0]];
        let mut r = Remapper::new(Palette::new(&colors, &Srgb::new()), true, false);
        let px = [1, 2, 4, 255, 1, 2, 3, 255, 200, 0, 0, 255];
        let mut out = [0u16; 3];
        r.remap(&px, 3, 1, &RemapOptions::default(), None, &mut out);
        assert_eq!(out, [1, 0, 2]);
    }
}
