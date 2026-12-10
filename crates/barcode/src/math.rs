//! The little floating-point math the decoder needs, for `no_std` (core has
//! no `sqrt` or `floor`). None of it is on a per-pixel path.

/// Square root by Newton's method from an exponent-halving first guess;
/// exact to the last bit or one off, for finite non-negative input.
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

/// `x` limited to `[lo, hi]` (`lo` wins if they cross). Not `f32::clamp`,
/// whose panic on crossed bounds formats floats and brings 20 KB of float
/// printing into the WebAssembly module.
#[inline]
pub fn clamp(x: f32, lo: f32, hi: f32) -> f32 {
    x.min(hi).max(lo)
}

/// Sorts a short slice by a key, smallest first (insertion sort: a few
/// dozen bytes of code where the library's sort is a few kilobytes per
/// type, which in this module counts; the slices it sorts are short).
pub fn sort_small<T: Copy>(v: &mut [T], key: impl Fn(&T) -> f32) {
    for i in 1..v.len() {
        let x = v[i];
        let k = key(&x);
        let mut j = i;
        while j > 0 && key(&v[j - 1]) > k {
            v[j] = v[j - 1];
            j -= 1;
        }
        v[j] = x;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sqrt_matches_std() {
        let mut x = 1e-6f32;
        while x < 1e9 {
            let ours = sqrt(x);
            let std = std::primitive::f32::sqrt(x);
            assert!((ours - std).abs() <= std * 1e-6, "{x}: {ours} vs {std}");
            x *= 1.37;
        }
        assert_eq!(sqrt(0.0), 0.0);
        assert_eq!(sqrt(-1.0), 0.0);
    }
}
