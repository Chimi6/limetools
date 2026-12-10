//! A palette and fast nearest-colour search in Oklab.
//!
//! Search uses Orchard's method (M. T. Orchard, 1991): for each palette
//! entry, the others sorted by distance. Starting from a good guess `g`
//! (the previous pixel's colour, the previous assignment of a point), an
//! entry `j` with `|c_g - c_j| >= 2 |q - c_g|` cannot be nearer to `q` than
//! `c_g` (triangle inequality), and since the list is sorted, the search
//! stops at the first such entry. With a guess that is usually right this
//! looks at a handful of entries instead of 256, and the answer is exact.

use crate::color::{Lab, Srgb, dist2};
use crate::sort::{f32_key, pack, sort, sort_by_key};
use alloc::vec;
use alloc::vec::Vec;

/// Up to 256 opaque colours, with their Oklab coordinates and neighbour
/// lists for search.
#[derive(Clone)]
pub struct Palette {
    rgb: Vec<[u8; 3]>,
    lab: Vec<Lab>,
    /// For entry `i`, `neighbours[i * n..(i + 1) * n]`: every entry
    /// (itself first) by increasing distance from `i`.
    neighbours: Vec<u16>,
    /// The squared distances matching `neighbours`, times four (so a test
    /// against `2 |q - c|` needs no square root).
    limits: Vec<f32>,
}

impl Palette {
    /// A palette of the given colours (at most 256; more are dropped).
    pub fn new(colors: &[[u8; 3]], srgb: &Srgb) -> Self {
        let rgb: Vec<[u8; 3]> = colors.iter().take(256).copied().collect();
        let lab = rgb.iter().map(|&c| srgb.lab(c)).collect();
        Self::from_parts(rgb, lab)
    }

    /// A palette whose Oklab coordinates are already known (the quantiser's
    /// centroids, which are more exact than their 8-bit rounding).
    pub(crate) fn from_parts(rgb: Vec<[u8; 3]>, lab: Vec<Lab>) -> Self {
        let n = rgb.len();
        let mut neighbours = Vec::with_capacity(n * n);
        let mut limits = Vec::with_capacity(n * n);
        let mut order: Vec<u64> = Vec::with_capacity(n);
        for i in 0..n {
            order.clear();
            order.extend((0..n).map(|j| pack(f32_key(dist2(lab[i], lab[j])), j as u32)));
            sort(&mut order);
            // Itself first, even when another entry has the same colour.
            if let Some(p) = order.iter().position(|&o| o as u32 as usize == i) {
                order[..=p].rotate_right(1);
            }
            for &o in &order {
                let j = o as u32 as usize;
                neighbours.push(j as u16);
                limits.push(dist2(lab[i], lab[j]) / 4.0);
            }
        }
        Palette {
            rgb,
            lab,
            neighbours,
            limits,
        }
    }

    pub fn len(&self) -> usize {
        self.rgb.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rgb.is_empty()
    }

    /// The colours, in index order.
    pub fn colors(&self) -> &[[u8; 3]] {
        &self.rgb
    }

    /// Oklab coordinates, in index order.
    pub fn labs(&self) -> &[Lab] {
        &self.lab
    }

    /// The entry nearest to `q`, with its squared distance, searching
    /// outward from entry `guess`. Exact.
    #[inline]
    pub fn nearest(&self, q: Lab, guess: usize) -> (usize, f32) {
        let n = self.lab.len();
        let g = if guess < n { guess } else { 0 };
        let dg = dist2(q, self.lab[g]);
        let mut best = g;
        let mut best_d = dg;
        let row = g * n;
        let neighbours = &self.neighbours[row + 1..row + n];
        let limits = &self.limits[row + 1..row + n];
        for (&j, &limit) in neighbours.iter().zip(limits) {
            // |c_g - c_j|^2 / 4 >= |q - c_g|^2: no entry from here on can
            // beat c_g, and so none can beat the best so far.
            if limit >= dg {
                break;
            }
            let d = dist2(q, self.lab[j as usize]);
            if d < best_d {
                best_d = d;
                best = j as usize;
            }
        }
        (best, best_d)
    }

    /// The nearest entry by trying them all (for tests and tiny palettes).
    pub fn nearest_brute(&self, q: Lab) -> (usize, f32) {
        let mut best = (0, f32::INFINITY);
        for (i, &c) in self.lab.iter().enumerate() {
            let d = dist2(q, c);
            if d < best.1 {
                best = (i, d);
            }
        }
        best
    }

    /// The typical distance in sRGB units (0 to 255 a channel) from an
    /// entry to its nearest other entry: the median over the palette. Ordered
    /// dithering spreads its threshold over about this much.
    pub fn typical_spacing(&self) -> f32 {
        let n = self.rgb.len();
        if n < 2 {
            return 64.0;
        }
        let mut gaps: Vec<f32> = (0..n)
            .map(|i| {
                let mut best = f32::INFINITY;
                for j in 0..n {
                    if j != i {
                        let d: f32 = (0..3)
                            .map(|k| {
                                let v = self.rgb[i][k] as f32 - self.rgb[j][k] as f32;
                                v * v
                            })
                            .sum();
                        best = best.min(d);
                    }
                }
                crate::math::sqrt(best / 3.0)
            })
            .collect();
        sort_by_key(&mut gaps, |g| f32_key(*g));
        gaps[n / 2].max(1.0)
    }
}

/// Exact colour (`r << 16 | g << 8 | b`) to palette index.
#[derive(Clone)]
pub(crate) struct ColorIndex {
    keys: Vec<u32>,
    values: Vec<u8>,
}

impl ColorIndex {
    pub(crate) fn new(colors: &[[u8; 3]]) -> Self {
        let mut m = ColorIndex {
            keys: vec![u32::MAX; 1024],
            values: vec![0; 1024],
        };
        for (i, c) in colors.iter().enumerate() {
            let key = (c[0] as u32) << 16 | (c[1] as u32) << 8 | c[2] as u32;
            let mut s = Self::slot(key);
            while m.keys[s] != u32::MAX && m.keys[s] != key {
                s = (s + 1) & 1023;
            }
            m.keys[s] = key;
            m.values[s] = i as u8;
        }
        m
    }

    #[inline(always)]
    fn slot(key: u32) -> usize {
        (key.wrapping_mul(0x9E37_79B1) >> 22) as usize
    }

    #[inline(always)]
    pub(crate) fn get(&self, key: u32) -> Option<usize> {
        let mut s = Self::slot(key);
        loop {
            let k = self.keys[s];
            if k == key {
                return Some(self.values[s] as usize);
            }
            if k == u32::MAX {
                return None;
            }
            s = (s + 1) & 1023;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orchard_search_is_exact() {
        let srgb = Srgb::new();
        let mut seed = 12345u32;
        let mut rnd = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        let colors: Vec<[u8; 3]> = (0..200)
            .map(|_| {
                let v = rnd();
                [v as u8, (v >> 8) as u8, (v >> 16) as u8]
            })
            .collect();
        let p = Palette::new(&colors, &srgb);
        for k in 0..5000 {
            let v = rnd();
            let q = srgb.lab([v as u8, (v >> 8) as u8, (v >> 16) as u8]);
            let (i, d) = p.nearest(q, k % 200);
            let (_, bd) = p.nearest_brute(q);
            assert_eq!(d, bd, "query {k}: entry {i}");
        }
    }
}
