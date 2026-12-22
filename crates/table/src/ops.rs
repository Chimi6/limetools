//! What cleaning steps do. Each makes a new table; chunks where nothing
//! changed are shared with the old one.

use crate::column::{CHUNK, Chunk, ChunkBuilder, Column, Table, TextCol};
use crate::distinct::{Distinct, Interner};
use crate::hash;
use crate::job::{Output, Work, across, part};
use crate::read::{Data, Kind};
use crate::text::{char_len, find, fold, space_at, trim};
use crate::{Bits, Error, Result, room};
use std::rc::Rc;

/// What a cell becomes.
#[derive(Clone, PartialEq)]
enum Now {
    Same,
    Missing,
    Text(Vec<u8>),
}

/// Changes cells one at a time, by their text alone.
enum Rule {
    Replace {
        find: Vec<u8>,
        to: Vec<u8>,
        whole: bool,
        case: bool,
    },
    Trim {
        inner: bool,
    },
    Fill(Vec<u8>),
    Map(Rc<Distinct>, Rc<Vec<Vec<u8>>>),
}

impl Rule {
    fn apply(&self, t: Option<&[u8]>) -> Now {
        let Some(t) = t else {
            return match self {
                Rule::Fill(v) => Now::Text(v.clone()),
                _ => Now::Same,
            };
        };
        let new = match self {
            Rule::Fill(v) if t.is_empty() => v.clone(),
            Rule::Fill(_) => return Now::Same,
            Rule::Map(d, to) => match d.find(t).and_then(|k| to.get(k)) {
                Some(v) => v.clone(),
                None => return Now::Same,
            },
            Rule::Trim { inner } => {
                let s = trim(t);
                if *inner { squeeze(s) } else { s.to_vec() }
            }
            Rule::Replace {
                find: what,
                to,
                whole,
                case,
            } => {
                if *whole {
                    let same = if *case {
                        t == &what[..]
                    } else {
                        let mut low = Vec::new();
                        fold(t, &mut low);
                        low == *what
                    };
                    if !same {
                        return Now::Same;
                    }
                    to.clone()
                } else {
                    match replace(t, what, to, *case) {
                        Some(v) => v,
                        None => return Now::Same,
                    }
                }
            }
        };
        if new == t {
            Now::Same
        } else if new.is_empty() {
            // Emptied is blank, not a cell holding nothing.
            Now::Missing
        } else {
            Now::Text(new)
        }
    }
}

/// Runs of white space as one space.
fn squeeze(s: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        let mut n = space_at(&s[i..]);
        if n == 0 {
            out.push(s[i]);
            i += 1;
            continue;
        }
        // One space of any kind on its own stays as it is.
        let from = i;
        let mut runs = 0;
        while n > 0 {
            i += n;
            runs += 1;
            n = space_at(&s[i..]);
        }
        if runs == 1 {
            out.extend_from_slice(&s[from..i]);
        } else {
            out.push(b' ');
        }
    }
    out
}

/// Every `what` in `t` as `to`; `None` when there is none. Without `case`,
/// `what` is folded and matches start and end on whole characters.
fn replace(t: &[u8], what: &[u8], to: &[u8], case: bool) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut from = 0;
    if case || (t.is_ascii() && what.is_ascii()) {
        let low;
        let hay = if case {
            t
        } else {
            low = t.to_ascii_lowercase();
            &low
        };
        while let Some(i) = find(hay, what, from) {
            out.extend_from_slice(&t[from..i]);
            out.extend_from_slice(to);
            from = i + what.len();
        }
    } else {
        // The folded text, and where each of its bytes came from.
        let (mut low, mut at, mut one) = (Vec::new(), Vec::new(), Vec::new());
        let mut i = 0;
        while i < t.len() {
            let n = char_len(&t[i..]);
            fold(&t[i..i + n], &mut one);
            // Bytes inside a character's folded form are no place to start
            // or stop.
            at.push(i);
            at.extend(std::iter::repeat_n(usize::MAX, one.len().max(1) - 1));
            low.extend_from_slice(&one);
            i += n;
        }
        at.push(t.len());
        let mut look = 0;
        while let Some(i) = find(&low, what, look) {
            let end = i + what.len();
            if at[i] == usize::MAX || at[end] == usize::MAX {
                look = i + 1;
                continue;
            }
            out.extend_from_slice(&t[from..at[i]]);
            out.extend_from_slice(to);
            from = at[end];
            look = end;
        }
    }
    if from == 0 && out.is_empty() {
        return None;
    }
    out.extend_from_slice(&t[from..]);
    Some(out)
}

/// [`Work`] for the steps that change cells by their text.
pub struct Change {
    table: Table,
    cols: Vec<usize>,
    rule: Rule,
    c: usize,
    made: TextCol,
    changed: Bits,
    any: bool,
    cells: u64,
}

impl Change {
    fn new(table: &Table, cols: &[usize], rule: Rule) -> Result<Change> {
        for &c in cols {
            table.col(c)?;
        }
        Ok(Change {
            changed: Bits::new(table.base)?,
            table: table.clone(),
            cols: cols.to_vec(),
            rule,
            c: 0,
            made: TextCol::default(),
            any: false,
            cells: 0,
        })
    }

    pub fn replace(
        table: &Table,
        cols: &[usize],
        what: &[u8],
        to: &[u8],
        whole: bool,
        case: bool,
    ) -> Result<Change> {
        let mut find = what.to_vec();
        if !case {
            fold(what, &mut find);
        }
        if find.is_empty() {
            return Err(Error::BadOptions);
        }
        let to = to.to_vec();
        Change::new(
            table,
            cols,
            Rule::Replace {
                find,
                to,
                whole,
                case,
            },
        )
    }

    pub fn trim(table: &Table, cols: &[usize], inner: bool) -> Result<Change> {
        Change::new(table, cols, Rule::Trim { inner })
    }

    pub fn fill(table: &Table, cols: &[usize], with: &[u8]) -> Result<Change> {
        Change::new(table, cols, Rule::Fill(with.to_vec()))
    }

    /// A new text for each of a column's different values, in their order.
    pub fn map(table: &Table, col: usize, d: Rc<Distinct>, to: Vec<Vec<u8>>) -> Result<Change> {
        if to.len() != d.len() {
            return Err(Error::BadOptions);
        }
        Change::new(table, &[col], Rule::Map(d, Rc::new(to)))
    }
}

/// A chunk with `rule` applied; the same one when nothing changes.
fn change(c: &Rc<Chunk>, rule: &Rule, mut mark: impl FnMut(usize)) -> Result<Rc<Chunk>> {
    let mut b = ChunkBuilder::default();
    let mut any = false;
    let mut err = Ok(());
    // Values repeat in a dictionary: worked out once, looked up by row.
    c.each(
        |t| rule.apply(t),
        |i, now| {
            let r = match now {
                Now::Same => match c.get(i) {
                    Some(t) => b.push(i, t),
                    None => Ok(()),
                },
                Now::Missing => Ok(()),
                Now::Text(t) => b.push(i, t),
            };
            if *now != Now::Same {
                any = true;
                mark(i);
            }
            if r.is_err() {
                err = r;
            }
        },
    );
    err?;
    Ok(if any {
        Rc::new(b.seal(c.rows()))
    } else {
        c.clone()
    })
}

impl Work for Change {
    fn step(&mut self) -> Result<bool> {
        let Some(&col) = self.cols.get(self.c) else {
            return Ok(true);
        };
        let text = self.table.cols[col].text.clone();
        let k = self.made.chunks.len();
        if let Some(c) = text.chunks.get(k) {
            let bits = &mut self.changed;
            let any = &mut self.any;
            let new = change(c, &self.rule, |i| {
                bits.set(k * CHUNK + i);
                *any = true;
            })?;
            self.made.chunks.push(new);
        }
        if self.made.chunks.len() >= text.chunks.len() {
            let made = std::mem::take(&mut self.made);
            if self.any {
                self.cells += self.table.count(&self.changed);
                self.table = self.table.with_col(col, Column::new(made));
                self.changed = Bits::new(self.table.base)?;
                self.any = false;
            }
            self.c += 1;
        }
        Ok(self.c == self.cols.len())
    }

    fn progress(&self) -> f32 {
        across(
            self.c,
            self.cols.len(),
            self.made.chunks.len(),
            self.table.base.div_ceil(CHUNK).max(1),
        )
    }

    fn finish(self: Box<Self>) -> Result<(Output, u64)> {
        Ok((Output::Table(self.table), self.cells))
    }
}

/// [`Work`] that fills a blank cell with the one above it, in the table's
/// order.
pub struct FillDown {
    table: Table,
    cols: Vec<usize>,
    c: usize,
    at: usize,
    above: Option<u32>,
    /// The id each filled cell takes its text from.
    from: Vec<u32>,
    cells: u64,
}

impl FillDown {
    pub fn new(table: &Table, cols: &[usize]) -> Result<FillDown> {
        for &c in cols {
            table.col(c)?;
        }
        Ok(FillDown {
            table: table.clone(),
            cols: cols.to_vec(),
            c: 0,
            at: 0,
            above: None,
            from: Vec::new(),
            cells: 0,
        })
    }
}

impl Work for FillDown {
    fn step(&mut self) -> Result<bool> {
        let Some(&col) = self.cols.get(self.c) else {
            return Ok(true);
        };
        if self.from.is_empty() {
            self.from = crate::filled(self.table.base, u32::MAX)?;
        }
        let c = self.table.cols[col].clone();
        let to = (self.at + CHUNK).min(self.table.rows());
        for i in self.at..to {
            let id = self.table.id(i);
            if !c.blank(id) {
                self.above = Some(id as u32);
            } else if let Some(a) = self.above {
                self.from[id] = a;
                self.cells += 1;
            }
        }
        self.at = to;
        if to == self.table.rows() {
            let from = std::mem::take(&mut self.from);
            let mut made = TextCol::default();
            for (k, old) in c.text.chunks.iter().enumerate() {
                let f = &from[k * CHUNK..k * CHUNK + old.rows()];
                if f.iter().all(|&x| x == u32::MAX) {
                    made.chunks.push(old.clone());
                    continue;
                }
                let mut b = ChunkBuilder::default();
                for (i, &x) in f.iter().enumerate() {
                    let t = if x == u32::MAX {
                        old.get(i)
                    } else {
                        c.text.get(x as usize)
                    };
                    if let Some(t) = t {
                        b.push(i, t)?;
                    }
                }
                made.chunks.push(Rc::new(b.seal(old.rows())));
            }
            self.table = self.table.with_col(col, Column::new(made));
            self.above = None;
            self.at = 0;
            self.c += 1;
        }
        Ok(self.c == self.cols.len())
    }

    fn progress(&self) -> f32 {
        across(self.c, self.cols.len(), self.at, self.table.rows())
    }

    fn finish(self: Box<Self>) -> Result<(Output, u64)> {
        Ok((Output::Table(self.table), self.cells))
    }
}

/// How [`Split`] cuts a cell.
pub enum Cut {
    At(Vec<u8>),
    /// After these many characters (ascending).
    Places(Vec<u32>),
}

/// [`Work`] that cuts a column into new ones, added at the end.
pub struct Split {
    table: Table,
    col: usize,
    cut: Cut,
    made: Vec<TextCol>,
    at: usize,
    cells: Bits,
}

impl Split {
    pub fn new(table: &Table, col: usize, cut: Cut, parts: usize) -> Result<Split> {
        table.col(col)?;
        let ok = match &cut {
            Cut::At(s) => !s.is_empty(),
            Cut::Places(p) => p.is_sorted() && p.len() < parts,
        };
        if !ok || parts == 0 || parts > 50 || table.cols.len() + parts > crate::MAX_COLS {
            return Err(Error::BadOptions);
        }
        Ok(Split {
            cells: Bits::new(table.base)?,
            table: table.clone(),
            col,
            cut,
            made: vec![TextCol::default(); parts],
            at: 0,
        })
    }
}

impl Work for Split {
    fn step(&mut self) -> Result<bool> {
        if let Some(c) = self.table.cols[self.col].text.chunks.get(self.at) {
            let parts = self.made.len();
            let mut out: Vec<ChunkBuilder> = (0..parts).map(|_| ChunkBuilder::default()).collect();
            for i in 0..c.rows() {
                let Some(mut t) = c.get(i) else { continue };
                let whole = t.len();
                let mut done = 0;
                for (k, b) in out.iter_mut().enumerate() {
                    let last = k + 1 == parts;
                    let n = match &self.cut {
                        _ if last => None,
                        Cut::At(s) => find(t, s, 0).map(|n| (n, s.len())),
                        Cut::Places(p) => p.get(k).map(|&to| {
                            let mut n = 0;
                            while done < to && n < t.len() {
                                n += char_len(&t[n..]);
                                done += 1;
                            }
                            (n, 0)
                        }),
                    };
                    match n {
                        Some((n, skip)) => {
                            if n > 0 {
                                b.push(i, &t[..n])?;
                            }
                            t = &t[n + skip..];
                        }
                        None => {
                            if !t.is_empty() {
                                b.push(i, t)?;
                            }
                            if t.len() < whole {
                                self.cells.set(self.at * CHUNK + i);
                            }
                            break;
                        }
                    }
                    // Nothing left past the last place: the rest is missing.
                    if t.is_empty() && matches!(self.cut, Cut::Places(_)) {
                        break;
                    }
                }
            }
            for (m, b) in self.made.iter_mut().zip(&mut out) {
                m.chunks.push(Rc::new(b.seal(c.rows())));
            }
        }
        self.at += 1;
        Ok(self.at * CHUNK >= self.table.base)
    }

    fn progress(&self) -> f32 {
        part(self.at * CHUNK, self.table.base)
    }

    fn finish(self: Box<Self>) -> Result<(Output, u64)> {
        let n = self.table.count(&self.cells);
        let mut t = self.table;
        t.cols
            .extend(self.made.into_iter().map(|c| Rc::new(Column::new(c))));
        Ok((Output::Table(t), n))
    }
}

/// [`Work`] that joins columns' texts into a new one, added at the end.
pub struct Merge {
    table: Table,
    cols: Vec<usize>,
    between: Vec<u8>,
    skip: bool,
    made: TextCol,
}

impl Merge {
    pub fn new(table: &Table, cols: &[usize], between: &[u8], skip: bool) -> Result<Merge> {
        for &c in cols {
            table.col(c)?;
        }
        if cols.is_empty() || table.cols.len() >= crate::MAX_COLS {
            return Err(Error::BadOptions);
        }
        Ok(Merge {
            table: table.clone(),
            cols: cols.to_vec(),
            between: between.to_vec(),
            skip,
            made: TextCol::default(),
        })
    }
}

impl Work for Merge {
    fn step(&mut self) -> Result<bool> {
        let k = self.made.chunks.len();
        let n = (self.table.base - k * CHUNK).min(CHUNK);
        let mut b = ChunkBuilder::default();
        for i in 0..n {
            let r = k * CHUNK + i;
            let mut any = false;
            let mut first = true;
            for &c in &self.cols {
                let t = self.table.cols[c].text.get(r).unwrap_or_default();
                any |= !t.is_empty();
                if self.skip && t.is_empty() {
                    continue;
                }
                let out = b.bytes();
                out.try_reserve(t.len() + self.between.len())
                    .map_err(|_| Error::NoMemory)?;
                if !first {
                    out.extend_from_slice(&self.between);
                }
                out.extend_from_slice(t);
                first = false;
            }
            if any {
                b.end(i)?;
            } else {
                // Blanks alone make a blank, not a row of separators.
                let extra = if self.skip {
                    0
                } else {
                    self.between.len() * (self.cols.len() - 1)
                };
                let out = b.bytes();
                out.truncate(out.len() - extra);
            }
        }
        if n > 0 {
            self.made.chunks.push(Rc::new(b.seal(n)));
        }
        Ok(self.made.chunks.len() * CHUNK >= self.table.base)
    }

    fn progress(&self) -> f32 {
        part(self.made.chunks.len() * CHUNK, self.table.base)
    }

    fn finish(self: Box<Self>) -> Result<(Output, u64)> {
        let n = self.table.rows() as u64;
        let mut t = self.table;
        t.cols.push(Rc::new(Column::new(self.made)));
        Ok((Output::Table(t), n))
    }
}

/// One corrected cell.
pub struct Edit {
    /// The row's id.
    pub row: u32,
    pub col: usize,
    /// [`hash::cell`] of what it must hold now.
    pub was: u64,
    pub text: Option<Vec<u8>>,
}

/// Corrects cells whose old text still matches; returns how many did.
/// Later edits of a cell see earlier ones.
pub fn set_cells(table: &Table, edits: &[Edit]) -> Result<(Table, u64)> {
    let mut t = table.clone();
    let mut n = 0;
    let shown = match &table.view {
        Some(v) => Some(crate::sort::mark(table.base, v)?),
        None => None,
    };
    // By chunk, so each is built again once.
    let mut by: std::collections::BTreeMap<(usize, usize), Vec<&Edit>> = Default::default();
    for e in edits {
        t.col(e.col)?;
        let row = e.row as usize;
        if row < t.base && shown.as_ref().is_none_or(|s| s.get(row)) {
            by.entry((e.col, row / CHUNK)).or_default().push(e);
        }
    }
    for ((c, k), list) in by {
        let old = t.cols[c].text.chunks[k].clone();
        let mut new: std::collections::BTreeMap<usize, Option<&[u8]>> = Default::default();
        for e in list {
            let i = e.row as usize % CHUNK;
            let now = new.get(&i).copied().unwrap_or_else(|| old.get(i));
            if hash::cell(now) == e.was {
                new.insert(i, e.text.as_deref());
                n += 1;
            }
        }
        if new.is_empty() {
            continue;
        }
        let mut b = ChunkBuilder::default();
        for i in 0..old.rows() {
            if let Some(x) = new.get(&i).copied().unwrap_or_else(|| old.get(i)) {
                b.push(i, x)?;
            }
        }
        let mut text = (*t.cols[c].text).clone();
        text.chunks[k] = Rc::new(b.seal(old.rows()));
        t = t.with_col(c, Column::new(text));
    }
    Ok((t, n))
}

/// Leaves out the rows with these ids.
pub fn drop_rows(table: &Table, ids: &[u32]) -> Result<(Table, u64)> {
    let gone = crate::sort::mark(table.base, ids)?;
    let mut v = room(table.rows())?;
    v.extend(
        (0..table.rows())
            .map(|i| table.id(i) as u32)
            .filter(|&i| !gone.get(i as usize)),
    );
    let n = table.rows() - v.len();
    Ok((table.with_view(v), n as u64))
}

/// A hash of the whole rows with these ids, to know them again.
pub fn rows_hash(table: &Table, ids: &[u32]) -> u64 {
    let mut h = hash::CHAIN;
    for &i in ids {
        for c in &table.cols {
            h = hash::chain(h, c.text.get(i as usize));
        }
    }
    h
}

/// [`Work`] that keeps one row of each group that is the same in `cols`.
pub struct Dedupe {
    table: Table,
    cols: Vec<usize>,
    last: bool,
    loose: bool,
    set: Interner,
    first: Vec<u32>,
    kept: Vec<u32>,
    at: usize,
}

impl Dedupe {
    pub fn new(table: &Table, cols: &[usize], last: bool, loose: bool) -> Result<Dedupe> {
        for &c in cols {
            table.col(c)?;
        }
        if cols.is_empty() {
            return Err(Error::BadOptions);
        }
        Ok(Dedupe {
            table: table.clone(),
            cols: cols.to_vec(),
            last,
            loose,
            set: Interner::new()?,
            first: Vec::new(),
            kept: Vec::new(),
            at: 0,
        })
    }
}

/// A cell as it is compared: by value where the column has one.
enum Same<'a> {
    Blank,
    Bits(u64),
    Text(std::borrow::Cow<'a, [u8]>),
}

fn same<'a>(c: &'a Column, r: usize, loose: bool) -> Same<'a> {
    if c.blank(r) {
        return Same::Blank;
    }
    if let Some(v) = c.values.as_ref().filter(|v| !v.problem.get(r)) {
        match &v.data {
            Data::Exact(v, _) | Data::Time(v) => return Same::Bits(v[r] as u64),
            Data::Approx(v) => return Same::Bits((v[r] + 0.0).to_bits()),
            Data::Date(v) => return Same::Bits(v[r] as u64),
            Data::Bool(v) => return Same::Bits(u64::from(v[r])),
            Data::Text => {}
        }
    }
    let t = c.text.get(r).unwrap_or_default();
    if !loose {
        return Same::Text(t.into());
    }
    let mut low = Vec::new();
    fold(trim(t), &mut low);
    if low.is_empty() {
        Same::Blank
    } else {
        Same::Text(low.into())
    }
}

fn row_hash(t: &Table, cols: &[usize], r: usize, loose: bool) -> u64 {
    cols.iter()
        .fold(0, |h, &c| match same(&t.cols[c], r, loose) {
            Same::Blank => hash::mix(h, 1),
            Same::Bits(b) => hash::mix(hash::mix(h, 2), b),
            Same::Text(t) => hash::bytes(hash::mix(h, 3), &t),
        })
}

fn rows_same(t: &Table, cols: &[usize], a: usize, b: usize, loose: bool) -> bool {
    cols.iter().all(|&c| {
        let c = &t.cols[c];
        match (same(c, a, loose), same(c, b, loose)) {
            (Same::Blank, Same::Blank) => true,
            (Same::Bits(a), Same::Bits(b)) => a == b,
            (Same::Text(a), Same::Text(b)) => a == b,
            _ => false,
        }
    })
}

impl Work for Dedupe {
    fn step(&mut self) -> Result<bool> {
        let n = self.table.rows();
        let to = (self.at + CHUNK).min(n);
        let (t, cols, loose) = (&self.table, &self.cols, self.loose);
        for i in self.at..to {
            let id = t.id(if self.last { n - 1 - i } else { i });
            if self.set.full() {
                let first = &self.first;
                self.set
                    .grow(|k| row_hash(t, cols, first[k] as usize, loose))?;
            }
            let first = &self.first;
            let (_, new) = self.set.add(row_hash(t, cols, id, loose), |k| {
                rows_same(t, cols, first[k] as usize, id, loose)
            })?;
            if new {
                self.first.push(id as u32);
                self.kept.push(id as u32);
            }
        }
        self.at = to;
        Ok(to == n)
    }

    fn progress(&self) -> f32 {
        part(self.at, self.table.rows())
    }

    fn finish(mut self: Box<Self>) -> Result<(Output, u64)> {
        if self.last {
            self.kept.reverse();
        }
        let gone = self.table.rows() - self.kept.len();
        Ok((Output::Table(self.table.with_view(self.kept)), gone as u64))
    }
}

/// [`Work`] that looks for text, from a cell on, over the end and round.
pub struct Find {
    table: Table,
    cols: Vec<usize>,
    what: Vec<u8>,
    /// The next cell to look at, and how many are left.
    at: u64,
    left: u64,
    back: bool,
    found: Option<u64>,
}

impl Find {
    /// Starts at cell `from` (row × columns + column), itself included.
    pub fn new(table: &Table, cols: &[usize], what: &[u8], from: u64, back: bool) -> Result<Find> {
        for &c in cols {
            table.col(c)?;
        }
        let mut low = Vec::new();
        fold(what, &mut low);
        if low.is_empty() {
            return Err(Error::BadOptions);
        }
        let all = table.rows() as u64 * cols.len() as u64;
        Ok(Find {
            table: table.clone(),
            cols: cols.to_vec(),
            what: low,
            at: if all == 0 { 0 } else { from % all },
            left: all,
            back,
            found: None,
        })
    }
}

impl Work for Find {
    fn step(&mut self) -> Result<bool> {
        let all = self.table.rows() as u64 * self.cols.len() as u64;
        let mut low = Vec::new();
        for _ in 0..self.left.min(CHUNK as u64) {
            let n = self.cols.len() as u64;
            let (r, c) = ((self.at / n) as usize, (self.at % n) as usize);
            let id = self.table.id(r);
            if let Some(t) = self.table.cols[self.cols[c]].text.get(id) {
                fold(t, &mut low);
                if find(&low, &self.what, 0).is_some() {
                    self.found = Some(self.at);
                    return Ok(true);
                }
            }
            self.left -= 1;
            self.at = if self.back {
                self.at.checked_sub(1).unwrap_or(all - 1)
            } else {
                (self.at + 1) % all
            };
        }
        Ok(self.left == 0)
    }

    fn progress(&self) -> f32 {
        let all = self.table.rows() as u64 * self.cols.len() as u64;
        part(((all - self.left) >> 8) as usize, (all >> 8) as usize)
    }

    fn finish(self: Box<Self>) -> Result<(Output, u64)> {
        let s = match self.found {
            Some(at) => format!(
                "{{\"row\":{},\"col\":{}}}",
                at / self.cols.len() as u64,
                at % self.cols.len() as u64
            ),
            None => "null".into(),
        };
        Ok((Output::Json(s), u64::from(self.found.is_some())))
    }
}

/// [`Work`] that counts the cells a spreadsheet could run as formulas when
/// it opens a CSV.
pub struct Formulas {
    table: Table,
    c: usize,
    at: usize,
    n: u64,
}

impl Formulas {
    pub fn new(table: &Table) -> Formulas {
        Formulas {
            table: table.clone(),
            c: 0,
            at: 0,
            n: 0,
        }
    }
}

impl Work for Formulas {
    fn step(&mut self) -> Result<bool> {
        let Some(c) = self.table.cols.get(self.c) else {
            return Ok(true);
        };
        let to = (self.at + CHUNK).min(self.table.rows());
        for i in self.at..to {
            let id = self.table.id(i);
            if c.text.get(id).is_some_and(crate::csv::formula_like) {
                let read = c.values.as_ref().is_some_and(|v| {
                    v.spec.kind != Kind::Text && !v.blank.get(id) && !v.problem.get(id)
                });
                self.n += u64::from(!read);
            }
        }
        self.at = to;
        if to == self.table.rows() {
            self.at = 0;
            self.c += 1;
        }
        Ok(self.c >= self.table.cols.len())
    }

    fn progress(&self) -> f32 {
        part(self.c, self.table.cols.len())
    }

    fn finish(self: Box<Self>) -> Result<(Output, u64)> {
        Ok((Output::Json(self.n.to_string()), self.n))
    }
}

/// Cell flags in a window: the length is below them.
pub const FLAG_MISSING: u32 = 1 << 31;
pub const FLAG_PROBLEM: u32 = 1 << 30;
pub const FLAG_CUT: u32 = 1 << 29;

/// Rows `from..from + n` of some columns for the screen: for each cell a
/// `u32` of flags and length, then its text, cut at `most` bytes.
pub fn window(
    t: &Table,
    cols: &[usize],
    from: usize,
    n: usize,
    most: usize,
    out: &mut Vec<u8>,
) -> Result<()> {
    out.clear();
    let most = most.min(1 << 28);
    for i in from.min(t.rows())..from.saturating_add(n).min(t.rows()) {
        let id = t.id(i);
        for &c in cols {
            let c = t.col(c)?;
            let mut head = if c.problem(id) { FLAG_PROBLEM } else { 0 };
            let text = c.text.get(id);
            let shown = crate::text::cut(text.unwrap_or_default(), most);
            if text.is_none() {
                head |= FLAG_MISSING;
            } else if text.is_some_and(|t| t.len() > shown.len()) {
                head |= FLAG_CUT;
            }
            out.extend_from_slice(&(head | shown.len() as u32).to_le_bytes());
            out.extend_from_slice(shown);
        }
    }
    Ok(())
}

/// The same rows for a typed writer: for each cell a `u32` of its length
/// and, in the top byte, what it is (0 blank, 1 text, 2 number, 3 date,
/// 4 date and time, 5 yes or no, 6 a problem's text), then the text or the
/// canonical form.
pub fn typed(t: &Table, cols: &[usize], from: usize, n: usize, out: &mut Vec<u8>) -> Result<()> {
    out.clear();
    let mut canon = Vec::new();
    for i in from.min(t.rows())..from.saturating_add(n).min(t.rows()) {
        let id = t.id(i);
        for &c in cols {
            let c = t.col(c)?;
            let raw = c.text.get(id).unwrap_or_default();
            let (what, bytes): (u32, &[u8]) = if raw.is_empty() {
                (0, b"")
            } else if c.blank(id) {
                // A word read as blank (`N/A`) is still written.
                (1, raw)
            } else {
                match &c.values {
                    Some(v) if v.spec.kind != Kind::Text => {
                        if v.spec.canonical(raw, &mut canon) {
                            let k = match v.spec.kind {
                                Kind::Number => 2,
                                Kind::Date => 3,
                                Kind::DateTime => 4,
                                _ => 5,
                            };
                            (k, &canon)
                        } else {
                            (6, raw)
                        }
                    }
                    _ => (1, raw),
                }
            };
            if bytes.len() >= 1 << 24 {
                return Err(Error::TooLarge);
            }
            out.extend_from_slice(&(what << 24 | bytes.len() as u32).to_le_bytes());
            out.extend_from_slice(bytes);
        }
    }
    Ok(())
}
