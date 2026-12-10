//! The floating-point functions the crate needs, for `no_std` (core has no
//! `sqrt`, `cbrt`, `exp` or `ln`). `cbrt` is on the colour-conversion path;
//! the rest run a few hundred times per palette, never per pixel.

/// Square root by Newton's method from an exponent-halving first guess;
/// within one or two ulps for finite non-negative input.
pub fn sqrt(x: f32) -> f32 {
    if x <= 0.0 || x.is_nan() {
        return 0.0;
    }
    if x.is_infinite() {
        return x;
    }
    let mut y = f32::from_bits((x.to_bits() >> 1) + 0x1fbd_1df5);
    for _ in 0..3 {
        y = 0.5 * (y + x / y);
    }
    y
}

/// Cube root: Kahan's exponent-thirding guess, then Newton steps. Within a
/// couple of ulps over the range colour conversion uses (and beyond).
pub fn cbrt(x: f32) -> f32 {
    if x == 0.0 || x.is_nan() {
        return 0.0;
    }
    let neg = x < 0.0;
    let a = if neg { -x } else { x };
    let mut y = f32::from_bits(a.to_bits() / 3 + 0x2a51_4067);
    for _ in 0..3 {
        y = (2.0 * y + a / (y * y)) * (1.0 / 3.0);
    }
    if neg { -y } else { y }
}

/// Natural logarithm, for `x > 0`, to about 1e-15 relative.
pub fn ln(x: f64) -> f64 {
    if x <= 0.0 {
        return f64::NEG_INFINITY;
    }
    // x = m * 2^e with m in [sqrt(1/2), sqrt(2)).
    let bits = x.to_bits();
    let mut e = ((bits >> 52) & 0x7ff) as i64 - 1023;
    let mut m = f64::from_bits((bits & 0x000f_ffff_ffff_ffff) | 0x3ff0_0000_0000_0000);
    if m > core::f64::consts::SQRT_2 {
        m *= 0.5;
        e += 1;
    }
    // ln m = 2 atanh(s), s = (m - 1) / (m + 1), |s| < 0.172.
    let s = (m - 1.0) / (m + 1.0);
    let s2 = s * s;
    let mut term = s;
    let mut sum = 0.0;
    let mut k = 1.0;
    while k < 40.0 {
        sum += term / k;
        term *= s2;
        k += 2.0;
    }
    2.0 * sum + e as f64 * core::f64::consts::LN_2
}

/// `e^x`, to about 1e-15 relative, for |x| < 700.
pub fn exp(x: f64) -> f64 {
    if x < -700.0 {
        return 0.0;
    }
    let k = round64(x / core::f64::consts::LN_2);
    let r = x - k * core::f64::consts::LN_2;
    let mut term = 1.0;
    let mut sum = 1.0;
    let mut n = 1.0;
    while n < 20.0 {
        term *= r / n;
        sum += term;
        n += 1.0;
    }
    let scale = f64::from_bits(((k as i64 + 1023) as u64) << 52);
    sum * scale
}

/// `x^y` for `x > 0`.
pub fn powf(x: f64, y: f64) -> f64 {
    if x <= 0.0 { 0.0 } else { exp(y * ln(x)) }
}

fn round64(x: f64) -> f64 {
    let t = x as i64 as f64;
    let d = x - t;
    if d >= 0.5 {
        t + 1.0
    } else if d <= -0.5 {
        t - 1.0
    } else {
        t
    }
}

/// `x` limited to `[lo, hi]`. Not `f32::clamp`, whose panic on crossed
/// bounds would bring float formatting into the module.
#[inline(always)]
pub fn clamp(x: f32, lo: f32, hi: f32) -> f32 {
    x.min(hi).max(lo)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roots_match_std() {
        let mut x = 1e-6f32;
        while x < 1e9 {
            let s = std::primitive::f32::sqrt(x);
            assert!((sqrt(x) - s).abs() <= s * 1e-6, "sqrt {x}");
            let c = std::primitive::f32::cbrt(x);
            assert!(
                (cbrt(x) - c).abs() <= c * 2e-6,
                "cbrt {x}: {} vs {c}",
                cbrt(x)
            );
            assert!((cbrt(-x) + c).abs() <= c * 2e-6);
            x *= 1.37;
        }
        assert_eq!(cbrt(0.0), 0.0);
    }

    #[test]
    fn exp_ln_pow_match_std() {
        let mut x = 1e-9f64;
        while x < 1e9 {
            let l = std::primitive::f64::ln(x);
            assert!((ln(x) - l).abs() <= 1e-13 * l.abs().max(1.0), "ln {x}");
            x *= 1.21;
        }
        let mut x = -50.0f64;
        while x < 50.0 {
            let e = std::primitive::f64::exp(x);
            assert!((exp(x) - e).abs() <= 1e-13 * e, "exp {x}");
            x += 0.173;
        }
        for i in 1..=255 {
            let v = i as f64 / 255.0;
            let p = std::primitive::f64::powf(v, 2.4);
            assert!((powf(v, 2.4) - p).abs() < 1e-13);
        }
    }
}
