//! The audio module as WebAssembly: C-ABI exports over the module's linear
//! memory, used by `audio.js`.
//!
//! Everything is a streaming **processor** behind a handle (a small
//! positive integer; 0 means the call failed, and `error_ptr`/`error_len`
//! say why):
//!
//! - `stretch_new(channels, rate, speed, pitch, method)`: method 0 is
//!   WSOLA, 1 the phase vocoder.
//! - `resample_new(channels, from, to, quality)`: quality 0 fast, 1 high.
//! - `meter_new(channels, rate)`: BS.1770 / EBU R128 loudness and true peak.
//! - `limiter_new(channels, rate, gain_db, ceiling_dbtp, release_ms,
//!   lookahead_ms)`: gain, then a look-ahead true-peak limiter.
//! - `fader_new(channels, total_frames, fade_in, fade_out, shape, gain_db)`:
//!   gain and fades over a stream of known length.
//! - `peaks_new(channels, bin)`: min/max pyramid.
//! - `levels_new(channels, hop)`: a level envelope for silence detection
//!   (dBFS RMS of the loudest channel per `hop` frames).
//! - `denoise_new(channels, rate, reduction_db, sensitivity)`: the
//!   spectral-gate denoiser; chunks processed with flag 8 are its noise
//!   profile (no output), the rest the signal.
//!
//! Then, any number of times: `input(h, frames) -> ptr` gives the
//! processor's input buffer (planar: channel c at ptr + 4·c·frames; or
//! interleaved, frames × channels, with flag 1), the host writes there,
//! and `process(h, frames, flags) -> out_frames` runs it (flags: 1 input
//! interleaved, 2 output interleaved too, 4 this is the end of the stream:
//! flush, 8 a denoiser's noise profile). `output(h, c) -> ptr` is channel c's output and
//! `output_interleaved(h)` the interleaved one, valid until the next call.
//! `destroy(h)` releases the processor.
//!
//! Results: `meter_result(h) -> ptr` to f64s [integrated LUFS, range LU,
//! momentary max, short-term max, true peak dBTP, sample peak dBFS,
//! seconds, then each channel's true peak] (-inf for silence), and
//! `meter_series(h, kind) -> ptr` / `meter_series_len(h)` (f32 LUFS every
//! 100 ms; kind 0 momentary, 1 short-term). Peaks after the final
//! `process`: `peaks_levels(h)`, `peaks_level(h, level, channel) -> ptr`
//! and `peaks_level_len(h, level)` (min/max pairs). Levels after the final
//! `process`: `levels_ptr(h)` / `levels_len(h)` (f32 dBFS).
//!
//! Silence search, on an envelope the host writes into `scratch(n)`:
//! `find_silences(n, hop, frames, threshold_db, min_frames, pad_frames)`
//! returns the number of spans (or -1), and `spans_ptr()` points at them
//! as f64 pairs [start, end) in frames.
//!
//! There is no `unsafe` here: the host reads and writes memory through the
//! pointers these return, and Rust only ever sees its own `Vec`s. Bad
//! arguments are refused with a message, never a trap.

use audio::limits::*;
use audio::{
    Denoiser, FadeShape, LevelMeter, Limiter, Loudness, Meter, Method, Peaks, Quality, Resampler,
    Stretcher, apply_fades, find_silences as find_spans,
};
use std::cell::RefCell;

const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The largest chunk one `process` call takes (frames).
const MAX_FRAMES: usize = 1 << 22;

enum Proc {
    Stretch(Box<Stretcher>),
    Resample(Box<Resampler>),
    Meter(Box<Meter>, Vec<f64>),
    Limiter(Box<Limiter>),
    Fader {
        pos: u64,
        total: u64,
        fade_in: u64,
        fade_out: u64,
        shape: FadeShape,
        gain: f32,
    },
    Peaks(Option<Box<Peaks>>, Vec<Vec<Vec<f32>>>),
    Levels(Option<Box<LevelMeter>>, Vec<f32>),
    Denoise(Box<Denoiser>),
}

struct Slot {
    proc: Proc,
    ch: usize,
    input: Vec<f32>,
    planar: Vec<Vec<f32>>,
    out: Vec<Vec<f32>>,
    inter: Vec<f32>,
    done: bool,
}

struct State {
    slots: Vec<Option<Slot>>,
    error: &'static str,
    scratch: Vec<f32>,
    spans: Vec<f64>,
}

thread_local! {
    static STATE: RefCell<State> = const { RefCell::new(State {
        slots: Vec::new(),
        error: "",
        scratch: Vec::new(),
        spans: Vec::new(),
    }) };
}

fn fail(msg: &'static str) -> u32 {
    STATE.with_borrow_mut(|s| s.error = msg);
    0
}

fn add(ch: usize, proc: Proc) -> u32 {
    STATE.with_borrow_mut(|s| {
        let slot = Slot {
            proc,
            ch,
            input: Vec::new(),
            planar: vec![Vec::new(); ch],
            out: vec![Vec::new(); ch],
            inter: Vec::new(),
            done: false,
        };
        if let Some(i) = s.slots.iter().position(Option::is_none) {
            s.slots[i] = Some(slot);
            i as u32 + 1
        } else {
            s.slots.push(Some(slot));
            s.slots.len() as u32
        }
    })
}

fn slot(slots: &mut [Option<Slot>], h: u32) -> Option<&mut Slot> {
    slots
        .get_mut((h as usize).wrapping_sub(1))
        .and_then(Option::as_mut)
}

fn check_channels(ch: u32) -> bool {
    ch >= 1 && ch as usize <= MAX_CHANNELS
}

fn check_rate(rate: f64) -> bool {
    rate.is_finite() && (MIN_RATE..=MAX_RATE).contains(&rate)
}

#[unsafe(no_mangle)]
pub extern "C" fn stretch_new(
    channels: u32,
    rate: f64,
    speed: f64,
    pitch: f64,
    method: u32,
) -> u32 {
    if !check_channels(channels) {
        return fail("channels must be 1 to 32");
    }
    if !check_rate(rate) {
        return fail("sample rate must be 1000 to 768000 Hz");
    }
    if !(speed.is_finite() && (MIN_SPEED..=MAX_SPEED).contains(&speed)) {
        return fail("speed must be 0.25 to 4");
    }
    if !(pitch.is_finite() && (MIN_PITCH..=MAX_PITCH).contains(&pitch)) {
        return fail("pitch must be 0.25 to 4 (two octaves down to two up)");
    }
    if !(MIN_CORE_SPEED..=MAX_CORE_SPEED).contains(&(speed / pitch)) {
        return fail("speed / pitch must be 0.125 to 4");
    }
    let method = match method {
        0 => Method::Wsola,
        1 => Method::Vocoder,
        _ => return fail("unknown stretch method"),
    };
    add(
        channels as usize,
        Proc::Stretch(Box::new(Stretcher::new(
            channels as usize,
            rate,
            speed,
            pitch,
            method,
        ))),
    )
}

#[unsafe(no_mangle)]
pub extern "C" fn resample_new(channels: u32, from: f64, to: f64, quality: u32) -> u32 {
    if !check_channels(channels) {
        return fail("channels must be 1 to 32");
    }
    if !check_rate(from) || !check_rate(to) {
        return fail("sample rates must be 1000 to 768000 Hz");
    }
    if from / to > 16.0 || to / from > 16.0 {
        return fail("the rate can change at most 16 times");
    }
    let q = if quality == 0 {
        Quality::Fast
    } else {
        Quality::High
    };
    add(
        channels as usize,
        Proc::Resample(Box::new(Resampler::new(channels as usize, from, to, q))),
    )
}

#[unsafe(no_mangle)]
pub extern "C" fn meter_new(channels: u32, rate: f64) -> u32 {
    if !check_channels(channels) {
        return fail("channels must be 1 to 32");
    }
    if !check_rate(rate) {
        return fail("sample rate must be 1000 to 768000 Hz");
    }
    add(
        channels as usize,
        Proc::Meter(Box::new(Meter::new(channels as usize, rate)), Vec::new()),
    )
}

#[unsafe(no_mangle)]
pub extern "C" fn limiter_new(
    channels: u32,
    rate: f64,
    gain_db: f64,
    ceiling_db: f64,
    release_ms: f64,
    lookahead_ms: f64,
) -> u32 {
    if !check_channels(channels) {
        return fail("channels must be 1 to 32");
    }
    if !check_rate(rate) {
        return fail("sample rate must be 1000 to 768000 Hz");
    }
    if !(gain_db.is_finite() && (-100.0..=60.0).contains(&gain_db)) {
        return fail("gain must be -100 to +60 dB");
    }
    if !(ceiling_db.is_finite() && (-60.0..=0.0).contains(&ceiling_db)) {
        return fail("ceiling must be -60 to 0 dBTP");
    }
    if !(release_ms.is_finite() && (1.0..=5000.0).contains(&release_ms)) {
        return fail("release must be 1 to 5000 ms");
    }
    if !(lookahead_ms.is_finite() && (0.1..=100.0).contains(&lookahead_ms)) {
        return fail("look-ahead must be 0.1 to 100 ms");
    }
    let l = Limiter::new(
        channels as usize,
        rate,
        gain_db,
        ceiling_db,
        release_ms,
        lookahead_ms,
    );
    add(channels as usize, Proc::Limiter(Box::new(l)))
}

#[unsafe(no_mangle)]
pub extern "C" fn fader_new(
    channels: u32,
    total: f64,
    fade_in: f64,
    fade_out: f64,
    shape: u32,
    gain_db: f64,
) -> u32 {
    if !check_channels(channels) {
        return fail("channels must be 1 to 32");
    }
    let ok = |v: f64| (0.0..9.0e15).contains(&v);
    if !ok(total) || !ok(fade_in) || !ok(fade_out) {
        return fail("lengths must be non-negative frame counts");
    }
    if !(gain_db.is_finite() && (-100.0..=60.0).contains(&gain_db)) {
        return fail("gain must be -100 to +60 dB");
    }
    let Some(shape) = FadeShape::from_index(shape) else {
        return fail("unknown fade shape");
    };
    let gain = audio::db_to_gain(gain_db) as f32;
    let proc = Proc::Fader {
        pos: 0,
        total: total as u64,
        fade_in: fade_in as u64,
        fade_out: fade_out as u64,
        shape,
        gain,
    };
    add(channels as usize, proc)
}

#[unsafe(no_mangle)]
pub extern "C" fn peaks_new(channels: u32, bin: u32) -> u32 {
    if !check_channels(channels) {
        return fail("channels must be 1 to 32");
    }
    if bin == 0 || bin > 1 << 24 {
        return fail("bin must be 1 to 16777216 samples");
    }
    add(
        channels as usize,
        Proc::Peaks(
            Some(Box::new(Peaks::new(channels as usize, bin as usize))),
            Vec::new(),
        ),
    )
}

#[unsafe(no_mangle)]
pub extern "C" fn levels_new(channels: u32, hop: u32) -> u32 {
    if !check_channels(channels) {
        return fail("channels must be 1 to 32");
    }
    if hop == 0 || hop > 1 << 24 {
        return fail("hop must be 1 to 16777216 frames");
    }
    add(
        channels as usize,
        Proc::Levels(
            Some(Box::new(LevelMeter::new(channels as usize, hop as usize))),
            Vec::new(),
        ),
    )
}

#[unsafe(no_mangle)]
pub extern "C" fn denoise_new(
    channels: u32,
    rate: f64,
    reduction_db: f64,
    sensitivity: f64,
) -> u32 {
    if !check_channels(channels) {
        return fail("channels must be 1 to 32");
    }
    if !check_rate(rate) {
        return fail("sample rate must be 1000 to 768000 Hz");
    }
    if !(reduction_db.is_finite() && (0.0..=60.0).contains(&reduction_db)) {
        return fail("reduction must be 0 to 60 dB");
    }
    if !(sensitivity.is_finite() && (0.0..=4.0).contains(&sensitivity)) {
        return fail("sensitivity must be 0 to 4");
    }
    add(
        channels as usize,
        Proc::Denoise(Box::new(Denoiser::new(
            channels as usize,
            rate,
            reduction_db,
            sensitivity,
        ))),
    )
}

/// The input buffer of `h` for `frames` frames (grown as needed), or 0.
#[unsafe(no_mangle)]
pub extern "C" fn input(h: u32, frames: u32) -> *mut f32 {
    if frames as usize > MAX_FRAMES {
        fail("at most 4194304 frames a call");
        return std::ptr::null_mut();
    }
    STATE.with_borrow_mut(|s| match slot(&mut s.slots, h) {
        Some(slot) => {
            let need = frames as usize * slot.ch;
            if slot.input.len() < need {
                slot.input.resize(need, 0.0);
            }
            slot.input.as_mut_ptr()
        }
        None => {
            s.error = "no such processor";
            std::ptr::null_mut()
        }
    })
}

/// Runs `frames` frames from the input buffer; returns the output frames,
/// or -1 (see `error_ptr`).
#[unsafe(no_mangle)]
pub extern "C" fn process(h: u32, frames: u32, flags: u32) -> i32 {
    STATE.with_borrow_mut(|s| {
        let Some(slot) = slot(&mut s.slots, h) else {
            s.error = "no such processor";
            return -1;
        };
        if slot.done {
            s.error = "the stream already ended";
            return -1;
        }
        let n = frames as usize;
        let ch = slot.ch;
        if n > MAX_FRAMES || slot.input.len() < n * ch {
            s.error = "more frames than the input buffer holds";
            return -1;
        }
        // Planar views of the input (deinterleaved into scratch if asked).
        if flags & 1 != 0 {
            for (c, p) in slot.planar.iter_mut().enumerate() {
                p.clear();
                p.extend(slot.input[..n * ch].iter().skip(c).step_by(ch));
            }
        }
        for o in &mut slot.out {
            o.clear();
        }
        let last = flags & 4 != 0;
        let views: Vec<&[f32]> = if flags & 1 != 0 {
            slot.planar.iter().map(|p| &p[..]).collect()
        } else {
            (0..ch).map(|c| &slot.input[c * n..(c + 1) * n]).collect()
        };
        let out = &mut slot.out;
        match &mut slot.proc {
            Proc::Stretch(p) => {
                p.push(&views, out);
                if last {
                    p.finish(out);
                }
            }
            Proc::Resample(p) => {
                p.push(&views, out);
                if last {
                    p.finish(out);
                }
            }
            Proc::Limiter(p) => {
                p.push(&views, out);
                if last {
                    p.finish(out);
                }
            }
            Proc::Meter(m, result) => {
                m.push(&views);
                if last {
                    *result = flatten(&m.finish());
                }
            }
            Proc::Fader {
                pos,
                total,
                fade_in,
                fade_out,
                shape,
                gain,
            } => {
                for (o, v) in out.iter_mut().zip(&views) {
                    o.extend(v.iter().map(|x| x * *gain));
                }
                let mut chans: Vec<&mut [f32]> = out.iter_mut().map(|o| &mut o[..]).collect();
                apply_fades(&mut chans, *pos, *total, *fade_in, *fade_out, *shape);
                *pos += n as u64;
            }
            Proc::Levels(m, levels) => {
                if let Some(lm) = m {
                    lm.push(&views);
                }
                if last {
                    if let Some(lm) = m.take() {
                        *levels = lm.finish();
                    }
                }
            }
            Proc::Denoise(d) => {
                if flags & 8 != 0 {
                    d.profile(&views);
                } else {
                    d.push(&views, out);
                }
                if last {
                    d.finish(out);
                }
            }
            Proc::Peaks(p, levels) => {
                if let Some(pk) = p {
                    pk.push(&views);
                }
                if last {
                    if let Some(pk) = p.take() {
                        *levels = pk.finish();
                    }
                }
            }
        }
        drop(views);
        if last {
            slot.done = true;
        }
        let made = slot.out[0].len();
        slot.inter.clear();
        if flags & 2 != 0 {
            slot.inter.reserve(made * ch);
            for i in 0..made {
                for o in &slot.out {
                    slot.inter.push(o[i]);
                }
            }
        }
        made as i32
    })
}

fn flatten(l: &Loudness) -> Vec<f64> {
    let mut v = vec![
        l.integrated,
        l.range,
        l.momentary_max,
        l.short_term_max,
        l.true_peak,
        l.sample_peak,
        l.duration,
    ];
    v.extend_from_slice(&l.channel_true_peaks);
    v
}

/// Channel `c`'s output of the last `process`.
#[unsafe(no_mangle)]
pub extern "C" fn output(h: u32, c: u32) -> *const f32 {
    STATE.with_borrow_mut(|s| {
        slot(&mut s.slots, h)
            .and_then(|slot| slot.out.get(c as usize))
            .map_or(std::ptr::null(), |o| o.as_ptr())
    })
}

/// The interleaved output of the last `process` with flag 2.
#[unsafe(no_mangle)]
pub extern "C" fn output_interleaved(h: u32) -> *const f32 {
    STATE.with_borrow_mut(|s| {
        slot(&mut s.slots, h).map_or(std::ptr::null(), |slot| slot.inter.as_ptr())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn meter_result(h: u32) -> *const f64 {
    STATE.with_borrow_mut(|s| match slot(&mut s.slots, h) {
        Some(Slot {
            proc: Proc::Meter(m, r),
            ..
        }) => {
            if r.is_empty() {
                *r = flatten(&m.result());
            }
            r.as_ptr()
        }
        _ => std::ptr::null(),
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn meter_series(h: u32, kind: u32) -> *const f32 {
    STATE.with_borrow_mut(|s| match slot(&mut s.slots, h) {
        Some(Slot {
            proc: Proc::Meter(m, _),
            ..
        }) => {
            if kind == 0 {
                m.momentary_series().as_ptr()
            } else {
                m.short_term_series().as_ptr()
            }
        }
        _ => std::ptr::null(),
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn meter_series_len(h: u32) -> u32 {
    STATE.with_borrow_mut(|s| match slot(&mut s.slots, h) {
        Some(Slot {
            proc: Proc::Meter(m, _),
            ..
        }) => m.momentary_series().len() as u32,
        _ => 0,
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn peaks_levels(h: u32) -> u32 {
    STATE.with_borrow_mut(|s| match slot(&mut s.slots, h) {
        Some(Slot {
            proc: Proc::Peaks(_, l),
            ..
        }) => l.len() as u32,
        _ => 0,
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn peaks_level(h: u32, level: u32, channel: u32) -> *const f32 {
    STATE.with_borrow_mut(|s| match slot(&mut s.slots, h) {
        Some(Slot {
            proc: Proc::Peaks(_, l),
            ..
        }) => l
            .get(level as usize)
            .and_then(|lv| lv.get(channel as usize))
            .map_or(std::ptr::null(), |c| c.as_ptr()),
        _ => std::ptr::null(),
    })
}

/// Min/max pairs in a level.
#[unsafe(no_mangle)]
pub extern "C" fn peaks_level_len(h: u32, level: u32) -> u32 {
    STATE.with_borrow_mut(|s| match slot(&mut s.slots, h) {
        Some(Slot {
            proc: Proc::Peaks(_, l),
            ..
        }) => l.get(level as usize).map_or(0, |lv| lv[0].len() as u32 / 2),
        _ => 0,
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn levels_len(h: u32) -> u32 {
    STATE.with_borrow_mut(|s| match slot(&mut s.slots, h) {
        Some(Slot {
            proc: Proc::Levels(_, l),
            ..
        }) => l.len() as u32,
        _ => 0,
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn levels_ptr(h: u32) -> *const f32 {
    STATE.with_borrow_mut(|s| match slot(&mut s.slots, h) {
        Some(Slot {
            proc: Proc::Levels(_, l),
            ..
        }) => l.as_ptr(),
        _ => std::ptr::null(),
    })
}

/// A buffer of `n` f32s for the host to write a level envelope into.
#[unsafe(no_mangle)]
pub extern "C" fn scratch(n: u32) -> *mut f32 {
    if n as usize > MAX_FRAMES {
        fail("at most 4194304 values");
        return std::ptr::null_mut();
    }
    STATE.with_borrow_mut(|s| {
        if s.scratch.len() < n as usize {
            s.scratch.resize(n as usize, 0.0);
        }
        s.scratch.as_mut_ptr()
    })
}

/// Silent spans in the first `n` levels of `scratch`; see the crate's
/// `silence::find_silences`. Returns the span count, or -1.
#[unsafe(no_mangle)]
pub extern "C" fn find_silences(
    n: u32,
    hop: u32,
    frames: f64,
    threshold_db: f64,
    min_frames: f64,
    pad_frames: f64,
) -> i32 {
    let ok = |v: f64| (0.0..9.0e15).contains(&v);
    STATE.with_borrow_mut(|s| {
        if n as usize > s.scratch.len() {
            s.error = "more levels than the scratch buffer holds";
            return -1;
        }
        if hop == 0 || !ok(frames) || !ok(min_frames) || !ok(pad_frames) {
            s.error = "lengths must be non-negative frame counts";
            return -1;
        }
        if !threshold_db.is_finite() {
            s.error = "threshold must be a number of dB";
            return -1;
        }
        let spans = find_spans(
            &s.scratch[..n as usize],
            hop as usize,
            frames as u64,
            threshold_db,
            min_frames as u64,
            pad_frames as u64,
        );
        s.spans.clear();
        for (a, b) in &spans {
            s.spans.push(*a as f64);
            s.spans.push(*b as f64);
        }
        spans.len() as i32
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn spans_ptr() -> *const f64 {
    STATE.with_borrow(|s| s.spans.as_ptr())
}

#[unsafe(no_mangle)]
pub extern "C" fn destroy(h: u32) {
    STATE.with_borrow_mut(|s| {
        if let Some(x) = s.slots.get_mut((h as usize).wrapping_sub(1)) {
            *x = None;
        }
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn error_ptr() -> *const u8 {
    STATE.with_borrow(|s| s.error.as_ptr())
}

#[unsafe(no_mangle)]
pub extern "C" fn error_len() -> usize {
    STATE.with_borrow(|s| s.error.len())
}

#[unsafe(no_mangle)]
pub extern "C" fn version_ptr() -> *const u8 {
    VERSION.as_ptr()
}

#[unsafe(no_mangle)]
pub extern "C" fn version_len() -> usize {
    VERSION.len()
}
