//! Windows and small numeric kernels shared by the processors.

use std::f64::consts::PI;

/// The zeroth-order modified Bessel function of the first kind, by its
/// power series (converges fast for the Kaiser β values used here, < 20).
pub fn bessel_i0(x: f64) -> f64 {
    let q = x * x / 4.0;
    let mut term = 1.0;
    let mut sum = 1.0;
    let mut k = 1.0;
    while term > sum * 1e-17 {
        term *= q / (k * k);
        sum += term;
        k += 1.0;
    }
    sum
}

/// Kaiser window at `t` in [-1, 1] (0 outside).
pub fn kaiser(t: f64, beta: f64, i0_beta: f64) -> f64 {
    if t.abs() >= 1.0 {
        return 0.0;
    }
    bessel_i0(beta * (1.0 - t * t).sqrt()) / i0_beta
}

/// Kaiser's formula for β given a stopband attenuation in dB.
pub fn kaiser_beta(atten_db: f64) -> f64 {
    if atten_db > 50.0 {
        0.1102 * (atten_db - 8.7)
    } else if atten_db > 21.0 {
        0.5842 * (atten_db - 21.0).powf(0.4) + 0.07886 * (atten_db - 21.0)
    } else {
        0.0
    }
}

/// sin(pi x) / (pi x).
pub fn sinc(x: f64) -> f64 {
    if x.abs() < 1e-12 {
        1.0
    } else {
        let a = PI * x;
        a.sin() / a
    }
}

/// A periodic Hann window of length `n` centred on index 0 of a circular
/// frame: `w[j] = 0.5 + 0.5 cos(2 pi j / n)` for j in -n/2..n/2, stored at
/// j mod n. Also its time derivative (per sample) and `j * w[j]`, which the
/// phase vocoder needs for instantaneous frequency and group delay.
pub fn centred_hann(n: usize) -> (Vec<f32>, Vec<f32>, Vec<f32>) {
    let mut h = vec![0.0; n];
    let mut dh = vec![0.0; n];
    let mut th = vec![0.0; n];
    for k in 0..n {
        let j = if k < n / 2 {
            k as f64
        } else {
            k as f64 - n as f64
        };
        let a = 2.0 * PI * j / n as f64;
        h[k] = (0.5 + 0.5 * a.cos()) as f32;
        dh[k] = (-PI / n as f64 * a.sin()) as f32;
        th[k] = (j * (0.5 + 0.5 * a.cos())) as f32;
    }
    (h, dh, th)
}

/// Dot product with eight independent accumulators, the shape LLVM turns
/// into SIMD128 (and SSE/NEON natively).
#[inline]
pub fn dot(a: &[f32], b: &[f32]) -> f32 {
    let n = a.len().min(b.len());
    let (a, b) = (&a[..n], &b[..n]);
    let mut acc = [0.0f32; 8];
    let mut ca = a.chunks_exact(8);
    let mut cb = b.chunks_exact(8);
    for (x, y) in (&mut ca).zip(&mut cb) {
        for l in 0..8 {
            acc[l] += x[l] * y[l];
        }
    }
    let mut tail = 0.0;
    for (x, y) in ca.remainder().iter().zip(cb.remainder()) {
        tail += x * y;
    }
    ((acc[0] + acc[4]) + (acc[1] + acc[5])) + ((acc[2] + acc[6]) + (acc[3] + acc[7])) + tail
}

/// Sum of squares, the same way.
#[inline]
pub fn energy(a: &[f32]) -> f32 {
    dot(a, a)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bessel_values() {
        assert!((bessel_i0(0.0) - 1.0).abs() < 1e-15);
        assert!((bessel_i0(1.0) - 1.266_065_877_752_008_4).abs() < 1e-12);
        assert!((bessel_i0(10.0) - 2_815.716_628_466_254).abs() < 1e-6);
    }

    #[test]
    fn hann_derivative_matches_difference() {
        let n = 256;
        let (h, dh, _) = centred_hann(n);
        for k in 1..n - 1 {
            if k == n / 2 || k == n / 2 - 1 {
                continue;
            }
            let num = (h[k + 1] - h[k - 1]) / 2.0;
            assert!((num - dh[k]).abs() < 1e-4, "k={k}");
        }
    }

    #[test]
    fn dot_with_tail() {
        let a: Vec<f32> = (0..37).map(|i| i as f32).collect();
        let b = vec![1.0; 37];
        assert_eq!(dot(&a, &b), 666.0);
    }
}
