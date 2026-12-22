//! One row for each different key, with what the rows behind it come to.
//!
//! Sums of exact columns are exact. Cells a column's type cannot read are
//! left out of its figures, and can be counted beside them
//! ([`Figure::Unread`]).

use crate::column::{CHUNK, Chunk, ChunkBuilder, Column, Table, TextCol};
use crate::date::{civil, days, iso_date};
use crate::distinct::Interner;
use crate::hash;
use crate::job::{Output, Work, part};
use crate::number::{decimal, fifteen, mean};
use crate::read::Data;
use crate::text::{fold, trim};
use crate::{Error, Result, filled, room};
use std::rc::Rc;

/// What part of a date a key takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    /// The whole cell.
    All,
    Year,
    Quarter,
    Month,
    /// ISO 8601: from Monday, `2026-W05`.
    Week,
    Day,
}

impl Part {
    pub fn from_code(c: u8) -> Option<Part> {
        use Part::*;
        [All, Year, Quarter, Month, Week, Day]
            .get(c as usize)
            .copied()
    }
}

/// What is worked out for each group.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Figure {
    /// Rows.
    Rows,
    /// Cells that are not blank.
    Filled,
    Sum,
    Average,
    /// The cell with the smallest number or earliest date, as written.
    Least,
    Most,
    /// Different values.
    Different,
    /// Cells the column's type cannot read.
    Unread,
}

impl Figure {
    pub fn from_code(c: u8) -> Option<Figure> {
        use Figure::*;
        [Rows, Filled, Sum, Average, Least, Most, Different, Unread]
            .get(c as usize)
            .copied()
    }

    fn needs_values(self) -> bool {
        use Figure::*;
        matches!(self, Sum | Average | Least | Most)
    }
}

const NONE: u32 = u32::MAX;
/// The most columns a key across may make.
pub const MAX_ACROSS: usize = 5000;

/// The start of an ISO week's name: the year its Thursday is in, and which
/// week of it.
fn week(day: i32) -> (i32, i32) {
    // 1970-01-01 was a Thursday.
    let thursday = day - (day + 3).rem_euclid(7) + 3;
    let (y, _, _) = civil(thursday);
    let first = days(y, 1, 1).unwrap_or(thursday);
    (y, (thursday - first) / 7 + 1)
}

/// A date cell's day; `None` when the column has no dates or can't read it.
fn day(c: &Column, r: usize) -> Option<i32> {
    let v = c.values.as_ref()?;
    if v.blank.get(r) || v.problem.get(r) {
        return None;
    }
    match &v.data {
        Data::Date(d) => Some(d[r]),
        Data::Time(t) => Some(t[r].div_euclid(86_400_000) as i32),
        _ => None,
    }
}

fn name(day: i32, part: Part, out: &mut Vec<u8>) {
    let (y, m, _) = civil(day);
    let s = match part {
        Part::Year => format!("{y:04}"),
        Part::Quarter => format!("{y:04}-Q{}", (m - 1) / 3 + 1),
        Part::Month => format!("{y:04}-{m:02}"),
        Part::Week => {
            let (y, w) = week(day);
            format!("{y:04}-W{w:02}")
        }
        Part::Day | Part::All => {
            iso_date(day, out);
            return;
        }
    };
    out.extend_from_slice(s.as_bytes());
}

/// Rows with the same cells in some columns have the same number.
struct Keys {
    cols: Vec<(usize, Part)>,
    loose: bool,
    set: Interner,
    /// The id of the first row of each.
    first: Vec<u32>,
    codes: Vec<u32>,
}

/// A key cell as two numbers, or its text.
enum Is<'a> {
    Blank,
    Value(i64),
    Text(std::borrow::Cow<'a, [u8]>),
}

/// `loose`: text without regard to case and outer spaces.
fn is<'a>(c: &'a Column, part: Part, r: usize, loose: bool) -> Is<'a> {
    if c.blank(r) {
        return Is::Blank;
    }
    if part != Part::All
        && let Some(d) = day(c, r)
    {
        let (y, m, _) = civil(d);
        return Is::Value(match part {
            Part::Year => i64::from(y),
            Part::Quarter => i64::from(y) * 4 + i64::from((m - 1) / 3),
            Part::Month => i64::from(y) * 12 + i64::from(m - 1),
            Part::Week => {
                let (y, w) = week(d);
                i64::from(y) * 60 + i64::from(w)
            }
            _ => i64::from(d),
        });
    }
    if let Some(v) = c.values.as_ref().filter(|v| !v.problem.get(r)) {
        match &v.data {
            Data::Exact(v, _) | Data::Time(v) => return Is::Value(v[r]),
            Data::Approx(v) => return Is::Value((v[r] + 0.0).to_bits() as i64),
            Data::Date(v) => return Is::Value(i64::from(v[r])),
            Data::Bool(v) => return Is::Value(i64::from(v[r])),
            Data::Text => {}
        }
    }
    let t = c.text.get(r).unwrap_or_default();
    if !loose {
        return Is::Text(t.into());
    }
    let mut low = Vec::new();
    fold(trim(t), &mut low);
    if low.is_empty() {
        Is::Blank
    } else {
        Is::Text(low.into())
    }
}

impl Keys {
    fn new(t: &Table, cols: Vec<(usize, Part)>, loose: bool) -> Result<Keys> {
        for &(c, _) in &cols {
            t.col(c)?;
        }
        Ok(Keys {
            cols,
            loose,
            set: Interner::new()?,
            first: Vec::new(),
            codes: room(t.rows())?,
        })
    }

    fn row(&mut self, t: &Table, r: usize) -> Result<()> {
        let (cols, loose) = (&self.cols, self.loose);
        let h = cols
            .iter()
            .fold(0, |h, &(c, p)| match is(&t.cols[c], p, r, loose) {
                Is::Blank => hash::mix(h, 1),
                Is::Value(v) => hash::mix(hash::mix(h, 2), v as u64),
                Is::Text(s) => hash::bytes(hash::mix(h, 3), &s),
            });
        let first = &self.first;
        let (k, new) = self.set.add(h, |k| {
            let o = first[k] as usize;
            cols.iter().all(|&(c, p)| {
                match (is(&t.cols[c], p, r, loose), is(&t.cols[c], p, o, loose)) {
                    (Is::Blank, Is::Blank) => true,
                    (Is::Value(a), Is::Value(b)) => a == b,
                    (Is::Text(a), Is::Text(b)) => a == b,
                    _ => false,
                }
            })
        })?;
        if new {
            self.first.push(r as u32);
        }
        self.codes.push(k as u32);
        Ok(())
    }
}

/// A figure in the making, for every group (and every key across).
struct Running {
    n: Vec<u32>,
    exact: Vec<i128>,
    /// A compensated sum, for columns that are not exact.
    sum: Vec<(f64, f64)>,
    best: Vec<u32>,
    seen: Option<Interner>,
    /// The group and row of each different value seen.
    seen_at: Vec<(u32, u32)>,
}

/// [`Work`] that groups. Groups come in the order they first appear: one
/// column for each key, with the first row's text (or the date's part), then
/// one for each figure. With `across`, each figure has a column for each
/// different value of that column instead, in the order they appear, and
/// one over all of them when `total`. `loose`: keys that differ only in case
/// and outer spaces are one, called as the first is, without the spaces.
pub struct Group {
    table: Table,
    by: Keys,
    across: Option<Keys>,
    total: bool,
    figures: Vec<(Figure, usize)>,
    at: usize,
    f: usize,
    now: Option<Running>,
    /// The figure is worked out, and is being written.
    writing: bool,
    /// Finished columns, and the one that is being written.
    made: Vec<TextCol>,
    text: TextCol,
    keys: Vec<TextCol>,
    unread: u64,
}

impl Group {
    pub fn new(
        t: &Table,
        by: Vec<(usize, Part)>,
        across: Option<(usize, Part)>,
        total: bool,
        figures: Vec<(Figure, usize)>,
        loose: bool,
    ) -> Result<Group> {
        for &(f, c) in &figures {
            if f != Figure::Rows {
                let c = t.col(c)?;
                let some = c
                    .values
                    .as_ref()
                    .is_some_and(|v| !matches!(v.data, Data::Text | Data::Bool(_)));
                let dates = c
                    .values
                    .as_ref()
                    .is_some_and(|v| matches!(v.data, Data::Date(_) | Data::Time(_)));
                if f.needs_values()
                    && (!some || (dates && matches!(f, Figure::Sum | Figure::Average)))
                {
                    return Err(Error::BadOptions);
                }
            }
        }
        if figures.len() > 1000 {
            return Err(Error::TooLarge);
        }
        Ok(Group {
            by: Keys::new(t, by, loose)?,
            across: across.map(|a| Keys::new(t, vec![a], loose)).transpose()?,
            table: t.clone(),
            total: total && across.is_some(),
            figures,
            at: 0,
            f: 0,
            now: None,
            writing: false,
            made: Vec::new(),
            text: TextCol::default(),
            keys: Vec::new(),
            unread: 0,
        })
    }

    fn wide(&self) -> usize {
        self.across.as_ref().map_or(1, |a| a.first.len())
    }

    /// Slots for each group: its values across, and the total.
    fn slots(&self) -> usize {
        self.wide() + usize::from(self.total)
    }

    fn begin(&self, f: Figure, c: usize) -> Result<Running> {
        let n = self
            .by
            .first
            .len()
            .checked_mul(self.slots())
            .ok_or(Error::TooLarge)?;
        let exact = f.needs_values()
            && matches!(
                self.table.cols[c].values.as_ref().map(|v| &v.data),
                Some(Data::Exact(..))
            );
        let sums = matches!(f, Figure::Sum | Figure::Average);
        Ok(Running {
            n: filled(n, 0)?,
            exact: filled(if sums && exact { n } else { 0 }, 0)?,
            sum: filled(if sums && !exact { n } else { 0 }, (0.0, 0.0))?,
            best: filled(
                if matches!(f, Figure::Least | Figure::Most) {
                    n
                } else {
                    0
                },
                NONE,
            )?,
            seen: if f == Figure::Different {
                Some(Interner::new()?)
            } else {
                None
            },
            seen_at: Vec::new(),
        })
    }

    fn rows(&mut self, r: &mut Running, f: Figure, c: usize, to: usize) -> Result<()> {
        let (slots, wide) = (self.slots(), self.wide());
        for i in self.at..to {
            let id = self.table.id(i);
            let g = self.by.codes[i] as usize * slots;
            let one = g + self.across.as_ref().map_or(0, |a| a.codes[i] as usize);
            let all = if self.total { g + wide } else { one };
            for k in [one, all].into_iter().take(1 + usize::from(self.total)) {
                if f == Figure::Rows {
                    r.n[k] += 1;
                    continue;
                }
                let col = &self.table.cols[c];
                if col.blank(id) {
                    continue;
                }
                if f == Figure::Filled {
                    r.n[k] += 1;
                    continue;
                }
                if f == Figure::Different {
                    let h = match is(col, Part::All, id, false) {
                        Is::Value(v) => hash::mix(hash::mix(k as u64, 2), v as u64),
                        Is::Text(s) => hash::bytes(hash::mix(k as u64, 3), &s),
                        Is::Blank => continue,
                    };
                    let at = &r.seen_at;
                    let Some(set) = &mut r.seen else { continue };
                    let (_, new) = set.add(h, |x| {
                        let (g, o) = at[x];
                        g as usize == k
                            && match (
                                is(col, Part::All, id, false),
                                is(col, Part::All, o as usize, false),
                            ) {
                                (Is::Value(a), Is::Value(b)) => a == b,
                                (Is::Text(a), Is::Text(b)) => a == b,
                                _ => false,
                            }
                    })?;
                    if new {
                        r.seen_at.push((k as u32, id as u32));
                        r.n[k] += 1;
                    }
                    continue;
                }
                let Some(v) = &col.values else { continue };
                if v.problem.get(id) {
                    if f == Figure::Unread {
                        r.n[k] += 1;
                    } else if k == one {
                        self.unread += 1;
                    }
                    continue;
                }
                if f == Figure::Unread {
                    continue;
                }
                r.n[k] += 1;
                if matches!(f, Figure::Sum | Figure::Average) {
                    match &v.data {
                        Data::Exact(v, _) => r.exact[k] += i128::from(v[id]),
                        Data::Approx(v) => {
                            // Neumaier's sum.
                            let (s, lost) = &mut r.sum[k];
                            let x = v[id];
                            let t = *s + x;
                            *lost += if s.abs() >= x.abs() {
                                (*s - t) + x
                            } else {
                                (x - t) + *s
                            };
                            *s = t;
                        }
                        _ => {}
                    }
                    continue;
                }
                let was = r.best[k];
                let better = was == NONE || {
                    let was = was as usize;
                    let o = match &v.data {
                        Data::Exact(v, _) | Data::Time(v) => v[id].cmp(&v[was]),
                        Data::Date(v) => v[id].cmp(&v[was]),
                        Data::Approx(v) => v[id].total_cmp(&v[was]),
                        _ => std::cmp::Ordering::Equal,
                    };
                    if f == Figure::Least {
                        o.is_lt()
                    } else {
                        o.is_gt()
                    }
                };
                if better {
                    r.best[k] = id as u32;
                }
            }
        }
        Ok(())
    }

    /// The next chunk of a figure's column `s`.
    fn write(&self, r: &Running, f: Figure, c: usize, s: usize) -> Result<Rc<Chunk>> {
        let slots = self.slots();
        let v = self.table.cols.get(c).and_then(|c| c.values.as_ref());
        let mark = v.map_or(b'.', |v| v.spec.mark);
        chunk(self.by.first.len(), self.text.chunks.len(), |g, out| {
            let k = g * slots + s;
            let n = r.n[k];
            let from = out.len();
            match f {
                // Nobody met here: blank, not nought.
                Figure::Rows | Figure::Filled | Figure::Different | Figure::Unread
                    if n == 0 && self.across.is_some() =>
                {
                    return false;
                }
                Figure::Rows | Figure::Filled | Figure::Different | Figure::Unread => {
                    out.extend_from_slice(n.to_string().as_bytes());
                    return true;
                }
                _ if n == 0 => return false,
                Figure::Least | Figure::Most => {
                    let t = self.table.cols[c].text.get(r.best[k] as usize);
                    out.extend_from_slice(t.unwrap_or_default());
                    return true;
                }
                Figure::Sum | Figure::Average => match v.map(|v| &v.data) {
                    Some(Data::Exact(_, scale)) => {
                        let s = if f == Figure::Sum {
                            fixed(r.exact[k], *scale, v.map_or(0, |v| v.decimals))
                        } else {
                            mean(r.exact[k], *scale, u64::from(n)).unwrap_or_default()
                        };
                        out.extend_from_slice(s.as_bytes());
                    }
                    _ => {
                        let x = r.sum[k].0 + r.sum[k].1;
                        let x = if f == Figure::Sum {
                            x
                        } else {
                            x / f64::from(n)
                        };
                        out.extend_from_slice(fifteen(x).as_bytes());
                    }
                },
            }
            if mark != b'.' {
                for b in &mut out[from..] {
                    if *b == b'.' {
                        *b = mark;
                    }
                }
            }
            true
        })
    }

    /// The next chunk of a key's column.
    fn write_key(&self, k: usize) -> Result<Rc<Chunk>> {
        let (c, p) = self.by.cols[k];
        let col = &self.table.cols[c];
        chunk(self.by.first.len(), self.text.chunks.len(), |g, out| {
            let id = self.by.first[g] as usize;
            if col.blank(id) {
                return false;
            }
            match day(col, id).filter(|_| p != Part::All) {
                Some(d) => name(d, p, out),
                None => {
                    let t = col.text.get(id).unwrap_or_default();
                    let t = if self.by.loose { trim(t) } else { t };
                    if t.is_empty() {
                        return false;
                    }
                    out.extend_from_slice(t);
                }
            }
            true
        })
    }

    /// Whether the column being written has all its chunks.
    fn full(&self) -> bool {
        self.text.chunks.len() * CHUNK >= self.by.first.len()
    }
}

/// `m × 10^−scale` with at least as many decimals as its column was written
/// with: `1204.50`.
fn fixed(m: i128, scale: u32, decimals: u32) -> String {
    let mut s = decimal(m, scale);
    if decimals > 0 {
        let have = s.find('.').map_or(0, |i| s.len() - i - 1);
        if have == 0 {
            s.push('.');
        }
        s.extend(std::iter::repeat_n(
            '0',
            (decimals as usize).saturating_sub(have),
        ));
    }
    s
}

/// The `k`-th chunk of a column of `rows` cells.
fn chunk(
    rows: usize,
    k: usize,
    mut cell: impl FnMut(usize, &mut Vec<u8>) -> bool,
) -> Result<Rc<Chunk>> {
    let mut b = ChunkBuilder::default();
    let from = k * CHUNK;
    let n = CHUNK.min(rows - from);
    for i in 0..n {
        if cell(from + i, b.bytes()) {
            b.end(i)?;
        }
    }
    Ok(Rc::new(b.seal(n)))
}

impl Work for Group {
    fn step(&mut self) -> Result<bool> {
        let rows = self.table.rows();
        let to = (self.at + CHUNK).min(rows);
        if self.by.codes.len() < rows {
            for i in self.at..to {
                let id = self.table.id(i);
                self.by.row(&self.table, id)?;
                if let Some(a) = &mut self.across {
                    a.row(&self.table, id)?;
                    if a.first.len() > MAX_ACROSS {
                        return Err(Error::TooLarge);
                    }
                }
            }
            self.at = if to == rows { 0 } else { to };
            return Ok(false);
        }
        let Some(&(f, c)) = self.figures.get(self.f) else {
            // The keys come last, when everything else is known to fit.
            if self.keys.len() == self.by.cols.len() {
                return Ok(true);
            }
            if !self.full() {
                let made = self.write_key(self.keys.len())?;
                self.text.chunks.push(made);
            }
            if self.full() {
                self.keys.push(std::mem::take(&mut self.text));
            }
            return Ok(self.keys.len() == self.by.cols.len());
        };
        if self.by.first.len().saturating_mul(self.slots()) > 200_000_000
            || self.by.cols.len() + self.figures.len() * self.slots() > crate::MAX_COLS
        {
            return Err(Error::TooLarge);
        }
        let mut r = match self.now.take() {
            Some(r) => r,
            None => self.begin(f, c)?,
        };
        if !self.writing {
            self.rows(&mut r, f, c, to)?;
            self.at = to;
            self.writing = to == rows;
            self.now = Some(r);
            return Ok(false);
        }
        let first = self.by.cols.len();
        let done = |g: &Group| g.made.len() - g.f * g.slots();
        if done(self) < self.slots() {
            if !self.full() {
                let made = self.write(&r, f, c, done(self))?;
                self.text.chunks.push(made);
            }
            if self.full() {
                self.made.push(std::mem::take(&mut self.text));
            }
        }
        if done(self) < self.slots() {
            self.now = Some(r);
            return Ok(false);
        }
        self.writing = false;
        self.at = 0;
        self.f += 1;
        Ok(self.f == self.figures.len() && first == 0)
    }

    fn progress(&self) -> f32 {
        let n = self.figures.len() + 1;
        let done = if self.by.codes.len() < self.table.rows() {
            0
        } else {
            self.f + 1
        };
        (done as f32 + part(self.at, self.table.rows())) / n as f32
    }

    fn finish(self: Box<Self>) -> Result<(Output, u64)> {
        let mut cols = self.keys;
        cols.extend(self.made);
        let t = Table {
            base: self.by.first.len(),
            view: None,
            cols: cols.into_iter().map(|c| Rc::new(Column::new(c))).collect(),
        };
        Ok((Output::Table(t), self.unread))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weeks_as_iso_counts_them() {
        for (y, m, d, want) in [
            (2026, 1, 1, "2026-W01"),
            (2025, 12, 29, "2026-W01"),
            (2025, 12, 28, "2025-W52"),
            (2027, 1, 3, "2026-W53"),
            (2027, 1, 4, "2027-W01"),
            (2021, 1, 3, "2020-W53"),
            (2024, 12, 30, "2025-W01"),
        ] {
            let mut out = Vec::new();
            name(days(y, m, d).unwrap(), Part::Week, &mut out);
            assert_eq!(out, want.as_bytes(), "{y}-{m}-{d}");
        }
    }

    #[test]
    fn sums_keep_their_decimals() {
        assert_eq!(fixed(12045, 1, 2), "1204.50");
        assert_eq!(fixed(-1, 0, 2), "-1.00");
        assert_eq!(fixed(5, 0, 0), "5");
        assert_eq!(fixed(0, 0, 3), "0.000");
        assert_eq!(fixed(12345, 3, 2), "12.345");
    }
}
