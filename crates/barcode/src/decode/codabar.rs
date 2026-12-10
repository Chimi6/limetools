//! Codabar (also NW-7, USD-4).
//!
//! A character is 7 elements, 4 bars and 3 spaces, with two or three wide,
//! then a narrow gap; it starts and stops with one of A, B, C, D. Each
//! character is classified on its own, bars and spaces apart
//! ([`super::classify`]). The reported text leaves out the
//! start and stop letters. No mandatory check character, so the collector
//! asks two lines to agree; at least two characters of data.

use super::{Hit, classify, similar};
use crate::Format;
use alloc::vec::Vec;

pub const ALPHABET: &[u8; 20] = b"0123456789-$:/.+ABCD";

/// The wide elements of each character of [`ALPHABET`], first element in
/// bit 6.
pub const PATTERNS: [u16; 20] = [
    0x003, 0x006, 0x009, 0x060, 0x012, 0x042, 0x021, 0x024, 0x030, 0x048, 0x00c, 0x018, 0x045,
    0x051, 0x054, 0x015, 0x01a, 0x029, 0x00b, 0x00e,
];

fn character(w: &[f32]) -> Option<u8> {
    classify(w, &PATTERNS).map(|i| i as u8)
}

fn is_start_stop(v: u8) -> bool {
    v >= 16
}

pub fn decode(w: &[f32], hits: &mut Vec<Hit>) {
    let n = w.len();
    let mut i = 1;
    let mut text = Vec::new();
    while i + 8 * 4 < n {
        match symbol_at(w, i, &mut text) {
            Some(end) => {
                hits.push(Hit {
                    format: Format::Codabar,
                    bytes: text.clone(),
                    gs1: false,
                    start: i,
                    end,
                });
                i = end | 1;
            }
            None => i += 2,
        }
    }
}

fn symbol_at(w: &[f32], i: usize, text: &mut Vec<u8>) -> Option<usize> {
    let first = &w[i..i + 7];
    classify(first, &PATTERNS[16..])?;
    let mut size: f32 = first.iter().sum();
    // Quiet zone: 0.3 of a character, about 3 narrow.
    if w[i - 1] < 0.3 * size {
        return None;
    }
    text.clear();
    let mut at = i + 7;
    loop {
        if at + 8 > w.len() || w[at] > 0.5 * size {
            return None;
        }
        let c = &w[at + 1..at + 8];
        let total: f32 = c.iter().sum();
        if !similar(total, size, 1.35) {
            return None;
        }
        let v = character(c)?;
        at += 8;
        if is_start_stop(v) {
            if at >= w.len() || w[at] < 0.3 * total || text.len() < 2 {
                return None;
            }
            return Some(at);
        }
        text.push(ALPHABET[v as usize]);
        size = total;
        if text.len() > 80 {
            return None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patterns() {
        for (i, p) in PATTERNS.iter().enumerate() {
            let wide = p.count_ones();
            assert!(wide == 2 || wide == 3, "{}", ALPHABET[i] as char);
        }
        assert!(super::super::tests::all_distinct(&PATTERNS));
    }
}
