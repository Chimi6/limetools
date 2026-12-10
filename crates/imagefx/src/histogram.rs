//! The colour histogram a palette is built from: every distinct opaque
//! colour with how often it occurs, over one image or many frames.
//!
//! Colours start at full 24-bit precision. When there are more distinct
//! colours than the histogram's limit (video and photographs can have
//! millions), the low bit of each channel is dropped and the entries
//! merged, until they fit. Each entry keeps the exact sum of the colours
//! that fell into it, so its mean colour is exact whatever the precision:
//! merging loses where the colours were within a cell, never what they
//! averaged to.

use alloc::vec;
use alloc::vec::Vec;

/// One histogram cell.
#[derive(Clone, Copy, Debug)]
pub struct Entry {
    /// The cell's key: `r << 16 | g << 8 | b` after dropping `shift` bits.
    pub key: u32,
    /// How many pixels (or how much weight) fell into it.
    pub count: u32,
    /// The sum of those pixels' channels.
    pub sum: [u64; 3],
}

impl Entry {
    /// The mean colour of the cell, channels in `[0, 255]`.
    pub fn mean(&self) -> [f32; 3] {
        let n = self.count.max(1) as f64;
        [
            (self.sum[0] as f64 / n) as f32,
            (self.sum[1] as f64 / n) as f32,
            (self.sum[2] as f64 / n) as f32,
        ]
    }
}

const EMPTY: u32 = u32::MAX;

/// A histogram of opaque colours. Pixels with alpha below 128 are counted
/// apart, as transparent (GIF has one-bit transparency).
#[derive(Clone)]
pub struct Histogram {
    entries: Vec<Entry>,
    /// Open-addressing table of indices into `entries` (`EMPTY` when free).
    table: Vec<u32>,
    mask: usize,
    shift: u32,
    max_entries: usize,
    transparent: u64,
    pixels: u64,
}

impl Default for Histogram {
    fn default() -> Self {
        Self::new(1 << 17)
    }
}

#[inline(always)]
fn hash(key: u32) -> usize {
    (key.wrapping_mul(0x9E37_79B1) >> 8) as usize
}

impl Histogram {
    /// A histogram holding at most about `max_entries` distinct cells before
    /// it lowers its precision.
    pub fn new(max_entries: usize) -> Self {
        let max_entries = max_entries.clamp(1024, 1 << 22);
        let cap = 4096;
        Histogram {
            entries: Vec::new(),
            table: vec![EMPTY; cap],
            mask: cap - 1,
            shift: 0,
            max_entries,
            transparent: 0,
            pixels: 0,
        }
    }

    /// Adds RGBA pixels (`4` bytes each), every `step`-th pixel when `step`
    /// is above 1 (a fast, still representative sample of a big frame).
    pub fn add_rgba(&mut self, rgba: &[u8], step: usize) {
        let step = step.max(1) * 4;
        let mut last_rgb = u32::MAX;
        let mut last_slot = 0usize;
        let mut i = 0;
        while i + 3 < rgba.len() {
            let a = rgba[i + 3];
            if a < 128 {
                self.transparent += 1;
            } else {
                let rgb = (rgba[i] as u32) << 16 | (rgba[i + 1] as u32) << 8 | rgba[i + 2] as u32;
                if rgb == last_rgb {
                    // Runs of one colour are common (flat areas): skip the lookup.
                    let e = &mut self.entries[last_slot];
                    e.count += 1;
                    e.sum[0] += rgba[i] as u64;
                    e.sum[1] += rgba[i + 1] as u64;
                    e.sum[2] += rgba[i + 2] as u64;
                } else {
                    last_slot = self.add(rgb, 1);
                    last_rgb = rgb;
                }
                // `add` may have dropped a bit of precision, moving entries.
                if self.entries.len() > self.max_entries {
                    self.reduce();
                    last_rgb = u32::MAX;
                }
            }
            self.pixels += 1;
            i += step;
        }
    }

    /// Adds `count` pixels of colour `rgb` (`r << 16 | g << 8 | b`).
    /// Returns the entry's index.
    pub fn add(&mut self, rgb: u32, count: u32) -> usize {
        let key = self.key(rgb);
        let mut slot = hash(key) & self.mask;
        loop {
            let at = self.table[slot];
            if at == EMPTY {
                let index = self.entries.len();
                self.entries.push(Entry {
                    key,
                    count: 0,
                    sum: [0; 3],
                });
                self.table[slot] = index as u32;
                self.bump(index, rgb, count);
                if self.entries.len() * 2 > self.table.len() {
                    self.rehash(self.table.len() * 2);
                }
                return index;
            }
            if self.entries[at as usize].key == key {
                self.bump(at as usize, rgb, count);
                return at as usize;
            }
            slot = (slot + 1) & self.mask;
        }
    }

    #[inline(always)]
    fn bump(&mut self, index: usize, rgb: u32, count: u32) {
        let e = &mut self.entries[index];
        e.count += count;
        let c = count as u64;
        e.sum[0] += ((rgb >> 16) & 255) as u64 * c;
        e.sum[1] += ((rgb >> 8) & 255) as u64 * c;
        e.sum[2] += (rgb & 255) as u64 * c;
    }

    #[inline(always)]
    fn key(&self, rgb: u32) -> u32 {
        let s = self.shift;
        let m = (0xff >> s) as u32;
        ((rgb >> 16 >> s) & m) << 16 | ((rgb >> 8 >> s) & m) << 8 | ((rgb >> s) & m)
    }

    fn rehash(&mut self, cap: usize) {
        self.table.clear();
        self.table.resize(cap, EMPTY);
        self.mask = cap - 1;
        for (i, e) in self.entries.iter().enumerate() {
            let mut slot = hash(e.key) & self.mask;
            while self.table[slot] != EMPTY {
                slot = (slot + 1) & self.mask;
            }
            self.table[slot] = i as u32;
        }
    }

    /// Drops one more bit per channel and merges the entries that now share
    /// a cell, until they fit the limit.
    fn reduce(&mut self) {
        while self.entries.len() > self.max_entries && self.shift < 7 {
            self.shift += 1;
            let old = core::mem::take(&mut self.entries);
            self.table.iter_mut().for_each(|t| *t = EMPTY);
            for e in old {
                // Re-key: the old key had `shift - 1` bits dropped.
                let r = (e.key >> 16) & 255;
                let g = (e.key >> 8) & 255;
                let b = e.key & 255;
                let key = (r >> 1) << 16 | (g >> 1) << 8 | (b >> 1);
                let mut slot = hash(key) & self.mask;
                loop {
                    let at = self.table[slot];
                    if at == EMPTY {
                        self.table[slot] = self.entries.len() as u32;
                        self.entries.push(Entry { key, ..e });
                        break;
                    }
                    let t = &mut self.entries[at as usize];
                    if t.key == key {
                        t.count += e.count;
                        for c in 0..3 {
                            t.sum[c] += e.sum[c];
                        }
                        break;
                    }
                    slot = (slot + 1) & self.mask;
                }
            }
        }
    }

    /// The distinct cells.
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// How many bits per channel were dropped (0: exact colours).
    pub fn shift(&self) -> u32 {
        self.shift
    }

    /// Whether any pixel was transparent.
    pub fn has_transparent(&self) -> bool {
        self.transparent > 0
    }

    /// Pixels counted, transparent ones included.
    pub fn pixels(&self) -> u64 {
        self.pixels
    }

    /// Empties the histogram, keeping its memory and limit.
    pub fn clear(&mut self) {
        self.entries.clear();
        self.table.iter_mut().for_each(|t| *t = EMPTY);
        self.shift = 0;
        self.transparent = 0;
        self.pixels = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_exact_colours_and_transparency() {
        let mut h = Histogram::default();
        let px = [10, 20, 30, 255, 10, 20, 30, 255, 1, 2, 3, 200, 9, 9, 9, 0];
        h.add_rgba(&px, 1);
        assert_eq!(h.entries().len(), 2);
        assert!(h.has_transparent());
        assert_eq!(h.pixels(), 4);
        let e = h
            .entries()
            .iter()
            .find(|e| e.key == (10 << 16 | 20 << 8 | 30))
            .unwrap();
        assert_eq!(e.count, 2);
        assert_eq!(e.mean(), [10.0, 20.0, 30.0]);
    }

    #[test]
    fn reduces_precision_and_keeps_exact_means() {
        let mut h = Histogram::new(1024);
        let mut px = Vec::new();
        let mut total = [0u64; 3];
        for i in 0..20_000u32 {
            let c = [(i * 7) as u8, ((i * 13) >> 3) as u8, ((i * 31) >> 5) as u8];
            px.extend_from_slice(&[c[0], c[1], c[2], 255]);
            for k in 0..3 {
                total[k] += c[k] as u64;
            }
        }
        h.add_rgba(&px, 1);
        assert!(
            h.shift() > 0 && h.entries().len() <= 1024,
            "shift {} len {}",
            h.shift(),
            h.entries().len()
        );
        let mut sum = [0u64; 3];
        let mut n = 0u64;
        for e in h.entries() {
            n += e.count as u64;
            for k in 0..3 {
                sum[k] += e.sum[k];
            }
        }
        assert_eq!(n, 20_000);
        assert_eq!(sum, total);
    }
}
