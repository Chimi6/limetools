//! A lossless PNG and APNG encoder.
//!
//! TEMPORARY(sublime): a codec; Sublime will own it (see `codec`).
//!
//! Every pixel decodes to exactly the RGBA bytes given (fully transparent
//! pixels included: a transparent pixel keeps its colour bytes). The
//! encoder picks the smallest form that can hold the picture exactly:
//!
//! - **Indexed** (colour type 3) when every frame together has at most 256
//!   distinct RGBA values, at 1, 2, 4 or 8 bits a pixel, with a `tRNS`
//!   chunk cut after the last entry that is not opaque (translucent entries
//!   are ordered first). The palette follows a caller's preferred order
//!   when one is given (Pixel Studio passes its own palette), else the
//!   order colours first appear. With a palette given as the palette
//!   (`PngPalette::Exact`), `PLTE` is that palette, in its order.
//! - **Grey** (colour type 0) for an opaque grey picture with more than 16
//!   levels (no `PLTE` to pay for).
//! - **RGB** (colour type 2) when every pixel is opaque, or when all the
//!   transparent pixels share one colour no opaque pixel has (`tRNS` then
//!   names that colour). An opaque animation gets an unused colour as its
//!   `tRNS` key, so frames can be drawn over the previous one.
//! - **RGBA** (colour type 6) otherwise.
//!
//! Rows are filtered (none for indexed and sub-byte pictures, as the PNG
//! specification advises; for the others the whole picture's best of the
//! five filters or a per-row choice by the smallest sum of absolute
//! values, tried and measured by compressing), then compressed with our
//! own DEFLATE (`deflate`) at the effort asked for.
//!
//! **APNG.** Frames are compared with what the viewer already sees. A frame
//! that changes nothing extends the previous frame's delay. Otherwise the
//! previous frame's disposal (leave it, clear its rectangle, or restore
//! what was under it) and this frame's blending (replace the rectangle, or
//! draw over it with the unchanged pixels transparent, allowed when every
//! changed pixel is opaque) are chosen together: each of the up to six
//! combinations gives the rectangle of pixels that differ, and the one
//! that compresses smallest is written (at effort 6 and below, the
//! smallest rectangle). Delays are kept in milliseconds (`1/1000` s)
//! whenever they fit.

use crate::deflate::Deflater;
use alloc::vec;
use alloc::vec::Vec;

/// The PNG signature.
pub const SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];

/// A palette the encoder should use.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PngPalette {
    /// Choose the form freely.
    Auto,
    /// Indexed when possible, with these RGBA colours first, in this order
    /// (those the picture uses; any other colour after them).
    Prefer(Vec<[u8; 4]>),
    /// Exactly this palette, in this order (at most 256 entries): every
    /// pixel must be one of its colours (`push` maps an unknown colour to
    /// the nearest entry).
    Exact(Vec<[u8; 4]>),
}

/// Settings for a PNG or APNG.
#[derive(Clone, Debug)]
pub struct PngOptions {
    pub width: u32,
    pub height: u32,
    /// 0 (stored) to 9 (smallest), see `deflate`.
    pub effort: u8,
    pub palette: PngPalette,
    /// Never write a palette (true colour, for tests and comparisons).
    pub truecolor: bool,
    /// Times an animation plays: 0 forever.
    pub plays: u32,
    /// Write only what changes from frame to frame (on by default).
    pub optimize: bool,
}

impl Default for PngOptions {
    fn default() -> Self {
        PngOptions {
            width: 1,
            height: 1,
            effort: crate::deflate::DEFAULT_EFFORT,
            palette: PngPalette::Auto,
            truecolor: false,
            plays: 0,
            optimize: true,
        }
    }
}

/// `r | g << 8 | b << 16 | a << 24`.
#[inline(always)]
fn key(p: &[u8]) -> u32 {
    u32::from_le_bytes([p[0], p[1], p[2], p[3]])
}

#[inline(always)]
fn alpha(k: u32) -> u8 {
    (k >> 24) as u8
}

/// An open-addressing map from RGBA keys to small values.
pub(crate) struct ColorMap {
    keys: Vec<u32>,
    vals: Vec<u16>,
    used: Vec<bool>,
}

impl ColorMap {
    pub(crate) fn new(capacity_pow2: u32) -> Self {
        let n = 1usize << capacity_pow2;
        ColorMap {
            keys: vec![0; n],
            vals: vec![0; n],
            used: vec![false; n],
        }
    }
    #[inline(always)]
    fn slot(&self, k: u32) -> usize {
        let mask = self.keys.len() - 1;
        let mut i = (k.wrapping_mul(0x9E37_79B1) >> 7) as usize & mask;
        while self.used[i] && self.keys[i] != k {
            i = (i + 1) & mask;
        }
        i
    }
    #[inline(always)]
    pub(crate) fn get(&self, k: u32) -> Option<u16> {
        let i = self.slot(k);
        if self.used[i] {
            Some(self.vals[i])
        } else {
            None
        }
    }
    /// Inserts if absent (the table must not fill: callers stop at 257).
    #[inline(always)]
    pub(crate) fn insert(&mut self, k: u32, v: u16) -> bool {
        let i = self.slot(k);
        if self.used[i] {
            return false;
        }
        self.used[i] = true;
        self.keys[i] = k;
        self.vals[i] = v;
        true
    }
}

/// How samples are written.
#[derive(Clone, Debug)]
enum Format {
    Indexed {
        depth: u8,
        palette: Vec<u32>,
        /// An entry with alpha 0, for drawing over.
        clear: Option<u8>,
    },
    Grey {
        depth: u8,
    },
    Rgb {
        key: Option<[u8; 3]>,
    },
    Rgba,
}

impl Format {
    fn color_type(&self) -> u8 {
        match self {
            Format::Indexed { .. } => 3,
            Format::Grey { .. } => 0,
            Format::Rgb { .. } => 2,
            Format::Rgba => 6,
        }
    }
    fn depth(&self) -> u8 {
        match self {
            Format::Indexed { depth, .. } | Format::Grey { depth } => *depth,
            _ => 8,
        }
    }
    fn bits_per_pixel(&self) -> usize {
        match self {
            Format::Indexed { depth, .. } | Format::Grey { depth } => *depth as usize,
            Format::Rgb { .. } => 24,
            Format::Rgba => 32,
        }
    }
    /// The key of a pixel that draws nothing when blended over.
    fn clear_key(&self) -> Option<u32> {
        match self {
            Format::Indexed { palette, clear, .. } => clear.map(|c| palette[c as usize]),
            Format::Rgb { key: Some(k) } => Some(u32::from_le_bytes([k[0], k[1], k[2], 0])),
            Format::Rgba => Some(0),
            _ => None,
        }
    }
}

/// How rows are filtered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Filter {
    Fixed(u8),
    MinSum,
}

/// A way to write a frame: the previous frame's disposal, this frame's
/// blending, its rectangle, its pixels, and its measured size.
type Candidate = (u8, u8, (usize, usize, usize, usize), Vec<u32>, usize);

struct OutFrame {
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    delay_ms: u64,
    dispose: u8,
    blend: u8,
    data: Vec<u8>,
}

/// The encoder: `push` frames, then `finish`. One frame makes a plain PNG.
pub struct PngEncoder {
    options: PngOptions,
    w: usize,
    h: usize,
    frames: Vec<(Vec<u32>, u32)>,
    deflater: Deflater,
}

impl PngEncoder {
    pub fn new(options: PngOptions) -> Self {
        let (w, h) = (
            options.width.max(1) as usize,
            options.height.max(1) as usize,
        );
        PngEncoder {
            options,
            w,
            h,
            frames: Vec::new(),
            deflater: Deflater::new(),
        }
    }

    pub fn width(&self) -> usize {
        self.w
    }

    pub fn height(&self) -> usize {
        self.h
    }

    pub fn frames(&self) -> usize {
        self.frames.len()
    }

    /// Adds an RGBA frame (`width * height * 4` bytes) shown for `delay_ms`.
    pub fn push(&mut self, rgba: &[u8], delay_ms: u32) {
        let n = self.w * self.h;
        assert!(rgba.len() >= n * 4, "frame smaller than width * height * 4");
        let mut f: Vec<u32> = rgba[..n * 4].chunks_exact(4).map(key).collect();
        if let PngPalette::Exact(p) = &self.options.palette {
            snap_to(&mut f, p);
        }
        self.frames.push((f, delay_ms));
    }

    /// Adds a frame of palette indices (`width * height` bytes) into
    /// `palette` (RGBA). An index past the palette is transparent black.
    pub fn push_indexed(&mut self, indices: &[u8], palette: &[[u8; 4]], delay_ms: u32) {
        let n = self.w * self.h;
        assert!(indices.len() >= n, "frame smaller than width * height");
        let keys: Vec<u32> = palette.iter().map(|c| key(c)).collect();
        let f = indices[..n]
            .iter()
            .map(|&i| keys.get(i as usize).copied().unwrap_or(0))
            .collect();
        self.frames.push((f, delay_ms));
    }

    /// Writes the PNG (one frame) or APNG.
    pub fn finish(&mut self) -> Vec<u8> {
        if self.frames.is_empty() {
            let n = self.w * self.h;
            self.frames.push((vec![0; n], 0));
        }
        let animated_input = self.frames.len() > 1;
        let format = self.choose_format(animated_input && self.options.optimize);
        let frames = core::mem::take(&mut self.frames);
        let out_frames = self.diff_frames(&frames, &format);
        self.frames = frames;
        let mut out = Vec::new();
        out.extend_from_slice(&SIGNATURE);
        let crc = Crc::new();
        let mut ihdr = Vec::with_capacity(13);
        ihdr.extend_from_slice(&(self.w as u32).to_be_bytes());
        ihdr.extend_from_slice(&(self.h as u32).to_be_bytes());
        ihdr.extend_from_slice(&[format.depth(), format.color_type(), 0, 0, 0]);
        crc.chunk(&mut out, b"IHDR", &ihdr);
        let animated = out_frames.len() > 1;
        if animated {
            let mut actl = Vec::with_capacity(8);
            actl.extend_from_slice(&(out_frames.len() as u32).to_be_bytes());
            actl.extend_from_slice(&self.options.plays.to_be_bytes());
            crc.chunk(&mut out, b"acTL", &actl);
        }
        match &format {
            Format::Indexed { palette, .. } => {
                let plte: Vec<u8> = palette
                    .iter()
                    .flat_map(|&k| {
                        let b = k.to_le_bytes();
                        [b[0], b[1], b[2]]
                    })
                    .collect();
                crc.chunk(&mut out, b"PLTE", &plte);
                let trns_len = palette
                    .iter()
                    .rposition(|&k| alpha(k) != 255)
                    .map_or(0, |i| i + 1);
                if trns_len > 0 {
                    let t: Vec<u8> = palette[..trns_len].iter().map(|&k| alpha(k)).collect();
                    crc.chunk(&mut out, b"tRNS", &t);
                }
            }
            Format::Rgb { key: Some(k) } => {
                let t = [0, k[0], 0, k[1], 0, k[2]];
                crc.chunk(&mut out, b"tRNS", &t);
            }
            _ => {}
        }
        let mut seq = 0u32;
        for (i, f) in out_frames.iter().enumerate() {
            if animated {
                let (num, den) = delay_fraction(f.delay_ms);
                let mut fctl = Vec::with_capacity(26);
                for v in [seq, f.w, f.h, f.x, f.y] {
                    fctl.extend_from_slice(&v.to_be_bytes());
                }
                fctl.extend_from_slice(&num.to_be_bytes());
                fctl.extend_from_slice(&den.to_be_bytes());
                fctl.push(f.dispose);
                fctl.push(f.blend);
                crc.chunk(&mut out, b"fcTL", &fctl);
                seq += 1;
            }
            if i == 0 {
                crc.chunk(&mut out, b"IDAT", &f.data);
            } else {
                let mut fdat = Vec::with_capacity(f.data.len() + 4);
                fdat.extend_from_slice(&seq.to_be_bytes());
                fdat.extend_from_slice(&f.data);
                crc.chunk(&mut out, b"fdAT", &fdat);
                seq += 1;
            }
        }
        crc.chunk(&mut out, b"IEND", &[]);
        out
    }

    fn choose_format(&self, want_clear: bool) -> Format {
        let opts = &self.options;
        if let PngPalette::Exact(p) = &opts.palette {
            let palette: Vec<u32> = p.iter().take(256).map(|c| key(c)).collect();
            return indexed_format(palette, want_clear);
        }
        // Distinct colours (up to 257), and what kind of picture this is.
        let mut map = ColorMap::new(10);
        let mut order: Vec<u32> = Vec::new();
        let (mut opaque, mut binary, mut grey) = (true, true, true);
        for (f, _) in &self.frames {
            let mut last = None;
            for &k in f {
                if Some(k) == last {
                    continue;
                }
                last = Some(k);
                let a = alpha(k);
                opaque &= a == 255;
                binary &= a == 255 || a == 0;
                let b = k.to_le_bytes();
                grey &= b[0] == b[1] && b[1] == b[2];
                if order.len() <= 256 && map.insert(k, 0) {
                    order.push(k);
                }
            }
        }
        if !opts.truecolor && order.len() <= 256 && !(grey && opaque && order.len() > 16) {
            let palette = palette_order(&order, &opts.palette);
            return indexed_format(palette, want_clear);
        }
        if grey && opaque && !want_clear {
            return Format::Grey { depth: 8 };
        }
        if opaque {
            let key = if want_clear { self.unused_rgb() } else { None };
            return Format::Rgb { key };
        }
        if binary {
            // All transparent pixels one colour, which no opaque pixel has?
            let mut tkey: Option<u32> = None;
            let mut same = true;
            for (f, _) in &self.frames {
                for &k in f {
                    if alpha(k) == 0 {
                        match tkey {
                            None => tkey = Some(k),
                            Some(t) if t != k => same = false,
                            _ => {}
                        }
                    }
                }
            }
            if let (true, Some(t)) = (same, tkey) {
                let rgb = t & 0xff_ffff;
                let clash = self
                    .frames
                    .iter()
                    .any(|(f, _)| f.iter().any(|&k| alpha(k) == 255 && k & 0xff_ffff == rgb));
                if !clash {
                    let b = t.to_le_bytes();
                    return Format::Rgb {
                        key: Some([b[0], b[1], b[2]]),
                    };
                }
            }
        }
        Format::Rgba
    }

    /// An RGB colour no pixel has (for an opaque animation's `tRNS` key).
    fn unused_rgb(&self) -> Option<[u8; 3]> {
        let mut seen = vec![0u64; (1 << 24) / 64];
        for (f, _) in &self.frames {
            for &k in f {
                let c = (k & 0xff_ffff) as usize;
                seen[c >> 6] |= 1 << (c & 63);
            }
        }
        // Prefer black, then anything.
        if seen[0] & 1 == 0 {
            return Some([0, 0, 0]);
        }
        let i = seen.iter().position(|&w| w != u64::MAX)?;
        let c = i * 64 + (!seen[i]).trailing_zeros() as usize;
        let b = (c as u32).to_le_bytes();
        Some([b[0], b[1], b[2]])
    }

    fn diff_frames(&mut self, frames: &[(Vec<u32>, u32)], format: &Format) -> Vec<OutFrame> {
        let (w, h) = (self.w, self.h);
        let n = w * h;
        let effort = self.options.effort;
        let clear = format.clear_key();
        let mut out: Vec<OutFrame> = Vec::new();
        // What the viewer sees after the last written frame, and what that
        // frame was drawn over.
        let mut canvas = vec![0u32; n];
        let mut under = vec![0u32; n];
        let mut base = vec![0u32; n];
        for (k, (target, delay)) in frames.iter().enumerate() {
            if k == 0 {
                let data = self.compress_rect(format, target, w, 0, 0, w, h, effort);
                out.push(OutFrame {
                    x: 0,
                    y: 0,
                    w: w as u32,
                    h: h as u32,
                    delay_ms: *delay as u64,
                    dispose: 0,
                    blend: 0,
                    data,
                });
                canvas.copy_from_slice(target);
                continue;
            }
            if !self.options.optimize {
                let data = self.compress_rect(format, target, w, 0, 0, w, h, effort);
                out.push(OutFrame {
                    x: 0,
                    y: 0,
                    w: w as u32,
                    h: h as u32,
                    delay_ms: *delay as u64,
                    dispose: 0,
                    blend: 0,
                    data,
                });
                continue;
            }
            if *target == canvas {
                out.last_mut().expect("a frame").delay_ms += *delay as u64;
                continue;
            }
            let prev = out.last().expect("a frame");
            let prev_rect = (
                prev.x as usize,
                prev.y as usize,
                prev.w as usize,
                prev.h as usize,
            );
            let prev_is_first = out.len() == 1;
            // Candidates: (dispose of the previous frame, blend, rect, pixels).
            let mut best: Option<Candidate> = None;
            for dispose in [0u8, 1, 2] {
                if dispose == 2 && prev_is_first {
                    continue; // the specification reads it as 1 there
                }
                match dispose {
                    0 => base.copy_from_slice(&canvas),
                    1 => {
                        base.copy_from_slice(&canvas);
                        let (x0, y0, rw, rh) = prev_rect;
                        for y in y0..y0 + rh {
                            base[y * w + x0..y * w + x0 + rw]
                                .iter_mut()
                                .for_each(|p| *p = 0);
                        }
                    }
                    _ => base.copy_from_slice(&under),
                }
                let rect = changed_rect(&base, target, w, h).unwrap_or((0, 0, 1, 1));
                let (x0, y0, rw, rh) = rect;
                let mut src = Vec::with_capacity(rw * rh);
                for y in y0..y0 + rh {
                    src.extend_from_slice(&target[y * w + x0..y * w + x0 + rw]);
                }
                let mut cands: Vec<(u8, Vec<u32>)> = vec![(0, src)];
                if let Some(ck) = clear {
                    let mut over = Vec::with_capacity(rw * rh);
                    let mut ok = true;
                    for y in y0..y0 + rh {
                        for x in x0..x0 + rw {
                            let (b, t) = (base[y * w + x], target[y * w + x]);
                            if b == t {
                                over.push(ck);
                            } else if alpha(t) == 255 {
                                over.push(t);
                            } else {
                                ok = false;
                            }
                        }
                    }
                    if ok {
                        cands.push((1, over));
                    }
                }
                for (blend, px) in cands {
                    let score = if effort <= 6 {
                        rw * rh * 4 + (blend == 0) as usize
                    } else {
                        self.compress_rect(format, &px, rw, 0, 0, rw, rh, effort.min(2))
                            .len()
                    };
                    if best.as_ref().is_none_or(|b| score < b.4) {
                        best = Some((dispose, blend, rect, px, score));
                    }
                }
            }
            let (dispose, blend, rect, px, _) = best.expect("a candidate");
            // Recompute the base for the choice, then advance.
            match dispose {
                0 => {}
                1 => {
                    let (x0, y0, rw, rh) = prev_rect;
                    for y in y0..y0 + rh {
                        canvas[y * w + x0..y * w + x0 + rw]
                            .iter_mut()
                            .for_each(|p| *p = 0);
                    }
                }
                _ => canvas.copy_from_slice(&under),
            }
            under.copy_from_slice(&canvas);
            canvas.copy_from_slice(target);
            out.last_mut().expect("a frame").dispose = dispose;
            let (x0, y0, rw, rh) = rect;
            let data = self.compress_rect(format, &px, rw, 0, 0, rw, rh, effort);
            out.push(OutFrame {
                x: x0 as u32,
                y: y0 as u32,
                w: rw as u32,
                h: rh as u32,
                delay_ms: *delay as u64,
                dispose: 0,
                blend,
                data,
            });
        }
        out
    }

    /// Packs, filters and compresses a rectangle of `px` (row stride `stride`).
    #[allow(clippy::too_many_arguments)]
    fn compress_rect(
        &mut self,
        format: &Format,
        px: &[u32],
        stride: usize,
        x0: usize,
        y0: usize,
        rw: usize,
        rh: usize,
        effort: u8,
    ) -> Vec<u8> {
        let raw = pack(format, px, stride, x0, y0, rw, rh);
        let bpl = (rw * format.bits_per_pixel()).div_ceil(8);
        let bpp = (format.bits_per_pixel() / 8).max(1);
        let filters: &[Filter] = match (format, effort) {
            (Format::Indexed { .. }, _) | (Format::Grey { depth: 1..=4 }, _) => &[Filter::Fixed(0)],
            (_, 0..=1) => &[Filter::MinSum],
            (_, 2..=5) => &[Filter::MinSum, Filter::Fixed(0), Filter::Fixed(4)],
            _ => &[
                Filter::MinSum,
                Filter::Fixed(0),
                Filter::Fixed(1),
                Filter::Fixed(2),
                Filter::Fixed(3),
                Filter::Fixed(4),
            ],
        };
        let mut filtered = Vec::new();
        if filters.len() == 1 {
            filter_rows(&raw, rh, bpl, bpp, filters[0], &mut filtered);
            let mut out = Vec::new();
            self.deflater.zlib(&filtered, effort, &mut out);
            return out;
        }
        // Measure each filter at a moderate effort, then compress the best.
        let probe = effort.min(5);
        let mut best: Option<(usize, Filter)> = None;
        let mut out = Vec::new();
        for &f in filters {
            filter_rows(&raw, rh, bpl, bpp, f, &mut filtered);
            out.clear();
            self.deflater.zlib(&filtered, probe, &mut out);
            if best.is_none_or(|b| out.len() < b.0) {
                best = Some((out.len(), f));
            }
        }
        let f = best.expect("a filter").1;
        filter_rows(&raw, rh, bpl, bpp, f, &mut filtered);
        out.clear();
        self.deflater.zlib(&filtered, effort, &mut out);
        out
    }
}

/// Maps colours not in `palette` to the nearest entry (RGBA distance).
fn snap_to(f: &mut [u32], palette: &[[u8; 4]]) {
    if palette.is_empty() {
        return;
    }
    let mut map = ColorMap::new(10);
    for (i, c) in palette.iter().enumerate().take(256) {
        map.insert(key(c), i as u16);
    }
    for k in f.iter_mut() {
        if map.get(*k).is_none() {
            let b = k.to_le_bytes();
            let mut best = (u32::MAX, 0usize);
            for (i, c) in palette.iter().enumerate().take(256) {
                let d: u32 = (0..4)
                    .map(|j| (c[j] as i32 - b[j] as i32).unsigned_abs().pow(2))
                    .sum();
                if d < best.0 {
                    best = (d, i);
                }
            }
            *k = key(&palette[best.1]);
        }
    }
}

/// The palette's order: preferred colours first, then translucent before
/// opaque, each in order of appearance.
fn palette_order(colors: &[u32], palette: &PngPalette) -> Vec<u32> {
    let mut out = Vec::with_capacity(colors.len() + 1);
    let mut taken = ColorMap::new(10);
    let mut present = ColorMap::new(10);
    for &c in colors {
        present.insert(c, 0);
    }
    if let PngPalette::Prefer(p) = palette {
        for c in p {
            let k = key(c);
            if present.get(k).is_some() && taken.insert(k, 0) {
                out.push(k);
            }
        }
    }
    for &c in colors {
        if alpha(c) != 255 && taken.insert(c, 0) {
            out.push(c);
        }
    }
    for &c in colors {
        if taken.insert(c, 0) {
            out.push(c);
        }
    }
    out
}

fn indexed_format(mut palette: Vec<u32>, want_clear: bool) -> Format {
    let mut clear = palette.iter().position(|&k| alpha(k) == 0).map(|i| i as u8);
    if clear.is_none() && want_clear && palette.len() < 256 {
        palette.push(0);
        clear = Some((palette.len() - 1) as u8);
    }
    if palette.is_empty() {
        palette.push(0);
    }
    let depth = match palette.len() {
        0..=2 => 1,
        3..=4 => 2,
        5..=16 => 4,
        _ => 8,
    };
    Format::Indexed {
        depth,
        palette,
        clear,
    }
}

/// The bounding box of pixels that differ, or `None`.
fn changed_rect(a: &[u32], b: &[u32], w: usize, h: usize) -> Option<(usize, usize, usize, usize)> {
    let (mut x0, mut y0, mut x1, mut y1) = (usize::MAX, usize::MAX, 0, 0);
    for y in 0..h {
        let (ra, rb) = (&a[y * w..y * w + w], &b[y * w..y * w + w]);
        if ra == rb {
            continue;
        }
        let first = ra
            .iter()
            .zip(rb)
            .position(|(p, q)| p != q)
            .expect("differs");
        let last = w
            - 1
            - ra.iter()
                .rev()
                .zip(rb.iter().rev())
                .position(|(p, q)| p != q)
                .expect("differs");
        x0 = x0.min(first);
        x1 = x1.max(last + 1);
        y0 = y0.min(y);
        y1 = y + 1;
    }
    if x0 == usize::MAX {
        None
    } else {
        Some((x0, y0, x1 - x0, y1 - y0))
    }
}

/// Raw (unfiltered) rows of a rectangle in `format`.
fn pack(
    format: &Format,
    px: &[u32],
    stride: usize,
    x0: usize,
    y0: usize,
    rw: usize,
    rh: usize,
) -> Vec<u8> {
    let bpl = (rw * format.bits_per_pixel()).div_ceil(8);
    let mut out = vec![0u8; bpl * rh];
    match format {
        Format::Indexed { depth, palette, .. } => {
            let mut map = ColorMap::new(10);
            for (i, &k) in palette.iter().enumerate() {
                map.insert(k, i as u16);
            }
            let d = *depth as usize;
            let per = 8 / d;
            let mut last = (u32::MAX, 0u8);
            for y in 0..rh {
                let row = &mut out[y * bpl..(y + 1) * bpl];
                for x in 0..rw {
                    let k = px[(y0 + y) * stride + x0 + x];
                    let v = if k == last.0 {
                        last.1
                    } else {
                        let v = map.get(k).unwrap_or(0) as u8;
                        last = (k, v);
                        v
                    };
                    if d == 8 {
                        row[x] = v;
                    } else {
                        let shift = 8 - d * (x % per + 1);
                        row[x / per] |= v << shift;
                    }
                }
            }
        }
        Format::Grey { .. } => {
            for y in 0..rh {
                for x in 0..rw {
                    out[y * bpl + x] = px[(y0 + y) * stride + x0 + x] as u8;
                }
            }
        }
        Format::Rgb { .. } => {
            for y in 0..rh {
                for x in 0..rw {
                    let b = px[(y0 + y) * stride + x0 + x].to_le_bytes();
                    out[y * bpl + x * 3..y * bpl + x * 3 + 3].copy_from_slice(&b[..3]);
                }
            }
        }
        Format::Rgba => {
            for y in 0..rh {
                for x in 0..rw {
                    let b = px[(y0 + y) * stride + x0 + x].to_le_bytes();
                    out[y * bpl + x * 4..y * bpl + x * 4 + 4].copy_from_slice(&b);
                }
            }
        }
    }
    out
}

#[inline(always)]
fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let p = a as i16 + b as i16 - c as i16;
    let (pa, pb, pc) = (
        (p - a as i16).abs(),
        (p - b as i16).abs(),
        (p - c as i16).abs(),
    );
    if pa <= pb && pa <= pc {
        a
    } else if pb <= pc {
        b
    } else {
        c
    }
}

fn filter_row(kind: u8, row: &[u8], prior: Option<&[u8]>, bpp: usize, out: &mut Vec<u8>) {
    out.push(kind);
    let up = |i: usize| prior.map_or(0, |p| p[i]);
    for i in 0..row.len() {
        let a = if i >= bpp { row[i - bpp] } else { 0 };
        let b = up(i);
        let c = if i >= bpp { up(i - bpp) } else { 0 };
        let v = match kind {
            0 => row[i],
            1 => row[i].wrapping_sub(a),
            2 => row[i].wrapping_sub(b),
            3 => row[i].wrapping_sub(((a as u16 + b as u16) / 2) as u8),
            _ => row[i].wrapping_sub(paeth(a, b, c)),
        };
        out.push(v);
    }
}

/// Filters every row (with its filter-type byte) into `out`.
fn filter_rows(raw: &[u8], rows: usize, bpl: usize, bpp: usize, filter: Filter, out: &mut Vec<u8>) {
    out.clear();
    out.reserve(rows * (bpl + 1));
    let mut trial = Vec::with_capacity(bpl + 1);
    for y in 0..rows {
        let row = &raw[y * bpl..(y + 1) * bpl];
        let prior = if y > 0 {
            Some(&raw[(y - 1) * bpl..y * bpl])
        } else {
            None
        };
        match filter {
            Filter::Fixed(k) => filter_row(k, row, prior, bpp, out),
            Filter::MinSum => {
                let mut best = (u64::MAX, 0u8);
                for k in 0..5u8 {
                    trial.clear();
                    filter_row(k, row, prior, bpp, &mut trial);
                    let s: u64 = trial[1..]
                        .iter()
                        .map(|&v| (v as i8).unsigned_abs() as u64)
                        .sum();
                    if s < best.0 {
                        best = (s, k);
                    }
                }
                filter_row(best.1, row, prior, bpp, out);
            }
        }
    }
}

/// `delay_num / delay_den` for a delay in milliseconds.
fn delay_fraction(ms: u64) -> (u16, u16) {
    if ms <= 65535 {
        (ms as u16, 1000)
    } else if ms.div_ceil(10) <= 65535 {
        (((ms + 5) / 10) as u16, 100)
    } else {
        (((ms + 500) / 1000).min(65535) as u16, 1)
    }
}

/// CRC-32 for chunks (the shared `hash` crate's slicing-by-16 tables).
pub(crate) struct Crc {
    proto: hash::Crc32,
}

impl Crc {
    pub(crate) fn new() -> Self {
        Crc {
            proto: hash::Crc32::new(),
        }
    }
    /// The CRC of a chunk's type and data.
    pub(crate) fn of(&self, ty: &[u8], data: &[u8]) -> u32 {
        let mut c = self.proto.clone();
        c.update(ty);
        c.update(data);
        u32::from_be_bytes(c.finish())
    }
    fn chunk(&self, out: &mut Vec<u8>, ty: &[u8; 4], data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(ty);
        out.extend_from_slice(data);
        out.extend_from_slice(&self.of(ty, data).to_be_bytes());
    }
}

/// One RGBA image to a PNG.
pub fn encode_png(rgba: &[u8], width: u32, height: u32, effort: u8) -> Vec<u8> {
    let mut e = PngEncoder::new(PngOptions {
        width,
        height,
        effort,
        ..Default::default()
    });
    e.push(rgba, 0);
    e.finish()
}
