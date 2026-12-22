//! The imagefx module as WebAssembly: C-ABI exports over the module's
//! linear memory, used by `imagefx.js`.
//!
//! Data goes in through one input buffer and comes out through one output
//! buffer, both owned by the module and kept from call to call:
//!
//! - `input(len) -> ptr`: the input buffer, at least `len` bytes. The host
//!   writes pixels (and palettes) there before a call.
//! - `output_ptr()`, `output_len()`: what the last call produced.
//!
//! Single images:
//!
//! - `quantize(w, h, colors, speed, dither, strength) -> n`: quantises the
//!   RGBA image in the input. Output: `n` palette entries as RGBA (the
//!   transparent entry, if any, last with alpha 0), then `w * h` indices.
//!   Returns `n | exact << 16`, or -1 on a bad size.
//! - `remap(w, h, colors, dither, strength) -> n`: the input holds the RGBA
//!   image, then `colors` palette entries as RGB. Output as `quantize`.
//!
//! Animations, by handle:
//!
//! - `anim_new(w, h, colors, speed, quality, dither, strength, flags,
//!   repeat) -> handle`: RGBA frames to a GIF. `flags` bit 0: a palette
//!   per frame; bit 1: no frame-difference optimisation; bits 8 to 15:
//!   lossy compression, 0 (none) to 200.
//! - `anim_observe(handle)`, `anim_push(handle, delay_ms)`: the RGBA frame
//!   in the input; `observe` adds it to the global palette, `push` encodes.
//! - `gif_new(w, h, colors, transparent, flags, repeat) -> handle`: frames
//!   already indexed. With `colors > 0`, the input holds the global palette
//!   (RGB); `flags` as `anim_new`; `transparent` (or -1) is the index meaning transparent.
//! - `gif_push(handle, colors, transparent, delay_ms)`: the input holds
//!   `w * h` indices, then, if `colors > 0`, this frame's palette (RGB).
//! - `gif_take(handle) -> len`: the GIF bytes written since the last take, in
//!   the output. `gif_finish(handle) -> len`: the rest, and frees the handle.
//!   `gif_free(handle)` drops one without finishing.
//!
//! PNG and APNG, by handle:
//!
//! - `png_new(w, h, colors, effort, flags, plays) -> handle`: with `colors >
//!   0` the input holds that many palette entries as RGBA: the palette to
//!   use exactly (flags bit 0 clear) or the preferred order (bit 0 set).
//!   Bit 1: no frame-difference optimisation; bit 2: never a palette.
//!   `plays`: 0 forever, n times.
//! - `png_push(handle, delay_ms, indexed) -> frames`: the input holds an
//!   RGBA frame, or with `indexed` one palette index a pixel (into the
//!   palette given to `png_new`).
//! - `gif_finish(handle)` ends a PNG too (one frame: a plain PNG).
//!
//! Decoding GIF, PNG and APNG, by handle:
//!
//! - `decode_open(len, max_pixels) -> handle`: the input holds the file.
//!   -2: not a GIF or PNG, -3: bad header, -4: no image, -5: too large.
//! - `decode_info(handle) -> len`: output: kind (1 GIF, 2 PNG), width,
//!   height, frame count, repeat (as `gif_new` takes it), comment count,
//!   as u32 little-endian; then each comment as a u32 length and bytes.
//! - `decode_next(handle) -> index`: decodes the next frame onto the
//!   canvas (`decode_canvas(handle) -> ptr`, width * height RGBA); output:
//!   index, x, y, width, height, delay ms, dispose, blend, transparent
//!   index (or -1), as u32. -2 after the last frame.
//! - `decode_raw(handle) -> index` (GIF): output as `decode_next`, then the
//!   palette size and palette (RGB), then the frame's own indices.
//! - `decode_rewind(handle)`; `gif_free(handle)` frees any handle.
//!
//! `dither`: 0 none, 1 Floyd–Steinberg, 2 Atkinson, 3 Bayer, 4 blue noise.
//! `strength` is 0 to 100. Every call returns -1 for a bad handle or size.
//! There is no `unsafe` here: the host reads and writes memory through the
//! pointers these return, and Rust only ever sees its own `Vec`s.

// The file formats come through `imagefx::codec` only (TEMPORARY(sublime):
// Sublime will own them; the exports below stay as they are).
use imagefx::codec::{
    DecodeError, Decoder, GifEncoder, GifOptions, PngEncoder, PngOptions, PngPalette,
};
use imagefx::{
    AnimEncoder, AnimOptions, CLEAR, Dither, Indexed, PaletteMode, QuantizeOptions, RemapOptions,
};
use std::cell::RefCell;

const VERSION: &str = env!("CARGO_PKG_VERSION");

/// An indexed-frame encoder, with the transparent index taken out of a
/// full 256-colour palette when there is one (so the encoder has a free
/// slot for transparency).
struct Indexed256 {
    gif: GifEncoder,
    /// The caller's transparent index for the global palette.
    transparent: Option<u8>,
    /// The global palette was full and `transparent` was taken out of it.
    dropped: bool,
    codes: Vec<u16>,
}

/// A PNG writer, with the palette indexed frames refer to.
struct Png {
    png: PngEncoder,
    palette: Vec<[u8; 4]>,
}

enum Slot {
    Anim(Box<AnimEncoder>),
    Gif(Box<Indexed256>),
    Png(Box<Png>),
    Decode(Box<Decoder>),
}

struct State {
    input: Vec<u8>,
    output: Vec<u8>,
    slots: Vec<Option<Slot>>,
}

thread_local! {
    static STATE: RefCell<State> = const { RefCell::new(State { input: Vec::new(), output: Vec::new(), slots: Vec::new() }) };
}

#[unsafe(no_mangle)]
pub extern "C" fn input(len: usize) -> *mut u8 {
    STATE.with_borrow_mut(|s| {
        if s.input.len() < len {
            s.input.resize(len, 0);
        }
        s.input.as_mut_ptr()
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn output_ptr() -> *const u8 {
    STATE.with_borrow(|s| s.output.as_ptr())
}

#[unsafe(no_mangle)]
pub extern "C" fn output_len() -> usize {
    STATE.with_borrow(|s| s.output.len())
}

#[unsafe(no_mangle)]
pub extern "C" fn version_ptr() -> *const u8 {
    VERSION.as_ptr()
}

#[unsafe(no_mangle)]
pub extern "C" fn version_len() -> usize {
    VERSION.len()
}

fn pixels(w: u32, h: u32) -> Option<usize> {
    if w == 0 || h == 0 || w > 65535 || h > 65535 {
        return None;
    }
    (w as usize).checked_mul(h as usize)
}

fn remap_options(dither: u32, strength: u32) -> RemapOptions {
    RemapOptions {
        dither: Dither::from_code(dither),
        strength: strength.min(100) as f32 / 100.0,
    }
}

fn write_indexed(out: &mut Vec<u8>, r: &Indexed) -> i32 {
    out.clear();
    for (i, c) in r.palette.iter().enumerate() {
        let a = if Some(i as u8) == r.transparent {
            0
        } else {
            255
        };
        out.extend_from_slice(&[c[0], c[1], c[2], a]);
    }
    out.extend_from_slice(&r.indices);
    r.palette.len() as i32 | (r.exact as i32) << 16
}

#[unsafe(no_mangle)]
pub extern "C" fn quantize(
    w: u32,
    h: u32,
    colors: u32,
    speed: u32,
    dither: u32,
    strength: u32,
) -> i32 {
    STATE.with_borrow_mut(|s| {
        let Some(n) = pixels(w, h) else { return -1 };
        if s.input.len() < n * 4 {
            return -1;
        }
        let q = QuantizeOptions {
            max_colors: colors.clamp(1, 256) as usize,
            speed: speed.clamp(1, 10) as u8,
        };
        let r = imagefx::quantize_rgba(
            &s.input[..n * 4],
            w as usize,
            h as usize,
            &q,
            &remap_options(dither, strength),
        );
        write_indexed(&mut s.output, &r)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn remap(w: u32, h: u32, colors: u32, dither: u32, strength: u32) -> i32 {
    STATE.with_borrow_mut(|s| {
        let Some(n) = pixels(w, h) else { return -1 };
        let k = colors as usize;
        if k == 0 || k > 256 || s.input.len() < n * 4 + k * 3 {
            return -1;
        }
        let palette: Vec<[u8; 3]> = s.input[n * 4..n * 4 + k * 3]
            .chunks_exact(3)
            .map(|c| [c[0], c[1], c[2]])
            .collect();
        let r = imagefx::remap_rgba(
            &s.input[..n * 4],
            w as usize,
            h as usize,
            &palette,
            &remap_options(dither, strength),
        );
        write_indexed(&mut s.output, &r)
    })
}

fn add_slot(s: &mut State, slot: Slot) -> i32 {
    if let Some(i) = s.slots.iter().position(Option::is_none) {
        s.slots[i] = Some(slot);
        return i as i32;
    }
    s.slots.push(Some(slot));
    (s.slots.len() - 1) as i32
}

#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub extern "C" fn anim_new(
    w: u32,
    h: u32,
    colors: u32,
    speed: u32,
    quality: u32,
    dither: u32,
    strength: u32,
    flags: u32,
    repeat: i32,
) -> i32 {
    STATE.with_borrow_mut(|s| {
        if pixels(w, h).is_none() {
            return -1;
        }
        let options = AnimOptions {
            width: w as u16,
            height: h as u16,
            colors: colors.clamp(2, 256) as usize,
            speed: speed.clamp(1, 10) as u8,
            quality: quality.clamp(1, 100) as u8,
            dither: Dither::from_code(dither),
            dither_strength: strength.min(100) as f32 / 100.0,
            palette: if flags & 1 != 0 {
                PaletteMode::PerFrame
            } else {
                PaletteMode::Global
            },
            repeat: repeat.max(-1),
            optimize: flags & 2 == 0,
            lossy: ((flags >> 8) & 255).min(200) as u8,
        };
        add_slot(s, Slot::Anim(Box::new(AnimEncoder::new(options))))
    })
}

fn with_anim(handle: i32, f: impl FnOnce(&mut AnimEncoder, &[u8]) -> i32) -> i32 {
    STATE.with_borrow_mut(|s| {
        let State { input, slots, .. } = s;
        match slots.get_mut(handle as usize) {
            Some(Some(Slot::Anim(a))) => f(a, input),
            _ => -1,
        }
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn anim_observe(handle: i32) -> i32 {
    with_anim(handle, |a, input| {
        let n = a_pixels(a);
        if input.len() < n * 4 {
            return -1;
        }
        a.observe(&input[..n * 4]);
        0
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn anim_push(handle: i32, delay_ms: u32) -> i32 {
    with_anim(handle, |a, input| {
        let n = a_pixels(a);
        if input.len() < n * 4 {
            return -1;
        }
        a.push(&input[..n * 4], delay_ms);
        a.frames() as i32
    })
}

fn a_pixels(a: &AnimEncoder) -> usize {
    a.width() * a.height()
}

#[unsafe(no_mangle)]
pub extern "C" fn gif_new(
    w: u32,
    h: u32,
    colors: u32,
    transparent: i32,
    flags: u32,
    repeat: i32,
) -> i32 {
    STATE.with_borrow_mut(|s| {
        if pixels(w, h).is_none() || colors > 256 || s.input.len() < colors as usize * 3 {
            return -1;
        }
        let transparent = u8::try_from(transparent)
            .ok()
            .filter(|&t| (t as u32) < colors.max(256));
        let mut global = None;
        let mut dropped = false;
        if colors > 0 {
            let mut p: Vec<[u8; 3]> = s.input[..colors as usize * 3]
                .chunks_exact(3)
                .map(|c| [c[0], c[1], c[2]])
                .collect();
            if let (256, Some(t)) = (p.len(), transparent) {
                p.remove(t as usize);
                dropped = true;
            }
            global = Some(p);
        }
        let mut gif = GifEncoder::new(GifOptions {
            width: w as u16,
            height: h as u16,
            repeat: repeat.max(-1),
            global_palette: global,
            optimize: flags & 2 == 0,
        });
        gif.set_lossy(((flags >> 8) & 255).min(200) as u8);
        let n = (w * h) as usize;
        add_slot(
            s,
            Slot::Gif(Box::new(Indexed256 {
                gif,
                transparent,
                dropped,
                codes: vec![0; n],
            })),
        )
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn gif_push(handle: i32, colors: u32, transparent: i32, delay_ms: u32) -> i32 {
    STATE.with_borrow_mut(|s| {
        let State { input, slots, .. } = s;
        let Some(Some(Slot::Gif(g))) = slots.get_mut(handle as usize) else {
            return -1;
        };
        let n = g.gif.width() * g.gif.height();
        let k = colors as usize;
        if k > 256 || input.len() < n + k * 3 {
            return -1;
        }
        let (t, dropped, local) = if k > 0 {
            let mut p: Vec<[u8; 3]> = input[n..n + k * 3]
                .chunks_exact(3)
                .map(|c| [c[0], c[1], c[2]])
                .collect();
            let t = u8::try_from(transparent).ok().filter(|&t| (t as usize) < k);
            let mut dropped = false;
            if let (256, Some(t)) = (p.len(), t) {
                p.remove(t as usize);
                dropped = true;
            }
            (t, dropped, Some(p))
        } else {
            (g.transparent, g.dropped, None)
        };
        for (code, &v) in g.codes.iter_mut().zip(&input[..n]) {
            *code = match t {
                Some(t) if v == t => CLEAR,
                Some(t) if dropped && v > t => v as u16 - 1,
                _ => v as u16,
            };
        }
        g.gif.push(&g.codes, local.as_deref(), delay_ms);
        g.gif.frames_written() as i32
    })
}

fn take_from(s: &mut State, handle: i32, finish: bool) -> i32 {
    let bytes = match s.slots.get_mut(handle as usize) {
        Some(Some(Slot::Anim(a))) => {
            if finish {
                a.finish()
            } else {
                a.take()
            }
        }
        Some(Some(Slot::Gif(g))) => {
            if finish {
                g.gif.finish()
            } else {
                g.gif.take()
            }
        }
        Some(Some(Slot::Png(p))) => {
            if finish {
                p.png.finish()
            } else {
                Vec::new()
            }
        }
        _ => return -1,
    };
    if finish {
        s.slots[handle as usize] = None;
    }
    s.output = bytes;
    s.output.len() as i32
}

#[unsafe(no_mangle)]
pub extern "C" fn gif_take(handle: i32) -> i32 {
    STATE.with_borrow_mut(|s| take_from(s, handle, false))
}

#[unsafe(no_mangle)]
pub extern "C" fn gif_finish(handle: i32) -> i32 {
    STATE.with_borrow_mut(|s| take_from(s, handle, true))
}

#[unsafe(no_mangle)]
pub extern "C" fn gif_free(handle: i32) -> i32 {
    STATE.with_borrow_mut(|s| match s.slots.get_mut(handle as usize) {
        Some(slot @ Some(_)) => {
            *slot = None;
            0
        }
        _ => -1,
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn png_new(w: u32, h: u32, colors: u32, effort: u32, flags: u32, plays: u32) -> i32 {
    STATE.with_borrow_mut(|s| {
        let k = colors as usize;
        if pixels(w, h).is_none() || k > 256 || s.input.len() < k * 4 {
            return -1;
        }
        let palette: Vec<[u8; 4]> = s.input[..k * 4]
            .chunks_exact(4)
            .map(|c| [c[0], c[1], c[2], c[3]])
            .collect();
        let mode = match (k, flags & 1) {
            (0, _) => PngPalette::Auto,
            (_, 0) => PngPalette::Exact(palette.clone()),
            _ => PngPalette::Prefer(palette.clone()),
        };
        let png = PngEncoder::new(PngOptions {
            width: w,
            height: h,
            effort: effort.min(9) as u8,
            palette: mode,
            truecolor: flags & 4 != 0,
            plays,
            optimize: flags & 2 == 0,
        });
        add_slot(s, Slot::Png(Box::new(Png { png, palette })))
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn png_push(handle: i32, delay_ms: u32, indexed: u32) -> i32 {
    STATE.with_borrow_mut(|s| {
        let State { input, slots, .. } = s;
        let Some(Some(Slot::Png(p))) = slots.get_mut(handle as usize) else {
            return -1;
        };
        let n = p.png.width() * p.png.height();
        if indexed != 0 {
            if input.len() < n || p.palette.is_empty() {
                return -1;
            }
            p.png.push_indexed(&input[..n], &p.palette, delay_ms);
        } else {
            if input.len() < n * 4 {
                return -1;
            }
            p.png.push(&input[..n * 4], delay_ms);
        }
        p.png.frames() as i32
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn decode_open(len: usize, max_pixels: u32) -> i32 {
    STATE.with_borrow_mut(|s| {
        if s.input.len() < len {
            return -1;
        }
        let limit = if max_pixels == 0 {
            1 << 28
        } else {
            max_pixels as usize
        };
        match Decoder::open(&s.input[..len], limit) {
            Ok(d) => add_slot(s, Slot::Decode(Box::new(d))),
            Err(DecodeError::Unknown) => -2,
            Err(DecodeError::BadHeader) => -3,
            Err(DecodeError::NoFrames) => -4,
            Err(DecodeError::TooLarge) => -5,
        }
    })
}

fn with_decoder(handle: i32, f: impl FnOnce(&mut Decoder, &mut Vec<u8>) -> i32) -> i32 {
    STATE.with_borrow_mut(|s| {
        let State { output, slots, .. } = s;
        match slots.get_mut(handle as usize) {
            Some(Some(Slot::Decode(d))) => f(d, output),
            _ => -1,
        }
    })
}

fn put_u32s(out: &mut Vec<u8>, v: &[u32]) {
    for x in v {
        out.extend_from_slice(&x.to_le_bytes());
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn decode_info(handle: i32) -> i32 {
    with_decoder(handle, |d, out| {
        out.clear();
        let d: &Decoder = d;
        let comments: &[Vec<u8>] = match d {
            Decoder::Gif(g) => &g.comments,
            Decoder::Png(_) => &[],
        };
        let kind = match d {
            Decoder::Gif(_) => 1,
            Decoder::Png(_) => 2,
        };
        put_u32s(
            out,
            &[
                kind,
                d.width() as u32,
                d.height() as u32,
                d.frame_count() as u32,
                d.repeat() as u32,
                comments.len() as u32,
            ],
        );
        for c in comments {
            put_u32s(out, &[c.len() as u32]);
            out.extend_from_slice(c);
        }
        out.len() as i32
    })
}

fn put_meta(out: &mut Vec<u8>, d: &Decoder, k: usize) {
    let m = d.meta(k).expect("a frame");
    put_u32s(
        out,
        &[
            k as u32,
            m.x,
            m.y,
            m.width,
            m.height,
            m.delay_ms,
            m.dispose as u32,
            m.blend as u32,
            m.transparent.map_or(u32::MAX, |t| t as u32),
        ],
    );
}

#[unsafe(no_mangle)]
pub extern "C" fn decode_next(handle: i32) -> i32 {
    with_decoder(handle, |d, out| {
        out.clear();
        match d.next_frame() {
            Some(k) => {
                put_meta(out, d, k);
                k as i32
            }
            None => -2,
        }
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn decode_canvas(handle: i32) -> *const u8 {
    STATE.with_borrow(|s| match s.slots.get(handle as usize) {
        Some(Some(Slot::Decode(d))) => d.canvas().as_ptr(),
        _ => core::ptr::null(),
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn decode_raw(handle: i32) -> i32 {
    STATE.with_borrow_mut(|s| {
        let State { output, slots, .. } = s;
        let Some(Some(Slot::Decode(d))) = slots.get_mut(handle as usize) else {
            return -1;
        };
        let Decoder::Gif(g) = d.as_mut() else {
            return -3;
        };
        let Some((k, indices, palette)) = g.next_raw() else {
            return -2;
        };
        let (indices, palette) = (indices.to_vec(), palette.to_vec());
        let d: &Decoder = d;
        output.clear();
        put_meta(output, d, k);
        put_u32s(output, &[palette.len() as u32]);
        for c in &palette {
            output.extend_from_slice(c);
        }
        output.extend_from_slice(&indices);
        k as i32
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn decode_rewind(handle: i32) -> i32 {
    with_decoder(handle, |d, _| {
        d.rewind();
        0
    })
}
