//! Code 39 (ISO/IEC 16388).
//!
//! A character is 9 elements, 5 bars and 4 spaces, of which exactly 3 are
//! wide, then a narrow gap. Each character is classified on its own, bars
//! and spaces apart ([`super::classify`]), so the wide-to-narrow ratio may
//! be anything from 2 to 3, may change along a code seen in perspective,
//! and print gain does not turn a narrow bar wide. The text is between the `*` start and stop.
//! There is no mandatory check character, so the collector asks two scan
//! lines to agree before reporting one.

use super::{Hit, classify, similar};
use crate::Format;
use alloc::vec::Vec;

pub const ALPHABET: &[u8; 44] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ-. $/+%*";

/// The wide elements of each character of [`ALPHABET`], first element in
/// bit 8.
pub const PATTERNS: [u16; 44] = [
    0x034, 0x121, 0x061, 0x160, 0x031, 0x130, 0x070, 0x025, 0x124, 0x064, 0x109, 0x049, 0x148,
    0x019, 0x118, 0x058, 0x00d, 0x10c, 0x04c, 0x01c, 0x103, 0x043, 0x142, 0x013, 0x112, 0x052,
    0x007, 0x106, 0x046, 0x016, 0x181, 0x0c1, 0x1c0, 0x091, 0x190, 0x0d0, 0x085, 0x184, 0x0c4,
    0x0a8, 0x0a2, 0x08a, 0x02a, 0x094,
];

const STAR: u8 = 43;

fn character(w: &[f32]) -> Option<u8> {
    classify(w, &PATTERNS).map(|i| i as u8)
}

pub fn decode(w: &[f32], hits: &mut Vec<Hit>) {
    let n = w.len();
    let mut i = 1;
    let mut text = Vec::new();
    while i + 9 + 1 + 9 + 1 + 9 < n {
        match symbol_at(w, i, &mut text) {
            Some(end) => {
                hits.push(Hit {
                    format: Format::Code39,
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
    let first = &w[i..i + 9];
    classify(first, &PATTERNS[STAR as usize..])?;
    let mut size: f32 = first.iter().sum();
    // Quiet zone: 0.3 of a character, about 4 narrow (the standard asks
    // 10, but crops are often tighter).
    if w[i - 1] < 0.3 * size {
        return None;
    }
    text.clear();
    let mut at = i + 9;
    loop {
        // The gap after a character: narrow, at most half a character.
        if at + 10 > w.len() || w[at] > 0.5 * size {
            return None;
        }
        let c = &w[at + 1..at + 10];
        let total: f32 = c.iter().sum();
        if !similar(total, size, 1.3) {
            return None;
        }
        let v = character(c)?;
        at += 10;
        if v == STAR {
            if at >= w.len() || w[at] < 0.3 * total || text.is_empty() {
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
    fn three_wide_of_nine_and_distinct() {
        for (i, p) in PATTERNS.iter().enumerate() {
            assert_eq!(p.count_ones(), 3, "{}", ALPHABET[i] as char);
            assert!(*p < 0x200);
        }
        assert!(super::super::tests::all_distinct(&PATTERNS));
    }
}
