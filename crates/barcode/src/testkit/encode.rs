//! A small encoder for every format the decoder reads, for tests only.
//!
//! It shares the decoder's tables, so it cannot catch a wrong table on its
//! own: `bench/compare.py` decodes its images with zxing-cpp too, which is
//! the independent check (every format agreed when this was written).

use crate::Format;
use crate::decode::{codabar_tables, code39_tables, code128_tables, itf_tables, upcean_tables};
use std::vec::Vec;

/// The element widths of `text` as `format`, in modules, first element a
/// bar; `wide` is the wide-to-narrow ratio for Code 39, ITF and Codabar.
/// Returns `None` for text the format cannot hold. The text is what the
/// decoder reports (see [`expected_text`] for the check digit forms).
pub fn encode(format: Format, text: &str, wide: f32) -> Option<Vec<f32>> {
    let b = text.as_bytes();
    match format {
        Format::Ean13 => ean13(&digits(b, 12)?),
        Format::UpcA => {
            let mut d = std::vec![0u8];
            d.extend(digits(b, 11)?);
            ean13(&d)
        }
        Format::Ean8 => ean8(&digits(b, 7)?),
        Format::UpcE => upce(&digits(b, 7)?),
        Format::Code128 => code128(b),
        Format::Code39 => code39(b, wide),
        Format::Itf => itf(b, wide),
        Format::Codabar => codabar(b, wide),
        // Two-dimensional: `testkit::qr`.
        Format::QrCode => None,
    }
}

/// What the decoder should report for `text` encoded as `format`: EAN and
/// UPC with their check digit appended when `text` left it out.
pub fn expected_text(format: Format, text: &str) -> std::string::String {
    let data = |n: usize| -> Option<Vec<u8>> { digits(text.as_bytes(), n) };
    let with_check = |d: Vec<u8>| -> std::string::String {
        let c = upcean_tables::check_digit(&d);
        d.iter()
            .chain(core::iter::once(&c))
            .map(|&x| (b'0' + x) as char)
            .collect()
    };
    match format {
        Format::Ean13 => data(12).map(with_check),
        Format::UpcA => data(11).map(with_check),
        Format::Ean8 => data(7).map(with_check),
        Format::UpcE => data(7).map(|d| {
            let c = upcean_tables::check_digit(&upcean_tables::upce_to_upca(d[0], &d[1..]));
            d.iter()
                .chain(core::iter::once(&c))
                .map(|&x| (b'0' + x) as char)
                .collect()
        }),
        Format::Codabar => {
            let b = text.as_bytes();
            let framed =
                b.len() >= 2 && b"ABCD".contains(&b[0]) && b"ABCD".contains(&b[b.len() - 1]);
            Some(if framed {
                text[1..text.len() - 1].into()
            } else {
                text.into()
            })
        }
        _ => None,
    }
    .unwrap_or_else(|| text.into())
}

/// The first `n` digits of `b`, which must hold `n` or `n + 1` digits (the
/// last then a correct check digit).
fn digits(b: &[u8], n: usize) -> Option<Vec<u8>> {
    if (b.len() != n && b.len() != n + 1) || !b.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let d: Vec<u8> = b.iter().map(|c| c - b'0').collect();
    if d.len() == n + 1 && upcean_tables::check_digit(&d[..n]) != d[n] {
        return None;
    }
    Some(d[..n].to_vec())
}

fn push(out: &mut Vec<f32>, p: &[u8]) {
    out.extend(p.iter().map(|&x| x as f32));
}

fn ean13(d: &[u8]) -> Option<Vec<f32>> {
    let mut all = d.to_vec();
    all.push(upcean_tables::check_digit(d));
    let parity = upcean_tables::FIRST_DIGIT[all[0] as usize];
    let mut out = Vec::new();
    push(&mut out, &[1, 1, 1]);
    for (k, &x) in all[1..7].iter().enumerate() {
        let g = parity >> (5 - k) & 1 == 1;
        push(
            &mut out,
            &upcean_tables::LG[x as usize + if g { 10 } else { 0 }],
        );
    }
    push(&mut out, &[1, 1, 1, 1, 1]);
    for &x in &all[7..13] {
        push(&mut out, &upcean_tables::LG[x as usize]);
    }
    push(&mut out, &[1, 1, 1]);
    Some(out)
}

fn ean8(d: &[u8]) -> Option<Vec<f32>> {
    let mut all = d.to_vec();
    all.push(upcean_tables::check_digit(d));
    let mut out = Vec::new();
    push(&mut out, &[1, 1, 1]);
    for &x in &all[..4] {
        push(&mut out, &upcean_tables::LG[x as usize]);
    }
    push(&mut out, &[1, 1, 1, 1, 1]);
    for &x in &all[4..] {
        push(&mut out, &upcean_tables::LG[x as usize]);
    }
    push(&mut out, &[1, 1, 1]);
    Some(out)
}

fn upce(d: &[u8]) -> Option<Vec<f32>> {
    let system = d[0];
    if system > 1 {
        return None;
    }
    let check = upcean_tables::check_digit(&upcean_tables::upce_to_upca(system, &d[1..]));
    let mut parity = upcean_tables::UPCE_PARITY[check as usize];
    if system == 1 {
        parity = !parity & 0x3f;
    }
    let mut out = Vec::new();
    push(&mut out, &[1, 1, 1]);
    for (k, &x) in d[1..].iter().enumerate() {
        let g = parity >> (5 - k) & 1 == 1;
        push(
            &mut out,
            &upcean_tables::LG[x as usize + if g { 10 } else { 0 }],
        );
    }
    push(&mut out, &[1, 1, 1, 1, 1, 1]);
    Some(out)
}

fn code128(text: &[u8]) -> Option<Vec<f32>> {
    use code128_tables::*;
    // Values: start B (A if the text begins with a control character), C
    // for runs of four or more digits, SHIFT for single controls, FNC4 for
    // bytes above 127. Not optimal, which is fine for tests.
    let mut values = Vec::new();
    let all_digits = !text.is_empty() && text.len() % 2 == 0 && text.iter().all(u8::is_ascii_digit);
    #[derive(PartialEq, Clone, Copy)]
    enum Set {
        A,
        B,
        C,
    }
    let mut set = if all_digits {
        values.push(START_C);
        Set::C
    } else if text.first().is_some_and(|&c| c & 0x7f < 32) {
        values.push(START_A);
        Set::A
    } else {
        values.push(START_B);
        Set::B
    };
    let mut i = 0;
    while i < text.len() {
        let digit_run = text[i..].iter().take_while(|c| c.is_ascii_digit()).count();
        if set != Set::C && digit_run >= 4 && digit_run % 2 == 0 {
            values.push(99);
            set = Set::C;
        }
        if set == Set::C {
            if digit_run >= 2 {
                values.push((text[i] - b'0') * 10 + (text[i + 1] - b'0'));
                i += 2;
                continue;
            }
            values.push(100);
            set = Set::B;
        }
        let mut c = text[i];
        if c >= 128 {
            values.push(if set == Set::A { 101 } else { 100 });
            c -= 128;
        }
        let in_set = |s: Set, c: u8| if s == Set::A { c < 96 } else { c >= 32 };
        if !in_set(set, c) {
            // Shift for one character.
            values.push(98);
        }
        values.push(value_in(c));
        i += 1;
    }
    // The same in sets A and B for the characters each holds.
    fn value_in(c: u8) -> u8 {
        if c < 32 { c + 64 } else { c - 32 }
    }
    let check = values
        .iter()
        .enumerate()
        .fold(0u32, |s, (k, &v)| s + v as u32 * (k.max(1) as u32))
        % 103;
    values.push(check as u8);
    let mut out = Vec::new();
    for v in values {
        push(&mut out, &PATTERNS[v as usize]);
    }
    push(&mut out, &PATTERNS[STOP as usize]);
    out.push(2.0);
    Some(out)
}

fn binary(mask: u16, len: usize, wide: f32, out: &mut Vec<f32>) {
    for k in 0..len {
        out.push(if mask >> (len - 1 - k) & 1 == 1 {
            wide
        } else {
            1.0
        });
    }
}

fn code39(text: &[u8], wide: f32) -> Option<Vec<f32>> {
    use code39_tables::*;
    let mut out = Vec::new();
    let star = PATTERNS[43];
    binary(star, 9, wide, &mut out);
    for &c in text {
        let i = ALPHABET[..43].iter().position(|&a| a == c)?;
        out.push(1.0);
        binary(PATTERNS[i], 9, wide, &mut out);
    }
    out.push(1.0);
    binary(star, 9, wide, &mut out);
    Some(out)
}

fn itf(text: &[u8], wide: f32) -> Option<Vec<f32>> {
    use itf_tables::PATTERNS;
    if text.len() % 2 != 0 || !text.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let mut out = std::vec![1.0, 1.0, 1.0, 1.0];
    for pair in text.chunks(2) {
        let (a, b) = (
            PATTERNS[(pair[0] - b'0') as usize],
            PATTERNS[(pair[1] - b'0') as usize],
        );
        for k in 0..5 {
            out.push(if a >> (4 - k) & 1 == 1 { wide } else { 1.0 });
            out.push(if b >> (4 - k) & 1 == 1 { wide } else { 1.0 });
        }
    }
    out.extend([wide, 1.0, 1.0]);
    Some(out)
}

/// `text` is the data; it is framed by A and B. Begin it with one of
/// A, B, C, D and end it with one to choose others (`"C1234D"`).
fn codabar(text: &[u8], wide: f32) -> Option<Vec<f32>> {
    use codabar_tables::*;
    let framed: Vec<u8> = match (text.first(), text.last()) {
        (Some(a), Some(b)) if text.len() >= 2 && b"ABCD".contains(a) && b"ABCD".contains(b) => {
            text.to_vec()
        }
        _ => {
            let mut v = std::vec![b'A'];
            v.extend_from_slice(text);
            v.push(b'B');
            v
        }
    };
    let mut out = Vec::new();
    for (k, &c) in framed.iter().enumerate() {
        let i = ALPHABET.iter().position(|&a| a == c)?;
        if k > 0 {
            out.push(1.0);
        }
        binary(PATTERNS[i], 7, wide, &mut out);
    }
    Some(out)
}
