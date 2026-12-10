//! Interleaved 2 of 5 (ISO/IEC 16390), ITF-14 included.
//!
//! Digits go in pairs: the five bars carry the first, the five spaces the
//! second, two of each five wide. Bars and spaces are classified apart,
//! which keeps print gain (bars wider, spaces narrower by the same amount)
//! from turning a narrow bar wide. Start is four narrow elements, stop a
//! wide bar, a narrow space and a narrow bar, then the quiet zone. ITF has
//! no mandatory check digit (ITF-14's is a GS1 convention), so the collector
//! asks two scan lines to agree; six digits at least.

use super::{Hit, pattern_cost, similar, wide_narrow};
use crate::Format;
use alloc::vec::Vec;

/// The wide elements of digits 0 to 9, first element in bit 4.
pub const PATTERNS: [u16; 10] = [
    0b00110, 0b10001, 0b01001, 0b11000, 0b00101, 0b10100, 0b01100, 0b00011, 0b10010, 0b01010,
];

fn digit(w: [f32; 5]) -> Option<(u8, f32)> {
    let (mask, narrow) = wide_narrow(&w, 2)?;
    PATTERNS
        .iter()
        .position(|&p| p == mask)
        .map(|d| (d as u8, narrow))
}

pub fn decode(w: &[f32], hits: &mut Vec<Hit>) {
    let n = w.len();
    let mut i = 1;
    let mut text = Vec::new();
    while i + 4 + 30 + 3 < n {
        match symbol_at(w, i, &mut text) {
            Some(end) => {
                hits.push(Hit {
                    format: Format::Itf,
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
    let start = &w[i..i + 4];
    if pattern_cost(start, &[1, 1, 1, 1], 4.0) > 1.2 {
        return None;
    }
    let mut narrow: f32 = start.iter().sum::<f32>() / 4.0;
    if w[i - 1] < 6.0 * narrow {
        return None;
    }
    text.clear();
    let mut at = i + 4;
    loop {
        if at + 4 > w.len() {
            return None;
        }
        // Stop: wide bar, narrow space, narrow bar, quiet zone.
        if w[at + 3] >= 5.0 * narrow {
            let (bar, space, last) = (w[at], w[at + 1], w[at + 2]);
            let n2 = 0.5 * (space + last);
            if bar >= 1.6 * n2
                && similar(space, last, 2.5)
                && similar(n2, narrow, 1.6)
                && text.len() >= 6
            {
                return Some(at + 3);
            }
            return None;
        }
        if at + 10 > w.len() {
            return None;
        }
        let e = &w[at..at + 10];
        let (bars, nb) = digit([e[0], e[2], e[4], e[6], e[8]])?;
        let (spaces, ns) = digit([e[1], e[3], e[5], e[7], e[9]])?;
        let local = 0.5 * (nb + ns);
        if !similar(local, narrow, 1.4) {
            return None;
        }
        text.push(b'0' + bars);
        text.push(b'0' + spaces);
        narrow = local;
        at += 10;
        if text.len() > 80 {
            return None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_of_five() {
        for p in PATTERNS {
            assert_eq!(p.count_ones(), 2);
        }
    }
}
