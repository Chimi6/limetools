//! Winograd convolution for 3x3 kernels, stride 1, dilation 1: F(2x2, 3x3)
//! and F(4x4, 3x3) (Lavin and Gray, "Fast Algorithms for Convolutional
//! Neural Networks", 2016). An output tile of m x m pixels costs (m+2)^2
//! multiplies per channel pair instead of 9 m^2: 2.25 times fewer for m = 2,
//! 4 times fewer for m = 4.
//!
//! Each task takes a block of tiles and, in its own scratch memory:
//! transforms their input (`B^T d B`, vectorised over channels), runs
//! (m+2)^2 small GEMMs of [tiles x cin] by [cin x cout] with the same
//! micro-kernel as the direct convolution, and transforms the products back
//! (`A^T M A`), adding the bias and the ReLU as it writes the output. The
//! weights are transformed (`G g G^T`, vectorised over 8 output channels) when the layer runs, into
//! the shared packed buffer, so the model in memory stays fp16.
#![allow(unsafe_code)]
#![allow(clippy::needless_range_loop)]

use super::gemm::{Geom, MR, NR, micro};
use crate::plan::View;
use crate::pool::{Pool, SyncPtr};
use crate::simd::V;

/// Floats of packed weights: bias, then `[n*n][cout/8][cin][8]`.
pub fn packed_len(m: usize, cin: usize, cout: usize) -> usize {
    let n = m + 2;
    let coutp = cout.div_ceil(NR) * NR;
    coutp + n * n * cin * coutp
}

/// Tiles per task: as many as keep the task's transformed inputs and
/// products near 1 MiB, a multiple of MR, at least 2 * MR.
pub fn tiles_per_block(m: usize, cin: usize, cout: usize) -> usize {
    let n = m + 2;
    let coutp = cout.div_ceil(NR) * NR;
    let t = (1 << 18) / (n * n * (cin + coutp));
    (t / MR * MR).clamp(2 * MR, 128 / MR * MR)
}

/// Floats of scratch per thread.
pub fn scratch_len(m: usize, cin: usize, cout: usize) -> usize {
    let n = m + 2;
    let coutp = cout.div_ceil(NR) * NR;
    n * n * tiles_per_block(m, cin, cout) * (cin + coutp)
}

/// G for F(2, 3) and F(4, 3): rows of the 3-tap kernel transform.
const G2: [[f64; 3]; 4] = [
    [1.0, 0.0, 0.0],
    [0.5, 0.5, 0.5],
    [0.5, -0.5, 0.5],
    [0.0, 0.0, 1.0],
];
const G4: [[f64; 3]; 6] = [
    [0.25, 0.0, 0.0],
    [-1.0 / 6.0, -1.0 / 6.0, -1.0 / 6.0],
    [-1.0 / 6.0, 1.0 / 6.0, -1.0 / 6.0],
    [1.0 / 24.0, 1.0 / 12.0, 1.0 / 6.0],
    [1.0 / 24.0, -1.0 / 12.0, 1.0 / 6.0],
    [0.0, 0.0, 1.0],
];

/// Transforms and packs the weights in parallel (tasks are channel blocks).
pub fn pack(
    pool: &Pool,
    m: usize,
    g: &Geom,
    weights: &(dyn Fn(usize, &mut [f32]) + Sync),
    bias: &(dyn Fn(&mut [f32]) + Sync),
    packed: &mut [f32],
) {
    let n = m + 2;
    let coutp = g.cout.div_ceil(NR) * NR;
    let blocks = coutp / NR;
    let (b, w) = packed.split_at_mut(coutp);
    b.fill(0.0);
    bias(&mut b[..g.cout]);
    let out = SyncPtr(w.as_mut_ptr());
    let cin = g.cin;
    let gm: &[[f64; 3]] = if m == 2 { &G2 } else { &G4 };
    pool.run(blocks, &|nb, _| {
        // The block's 8 output channels' weights, then per input channel
        // all 8 at once, so each (xi, ci) is written as 8 contiguous floats.
        let mut rows = vec![0f32; NR * cin * 9];
        for (j, row) in rows.chunks_exact_mut(cin * 9).enumerate() {
            let co = nb * NR + j;
            if co < g.cout {
                weights(co, row);
            }
        }
        // Per input channel, the 9 taps of the 8 output channels as two
        // vectors each, transformed together: u = G k G^T, separably
        // (t = G k, n x 3; then u = t G^T), in float32.
        let gv: Vec<[V; 3]> = gm
            .iter()
            .map(|r| {
                [
                    V::splat(r[0] as f32),
                    V::splat(r[1] as f32),
                    V::splat(r[2] as f32),
                ]
            })
            .collect();
        let mut lane = [[0f32; NR]; 9];
        for ci in 0..cin {
            for (j, l) in (0..NR).map(|j| (j, (j * cin + ci) * 9)) {
                for (tap, v) in lane.iter_mut().enumerate() {
                    v[j] = rows[l + tap];
                }
            }
            for half in 0..2 {
                // SAFETY: `lane` rows hold 8 floats; reading 4 at 4 * half.
                let k: [V; 9] = core::array::from_fn(|tap| unsafe {
                    V::load(lane[tap].as_ptr().add(4 * half))
                });
                let mut t = [[V::zero(); 3]; 6];
                for a in 0..n {
                    let ga = &gv[a];
                    for q in 0..3 {
                        t[a][q] = ga[0]
                            .mul(k[q])
                            .add(ga[1].mul(k[3 + q]))
                            .add(ga[2].mul(k[6 + q]));
                    }
                }
                for a in 0..n {
                    for bb in 0..n {
                        let gb = &gv[bb];
                        let u = t[a][0]
                            .mul(gb[0])
                            .add(t[a][1].mul(gb[1]))
                            .add(t[a][2].mul(gb[2]));
                        let xi = a * n + bb;
                        // SAFETY: (xi, nb, ci, lanes 4 * half ..) are this
                        // task's alone (nb is the task) and within packed_len.
                        unsafe {
                            u.store(
                                out.get()
                                    .add(((xi * blocks + nb) * cin + ci) * NR + 4 * half),
                            )
                        };
                    }
                }
            }
        }
    });
}

/// B^T x for F(2, 3).
#[inline(always)]
fn bt4(d: [V; 4]) -> [V; 4] {
    [
        d[0].sub(d[2]),
        d[1].add(d[2]),
        d[2].sub(d[1]),
        d[1].sub(d[3]),
    ]
}

/// B^T x for F(4, 3).
#[inline(always)]
fn bt6(d: [V; 6]) -> [V; 6] {
    let four = V::splat(4.0);
    let five = V::splat(5.0);
    let two = V::splat(2.0);
    let t0 = d[4].sub(d[2].mul(four)); // d4 - 4 d2
    let t1 = d[3].sub(d[1].mul(four)); // d3 - 4 d1
    let t2 = d[4].sub(d[2]); // d4 - d2
    let t3 = d[3].sub(d[1]).mul(two); // 2 (d3 - d1)
    [
        d[0].mul(four).sub(d[2].mul(five)).add(d[4]),
        t0.add(t1),
        t0.sub(t1),
        t2.add(t3),
        t2.sub(t3),
        d[1].mul(four).sub(d[3].mul(five)).add(d[5]),
    ]
}

/// A^T x for F(2, 3).
#[inline(always)]
fn at4(x: [V; 4]) -> [V; 2] {
    [x[0].add(x[1]).add(x[2]), x[1].sub(x[2]).sub(x[3])]
}

/// A^T x for F(4, 3).
#[inline(always)]
fn at6(x: [V; 6]) -> [V; 4] {
    let two = V::splat(2.0);
    let four = V::splat(4.0);
    let eight = V::splat(8.0);
    let s12 = x[1].add(x[2]);
    let d12 = x[1].sub(x[2]);
    let s34 = x[3].add(x[4]);
    let d34 = x[3].sub(x[4]);
    [
        x[0].add(s12).add(s34),
        d12.add(d34.mul(two)),
        s12.add(s34.mul(four)),
        d12.add(d34.mul(eight)).add(x[5]),
    ]
}

/// Winograd convolution F(m x m, 3 x 3), m = 2 or 4.
///
/// # Safety
/// `arena` holds every view and, at `scratch` + worker * `scratch_len`,
/// each thread's scratch; `packed` is `pack`'s output.
#[allow(clippy::too_many_arguments)]
pub unsafe fn conv(
    pool: &Pool,
    m: usize,
    arena: SyncPtr,
    srcs: &[View],
    out: &View,
    g: &Geom,
    packed: *const f32,
    scratch: usize,
    scratch_stride: usize,
) {
    let packed = SyncPtr(packed as *mut f32);
    let tb = tiles_per_block(m, g.cin, g.cout);
    let tx = out.w.div_ceil(m);
    let ty = out.h.div_ceil(m);
    let tiles = tx * ty;
    let blocks = tiles.div_ceil(tb);
    pool.run(blocks, &|blk, worker| {
        // SAFETY: the plan gives each worker its own scratch and borders
        // for whole tiles; a block's tiles are its own output pixels.
        unsafe {
            let base = arena.get();
            let s = base.add(scratch + worker * scratch_stride);
            let t0 = blk * tb;
            let count = (tiles - t0).min(tb);
            if m == 2 {
                block::<2, 4, 16>(base, s, srcs, out, g, packed.get(), tb, t0, count, tx);
            } else {
                block::<4, 6, 36>(base, s, srcs, out, g, packed.get(), tb, t0, count, tx);
            }
        }
    });
}

#[inline(always)]
#[allow(clippy::too_many_arguments)]
unsafe fn block<const M: usize, const N: usize, const NN: usize>(
    base: *mut f32,
    scratch: *mut f32,
    srcs: &[View],
    out: &View,
    g: &Geom,
    packed: *const f32,
    tb: usize,
    t0: usize,
    count: usize,
    tx: usize,
) {
    let cin = g.cin;
    let coutp = g.cout.div_ceil(NR) * NR;
    let blocks = coutp / NR;
    // V: [NN][tb][cin], then P: [NN][tb][coutp].
    let vbuf = scratch;
    // SAFETY: all offsets below stay within scratch_len(m, cin, cout) and
    // the views' bordered extents (see `conv`).
    unsafe {
        let pbuf = scratch.add(NN * tb * cin);
        // Input transform.
        for t in 0..count {
            let tile = t0 + t;
            let y0 = (tile / tx * M) as isize - 1;
            let x0 = (tile % tx * M) as isize - 1;
            let mut cbase = 0;
            for s in srcs {
                let row = s.row();
                let p0 = base.add(s.at(y0, x0));
                let mut c = 0;
                while c < s.c {
                    let mut d = [[V::zero(); N]; N];
                    for (i, di) in d.iter_mut().enumerate() {
                        for (j, dij) in di.iter_mut().enumerate() {
                            *dij = V::load(p0.add(i * row + j * s.c + c));
                        }
                    }
                    // Columns, then rows.
                    let mut e = [[V::zero(); N]; N];
                    for j in 0..N {
                        let col: [V; N] = core::array::from_fn(|i| d[i][j]);
                        let r = tr_in::<N>(col);
                        for i in 0..N {
                            e[i][j] = r[i];
                        }
                    }
                    for (i, ei) in e.iter().enumerate() {
                        let r = tr_in::<N>(*ei);
                        for (j, v) in r.iter().enumerate() {
                            v.store(vbuf.add(((i * N + j) * tb + t) * cin + cbase + c));
                        }
                    }
                    c += 4;
                }
                cbase += s.c;
            }
        }
        // GEMMs: P[xi] = V[xi] x U[xi].
        let rows = count.div_ceil(MR) * MR;
        for xi in 0..NN {
            let a = vbuf.add(xi * tb * cin);
            for nb in 0..blocks {
                let b = packed.add(coutp + (xi * blocks + nb) * cin * NR);
                let mut t = 0;
                while t < rows {
                    let mut acc = [[V::zero(); 2]; MR];
                    micro::<MR>(&mut acc, a.add(t * cin), cin, b, cin);
                    let p = pbuf.add((xi * tb + t) * coutp + nb * NR);
                    for (i, r) in acc.iter().enumerate() {
                        r[0].store(p.add(i * coutp));
                        r[1].store(p.add(i * coutp + 4));
                    }
                    t += MR;
                }
            }
        }
        // Output transform, bias, ReLU.
        let zero = V::zero();
        for t in 0..count {
            let tile = t0 + t;
            let oy = tile / tx * M;
            let ox = tile % tx * M;
            let hh = (out.h - oy).min(M);
            let ww = (out.w - ox).min(M);
            let o = base.add(out.at(oy as isize, ox as isize));
            let orow = out.row();
            let mut c = 0;
            while c < g.cout {
                let bias = V::load(packed.add(c));
                let mut e = [[V::zero(); N]; M];
                for j in 0..N {
                    let col: [V; N] = core::array::from_fn(|i| {
                        V::load(pbuf.add(((i * N + j) * tb + t) * coutp + c))
                    });
                    let r = tr_out::<N, M>(col);
                    for i in 0..M {
                        e[i][j] = r[i];
                    }
                }
                for (i, ei) in e.iter().enumerate().take(hh) {
                    let r = tr_out::<N, M>(*ei);
                    for (j, v) in r.iter().enumerate().take(ww) {
                        let mut v = v.add(bias);
                        if g.relu {
                            v = v.max(zero);
                        }
                        v.store(o.add(i * orow + j * out.c + c));
                    }
                }
                c += 4;
            }
        }
    }
}

#[inline(always)]
fn tr_in<const N: usize>(d: [V; N]) -> [V; N] {
    let mut r = [V::zero(); N];
    if N == 4 {
        let x = bt4([d[0], d[1], d[2], d[3]]);
        r[..4].copy_from_slice(&x);
    } else {
        let x = bt6([d[0], d[1], d[2], d[3], d[4], d[5]]);
        r[..6].copy_from_slice(&x);
    }
    r
}

#[inline(always)]
fn tr_out<const N: usize, const M: usize>(x: [V; N]) -> [V; M] {
    let mut r = [V::zero(); M];
    if N == 4 {
        let o = at4([x[0], x[1], x[2], x[3]]);
        r[..2].copy_from_slice(&o);
    } else {
        let o = at6([x[0], x[1], x[2], x[3], x[4], x[5]]);
        r[..4].copy_from_slice(&o);
    }
    r
}
