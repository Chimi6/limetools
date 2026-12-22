//! A streaming animated-GIF (GIF89a) encoder over palette-indexed frames.
//!
//! TEMPORARY(sublime): a codec; Sublime will own it (see `codec`).
//!
//! Frames arrive one at a time as a full-size array of codes: a palette
//! index, `KEEP` (show what is already there) or `CLEAR` (transparent).
//! The encoder keeps the picture the viewer sees, and for every frame:
//!
//! - writes only the rectangle that changed (pixels whose colour equals
//!   what is displayed are dropped from the frame, whatever code they came
//!   with);
//! - inside it, encodes unchanged pixels both as the transparent index and
//!   as their colour, and keeps whichever compresses smaller (long
//!   transparent runs usually win; a frame where nearly everything changed
//!   is often smaller without them);
//! - merges a frame that changes nothing into the previous frame's delay;
//! - turns pixels transparent (opaque before) by giving the previous frame
//!   the "restore to background" disposal, widened to cover them, which is
//!   why one frame is held back until the next arrives;
//! - with `set_lossy`, writes near colours where they make longer LZW
//!   strings, each within a set distance of the colour wanted, and keeps
//!   what is on screen where that is near enough;
//! - uses the smallest LZW code size the frame's indices allow, and
//!   rounds delays to centiseconds without drift (a 15 fps clip gets 7, 7,
//!   6, ... not 7 every frame), never below 2 (browsers play 0 and 1 as 10).

use crate::lzw::{Choices, LossyLzw, LzwEncoder, NEVER};
use crate::palette::ColorIndex;
use crate::remap::{CLEAR, KEEP};
use crate::sort::sort_by_key;
use alloc::vec;
use alloc::vec::Vec;

/// Settings for a GIF.
#[derive(Clone, Debug)]
pub struct GifOptions {
    pub width: u16,
    pub height: u16,
    /// `-1`: play once (no loop extension); `0`: loop forever; `n`: repeat
    /// `n` more times.
    pub repeat: i32,
    /// One palette for every frame (written as the global colour table). At
    /// most 255 colours if frames need transparency or the frame-difference
    /// optimisation: the next index is then the transparent one.
    pub global_palette: Option<Vec<[u8; 3]>>,
    /// Write only what changed from frame to frame (on by default). Off,
    /// every frame is written whole.
    pub optimize: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
struct Rect {
    x0: usize,
    y0: usize,
    x1: usize,
    y1: usize,
}

impl Rect {
    fn empty() -> Self {
        Rect {
            x0: usize::MAX,
            y0: usize::MAX,
            x1: 0,
            y1: 0,
        }
    }
    fn is_empty(&self) -> bool {
        self.x0 >= self.x1 || self.y0 >= self.y1
    }
    #[inline(always)]
    fn add(&mut self, x: usize, y: usize) {
        self.x0 = self.x0.min(x);
        self.y0 = self.y0.min(y);
        self.x1 = self.x1.max(x + 1);
        self.y1 = self.y1.max(y + 1);
    }
    fn union(&self, o: &Rect) -> Rect {
        if self.is_empty() {
            return *o;
        }
        if o.is_empty() {
            return *self;
        }
        Rect {
            x0: self.x0.min(o.x0),
            y0: self.y0.min(o.y0),
            x1: self.x1.max(o.x1),
            y1: self.y1.max(o.y1),
        }
    }
}

struct Pending {
    rect: Rect,
    /// The frame's codes, full size, already reduced to `KEEP` wherever the
    /// colour does not change.
    codes: Vec<u16>,
    /// `None`: the global palette.
    palette: Option<Vec<[u8; 3]>>,
    end_ms: u64,
    disposal: u8,
    /// Already compressed (lossy), for this rectangle.
    data: Option<(Rect, Vec<u8>)>,
}

/// The encoder. `push` frames, `take` the bytes written so far whenever
/// convenient (streaming), and `finish`.
pub struct GifEncoder {
    options: GifOptions,
    w: usize,
    h: usize,
    out: Vec<u8>,
    header_written: bool,
    finished: bool,
    /// What the viewer sees once the pending frame is shown.
    canvas: Vec<u32>,
    /// What the next frame is drawn over (the canvas after the pending
    /// frame's disposal).
    base: Vec<u32>,
    /// Scratch for the canvas after the frame being pushed.
    next: Vec<u32>,
    prepared: bool,
    /// The pending frame's disposal changed to clear pixels for the next.
    must_emit: bool,
    pending: Option<Pending>,
    time_ms: u64,
    emitted_cs: u64,
    frames_written: usize,
    lzw: LzwEncoder,
    scratch: [Vec<u8>; 2],
    /// A written frame's codes, reused for the next.
    spare: Vec<u16>,
    /// The largest distance (`far`) a written colour may be from the one
    /// wanted; 0 is lossless.
    lossy: u32,
    lossy_lzw: LossyLzw,
}

/// In a frame being compressed lossily: this pixel may also stay as it is,
/// which is near enough to the colour (the low byte) it should have.
const NEAR: u16 = 0x200;
/// Off-palette colours on screen that get their own row of near colours in a
/// lossy frame; past this many, such pixels are only kept as they are.
const EXTRA_ROWS: usize = 1024;

/// Pixels that could have stayed as they are, and were not written, did.
fn settle(frame: &mut [u16]) {
    for c in frame.iter_mut().filter(|c| **c & NEAR != 0) {
        *c = KEEP;
    }
}

/// How different two packed colours look: squared channel differences
/// weighted for the eye, `3 d^2` for a grey `d` levels away.
#[inline(always)]
fn far(a: u32, b: u32) -> u32 {
    let d = |s: u32| (a >> s & 255).abs_diff(b >> s & 255);
    let (r, g, b) = (d(16), d(8), d(0));
    (2 * r * r + 4 * g * g + 3 * b * b) / 3
}

/// `0` for transparent, else `0xff00_0000 | rgb`.
#[inline(always)]
fn pack(c: [u8; 3]) -> u32 {
    0xff00_0000 | (c[0] as u32) << 16 | (c[1] as u32) << 8 | c[2] as u32
}

/// Colour table size bits for at least `n` entries (2 to 256).
fn table_bits(n: usize) -> u32 {
    let mut bits = 1;
    while (1usize << bits) < n && bits < 8 {
        bits += 1;
    }
    bits
}

impl GifEncoder {
    pub fn new(options: GifOptions) -> Self {
        let (w, h) = (
            options.width.max(1) as usize,
            options.height.max(1) as usize,
        );
        GifEncoder {
            w,
            h,
            out: Vec::new(),
            header_written: false,
            finished: false,
            canvas: vec![0; w * h],
            base: vec![0; w * h],
            next: Vec::new(),
            prepared: false,
            must_emit: false,
            pending: None,
            time_ms: 0,
            emitted_cs: 0,
            frames_written: 0,
            lzw: LzwEncoder::new(),
            scratch: [Vec::new(), Vec::new()],
            spare: Vec::new(),
            lossy: 0,
            lossy_lzw: LossyLzw::default(),
            options,
        }
    }

    /// Lossy compression, 0 (none, the default) to 200: a pixel may be
    /// written up to `amount * 0.3` levels away from its colour. Needs the
    /// frame-difference optimisation. Set it before the first `push`.
    pub fn set_lossy(&mut self, amount: u8) {
        let d = amount.min(200) as u32 * 3;
        self.lossy = if self.options.optimize {
            3 * d * d / 100
        } else {
            0
        };
    }

    pub fn width(&self) -> usize {
        self.w
    }

    pub fn height(&self) -> usize {
        self.h
    }

    /// Frames written to the output so far (merged frames count once; the
    /// last pushed frame is held back until the next push or `finish`).
    pub fn frames_written(&self) -> usize {
        self.frames_written
    }

    /// Readies the next frame, whose transparent pixels `transparent(i)`
    /// gives, and returns what it will be drawn over: per pixel `0`
    /// (transparent) or `0xff00_0000 | rgb`. A remapper uses this to keep
    /// colours already on screen. Optional: `push` calls it when needed.
    pub fn prepare(&mut self, transparent: impl Fn(usize) -> bool) -> &[u32] {
        self.base.copy_from_slice(&self.canvas);
        self.must_emit = false;
        let mut cleared = Rect::empty();
        let w = self.w;
        for y in 0..self.h {
            let row = &self.canvas[y * w..y * w + w];
            let (mut first, mut last) = (usize::MAX, 0);
            for (x, &c) in row.iter().enumerate() {
                if c != 0 && transparent(y * w + x) {
                    first = first.min(x);
                    last = x;
                }
            }
            if first != usize::MAX {
                cleared.add(first, y);
                cleared.add(last, y);
            }
        }
        if let (false, Some(p)) = (cleared.is_empty(), &mut self.pending) {
            p.disposal = 2;
            p.rect = p.rect.union(&cleared);
            let r = p.rect;
            for y in r.y0..r.y1 {
                self.base[y * self.w + r.x0..y * self.w + r.x1]
                    .iter_mut()
                    .for_each(|c| *c = 0);
            }
            self.must_emit = true;
        }
        self.prepared = true;
        &self.base
    }

    /// Adds a frame: `codes` holds `width * height` values, each an index
    /// into `palette` (or the global palette when `palette` is `None`),
    /// `KEEP` or `CLEAR`. It is shown for `delay_ms` milliseconds.
    pub fn push(&mut self, codes: &[u16], palette: Option<&[[u8; 3]]>, delay_ms: u32) {
        assert!(!self.finished, "push after finish");
        let n = self.w * self.h;
        assert!(codes.len() >= n, "codes smaller than the frame");
        if !self.prepared {
            self.prepare(|i| codes[i] == CLEAR);
        }
        self.prepared = false;
        let colors: &[[u8; 3]] = match palette {
            Some(p) => p,
            None => self.options.global_palette.as_deref().unwrap_or(&[]),
        };
        let mut frame = core::mem::take(&mut self.spare);
        frame.clear();
        frame.resize(n, KEEP);
        let mut rect = Rect::empty();
        let mut next = core::mem::take(&mut self.next);
        next.clear();
        next.resize(n, 0);
        // Packed colours, one table read a pixel.
        let mut packed = [0xff00_0000u32; 256];
        for (k, &rgb) in colors.iter().take(256).enumerate() {
            packed[k] = pack(rgb);
        }
        let optimize = self.options.optimize;
        let lossy = self.lossy;
        let w = self.w;
        for y in 0..self.h {
            let (base, codes, next, frame) = (
                &self.base[y * w..y * w + w],
                &codes[y * w..y * w + w],
                &mut next[y * w..y * w + w],
                &mut frame[y * w..y * w + w],
            );
            let (mut first, mut last) = (usize::MAX, 0);
            for x in 0..w {
                let b = base[x];
                let c = codes[x];
                let mut color = match c {
                    KEEP => b,
                    CLEAR => 0,
                    j => packed[(j & 255) as usize],
                };
                if lossy > 0 && c < 256 && color != b && b != 0 && far(color, b) <= lossy {
                    color = b;
                    frame[x] = c | NEAR;
                }
                next[x] = color;
                if color != b || (!optimize && c != KEEP) {
                    first = first.min(x);
                    last = x;
                    frame[x] = if color == 0 { CLEAR } else { c };
                }
            }
            if !optimize {
                first = 0;
                last = w - 1;
            }
            if first != usize::MAX {
                rect.add(first, y);
                rect.add(last, y);
            }
        }
        let end = self.time_ms + delay_ms as u64;
        self.time_ms = end;
        if !self.options.optimize {
            rect = Rect {
                x0: 0,
                y0: 0,
                x1: self.w,
                y1: self.h,
            };
        }
        if let (true, Some(p)) = (rect.is_empty() && !self.must_emit, &mut self.pending) {
            // Nothing changed: the previous frame stays up longer.
            p.end_ms = end;
            self.next = next;
            self.spare = frame;
            return;
        }
        if rect.is_empty() {
            // Nothing to draw, but a frame must exist (the first frame, or
            // the one whose arrival clears pixels): one unchanged pixel.
            rect = Rect {
                x0: 0,
                y0: 0,
                x1: 1,
                y1: 1,
            };
        }
        let data = (lossy > 0).then(|| {
            let data = self.write_lossy(
                colors_len(palette, &self.options),
                &packed,
                rect,
                &mut frame,
                &mut next,
            );
            (rect, data)
        });
        if let Some(mut p) = self.pending.take() {
            // `self.canvas` still shows the pending frame here.
            self.write_frame(&mut p);
            self.spare = p.codes;
        }
        self.next = core::mem::replace(&mut self.canvas, next);
        self.pending = Some(Pending {
            rect,
            codes: frame,
            palette: palette.map(|p| p.to_vec()),
            end_ms: end,
            disposal: 1,
            data,
        });
    }

    /// Compresses a frame lossily, and changes its codes and the picture it
    /// leaves (`next`) to what was written.
    fn write_lossy(
        &mut self,
        colors: usize,
        packed: &[u32; 256],
        r: Rect,
        frame: &mut [u16],
        next: &mut [u32],
    ) -> Vec<u8> {
        let t = (colors < 256).then_some(colors as u8);
        let packed = &packed[..colors.min(256)];
        // Rows of near colours: the palette's own, the same where the pixel
        // may also stay as it is, transparent, then colours on screen that
        // are not in the palette, as they turn up.
        let mut costs: Vec<u32> = Vec::new();
        let mut candidates: Vec<Vec<u8>> = Vec::new();
        let mut row = |color: u32, keep: bool| {
            let mut near: Vec<(u32, u8)> = packed
                .iter()
                .enumerate()
                .map(|(j, &c)| (far(color, c), j as u8))
                .filter(|&(d, _)| color != 0 && d <= self.lossy)
                .collect();
            if let (true, Some(t)) = (keep, t) {
                near.push((0, t));
            }
            if near.is_empty() {
                let j = (0..packed.len()).min_by_key(|&j| far(color, packed[j]));
                near.push((0, j.unwrap_or(0) as u8));
            }
            sort_by_key(&mut near, |n| n.0);
            let id = candidates.len();
            costs.resize((id + 1) * 256, NEVER);
            for &(d, j) in &near {
                costs[id * 256 + j as usize] = d;
            }
            candidates.push(near.iter().map(|&(_, j)| j).collect());
            id as u16
        };
        for &c in packed {
            row(c, false);
        }
        for &c in packed {
            row(c, true);
        }
        let clear = row(0, true);
        let mut kept: Vec<(u32, u16)> = Vec::new();
        let mut last = (0, clear);
        let mut ids = Vec::with_capacity((r.x1 - r.x0) * (r.y1 - r.y0));
        for y in r.y0..r.y1 {
            for i in y * self.w + r.x0..y * self.w + r.x1 {
                ids.push(match frame[i] {
                    CLEAR => clear,
                    KEEP if next[i] == last.0 => last.1,
                    KEEP => {
                        let full = kept.len() >= EXTRA_ROWS && t.is_some();
                        let id = match kept.binary_search_by_key(&next[i], |k| k.0) {
                            Ok(k) => kept[k].1,
                            Err(_) if full => clear,
                            Err(k) => {
                                let id = row(next[i], true);
                                kept.insert(k, (next[i], id));
                                id
                            }
                        };
                        last = (next[i], id);
                        id
                    }
                    j if j & NEAR != 0 => packed.len() as u16 + (j & 255),
                    j => j,
                });
            }
        }
        let max = candidates.iter().flatten().max().copied().unwrap_or(0);
        let choices = Choices {
            ids: &ids,
            costs: &costs,
            candidates: &candidates,
        };
        let mut data = Vec::new();
        let mut chosen = core::mem::take(&mut self.scratch[0]);
        self.lossy_lzw
            .encode(&choices, code_size(max), &mut data, &mut chosen);
        // The exact pixels are written instead when they are as small, as
        // they can be for flat pictures at a low setting.
        if let Some(t) = t {
            let mut exact = core::mem::take(&mut self.scratch[1]);
            exact.clear();
            for y in r.y0..r.y1 {
                let row = &frame[y * self.w + r.x0..y * self.w + r.x1];
                exact.extend(row.iter().map(|&c| if c >= KEEP { t } else { c as u8 }));
            }
            let mut plain = Vec::new();
            let bits = code_size(exact.iter().max().copied().unwrap_or(0));
            self.lzw.encode(&exact, bits, &mut plain);
            self.scratch[1] = exact;
            if plain.len() <= data.len() {
                self.scratch[0] = chosen;
                settle(frame);
                return plain;
            }
        }
        let mut symbols = chosen.iter();
        for y in r.y0..r.y1 {
            for i in y * self.w + r.x0..y * self.w + r.x1 {
                let &s = symbols.next().expect("a symbol a pixel");
                if Some(s) != t {
                    frame[i] = s as u16;
                    next[i] = packed.get(s as usize).copied().unwrap_or(next[i]);
                } else if frame[i] != CLEAR {
                    frame[i] = KEEP;
                }
            }
        }
        self.scratch[0] = chosen;
        settle(frame);
        data
    }

    fn write_header(&mut self) {
        let o = &mut self.out;
        o.extend_from_slice(b"GIF89a");
        o.extend_from_slice(&(self.w as u16).to_le_bytes());
        o.extend_from_slice(&(self.h as u16).to_le_bytes());
        match &self.options.global_palette {
            Some(p) => {
                let bits = table_bits((p.len() + 1).min(256));
                o.push(0x80 | 0x70 | (bits - 1) as u8);
                o.push(0);
                o.push(0);
                for i in 0..1usize << bits {
                    o.extend_from_slice(&p.get(i).copied().unwrap_or([0; 3]));
                }
            }
            None => {
                o.push(0x70);
                o.push(0);
                o.push(0);
            }
        }
        if self.options.repeat >= 0 {
            o.extend_from_slice(&[0x21, 0xff, 0x0b]);
            o.extend_from_slice(b"NETSCAPE2.0");
            o.extend_from_slice(&[0x03, 0x01]);
            o.extend_from_slice(&(self.options.repeat.min(65535) as u16).to_le_bytes());
            o.push(0);
        }
        self.header_written = true;
    }

    /// Writes a held-back frame (while `canvas` shows it).
    fn write_frame(&mut self, p: &mut Pending) {
        if !self.header_written {
            self.write_header();
        }
        let global = self.options.global_palette.as_deref().unwrap_or(&[]);
        let colors: &[[u8; 3]] = p.palette.as_deref().unwrap_or(global);
        let transparent = if colors.len() < 256 {
            Some(colors.len() as u8)
        } else {
            None
        };
        let t = transparent.unwrap_or(0);
        let r = p.rect;
        let (rw, rh) = (r.x1 - r.x0, r.y1 - r.y0);

        let ready = match p.data.take() {
            Some((rect, data)) if rect == r => Some(data),
            _ => None,
        };
        let data = match ready {
            Some(data) => data,
            None => self.write_lossless(p, transparent, t),
        };
        // Index `t` is never a colour, so flagging it costs nothing.
        let t_flag = transparent.is_some();

        // Graphic control extension.
        let end_cs = (p.end_ms + 5) / 10;
        let delay = end_cs.saturating_sub(self.emitted_cs).clamp(2, 65535);
        self.emitted_cs += delay;
        let o = &mut self.out;
        o.extend_from_slice(&[0x21, 0xf9, 0x04]);
        o.push((p.disposal << 2) | t_flag as u8);
        o.extend_from_slice(&(delay as u16).to_le_bytes());
        o.push(t);
        o.push(0);
        // Image descriptor and local colour table.
        o.push(0x2c);
        for v in [r.x0, r.y0, rw, rh] {
            o.extend_from_slice(&(v as u16).to_le_bytes());
        }
        match &p.palette {
            Some(pal) => {
                let bits = table_bits((pal.len() + 1).min(256));
                o.push(0x80 | (bits - 1) as u8);
                for i in 0..1usize << bits {
                    o.extend_from_slice(&pal.get(i).copied().unwrap_or([0; 3]));
                }
            }
            None => o.push(0),
        }
        o.extend_from_slice(&data);
        self.frames_written += 1;
    }

    /// A frame's image data, its codes as they are.
    fn write_lossless(&mut self, p: &Pending, transparent: Option<u8>, t: u8) -> Vec<u8> {
        let global = self.options.global_palette.as_deref().unwrap_or(&[]);
        let colors: &[[u8; 3]] = p.palette.as_deref().unwrap_or(global);
        let r = p.rect;
        let (rw, rh) = (r.x1 - r.x0, r.y1 - r.y0);
        // Variant A: unchanged pixels transparent. Variant B: unchanged
        // pixels in their own colour where the palette has it.
        let mut a = core::mem::take(&mut self.scratch[0]);
        let mut b = core::mem::take(&mut self.scratch[1]);
        a.clear();
        b.clear();
        // Variant B only pays when few pixels are unchanged: with a quarter
        // or more of the rectangle unchanged, transparent runs always won
        // on the benchmark clips, so B is not tried (half the LZW time).
        let keeps: usize = (r.y0..r.y1)
            .map(|y| {
                p.codes[y * self.w + r.x0..y * self.w + r.x1]
                    .iter()
                    .filter(|&&c| c == KEEP)
                    .count()
            })
            .sum();
        let want_b = transparent.is_none() || keeps * 4 < rw * rh;
        let index = want_b.then(|| ColorIndex::new(colors));
        let (mut max_a, mut max_b) = (0u8, 0u8);
        if !want_b {
            // Unchanged and cleared pixels are the transparent index.
            for y in r.y0..r.y1 {
                for &c in &p.codes[y * self.w + r.x0..y * self.w + r.x1] {
                    let v = if c == KEEP || c == CLEAR { t } else { c as u8 };
                    max_a = max_a.max(v);
                    a.push(v);
                }
            }
        }
        for y in (r.y0..r.y1).filter(|_| want_b) {
            for x in r.x0..r.x1 {
                let i = y * self.w + x;
                let (va, vb) = match p.codes[i] {
                    KEEP => {
                        let shown = self.canvas[i];
                        let own = if shown == 0 || !want_b {
                            None
                        } else {
                            index
                                .as_ref()
                                .and_then(|ix| ix.get(shown & 0xff_ffff))
                                .map(|j| j as u8)
                        };
                        match (transparent, own) {
                            (Some(t), own) => (t, own.unwrap_or(t)),
                            (None, Some(v)) => (v, v),
                            (None, None) => {
                                let v = nearest(colors, shown);
                                (v, v)
                            }
                        }
                    }
                    CLEAR => (t, t),
                    j => (j as u8, j as u8),
                };
                max_a = max_a.max(va);
                max_b = max_b.max(vb);
                a.push(va);
                b.push(vb);
            }
        }
        let mut data = Vec::new();
        self.lzw.encode(&a, code_size(max_a), &mut data);
        if want_b && a != b {
            let mut data_b = Vec::new();
            self.lzw.encode(&b, code_size(max_b), &mut data_b);
            if data_b.len() < data.len() {
                data = data_b;
            }
        }
        self.scratch = [a, b];
        data
    }

    /// The bytes written since the last `take` (the GIF so far, in order).
    pub fn take(&mut self) -> Vec<u8> {
        core::mem::take(&mut self.out)
    }

    /// Writes the held-back frame and the trailer; returns the remaining
    /// bytes. An encoder given no frames writes a 1x1-pixel-transparent GIF
    /// of its size.
    pub fn finish(&mut self) -> Vec<u8> {
        if self.finished {
            return Vec::new();
        }
        if self.pending.is_none() {
            let n = self.w * self.h;
            let codes = vec![CLEAR; n];
            self.push(&codes, Some(&[]), 0);
        }
        if let Some(mut p) = self.pending.take() {
            self.write_frame(&mut p);
        }
        self.out.push(0x3b);
        self.finished = true;
        self.take()
    }
}

fn colors_len(local: Option<&[[u8; 3]]>, options: &GifOptions) -> usize {
    local
        .or(options.global_palette.as_deref())
        .map_or(0, <[_]>::len)
}

fn code_size(max: u8) -> u8 {
    let mut bits = 2;
    while bits < 8 && (max as u32) >= 1 << bits {
        bits += 1;
    }
    bits
}

fn nearest(colors: &[[u8; 3]], c: u32) -> u8 {
    let rgb = [(c >> 16) as u8, (c >> 8) as u8, c as u8];
    let mut best = (0usize, u32::MAX);
    for (i, p) in colors.iter().enumerate() {
        let d: u32 = (0..3)
            .map(|k| (p[k] as i32 - rgb[k] as i32).unsigned_abs().pow(2))
            .sum();
        if d < best.1 {
            best = (i, d);
        }
    }
    best.0 as u8
}
