//! A local threshold for every pixel, and the image cut at it.
//!
//! The image is split into 8 by 8 blocks. A block with contrast takes its
//! mean as its level; a flat block (inside a large module, or plain
//! background) takes half its minimum, raised to its neighbours' level
//! when they saw dark pixels nearby, so the inside of a big dark module
//! stays dark. The threshold of a block is the mean of the levels of the
//! 5 by 5 blocks around it: a 40-pixel window that follows shadows and
//! glare across a code. (This is the scheme of ZXing's hybrid binarizer,
//! written anew.)
//!
//! The thresholds are kept, so sampling can compare a sub-pixel value
//! with the threshold interpolated at the same point instead of reading
//! the cut image: a blurred module keeps how sure its sample is.

use crate::image::Gray;
use alloc::vec::Vec;

pub const BLOCK: usize = 8;

/// A block whose darkest and lightest pixels differ by no more than this
/// (or than three times the image's noise, if more) is flat.
const MIN_RANGE: u32 = 12;

/// The image's noise (standard deviation, grey levels) from the median
/// absolute second difference along every eighth row: flat ground has
/// this much ripple and no more, so a block of noise alone is not cut
/// into a speckle of runs (each a false start for the finder search).
fn noise(img: &Gray) -> u32 {
    let mut hist = [0u32; 1021];
    let mut count = 0u32;
    let w = img.width;
    let mut y = 4;
    while y < img.height {
        let row = &img.data[y * w..(y + 1) * w];
        let mut x = 1;
        while x + 1 < w {
            let d = (row[x - 1] as i32 - 2 * row[x] as i32 + row[x + 1] as i32).unsigned_abs();
            hist[d as usize] += 1;
            count += 1;
            x += 3;
        }
        y += 8;
    }
    let (mut seen, mut median) = (0u32, 0usize);
    for (v, &n) in hist.iter().enumerate() {
        seen += n;
        if 2 * seen >= count {
            median = v;
            break;
        }
    }
    // σ = median / (0.6745 · √6).
    (median as u32 * 100 / 165).min(60)
}

/// The cut image (1 dark, 0 light) and the per-block thresholds.
#[derive(Default)]
pub struct Binary {
    pub width: usize,
    pub height: usize,
    pub bits: Vec<u8>,
    pub bw: usize,
    pub bh: usize,
    pub thr: Vec<u8>,
    level: Vec<u8>,
}

impl Binary {
    #[inline]
    pub fn dark(&self, x: usize, y: usize) -> bool {
        self.bits[y * self.width + x] != 0
    }

    /// The threshold at a point, interpolated between block centres.
    #[inline]
    pub fn threshold(&self, x: f32, y: f32) -> f32 {
        let fx = crate::math::clamp(x / BLOCK as f32 - 0.5, 0.0, (self.bw - 1) as f32);
        let fy = crate::math::clamp(y / BLOCK as f32 - 0.5, 0.0, (self.bh - 1) as f32);
        let (x0, y0) = (fx as usize, fy as usize);
        let (x1, y1) = ((x0 + 1).min(self.bw - 1), (y0 + 1).min(self.bh - 1));
        let (ax, ay) = (fx - x0 as f32, fy - y0 as f32);
        let t = |bx: usize, by: usize| self.thr[by * self.bw + bx] as f32;
        let top = t(x0, y0) + (t(x1, y0) - t(x0, y0)) * ax;
        let bottom = t(x0, y1) + (t(x1, y1) - t(x0, y1)) * ax;
        top + (bottom - top) * ay
    }
}

/// Cuts `img` (at least 8 by 8 pixels) into `out`.
pub fn binarize(img: &Gray, out: &mut Binary) {
    let (w, h) = (img.width, img.height);
    out.width = w;
    out.height = h;
    let bw = w.div_ceil(BLOCK);
    let bh = h.div_ceil(BLOCK);
    out.bw = bw;
    out.bh = bh;
    out.level.clear();
    out.level.resize(bw * bh, 0);
    let flat = MIN_RANGE.max(3 * noise(img));
    // A block's pixels; the last row and column of blocks are pushed back
    // inside the image.
    let origin = |b: usize, len: usize| (b * BLOCK).min(len.saturating_sub(BLOCK));
    for by in 0..bh {
        let y0 = origin(by, h);
        let rows = BLOCK.min(h);
        for bx in 0..bw {
            let x0 = origin(bx, w);
            let cols = BLOCK.min(w);
            let (mut lo, mut hi, mut sum) = (255u32, 0u32, 0u32);
            for y in y0..y0 + rows {
                let row = &img.data[y * w + x0..y * w + x0 + cols];
                for &p in row {
                    let p = p as u32;
                    sum += p;
                    lo = lo.min(p);
                    hi = hi.max(p);
                }
            }
            let n = (rows * cols) as u32;
            let mut level = sum / n;
            if hi - lo <= flat {
                // Flat: assume light, unless the blocks above and to the left
                // saw a dark level brighter than this block's darkest pixel.
                level = lo / 2;
                if by > 0 && bx > 0 {
                    let l = &out.level;
                    let near = (l[(by - 1) * bw + bx] as u32
                        + 2 * l[by * bw + bx - 1] as u32
                        + l[(by - 1) * bw + bx - 1] as u32)
                        / 4;
                    if lo < near {
                        level = near;
                    }
                }
            }
            out.level[by * bw + bx] = level as u8;
        }
    }
    // 5 x 5 block means, by running sums over rows then columns.
    let mut rowsum = alloc::vec![0u32; bw * bh];
    for by in 0..bh {
        let mut acc = 0u32;
        let line = &out.level[by * bw..(by + 1) * bw];
        // Window [bx-2, bx+2] clamped: prefix sums.
        let mut prefix = Vec::with_capacity(bw + 1);
        prefix.push(0u32);
        for &v in line {
            acc += v as u32;
            prefix.push(acc);
        }
        for bx in 0..bw {
            let a = bx.saturating_sub(2);
            let b = (bx + 3).min(bw);
            rowsum[by * bw + bx] = (prefix[b] - prefix[a]) * 16 / (b - a) as u32;
        }
    }
    out.thr.clear();
    out.thr.resize(bw * bh, 0);
    for bx in 0..bw {
        for by in 0..bh {
            let a = by.saturating_sub(2);
            let b = (by + 3).min(bh);
            let mut s = 0u32;
            for k in a..b {
                s += rowsum[k * bw + bx];
            }
            out.thr[by * bw + bx] = (s / ((b - a) as u32 * 16)) as u8;
        }
    }
    out.bits.clear();
    out.bits.resize(w * h, 0);
    for by in 0..bh {
        let y0 = by * BLOCK;
        let y1 = (y0 + BLOCK).min(h);
        for bx in 0..bw {
            let t = out.thr[by * bw + bx];
            let x0 = bx * BLOCK;
            let x1 = (x0 + BLOCK).min(w);
            for y in y0..y1 {
                let src = &img.data[y * w + x0..y * w + x1];
                let dst = &mut out.bits[y * w + x0..y * w + x1];
                for (d, &p) in dst.iter_mut().zip(src) {
                    *d = u8::from(p <= t);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_a_gradient() {
        // Dark squares on a background brightening left to right.
        let (w, h) = (96, 64);
        let mut data = alloc::vec![0u8; w * h];
        for y in 0..h {
            for x in 0..w {
                let bg = 60 + (x * 180 / w) as u8;
                let square = (x / 12 + y / 12) % 2 == 0;
                data[y * w + x] = if square { bg / 3 } else { bg };
            }
        }
        let img = Gray {
            data: &data,
            width: w,
            height: h,
        };
        let mut b = Binary::default();
        binarize(&img, &mut b);
        let mut wrong = 0;
        for y in 0..h {
            for x in 0..w {
                let square = (x / 12 + y / 12) % 2 == 0;
                if b.dark(x, y) != square {
                    wrong += 1;
                }
            }
        }
        assert!(wrong < w * h / 50, "{wrong}");
    }
}
