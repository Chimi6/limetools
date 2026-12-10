//! Pixels: RGBA to luma, and sampling between pixels.

use alloc::vec::Vec;

/// An 8-bit grayscale image borrowed from the caller or the decoder.
pub struct Gray<'a> {
    pub data: &'a [u8],
    pub width: usize,
    pub height: usize,
}

/// Luma from 8-bit RGBA by the BT.601 weights in 8-bit fixed point
/// (77, 150, 29: they sum to 256, so white stays 255). Alpha is ignored.
pub fn rgba_to_luma(rgba: &[u8], out: &mut Vec<u8>) {
    out.clear();
    out.reserve(rgba.len() / 4);
    out.extend(
        rgba.chunks_exact(4)
            .map(|p| ((77 * p[0] as u32 + 150 * p[1] as u32 + 29 * p[2] as u32 + 128) >> 8) as u8),
    );
}

impl Gray<'_> {
    /// The value at a point between pixel centres, by bilinear
    /// interpolation; pixel `(i, j)` has its centre at `(i + 0.5, j + 0.5)`.
    /// Points outside are clamped to the border.
    #[inline]
    pub fn sample(&self, x: f32, y: f32) -> f32 {
        let fx = x - 0.5;
        let fy = y - 0.5;
        let max_x = (self.width - 1) as f32;
        let max_y = (self.height - 1) as f32;
        let fx = crate::math::clamp(fx, 0.0, max_x);
        let fy = crate::math::clamp(fy, 0.0, max_y);
        let x0 = fx as usize;
        let y0 = fy as usize;
        let ax = fx - x0 as f32;
        let ay = fy - y0 as f32;
        let x1 = (x0 + 1).min(self.width - 1);
        let y1 = (y0 + 1).min(self.height - 1);
        let row0 = y0 * self.width;
        let row1 = y1 * self.width;
        let p00 = self.data[row0 + x0] as f32;
        let p10 = self.data[row0 + x1] as f32;
        let p01 = self.data[row1 + x0] as f32;
        let p11 = self.data[row1 + x1] as f32;
        let top = p00 + (p10 - p00) * ax;
        let bottom = p01 + (p11 - p01) * ax;
        top + (bottom - top) * ay
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn luma_weights() {
        let mut out = Vec::new();
        rgba_to_luma(&[255, 255, 255, 0, 0, 0, 0, 255, 255, 0, 0, 255], &mut out);
        assert_eq!(out, [255, 0, 77]);
    }

    #[test]
    fn bilinear_between_centres() {
        let data = [0u8, 100, 200, 100];
        let g = Gray {
            data: &data,
            width: 2,
            height: 2,
        };
        assert_eq!(g.sample(0.5, 0.5), 0.0);
        assert_eq!(g.sample(1.0, 0.5), 50.0);
        assert_eq!(g.sample(1.0, 1.0), 100.0);
        assert_eq!(g.sample(-5.0, 9.0), 200.0);
    }
}
