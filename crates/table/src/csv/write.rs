//! Writing a table back, about a megabyte at a time.

use crate::column::Table;
use crate::read::Kind;
use crate::text::json;
use crate::{Error, Result};

/// Whether a spreadsheet could run this text as a formula when it opens the
/// file: it starts with `=`, `+`, `-`, `@`, a tab or a CR, and is not a
/// plain number or a phone number.
pub fn formula_like(t: &[u8]) -> bool {
    match t.first() {
        Some(b'=' | b'@' | b'\t' | b'\r') => true,
        Some(b'+' | b'-') => {
            let rest = &t[1..];
            let digits = rest.iter().any(u8::is_ascii_digit);
            let plain = rest
                .iter()
                .all(|b| b.is_ascii_digit() || b" ().,-/".contains(b));
            // A lone sign or a rule of dashes runs nothing.
            let rule = rest.iter().all(|&b| b == b'-');
            // "-5-3" would be worked out, but shows no more than numbers.
            !(rule || digits && plain)
        }
        _ => false,
    }
}

/// How rows become bytes.
pub trait Format {
    fn head(&mut self, t: &Table, out: &mut Vec<u8>);
    /// Row `i`, whose cells are `cells`.
    fn row(&mut self, t: &Table, i: usize, cells: &[Option<&[u8]>], out: &mut Vec<u8>);
    fn tail(&mut self, t: &Table, out: &mut Vec<u8>);
}

pub struct CsvOut {
    pub separator: u8,
    pub quote_all: bool,
    pub bom: bool,
    pub crlf: bool,
    /// The last row gets a line end.
    pub end_at_end: bool,
    /// `None` for no header row; a `None` name is a missing cell.
    pub header: Option<Vec<Option<Vec<u8>>>>,
    /// Puts an apostrophe before text that could run as a formula.
    pub guard: bool,
    pub guarded: u64,
}

impl CsvOut {
    pub fn check(&self, t: &Table) -> Result<()> {
        let bad = matches!(self.separator, 0 | b'"' | b'\n' | b'\r') || self.separator >= 0x80;
        if bad
            || self
                .header
                .as_ref()
                .is_some_and(|h| h.len() != t.cols.len())
        {
            return Err(Error::BadOptions);
        }
        Ok(())
    }

    fn cell(&mut self, t: Option<&[u8]>, number: bool, out: &mut Vec<u8>) {
        let Some(t) = t else { return };
        let guard = self.guard && !number && formula_like(t);
        self.guarded += u64::from(guard);
        // A quote elsewhere than at the start is harmless to read, but
        // programs differ, so any quote is quoted.
        let needs = self.quote_all
            || t.is_empty()
            || t.iter()
                .any(|&b| b == self.separator || matches!(b, b'"' | b'\n' | b'\r'));
        if !needs {
            if guard {
                out.push(b'\'');
            }
            out.extend_from_slice(t);
            return;
        }
        out.push(b'"');
        if guard {
            out.push(b'\'');
        }
        let mut rest = t;
        while let Some(n) = rest.iter().position(|&b| b == b'"') {
            out.extend_from_slice(&rest[..=n]);
            out.push(b'"');
            rest = &rest[n + 1..];
        }
        out.extend_from_slice(rest);
        out.push(b'"');
    }

    fn end(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(if self.crlf { b"\r\n" } else { b"\n" });
    }
}

impl Format for CsvOut {
    fn head(&mut self, t: &Table, out: &mut Vec<u8>) {
        if self.bom {
            out.extend_from_slice(b"\xef\xbb\xbf");
        }
        if let Some(h) = self.header.take() {
            for (k, name) in h.iter().enumerate() {
                if k > 0 {
                    out.push(self.separator);
                }
                self.cell(name.as_deref(), false, out);
            }
            if t.rows() > 0 || self.end_at_end {
                self.end(out);
            }
        }
    }

    fn row(&mut self, t: &Table, i: usize, cells: &[Option<&[u8]>], out: &mut Vec<u8>) {
        let id = t.id(i);
        for (k, (c, &text)) in t.cols.iter().zip(cells).enumerate() {
            if k > 0 {
                out.push(self.separator);
            }
            let number = self.guard
                && c.values.as_ref().is_some_and(|v| {
                    v.spec.kind != Kind::Text && !v.blank.get(id) && !v.problem.get(id)
                });
            self.cell(text, number, out);
        }
        // A lone missing cell with no line end would be no row at all.
        let nothing = cells == [None];
        if i + 1 < t.rows() || self.end_at_end || nothing {
            self.end(out);
        }
    }

    fn tail(&mut self, _: &Table, _: &mut Vec<u8>) {}
}

pub struct JsonOut {
    /// One object a line, no brackets around them.
    pub lines: bool,
    pub keys: Vec<Vec<u8>>,
    made: Vec<Vec<u8>>,
    value: Vec<u8>,
}

impl JsonOut {
    pub fn new(t: &Table, keys: &[Vec<u8>], lines: bool) -> Result<JsonOut> {
        if keys.len() != t.cols.len() {
            return Err(Error::BadOptions);
        }
        let made = keys
            .iter()
            .map(|k| {
                let mut v = Vec::new();
                json(k, &mut v);
                v.push(b':');
                v
            })
            .collect();
        Ok(JsonOut {
            lines,
            keys: keys.to_vec(),
            made,
            value: Vec::new(),
        })
    }
}

impl Format for JsonOut {
    fn head(&mut self, _: &Table, out: &mut Vec<u8>) {
        if !self.lines {
            out.push(b'[');
        }
    }

    fn row(&mut self, t: &Table, i: usize, cells: &[Option<&[u8]>], out: &mut Vec<u8>) {
        if i > 0 && !self.lines {
            out.push(b',');
        }
        if !self.lines {
            out.extend_from_slice(b"\n  ");
        }
        out.push(b'{');

        for (k, (c, &text)) in t.cols.iter().zip(cells).enumerate() {
            if k > 0 {
                out.push(b',');
            }
            out.extend_from_slice(&self.made[k]);
            // A word read as blank (`N/A`) is still written.
            let Some(x) = text.filter(|t| !t.is_empty() || c.values.is_none()) else {
                out.extend_from_slice(b"null");
                continue;
            };
            match &c.values {
                Some(v) if v.spec.canonical(x, &mut self.value) => {
                    if matches!(v.spec.kind, Kind::Number | Kind::Bool) {
                        out.extend_from_slice(&self.value);
                    } else {
                        json(&self.value, out);
                    }
                }
                _ => json(x, out),
            }
        }
        out.push(b'}');
        if self.lines {
            out.push(b'\n');
        }
    }

    fn tail(&mut self, t: &Table, out: &mut Vec<u8>) {
        if !self.lines {
            out.extend_from_slice(if t.rows() > 0 { b"\n]\n" } else { b"]\n" });
        }
    }
}

pub struct Writer<F> {
    table: Table,
    format: F,
    at: usize,
    started: bool,
    ended: bool,
}

/// Rows written before the size is looked at.
const PIECE: usize = 1 << 20;

impl<F: Format> Writer<F> {
    pub fn new(table: Table, format: F) -> Writer<F> {
        Writer {
            table,
            format,
            at: 0,
            started: false,
            ended: false,
        }
    }

    pub fn format(&self) -> &F {
        &self.format
    }

    pub fn progress(&self) -> f32 {
        crate::job::part(self.at, self.table.rows())
    }

    /// Fills `out` with the next piece; false when there is none left.
    pub fn next(&mut self, out: &mut Vec<u8>) -> bool {
        out.clear();
        if self.ended {
            return false;
        }
        if !self.started {
            self.started = true;
            self.format.head(&self.table, out);
        }
        let t = &self.table;
        let width = t.cols.len();
        let block = (8192 / width.max(1)).clamp(1, 512);
        let mut cells = Vec::new();
        while self.at < t.rows() && out.len() < PIECE {
            // Rows of a sorted table are all over memory: a column of them at
            // a time lets the processor fetch many at once.
            let n = block.min(t.rows() - self.at);
            cells.clear();
            cells.resize(n * width, None);
            let mut warm = 0;
            for (k, c) in t.cols.iter().enumerate() {
                for r in 0..n {
                    let x = c.text.get(t.id(self.at + r));
                    warm ^= x.and_then(|x| x.first()).copied().unwrap_or(0);
                    cells[r * width + k] = x;
                }
            }
            std::hint::black_box(warm);
            for r in 0..n {
                let row = &cells[r * width..(r + 1) * width];
                self.format.row(t, self.at, row, out);
                self.at += 1;
                if out.len() >= PIECE {
                    break;
                }
            }
        }
        if self.at == self.table.rows() {
            self.format.tail(&self.table, out);
            self.ended = true;
        }
        true
    }

    pub fn all(mut self) -> Vec<u8> {
        let (mut all, mut piece) = (Vec::new(), Vec::new());
        while self.next(&mut piece) {
            all.extend_from_slice(&piece);
        }
        all
    }
}
