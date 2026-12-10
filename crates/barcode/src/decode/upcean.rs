//! EAN-13, UPC-A, EAN-8 and UPC-E (ISO/IEC 15420).
//!
//! All four start with the guard bar-space-bar of one module each, so one
//! search for that guard serves them. Each digit is 7 modules in 4
//! elements, and is read on its own scale (its 4 widths over 7), so a code
//! seen in perspective, whose modules grow from one end to the other, reads
//! as well as a flat one. Digits are matched mostly by their two
//! edge-to-similar-edge distances (see [`super::pattern_cost`]), which
//! print gain and blur leave alone.

use super::{Hit, pattern_cost, similar};
use crate::{Format, Formats};
use alloc::vec::Vec;

/// The L (odd parity) digits as widths, space first; the R digits are the
/// same widths bar first.
pub const L: [[u8; 4]; 10] = [
    [3, 2, 1, 1],
    [2, 2, 2, 1],
    [2, 1, 2, 2],
    [1, 4, 1, 1],
    [1, 1, 3, 2],
    [1, 2, 3, 1],
    [1, 1, 1, 4],
    [1, 3, 1, 2],
    [1, 2, 1, 3],
    [3, 1, 1, 2],
];

/// L and G (even parity: an L digit's widths reversed) together; index 10
/// and up is G.
pub const LG: [[u8; 4]; 20] = {
    let mut t = [[0u8; 4]; 20];
    let mut d = 0;
    while d < 10 {
        t[d] = L[d];
        t[d + 10] = [L[d][3], L[d][2], L[d][1], L[d][0]];
        d += 1;
    }
    t
};

/// EAN-13: the first digit from which of the six left digits are G (a set
/// bit, first digit in bit 5).
pub const FIRST_DIGIT: [u8; 10] = [
    0b000000, 0b001011, 0b001101, 0b001110, 0b010011, 0b011001, 0b011100, 0b010101, 0b010110,
    0b011010,
];

/// UPC-E, number system 0: which of the six digits are G, by check digit.
/// Number system 1 is the complement.
pub const UPCE_PARITY: [u8; 10] = [
    0b111000, 0b110100, 0b110010, 0b110001, 0b101100, 0b100110, 0b100011, 0b101010, 0b101001,
    0b100101,
];

/// A digit whose second-best pattern is within this of its best is in
/// doubt. Blur makes 1 and 7, and 2 and 8, alike (their edge-to-similar-edge
/// distances are equal), and two such doubts can trade places and still
/// pass the check digit, so a symbol with two doubtful digits is refused.
const DOUBT: f32 = 0.35;

/// The most a digit may differ from its pattern (in modules, as
/// `pattern_cost` counts) and still be read.
const MAX_DIGIT_COST: f32 = 2.6;

pub fn decode(w: &[f32], formats: Formats, hits: &mut Vec<Hit>) {
    let n = w.len();
    let want13 = formats.contains(Format::Ean13) || formats.contains(Format::UpcA);
    let want8 = formats.contains(Format::Ean8);
    let wante = formats.contains(Format::UpcE);
    let mut i = 1;
    while i + 33 <= n {
        if let Some(m) = guard(&w[i..i + 3]) {
            if w[i - 1] >= 2.5 * m {
                // As measured first; then with the print gain the guards
                // show taken out (which blur can fool, so not first).
                let found = [false, true].into_iter().any(|correct| {
                    (want13 && ean13(w, i, formats, correct, hits))
                        || (want8 && ean8(w, i, correct, hits))
                        || (wante && upce(w, i, correct, hits))
                });
                if found {
                    // Resume after the symbol (the last hit's end).
                    i = hits.last().map_or(i + 2, |h| h.end.max(i + 2) | 1);
                    continue;
                }
            }
        }
        i += 2;
    }
}

/// A run of equal elements (guards), giving the module width.
fn guard(w: &[f32]) -> Option<f32> {
    let total: f32 = w.iter().sum();
    let m = total / w.len() as f32;
    if m <= 0.0 {
        return None;
    }
    // Every bar-space pair two modules (which print gain leaves alone),
    // and no element past 1.9 modules or under 0.15: bars and spaces may
    // differ by gain, but neither may vanish or double.
    for pair in w.windows(2) {
        let t = pair[0] + pair[1];
        if !(1.5 * m..=2.5 * m).contains(&t) {
            return None;
        }
    }
    if w.iter().any(|&x| x > 1.9 * m || x < 0.15 * m) {
        return None;
    }
    Some(m)
}

/// Reads `count` digits starting at run `at`, checking each is about as wide
/// as the one before (or as `module * 7` for the first). Each bar is first
/// made `gain` narrower and each space `gain` wider (see [`gain`]). Fills
/// `digits` and returns the G-parity mask and the last digit's module width.
#[allow(clippy::too_many_arguments)]
fn digits(
    w: &[f32],
    mut at: usize,
    count: usize,
    allow_g: bool,
    module: f32,
    gain: f32,
    bar_first: bool,
    digits: &mut Vec<u8>,
    doubtful: &mut u32,
) -> Option<(u8, f32)> {
    let mut parity = 0u8;
    let mut size = module * 7.0;
    for k in 0..count {
        let mut d = [w[at], w[at + 1], w[at + 2], w[at + 3]];
        for (j, x) in d.iter_mut().enumerate() {
            let bar = (j % 2 == 0) == bar_first;
            *x = (*x + if bar { -gain } else { gain }).max(0.05 * module);
        }
        let d = &d[..];
        let total: f32 = d.iter().sum();
        let tolerance = if k == 0 { 1.6 } else { 1.35 };
        if !similar(total, size, tolerance) {
            return None;
        }
        // Always against L and G both: a G digit where only L may stand
        // (a code read backwards, or a misread) is refused, rather than
        // taken for its nearest L.
        let (mut best, mut second) = ((usize::MAX, MAX_DIGIT_COST), f32::MAX);
        for (index, p) in LG.iter().enumerate() {
            let c = pattern_cost(d, p, 7.0);
            if c < best.1 {
                second = second.min(best.1);
                best = (index, c);
            } else {
                second = second.min(c);
            }
        }
        let index = best.0;
        if index == usize::MAX || (index >= 10 && !allow_g) {
            return None;
        }
        if second - best.1 < DOUBT {
            *doubtful += 1;
        }
        digits.push((index % 10) as u8);
        parity = (parity << 1) | (index >= 10) as u8;
        size = total;
        at += 4;
    }
    Some((parity, size / 7.0))
}

/// Print gain, from a guard of equal elements starting with a bar if
/// `bar_first`: how much wider each bar is than it should be (and each space
/// narrower), half the difference of their means, at most 0.45 of a module
/// either way. Photos of printed codes often have bars 30 to 60 percent off.
fn gain(w: &[f32], bar_first: bool, module: f32) -> f32 {
    let (mut bars, mut nb, mut spaces, mut ns) = (0.0, 0, 0.0, 0);
    for (j, &x) in w.iter().enumerate() {
        if (j % 2 == 0) == bar_first {
            bars += x;
            nb += 1;
        } else {
            spaces += x;
            ns += 1;
        }
    }
    let e = 0.5 * (bars / nb as f32 - spaces / ns as f32);
    crate::math::clamp(e, -0.45 * module, 0.45 * module)
}

/// The middle or end guard at `at` with `len` elements, given the module
/// width of the digit before it; returns the guard's module width.
fn guard_after(w: &[f32], at: usize, len: usize, module: f32) -> Option<f32> {
    let m = guard(&w[at..at + len])?;
    similar(m, module, 1.5).then_some(m)
}

fn quiet_after(w: &[f32], at: usize, module: f32) -> bool {
    at < w.len() && w[at] >= 2.5 * module
}

/// The check digit of `data` (all digits but the check): weights 3 and 1
/// alternating from the right.
pub fn check_digit(data: &[u8]) -> u8 {
    let sum: u32 = data
        .iter()
        .rev()
        .enumerate()
        .map(|(k, &d)| d as u32 * if k % 2 == 0 { 3 } else { 1 })
        .sum();
    ((10 - sum % 10) % 10) as u8
}

fn ascii(digits: &[u8]) -> Vec<u8> {
    digits.iter().map(|d| b'0' + d).collect()
}

fn ean13(w: &[f32], i: usize, formats: Formats, correct: bool, hits: &mut Vec<Hit>) -> bool {
    // guard 3, 6 digits x 4, middle 5, 6 digits x 4, guard 3, then quiet.
    if i + 60 > w.len() {
        return false;
    }
    let m = guard(&w[i..i + 3]).unwrap_or(0.0);
    let g = if correct {
        gain(&w[i..i + 3], true, m)
    } else {
        0.0
    };
    let mut d = Vec::with_capacity(13);
    let mut doubt = 0;
    d.push(0);
    let Some((parity, m1)) = digits(w, i + 3, 6, true, m, g, false, &mut d, &mut doubt) else {
        return false;
    };
    let Some(first) = FIRST_DIGIT.iter().position(|&p| p == parity) else {
        return false;
    };
    d[0] = first as u8;
    let Some(mm) = guard_after(w, i + 27, 5, m1) else {
        return false;
    };
    let g = if correct {
        gain(&w[i + 27..i + 32], false, mm)
    } else {
        0.0
    };
    let Some((_, m2)) = digits(w, i + 32, 6, false, mm, g, true, &mut d, &mut doubt) else {
        return false;
    };
    let Some(me) = guard_after(w, i + 56, 3, m2) else {
        return false;
    };
    if !quiet_after(w, i + 59, me) || check_digit(&d[..12]) != d[12] || doubt >= 2 {
        return false;
    }
    let (format, text) = if d[0] == 0 && formats.contains(Format::UpcA) {
        (Format::UpcA, ascii(&d[1..]))
    } else if formats.contains(Format::Ean13) {
        (Format::Ean13, ascii(&d))
    } else {
        return false;
    };
    hits.push(Hit {
        format,
        bytes: text,
        gs1: false,
        start: i,
        end: i + 59,
    });
    true
}

fn ean8(w: &[f32], i: usize, correct: bool, hits: &mut Vec<Hit>) -> bool {
    // guard 3, 4 digits x 4, middle 5, 4 digits x 4, guard 3.
    if i + 44 > w.len() {
        return false;
    }
    let m = guard(&w[i..i + 3]).unwrap_or(0.0);
    let g = if correct {
        gain(&w[i..i + 3], true, m)
    } else {
        0.0
    };
    let mut d = Vec::with_capacity(8);
    let mut doubt = 0;
    let Some((parity, m1)) = digits(w, i + 3, 4, false, m, g, false, &mut d, &mut doubt) else {
        return false;
    };
    debug_assert_eq!(parity, 0);
    let Some(mm) = guard_after(w, i + 19, 5, m1) else {
        return false;
    };
    let g = if correct {
        gain(&w[i + 19..i + 24], false, mm)
    } else {
        0.0
    };
    let Some((_, m2)) = digits(w, i + 24, 4, false, mm, g, true, &mut d, &mut doubt) else {
        return false;
    };
    let Some(me) = guard_after(w, i + 40, 3, m2) else {
        return false;
    };
    if !quiet_after(w, i + 43, me) || check_digit(&d[..7]) != d[7] || doubt >= 2 {
        return false;
    }
    hits.push(Hit {
        format: Format::Ean8,
        bytes: ascii(&d),
        gs1: false,
        start: i,
        end: i + 43,
    });
    true
}

/// UPC-E's six digits as the UPC-A number they stand for (number system
/// first, check digit not included).
pub fn upce_to_upca(system: u8, d: &[u8]) -> [u8; 11] {
    let (a, b, c, x, y, z) = (d[0], d[1], d[2], d[3], d[4], d[5]);
    match z {
        0..=2 => [system, a, b, z, 0, 0, 0, 0, c, x, y],
        3 => [system, a, b, c, 0, 0, 0, 0, 0, x, y],
        4 => [system, a, b, c, x, 0, 0, 0, 0, 0, y],
        _ => [system, a, b, c, x, y, 0, 0, 0, 0, z],
    }
}

fn upce(w: &[f32], i: usize, correct: bool, hits: &mut Vec<Hit>) -> bool {
    // guard 3, 6 digits x 4, end guard 6 (space first).
    if i + 34 > w.len() {
        return false;
    }
    let m = guard(&w[i..i + 3]).unwrap_or(0.0);
    let g = if correct {
        gain(&w[i..i + 3], true, m)
    } else {
        0.0
    };
    let mut d = Vec::with_capacity(8);
    let mut doubt = 0;
    let Some((parity, m1)) = digits(w, i + 3, 6, true, m, g, false, &mut d, &mut doubt) else {
        return false;
    };
    let Some(me) = guard_after(w, i + 27, 6, m1) else {
        return false;
    };
    if !quiet_after(w, i + 33, me) || doubt >= 2 {
        return false;
    }
    let Some((system, check)) = (0..2u8).find_map(|s| {
        let table_parity = |c: usize| {
            if s == 0 {
                UPCE_PARITY[c]
            } else {
                !UPCE_PARITY[c] & 0x3f
            }
        };
        (0..10)
            .find(|&c| table_parity(c) == parity)
            .map(|c| (s, c as u8))
    }) else {
        return false;
    };
    if check_digit(&upce_to_upca(system, &d)) != check {
        return false;
    }
    let mut text = Vec::with_capacity(8);
    text.push(system);
    text.extend_from_slice(&d);
    text.push(check);
    hits.push(Hit {
        format: Format::UpcE,
        bytes: ascii(&text),
        gs1: false,
        start: i,
        end: i + 33,
    });
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_digits() {
        // 400638133393-1 and 9638507-4 are well-known examples.
        assert_eq!(check_digit(&[4, 0, 0, 6, 3, 8, 1, 3, 3, 3, 9, 3]), 1);
        assert_eq!(check_digit(&[9, 6, 3, 8, 5, 0, 7]), 4);
        // UPC-A 03600029145-2.
        assert_eq!(check_digit(&[0, 3, 6, 0, 0, 0, 2, 9, 1, 4, 5]), 2);
    }

    #[test]
    fn upce_expansion() {
        // 0 425261 4 is UPC-A 0 42100005264 (z = 1).
        assert_eq!(
            upce_to_upca(0, &[4, 2, 5, 2, 6, 1]),
            [0, 4, 2, 1, 0, 0, 0, 0, 5, 2, 6]
        );
        assert_eq!(check_digit(&upce_to_upca(0, &[4, 2, 5, 2, 6, 1])), 4);
    }

    #[test]
    fn tables_are_consistent() {
        for p in LG {
            assert_eq!(p.iter().sum::<u8>(), 7);
        }
        // Every L and G pattern distinct.
        assert!(super::super::tests::all_distinct(&LG));
    }
}
