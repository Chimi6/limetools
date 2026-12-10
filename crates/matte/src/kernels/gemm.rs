//! The register-blocked micro-kernel and the convolutions built directly
//! on it: an implicit GEMM (no im2col buffer: the K loop walks the kernel's
//! taps and each tap's input channels, which NHWC keeps contiguous) and a
//! dot-product kernel for convolutions with few output channels.
//!
//! The micro-kernel keeps an MR x 8 block of outputs (MR pixels or tiles,
//! 8 output channels in two vectors) in registers and, per step of K, loads
//! 8 weights and broadcasts one input per row: 2 + MR loads for 4 * MR
//! multiply-adds. MR = 4 leaves room in 16 vector registers for the 8 + 2 + 1
//! values live in the loop on every engine tried (V8 and SpiderMonkey keep
//! one or two registers for themselves).
#![allow(unsafe_code)]

use crate::plan::View;
use crate::pool::{Pool, SyncPtr};
use crate::simd::V;

/// Output channels per block.
pub const NR: usize = 8;
/// Rows (pixels or tiles) per block.
pub const MR: usize = 4;

/// `acc[i] += sum_k a[i * astride + k] * b[k * NR ..][..NR]`.
///
/// # Safety
/// `a + i * astride + k` for `i < R`, `k < kk`, and `b .. b + kk * NR`
/// must be readable.
#[inline(always)]
pub unsafe fn micro<const R: usize>(
    acc: &mut [[V; 2]; R],
    a: *const f32,
    astride: usize,
    b: *const f32,
    kk: usize,
) {
    let mut a = a;
    let mut b = b;
    for _ in 0..kk {
        // SAFETY: within the ranges the caller vouches for.
        unsafe {
            let w0 = V::load(b);
            let w1 = V::load(b.add(4));
            for (i, row) in acc.iter_mut().enumerate() {
                let x = V::load_splat(a.add(i * astride));
                row[0] = row[0].madd(x, w0);
                row[1] = row[1].madd(x, w1);
            }
            a = a.add(1);
            b = b.add(NR);
        }
    }
}

/// Stores a block row: 8 channels, or the first `n` of them.
///
/// # Safety
/// `p .. p + n` must be writable (8 when `n >= 8`).
#[inline(always)]
pub unsafe fn store_row(row: [V; 2], p: *mut f32, n: usize, relu: bool) {
    let (mut r0, mut r1) = (row[0], row[1]);
    if relu {
        r0 = r0.max(V::zero());
        r1 = r1.max(V::zero());
    }
    // SAFETY: the caller's contract.
    unsafe {
        if n >= NR {
            r0.store(p);
            r1.store(p.add(4));
        } else {
            let mut t = [0f32; NR];
            r0.store(t.as_mut_ptr());
            r1.store(t.as_mut_ptr().add(4));
            core::ptr::copy_nonoverlapping(t.as_ptr(), p, n);
        }
    }
}

/// Geometry of a convolution.
#[derive(Clone, Copy, Debug)]
pub struct Geom {
    pub cin: usize,
    pub cout: usize,
    pub k: usize,
    pub stride: usize,
    pub dilation: usize,
    pub pad: usize,
    pub relu: bool,
}

/// Packed layout for the implicit GEMM: bias `[coutp]`, then for each
/// block of 8 output channels, for each tap, for each input channel, 8
/// weights. Fills `packed` (`gemm_packed_len` floats) in parallel.
pub fn pack_gemm(
    pool: &Pool,
    g: &Geom,
    weights: &(dyn Fn(usize, &mut [f32]) + Sync),
    bias: &(dyn Fn(&mut [f32]) + Sync),
    packed: &mut [f32],
) {
    let coutp = g.cout.div_ceil(NR) * NR;
    let taps = g.k * g.k;
    let (b, w) = packed.split_at_mut(coutp);
    b.fill(0.0);
    bias(&mut b[..g.cout]);
    let per = taps * g.cin * NR;
    let out = SyncPtr(w.as_mut_ptr());
    let blocks = coutp / NR;
    pool.run(blocks, &|nb, _| {
        let mut row = vec![0f32; g.cin * taps];
        // SAFETY: block `nb` owns `per` floats at `nb * per`.
        let dst = unsafe { core::slice::from_raw_parts_mut(out.get().add(nb * per), per) };
        dst.fill(0.0);
        for j in 0..NR {
            let co = nb * NR + j;
            if co >= g.cout {
                break;
            }
            weights(co, &mut row);
            for ci in 0..g.cin {
                for t in 0..taps {
                    dst[(t * g.cin + ci) * NR + j] = row[ci * taps + t];
                }
            }
        }
    });
}

pub fn gemm_packed_len(g: &Geom) -> usize {
    let coutp = g.cout.div_ceil(NR) * NR;
    coutp + coutp * g.k * g.k * g.cin
}

/// Implicit-GEMM convolution of `srcs` (concatenated along channels) into
/// `out`. Tasks are (output row, channel block) pairs.
///
/// # Safety
/// `arena` holds every view; `packed` is `pack_gemm`'s output.
pub unsafe fn conv_gemm(
    pool: &Pool,
    arena: SyncPtr,
    srcs: &[View],
    out: &View,
    g: &Geom,
    packed: *const f32,
) {
    let coutp = g.cout.div_ceil(NR) * NR;
    let blocks = coutp / NR;
    let packed = SyncPtr(packed as *mut f32);
    let per = g.k * g.k * g.cin * NR;
    let (oh, ow) = (out.h, out.w);
    pool.run(oh * blocks, &|task, _| {
        let y = task / blocks;
        let nb = task % blocks;
        let base = arena.get();
        // SAFETY: the plan sizes every view's border for this convolution's
        // reads; this task alone writes row `y`, channels of block `nb`.
        unsafe {
            let bias = packed.get().add(nb * NR);
            let bp = packed.get().add(coutp + nb * per);
            let n = (g.cout - nb * NR).min(NR);
            let mut x = 0;
            while x + MR <= ow {
                gemm_block::<MR>(base, srcs, out, g, bias, bp, y, x, nb * NR, n);
                x += MR;
            }
            while x < ow {
                gemm_block::<1>(base, srcs, out, g, bias, bp, y, x, nb * NR, n);
                x += 1;
            }
        }
    });
}

#[inline(always)]
#[allow(clippy::too_many_arguments)]
unsafe fn gemm_block<const R: usize>(
    base: *mut f32,
    srcs: &[View],
    out: &View,
    g: &Geom,
    bias: *const f32,
    mut bp: *const f32,
    y: usize,
    x: usize,
    co0: usize,
    n: usize,
) {
    // SAFETY: see `conv_gemm`.
    unsafe {
        let b0 = V::load(bias);
        let b1 = V::load(bias.add(4));
        let mut acc = [[b0, b1]; R];
        let pad = g.pad as isize;
        for ky in 0..g.k {
            let iy = (y * g.stride + ky * g.dilation) as isize - pad;
            for kx in 0..g.k {
                let ix = (x * g.stride + kx * g.dilation) as isize - pad;
                for s in srcs {
                    let a = base.add(s.at(iy, ix));
                    micro::<R>(&mut acc, a, g.stride * s.c, bp, s.c);
                    bp = bp.add(s.c * NR);
                }
            }
        }
        let o = base.add(out.at(y as isize, x as isize));
        for (i, row) in acc.iter().enumerate() {
            store_row(*row, o.add(i * out.c + co0), n, g.relu);
        }
    }
}

/// Packed layout for `conv_dot`: bias `[cout]`, then per output channel,
/// per tap, the input channels.
pub fn pack_dot(
    g: &Geom,
    weights: &(dyn Fn(usize, &mut [f32]) + Sync),
    bias: &(dyn Fn(&mut [f32]) + Sync),
    packed: &mut [f32],
) {
    let taps = g.k * g.k;
    let (b, w) = packed.split_at_mut(g.cout);
    bias(b);
    let mut row = vec![0f32; g.cin * taps];
    for co in 0..g.cout {
        weights(co, &mut row);
        for ci in 0..g.cin {
            for t in 0..taps {
                w[(co * taps + t) * g.cin + ci] = row[ci * taps + t];
            }
        }
    }
}

pub fn dot_packed_len(g: &Geom) -> usize {
    g.cout + g.cout * g.k * g.k * g.cin
}

/// A convolution with few output channels: each output is a dot product
/// over taps and channels, vectorised over channels. Tasks are rows.
///
/// # Safety
/// As `conv_gemm`, with `pack_dot`'s layout.
pub unsafe fn conv_dot(
    pool: &Pool,
    arena: SyncPtr,
    srcs: &[View],
    out: &View,
    g: &Geom,
    packed: *const f32,
) {
    let packed = SyncPtr(packed as *mut f32);
    let taps = g.k * g.k;
    pool.run(out.h, &|y, _| {
        let base = arena.get();
        let pad = g.pad as isize;
        // SAFETY: as in `conv_gemm`; this task alone writes row `y`.
        unsafe {
            for x in 0..out.w {
                let o = base.add(out.at(y as isize, x as isize));
                for co in 0..g.cout {
                    let mut wp = packed.get().add(g.cout + co * taps * g.cin);
                    let mut acc = V::zero();
                    let mut tail = 0f32;
                    for ky in 0..g.k {
                        let iy = (y * g.stride + ky * g.dilation) as isize - pad;
                        for kx in 0..g.k {
                            let ix = (x * g.stride + kx * g.dilation) as isize - pad;
                            for s in srcs {
                                let a = base.add(s.at(iy, ix));
                                let mut c = 0;
                                while c + 4 <= s.c {
                                    acc = acc.madd(V::load(a.add(c)), V::load(wp.add(c)));
                                    c += 4;
                                }
                                while c < s.c {
                                    tail += *a.add(c) * *wp.add(c);
                                    c += 1;
                                }
                                wp = wp.add(s.c);
                            }
                        }
                    }
                    let mut v = acc.sum() + tail + *packed.get().add(co);
                    if g.relu && v < 0.0 {
                        v = 0.0;
                    }
                    *o.add(co) = v;
                }
            }
        }
    });
}
