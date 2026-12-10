//! The CPU kernels. Tensors are NHWC float32 with a zero border (see
//! `plan::View`); every kernel takes the arena's base pointer and views
//! into it, and splits its work over the pool.
#![allow(unsafe_code)]

pub mod gemm;
pub mod winograd;

use crate::plan::View;
use crate::pool::{Pool, SyncPtr};
use crate::simd::V;
pub use gemm::Geom;

/// How a convolution is computed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConvMethod {
    /// Implicit GEMM over taps and channels (any kernel, stride, dilation).
    Gemm,
    /// A dot product per output (for one to a few output channels).
    Dot,
    /// Winograd F(m x m, 3 x 3), m = 2 or 4.
    Winograd(usize),
}

/// The method for a convolution's shape; `winograd` is the Winograd tile
/// for 3x3 convolutions (2 or 4; 0 turns Winograd off).
pub fn conv_method(
    cin: usize,
    cout: usize,
    k: usize,
    stride: usize,
    dilation: usize,
    winograd: usize,
) -> ConvMethod {
    let w = if winograd == 2 || winograd == 4 {
        winograd
    } else {
        0
    };
    if cout < 4 {
        ConvMethod::Dot
    } else if w != 0
        && k == 3
        && stride == 1
        && dilation == 1
        && cin % 4 == 0
        && cout % 4 == 0
        && cin >= 8
    {
        ConvMethod::Winograd(w)
    } else {
        ConvMethod::Gemm
    }
}

/// (packed weight floats, scratch floats per thread) for a convolution.
pub fn conv_memory(
    m: ConvMethod,
    cin: usize,
    cout: usize,
    k: usize,
    _threads: usize,
) -> (usize, usize) {
    let g = Geom {
        cin,
        cout,
        k,
        stride: 1,
        dilation: 1,
        pad: 0,
        relu: false,
    };
    match m {
        ConvMethod::Gemm => (gemm::gemm_packed_len(&g), 0),
        ConvMethod::Dot => (gemm::dot_packed_len(&g), 0),
        ConvMethod::Winograd(t) => (
            winograd::packed_len(t, cin, cout),
            winograd::scratch_len(t, cin, cout),
        ),
    }
}

/// Packs a convolution's weights into `packed` and runs it.
///
/// # Safety
/// `arena` holds the views, `packed` (`conv_memory` floats) does not overlap
/// them, and the scratch range is each thread's own.
#[allow(clippy::too_many_arguments)]
pub unsafe fn conv(
    pool: &Pool,
    arena: SyncPtr,
    srcs: &[View],
    out: &View,
    g: &Geom,
    method: ConvMethod,
    weights: &(dyn Fn(usize, &mut [f32]) + Sync),
    bias: &(dyn Fn(&mut [f32]) + Sync),
    packed: &mut [f32],
    scratch: usize,
    scratch_stride: usize,
) {
    // SAFETY: forwarded contracts.
    unsafe {
        match method {
            ConvMethod::Gemm => {
                gemm::pack_gemm(pool, g, weights, bias, packed);
                gemm::conv_gemm(pool, arena, srcs, out, g, packed.as_ptr());
            }
            ConvMethod::Dot => {
                gemm::pack_dot(g, weights, bias, packed);
                gemm::conv_dot(pool, arena, srcs, out, g, packed.as_ptr());
            }
            ConvMethod::Winograd(m) => {
                winograd::pack(pool, m, g, weights, bias, packed);
                winograd::conv(
                    pool,
                    m,
                    arena,
                    srcs,
                    out,
                    g,
                    packed.as_ptr(),
                    scratch,
                    scratch_stride,
                );
            }
        }
    }
}

/// Zeroes the border of a view (its pixels are about to be written).
///
/// # Safety
/// `arena` holds the view.
pub unsafe fn zero_border(arena: SyncPtr, v: &View) {
    if v.pad == 0 {
        return;
    }
    let row = v.row();
    let p = v.pad;
    // SAFETY: every index is inside the view's bordered extent.
    unsafe {
        let base = arena.get().add(v.off);
        core::ptr::write_bytes(base, 0, p * row);
        core::ptr::write_bytes(base.add((p + v.h) * row), 0, p * row);
        for y in p..p + v.h {
            let r = base.add(y * row);
            core::ptr::write_bytes(r, 0, p * v.c);
            core::ptr::write_bytes(r.add((p + v.w) * v.c), 0, p * v.c);
        }
    }
}

/// Rows of an element-wise op per task.
fn row_tasks(pool: &Pool, h: usize, f: &(dyn Fn(usize) + Sync)) {
    pool.run(h, &|y, _| f(y));
}

/// 2x2 max-pooling with stride 2.
///
/// # Safety
/// `arena` holds both views; `out` is (src.h / 2, src.w / 2).
pub unsafe fn maxpool(pool: &Pool, arena: SyncPtr, src: &View, out: &View) {
    let c = src.c;
    row_tasks(pool, out.h, &|y| {
        // SAFETY: rows 2y, 2y + 1 of src exist; this task writes row y.
        unsafe {
            let base = arena.get();
            for x in 0..out.w {
                let a = base.add(src.at(2 * y as isize, 2 * x as isize));
                let b = a.add(src.row());
                let o = base.add(out.at(y as isize, x as isize));
                let mut k = 0;
                while k + 4 <= c {
                    let m = V::load(a.add(k))
                        .max(V::load(a.add(c + k)))
                        .max(V::load(b.add(k)).max(V::load(b.add(c + k))));
                    m.store(o.add(k));
                    k += 4;
                }
                while k < c {
                    let m = (*a.add(k))
                        .max(*a.add(c + k))
                        .max((*b.add(k)).max(*b.add(c + k)));
                    *o.add(k) = m;
                    k += 1;
                }
            }
        }
    });
}

/// Source index and weight of the far neighbour, for half-pixel bilinear
/// resizing from `inn` to `outn` samples (as ONNX Resize, linear,
/// half_pixel, and PyTorch's `align_corners=False`).
fn coord(o: usize, inn: usize, outn: usize) -> (usize, usize, f32) {
    let scale = inn as f32 / outn as f32;
    let s = ((o as f32 + 0.5) * scale - 0.5).max(0.0);
    let i0 = (s as usize).min(inn - 1);
    let i1 = (i0 + 1).min(inn - 1);
    let l = s - i0 as f32;
    (i0, i1, if i0 == i1 { 0.0 } else { l })
}

/// Bilinear resizing with half-pixel centres.
///
/// # Safety
/// `arena` holds both views (same channels).
pub unsafe fn resize(pool: &Pool, arena: SyncPtr, src: &View, out: &View) {
    let c = src.c;
    let xs: Vec<(usize, usize, f32)> = (0..out.w).map(|x| coord(x, src.w, out.w)).collect();
    row_tasks(pool, out.h, &|y| {
        let (y0, y1, ly) = coord(y, src.h, out.h);
        let (wy0, wy1) = (V::splat(1.0 - ly), V::splat(ly));
        // SAFETY: indices are clamped inside src; this task writes row y.
        unsafe {
            let base = arena.get();
            for (x, &(x0, x1, lx)) in xs.iter().enumerate() {
                let (wx0, wx1) = (V::splat(1.0 - lx), V::splat(lx));
                let p00 = base.add(src.at(y0 as isize, x0 as isize));
                let p01 = base.add(src.at(y0 as isize, x1 as isize));
                let p10 = base.add(src.at(y1 as isize, x0 as isize));
                let p11 = base.add(src.at(y1 as isize, x1 as isize));
                let o = base.add(out.at(y as isize, x as isize));
                let mut k = 0;
                while k + 4 <= c {
                    let top = V::load(p00.add(k))
                        .mul(wx0)
                        .add(V::load(p01.add(k)).mul(wx1));
                    let bot = V::load(p10.add(k))
                        .mul(wx0)
                        .add(V::load(p11.add(k)).mul(wx1));
                    top.mul(wy0).add(bot.mul(wy1)).store(o.add(k));
                    k += 4;
                }
                while k < c {
                    let top = *p00.add(k) * (1.0 - lx) + *p01.add(k) * lx;
                    let bot = *p10.add(k) * (1.0 - lx) + *p11.add(k) * lx;
                    *o.add(k) = top * (1.0 - ly) + bot * ly;
                    k += 1;
                }
            }
        }
    });
}

/// `out = f(a, b)` element-wise over rows (b may be `a`).
///
/// # Safety
/// `arena` holds the views, all of one shape.
unsafe fn zip_rows(
    pool: &Pool,
    arena: SyncPtr,
    a: &View,
    b: &View,
    out: &View,
    fv: &(dyn Fn(V, V) -> V + Sync),
    fs: &(dyn Fn(f32, f32) -> f32 + Sync),
) {
    let n = out.w * out.c;
    row_tasks(pool, out.h, &|y| {
        // SAFETY: a row of w * c floats in each view; this task writes row y.
        unsafe {
            let base = arena.get();
            let pa = base.add(a.at(y as isize, 0));
            let pb = base.add(b.at(y as isize, 0));
            let po = base.add(out.at(y as isize, 0));
            let mut k = 0;
            while k + 4 <= n {
                fv(V::load(pa.add(k)), V::load(pb.add(k))).store(po.add(k));
                k += 4;
            }
            while k < n {
                *po.add(k) = fs(*pa.add(k), *pb.add(k));
                k += 1;
            }
        }
    });
}

/// Element-wise sum.
///
/// # Safety
/// As `zip_rows`.
pub unsafe fn add(pool: &Pool, arena: SyncPtr, a: &View, b: &View, out: &View) {
    // SAFETY: forwarded.
    unsafe { zip_rows(pool, arena, a, b, out, &|x, y| x.add(y), &|x, y| x + y) }
}

/// Element-wise max(x, 0).
///
/// # Safety
/// As `zip_rows`.
pub unsafe fn relu(pool: &Pool, arena: SyncPtr, src: &View, out: &View) {
    // SAFETY: forwarded.
    unsafe {
        zip_rows(
            pool,
            arena,
            src,
            src,
            out,
            &|x, _| x.max(V::zero()),
            &|x, _| {
                if x < 0.0 { 0.0 } else { x }
            },
        )
    }
}

/// The logistic function, element-wise.
///
/// # Safety
/// As `zip_rows`.
pub unsafe fn sigmoid(pool: &Pool, arena: SyncPtr, src: &View, out: &View) {
    let n = out.w * out.c;
    row_tasks(pool, out.h, &|y| {
        // SAFETY: as in zip_rows.
        unsafe {
            let base = arena.get();
            let pa = base.add(src.at(y as isize, 0));
            let po = base.add(out.at(y as isize, 0));
            for k in 0..n {
                *po.add(k) = logistic(*pa.add(k));
            }
        }
    });
}

/// `1 / (1 + e^-x)`, computed in f64 with our own `exp`, so every build
/// (whatever C library or Rust `libm` it links) gives the same bits.
pub fn logistic(x: f32) -> f32 {
    (1.0 / (1.0 + exp64(-(x as f64)))) as f32
}

/// e^x in f64 to well under a float32 ulp: x = k ln 2 + r with |r| <= ln 2 / 2,
/// e^r by its Taylor series to r^9 (error below 1e-11 relative), times 2^k.
fn exp64(x: f64) -> f64 {
    if x > 700.0 {
        return f64::INFINITY;
    }
    if x < -700.0 {
        return 0.0;
    }
    let k = (x * core::f64::consts::LOG2_E).round();
    let r = x - k * core::f64::consts::LN_2;
    let mut p = 1.0 / 362_880.0;
    for d in [40_320.0, 5_040.0, 720.0, 120.0, 24.0, 6.0, 2.0, 1.0, 1.0] {
        p = p * r + 1.0 / d;
    }
    // 2^k for |k| <= 1010: exponent bits.
    p * f64::from_bits(((k as i64 + 1023) as u64) << 52)
}

/// Channel concatenation, copied (when something other than a
/// convolution reads it).
///
/// # Safety
/// `arena` holds the views; `out.c == a.c + b.c`.
pub unsafe fn concat(pool: &Pool, arena: SyncPtr, a: &View, b: &View, out: &View) {
    row_tasks(pool, out.h, &|y| {
        // SAFETY: within each view's row; this task writes row y.
        unsafe {
            let base = arena.get();
            for x in 0..out.w {
                let o = base.add(out.at(y as isize, x as isize));
                core::ptr::copy_nonoverlapping(base.add(a.at(y as isize, x as isize)), o, a.c);
                core::ptr::copy_nonoverlapping(
                    base.add(b.at(y as isize, x as isize)),
                    o.add(a.c),
                    b.c,
                );
            }
        }
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn logistic_is_accurate() {
        for i in -2000..=2000 {
            let x = i as f32 * 0.01;
            let want = 1.0 / (1.0 + (-(x as f64)).exp());
            let got = super::logistic(x) as f64;
            assert!((got - want).abs() <= want * 1e-7, "{x}: {got} vs {want}");
        }
        assert_eq!(super::logistic(-1000.0), 0.0);
        assert_eq!(super::logistic(1000.0), 1.0);
        assert_eq!(super::logistic(0.0), 0.5);
    }
}
