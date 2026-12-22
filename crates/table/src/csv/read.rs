//! The streaming CSV reader.
//!
//! Bytes arrive in pieces of any size; a cell that is not complete waits in
//! a buffer, with how far it was searched, so no byte is searched twice.
//!
//! A quote opens a quoted cell only at the cell's start, and only when it is
//! closed right before a separator, a line end or the end of the file.
//! Otherwise it is an ordinary character: `5" pipe`, `"a"b`, and a quote
//! that never closes keep every character they had, and are counted.

use crate::column::{CHUNK, ChunkBuilder, Column, Table, TextCol};
use crate::{Error, MAX_CELL, MAX_COLS, MAX_ROWS, Result};
use std::rc::Rc;

/// Past this a quoted cell's opening quote is taken for a stray one.
pub const MAX_QUOTED: usize = 16 << 20;
/// Row numbers kept as examples of each kind of trouble.
const EXAMPLES: usize = 100;

#[derive(Clone, Copy, Debug)]
pub struct CsvOptions {
    pub separator: u8,
    /// 0 for none.
    pub quote: u8,
    /// A lone CR ends a row (old Mac files).
    pub cr: bool,
    /// Records before the header (titles, a `sep=` line).
    pub skip: u32,
    pub header: bool,
    pub max_rows: u32,
}

impl Default for CsvOptions {
    fn default() -> Self {
        CsvOptions {
            separator: b',',
            quote: b'"',
            cr: false,
            skip: 0,
            header: true,
            max_rows: MAX_ROWS as u32,
        }
    }
}

/// What the reader met, for "How this file was read".
#[derive(Clone, Debug)]
pub struct Notes {
    pub short_rows: u64,
    pub long_rows: u64,
    pub blank_lines: u64,
    pub stray_quotes: u64,
    pub nul_bytes: u64,
    /// Where the first byte that is not UTF-8 is.
    pub bad_utf8: Option<u64>,
    pub bom: bool,
    /// Line ends: LF, CRLF, CR.
    pub ends: [u64; 3],
    /// The last row had a line end.
    pub end_at_end: bool,
    /// Cells with and without quotes (empty unquoted cells in neither).
    pub quoted: u64,
    pub unquoted: u64,
    /// Quoted cells that did not need it.
    pub needless: u64,
    /// Rows past `max_rows` were left out.
    pub cut: bool,
    /// Row ids: short, long, stray quotes.
    pub examples: [Vec<u32>; 3],
}

pub struct Reader {
    o: CsvOptions,
    /// Bytes of the cell being read and what came after it.
    buf: Vec<u8>,
    /// Bytes of `buf` already used.
    used: usize,
    /// How far into the current cell the search got.
    looked: usize,
    /// The current cell's opening quote was found to be a stray one.
    literal: bool,
    /// Cells of the current record so far.
    col: usize,
    /// Its last cell was empty and unquoted: maybe a blank line.
    empty: bool,
    bytes_seen: u64,
    started: bool,
    /// Bytes at the end of the last piece that start a character.
    pending: Vec<u8>,
    records: u32,
    names: Vec<Option<Vec<u8>>>,
    /// Columns of the header, or of the first row.
    width: usize,
    known: bool,
    row: usize,
    build: Vec<ChunkBuilder>,
    cols: Vec<TextCol>,
    notes: Notes,
    done: bool,
}

/// What the current record is.
#[derive(Clone, Copy, PartialEq)]
enum Role {
    Skip,
    Header,
    Row,
}

impl Reader {
    pub fn new(o: CsvOptions) -> Result<Reader> {
        let taken = |b: u8| matches!(b, b'\n' | b'\r') || b >= 0x80;
        if taken(o.separator)
            || taken(o.quote)
            || o.separator == 0
            || o.separator == o.quote
            || o.max_rows as usize > MAX_ROWS
        {
            return Err(Error::BadOptions);
        }
        Ok(Reader {
            o,
            buf: Vec::new(),
            used: 0,
            looked: 0,
            literal: false,
            col: 0,
            empty: false,
            bytes_seen: 0,
            started: false,
            pending: Vec::new(),
            records: 0,
            names: Vec::new(),
            width: 0,
            known: false,
            row: 0,
            build: Vec::new(),
            cols: Vec::new(),
            notes: Notes {
                short_rows: 0,
                long_rows: 0,
                blank_lines: 0,
                stray_quotes: 0,
                nul_bytes: 0,
                bad_utf8: None,
                bom: false,
                ends: [0; 3],
                end_at_end: false,
                quoted: 0,
                unquoted: 0,
                needless: 0,
                cut: false,
                examples: Default::default(),
            },
            done: false,
        })
    }

    pub fn rows(&self) -> usize {
        self.row
    }

    pub fn notes(&self) -> &Notes {
        &self.notes
    }

    /// The header's cells (`None`: missing), one a column; columns past the
    /// header have none.
    pub fn names(&self) -> &[Option<Vec<u8>>] {
        &self.names
    }

    /// Reads the next piece; `last` ends the file.
    pub fn feed(&mut self, piece: &[u8], last: bool) -> Result<()> {
        if self.done {
            return Err(Error::BadOptions);
        }
        self.check(piece, last);
        self.buf.drain(..self.used);
        self.used = 0;
        self.buf
            .try_reserve(piece.len())
            .map_err(|_| Error::NoMemory)?;
        self.buf.extend_from_slice(piece);
        if !self.started {
            if self.buf.len() < 3 && !last {
                return Ok(());
            }
            self.started = true;
            if self.buf.starts_with(b"\xef\xbb\xbf") {
                self.used = 3;
                self.notes.bom = true;
            }
        }
        // The buffer is lent out of `self` so cells can be stored from it.
        let buf = std::mem::take(&mut self.buf);
        let r = self.parse(&buf, last);
        self.buf = buf;
        r?;
        if last {
            self.done = true;
            self.buf = Vec::new();
            self.used = 0;
            self.seal();
        }
        Ok(())
    }

    /// Notes the first byte that is not UTF-8, and NULs.
    fn check(&mut self, piece: &[u8], last: bool) {
        self.notes.nul_bytes += piece.iter().filter(|&&b| b == 0).count() as u64;
        let start = self.bytes_seen;
        self.bytes_seen += piece.len() as u64;
        if self.notes.bad_utf8.is_some() {
            return;
        }
        let mut from = 0;
        if !self.pending.is_empty() {
            let before = self.pending.len();
            let at = start - before as u64;
            // A character has at most 4 bytes.
            while from < piece.len() && from < 3 {
                self.pending.push(piece[from]);
                from += 1;
                match std::str::from_utf8(&self.pending) {
                    Ok(_) => {
                        self.pending.clear();
                        break;
                    }
                    Err(e) if e.error_len().is_some() => {
                        self.notes.bad_utf8 = Some(at + e.valid_up_to() as u64);
                        return;
                    }
                    Err(_) => {}
                }
            }
            if !self.pending.is_empty() {
                if last {
                    self.notes.bad_utf8 = Some(at);
                }
                return;
            }
        }
        if let Err(e) = std::str::from_utf8(&piece[from..]) {
            let bad = from + e.valid_up_to();
            if e.error_len().is_some() || last {
                self.notes.bad_utf8 = Some(start + bad as u64);
            } else {
                self.pending = piece[bad..].to_vec();
            }
        } else if last && !self.pending.is_empty() {
            self.notes.bad_utf8 = Some(start - self.pending.len() as u64);
        }
    }

    fn role(&self) -> Role {
        if self.records < self.o.skip {
            Role::Skip
        } else if self.o.header && self.records == self.o.skip {
            Role::Header
        } else {
            Role::Row
        }
    }

    fn parse(&mut self, buf: &[u8], last: bool) -> Result<()> {
        let sep = self.o.separator;
        let quote = self.o.quote;
        let cr = self.o.cr;
        loop {
            if self.row >= self.o.max_rows as usize && self.role() == Role::Row {
                self.notes.cut |= self.used < buf.len();
                self.used = buf.len();
                return Ok(());
            }
            let rest = &buf[self.used..];
            if rest.is_empty() && (!last || self.col == 0) {
                return Ok(());
            }
            // A quoted cell.
            if rest.first() == Some(&quote) && quote != 0 && !self.literal {
                let mut i = self.looked.max(1);
                let close = loop {
                    match rest[i..].iter().position(|&b| b == quote) {
                        None => {
                            i = rest.len();
                            break None;
                        }
                        Some(n) => {
                            i += n;
                            match rest.get(i + 1) {
                                Some(&b) if b == quote => i += 2,
                                None if !last => break None,
                                _ => break Some(i),
                            }
                        }
                    }
                };
                match close {
                    Some(i) => {
                        let next = rest.get(i + 1).copied();
                        let ends = match next {
                            None | Some(b'\n') => true,
                            Some(b'\r') => match rest.get(i + 2) {
                                _ if cr => true,
                                Some(b'\n') => true,
                                None if !last => {
                                    self.looked = i;
                                    return Ok(());
                                }
                                None => true,
                                _ => false,
                            },
                            Some(b) => b == sep,
                        };
                        if ends {
                            self.quoted(&rest[1..i])?;
                            self.used += i + 1;
                            self.after(buf)?;
                            continue;
                        }
                        self.literal = true;
                        self.looked = 0;
                    }
                    None if last || i > MAX_QUOTED => {
                        self.literal = true;
                        self.looked = 0;
                    }
                    None => {
                        self.looked = i;
                        return Ok(());
                    }
                }
                self.notes.stray_quotes += 1;
                if self.role() == Role::Row && self.notes.examples[2].len() < EXAMPLES {
                    self.notes.examples[2].push(self.row as u32);
                }
            }
            // An ordinary cell: to the separator or the line's end.
            let mut i = self.looked;
            loop {
                match rest[i..]
                    .iter()
                    .position(|&b| b == sep || b == b'\n' || b == b'\r')
                {
                    None => {
                        i = rest.len();
                        break;
                    }
                    Some(n) => {
                        i += n;
                        if rest[i] == b'\r' && !cr {
                            match rest.get(i + 1) {
                                Some(b'\n') => break,
                                None if !last => {
                                    self.looked = i;
                                    return self.fits(i);
                                }
                                // A CR at the very end of the file is an end
                                // of line too; elsewhere it is text.
                                None => break,
                                _ => i += 1,
                            }
                        } else {
                            break;
                        }
                    }
                }
            }
            if i == rest.len() && !last {
                self.looked = i;
                return self.fits(i);
            }
            self.plain(&rest[..i])?;
            self.used += i;
            self.after(buf)?;
        }
    }

    fn fits(&self, n: usize) -> Result<()> {
        if n > MAX_CELL {
            Err(Error::TooLarge)
        } else {
            Ok(())
        }
    }

    /// Stands on the separator or line end after a cell and steps over it.
    fn after(&mut self, buf: &[u8]) -> Result<()> {
        self.looked = 0;
        self.literal = false;
        self.col += 1;
        let rest = &buf[self.used..];
        match rest.first() {
            Some(&b) if b == self.o.separator => {
                self.used += 1;
                return Ok(());
            }
            Some(b'\n') => {
                self.used += 1;
                self.record(Some(0))?;
            }
            Some(b'\r') if rest.get(1) == Some(&b'\n') => {
                self.used += 2;
                self.record(Some(1))?;
            }
            Some(b'\r') => {
                self.used += 1;
                self.record(Some(2))?;
            }
            _ => self.record(None)?,
        }
        self.col = 0;
        Ok(())
    }

    fn quoted(&mut self, inner: &[u8]) -> Result<()> {
        self.fits(inner.len())?;
        self.notes.quoted += 1;
        self.empty = false;
        let q = self.o.quote;
        let needs = inner
            .iter()
            .any(|&b| b == q || b == self.o.separator || b == b'\n' || b == b'\r');
        if !needs && !inner.is_empty() {
            self.notes.needless += 1;
        }
        self.store(|out| {
            let mut rest = inner;
            while let Some(n) = rest.iter().position(|&b| b == q) {
                out.extend_from_slice(&rest[..=n]);
                rest = &rest[(n + 2).min(rest.len())..];
            }
            out.extend_from_slice(rest);
        })
    }

    fn plain(&mut self, text: &[u8]) -> Result<()> {
        self.fits(text.len())?;
        self.empty = text.is_empty();
        if text.is_empty() {
            // Missing: nothing to store, but the column exists.
            return match self.role() {
                Role::Header => self.name(None),
                Role::Row if self.col >= self.cols.len() && self.col > 0 => self.grow(self.col + 1),
                _ => Ok(()),
            };
        }
        self.notes.unquoted += 1;
        self.store(|out| out.extend_from_slice(text))
    }

    fn name(&mut self, n: Option<Vec<u8>>) -> Result<()> {
        if self.col >= MAX_COLS {
            return Err(Error::TooLarge);
        }
        self.names.push(n);
        Ok(())
    }

    fn grow(&mut self, n: usize) -> Result<()> {
        if n > MAX_COLS {
            return Err(Error::TooLarge);
        }
        while self.cols.len() < n {
            // Rows before this column existed lack it.
            let mut c = TextCol::default();
            for _ in 0..self.row / CHUNK {
                c.chunks.push(Rc::new(ChunkBuilder::default().seal(CHUNK)));
            }
            self.cols.push(c);
            self.build.push(ChunkBuilder::default());
        }
        Ok(())
    }

    fn store(&mut self, put: impl FnOnce(&mut Vec<u8>)) -> Result<()> {
        match self.role() {
            Role::Skip => Ok(()),
            Role::Header => {
                let mut v = Vec::new();
                put(&mut v);
                self.name(Some(v))
            }
            Role::Row => {
                if self.col >= self.cols.len() {
                    self.grow(self.col + 1)?;
                }
                let b = &mut self.build[self.col];
                put(b.bytes());
                b.end(self.row % CHUNK)
            }
        }
    }

    /// Ends the current record; `end` is its line end's place in
    /// [`Notes::ends`].
    fn record(&mut self, end: Option<usize>) -> Result<()> {
        if let Some(e) = end {
            self.notes.ends[e] += 1;
        }
        self.notes.end_at_end = end.is_some();
        let blank = self.col == 1 && self.empty;
        // In a one-column file an empty line is a row without a value.
        if blank && !(self.known && self.width == 1 && self.role() == Role::Row) {
            if self.role() == Role::Header {
                self.names.clear();
            }
            self.notes.blank_lines += 1;
            return Ok(());
        }
        let role = self.role();
        self.records = self.records.saturating_add(1);
        match role {
            Role::Skip => return Ok(()),
            Role::Header => {
                self.width = self.col;
                self.known = true;
                return self.grow(self.col);
            }
            Role::Row => {}
        }
        if !self.known {
            self.width = self.col;
            self.known = true;
            self.grow(self.col)?;
        }
        let (count, list) = match self.col.cmp(&self.width) {
            std::cmp::Ordering::Less => (&mut self.notes.short_rows, 0),
            std::cmp::Ordering::Greater => (&mut self.notes.long_rows, 1),
            std::cmp::Ordering::Equal => (&mut 0, 9),
        };
        *count += 1;
        if let Some(l) = self.notes.examples.get_mut(list)
            && l.len() < EXAMPLES
        {
            l.push(self.row as u32);
        }
        self.row += 1;
        if self.row % CHUNK == 0 {
            for (b, c) in self.build.iter_mut().zip(&mut self.cols) {
                c.chunks.push(Rc::new(b.seal(CHUNK)));
            }
        }
        Ok(())
    }

    fn seal(&mut self) {
        let n = self.row % CHUNK;
        if n > 0 {
            for (b, c) in self.build.iter_mut().zip(&mut self.cols) {
                c.chunks.push(Rc::new(b.seal(n)));
            }
        }
        self.build = Vec::new();
    }

    /// Rows read so far, in whole chunks; every row once the file has ended.
    pub fn table(&self) -> Table {
        let base = if self.done {
            self.row
        } else {
            self.row / CHUNK * CHUNK
        };
        Table {
            base,
            view: None,
            cols: self
                .cols
                .iter()
                .map(|c| Rc::new(Column::new(c.clone())))
                .collect(),
        }
    }
}
