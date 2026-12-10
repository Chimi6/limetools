//! Code 128 (ISO/IEC 15417), with GS1-128.
//!
//! Every symbol is 11 modules in 6 elements (the stop 13 in 7), designed to
//! be read by its edge-to-similar-edge distances, which is how
//! [`super::pattern_cost`] weighs them. Each symbol is read on its own
//! scale, so perspective does not matter; the mod-103 check symbol is
//! required.

use super::{Hit, best_pattern, similar};
use crate::Format;
use alloc::vec::Vec;

/// Symbol values 0 to 106 as element widths (106 is the stop pattern's
/// first six elements; its last bar is 2 modules).
pub const PATTERNS: [[u8; 6]; 107] = [
    [2, 1, 2, 2, 2, 2],
    [2, 2, 2, 1, 2, 2],
    [2, 2, 2, 2, 2, 1],
    [1, 2, 1, 2, 2, 3],
    [1, 2, 1, 3, 2, 2],
    [1, 3, 1, 2, 2, 2],
    [1, 2, 2, 2, 1, 3],
    [1, 2, 2, 3, 1, 2],
    [1, 3, 2, 2, 1, 2],
    [2, 2, 1, 2, 1, 3],
    [2, 2, 1, 3, 1, 2],
    [2, 3, 1, 2, 1, 2],
    [1, 1, 2, 2, 3, 2],
    [1, 2, 2, 1, 3, 2],
    [1, 2, 2, 2, 3, 1],
    [1, 1, 3, 2, 2, 2],
    [1, 2, 3, 1, 2, 2],
    [1, 2, 3, 2, 2, 1],
    [2, 2, 3, 2, 1, 1],
    [2, 2, 1, 1, 3, 2],
    [2, 2, 1, 2, 3, 1],
    [2, 1, 3, 2, 1, 2],
    [2, 2, 3, 1, 1, 2],
    [3, 1, 2, 1, 3, 1],
    [3, 1, 1, 2, 2, 2],
    [3, 2, 1, 1, 2, 2],
    [3, 2, 1, 2, 2, 1],
    [3, 1, 2, 2, 1, 2],
    [3, 2, 2, 1, 1, 2],
    [3, 2, 2, 2, 1, 1],
    [2, 1, 2, 1, 2, 3],
    [2, 1, 2, 3, 2, 1],
    [2, 3, 2, 1, 2, 1],
    [1, 1, 1, 3, 2, 3],
    [1, 3, 1, 1, 2, 3],
    [1, 3, 1, 3, 2, 1],
    [1, 1, 2, 3, 1, 3],
    [1, 3, 2, 1, 1, 3],
    [1, 3, 2, 3, 1, 1],
    [2, 1, 1, 3, 1, 3],
    [2, 3, 1, 1, 1, 3],
    [2, 3, 1, 3, 1, 1],
    [1, 1, 2, 1, 3, 3],
    [1, 1, 2, 3, 3, 1],
    [1, 3, 2, 1, 3, 1],
    [1, 1, 3, 1, 2, 3],
    [1, 1, 3, 3, 2, 1],
    [1, 3, 3, 1, 2, 1],
    [3, 1, 3, 1, 2, 1],
    [2, 1, 1, 3, 3, 1],
    [2, 3, 1, 1, 3, 1],
    [2, 1, 3, 1, 1, 3],
    [2, 1, 3, 3, 1, 1],
    [2, 1, 3, 1, 3, 1],
    [3, 1, 1, 1, 2, 3],
    [3, 1, 1, 3, 2, 1],
    [3, 3, 1, 1, 2, 1],
    [3, 1, 2, 1, 1, 3],
    [3, 1, 2, 3, 1, 1],
    [3, 3, 2, 1, 1, 1],
    [3, 1, 4, 1, 1, 1],
    [2, 2, 1, 4, 1, 1],
    [4, 3, 1, 1, 1, 1],
    [1, 1, 1, 2, 2, 4],
    [1, 1, 1, 4, 2, 2],
    [1, 2, 1, 1, 2, 4],
    [1, 2, 1, 4, 2, 1],
    [1, 4, 1, 1, 2, 2],
    [1, 4, 1, 2, 2, 1],
    [1, 1, 2, 2, 1, 4],
    [1, 1, 2, 4, 1, 2],
    [1, 2, 2, 1, 1, 4],
    [1, 2, 2, 4, 1, 1],
    [1, 4, 2, 1, 1, 2],
    [1, 4, 2, 2, 1, 1],
    [2, 4, 1, 2, 1, 1],
    [2, 2, 1, 1, 1, 4],
    [4, 1, 3, 1, 1, 1],
    [2, 4, 1, 1, 1, 2],
    [1, 3, 4, 1, 1, 1],
    [1, 1, 1, 2, 4, 2],
    [1, 2, 1, 1, 4, 2],
    [1, 2, 1, 2, 4, 1],
    [1, 1, 4, 2, 1, 2],
    [1, 2, 4, 1, 1, 2],
    [1, 2, 4, 2, 1, 1],
    [4, 1, 1, 2, 1, 2],
    [4, 2, 1, 1, 1, 2],
    [4, 2, 1, 2, 1, 1],
    [2, 1, 2, 1, 4, 1],
    [2, 1, 4, 1, 2, 1],
    [4, 1, 2, 1, 2, 1],
    [1, 1, 1, 1, 4, 3],
    [1, 1, 1, 3, 4, 1],
    [1, 3, 1, 1, 4, 1],
    [1, 1, 4, 1, 1, 3],
    [1, 1, 4, 3, 1, 1],
    [4, 1, 1, 1, 1, 3],
    [4, 1, 1, 3, 1, 1],
    [1, 1, 3, 1, 4, 1],
    [1, 1, 4, 1, 3, 1],
    [3, 1, 1, 1, 4, 1],
    [4, 1, 1, 1, 3, 1],
    [2, 1, 1, 4, 1, 2],
    [2, 1, 1, 2, 1, 4],
    [2, 1, 1, 2, 3, 2],
    [2, 3, 3, 1, 1, 1],
];

pub const START_A: u8 = 103;
pub const START_B: u8 = 104;
pub const START_C: u8 = 105;
pub const STOP: u8 = 106;
const CODE_C: u8 = 99;
const CODE_B: u8 = 100;
const CODE_A: u8 = 101;
const FNC1: u8 = 102;
const SHIFT: u8 = 98;
const FNC4_A: u8 = 101;
const FNC4_B: u8 = 100;

const MAX_COST: f32 = 3.6;

pub fn decode(w: &[f32], hits: &mut Vec<Hit>) {
    let n = w.len();
    let mut i = 1;
    let mut values = Vec::new();
    while i + 6 + 6 + 6 + 7 <= n {
        if let Some(end) = symbol_at(w, i, &mut values, hits) {
            i = end | 1;
        } else {
            i += 2;
        }
    }
}

/// Tries a symbol whose start character begins at bar `i`; returns the run
/// after it on success.
fn symbol_at(w: &[f32], i: usize, values: &mut Vec<u8>, hits: &mut Vec<Hit>) -> Option<usize> {
    let start = &w[i..i + 6];
    let size: f32 = start.iter().sum();
    // Quiet zone: 2.5 modules (the standard asks 10, but photos and labels
    // are often cropped tight; the check symbol and stop pattern guard
    // against reading a code out of the middle of another).
    if w[i - 1] < size * 2.5 / 11.0 {
        return None;
    }
    let (code, _) = best_pattern(start, &PATTERNS[103..106], 11.0, MAX_COST)?;
    values.clear();
    values.push(103 + code as u8);
    let mut at = i + 6;
    let mut size = size;
    loop {
        if at + 7 > w.len() {
            return None;
        }
        let s = &w[at..at + 6];
        let total: f32 = s.iter().sum();
        if !similar(total, size, 1.3) {
            return None;
        }
        let (v, _) = best_pattern(s, &PATTERNS, 11.0, MAX_COST)?;
        let v = v as u8;
        if v == STOP {
            // Its last bar, 2 modules, then the quiet zone.
            let module = total / 11.0;
            let bar = w[at + 6];
            if !(1.2 * module..=3.2 * module).contains(&bar) {
                return None;
            }
            if at + 7 >= w.len() || w[at + 7] < 1.5 * module {
                return None;
            }
            break;
        }
        if v >= 103 {
            return None;
        }
        values.push(v);
        size = total;
        at += 6;
        if values.len() > 200 {
            return None;
        }
    }
    // Start, at least one data symbol, check.
    if values.len() < 3 {
        return None;
    }
    let check = values.pop()?;
    let sum = values
        .iter()
        .enumerate()
        .fold(values[0] as u32, |s, (k, &v)| {
            if k == 0 { s } else { s + k as u32 * v as u32 }
        });
    if sum % 103 != check as u32 {
        return None;
    }
    let (bytes, gs1) = interpret(values)?;
    hits.push(Hit {
        format: Format::Code128,
        bytes,
        gs1,
        start: i,
        end: at + 7,
    });
    Some(at + 7)
}

/// The data of a symbol: start value first, data values after (no check).
fn interpret(values: &[u8]) -> Option<(Vec<u8>, bool)> {
    #[derive(Clone, Copy, PartialEq)]
    enum Set {
        A,
        B,
        C,
    }
    let mut set = match values[0] {
        START_A => Set::A,
        START_B => Set::B,
        START_C => Set::C,
        _ => return None,
    };
    let mut out = Vec::with_capacity(values.len() * 2);
    let mut gs1 = false;
    let mut shifted: Option<Set> = None;
    // FNC4: once for the next character, twice to latch until twice again.
    let mut fnc4_next = false;
    let mut fnc4_latch = false;
    let mut last_fnc4 = false;
    for (k, &v) in values[1..].iter().enumerate() {
        let current = shifted.take().unwrap_or(set);
        let is_fnc4 = (current == Set::A && v == FNC4_A) || (current == Set::B && v == FNC4_B);
        if is_fnc4 {
            if fnc4_next && last_fnc4 {
                fnc4_latch = !fnc4_latch;
                fnc4_next = false;
            } else {
                fnc4_next = true;
            }
            last_fnc4 = true;
            continue;
        }
        last_fnc4 = false;
        if v == FNC1 {
            if k == 0 {
                gs1 = true;
            } else {
                out.push(0x1d);
            }
            continue;
        }
        let high = if fnc4_latch != fnc4_next { 128u8 } else { 0 };
        match current {
            Set::C => match v {
                0..=99 => {
                    out.push(b'0' + v / 10);
                    out.push(b'0' + v % 10);
                }
                CODE_B => set = Set::B,
                CODE_A => set = Set::A,
                _ => return None,
            },
            Set::A | Set::B => match v {
                0..=95 => {
                    let c = if current == Set::A && v >= 64 {
                        v - 64
                    } else {
                        v + 32
                    };
                    out.push(c | high);
                    fnc4_next = false;
                }
                96 | 97 => {} // FNC3, FNC2: no data.
                SHIFT => shifted = Some(if current == Set::A { Set::B } else { Set::A }),
                CODE_C => set = Set::C,
                CODE_B if current == Set::A => set = Set::B,
                CODE_A if current == Set::B => set = Set::A,
                _ => return None,
            },
        }
    }
    Some((out, gs1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_invariants() {
        for (v, p) in PATTERNS.iter().enumerate() {
            assert_eq!(p.iter().map(|&x| x as u32).sum::<u32>(), 11, "{v}");
            // Bars hold an even number of modules.
            assert_eq!((p[0] + p[2] + p[4]) % 2, 0, "{v}");
        }
        assert!(super::super::tests::all_distinct(&PATTERNS));
    }

    #[test]
    fn interpretation() {
        // Start B, "Hi", code C, 12, 34.
        let v = [START_B, 40, 73, CODE_C, 12, 34];
        assert_eq!(interpret(&v), Some((b"Hi1234".to_vec(), false)));
        // GS1: start C, FNC1, 01, FNC1 later is GS.
        let v = [START_C, FNC1, 1, FNC1, 21];
        assert_eq!(interpret(&v), Some((b"01\x1d21".to_vec(), true)));
        // Set A control character and shift.
        let v = [START_A, 64 + 9, SHIFT, 65, 33];
        assert_eq!(interpret(&v), Some((b"\taA".to_vec(), false)));
        // FNC4 once: Latin-1 e acute (0xE9 = 128 + 'i').
        let v = [START_B, FNC4_B, 73];
        assert_eq!(interpret(&v), Some((alloc::vec![0xe9], false)));
    }
}
