//! Branch-free sine/cosine for phase rotation in the vocoder: range
//! reduction to [-π/2, π/2] and odd/even Taylor polynomials (error below
//! 1e-7, well under f32 resolution of a unit phasor), shaped so a loop of
//! them vectorises. The standard library's `sinf`/`cosf` compile to
//! scalar software routines in WebAssembly, ten times slower here.

use std::f32::consts::{FRAC_PI_2, PI};

const TAU: f32 = 2.0 * PI;
const INV_TAU: f32 = 1.0 / TAU;

/// Wraps an angle into [-π, π].
#[inline(always)]
pub fn wrap(x: f32) -> f32 {
    x - TAU * (x * INV_TAU).round()
}

/// (sin x, cos x) for any finite x.
#[inline(always)]
pub fn sincos(x: f32) -> (f32, f32) {
    let r = wrap(x);
    // Fold [-π, π] into [-π/2, π/2]: sin keeps, cos flips sign.
    let (r, sign) = if r > FRAC_PI_2 {
        (PI - r, -1.0)
    } else if r < -FRAC_PI_2 {
        (-PI - r, -1.0)
    } else {
        (r, 1.0)
    };
    let r2 = r * r;
    let s = r
        * (1.0
            + r2 * (-1.0 / 6.0
                + r2 * (1.0 / 120.0
                    + r2 * (-1.0 / 5040.0 + r2 * (1.0 / 362_880.0 + r2 * (-1.0 / 39_916_800.0))))));
    let c = 1.0
        + r2 * (-0.5
            + r2 * (1.0 / 24.0
                + r2 * (-1.0 / 720.0
                    + r2 * (1.0 / 40320.0
                        + r2 * (-1.0 / 3_628_800.0 + r2 * (1.0 / 479_001_600.0))))));
    (s, sign * c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accurate_over_many_turns() {
        let mut worst = 0.0f32;
        for i in -6000..6000 {
            let x = i as f32 * 0.00731;
            let (s, c) = sincos(x);
            let (es, ec) = ((x as f64).sin() as f32, (x as f64).cos() as f32);
            worst = worst.max((s - es).abs()).max((c - ec).abs());
        }
        assert!(worst < 5e-6, "{worst}");
    }
}
