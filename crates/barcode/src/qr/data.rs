//! The data bit stream (ISO/IEC 18004, 7.4): mode indicators, character
//! counts and the segments they announce, into bytes with the character
//! set each run of bytes is in.
//!
//! Text is not decoded here beyond what is cheap and exact (UTF-8,
//! ISO-8859-1, ASCII): a Kanji segment, or an ECI that names another
//! character set, is kept as its bytes with the set's WHATWG label, which
//! a browser's `TextDecoder` turns into text. No conversion tables in the
//! module.

use alloc::vec::Vec;

/// A character set, by the WHATWG encoding label `TextDecoder` takes
/// (`latin1` is ISO-8859-1 proper, which the decoder writes out itself).
pub type Charset = &'static str;

pub const LATIN1: Charset = "latin1";
pub const UTF8: Charset = "utf-8";
pub const SHIFT_JIS: Charset = "shift_jis";

/// A decoded symbol's content.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Payload {
    pub bytes: Vec<u8>,
    /// `(charset, start, end)` over `bytes`, in order, covering them all.
    pub chunks: Vec<(Charset, usize, usize)>,
    /// FNC1 in the first position (GS1): `%` in alphanumeric segments reads
    /// as GS (29).
    pub gs1: bool,
    /// Structured append: this symbol's index, the count of symbols, and
    /// the parity byte of the whole message.
    pub sequence: Option<(u8, u8, u8)>,
}

pub struct Bits<'a> {
    data: &'a [u8],
    pos: usize,
    /// Bits available (Micro QR M1 and M3 end on a half codeword).
    len: usize,
}

impl<'a> Bits<'a> {
    pub fn new(data: &'a [u8], len: usize) -> Bits<'a> {
        Bits {
            data,
            pos: 0,
            len: len.min(data.len() * 8),
        }
    }

    pub fn left(&self) -> usize {
        self.len - self.pos
    }

    pub fn read(&mut self, n: usize) -> Option<u32> {
        if n > self.left() || n > 24 {
            return None;
        }
        let mut v = 0u32;
        for _ in 0..n {
            let byte = self.data[self.pos >> 3];
            v = (v << 1) | ((byte >> (7 - (self.pos & 7))) & 1) as u32;
            self.pos += 1;
        }
        Some(v)
    }
}

pub const ALNUM: &[u8; 45] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ $%*+-./:";

/// Mode of a segment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Numeric,
    Alnum,
    Byte,
    Kanji,
}

/// How a symbol type spells its modes and counts.
pub struct Dialect {
    /// Bits of a mode indicator (QR 4; Micro QR M1-M4: 0 to 3).
    pub mode_bits: usize,
    /// Character count bits for numeric, alphanumeric, byte, Kanji.
    pub count_bits: [usize; 4],
    /// QR only: ECI, FNC1 and structured append exist.
    pub full: bool,
}

impl Dialect {
    pub fn qr(version: usize) -> Dialect {
        let g = if version <= 9 {
            0
        } else if version <= 26 {
            1
        } else {
            2
        };
        Dialect {
            mode_bits: 4,
            count_bits: [
                [10, 12, 14][g],
                [9, 11, 13][g],
                [8, 16, 16][g],
                [8, 10, 12][g],
            ],
            full: true,
        }
    }
}

/// Which charset a byte segment with no ECI is in: UTF-8 if it is valid
/// UTF-8 (what nearly every encoder writes, whatever the standard's
/// default), Shift JIS if it is valid Shift JIS with a double-byte
/// character or two half-width katakana in a row (Japanese phones' QR
/// codes), else ISO-8859-1, the standard's default.
fn guess(bytes: &[u8]) -> Charset {
    if bytes.is_ascii() || core::str::from_utf8(bytes).is_ok() {
        return UTF8;
    }
    let mut i = 0;
    let mut doubles = 0;
    let mut kana_run = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if (0xa1..=0xdf).contains(&b) {
            kana_run += 1;
            if kana_run >= 2 {
                doubles += 1;
            }
            i += 1;
            continue;
        }
        kana_run = 0;
        if b < 0x80 {
            i += 1;
            continue;
        }
        let lead = (0x81..=0x9f).contains(&b) || (0xe0..=0xef).contains(&b);
        let trail = bytes
            .get(i + 1)
            .is_some_and(|&t| (0x40..=0xfc).contains(&t) && t != 0x7f);
        if !lead || !trail {
            return LATIN1;
        }
        doubles += 1;
        i += 2;
    }
    if doubles > 0 { SHIFT_JIS } else { LATIN1 }
}

/// The charset an ECI designator names, by WHATWG label.
fn eci_charset(eci: u32) -> Option<Charset> {
    Some(match eci {
        0..=3 | 27 | 170 | 899 => LATIN1,
        4 => "iso-8859-2",
        5 => "iso-8859-3",
        6 => "iso-8859-4",
        7 => "iso-8859-5",
        8 => "iso-8859-6",
        9 => "iso-8859-7",
        10 => "iso-8859-8",
        11 => "iso-8859-9",
        12 => "iso-8859-10",
        13 => "iso-8859-11",
        15 => "iso-8859-13",
        16 => "iso-8859-14",
        17 => "iso-8859-15",
        18 => "iso-8859-16",
        20 => SHIFT_JIS,
        21 => "windows-1250",
        22 => "windows-1251",
        23 => "windows-1252",
        24 => "windows-1256",
        25 => "utf-16be",
        26 => UTF8,
        28 => "big5",
        29 => "gb18030",
        30 => "euc-kr",
        _ => return None,
    })
}

/// Parses the data codewords. `None` for a malformed stream (an unknown
/// mode, a count past the end, digits out of range).
pub fn parse(data: &[u8], bit_len: usize, d: &Dialect) -> Option<Payload> {
    let mut bits = Bits::new(data, bit_len);
    let mut out = Payload::default();
    let mut eci: Option<Charset> = None;
    // Byte segments with no ECI are collected and their charset guessed
    // once, over all of them (a UTF-8 character can span two segments).
    let mut pending: Option<(usize, usize)> = None;
    let mut fnc1 = false;
    let mut first = true;
    loop {
        let mode = if d.mode_bits == 0 {
            0
        } else {
            match bits.read(d.mode_bits) {
                Some(m) => m,
                None => break,
            }
        };
        // QR's terminator is a zero mode (possibly cut short at the end of
        // the symbol); Micro QR's (3 to 9 zero bits) reads as a numeric
        // segment of no digits, below.
        if d.full && mode == 0 {
            break;
        }
        let m = if d.full {
            match mode {
                1 => Mode::Numeric,
                2 => Mode::Alnum,
                4 => Mode::Byte,
                8 => Mode::Kanji,
                7 => {
                    // ECI: 1, 2 or 3 bytes by the leading bits.
                    let a = bits.read(8)?;
                    let v = if a & 0x80 == 0 {
                        a
                    } else if a & 0xc0 == 0x80 {
                        ((a & 0x3f) << 8) | bits.read(8)?
                    } else if a & 0xe0 == 0xc0 {
                        ((a & 0x1f) << 16) | bits.read(16)?
                    } else {
                        return None;
                    };
                    flush(&mut out, &mut pending);
                    eci = Some(eci_charset(v).unwrap_or(LATIN1));
                    first = false;
                    continue;
                }
                3 => {
                    let idx = bits.read(4)? as u8;
                    let total = bits.read(4)? as u8 + 1;
                    let parity = bits.read(8)? as u8;
                    out.sequence = Some((idx, total, parity));
                    continue;
                }
                5 => {
                    if first {
                        out.gs1 = true;
                    }
                    fnc1 = true;
                    first = false;
                    continue;
                }
                9 => {
                    bits.read(8)?; // application indicator
                    fnc1 = true;
                    first = false;
                    continue;
                }
                _ => return None,
            }
        } else {
            match mode {
                0 => Mode::Numeric,
                1 => Mode::Alnum,
                2 => Mode::Byte,
                3 => Mode::Kanji,
                _ => return None,
            }
        };
        let cb = d.count_bits[m as usize];
        if cb == 0 {
            return None;
        }
        let count = match bits.read(cb) {
            Some(c) => c as usize,
            None if !d.full => break,
            None => return None,
        };
        if !d.full && m == Mode::Numeric && count == 0 {
            // Micro QR: zero bits where a mode would be are the terminator.
            break;
        }
        first = false;
        let start = out.bytes.len();
        match m {
            Mode::Numeric => {
                let mut left = count;
                while left > 0 {
                    let (n, b) = match left {
                        1 => (1, 4),
                        2 => (2, 7),
                        _ => (3, 10),
                    };
                    let v = bits.read(b)?;
                    let limit = [10, 100, 1000][n - 1];
                    if v >= limit {
                        return None;
                    }
                    let mut digits = [0u8; 3];
                    let mut x = v;
                    for k in (0..n).rev() {
                        digits[k] = b'0' + (x % 10) as u8;
                        x /= 10;
                    }
                    out.bytes.extend_from_slice(&digits[..n]);
                    left -= n;
                }
            }
            Mode::Alnum => {
                let mut left = count;
                while left > 0 {
                    if left >= 2 {
                        let v = bits.read(11)? as usize;
                        if v >= 45 * 45 {
                            return None;
                        }
                        out.bytes.push(ALNUM[v / 45]);
                        out.bytes.push(ALNUM[v % 45]);
                        left -= 2;
                    } else {
                        let v = bits.read(6)? as usize;
                        if v >= 45 {
                            return None;
                        }
                        out.bytes.push(ALNUM[v]);
                        left -= 1;
                    }
                }
                if fnc1 {
                    // "%%" is a percent sign, a lone "%" is GS.
                    let mut w = start;
                    let mut r = start;
                    let end = out.bytes.len();
                    while r < end {
                        let b = out.bytes[r];
                        if b == b'%' {
                            if r + 1 < end && out.bytes[r + 1] == b'%' {
                                out.bytes[w] = b'%';
                                r += 2;
                            } else {
                                out.bytes[w] = 29;
                                r += 1;
                            }
                        } else {
                            out.bytes[w] = b;
                            r += 1;
                        }
                        w += 1;
                    }
                    out.bytes.truncate(w);
                }
            }
            Mode::Byte => {
                if bits.left() < count * 8 {
                    return None;
                }
                for _ in 0..count {
                    out.bytes.push(bits.read(8)? as u8);
                }
            }
            Mode::Kanji => {
                for _ in 0..count {
                    let v = bits.read(13)?;
                    let w = (v / 0xc0) << 8 | (v % 0xc0);
                    let sjis = if w + 0x8140 <= 0x9ffc {
                        w + 0x8140
                    } else {
                        w + 0xc140
                    };
                    out.bytes.push((sjis >> 8) as u8);
                    out.bytes.push(sjis as u8);
                }
            }
        }
        let end = out.bytes.len();
        // Digits and alphanumerics are ASCII in any charset.
        let cs = match (m, eci) {
            (Mode::Kanji, _) => SHIFT_JIS,
            (Mode::Byte, Some(cs)) => cs,
            (Mode::Byte, None) => {
                pending = match pending {
                    Some((a, b)) if b == start => Some((a, end)),
                    _ => {
                        flush(&mut out, &mut pending);
                        Some((start, end))
                    }
                };
                continue;
            }
            _ => LATIN1,
        };
        flush(&mut out, &mut pending);
        out.chunks.push((cs, start, end));
    }
    flush(&mut out, &mut pending);
    // Join neighbours in the same charset.
    let mut joined: Vec<(Charset, usize, usize)> = Vec::with_capacity(out.chunks.len());
    for &(cs, a, b) in &out.chunks {
        if a == b {
            continue;
        }
        match joined.last_mut() {
            Some(last) if last.0 == cs && last.2 == a => last.2 = b,
            _ => joined.push((cs, a, b)),
        }
    }
    out.chunks = joined;
    Some(out)
}

/// Closes the run of byte segments whose charset is guessed.
fn flush(out: &mut Payload, pending: &mut Option<(usize, usize)>) {
    if let Some((start, end)) = pending.take() {
        out.chunks.push((guess(&out.bytes[start..end]), start, end));
    }
}

/// The text of a payload where the module can write it itself: UTF-8 and
/// ISO-8859-1 exactly; other charsets as ISO-8859-1 (the JavaScript side
/// decodes those chunks with `TextDecoder`).
pub fn text(p: &Payload) -> alloc::string::String {
    let mut s = alloc::string::String::new();
    for &(cs, a, b) in &p.chunks {
        let bytes = &p.bytes[a..b];
        if cs == UTF8 {
            s.push_str(&alloc::string::String::from_utf8_lossy(bytes));
        } else {
            s.extend(bytes.iter().map(|&c| c as char));
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bits(spec: &[(u32, usize)]) -> (Vec<u8>, usize) {
        let mut out = Vec::new();
        let mut n = 0;
        for &(v, len) in spec {
            for i in (0..len).rev() {
                if n % 8 == 0 {
                    out.push(0);
                }
                if (v >> i) & 1 == 1 {
                    *out.last_mut().unwrap() |= 0x80 >> (n % 8);
                }
                n += 1;
            }
        }
        (out, n)
    }

    #[test]
    fn numeric_example() {
        // ISO/IEC 18004 7.4.3: "01234567", version 1.
        let (d, n) = bits(&[(1, 4), (8, 10), (12, 10), (345, 10), (67, 7), (0, 4)]);
        let p = parse(&d, n, &Dialect::qr(1)).unwrap();
        assert_eq!(p.bytes, b"01234567");
    }

    #[test]
    fn alnum_byte_kanji_eci() {
        // "AC-42" alphanumeric, then ECI 26 + "é" in UTF-8, then Kanji 点 (0x935F).
        let (d, n) = bits(&[
            (2, 4),
            (5, 9),
            (10 * 45 + 12, 11),
            (41 * 45 + 4, 11),
            (2, 6),
            (7, 4),
            (26, 8),
            (4, 4),
            (2, 8),
            (0xc3, 8),
            (0xa9, 8),
            (8, 4),
            (1, 8),
            (0xd9f, 13),
            (0, 4),
        ]);
        let p = parse(&d, n, &Dialect::qr(1)).unwrap();
        assert_eq!(p.bytes, b"AC-42\xc3\xa9\x93\x5f");
        assert_eq!(p.chunks, [(LATIN1, 0, 5), (UTF8, 5, 7), (SHIFT_JIS, 7, 9)]);
        assert_eq!(
            text(&p).chars().take(6).collect::<alloc::string::String>(),
            "AC-42é"
        );
    }

    #[test]
    fn structured_append_and_gs1() {
        let (d, n) = bits(&[
            (3, 4),
            (1, 4),
            (2, 4),
            (0x5a, 8),
            (5, 4),
            (2, 4),
            (3, 9),
            (45 + 38, 11), // "1" then "%"
            (1, 6),
            (0, 4),
        ]);
        let p = parse(&d, n, &Dialect::qr(1)).unwrap();
        assert_eq!(p.sequence, Some((1, 3, 0x5a)));
        assert!(p.gs1);
        assert_eq!(p.bytes, [b'1', 29, b'1']);
    }

    #[test]
    fn guesses() {
        assert_eq!(guess(b"plain"), UTF8);
        assert_eq!(guess("日本".as_bytes()), UTF8);
        assert_eq!(guess(&[0x93, 0xfa, 0x96, 0x7b]), SHIFT_JIS);
        assert_eq!(guess(&[b'a', 0xe9, b' ']), LATIN1);
    }

    #[test]
    fn malformed() {
        let (d, n) = bits(&[(1, 4), (3, 10), (1000, 10)]);
        assert!(parse(&d, n, &Dialect::qr(1)).is_none());
        let (d, n) = bits(&[(6, 4)]);
        assert!(parse(&d, n, &Dialect::qr(1)).is_none());
    }
}
