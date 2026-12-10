//! Colour spaces. Palettes are chosen and colours matched in Oklab (Björn
//! Ottosson, 2020), a perceptual space where Euclidean distance follows
//! how different two colours look far better than RGB does, and which is
//! cheap: a matrix, a cube root, a matrix. Pixels themselves stay in sRGB;
//! only histogram entries, palette entries and the remapper's cache cells
//! are ever converted.

use crate::math::{cbrt, clamp, powf};

/// A colour in Oklab: lightness `L` in `[0, 1]`, `a` and `b` about ±0.4.
pub type Lab = [f32; 3];

/// sRGB transfer tables, built once per quantiser or remapper.
#[derive(Clone)]
pub struct Srgb {
    /// Linear light for each 8-bit sRGB value (and 1.0 again at 256, so the
    /// interpolation below needs no branch).
    lin: [f32; 257],
}

impl Default for Srgb {
    fn default() -> Self {
        Self::new()
    }
}

impl Srgb {
    pub fn new() -> Self {
        let mut lin = [0.0f32; 257];
        for (i, v) in lin.iter_mut().enumerate().take(256) {
            *v = srgb_to_linear(i as f64 / 255.0) as f32;
        }
        lin[256] = 1.0;
        Srgb { lin }
    }

    /// Linear light of an 8-bit sRGB value.
    #[inline(always)]
    pub fn linear(&self, v: u8) -> f32 {
        self.lin[v as usize]
    }

    /// Linear light of a fractional sRGB value in `[0, 255]`, interpolated
    /// between the table's entries (the curve is smooth enough that the
    /// error is below 1e-4).
    #[inline(always)]
    pub fn linear_f(&self, v: f32) -> f32 {
        let v = clamp(v, 0.0, 255.0);
        let i = v as usize;
        let f = v - i as f32;
        self.lin[i] + (self.lin[i + 1] - self.lin[i]) * f
    }

    /// Oklab of an 8-bit sRGB colour.
    #[inline]
    pub fn lab(&self, rgb: [u8; 3]) -> Lab {
        linear_to_lab([
            self.linear(rgb[0]),
            self.linear(rgb[1]),
            self.linear(rgb[2]),
        ])
    }

    /// Oklab of a fractional sRGB colour (channels in `[0, 255]`).
    #[inline]
    pub fn lab_f(&self, rgb: [f32; 3]) -> Lab {
        linear_to_lab([
            self.linear_f(rgb[0]),
            self.linear_f(rgb[1]),
            self.linear_f(rgb[2]),
        ])
    }
}

/// The sRGB transfer function's inverse (IEC 61966-2-1), `v` in `[0, 1]`.
pub fn srgb_to_linear(v: f64) -> f64 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        powf((v + 0.055) / 1.055, 2.4)
    }
}

/// The sRGB transfer function, linear `v` in `[0, 1]`.
pub fn linear_to_srgb(v: f64) -> f64 {
    if v <= 0.0031308 {
        v * 12.92
    } else {
        1.055 * powf(v, 1.0 / 2.4) - 0.055
    }
}

/// Linear sRGB to Oklab.
#[inline]
pub fn linear_to_lab(c: [f32; 3]) -> Lab {
    let [r, g, b] = c;
    let l = 0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b;
    let m = 0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b;
    let s = 0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b;
    let (l, m, s) = (cbrt(l), cbrt(m), cbrt(s));
    [
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    ]
}

/// Oklab to linear sRGB (may fall outside `[0, 1]` for colours out of gamut).
#[inline]
pub fn lab_to_linear(c: Lab) -> [f32; 3] {
    let [ll, a, b] = c;
    let l = ll + 0.396_337_78 * a + 0.215_803_76 * b;
    let m = ll - 0.105_561_346 * a - 0.063_854_17 * b;
    let s = ll - 0.089_484_18 * a - 1.291_485_5 * b;
    let (l, m, s) = (l * l * l, m * m * m, s * s * s);
    [
        4.076_741_7 * l - 3.307_711_6 * m + 0.230_969_94 * s,
        -1.268_438 * l + 2.609_757_4 * m - 0.341_319_38 * s,
        -0.004_196_086_3 * l - 0.703_418_6 * m + 1.707_614_7 * s,
    ]
}

/// Oklab to the nearest 8-bit sRGB colour (out-of-gamut channels clipped).
pub fn lab_to_srgb(c: Lab) -> [u8; 3] {
    let lin = lab_to_linear(c);
    let mut out = [0u8; 3];
    for (o, v) in out.iter_mut().zip(lin) {
        let s = linear_to_srgb(clamp(v, 0.0, 1.0) as f64) * 255.0;
        *o = (s + 0.5) as u8;
    }
    out
}

/// Squared Euclidean distance.
#[inline(always)]
pub fn dist2(a: Lab, b: Lab) -> f32 {
    let d0 = a[0] - b[0];
    let d1 = a[1] - b[1];
    let d2 = a[2] - b[2];
    d0 * d0 + d1 * d1 + d2 * d2
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_values() {
        let s = Srgb::new();
        // White is L = 1, a = b = 0; black is 0.
        let w = s.lab([255, 255, 255]);
        assert!(
            (w[0] - 1.0).abs() < 1e-3 && w[1].abs() < 1e-3 && w[2].abs() < 1e-3,
            "{w:?}"
        );
        assert_eq!(s.lab([0, 0, 0]), [0.0, 0.0, 0.0]);
        // Ottosson's reference: sRGB red is (0.6279, 0.2249, 0.1258).
        let r = s.lab([255, 0, 0]);
        assert!(
            (r[0] - 0.6279).abs() < 1e-3
                && (r[1] - 0.2249).abs() < 1e-3
                && (r[2] - 0.1258).abs() < 1e-3,
            "{r:?}"
        );
    }

    #[test]
    fn round_trips_every_grey_and_a_grid() {
        let s = Srgb::new();
        for v in 0..=255u8 {
            assert_eq!(lab_to_srgb(s.lab([v, v, v])), [v, v, v]);
        }
        for r in (0..=255).step_by(17) {
            for g in (0..=255).step_by(15) {
                for b in (0..=255).step_by(51) {
                    let c = [r as u8, g as u8, b as u8];
                    assert_eq!(lab_to_srgb(s.lab(c)), c);
                }
            }
        }
    }

    #[test]
    fn interpolated_linear_is_close() {
        let s = Srgb::new();
        for i in 0..2550 {
            let v = i as f32 / 10.0;
            let exact = srgb_to_linear(v as f64 / 255.0) as f32;
            assert!((s.linear_f(v) - exact).abs() < 1e-4, "{v}");
        }
    }
}
