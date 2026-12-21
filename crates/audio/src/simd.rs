//! Small SIMD128 helpers for the loops LLVM does not vectorise by itself
//! (the FFT's first pass). Safe: built only with `+simd128`, where the
//! intrinsics are safe to call; loads and stores go through slices, which
//! LLVM turns into single `v128.load` / `v128.store`s.

pub use core::arch::wasm32::*;

/// Four lanes from `x[i..i + 4]`.
#[inline(always)]
pub fn load(x: &[f32], i: usize) -> v128 {
    let a: &[f32; 4] = x[i..i + 4].try_into().unwrap_or(&[0.0; 4]);
    f32x4(a[0], a[1], a[2], a[3])
}

/// Four lanes into `y[i..i + 4]`.
#[inline(always)]
pub fn store(y: &mut [f32], i: usize, v: v128) {
    let y = &mut y[i..i + 4];
    y[0] = f32x4_extract_lane::<0>(v);
    y[1] = f32x4_extract_lane::<1>(v);
    y[2] = f32x4_extract_lane::<2>(v);
    y[3] = f32x4_extract_lane::<3>(v);
}

/// (a + ib)(c + id), four lanes.
#[inline(always)]
pub fn cmul(a: v128, b: v128, c: v128, d: v128) -> (v128, v128) {
    (
        f32x4_sub(f32x4_mul(a, c), f32x4_mul(b, d)),
        f32x4_add(f32x4_mul(a, d), f32x4_mul(b, c)),
    )
}

/// Writes rows r0..r3 (lane l of row r is element (l, r)) to `y[..16]` as
/// y[4l + r]: a 4 × 4 transpose.
#[inline(always)]
pub fn store_transposed(y: &mut [f32], r0: v128, r1: v128, r2: v128, r3: v128) {
    let t0 = i32x4_shuffle::<0, 4, 1, 5>(r0, r1);
    let t1 = i32x4_shuffle::<0, 4, 1, 5>(r2, r3);
    let t2 = i32x4_shuffle::<2, 6, 3, 7>(r0, r1);
    let t3 = i32x4_shuffle::<2, 6, 3, 7>(r2, r3);
    store(y, 0, i32x4_shuffle::<0, 1, 4, 5>(t0, t1));
    store(y, 4, i32x4_shuffle::<2, 3, 6, 7>(t0, t1));
    store(y, 8, i32x4_shuffle::<0, 1, 4, 5>(t2, t3));
    store(y, 12, i32x4_shuffle::<2, 3, 6, 7>(t2, t3));
}
