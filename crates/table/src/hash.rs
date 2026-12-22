//! Hashes: a fast one for the tables inside, and FNV-1a 64 for what a
//! project keeps of a cell it changed (its meaning must never change).

use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};

const K: u64 = 0x517c_c1b7_2722_0a95;

#[inline]
pub fn mix(h: u64, x: u64) -> u64 {
    (h.rotate_left(5) ^ x).wrapping_mul(K)
}

/// Every byte of `b`, eight at a time.
#[inline]
pub fn bytes(mut h: u64, b: &[u8]) -> u64 {
    let mut words = b.chunks_exact(8);
    for w in &mut words {
        let mut a = [0u8; 8];
        a.copy_from_slice(w);
        h = mix(h, u64::from_le_bytes(a));
    }
    let rest = words.remainder();
    let mut a = [0u8; 8];
    a[..rest.len()].copy_from_slice(rest);
    mix(mix(h, u64::from_le_bytes(a)), b.len() as u64)
}

/// Spreads the high bits, which the multiplications fill best, downwards.
#[inline]
pub fn finish(h: u64) -> u64 {
    let h = (h ^ (h >> 32)).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    h ^ (h >> 29)
}

#[derive(Default)]
pub struct Fast(u64);

impl Hasher for Fast {
    fn finish(&self) -> u64 {
        finish(self.0)
    }
    fn write(&mut self, b: &[u8]) {
        self.0 = bytes(self.0, b);
    }
    fn write_u8(&mut self, x: u8) {
        self.0 = mix(self.0, u64::from(x));
    }
    fn write_u32(&mut self, x: u32) {
        self.0 = mix(self.0, u64::from(x));
    }
    fn write_u64(&mut self, x: u64) {
        self.0 = mix(self.0, x);
    }
    fn write_usize(&mut self, x: usize) {
        self.0 = mix(self.0, x as u64);
    }
}

pub type Map<K, V> = HashMap<K, V, BuildHasherDefault<Fast>>;

const FNV: u64 = 0xcbf2_9ce4_8422_2325;

fn fnv(mut h: u64, b: &[u8]) -> u64 {
    for &x in b {
        h = (h ^ u64::from(x)).wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// The hash an edit keeps of the cell it replaced: FNV-1a 64 of a 1 and the
/// text, or of a lone 0 for a missing cell.
pub fn cell(text: Option<&[u8]>) -> u64 {
    match text {
        Some(t) => fnv(fnv(FNV, &[1]), t),
        None => fnv(FNV, &[0]),
    }
}

/// Several cells in one hash, each with its length.
pub fn chain(h: u64, text: Option<&[u8]>) -> u64 {
    let n = text.map_or(u32::MAX, |t| t.len() as u32);
    fnv(fnv(h, &n.to_le_bytes()), text.unwrap_or_default())
}

pub const CHAIN: u64 = FNV;
