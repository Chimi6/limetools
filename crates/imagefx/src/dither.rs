//! Dithering methods and the threshold maps of the ordered ones.

use crate::math::exp;
use alloc::vec;
use alloc::vec::Vec;

/// How colours between palette entries are rendered.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Dither {
    /// Nearest colour only: flat areas, visible banding in gradients, the
    /// smallest files.
    None,
    /// Floyd–Steinberg error diffusion (1976), serpentine: the smoothest
    /// gradients.
    #[default]
    FloydSteinberg,
    /// Atkinson's error diffusion (Apple, 1984): spreads only three quarters
    /// of the error, so highlights and shadows stay clean and contrast is
    /// kept, with a little less gradient depth.
    Atkinson,
    /// An 8x8 Bayer matrix (ordered): a regular cross-hatch, perfectly
    /// stable from frame to frame, compresses well.
    Bayer,
    /// A 64x64 blue-noise threshold map (ordered, void-and-cluster): a fine
    /// grain without Bayer's pattern, stable from frame to frame.
    BlueNoise,
}

impl Dither {
    /// From the names `dither` takes in JavaScript: `none`, `floyd-steinberg`
    /// (or `fs`), `atkinson`, `bayer`, `blue-noise`.
    pub fn from_code(code: u32) -> Dither {
        match code {
            0 => Dither::None,
            2 => Dither::Atkinson,
            3 => Dither::Bayer,
            4 => Dither::BlueNoise,
            _ => Dither::FloydSteinberg,
        }
    }

    pub fn is_ordered(self) -> bool {
        matches!(self, Dither::Bayer | Dither::BlueNoise)
    }
}

/// An ordered-dither threshold map: `size` by `size` values in `[0, 1)`,
/// tiled over the image.
#[derive(Clone)]
pub struct ThresholdMap {
    pub size: usize,
    pub values: Vec<f32>,
}

impl ThresholdMap {
    /// The classic recursive Bayer matrix, 8x8.
    pub fn bayer8() -> Self {
        let size = 8;
        let mut values = vec![0.0; size * size];
        for y in 0..size {
            for x in 0..size {
                // Interleave the bits of x ^ y and y, reversed.
                let (mut v, mut xc, mut yc) = (0usize, x ^ y, y);
                for _ in 0..3 {
                    v = (v << 2) | ((xc & 1) << 1) | (yc & 1);
                    xc >>= 1;
                    yc >>= 1;
                }
                values[y * size + x] = (v as f32 + 0.5) / 64.0;
            }
        }
        ThresholdMap { size, values }
    }

    /// A 64x64 blue-noise map by Ulichney's void-and-cluster method (1993):
    /// a sparse random pattern is relaxed (the tightest cluster's pixel moved
    /// to the largest void until that changes nothing), then every pixel is
    /// ranked by removing clusters from it and filling voids after it. The
    /// energy is a toroidal Gaussian (sigma 1.5), updated locally. About
    /// 20 ms, once per remapper.
    pub fn blue_noise() -> Self {
        let size = 64usize;
        let n = size * size;
        const SIGMA: f64 = 1.5;
        const R: isize = 6;
        let mut kernel = Vec::with_capacity(((2 * R + 1) * (2 * R + 1)) as usize);
        for dy in -R..=R {
            for dx in -R..=R {
                kernel.push(exp(-((dx * dx + dy * dy) as f64) / (2.0 * SIGMA * SIGMA)) as f32);
            }
        }
        let apply = |energy: &mut [f32], p: usize, sign: f32| {
            let (px, py) = ((p % size) as isize, (p / size) as isize);
            let mut k = 0;
            for dy in -R..=R {
                let y = (py + dy).rem_euclid(size as isize) as usize;
                for dx in -R..=R {
                    let x = (px + dx).rem_euclid(size as isize) as usize;
                    energy[y * size + x] += sign * kernel[k];
                    k += 1;
                }
            }
        };
        let tightest = |energy: &[f32], on: &[bool], want: bool| -> usize {
            let mut best = (0, f32::NEG_INFINITY);
            for i in 0..n {
                if on[i] == want && energy[i] > best.1 {
                    best = (i, energy[i]);
                }
            }
            best.0
        };
        let largest_void = |energy: &[f32], on: &[bool]| -> usize {
            let mut best = (0, f32::INFINITY);
            for i in 0..n {
                if !on[i] && energy[i] < best.1 {
                    best = (i, energy[i]);
                }
            }
            best.0
        };

        // Initial pattern: about a tenth of the pixels, from a fixed seed.
        let mut seed = 0x2545_F491u32;
        let mut on = vec![false; n];
        let mut energy = vec![0.0f32; n];
        let mut ones = 0;
        while ones < n / 10 {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            let p = seed as usize % n;
            if !on[p] {
                on[p] = true;
                apply(&mut energy, p, 1.0);
                ones += 1;
            }
        }
        // Relax: move the tightest cluster's pixel into the largest void.
        for _ in 0..n {
            let c = tightest(&energy, &on, true);
            on[c] = false;
            apply(&mut energy, c, -1.0);
            let v = largest_void(&energy, &on);
            on[v] = true;
            apply(&mut energy, v, 1.0);
            if v == c {
                break;
            }
        }
        let mut rank = vec![0u32; n];
        // Phase 1: rank the initial ones by removing clusters.
        {
            let mut on1 = on.clone();
            let mut e1 = energy.clone();
            for r in (0..ones).rev() {
                let c = tightest(&e1, &on1, true);
                on1[c] = false;
                apply(&mut e1, c, -1.0);
                rank[c] = r as u32;
            }
        }
        // Phases 2 and 3: fill the largest void, one pixel at a time.
        for r in ones..n {
            let v = largest_void(&energy, &on);
            on[v] = true;
            apply(&mut energy, v, 1.0);
            rank[v] = r as u32;
        }
        let values = rank.iter().map(|&r| (r as f32 + 0.5) / n as f32).collect();
        ThresholdMap { size, values }
    }

    #[inline(always)]
    pub fn at(&self, x: usize, y: usize) -> f32 {
        self.values[(y % self.size) * self.size + (x % self.size)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn is_permutation(m: &ThresholdMap) -> bool {
        let n = m.size * m.size;
        let mut seen = vec![false; n];
        for &v in &m.values {
            let r = (v * n as f32 - 0.5).round() as usize;
            if r >= n || seen[r] {
                return false;
            }
            seen[r] = true;
        }
        true
    }

    #[test]
    fn bayer_is_the_textbook_matrix() {
        let m = ThresholdMap::bayer8();
        assert!(is_permutation(&m));
        let first_row: Vec<u32> = (0..8).map(|x| (m.at(x, 0) * 64.0 - 0.5) as u32).collect();
        assert_eq!(first_row, [0, 32, 8, 40, 2, 34, 10, 42]);
    }

    #[test]
    fn blue_noise_ranks_every_pixel_and_has_no_low_frequencies() {
        let m = ThresholdMap::blue_noise();
        assert!(is_permutation(&m));
        // Thresholded at a half, every 8x8 block holds close to half ones:
        // white noise would vary far more.
        for by in 0..8 {
            for bx in 0..8 {
                let ones = (0..64)
                    .filter(|i| m.at(bx * 8 + i % 8, by * 8 + i / 8) < 0.5)
                    .count();
                assert!((20..=44).contains(&ones), "block {bx},{by}: {ones}");
            }
        }
    }
}
