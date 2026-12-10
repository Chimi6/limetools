//! One-dimensional symbols as bar and space widths.
//!
//! The tables are the decoder's (`crate::decode`), so a table error would
//! show in both directions alike; the tests read every symbol back with
//! the decoder and `bench/encode.py` with zxing-cpp, which is the
//! independent check.
//!
//! Code 128 chooses its code sets by a shortest path over (position, set):
//! each step encodes one character in the current set (two digits in set
//! C), shifts one character between A and B, or latches to another set,
//! and the path with the fewest symbol characters is the narrowest
//! symbol. Greedy rules (ZXing's look-ahead, the standard's Annex E
//! recommendations) are not always minimal; this is.

use super::EncodeError;
use crate::Format;
use crate::decode::{codabar, code39, code128, itf, upcean};
use alloc::string::String;
use alloc::vec::Vec;

/// A one-dimensional symbol.
#[derive(Clone, Debug, PartialEq)]
pub struct Linear {
    pub format: Format,
    /// What a reader reports: EAN and UPC with the check digit (UPC-E as
    /// its eight digits), Code 39 with its check character when asked for
    /// one (and in its Full ASCII form, the text given), Codabar without
    /// its start and stop letters.
    pub text: String,
    /// Element widths in modules, first a bar, bars and spaces alternating,
    /// quiet zones excluded. Narrow elements are 1; wide ones of Code 39,
    /// ITF and Codabar are [`LinearOptions::wide`].
    pub widths: Vec<f32>,
    /// Indices into `widths` of the bars printed longer (EAN and UPC guard
    /// bars, and UPC-A's first and last digits'), for renderers that draw
    /// the human-readable digits between them.
    pub guards: Vec<u16>,
    /// The quiet zones the standard asks for, left and right, in modules.
    pub quiet: [u8; 2],
}

impl Linear {
    /// The symbol's width in modules, quiet zones excluded.
    pub fn modules(&self) -> f32 {
        self.widths.iter().sum()
    }
}

/// How to encode.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LinearOptions {
    /// Wide-to-narrow ratio for Code 39, ITF and Codabar, 2 to 3.
    pub wide: f32,
    /// Code 39: append the modulo-43 check character. ITF: append the
    /// GS1 modulo-10 check digit (ITF-14 from 13 digits).
    pub check: bool,
    /// Code 39: write any ASCII text with the Full ASCII pairs.
    pub full_ascii: bool,
    /// Code 128: begin with FNC1 (GS1-128); a GS (29) in the text is
    /// written as FNC1, the separator after variable-length fields.
    pub gs1: bool,
}

impl Default for LinearOptions {
    fn default() -> Self {
        LinearOptions {
            wide: 3.0,
            check: false,
            full_ascii: false,
            gs1: false,
        }
    }
}

/// Encodes `text` as `format`. EAN and UPC take their digits with or
/// without the check digit (a check digit given must be right); UPC-E
/// takes 6 digits (number system 0), 7, 8, or the UPC-A it compresses.
/// Code 128 takes bytes (ISO-8859-1 above 127). Codabar takes the data, or
/// the data framed by start and stop letters (`A1234B`).
pub fn encode_linear(
    format: Format,
    text: &[u8],
    options: &LinearOptions,
) -> Result<Linear, EncodeError> {
    let wide = options.wide.clamp(2.0, 3.0);
    let mut out = Linear {
        format,
        text: String::new(),
        widths: Vec::with_capacity(64),
        guards: Vec::new(),
        quiet: [10, 10],
    };
    match format {
        Format::Ean13 | Format::Ean8 | Format::UpcA | Format::UpcE => {
            upcean_symbol(format, text, &mut out)?
        }
        Format::Code128 => code128_symbol(text, options.gs1, &mut out)?,
        Format::Code39 => code39_symbol(text, options, wide, &mut out)?,
        Format::Itf => itf_symbol(text, options.check, wide, &mut out)?,
        Format::Codabar => codabar_symbol(text, wide, &mut out)?,
        Format::QrCode => return Err(EncodeError::Invalid),
    }
    Ok(out)
}

/// Appends widths given as whole modules.
#[inline(never)]
fn push(out: &mut Vec<f32>, p: &[u8]) {
    out.extend(p.iter().map(|&x| x as f32));
}

/// Appends `len` elements, wide where `mask`'s bits (first element
/// highest) are set.
#[inline(never)]
fn binary(mask: u16, len: usize, wide: f32, out: &mut Vec<f32>) {
    for k in (0..len).rev() {
        out.push(if mask >> k & 1 == 1 { wide } else { 1.0 });
    }
}

/// Bytes as text, ISO-8859-1.
#[inline(never)]
fn latin1(b: &[u8]) -> String {
    b.iter().map(|&x| x as char).collect()
}

// ---------------------------------------------------------------------------
// EAN and UPC

/// Digits (0-9) of the text, at most 13.
#[inline(never)]
fn read_digits(b: &[u8], d: &mut [u8; 13]) -> Result<usize, EncodeError> {
    if b.len() > 13 {
        return Err(EncodeError::Invalid);
    }
    for (x, &c) in d.iter_mut().zip(b) {
        if !c.is_ascii_digit() {
            return Err(EncodeError::Invalid);
        }
        *x = c - b'0';
    }
    Ok(b.len())
}

fn upcean_symbol(format: Format, text: &[u8], out: &mut Linear) -> Result<(), EncodeError> {
    let mut d = [0u8; 13];
    let len = read_digits(text, &mut d)?;
    // UPC-E: the number system and six digits (and a check digit given),
    // or a UPC-A to compress.
    if format == Format::UpcE {
        let given = match len {
            6 => {
                d.copy_within(0..6, 1);
                d[0] = 0;
                None
            }
            7 => None,
            8 => Some(d[7]),
            11 | 12 => {
                if len == 12 && upcean::check_digit(&d[..11]) != d[11] {
                    return Err(EncodeError::Invalid);
                }
                let mut a = [0u8; 11];
                a.copy_from_slice(&d[..11]);
                d[..7].copy_from_slice(&compress_upca(&a).ok_or(EncodeError::Invalid)?);
                None
            }
            _ => return Err(EncodeError::Invalid),
        };
        let system = d[0];
        let check = upcean::check_digit(&upcean::upce_to_upca(system, &d[1..7]));
        if system > 1 || given.is_some_and(|c| c != check) {
            return Err(EncodeError::Invalid);
        }
        let mut parity = upcean::UPCE_PARITY[check as usize];
        if system == 1 {
            parity = !parity & 0x3f;
        }
        push(&mut out.widths, &[1, 1, 1]);
        for k in 0..6 {
            let g = parity >> (5 - k) & 1;
            push(
                &mut out.widths,
                &upcean::LG[d[k + 1] as usize + 10 * g as usize],
            );
        }
        // The end guard: space, bar, space, bar, space, bar.
        push(&mut out.widths, &[1, 1, 1, 1, 1, 1]);
        d[7] = check;
        out.text = digits_text(&d[..8]);
        out.guards.extend_from_slice(&[0, 2, 28, 30, 32]);
        out.quiet = [9, 7];
        return Ok(());
    }
    // EAN-13, UPC-A (an EAN-13 with a leading 0) and EAN-8.
    let (n, first) = match format {
        Format::Ean13 => (12, 0),
        Format::UpcA => (11, 1),
        _ => (7, 0),
    };
    if len != n && len != n + 1 {
        return Err(EncodeError::Invalid);
    }
    let mut all = [0u8; 13];
    all[first..first + n].copy_from_slice(&d[..n]);
    let total = first + n + 1;
    let check = upcean::check_digit(&all[..total - 1]);
    if len == n + 1 && d[n] != check {
        return Err(EncodeError::Invalid);
    }
    all[total - 1] = check;
    // EAN-13's first digit is in the parity of the next six.
    let (left, parity) = if total == 13 {
        (&all[1..7], upcean::FIRST_DIGIT[all[0] as usize])
    } else {
        (&all[..4], 0)
    };
    let half = left.len();
    push(&mut out.widths, &[1, 1, 1]);
    for (k, &x) in left.iter().enumerate() {
        let g = parity >> (half - 1 - k) & 1;
        push(&mut out.widths, &upcean::LG[x as usize + 10 * g as usize]);
    }
    push(&mut out.widths, &[1, 1, 1, 1, 1]);
    for &x in &all[total - half..total] {
        push(&mut out.widths, &upcean::LG[x as usize]);
    }
    push(&mut out.widths, &[1, 1, 1]);
    out.text = digits_text(&all[first..total]);
    let (guards, quiet): (&[u16], _) = match format {
        Format::Ean13 => (&[0, 2, 28, 30, 56, 58], [11, 7]),
        // UPC-A draws its first and last digits' bars long too.
        Format::UpcA => (&[0, 2, 4, 6, 28, 30, 52, 54, 56, 58], [9, 9]),
        _ => (&[0, 2, 20, 22, 40, 42], [7, 7]),
    };
    out.guards.extend_from_slice(guards);
    out.quiet = quiet;
    Ok(())
}

#[inline(never)]
fn digits_text(d: &[u8]) -> String {
    d.iter().map(|&x| (b'0' + x) as char).collect()
}

/// The UPC-E form (number system and six digits) of an 11-digit UPC-A,
/// if it has one: each of the four zero-suppression rules is tried and
/// kept when it expands back to the same UPC-A.
fn compress_upca(a: &[u8; 11]) -> Option<[u8; 7]> {
    let (m, p) = (&a[1..6], &a[6..11]);
    let candidates = [
        [m[0], m[1], p[2], p[3], p[4], m[2]],
        [m[0], m[1], m[2], p[3], p[4], 3],
        [m[0], m[1], m[2], m[3], p[4], 4],
        [m[0], m[1], m[2], m[3], m[4], p[4]],
    ];
    for e in candidates {
        if upcean::upce_to_upca(a[0], &e) == *a {
            let mut out = [a[0]; 7];
            out[1..].copy_from_slice(&e);
            return Some(out);
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Code 128

/// FNC1 in the text being planned (GS1 mode's separators).
const FNC1: u16 = 256;
/// Sets: A (controls, uppercase), B (printable ASCII), C (digit pairs).
const SET_A: usize = 0;
const SET_B: usize = 1;
const SET_C: usize = 2;

/// Whether set A or B holds a character, after FNC4 for bytes above 127.
fn holds(set: usize, c: u16) -> bool {
    c == FNC1 || (set == SET_A && c & 0x7f < 96) || (set == SET_B && c & 0x7f >= 32)
}

fn code128_symbol(text: &[u8], gs1: bool, out: &mut Linear) -> Result<(), EncodeError> {
    let n = text.len();
    if n == 0 {
        return Err(EncodeError::Invalid);
    }
    let ch = |i: usize| -> u16 {
        if gs1 && text[i] == 29 {
            FNC1
        } else {
            text[i] as u16
        }
    };
    let pair = |i: usize| i + 1 < n && text[i].is_ascii_digit() && text[i + 1].is_ascii_digit();
    // cost[3 i + s]: fewest symbol characters for the text from `i` on, in
    // set `s`. how[3 i + s]: 0 one character in `s` (two digits in C), 1
    // a shift for one character, 2 + t a latch to set t.
    const INF: u32 = u32::MAX / 4;
    let mut cost = alloc::vec![0u32; 3 * (n + 1)];
    let mut how = alloc::vec![0u8; 3 * n];
    for i in (0..n).rev() {
        let c = ch(i);
        let ext = (c != FNC1 && c >= 128) as u32;
        let at = 3 * i;
        for s in 0..3 {
            let (k, h) = if s == SET_C {
                if c == FNC1 {
                    (1 + cost[at + 3 + s], 0)
                } else if pair(i) {
                    (1 + cost[at + 6 + s], 0)
                } else {
                    (INF, 0)
                }
            } else if holds(s, c) {
                (1 + ext + cost[at + 3 + s], 0)
            } else if ext == 0 {
                // The other of A and B holds every character this one
                // does not: shift for it.
                (2 + cost[at + 3 + s], 1)
            } else {
                (INF, 0)
            };
            cost[at + s] = k;
            how[at + s] = h;
        }
        // Latches, onto the in-set costs just found.
        let base = [cost[at], cost[at + 1], cost[at + 2]];
        for s in 0..3 {
            for (t, &b) in base.iter().enumerate() {
                if t != s && 1 + b < cost[at + s] {
                    cost[at + s] = 1 + b;
                    how[at + s] = 2 + t as u8;
                }
            }
        }
    }
    // Start in the cheapest set, B first on a tie (the usual choice).
    let mut set = SET_B;
    for s in [SET_C, SET_A] {
        if cost[s] < cost[set] {
            set = s;
        }
    }
    let mut values: Vec<u8> = Vec::with_capacity(n + 4);
    values.push(code128::START_A + set as u8);
    if gs1 {
        values.push(102);
    }
    let mut i = 0;
    while i < n {
        let c = ch(i);
        let h = how[3 * i + set];
        if h >= 2 {
            let t = (h - 2) as usize;
            // Code C is 99 from A and B; code A 101 and code B 100 from
            // the others.
            values.push([101, 100, 99][t]);
            set = t;
            continue;
        }
        if c == FNC1 {
            values.push(102);
        } else if set == SET_C {
            values.push((text[i] - b'0') * 10 + (text[i + 1] - b'0'));
            i += 1;
        } else {
            if h == 1 {
                values.push(98);
            } else if c >= 128 {
                // FNC4: 101 in set A, 100 in set B.
                values.push(101 - set as u8);
            }
            let low = (c & 0x7f) as u8;
            values.push(if low < 32 { low + 64 } else { low - 32 });
        }
        i += 1;
    }
    let mut check = values[0] as u32;
    for (k, &v) in values.iter().enumerate().skip(1) {
        check += v as u32 * k as u32;
    }
    values.push((check % 103) as u8);
    values.push(code128::STOP);
    for &v in &values {
        push(&mut out.widths, &code128::PATTERNS[v as usize]);
    }
    out.widths.push(2.0);
    out.text = latin1(text);
    Ok(())
}

// ---------------------------------------------------------------------------
// Code 39, ITF, Codabar

/// Code 39 Full ASCII: each ASCII character's one or two characters (the
/// second 0 when there is one).
const FULL_ASCII: [[u8; 2]; 128] = {
    let mut t = [[0u8; 2]; 128];
    let mut c = 0;
    while c < 128 {
        let b = c as u8;
        t[c] = match b {
            b'0'..=b'9' | b'A'..=b'Z' | b' ' | b'-' | b'.' => [b, 0],
            0 => [b'%', b'U'],
            1..=26 => [b'$', b'A' + b - 1],
            27..=31 => [b'%', b'A' + b - 27],
            b'!'..=b',' | b'/' => [b'/', b'A' + b - b'!'],
            b':' => [b'/', b'Z'],
            b';'..=b'?' => [b'%', b'F' + b - b';'],
            b'@' => [b'%', b'V'],
            b'['..=b'_' => [b'%', b'K' + b - b'['],
            b'`' => [b'%', b'W'],
            b'a'..=b'z' => [b'+', b - 32],
            _ => [b'%', b'P' + b - b'{'],
        };
        c += 1;
    }
    t
};

/// A character's index in an alphabet.
#[inline(never)]
fn index_in(alphabet: &[u8], c: u8) -> Result<usize, EncodeError> {
    alphabet
        .iter()
        .position(|&a| a == c)
        .ok_or(EncodeError::Invalid)
}

fn code39_symbol(
    text: &[u8],
    options: &LinearOptions,
    wide: f32,
    out: &mut Linear,
) -> Result<(), EncodeError> {
    let alphabet = &code39::ALPHABET[..43];
    let mut data = Vec::with_capacity(text.len() * 2 + 1);
    for &c in text {
        if options.full_ascii {
            let p = FULL_ASCII.get(c as usize).ok_or(EncodeError::Invalid)?;
            data.extend(p.iter().filter(|&&x| x != 0));
        } else {
            data.push(c);
        }
    }
    if data.is_empty() {
        return Err(EncodeError::Invalid);
    }
    let mut sum = 0;
    for c in data.iter_mut() {
        let i = index_in(alphabet, *c)?;
        sum += i;
        *c = i as u8;
    }
    out.text = latin1(text);
    if options.check {
        data.push((sum % 43) as u8);
        out.text.push(alphabet[sum % 43] as char);
    }
    binary(code39::PATTERNS[43], 9, wide, &mut out.widths);
    for &i in &data {
        out.widths.push(1.0);
        binary(code39::PATTERNS[i as usize], 9, wide, &mut out.widths);
    }
    out.widths.push(1.0);
    binary(code39::PATTERNS[43], 9, wide, &mut out.widths);
    Ok(())
}

fn itf_symbol(text: &[u8], check: bool, wide: f32, out: &mut Linear) -> Result<(), EncodeError> {
    if text.is_empty() || !text.iter().all(u8::is_ascii_digit) {
        return Err(EncodeError::Invalid);
    }
    let mut d: Vec<u8> = text.iter().map(|c| c - b'0').collect();
    if check {
        d.push(upcean::check_digit(&d));
    }
    if d.len() % 2 != 0 {
        return Err(EncodeError::Invalid);
    }
    push(&mut out.widths, &[1, 1, 1, 1]);
    for p in d.chunks_exact(2) {
        // Bars from the first digit, spaces from the second, interleaved.
        let (a, b) = (itf::PATTERNS[p[0] as usize], itf::PATTERNS[p[1] as usize]);
        let mut mix = 0;
        for k in (0..5).rev() {
            mix = mix << 2 | (a >> k & 1) << 1 | (b >> k & 1);
        }
        binary(mix, 10, wide, &mut out.widths);
    }
    binary(0b100, 3, wide, &mut out.widths);
    out.text = digits_text(&d);
    Ok(())
}

fn codabar_symbol(text: &[u8], wide: f32, out: &mut Linear) -> Result<(), EncodeError> {
    let stop = |c: &u8| b"ABCD".contains(c);
    let framed = text.len() >= 2 && stop(&text[0]) && stop(&text[text.len() - 1]);
    let (start, inner, end) = if framed {
        (text[0], &text[1..text.len() - 1], text[text.len() - 1])
    } else {
        (b'A', text, b'A')
    };
    if inner.is_empty() || inner.iter().any(stop) {
        return Err(EncodeError::Invalid);
    }
    let all = core::iter::once(&start)
        .chain(inner)
        .chain(core::iter::once(&end));
    for (k, &c) in all.enumerate() {
        let i = index_in(codabar::ALPHABET, c)?;
        if k > 0 {
            out.widths.push(1.0);
        }
        binary(codabar::PATTERNS[i], 7, wide, &mut out.widths);
    }
    out.text = latin1(inner);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn enc(f: Format, t: &str) -> Linear {
        encode_linear(f, t.as_bytes(), &LinearOptions::default()).unwrap()
    }

    #[test]
    fn module_counts() {
        assert_eq!(enc(Format::Ean13, "400638133393").modules(), 95.0);
        assert_eq!(enc(Format::Ean13, "4006381333931").text, "4006381333931");
        assert!(encode_linear(Format::Ean13, b"4006381333932", &LinearOptions::default()).is_err());
        assert_eq!(enc(Format::UpcA, "03600029145").text, "036000291452");
        assert_eq!(enc(Format::UpcA, "03600029145").modules(), 95.0);
        assert_eq!(enc(Format::Ean8, "9638507").modules(), 67.0);
        assert_eq!(enc(Format::Ean8, "9638507").text, "96385074");
        assert_eq!(enc(Format::UpcE, "0425261").modules(), 51.0);
        assert_eq!(enc(Format::UpcE, "425261").text, "04252614");
        // UPC-A 042100005264 compresses to UPC-E 04252614.
        assert_eq!(enc(Format::UpcE, "042100005264").text, "04252614");
        assert!(encode_linear(Format::UpcE, b"012345678905", &LinearOptions::default()).is_err());
        for f in [Format::Ean13, Format::UpcA, Format::Ean8, Format::UpcE] {
            let text = match f {
                Format::Ean13 => "123456789012",
                Format::UpcA => "12345678901",
                Format::Ean8 => "1234567",
                _ => "123456",
            };
            let l = enc(f, text);
            assert!(l.widths.len() % 2 == 1);
            for &g in &l.guards {
                assert!(g % 2 == 0, "{f:?} guard {g} is a bar");
            }
        }
    }

    fn code128_values(t: &[u8], gs1: bool) -> usize {
        let l = encode_linear(
            Format::Code128,
            t,
            &LinearOptions {
                gs1,
                ..Default::default()
            },
        )
        .unwrap();
        // 11 modules a symbol character, 13 for the stop.
        ((l.modules() - 13.0) / 11.0) as usize
    }

    #[test]
    fn code128_minimal() {
        // Start C + 6 pairs + check.
        assert_eq!(code128_values(b"123456789012", false), 8);
        // Odd digits: start B + "1" + code C + 6 pairs + check would be 10;
        // start C + 6 pairs + code B + "3" + check is 10 too.
        assert_eq!(code128_values(b"1234567890123", false), 10);
        // Text with a short digit run stays in B.
        assert_eq!(code128_values(b"AB12CD", false), 8);
        // A control character in text: a shift beats two latches.
        assert_eq!(code128_values(b"ab\ncd", false), 1 + 2 + 2 + 2 + 1);
        // GS1: FNC1, then (01) and 14 digits all in C.
        assert_eq!(code128_values(b"0109501101020917", true), 1 + 1 + 8 + 1);
        // Brute-force check of minimality on short random strings.
        let alphabet = b"0123aZ\x01\x7f\xe9";
        let mut rng = 99u32;
        for _ in 0..300 {
            rng = rng.wrapping_mul(1_103_515_245).wrapping_add(12345);
            let len = 1 + (rng >> 16) as usize % 7;
            let mut s = Vec::new();
            for _ in 0..len {
                rng = rng.wrapping_mul(1_103_515_245).wrapping_add(12345);
                s.push(alphabet[(rng >> 16) as usize % alphabet.len()]);
            }
            let chars: Vec<u16> = s.iter().map(|&b| b as u16).collect();
            let want = (0..3).map(|st| 1 + brute128(&chars, st)).min().unwrap() + 1;
            assert_eq!(code128_values(&s, false), want as usize, "{s:?}");
        }
    }

    /// Fewest symbol characters for `c` in set `s` (0 A, 1 B, 2 C),
    /// latching at most once before each character.
    fn brute128(c: &[u16], s: usize) -> u32 {
        if c.is_empty() {
            return 0;
        }
        let mut best = brute_in(c, s);
        for t in 0..3 {
            if t != s {
                best = best.min(1 + brute_in(c, t));
            }
        }
        best
    }

    /// The next character in set `s` itself (or a shift).
    fn brute_in(c: &[u16], s: usize) -> u32 {
        let d = |i: usize| i < c.len() && c[i] < 128 && (c[i] as u8).is_ascii_digit();
        let mut best = u32::MAX / 4;
        if s == 2 {
            if d(0) && d(1) {
                best = 1 + brute128(&c[2..], s);
            }
        } else {
            let ext = (c[0] >= 128) as u32;
            if holds(s, c[0]) {
                best = best.min(1 + ext + brute128(&c[1..], s));
            } else if ext == 0 {
                best = best.min(2 + brute128(&c[1..], s));
            }
        }
        best
    }

    #[test]
    fn code39_itf_codabar() {
        let o = LinearOptions {
            check: true,
            ..Default::default()
        };
        // "CODE39" check character: W (sum 12+24+13+14+3+9 = 75, 75 % 43 = 32).
        let l = encode_linear(Format::Code39, b"CODE39", &o).unwrap();
        assert_eq!(l.text, "CODE39W");
        let fa = LinearOptions {
            full_ascii: true,
            ..Default::default()
        };
        let l = encode_linear(Format::Code39, b"ab", &fa).unwrap();
        assert_eq!(l.text, "ab");
        assert_eq!(l.widths.len(), 10 * 6 - 1);
        assert!(encode_linear(Format::Code39, b"ab", &LinearOptions::default()).is_err());
        assert_eq!(enc(Format::Itf, "1234").widths.len(), 4 + 20 + 3);
        assert!(encode_linear(Format::Itf, b"123", &LinearOptions::default()).is_err());
        let l = encode_linear(Format::Itf, b"1234567890123", &o).unwrap();
        assert_eq!(l.text, "12345678901231");
        assert_eq!(enc(Format::Codabar, "A40156B").text, "40156");
        assert_eq!(enc(Format::Codabar, "40156").widths.len(), 7 * 8 - 1);
    }
}
