//! Pre- and post-processing, the same arithmetic as IMG.LY's
//! `@imgly/background-removal` 1.7 (`tensorResizeBilinear`,
//! `tensorHWCtoBCHW`, `convertFloat32ToUint8`), so a mask from this
//! module matches the one that library makes from the same model:
//!
//! - the picture is stretched to the model's square input by bilinear
//!   sampling at `x * (src / dst)` (no half-pixel offset, no averaging),
//!   each sample truncated to a byte;
//! - normalised as `(v - mean) / std` per channel;
//! - the model's output (0..1) becomes a byte by `trunc(v * 255)`;
//! - and that mask is stretched back to the picture's size the same way.
//!
//! Sampling is computed in f64, like the JavaScript it matches.
#![allow(unsafe_code)]

use crate::plan::View;
use crate::pool::{Pool, SyncPtr};

/// Neighbours and weight along one axis, for `dst` samples from `src`.
fn axis(dst: usize, src: usize) -> Vec<(usize, usize, f64)> {
    let scale = src as f64 / dst as f64;
    (0..dst)
        .map(|o| {
            let s = o as f64 * scale;
            let a = (s.floor() as usize).min(src - 1);
            let b = (s.ceil() as usize).min(src - 1);
            (a, b, s - a as f64)
        })
        .collect()
}

#[inline(always)]
fn sample(p1: f64, p2: f64, p3: f64, p4: f64, dx: f64, dy: f64) -> u8 {
    let v =
        (1.0 - dx) * (1.0 - dy) * p1 + dx * (1.0 - dy) * p2 + (1.0 - dx) * dy * p3 + dx * dy * p4;
    // JavaScript's Uint8Array store: truncation (values are in 0..255).
    v as u8
}

/// RGBA pixels (`sw` x `sh`) into the input view (`dst.h` x `dst.w`, 3
/// channels), normalised.
///
/// # Safety
/// `arena` holds `dst`.
#[allow(clippy::too_many_arguments)]
pub unsafe fn preprocess(
    pool: &Pool,
    rgba: &[u8],
    sw: usize,
    sh: usize,
    arena: SyncPtr,
    dst: &View,
    mean: [f32; 3],
    std: [f32; 3],
) {
    let xs = axis(dst.w, sw);
    let ys = axis(dst.h, sh);
    pool.run(dst.h, &|y, _| {
        let (y1, y2, dy) = ys[y];
        let r1 = &rgba[y1 * sw * 4..(y1 + 1) * sw * 4];
        let r2 = &rgba[y2 * sw * 4..(y2 + 1) * sw * 4];
        // SAFETY: row y of dst is this task's alone.
        let o = unsafe { arena.get().add(dst.at(y as isize, 0)) };
        for (x, &(x1, x2, dx)) in xs.iter().enumerate() {
            for c in 0..3 {
                let v = sample(
                    r1[x1 * 4 + c] as f64,
                    r1[x2 * 4 + c] as f64,
                    r2[x1 * 4 + c] as f64,
                    r2[x2 * 4 + c] as f64,
                    dx,
                    dy,
                );
                // The same float32 arithmetic as `(v - mean) / std` on a
                // Float32Array: computed in f64, stored as f32.
                let n = ((v as f64 - mean[c] as f64) / std[c] as f64) as f32;
                // SAFETY: pixel x, channel c of row y.
                unsafe { *o.add(x * 3 + c) = n };
            }
        }
    });
}

/// The model's output (one channel, 0..1) as bytes, then stretched to
/// `w` x `h`.
///
/// # Safety
/// `arena` holds `src`.
pub unsafe fn postprocess(pool: &Pool, arena: SyncPtr, src: &View, w: usize, h: usize) -> Vec<u8> {
    let (mw, mh) = (src.w, src.h);
    let mut small = vec![0u8; mw * mh];
    for y in 0..mh {
        // SAFETY: row y of the view.
        let row =
            unsafe { core::slice::from_raw_parts(arena.get().add(src.at(y as isize, 0)), mw) };
        for (o, &v) in small[y * mw..(y + 1) * mw].iter_mut().zip(row) {
            *o = (v as f64 * 255.0) as u8;
        }
    }
    if mw == w && mh == h {
        return small;
    }
    let xs = axis(w, mw);
    let ys = axis(h, mh);
    let mut out = vec![0u8; w * h];
    let dst = SyncPtr(out.as_mut_ptr() as *mut f32);
    pool.run(h, &|y, _| {
        let (y1, y2, dy) = ys[y];
        let r1 = &small[y1 * mw..(y1 + 1) * mw];
        let r2 = &small[y2 * mw..(y2 + 1) * mw];
        // SAFETY: row y of `out` is this task's alone.
        let o = unsafe { core::slice::from_raw_parts_mut((dst.get() as *mut u8).add(y * w), w) };
        for (x, &(x1, x2, dx)) in xs.iter().enumerate() {
            o[x] = sample(
                r1[x1] as f64,
                r1[x2] as f64,
                r2[x1] as f64,
                r2[x2] as f64,
                dx,
                dy,
            );
        }
    });
    out
}
