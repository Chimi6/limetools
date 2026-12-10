//! IEEE 754 half precision, the weights' storage format.

/// fp16 bits to float32 (exact: every half is a float).
#[inline]
pub fn to_f32(h: u16) -> f32 {
    let sign = ((h as u32) & 0x8000) << 16;
    let exp = ((h >> 10) & 0x1f) as u32;
    let mant = (h & 0x3ff) as u32;
    let bits = if exp == 0 {
        if mant == 0 {
            sign
        } else {
            // Subnormal: value = mant * 2^-24, normalised for float32.
            let shift = mant.leading_zeros() - 21; // bring the top bit to bit 10
            let m = (mant << shift) & 0x3ff;
            let e = 127 - 15 - shift + 1;
            sign | (e << 23) | (m << 13)
        }
    } else if exp == 0x1f {
        sign | 0x7f80_0000 | (mant << 13)
    } else {
        sign | ((exp + 127 - 15) << 23) | (mant << 13)
    };
    f32::from_bits(bits)
}

#[cfg(test)]
mod tests {
    use super::to_f32;

    #[test]
    fn known_values() {
        assert_eq!(to_f32(0x3c00), 1.0);
        assert_eq!(to_f32(0xc000), -2.0);
        assert_eq!(to_f32(0x7bff), 65504.0);
        assert_eq!(to_f32(0x0001), 2f32.powi(-24));
        assert_eq!(to_f32(0x03ff), 1023.0 * 2f32.powi(-24));
        assert_eq!(to_f32(0x0200), 2f32.powi(-15));
        assert_eq!(to_f32(0x8000).to_bits(), 0x8000_0000);
        assert!(to_f32(0x7c00).is_infinite());
        assert!(to_f32(0x7e00).is_nan());
        assert_eq!(to_f32(0x3555), 0.333_251_95);
    }

    #[test]
    fn every_half_roundtrips_through_f64() {
        for h in 0..=u16::MAX {
            let f = to_f32(h);
            if f.is_nan() {
                continue;
            }
            // Reference: decode with f64 arithmetic.
            let sign = if h & 0x8000 != 0 { -1.0 } else { 1.0 };
            let e = ((h >> 10) & 0x1f) as i32;
            let m = (h & 0x3ff) as f64;
            let want = if e == 0 {
                sign * m * 2f64.powi(-24)
            } else if e == 31 {
                sign * f64::INFINITY
            } else {
                sign * (1.0 + m / 1024.0) * 2f64.powi(e - 15)
            };
            assert_eq!(f as f64, want, "{h:#06x}");
        }
    }
}
