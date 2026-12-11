//! A PNG and APNG decoder, to RGBA with 8 bits a channel.
//!
//! TEMPORARY(sublime): a codec; Sublime will own it (see `codec`).
//!
//! Every colour type and bit depth the PNG specification allows (grey 1 to
//! 16 bits, RGB 8 and 16, palette 1 to 8, grey with alpha and RGBA 8 and
//! 16), `tRNS` transparency (palette alpha or a colour key), Adam7
//! interlacing, and the five row filters. 16-bit samples are rounded to 8
//! bits; low-depth grey is scaled to the full range.
//!
//! APNG (the `acTL`, `fcTL` and `fdAT` chunks) is composited the way the
//! specification and browsers do: each frame's rectangle is drawn over the
//! canvas (replacing it, or alpha-blended "over"), and afterwards disposed
//! of (left, cleared to transparent black, or restored to what was under
//! it; "restore" on the first frame clears). When the default image (the
//! `IDAT` data) has no `fcTL` before it, it is not part of the animation.
//!
//! Broken files are read the way browsers read them: chunks are walked
//! until `IEND`, the end of the data, or a chunk whose CRC is wrong
//! (ancillary chunks we do not use are skipped whatever their CRC); a
//! frame whose compressed data is cut short or damaged keeps the rows that
//! decoded, the rest staying transparent. An animation that breaks the
//! APNG rules (frame rectangles outside the image, sequence numbers out of
//! order, a missing or too-small first frame, bad disposal or blend values)
//! is shown as its default image alone, as browsers do. Sizes are checked
//! against a pixel limit before anything is allocated, and decompression
//! never produces more than a frame's rows need.

use crate::inflate::zlib_into;
use crate::png::{Crc, SIGNATURE};
use alloc::vec;
use alloc::vec::Vec;

/// Why a file could not be read at all.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PngError {
    NotPng,
    /// The header (IHDR) is missing or describes an impossible image.
    BadHeader,
    /// No image data.
    NoFrames,
    /// The picture is larger than the limit given.
    TooLarge,
}

/// A frame as found in the file.
#[derive(Clone, Debug)]
pub struct PngFrameInfo {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    /// The delay as written (`num / den` seconds; a `den` of 0 means 100).
    pub delay_num: u16,
    pub delay_den: u16,
    /// 0 none, 1 background (clear), 2 previous.
    pub dispose: u8,
    /// 0 source (replace), 1 over.
    pub blend: u8,
    /// Byte ranges of the compressed data (IDAT or fdAT payloads).
    parts: Vec<(usize, usize)>,
}

impl PngFrameInfo {
    /// The delay in milliseconds, rounded.
    pub fn delay_ms(&self) -> u32 {
        let den = if self.delay_den == 0 {
            100
        } else {
            self.delay_den as u64
        };
        ((self.delay_num as u64 * 1000 + den / 2) / den) as u32
    }
}

/// A parsed PNG or APNG.
pub struct PngDecoder {
    data: Vec<u8>,
    pub width: usize,
    pub height: usize,
    pub bit_depth: u8,
    pub color_type: u8,
    pub interlaced: bool,
    /// Animated (a valid APNG with at least one frame).
    pub animated: bool,
    /// `num_plays` of an APNG (0 = forever).
    pub plays: Option<u32>,
    /// PLTE with tRNS alpha.
    pub palette: Vec<[u8; 4]>,
    /// The tRNS colour key for grey (one value) and RGB images, as written.
    key: Option<[u16; 3]>,
    pub frames: Vec<PngFrameInfo>,
    next: usize,
    canvas: Vec<u8>,
    saved: Vec<u8>,
    pending_dispose: Option<(u8, [usize; 4])>,
    scratch: Vec<u8>,
    raw: Vec<u8>,
    frame_rgba: Vec<u8>,
}

fn be32(d: &[u8], i: usize) -> u32 {
    u32::from_be_bytes([d[i], d[i + 1], d[i + 2], d[i + 3]])
}

fn be16(d: &[u8], i: usize) -> u16 {
    u16::from_be_bytes([d[i], d[i + 1]])
}

/// Bits a pixel takes.
fn pixel_bits(color_type: u8, depth: u8) -> usize {
    let channels = match color_type {
        0 | 3 => 1,
        2 => 3,
        4 => 2,
        _ => 4,
    };
    channels * depth as usize
}

const ADAM7: [(usize, usize, usize, usize); 7] = [
    (0, 0, 8, 8),
    (4, 0, 8, 8),
    (0, 4, 4, 8),
    (2, 0, 4, 4),
    (0, 2, 2, 4),
    (1, 0, 2, 2),
    (0, 1, 1, 2),
];

impl PngDecoder {
    /// Parses the file's chunks. `max_pixels` bounds the canvas.
    pub fn open(data: &[u8], max_pixels: usize) -> Result<Self, PngError> {
        let d = data;
        if d.len() < 8 || d[..8] != SIGNATURE {
            return Err(PngError::NotPng);
        }
        let crc = Crc::new();
        let mut pos = 8;
        let mut ihdr: Option<(usize, usize, u8, u8, bool)> = None;
        let mut palette: Vec<[u8; 4]> = Vec::new();
        let mut trns: Option<(usize, usize)> = None;
        let mut actl: Option<(u32, u32)> = None;
        let mut default: Vec<(usize, usize)> = Vec::new();
        let mut frames: Vec<PngFrameInfo> = Vec::new();
        // The default image is frame 0 of the animation.
        let mut default_in_anim = false;
        let mut seen_idat = false;
        let mut anim_ok = true;
        let mut next_seq = 0u32;
        while pos + 8 <= d.len() {
            let len = be32(d, pos) as usize;
            let ty: [u8; 4] = d[pos + 4..pos + 8].try_into().expect("4 bytes");
            let body = pos + 8;
            let complete = len <= 0x7fff_ffff && body + len + 4 <= d.len();
            let end = if complete { body + len } else { d.len() };
            let ancillary = ty[0] & 0x20 != 0;
            let used = matches!(
                &ty,
                b"IHDR" | b"PLTE" | b"IDAT" | b"IEND" | b"tRNS" | b"acTL" | b"fcTL" | b"fdAT"
            );
            if complete && used && crc.of(&ty, &d[body..end]) != be32(d, end) {
                // A damaged chunk ends the file, as in browsers.
                break;
            }
            if !used {
                if !ancillary && ihdr.is_none() {
                    return Err(PngError::BadHeader);
                }
                if !complete {
                    break;
                }
                pos = end + 4;
                continue;
            }
            match &ty {
                b"IHDR" => {
                    if !complete || len < 13 || ihdr.is_some() {
                        return Err(PngError::BadHeader);
                    }
                    let w = be32(d, body) as usize;
                    let h = be32(d, body + 4) as usize;
                    let (depth, ct) = (d[body + 8], d[body + 9]);
                    let ok_depth = match ct {
                        0 => matches!(depth, 1 | 2 | 4 | 8 | 16),
                        3 => matches!(depth, 1 | 2 | 4 | 8),
                        2 | 4 | 6 => matches!(depth, 8 | 16),
                        _ => false,
                    };
                    if w == 0
                        || h == 0
                        || w > 0x7fff_ffff
                        || h > 0x7fff_ffff
                        || !ok_depth
                        || d[body + 10] != 0
                        || d[body + 11] != 0
                        || d[body + 12] > 1
                    {
                        return Err(PngError::BadHeader);
                    }
                    if w.saturating_mul(h) > max_pixels {
                        return Err(PngError::TooLarge);
                    }
                    ihdr = Some((w, h, depth, ct, d[body + 12] == 1));
                }
                _ if ihdr.is_none() => return Err(PngError::BadHeader),
                b"PLTE" => {
                    if complete && !seen_idat && palette.is_empty() {
                        palette = d[body..end]
                            .chunks_exact(3)
                            .take(256)
                            .map(|c| [c[0], c[1], c[2], 255])
                            .collect();
                    }
                }
                b"tRNS" => {
                    if complete && !seen_idat {
                        trns = Some((body, len));
                    }
                }
                b"acTL" => {
                    if complete && len >= 8 && !seen_idat && actl.is_none() {
                        actl = Some((be32(d, body), be32(d, body + 4)));
                    }
                }
                b"fcTL" => {
                    if !complete || len < 26 {
                        anim_ok = false;
                    } else if actl.is_some() {
                        let seq = be32(d, body);
                        if seq != next_seq {
                            anim_ok = false;
                        }
                        next_seq = seq.wrapping_add(1);
                        let (w, h) = ihdr.map(|i| (i.0, i.1)).expect("IHDR");
                        let f = PngFrameInfo {
                            width: be32(d, body + 4),
                            height: be32(d, body + 8),
                            x: be32(d, body + 12),
                            y: be32(d, body + 16),
                            delay_num: be16(d, body + 20),
                            delay_den: be16(d, body + 22),
                            dispose: d[body + 24],
                            blend: d[body + 25],
                            parts: Vec::new(),
                        };
                        let fits = f.width > 0
                            && f.height > 0
                            && (f.x as u64 + f.width as u64) <= w as u64
                            && (f.y as u64 + f.height as u64) <= h as u64;
                        if !fits || f.dispose > 2 || f.blend > 1 {
                            anim_ok = false;
                        }
                        if !seen_idat {
                            if frames.is_empty() {
                                default_in_anim = true;
                                if f.x != 0
                                    || f.y != 0
                                    || f.width as usize != w
                                    || f.height as usize != h
                                {
                                    anim_ok = false;
                                }
                            } else {
                                anim_ok = false;
                            }
                        }
                        frames.push(f);
                    }
                }
                b"IDAT" => {
                    if !default.is_empty() && seen_idat_ended(&default, pos) {
                        // IDAT chunks must be consecutive; a later one is ignored.
                    } else {
                        default.push((body, end));
                    }
                    seen_idat = true;
                }
                b"fdAT" => {
                    if len < 4 || !complete && end < body + 4 {
                        anim_ok = false;
                    } else if actl.is_some() {
                        let seq = be32(d, body);
                        if seq != next_seq {
                            anim_ok = false;
                        }
                        next_seq = seq.wrapping_add(1);
                        let first_is_default = default_in_anim && frames.len() == 1;
                        match frames.last_mut() {
                            Some(f) if !first_is_default => f.parts.push((body + 4, end)),
                            _ => anim_ok = false,
                        }
                    }
                }
                b"IEND" => break,
                _ => {}
            }
            if !complete {
                break;
            }
            pos = end + 4;
        }
        let (width, height, bit_depth, color_type, interlaced) = ihdr.ok_or(PngError::BadHeader)?;
        if color_type == 3 && palette.is_empty() {
            return Err(PngError::BadHeader);
        }
        let mut key = None;
        if let Some((at, len)) = trns {
            match color_type {
                3 => {
                    for (i, &a) in d[at..at + len].iter().enumerate().take(palette.len()) {
                        palette[i][3] = a;
                    }
                }
                0 if len >= 2 => key = Some([be16(d, at); 3]),
                2 if len >= 6 => key = Some([be16(d, at), be16(d, at + 2), be16(d, at + 4)]),
                _ => {}
            }
        }
        if default.is_empty() {
            return Err(PngError::NoFrames);
        }
        let plays = actl.map(|a| a.1);
        if default_in_anim && !frames.is_empty() {
            frames[0].parts = default.clone();
        }
        let animated = actl.is_some()
            && anim_ok
            && !frames.is_empty()
            && frames.iter().all(|f| !f.parts.is_empty());
        let frames = if animated {
            frames
        } else {
            vec![PngFrameInfo {
                x: 0,
                y: 0,
                width: width as u32,
                height: height as u32,
                delay_num: 0,
                delay_den: 0,
                dispose: 0,
                blend: 0,
                parts: default,
            }]
        };
        Ok(PngDecoder {
            data: data.to_vec(),
            width,
            height,
            bit_depth,
            color_type,
            interlaced,
            animated,
            plays: if animated { plays } else { None },
            palette,
            key,
            frames,
            next: 0,
            canvas: vec![0; width * height * 4],
            saved: Vec::new(),
            pending_dispose: None,
            scratch: Vec::new(),
            raw: Vec::new(),
            frame_rgba: Vec::new(),
        })
    }

    /// Restarts at the first frame.
    pub fn rewind(&mut self) {
        self.next = 0;
        self.canvas.iter_mut().for_each(|b| *b = 0);
        self.pending_dispose = None;
    }

    /// The picture (RGBA) after the last `next_frame`.
    pub fn canvas(&self) -> &[u8] {
        &self.canvas
    }

    /// Decodes the next frame onto the canvas; returns its index, or `None`
    /// after the last.
    pub fn next_frame(&mut self) -> Option<usize> {
        let k = self.next;
        if k >= self.frames.len() {
            return None;
        }
        self.next += 1;
        if let Some((dispose, [x0, y0, x1, y1])) = self.pending_dispose.take() {
            match dispose {
                1 => {
                    for y in y0..y1 {
                        self.canvas[(y * self.width + x0) * 4..(y * self.width + x1) * 4]
                            .iter_mut()
                            .for_each(|b| *b = 0);
                    }
                }
                2 if self.saved.len() == self.canvas.len() => {
                    self.canvas.copy_from_slice(&self.saved);
                }
                _ => {}
            }
        }
        let f = self.frames[k].clone();
        let mut dispose = f.dispose;
        if dispose == 2 && k == 0 {
            dispose = 1;
        }
        if dispose == 2 {
            self.saved.clear();
            self.saved.extend_from_slice(&self.canvas);
        }
        let (fw, fh) = (f.width as usize, f.height as usize);
        let valid = self.decode_rect(&f);
        let (x0, y0) = (f.x as usize, f.y as usize);
        let blend = f.blend == 1 && k > 0;
        for y in 0..fh {
            for x in 0..fw {
                let i = y * fw + x;
                if !valid[i] {
                    continue;
                }
                let s = &self.frame_rgba[i * 4..i * 4 + 4];
                let o = ((y0 + y) * self.width + x0 + x) * 4;
                if !blend || s[3] == 255 {
                    self.canvas[o..o + 4].copy_from_slice(s);
                } else if s[3] != 0 {
                    let dst = [
                        self.canvas[o],
                        self.canvas[o + 1],
                        self.canvas[o + 2],
                        self.canvas[o + 3],
                    ];
                    let out = over([s[0], s[1], s[2], s[3]], dst);
                    self.canvas[o..o + 4].copy_from_slice(&out);
                }
            }
        }
        self.pending_dispose = Some((dispose, [x0, y0, x0 + fw, y0 + fh]));
        Some(k)
    }

    /// Decodes a frame's rectangle into `frame_rgba`; returns which pixels
    /// came from the data.
    fn decode_rect(&mut self, f: &PngFrameInfo) -> Vec<bool> {
        let (fw, fh) = (f.width as usize, f.height as usize);
        let bits = pixel_bits(self.color_type, self.bit_depth);
        let bpp = (bits / 8).max(1);
        // Expected raw size, for the inflate limit.
        let passes: Vec<(usize, usize, usize, usize, usize, usize)> = if self.interlaced {
            ADAM7
                .iter()
                .map(|&(x0, y0, dx, dy)| {
                    let pw = if fw > x0 { (fw - x0).div_ceil(dx) } else { 0 };
                    let ph = if fh > y0 { (fh - y0).div_ceil(dy) } else { 0 };
                    (x0, y0, dx, dy, pw, ph)
                })
                .collect()
        } else {
            vec![(0, 0, 1, 1, fw, fh)]
        };
        let expected: usize = passes
            .iter()
            .filter(|p| p.4 > 0 && p.5 > 0)
            .map(|p| p.5 * (1 + (p.4 * bits).div_ceil(8)))
            .sum();
        let mut scratch = core::mem::take(&mut self.scratch);
        scratch.clear();
        for &(a, b) in &f.parts {
            scratch.extend_from_slice(&self.data[a..b]);
        }
        let mut raw = core::mem::take(&mut self.raw);
        raw.clear();
        raw.reserve(expected);
        let _ = zlib_into(&scratch, expected, &mut raw, false);
        self.scratch = scratch;
        self.frame_rgba.clear();
        self.frame_rgba.resize(fw * fh * 4, 0);
        let mut valid = vec![false; fw * fh];
        let mut off = 0;
        let mut row_rgba = Vec::new();
        'passes: for &(x0, y0, dx, dy, pw, ph) in &passes {
            if pw == 0 || ph == 0 {
                continue;
            }
            let bpl = (pw * bits).div_ceil(8);
            let mut prior = vec![0u8; bpl];
            for r in 0..ph {
                if off + 1 + bpl > raw.len() {
                    break 'passes;
                }
                let kind = raw[off];
                let row = &mut raw[off + 1..off + 1 + bpl];
                if !unfilter(kind, row, &prior, bpp) {
                    break 'passes;
                }
                prior.copy_from_slice(row);
                off += 1 + bpl;
                row_rgba.clear();
                self.to_rgba(&prior, pw, &mut row_rgba);
                let y = y0 + r * dy;
                for c in 0..pw {
                    let x = x0 + c * dx;
                    let i = y * fw + x;
                    self.frame_rgba[i * 4..i * 4 + 4].copy_from_slice(&row_rgba[c * 4..c * 4 + 4]);
                    valid[i] = true;
                }
            }
        }
        self.raw = raw;
        valid
    }

    /// One unfiltered row of `n` pixels to RGBA.
    fn to_rgba(&self, row: &[u8], n: usize, out: &mut Vec<u8>) {
        let depth = self.bit_depth as usize;
        let sample = |i: usize| -> u16 {
            match depth {
                16 => u16::from_be_bytes([row[2 * i], row[2 * i + 1]]),
                8 => row[i] as u16,
                _ => {
                    let per = 8 / depth;
                    let byte = row[i / per];
                    let shift = 8 - depth * (i % per + 1);
                    ((byte >> shift) & ((1 << depth) - 1) as u8) as u16
                }
            }
        };
        let to8 = |v: u16| -> u8 {
            match depth {
                16 => ((v as u32 * 255 + 32767) / 65535) as u8,
                8 => v as u8,
                _ => (v as u32 * 255 / ((1u32 << depth) - 1)) as u8,
            }
        };
        for i in 0..n {
            let px = match self.color_type {
                0 => {
                    let v = sample(i);
                    let g = to8(v);
                    let a = if self.key.is_some_and(|k| k[0] == v) {
                        0
                    } else {
                        255
                    };
                    [g, g, g, a]
                }
                2 => {
                    let (r, g, b) = (sample(3 * i), sample(3 * i + 1), sample(3 * i + 2));
                    let a = if self.key == Some([r, g, b]) { 0 } else { 255 };
                    [to8(r), to8(g), to8(b), a]
                }
                3 => {
                    let v = sample(i) as usize;
                    self.palette.get(v).copied().unwrap_or([0, 0, 0, 255])
                }
                4 => {
                    let g = to8(sample(2 * i));
                    [g, g, g, to8(sample(2 * i + 1))]
                }
                _ => [
                    to8(sample(4 * i)),
                    to8(sample(4 * i + 1)),
                    to8(sample(4 * i + 2)),
                    to8(sample(4 * i + 3)),
                ],
            };
            out.extend_from_slice(&px);
        }
    }
}

/// Whether an IDAT at `pos` is not right after the previous ones.
fn seen_idat_ended(parts: &[(usize, usize)], pos: usize) -> bool {
    parts.last().is_some_and(|&(_, end)| end + 4 != pos)
}

/// Reverses a row's filter in place; false for an unknown filter type.
fn unfilter(kind: u8, row: &mut [u8], prior: &[u8], bpp: usize) -> bool {
    let n = row.len();
    match kind {
        0 => {}
        1 => {
            for i in bpp..n {
                row[i] = row[i].wrapping_add(row[i - bpp]);
            }
        }
        2 => {
            for i in 0..n {
                row[i] = row[i].wrapping_add(prior[i]);
            }
        }
        3 => {
            for i in 0..n {
                let a = if i >= bpp { row[i - bpp] as u16 } else { 0 };
                row[i] = row[i].wrapping_add(((a + prior[i] as u16) / 2) as u8);
            }
        }
        4 => {
            for i in 0..n {
                let a = if i >= bpp { row[i - bpp] } else { 0 };
                let c = if i >= bpp { prior[i - bpp] } else { 0 };
                row[i] = row[i].wrapping_add(paeth(a, prior[i], c));
            }
        }
        _ => return false,
    }
    true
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

/// `src` over `dst`, non-premultiplied 8-bit, rounded.
fn over(src: [u8; 4], dst: [u8; 4]) -> [u8; 4] {
    let sa = src[3] as u32;
    let da = dst[3] as u32 * (255 - sa) / 255;
    let oa = sa + da;
    if oa == 0 {
        return [0; 4];
    }
    let mut out = [0u8; 4];
    for c in 0..3 {
        out[c] = ((src[c] as u32 * sa + dst[c] as u32 * da + oa / 2) / oa) as u8;
    }
    out[3] = oa as u8;
    out
}
