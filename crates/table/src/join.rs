//! Looking up rows of one table in another, and one table's rows under
//! another's.
//!
//! A blank never matches a blank. Before anything is made, [`Check`] says
//! how many rows match, how many do not, and whether keys repeat on the
//! other side, so that nobody multiplies rows without knowing.

use crate::column::{CHUNK, ChunkBuilder, Column, Table, TextCol};
use crate::distinct::Interner;
use crate::hash;
use crate::job::{Output, Work, part};
use crate::number::{self, Digits};
use crate::read::{Data, Values};
use crate::text::{fold, trim};
use crate::{Bits, Error, Result, filled, room};
use std::fmt::Write;
use std::rc::Rc;

/// No row.
pub const NONE: u32 = u32::MAX;

/// How keys are compared, beyond the types of their columns.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Like {
    /// Without regard to case and outer spaces.
    pub loose: bool,
    /// Text of nothing but digits as the number it is: `00123` is `123`.
    pub numbers: bool,
}

impl Like {
    pub fn from_bits(b: u8) -> Like {
        Like {
            loose: b & 1 != 0,
            numbers: b & 2 != 0,
        }
    }
}

/// One pair of columns that must agree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum As {
    Text,
    Number,
    Moment,
    Bool,
}

fn compared(a: &Column, b: &Column, like: Like) -> As {
    let family = |c: &Column| match c.values.as_ref().map(|v| &v.data) {
        Some(Data::Exact(..) | Data::Approx(_)) => As::Number,
        Some(Data::Date(_) | Data::Time(_)) => As::Moment,
        Some(Data::Bool(_)) => As::Bool,
        _ => As::Text,
    };
    let (a, b) = (family(a), family(b));
    if a == b && a != As::Text {
        a
    } else if like.numbers
        && (a == As::Text || a == As::Number)
        && (b == As::Text || b == As::Number)
    {
        As::Number
    } else {
        As::Text
    }
}

/// `m × 10^exp` with no zero at the end of `m`.
fn put_number(mut m: i64, mut exp: i32, out: &mut Vec<u8>) {
    if m == 0 {
        exp = 0;
    }
    while m != 0 && m % 10 == 0 {
        m /= 10;
        exp += 1;
    }
    out.push(1);
    out.extend_from_slice(&m.to_le_bytes());
    out.extend_from_slice(&exp.to_le_bytes());
}

fn put_digits(d: &Digits, out: &mut Vec<u8>) {
    let is = |&x: &u8| x != b'0';
    let from = d.digits.iter().position(is).unwrap_or(d.digits.len());
    let to = d.digits.iter().rposition(is).map_or(from, |i| i + 1);
    let kept = &d.digits[from..to];
    let exp = i64::from(d.exp) - d.frac as i64 + (d.digits.len() - to) as i64;
    let exp = exp as i32;
    if kept.len() <= 18 {
        let m = kept.iter().fold(0i64, |m, &x| m * 10 + i64::from(x - b'0'));
        put_number(if d.neg { -m } else { m }, exp, out);
    } else {
        out.push(2);
        out.push(u8::from(d.neg));
        out.extend_from_slice(&(kept.len() as u32).to_le_bytes());
        out.extend_from_slice(kept);
        out.extend_from_slice(&exp.to_le_bytes());
    }
}

/// Digits, at most one point, at most a sign: no currency and no exponent,
/// which in a column of text are more likely part of a code.
fn bare(t: &[u8], d: &mut Digits) -> bool {
    let s = trim(t);
    let (neg, s) = match s.first() {
        Some(b'-') => (true, &s[1..]),
        _ => (false, s),
    };
    let points = s.iter().filter(|&&b| b == b'.').count();
    let ok = s.first().is_some_and(u8::is_ascii_digit)
        && s.last().is_some_and(u8::is_ascii_digit)
        && points <= 1
        && s.len() <= 400
        && s.iter().all(|&b| b == b'.' || b.is_ascii_digit());
    if ok {
        d.neg = neg;
        d.exp = 0;
        d.digits.clear();
        d.digits.extend(s.iter().filter(|&&b| b != b'.'));
        d.frac = s
            .iter()
            .position(|&b| b == b'.')
            .map_or(0, |i| s.len() - 1 - i);
    }
    ok
}

/// One key cell, added to `out`; false when it is blank.
fn put(c: &Column, r: usize, how: As, like: Like, d: &mut Digits, out: &mut Vec<u8>) -> bool {
    if c.blank(r) {
        return false;
    }
    let t = c.text.get(r).unwrap_or_default();
    let v = c.values.as_ref().filter(|v| !v.problem.get(r));
    match (how, v.map(|v| (&v.data, &v.spec))) {
        (As::Number, Some((Data::Exact(v, s), _))) => {
            put_number(v[r], -(*s as i32), out);
            return true;
        }
        (As::Number, Some((Data::Approx(_), spec))) => {
            if number::parse(t, spec.mark, spec.group, false, d).is_some() {
                put_digits(d, out);
                return true;
            }
        }
        (As::Number, _) => {
            if c.values
                .as_ref()
                .is_none_or(|v| matches!(v.data, Data::Text))
                && bare(t, d)
            {
                put_digits(d, out);
                return true;
            }
        }
        (As::Moment, Some((Data::Date(v), _))) => {
            out.push(4);
            out.extend_from_slice(&(i64::from(v[r]) * 86_400_000).to_le_bytes());
            return true;
        }
        (As::Moment, Some((Data::Time(v), _))) => {
            out.push(4);
            out.extend_from_slice(&v[r].to_le_bytes());
            return true;
        }
        (As::Bool, Some((Data::Bool(v), _))) => {
            out.push(if v[r] { 6 } else { 5 });
            return true;
        }
        _ => {}
    }
    out.push(3);
    let at = out.len();
    out.extend_from_slice(&[0; 4]);
    if like.loose {
        let mut low = Vec::new();
        fold(trim(t), &mut low);
        if low.is_empty() {
            return false;
        }
        out.extend_from_slice(&low);
    } else {
        out.extend_from_slice(t);
    }
    let n = (out.len() - at - 4) as u32;
    out[at..at + 4].copy_from_slice(&n.to_le_bytes());
    true
}

/// The other table's rows by key.
struct Index {
    like: Like,
    how: Vec<As>,
    set: Interner,
    /// The different keys' bytes, one after another.
    keys: Vec<u8>,
    ends: Vec<usize>,
    /// The first and last row (by place) with each key, and how many.
    head: Vec<u32>,
    tail: Vec<u32>,
    count: Vec<u32>,
    /// The next row with the same key; shared by nobody, one per row.
    next: Vec<u32>,
}

impl Index {
    fn new(left: &Table, right: &Table, on: &[(usize, usize)], like: Like) -> Result<Index> {
        let how = on
            .iter()
            .map(|&(a, b)| Ok(compared(left.col(a)?, right.col(b)?, like)))
            .collect::<Result<Vec<_>>>()?;
        Ok(Index {
            like,
            how,
            set: Interner::new()?,
            keys: Vec::new(),
            ends: Vec::new(),
            head: Vec::new(),
            tail: Vec::new(),
            count: Vec::new(),
            next: filled(right.rows(), NONE)?,
        })
    }

    /// The key of a row; false when some part of it is blank.
    fn key(&self, t: &Table, on: &[usize], id: usize, d: &mut Digits, out: &mut Vec<u8>) -> bool {
        out.clear();
        on.iter()
            .zip(&self.how)
            .all(|(&c, &how)| put(&t.cols[c], id, how, self.like, d, out))
    }

    fn stored(&self, k: usize) -> &[u8] {
        let from = if k == 0 { 0 } else { self.ends[k - 1] };
        &self.keys[from..self.ends[k]]
    }

    fn add(&mut self, key: &[u8], at: u32) -> Result<()> {
        let (keys, ends) = (&self.keys, &self.ends);
        let (k, new) = self.set.add(hash::bytes(0, key), |k| {
            let from = if k == 0 { 0 } else { ends[k - 1] };
            &keys[from..ends[k]] == key
        })?;
        if new {
            self.keys
                .try_reserve(key.len())
                .map_err(|_| Error::NoMemory)?;
            self.keys.extend_from_slice(key);
            self.ends.push(self.keys.len());
            self.head.push(at);
            self.tail.push(at);
            self.count.push(1);
        } else {
            self.next[self.tail[k] as usize] = at;
            self.tail[k] = at;
            self.count[k] += 1;
        }
        Ok(())
    }

    fn find(&self, key: &[u8]) -> Option<usize> {
        self.set.get(hash::bytes(0, key), |k| self.stored(k) == key)
    }
}

/// What a join will do, counted before it is done.
#[derive(Default)]
struct Tally {
    matched: u64,
    blank: u64,
    /// Rows when every match makes one.
    pairs: u64,
    /// Different keys that repeat on the other side and are met here.
    repeats: u64,
    most: u32,
    repeat_at: Vec<u32>,
    miss_at: Vec<u32>,
    /// For each other way to compare: rows it would match beyond these.
    others: Vec<(u64, Vec<(u32, u32)>)>,
}

const SAMPLES: usize = 5;

struct Probe {
    left: Table,
    right: Table,
    lefts: Vec<usize>,
    rights: Vec<usize>,
    /// The way asked for first, then others to compare it with.
    ways: Vec<Index>,
    built: usize,
    at: usize,
    /// Keys met.
    used: Bits,
    /// Each left row's key, when the join is to be made.
    hits: Option<Vec<u32>>,
    n: Tally,
}

impl Probe {
    fn new(
        left: &Table,
        right: &Table,
        on: &[(usize, usize)],
        ways: &[Like],
        keep: bool,
    ) -> Result<Probe> {
        if on.is_empty() || ways.is_empty() {
            return Err(Error::BadOptions);
        }
        Ok(Probe {
            lefts: on.iter().map(|x| x.0).collect(),
            rights: on.iter().map(|x| x.1).collect(),
            ways: ways
                .iter()
                .map(|&w| Index::new(left, right, on, w))
                .collect::<Result<_>>()?,
            n: Tally {
                others: vec![Default::default(); ways.len() - 1],
                ..Default::default()
            },
            hits: if keep { Some(room(left.rows())?) } else { None },
            left: left.clone(),
            right: right.clone(),
            built: 0,
            at: 0,
            used: Bits::default(),
        })
    }

    fn step(&mut self) -> Result<bool> {
        let mut key = Vec::new();
        let mut d = Digits::default();
        let rows = self.right.rows();
        if self.built < rows {
            let to = (self.built + CHUNK / self.ways.len()).min(rows);
            for w in &mut self.ways {
                for i in self.built..to {
                    if w.key(
                        &self.right,
                        &self.rights,
                        self.right.id(i),
                        &mut d,
                        &mut key,
                    ) {
                        w.add(&key, i as u32)?;
                    }
                }
            }
            self.built = to;
            return Ok(false);
        }
        if self.at == 0 {
            self.used = Bits::new(self.ways[0].head.len())?;
        }
        let to = (self.at + CHUNK).min(self.left.rows());
        let n = &mut self.n;
        for i in self.at..to {
            let id = self.left.id(i);
            let first = &self.ways[0];
            let whole = first.key(&self.left, &self.lefts, id, &mut d, &mut key);
            let hit = if whole { first.find(&key) } else { None };
            if let Some(h) = &mut self.hits {
                h.push(hit.map_or(NONE, |k| k as u32));
            }
            if let Some(k) = hit {
                n.matched += 1;
                let c = first.count[k];
                n.pairs += u64::from(c);
                if !self.used.get(k) {
                    self.used.set(k);
                    if c > 1 {
                        n.repeats += 1;
                        n.most = n.most.max(c);
                        if n.repeat_at.len() < SAMPLES {
                            n.repeat_at.push(first.head[k]);
                        }
                    }
                }
                continue;
            }
            if !whole {
                n.blank += 1;
                continue;
            }
            if n.miss_at.len() < SAMPLES {
                n.miss_at.push(i as u32);
            }
            for (w, o) in self.ways[1..].iter().zip(&mut n.others) {
                if w.key(&self.left, &self.lefts, id, &mut d, &mut key)
                    && let Some(k) = w.find(&key)
                {
                    o.0 += 1;
                    if o.1.len() < SAMPLES {
                        o.1.push((i as u32, w.head[k]));
                    }
                }
            }
        }
        self.at = to;
        Ok(to == self.left.rows())
    }

    fn progress(&self) -> f32 {
        part(self.built + self.at, self.right.rows() + self.left.rows())
    }

    /// Rows of the other table no row here met.
    fn unmet(&self) -> u64 {
        let w = &self.ways[0];
        let met: u64 = (0..w.count.len())
            .filter(|&k| self.used.get(k))
            .map(|k| u64::from(w.count[k]))
            .sum();
        self.right.rows() as u64 - met
    }
}

/// [`Work`] that only counts what a join would do (JSON).
pub struct Check(Probe);

impl Check {
    /// `ways`: how to compare, then other ways to count what they would add.
    pub fn new(left: &Table, right: &Table, on: &[(usize, usize)], ways: &[Like]) -> Result<Check> {
        Ok(Check(Probe::new(left, right, on, ways, false)?))
    }
}

impl Work for Check {
    fn step(&mut self) -> Result<bool> {
        self.0.step()
    }

    fn progress(&self) -> f32 {
        self.0.progress()
    }

    fn finish(self: Box<Self>) -> Result<(Output, u64)> {
        let p = self.0;
        let n = &p.n;
        let mut o = format!(
            "{{\"rows\":{},\"matched\":{},\"blank\":{},\"pairs\":{},\"repeats\":{},\"most\":{},\"unmet\":{},\"repeatAt\":{:?},\"missAt\":{:?},\"others\":[",
            p.left.rows(),
            n.matched,
            n.blank,
            n.pairs,
            n.repeats,
            n.most,
            p.unmet(),
            n.repeat_at,
            n.miss_at,
        );
        for (i, (more, at)) in n.others.iter().enumerate() {
            if i > 0 {
                o.push(',');
            }
            let _ = write!(o, "{{\"more\":{more},\"at\":[");
            for (j, (a, b)) in at.iter().enumerate() {
                let _ = write!(o, "{}[{a},{b}]", if j > 0 { "," } else { "" });
            }
            o.push_str("]}");
        }
        o.push_str("]}");
        Ok((Output::Json(o), p.n.matched))
    }
}

/// Which rows a join keeps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Keep {
    /// Every row here, blanks where nothing matches.
    Left,
    /// Only rows with a match.
    Inner,
    /// Only rows without one; nothing is brought.
    Unmatched,
    /// Every row here, then the other table's that nothing met.
    Full,
}

/// Columns made of another's cells, by id, with their values.
struct Gather {
    text: TextCol,
    values: Option<Values>,
}

impl Gather {
    fn new(c: &Column, rows: usize) -> Result<Gather> {
        let values = match &c.values {
            None => None,
            Some(v) => Some(Values {
                spec: v.spec.clone(),
                decimals: v.decimals,
                data: match &v.data {
                    Data::Text => Data::Text,
                    Data::Exact(_, s) => Data::Exact(room(rows)?, *s),
                    Data::Approx(_) => Data::Approx(room(rows)?),
                    Data::Date(_) => Data::Date(room(rows)?),
                    Data::Time(_) => Data::Time(room(rows)?),
                    Data::Bool(_) => Data::Bool(room(rows)?),
                },
                blank: Bits::new(rows)?,
                problem: Bits::new(rows)?,
            }),
        };
        Ok(Gather {
            text: TextCol::default(),
            values,
        })
    }

    /// The next chunk: `c`'s cell for each id, none for [`NONE`]; where the
    /// id is none, `other` may have one.
    fn chunk(&mut self, c: &Column, ids: &[u32], other: Option<(&Column, &[u32])>) -> Result<()> {
        let from = self.text.chunks.len() * CHUNK;
        let mut b = ChunkBuilder::default();
        for (i, &id) in ids.iter().enumerate() {
            let t = if id == NONE {
                other
                    .filter(|o| o.1[i] != NONE)
                    .and_then(|(c, l)| c.text.get(l[i] as usize))
            } else {
                c.text.get(id as usize)
            };
            if let Some(t) = t {
                b.push(i, t)?;
            }
        }
        self.text.chunks.push(Rc::new(b.seal(ids.len())));
        let (Some(v), Some(old)) = (&mut self.values, &c.values) else {
            return Ok(());
        };
        fn put<T: Copy + Default>(out: &mut Vec<T>, v: &[T], ids: &[u32]) {
            out.extend(
                ids.iter()
                    .map(|&i| v.get(i as usize).copied().unwrap_or_default()),
            );
        }
        match (&mut v.data, &old.data) {
            (Data::Exact(o, _), Data::Exact(v, _)) => put(o, v, ids),
            (Data::Time(o), Data::Time(v)) => put(o, v, ids),
            (Data::Approx(o), Data::Approx(v)) => put(o, v, ids),
            (Data::Date(o), Data::Date(v)) => put(o, v, ids),
            (Data::Bool(o), Data::Bool(v)) => put(o, v, ids),
            _ => {}
        }
        for (i, &id) in ids.iter().enumerate() {
            if id == NONE || old.blank.get(id as usize) {
                v.blank.set(from + i);
            } else if old.problem.get(id as usize) {
                v.problem.set(from + i);
            }
        }
        Ok(())
    }

    fn done(self) -> Column {
        Column {
            text: Rc::new(self.text),
            values: self.values.map(Rc::new),
        }
    }
}

/// [`Work`] that brings columns of another table to the rows here that
/// match. The columns here stay, shared; when a match may not make more
/// rows, so do the rows and their ids.
///
/// With [`Keep::Full`] the key columns take the other table's key in rows
/// that come from there, and lose their values: read them again.
pub struct Join {
    probe: Probe,
    keep: Keep,
    all: bool,
    take: Vec<usize>,
    most: usize,
    stage: Stage,
    grown: bool,
    /// With `grown`, a pair of ids for each row; else, for each id here, one there.
    lefts: Vec<u32>,
    rights: Vec<u32>,
    at: usize,
    c: usize,
    now: Option<Gather>,
    made: Vec<Rc<Column>>,
}

impl Join {
    /// `all`: a row for each match, else the first one's. More than `most`
    /// rows are refused with [`Error::TooLarge`] before they are made.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        left: &Table,
        right: &Table,
        on: &[(usize, usize)],
        like: Like,
        keep: Keep,
        all: bool,
        take: &[usize],
        most: usize,
    ) -> Result<Join> {
        for &c in take {
            right.col(c)?;
        }
        if left.cols.len() + take.len() > crate::MAX_COLS {
            return Err(Error::TooLarge);
        }
        Ok(Join {
            probe: Probe::new(left, right, on, &[like], true)?,
            keep,
            all: all && keep != Keep::Unmatched,
            take: if keep == Keep::Unmatched {
                Vec::new()
            } else {
                take.to_vec()
            },
            most: most.min(crate::MAX_ROWS),
            stage: Stage::Match,
            grown: false,
            lefts: Vec::new(),
            rights: Vec::new(),
            at: 0,
            c: 0,
            now: None,
            made: Vec::new(),
        })
    }

    fn start(&mut self) -> Result<()> {
        let p = &self.probe;
        let rows = p.left.rows() as u64;
        let matched = p.n.matched;
        let hits = if self.all { p.n.pairs } else { matched };
        let total = match self.keep {
            Keep::Left => hits + rows - matched,
            Keep::Inner => hits,
            Keep::Unmatched => rows - matched,
            Keep::Full => hits + rows - matched + p.unmet(),
        };
        if total > self.most as u64 {
            return Err(Error::TooLarge);
        }
        self.grown = self.keep == Keep::Full || hits > matched;
        if self.grown {
            self.lefts = room(total as usize)?;
            self.rights = room(total as usize)?;
        } else {
            self.rights = filled(p.left.base, NONE)?;
            self.lefts = room(total as usize)?;
        }
        Ok(())
    }

    /// Where the rows come from, a chunk of them at a time.
    fn pair(&mut self) -> bool {
        let p = &self.probe;
        let w = &p.ways[0];
        let hits = p.hits.as_deref().unwrap_or_default();
        let to = (self.at + CHUNK).min(hits.len());
        for (i, &k) in hits.iter().enumerate().take(to).skip(self.at) {
            let id = p.left.id(i) as u32;
            if k == NONE {
                match self.keep {
                    Keep::Inner => {}
                    _ if self.grown => {
                        self.lefts.push(id);
                        self.rights.push(NONE);
                    }
                    _ => self.lefts.push(id),
                }
                continue;
            }
            if self.keep == Keep::Unmatched {
                continue;
            }
            let mut at = w.head[k as usize];
            if !self.grown {
                self.lefts.push(id);
                self.rights[id as usize] = p.right.id(at as usize) as u32;
                continue;
            }
            while at != NONE {
                self.lefts.push(id);
                self.rights.push(p.right.id(at as usize) as u32);
                if !self.all {
                    break;
                }
                at = w.next[at as usize];
            }
        }
        self.at = to;
        if to < hits.len() {
            return false;
        }
        if self.keep == Keep::Full {
            // Rows never met: with a key nobody has here, or a blank one.
            let mut met = vec![false; p.right.rows()];
            for (k, &h) in w.head.iter().enumerate() {
                let mut at = if p.used.get(k) { h } else { NONE };
                while at != NONE {
                    met[at as usize] = true;
                    at = w.next[at as usize];
                }
            }
            for (i, _) in met.iter().enumerate().filter(|m| !*m.1) {
                self.lefts.push(NONE);
                self.rights.push(p.right.id(i) as u32);
            }
        }
        true
    }

    fn cols(&self) -> usize {
        self.take.len()
            + if self.grown {
                self.probe.left.cols.len()
            } else {
                0
            }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    Match,
    Pair,
    Columns,
}

impl Work for Join {
    fn step(&mut self) -> Result<bool> {
        match self.stage {
            Stage::Match => {
                if self.probe.step()? {
                    self.start()?;
                    self.stage = Stage::Pair;
                }
                Ok(false)
            }
            Stage::Pair => {
                if !self.pair() {
                    return Ok(false);
                }
                // The lookups are over: their memory goes to the columns.
                self.probe.hits = None;
                self.probe.ways.clear();
                self.stage = Stage::Columns;
                self.at = 0;
                Ok(self.cols() == 0)
            }
            Stage::Columns => {
                let left = if self.grown {
                    self.probe.left.cols.len()
                } else {
                    0
                };
                let own = self.c < left;
                let (from, ids) = if own {
                    (&self.probe.left.cols[self.c], &self.lefts)
                } else {
                    (
                        &self.probe.right.cols[self.take[self.c - left]],
                        &self.rights,
                    )
                };
                // A key of a row that comes from the other side.
                let key = self.probe.lefts.iter().position(|&c| c == self.c);
                let other = match key {
                    Some(k) if own && self.keep == Keep::Full => Some((
                        &*self.probe.right.cols[self.probe.rights[k]],
                        &self.rights[..],
                    )),
                    _ => None,
                };
                let mut g = match self.now.take() {
                    Some(g) => g,
                    None => {
                        let mut g = Gather::new(from, ids.len())?;
                        if other.is_some() {
                            g.values = None;
                        }
                        g
                    }
                };
                let to = (self.at + CHUNK).min(ids.len());
                if self.at < to {
                    let at = self.at..to;
                    g.chunk(from, &ids[at.clone()], other.map(|(c, l)| (c, &l[at])))?;
                }
                self.at = to;
                if to < ids.len() {
                    self.now = Some(g);
                    return Ok(false);
                }
                self.made.push(Rc::new(g.done()));
                self.at = 0;
                self.c += 1;
                Ok(self.c == self.cols())
            }
        }
    }

    fn progress(&self) -> f32 {
        match self.stage {
            Stage::Match => self.probe.progress() * 0.5,
            Stage::Pair => 0.5 + 0.1 * part(self.at, self.probe.left.rows()),
            Stage::Columns => {
                0.6 + 0.4 * crate::job::across(self.c, self.cols(), self.at, self.rights.len())
            }
        }
    }

    fn finish(self: Box<Self>) -> Result<(Output, u64)> {
        let matched = self.probe.n.matched;
        let left = &self.probe.left;
        let t = if self.grown {
            Table {
                base: self.rights.len(),
                view: None,
                cols: self.made,
            }
        } else {
            let mut t = if self.keep == Keep::Left {
                left.clone()
            } else {
                left.with_view(self.lefts)
            };
            t.cols.extend(self.made);
            t
        };
        Ok((Output::Table(t), matched))
    }
}

/// One table's rows for [`Stack`]: which of its columns goes under each of
/// the result's (or none).
pub struct Under {
    pub table: Table,
    pub from: Vec<Option<usize>>,
    /// What the added column says of its rows.
    pub label: Vec<u8>,
}

/// [`Work`] that puts tables' rows under the first one's, whose rows keep
/// their ids. New columns come after its own, then the labels. Columns
/// that get rows lose their values: read them again.
pub struct Stack {
    first: Table,
    label: Option<Vec<u8>>,
    under: Vec<Under>,
    cols: usize,
    base: usize,
    made: Vec<Rc<Column>>,
    now: TextCol,
}

impl Stack {
    pub fn new(
        first: &Table,
        under: Vec<Under>,
        extra: usize,
        label: Option<Vec<u8>>,
    ) -> Result<Stack> {
        let cols = first.cols.len() + extra;
        if cols + 1 > crate::MAX_COLS {
            return Err(Error::TooLarge);
        }
        let mut base = first.base;
        for u in &under {
            if u.from.len() != cols {
                return Err(Error::BadOptions);
            }
            for &c in u.from.iter().flatten() {
                u.table.col(c)?;
            }
            base += u.table.rows();
        }
        if base > crate::MAX_ROWS {
            return Err(Error::TooLarge);
        }
        Ok(Stack {
            first: first.clone(),
            cols: cols + usize::from(label.is_some()),
            label,
            under,
            base,
            made: Vec::new(),
            now: TextCol::default(),
        })
    }

    /// A row's cell in column `c`: `i` counts the first table's ids, then
    /// the others' rows.
    fn cell<'a>(&'a self, c: usize, i: usize, at: &mut (usize, usize)) -> Option<&'a [u8]> {
        let label = c + 1 == self.cols && self.label.is_some();
        if i < self.first.base {
            return if label {
                self.label.as_deref()
            } else {
                self.first.cols.get(c)?.text.get(i)
            };
        }
        // `at`: which table row `i` is in, and the row that one starts at.
        while i - at.1 >= self.under[at.0].table.rows() {
            at.1 += self.under[at.0].table.rows();
            at.0 += 1;
        }
        let u = &self.under[at.0];
        if label {
            return Some(&u.label);
        }
        u.table.cols[u.from[c]?].text.get(u.table.id(i - at.1))
    }
}

impl Work for Stack {
    fn step(&mut self) -> Result<bool> {
        if self.made.len() == self.cols {
            return Ok(true);
        }
        let c = self.made.len();
        let k = self.now.chunks.len();
        let from = k * CHUNK;
        let to = (from + CHUNK).min(self.base);
        if from < to {
            let own = self.first.cols.get(c);
            let chunk = match own {
                // Whole chunks of the first table are shared.
                Some(own) if to <= self.first.base => own.text.chunks[k].clone(),
                _ => {
                    let mut b = ChunkBuilder::default();
                    let mut at = (0, self.first.base);
                    for i in from..to {
                        if let Some(t) = self.cell(c, i, &mut at) {
                            b.push(i - from, t)?;
                        }
                    }
                    Rc::new(b.seal(to - from))
                }
            };
            self.now.chunks.push(chunk);
        }
        if to == self.base {
            let text = std::mem::take(&mut self.now);
            self.made.push(match self.first.cols.get(c) {
                Some(own) if self.base == self.first.base => own.clone(),
                _ => Rc::new(Column::new(text)),
            });
        }
        Ok(self.made.len() == self.cols)
    }

    fn progress(&self) -> f32 {
        crate::job::across(
            self.made.len(),
            self.cols,
            self.now.chunks.len() * CHUNK,
            self.base.max(1),
        )
    }

    fn finish(self: Box<Self>) -> Result<(Output, u64)> {
        let view = match &self.first.view {
            None => None,
            Some(v) => {
                let mut all = room(v.len() + self.base - self.first.base)?;
                all.extend_from_slice(v);
                all.extend(self.first.base as u32..self.base as u32);
                Some(Rc::new(all))
            }
        };
        let added = (self.base - self.first.base) as u64;
        Ok((
            Output::Table(Table {
                base: self.base,
                view,
                cols: self.made,
            }),
            added,
        ))
    }
}
