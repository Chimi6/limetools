//! Rows of an Excel worksheet: typed cells that show what the grid shows.
//! The host adds the parts around them (the ZIP, styles, workbook) until
//! Sublime writes typed workbooks.
//!
//! Text stays text, so `007`, `1E5` and `=1+1` are not changed or run.
//! What Excel cannot hold as a value goes in as its text and is counted:
//! numbers of more than 15 digits, dates before March 1900.

use super::write::Format;
use crate::column::{Column, Table};
use crate::hash::Map;
use crate::number::{Digits, parse};
use crate::read::{Data, Kind};
use crate::{Error, Result};

/// Longest cell, in UTF-16 units.
pub const LONGEST: usize = 32_767;
/// Different number formats: Excel stops soon after 200.
const FORMATS: usize = 180;

pub struct SheetOut {
    names: Vec<Vec<u8>>,
    /// Style of each column's dates.
    dates: Vec<u32>,
    /// The first style a number format may have.
    first: u32,
    letters: Vec<String>,
    /// Number formats met, in the order of their styles.
    pub formats: Vec<String>,
    known: Map<String, u32>,
    /// Styles of plain numbers by decimals.
    plain: Vec<Option<u32>>,
    pub long_numbers: u64,
    pub early_dates: u64,
    pub offsets: u64,
    /// Row (from 1) and column of the first cell longer than Excel allows.
    pub too_long: Option<(usize, usize)>,
    digits: Digits,
}

fn letters(mut n: usize) -> String {
    let mut s = Vec::new();
    n += 1;
    while n > 0 {
        s.push(b'A' + ((n - 1) % 26) as u8);
        n = (n - 1) / 26;
    }
    s.iter().rev().map(|&b| b as char).collect()
}

fn number(mut n: usize, out: &mut Vec<u8>) {
    let mut b = [0u8; 20];
    let mut i = b.len();
    loop {
        i -= 1;
        b[i] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    out.extend_from_slice(&b[i..]);
}

/// `s` in an XML element, with what XML cannot hold as Excel's `_x0001_`.
fn xml(s: &[u8], out: &mut Vec<u8>) {
    let odd = |&b: &u8| b < 0x20 || matches!(b, b'&' | b'<' | b'>' | b'_') || b >= 0xed;
    if !s.iter().any(odd) {
        return match std::str::from_utf8(s) {
            Ok(_) => out.extend_from_slice(s),
            Err(_) => out.extend_from_slice(String::from_utf8_lossy(s).as_bytes()),
        };
    }
    let t = String::from_utf8_lossy(s);
    let mut b = [0u8; 4];
    for (i, c) in t.char_indices() {
        match c {
            '&' => out.extend_from_slice(b"&amp;"),
            '<' => out.extend_from_slice(b"&lt;"),
            '>' => out.extend_from_slice(b"&gt;"),
            '\t' | '\n' => out.push(c as u8),
            '\0'..='\x1f' | '\u{fffe}' | '\u{ffff}' => {
                out.extend_from_slice(format!("_x{:04X}_", c as u32).as_bytes());
            }
            // A text that looks like such an escape already.
            '_' if escape_like(&t.as_bytes()[i..]) => out.extend_from_slice(b"_x005F_"),
            _ => out.extend_from_slice(c.encode_utf8(&mut b).as_bytes()),
        }
    }
}

fn escape_like(s: &[u8]) -> bool {
    s.len() >= 7 && s[1] == b'x' && s[6] == b'_' && s[2..6].iter().all(u8::is_ascii_hexdigit)
}

impl SheetOut {
    /// `dates`: a style for each column, for its dates; number formats get
    /// the styles from `first` on.
    pub fn new(t: &Table, names: Vec<Vec<u8>>, dates: Vec<u32>, first: u32) -> Result<SheetOut> {
        if names.len() != t.cols.len() || dates.len() != t.cols.len() {
            return Err(Error::BadOptions);
        }
        Ok(SheetOut {
            letters: (0..names.len()).map(letters).collect(),
            names,
            dates,
            first,
            formats: Vec::new(),
            known: Map::default(),
            plain: vec![None; 32],
            long_numbers: 0,
            early_dates: 0,
            offsets: 0,
            too_long: None,
            digits: Digits::default(),
        })
    }

    fn open(&self, col: usize, row: usize, out: &mut Vec<u8>) {
        out.extend_from_slice(b"<c r=\"");
        out.extend_from_slice(self.letters[col].as_bytes());
        number(row, out);
        out.push(b'"');
    }

    fn text(&mut self, s: &[u8], col: usize, row: usize, style: &[u8], out: &mut Vec<u8>) {
        if s.len() > LONGEST && self.too_long.is_none() {
            let units: usize = String::from_utf8_lossy(s).encode_utf16().count();
            if units > LONGEST {
                self.too_long = Some((row, col));
            }
        }
        self.open(col, row, out);
        out.extend_from_slice(style);
        if crate::text::trim(s).len() != s.len() || s.contains(&b'\n') {
            out.extend_from_slice(b" t=\"inlineStr\"><is><t xml:space=\"preserve\">");
        } else {
            out.extend_from_slice(b" t=\"inlineStr\"><is><t>");
        }
        xml(s, out);
        out.extend_from_slice(b"</t></is></c>");
    }

    fn style(&mut self, format: String) -> u32 {
        if let Some(&s) = self.known.get(&format) {
            return s;
        }
        if self.formats.len() == FORMATS {
            return 0;
        }
        let s = self.first + self.formats.len() as u32;
        self.known.insert(format.clone(), s);
        self.formats.push(format);
        s
    }

    fn valued(&self, col: usize, row: usize, style: u32, out: &mut Vec<u8>) {
        self.open(col, row, out);
        if style > 0 {
            out.extend_from_slice(b" s=\"");
            number(style as usize, out);
            out.push(b'"');
        }
        out.extend_from_slice(b"><v>");
    }

    fn cell(&mut self, c: &Column, s: &[u8], id: usize, col: usize, row: usize, out: &mut Vec<u8>) {
        if let Some(v) = &c.values
            && !v.blank.get(id)
            && !v.problem.get(id)
        {
            match (&v.data, v.spec.kind) {
                (_, Kind::Number) => {
                    let mut d = std::mem::take(&mut self.digits);
                    let shape = parse(s, v.spec.mark, v.spec.group, false, &mut d);
                    let done = shape.is_some_and(|shape| {
                        let lead = d.digits.iter().take_while(|&&x| x == b'0').count();
                        let mut n = d.digits.len() - lead;
                        if d.frac == 0 {
                            n -= d.digits[lead..]
                                .iter()
                                .rev()
                                .take_while(|&&x| x == b'0')
                                .count();
                        }
                        if n > 15 {
                            self.long_numbers += 1;
                            return false;
                        }
                        let simple = shape.currency.is_none()
                            && !shape.percent
                            && !shape.grouped
                            && !shape.exponent
                            && s.first() != Some(&b'(');
                        let cached = self.plain.get(d.frac).copied().flatten();
                        let style = match cached.filter(|_| simple) {
                            Some(k) => k,
                            None => {
                                let k = self.style(format_of(s, &d, &shape));
                                if simple && let Some(p) = self.plain.get_mut(d.frac) {
                                    *p = Some(k);
                                }
                                k
                            }
                        };
                        self.valued(col, row, style, out);
                        d.plain(out);
                        out.extend_from_slice(b"</v></c>");
                        true
                    });
                    self.digits = d;
                    if done {
                        return;
                    }
                }
                (Data::Date(_) | Data::Time(_), _) => {
                    let ms = match &v.data {
                        Data::Date(v) => i64::from(v[id]) * 86_400_000,
                        Data::Time(v) => v[id],
                        _ => 0,
                    };
                    // Day 61 is 1 March 1900: before it Excel's days are off.
                    let day = ms.div_euclid(86_400_000) + 25_569;
                    if day >= 61 {
                        self.offsets += u64::from(v.spec.offset.is_some());
                        self.valued(col, row, self.dates[col], out);
                        let part = ms.rem_euclid(86_400_000);
                        if part == 0 {
                            number(day as usize, out);
                        } else {
                            let x = day as f64 + part as f64 / 86_400_000.0;
                            out.extend_from_slice(x.to_string().as_bytes());
                        }
                        out.extend_from_slice(b"</v></c>");
                        return;
                    }
                    self.early_dates += 1;
                }
                // "yes" and "Ja" would show as TRUE: only true and false are.
                (Data::Bool(b), _)
                    if s.eq_ignore_ascii_case(b"true") || s.eq_ignore_ascii_case(b"false") =>
                {
                    self.open(col, row, out);
                    out.extend_from_slice(if b[id] {
                        b" t=\"b\"><v>1</v></c>"
                    } else {
                        b" t=\"b\"><v>0</v></c>"
                    });
                    return;
                }
                _ => {}
            }
        }
        self.text(s, col, row, b"", out);
    }
}

/// The number format that shows a value as `text` does: its decimals,
/// grouping, percent sign, currency, and brackets round a negative.
fn format_of(text: &[u8], d: &Digits, shape: &crate::number::Shape) -> String {
    if shape.exponent {
        return "0.00E+00".into();
    }
    let s = crate::text::trim(text);
    let mut core = String::from(if shape.grouped { "#,##0" } else { "0" });
    if d.frac > 0 {
        core.push('.');
        core.extend(std::iter::repeat_n('0', d.frac.min(30)));
    }
    let first = s.iter().position(u8::is_ascii_digit).unwrap_or(0);
    let last = s.iter().rposition(u8::is_ascii_digit).unwrap_or(0) + 1;
    let space = |s: &[u8]| s.iter().any(|b| *b == b' ' || *b == 0xc2 || *b == 0xe2);
    if shape.percent {
        core.push_str(if s[last..].starts_with(b"%") {
            "%"
        } else {
            "\" \"%"
        });
    }
    if let Some(c) = shape.currency {
        let name = String::from_utf8_lossy(c);
        let before = s[..first].windows(c.len()).any(|w| w == c);
        let around = if before { &s[..first] } else { &s[last..] };
        // The sign may stand between; only a gap matters.
        let gap = if space(around) { " " } else { "" };
        core = if before {
            format!("\"{name}{gap}\"{core}")
        } else {
            format!("{core}\"{gap}{name}\"")
        };
    }
    if s.first() == Some(&b'(') {
        format!("{core}_);({core})")
    } else {
        core
    }
}

impl Format for SheetOut {
    fn head(&mut self, _: &Table, out: &mut Vec<u8>) {
        out.extend_from_slice(b"<row r=\"1\">");
        for (c, n) in std::mem::take(&mut self.names).iter().enumerate() {
            self.text(n, c, 1, b" s=\"1\"", out);
        }
        out.extend_from_slice(b"</row>");
    }

    fn row(&mut self, t: &Table, i: usize, cells: &[Option<&[u8]>], out: &mut Vec<u8>) {
        let row = i + 2;
        out.extend_from_slice(b"<row r=\"");
        number(row, out);
        out.extend_from_slice(b"\">");
        let id = t.id(i);
        for (c, s) in cells.iter().enumerate() {
            if let Some(s) = s.filter(|s| !s.is_empty()) {
                self.cell(&t.cols[c], s, id, c, row, out);
            }
        }
        out.extend_from_slice(b"</row>");
    }

    fn tail(&mut self, _: &Table, _: &mut Vec<u8>) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats() {
        for (s, mark, group, want) in [
            ("5", b'.', 0, "0"),
            ("1,234.50", b'.', b',', "#,##0.00"),
            ("-1.234,5", b',', b'.', "#,##0.0"),
            ("12.5%", b'.', 0, "0.0%"),
            ("5 %", b'.', 0, "0\" \"%"),
            ("$5.00", b'.', 0, "\"$\"0.00"),
            ("-$7.50", b'.', 0, "\"$\"0.00"),
            ("5,00 kr", b',', 0, "0.00\" kr\""),
            ("SEK 1 000", b',', b' ', "\"SEK \"#,##0"),
            ("(12.50)", b'.', 0, "0.00_);(0.00)"),
            ("($12)", b'.', 0, "\"$\"0_);(\"$\"0)"),
            ("1.2E+05", b'.', 0, "0.00E+00"),
        ] {
            let mut d = Digits::default();
            let shape = parse(s.as_bytes(), mark, group, false, &mut d).unwrap();
            assert_eq!(format_of(s.as_bytes(), &d, &shape), want, "{s}");
        }
        assert_eq!(
            [0, 25, 26, 701, 702, 16383].map(letters),
            ["A", "Z", "AA", "ZZ", "AAA", "XFD"]
        );
        let mut o = Vec::new();
        xml("a<b&\"c\"\u{1}_x0041_ _x \r".as_bytes(), &mut o);
        assert_eq!(o, b"a&lt;b&amp;\"c\"_x0001__x005F_x0041_ _x _x000D_");
        assert_eq!(crate::date::days(1900, 3, 1).unwrap() + 25_569, 61);
    }
}
