//! Columns of text in chunks, and tables that share them.

use crate::hash::Map;
use crate::read::Values;
use crate::{Bits, Error, Result};
use std::rc::Rc;

/// Rows in a chunk. Memory grows a chunk at a time and never copies a whole
/// column, and long work is cut at chunk borders.
pub const CHUNK: usize = 1 << 16;

const NONE: u16 = u16::MAX;
/// A dictionary is given up past this many different values in a chunk…
const DICT_MAX: usize = 16_384;
/// …or when the first `PROBE` cells hold more than half as many.
const PROBE: usize = 4096;

/// Which stored value each row has.
#[derive(Debug)]
enum Rows {
    /// Row `i` has value `i`; the bitmap marks missing cells.
    Plain(Option<Bits>),
    /// Row `i` has value `codes[i]`, or none ([`NONE`]).
    Dict(Vec<u16>),
    /// Only these rows (ascending) have a cell, value `k` for `rows[k]`.
    Sparse(Vec<u16>),
}

/// Up to [`CHUNK`] cells of one column: each one text, or missing.
#[derive(Debug)]
pub struct Chunk {
    rows: usize,
    at: Rows,
    bytes: Vec<u8>,
    ends: Vec<u32>,
}

impl Chunk {
    pub fn rows(&self) -> usize {
        self.rows
    }

    /// The `k`-th stored value.
    #[inline]
    fn value(&self, k: usize) -> &[u8] {
        let from = if k == 0 { 0 } else { self.ends[k - 1] as usize };
        &self.bytes[from..self.ends[k] as usize]
    }

    /// Row `i`'s cell; `None` when missing (or past the end).
    #[inline]
    pub fn get(&self, i: usize) -> Option<&[u8]> {
        if i >= self.rows {
            return None;
        }
        match &self.at {
            Rows::Plain(missing) => match missing {
                Some(m) if m.get(i) => None,
                _ => Some(self.value(i)),
            },
            Rows::Dict(codes) => match codes[i] {
                NONE => None,
                c => Some(self.value(c as usize)),
            },
            Rows::Sparse(rows) => rows.binary_search(&(i as u16)).ok().map(|k| self.value(k)),
        }
    }

    /// Whether [`Chunk::each`] calls once per different value.
    pub fn is_dict(&self) -> bool {
        matches!(self.at, Rows::Dict(_))
    }

    /// Computes something for each cell, once per different value where the
    /// chunk has a dictionary, and hands it over row by row.
    pub fn each<T: Clone>(
        &self,
        mut compute: impl FnMut(Option<&[u8]>) -> T,
        mut put: impl FnMut(usize, &T),
    ) {
        match &self.at {
            Rows::Dict(codes) => {
                let made: Vec<T> = (0..self.ends.len())
                    .map(|k| compute(Some(self.value(k))))
                    .collect();
                let mut none = None;
                for (i, &c) in codes.iter().enumerate() {
                    if c == NONE {
                        put(i, none.get_or_insert_with(|| compute(None)));
                    } else {
                        put(i, &made[c as usize]);
                    }
                }
            }
            Rows::Plain(missing) => {
                for i in 0..self.rows {
                    let gone = missing.as_ref().is_some_and(|m| m.get(i));
                    put(i, &compute((!gone).then(|| self.value(i))));
                }
            }
            Rows::Sparse(rows) => {
                let none = compute(None);
                let mut k = 0;
                for i in 0..self.rows {
                    if rows.get(k).is_some_and(|&r| r as usize == i) {
                        put(i, &compute(Some(self.value(k))));
                        k += 1;
                    } else {
                        put(i, &none);
                    }
                }
            }
        }
    }

    /// Each stored value with how many rows have it, then the missing cells.
    pub fn tally(&self, mut f: impl FnMut(Option<&[u8]>, usize)) {
        match &self.at {
            Rows::Dict(codes) => {
                let mut n = vec![0usize; self.ends.len()];
                let mut none = 0;
                for &c in codes {
                    match n.get_mut(c as usize) {
                        Some(x) => *x += 1,
                        None => none += 1,
                    }
                }
                for (k, &n) in n.iter().enumerate() {
                    if n > 0 {
                        f(Some(self.value(k)), n);
                    }
                }
                if none > 0 {
                    f(None, none);
                }
            }
            Rows::Plain(missing) => {
                let mut none = 0;
                for i in 0..self.rows {
                    if missing.as_ref().is_some_and(|m| m.get(i)) {
                        none += 1;
                    } else {
                        f(Some(self.value(i)), 1);
                    }
                }
                if none > 0 {
                    f(None, none);
                }
            }
            Rows::Sparse(rows) => {
                for k in 0..rows.len() {
                    f(Some(self.value(k)), 1);
                }
                if self.rows > rows.len() {
                    f(None, self.rows - rows.len());
                }
            }
        }
    }

    /// Bytes this chunk holds.
    pub fn size(&self) -> usize {
        let at = match &self.at {
            Rows::Plain(m) => m.as_ref().map_or(0, |m| m.len() / 8),
            Rows::Dict(v) | Rows::Sparse(v) => v.capacity() * 2,
        };
        at + self.bytes.capacity() + self.ends.capacity() * 4
    }
}

/// Cells arriving in row order. Only cells that are there cost memory, so a
/// file of short rows with one very wide one stays small.
#[derive(Default)]
pub struct ChunkBuilder {
    at: Vec<u16>,
    bytes: Vec<u8>,
    ends: Vec<u32>,
}

impl ChunkBuilder {
    /// Row `i`'s cell. Rows not given are missing.
    #[inline]
    pub fn push(&mut self, i: usize, text: &[u8]) -> Result<()> {
        self.bytes
            .try_reserve(text.len())
            .map_err(|_| Error::NoMemory)?;
        self.bytes.extend_from_slice(text);
        self.end(i)
    }

    /// Where the next cell's bytes go; [`ChunkBuilder::end`] closes the cell.
    pub fn bytes(&mut self) -> &mut Vec<u8> {
        &mut self.bytes
    }

    #[inline]
    pub fn end(&mut self, i: usize) -> Result<()> {
        let end = u32::try_from(self.bytes.len()).map_err(|_| Error::TooLarge)?;
        self.ends.push(end);
        self.at.push(i as u16);
        Ok(())
    }

    /// The chunk of `rows` rows, leaving the builder empty for the next one.
    pub fn seal(&mut self, rows: usize) -> Chunk {
        let n = self.ends.len();
        // 2 bytes a row and the different values, when they repeat enough.
        if n * 4 >= rows
            && let Some(c) = self.dictionary(rows)
        {
            self.clear();
            return c;
        }
        let bytes = self.bytes.as_slice().into();
        let chunk = if n * 6 < rows * 4 {
            Chunk {
                rows,
                at: Rows::Sparse(self.at.as_slice().into()),
                bytes,
                ends: self.ends.as_slice().into(),
            }
        } else if n == rows {
            Chunk {
                rows,
                at: Rows::Plain(None),
                bytes,
                ends: self.ends.as_slice().into(),
            }
        } else {
            let mut missing = Bits::new(rows).unwrap_or_default();
            let mut ends = Vec::with_capacity(rows);
            let mut k = 0;
            for i in 0..rows {
                if self.at.get(k).is_some_and(|&r| r as usize == i) {
                    ends.push(self.ends[k]);
                    k += 1;
                } else {
                    ends.push(ends.last().copied().unwrap_or(0));
                    missing.set(i);
                }
            }
            Chunk {
                rows,
                at: Rows::Plain(Some(missing)),
                bytes,
                ends,
            }
        };
        self.clear();
        chunk
    }

    fn clear(&mut self) {
        self.at.clear();
        self.ends.clear();
        // One huge cell should not keep its room in every later chunk.
        if self.bytes.capacity() > 32 << 20 {
            self.bytes = Vec::new();
        }
        self.bytes.clear();
    }

    fn dictionary(&self, rows: usize) -> Option<Chunk> {
        let mut seen: Map<&[u8], u16> = Map::default();
        let mut codes = vec![NONE; rows];
        let mut bytes = Vec::new();
        let mut ends = Vec::new();
        let mut from = 0;
        for (k, (&end, &row)) in self.ends.iter().zip(&self.at).enumerate() {
            let v = &self.bytes[from..end as usize];
            from = end as usize;
            let next = seen.len() as u16;
            let code = *seen.entry(v).or_insert_with(|| {
                bytes.extend_from_slice(v);
                ends.push(bytes.len() as u32);
                next
            });
            codes[row as usize] = code;
            if seen.len() >= DICT_MAX || (k + 1 == PROBE && seen.len() > PROBE / 2) {
                return None;
            }
        }
        bytes.shrink_to_fit();
        ends.shrink_to_fit();
        Some(Chunk {
            rows,
            at: Rows::Dict(codes),
            bytes,
            ends,
        })
    }
}

/// A column's text.
#[derive(Clone, Default, Debug)]
pub struct TextCol {
    pub chunks: Vec<Rc<Chunk>>,
}

impl TextCol {
    #[inline]
    pub fn get(&self, row: usize) -> Option<&[u8]> {
        self.chunks.get(row / CHUNK)?.get(row % CHUNK)
    }
}

/// Text, and the values it was read as, when it has a type.
#[derive(Clone, Debug)]
pub struct Column {
    pub text: Rc<TextCol>,
    pub values: Option<Rc<Values>>,
}

impl Column {
    pub fn new(text: TextCol) -> Column {
        Column {
            text: Rc::new(text),
            values: None,
        }
    }

    /// Whether the cell answers "is blank": missing, empty, or a word this
    /// column reads as blank.
    #[inline]
    pub fn blank(&self, row: usize) -> bool {
        match &self.values {
            Some(v) => v.blank.get(row),
            None => self.text.get(row).is_none_or(<[u8]>::is_empty),
        }
    }

    #[inline]
    pub fn problem(&self, row: usize) -> bool {
        self.values.as_ref().is_some_and(|v| v.problem.get(row))
    }
}

/// Columns seen through a list of rows. Filtering and sorting make a new
/// list and share every column. A row's place in the columns is its *id*:
/// for a file, its place in the file.
#[derive(Clone, Default, Debug)]
pub struct Table {
    /// Rows the columns hold.
    pub base: usize,
    /// The ids shown, in order; `None` for all of them in file order.
    pub view: Option<Rc<Vec<u32>>>,
    pub cols: Vec<Rc<Column>>,
}

impl Table {
    pub fn rows(&self) -> usize {
        self.view.as_ref().map_or(self.base, |v| v.len())
    }

    /// The id of the row at `i`.
    #[inline]
    pub fn id(&self, i: usize) -> usize {
        match &self.view {
            Some(v) => v[i] as usize,
            None => i,
        }
    }

    pub fn col(&self, c: usize) -> Result<&Rc<Column>> {
        self.cols.get(c).ok_or(Error::BadOptions)
    }

    pub fn with_col(&self, c: usize, column: Column) -> Table {
        let mut t = self.clone();
        t.cols[c] = Rc::new(column);
        t
    }

    pub fn with_view(&self, view: Vec<u32>) -> Table {
        Table {
            view: Some(Rc::new(view)),
            ..self.clone()
        }
    }

    pub fn pick(&self, cols: &[usize]) -> Result<Table> {
        let cols = cols
            .iter()
            .map(|&c| self.col(c).cloned())
            .collect::<Result<Vec<_>>>()?;
        Ok(Table {
            cols,
            ..self.clone()
        })
    }

    /// `n` rows from `from`.
    pub fn slice(&self, from: usize, n: usize) -> Result<Table> {
        let to = from.saturating_add(n).min(self.rows());
        let mut v = crate::room(to.saturating_sub(from))?;
        v.extend((from.min(to)..to).map(|i| self.id(i) as u32));
        Ok(self.with_view(v))
    }

    /// How many of the shown rows a bitmap over ids marks.
    pub fn count(&self, bits: &Bits) -> u64 {
        match &self.view {
            None => bits.count() as u64,
            Some(v) => v.iter().filter(|&&i| bits.get(i as usize)).count() as u64,
        }
    }

    /// Text bytes held, shared chunks counted in each table that has them.
    pub fn size(&self) -> usize {
        self.cols
            .iter()
            .flat_map(|c| c.text.chunks.iter())
            .map(|c| c.size())
            .sum()
    }
}
