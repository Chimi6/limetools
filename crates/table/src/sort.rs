//! Stable sorting by several keys. Blanks are last in both directions, and
//! cells their column cannot read just before them.
//!
//! Text sorts by weights the host gives each character (from the browser's
//! own collator): letters first, then accents, then case, then the order
//! the rows had. Runs of digits compare as numbers.

use crate::column::{CHUNK, Table, TextCol};
use crate::distinct::{Distinct, DistinctWork, cluster};
use crate::hash::Map;
use crate::job::{Output, Work};
use crate::read::Data;
use crate::wire::Wire;
use crate::{Bits, Error, Result, room};
use std::cmp::Ordering;
use std::rc::Rc;

/// A character's place: letter (0: ignored), accent, case.
type Weight = [u32; 3];

/// Sequences that start with one character, longest first.
type Sequences = Vec<(String, Rc<[Weight]>)>;

/// The host's weights.
#[derive(Default, Debug)]
pub struct Weights {
    ascii: Vec<Option<Rc<[Weight]>>>,
    /// Longer sequences by their first character, longest first.
    more: Map<char, Sequences>,
    /// Bytes a letter takes in a key.
    wide: bool,
    digit: u32,
    top: u32,
}

impl Weights {
    /// A list of: a character or sequence (text), a `u32` count, and that
    /// many weights of three `u32`s. The entry for "0" places numbers.
    pub fn from_wire(w: &mut Wire) -> Result<Weights> {
        let mut out = Weights {
            ascii: vec![None; 128],
            ..Weights::default()
        };
        for _ in 0..w.count(8)? {
            let s = std::str::from_utf8(w.bytes()?).map_err(|_| Error::BadOptions)?;
            let n = w.count(12)?;
            let ws: Vec<Weight> = (0..n)
                .map(|_| Ok([w.u32()?, w.u32()?, w.u32()?]))
                .collect::<Result<_>>()?;
            for x in &ws {
                if x[0] > 60_000 {
                    return Err(Error::BadOptions);
                }
                out.top = out.top.max(x[0]);
            }
            if s == "0" {
                out.digit = ws.first().map_or(1, |x| x[0]);
            }
            let ws: Rc<[Weight]> = ws.into();
            let first = s.chars().next().ok_or(Error::BadOptions)?;
            if s.len() == 1 && s.is_ascii() {
                out.ascii[s.as_bytes()[0] as usize] = Some(ws);
            } else {
                out.more.entry(first).or_default().push((s.into(), ws));
            }
        }
        for v in out.more.values_mut() {
            v.sort_by_key(|x| std::cmp::Reverse(x.0.len()));
        }
        // 254 and 255 carry long digit counts and unknown characters.
        out.wide = out.top >= 253;
        Ok(out)
    }

    /// Hands each piece of `text` over: a letter's weights, or a digit run.
    fn walk(&self, text: &str, mut f: impl FnMut(Piece)) {
        let mut s = text;
        while let Some(c) = s.chars().next() {
            if c.is_ascii_digit() {
                let n = s
                    .bytes()
                    .position(|b| !b.is_ascii_digit())
                    .unwrap_or(s.len());
                f(Piece::Digits(&s.as_bytes()[..n]));
                s = &s[n..];
                continue;
            }
            let many = self
                .more
                .get(&c)
                .and_then(|v| v.iter().find(|(p, _)| s.starts_with(p.as_str())));
            if let Some((p, w)) = many {
                w.iter().for_each(|&w| f(Piece::Letter(w)));
                s = &s[p.len()..];
                continue;
            }
            let one = if c.is_ascii() {
                self.ascii[c as usize].as_ref()
            } else {
                None
            };
            match one {
                Some(w) => w.iter().for_each(|&w| f(Piece::Letter(w))),
                // Not weighed: after everything, by its number.
                None => f(Piece::Letter([self.top + 1, c as u32, 0])),
            }
            s = &s[if c.is_ascii() {
                1
            } else {
                cluster(s).min(c.len_utf8())
            }..];
        }
    }

    /// The letters of `text` as bytes that compare as the letters do.
    fn letters(&self, text: &str, out: &mut Vec<u8>) {
        let wide = self.wide;
        let mut push = |x: u32| {
            if wide {
                out.extend_from_slice(&(x as u16).to_be_bytes());
            } else {
                out.push(x as u8);
            }
        };
        self.walk(text, |p| match p {
            Piece::Letter([0, ..]) => {}
            Piece::Letter([a, ..]) => push(a),
            Piece::Digits(d) => {
                let d = &d[d.iter().take_while(|&&b| b == b'0').count()..];
                push(self.digit);
                // How many digits, then the digits: longer is larger.
                let mut n = d.len() as u32;
                while n >= 254 {
                    push(254);
                    n -= 254;
                }
                push(n);
                d.iter().for_each(|&b| push(u32::from(b - b'0') + 1));
            }
        });
    }

    /// Accents (`level` 1) or case (2).
    fn level(&self, text: &str, level: usize, out: &mut Vec<u32>) {
        out.clear();
        self.walk(text, |p| match p {
            Piece::Letter(w) => out.push(w[level]),
            Piece::Digits(_) => out.push(0),
        });
    }

    /// Compares two texts in full.
    pub fn compare(&self, a: &str, b: &str) -> Ordering {
        let (mut x, mut y) = (Vec::new(), Vec::new());
        self.letters(a, &mut x);
        self.letters(b, &mut y);
        x.cmp(&y).then_with(|| self.finer(a, b))
    }

    fn finer(&self, a: &str, b: &str) -> Ordering {
        if a == b {
            return Ordering::Equal;
        }
        let (mut x, mut y) = (Vec::new(), Vec::new());
        for level in [1, 2] {
            self.level(a, level, &mut x);
            self.level(b, level, &mut y);
            let o = x.cmp(&y);
            if o != Ordering::Equal {
                return o;
            }
        }
        Ordering::Equal
    }
}

enum Piece<'a> {
    Letter(Weight),
    Digits(&'a [u8]),
}

/// One key.
pub struct Key {
    pub col: usize,
    pub desc: bool,
    /// For a column sorted as text; `None` sorts by bytes.
    pub weights: Option<Rc<Weights>>,
}

/// Key bytes kept beside each text while sorting.
const HEAD: usize = 16;

/// A text in the order: the first bytes of its key, and where the rest is.
#[derive(Clone, Copy)]
struct Entry {
    head: [u64; 2],
    /// Which text (a value's number).
    n: u32,
}

/// Sorts different texts: runs, then merges, a bounded piece a step.
struct TextSort {
    weights: Option<Rc<Weights>>,
    text: Rc<TextCol>,
    /// A row id for each text.
    ids: Vec<u32>,
    entries: Vec<Entry>,
    spare: Vec<Entry>,
    /// Key bytes past the head, by text; joined for all.
    tails: Vec<u8>,
    ends: Vec<u32>,
    run: usize,
    /// Merging: start of the pair, and places in it.
    pair: usize,
    a: usize,
    b: usize,
}

const RUN: usize = 1 << 14;

impl TextSort {
    fn str_of(&self, n: u32) -> std::borrow::Cow<'_, str> {
        String::from_utf8_lossy(self.text.get(self.ids[n as usize] as usize).unwrap_or(b""))
    }

    fn tail(&self, n: u32) -> &[u8] {
        let n = n as usize;
        let from = if n == 0 { 0 } else { self.ends[n - 1] as usize };
        &self.tails[from..self.ends[n] as usize]
    }

    fn cmp(&self, a: Entry, b: Entry) -> Ordering {
        a.head
            .cmp(&b.head)
            .then_with(|| self.tail(a.n).cmp(self.tail(b.n)))
            .then_with(|| match &self.weights {
                Some(w) => w.finer(&self.str_of(a.n), &self.str_of(b.n)),
                None => Ordering::Equal,
            })
    }

    /// Makes the keys of up to a quarter chunk of texts and sorts them.
    fn keys(&mut self) -> Result<bool> {
        let from = self.entries.len();
        let to = (from + RUN).min(self.ids.len());
        let mut key = Vec::new();
        for n in from..to {
            key.clear();
            let t = self.text.get(self.ids[n] as usize).unwrap_or_default();
            match &self.weights {
                Some(w) => w.letters(&String::from_utf8_lossy(t), &mut key),
                None => key.extend_from_slice(t),
            }
            let mut head = [0u8; HEAD];
            let k = key.len().min(HEAD);
            head[..k].copy_from_slice(&key[..k]);
            // Letters are never 0, so padding sorts first. Bytes may be: the
            // length settles those.
            self.tails
                .try_reserve(key.len() - k + 1)
                .map_err(|_| Error::NoMemory)?;
            self.tails.extend_from_slice(&key[k..]);
            if self.weights.is_none() && k < HEAD {
                self.tails.push(k as u8);
            }
            self.ends
                .push(u32::try_from(self.tails.len()).map_err(|_| Error::TooLarge)?);
            self.entries.push(Entry {
                head: std::array::from_fn(|w| {
                    head[w * 8..w * 8 + 8]
                        .iter()
                        .fold(0, |x, &b| x << 8 | u64::from(b))
                }),
                n: n as u32,
            });
        }
        let mut part = std::mem::take(&mut self.entries);
        part[from..].sort_by(|a, b| self.cmp(*a, *b));
        self.entries = part;
        Ok(to == self.ids.len())
    }

    /// Merges up to a chunk of entries; true when all are in order.
    fn merge(&mut self) -> bool {
        let n = self.entries.len();
        if self.run >= n {
            return true;
        }
        let mut left = CHUNK;
        while left > 0 {
            let mid = (self.pair + self.run).min(n);
            let end = (self.pair + 2 * self.run).min(n);
            while left > 0 && (self.a < mid || self.b < end) {
                let first = self.b >= end
                    || self.a < mid
                        && self.cmp(self.entries[self.b], self.entries[self.a]) != Ordering::Less;
                let at = if first { &mut self.a } else { &mut self.b };
                self.spare.push(self.entries[*at]);
                *at += 1;
                left -= 1;
            }
            if self.a < mid || self.b < end {
                return false;
            }
            self.pair = end;
            if end == n {
                std::mem::swap(&mut self.entries, &mut self.spare);
                self.spare.clear();
                self.pair = 0;
                self.run *= 2;
            }
            self.a = self.pair;
            self.b = (self.pair + self.run).min(n);
            if self.run >= n {
                return true;
            }
        }
        false
    }
}

enum Stage {
    /// Starts the next key, last first.
    Next,
    Values(DistinctWork),
    Text(Box<TextSort>, Distinct, bool),
    /// Works out the rank of each text, neighbours that compare equal
    /// sharing one.
    Rank {
        sort: Box<TextSort>,
        found: Distinct,
        ranks: Vec<u32>,
        at: usize,
        last: u32,
    },
    Numbers(Vec<u64>),
    Radix {
        keys: Vec<(u64, u32)>,
        spare: Vec<(u64, u32)>,
        shift: u32,
        counts: Vec<u32>,
        at: usize,
        placing: bool,
    },
    Done,
}

/// [`Work`] that sorts a table.
pub struct Sort {
    table: Table,
    keys: Vec<Key>,
    /// The order so far, as ids.
    order: Vec<u32>,
    /// Rows of the current key: with a value, problems, blanks.
    split: [Vec<u32>; 3],
    stage: Stage,
    left: usize,
    ticks: f32,
}

const DIGIT: u32 = 11;
/// Rows moved in one step of a radix pass.
const MOVE: usize = 1 << 19;

impl Sort {
    pub fn new(table: &Table, keys: Vec<Key>) -> Result<Sort> {
        for k in &keys {
            table.col(k.col)?;
        }
        if keys.len() > 64 {
            return Err(Error::BadOptions);
        }
        let mut order = room(table.rows())?;
        order.extend((0..table.rows()).map(|i| table.id(i) as u32));
        Ok(Sort {
            left: keys.len(),
            keys,
            order,
            table: table.clone(),
            split: Default::default(),
            stage: Stage::Next,
            ticks: 0.0,
        })
    }

    /// Puts the rows of the current key back together.
    fn join(&mut self, sorted: impl Iterator<Item = u32>) {
        self.order.clear();
        self.order.extend(sorted);
        for part in &mut self.split[1..] {
            self.order.append(part);
        }
        self.split[0].clear();
        self.ticks = 0.0;
        self.stage = Stage::Next;
    }

    fn radix(&self, keys: Vec<(u64, u32)>) -> Result<Stage> {
        Ok(Stage::Radix {
            spare: crate::filled(keys.len(), (0, 0))?,
            keys,
            shift: 0,
            counts: vec![0; 1 << DIGIT],
            at: 0,
            placing: false,
        })
    }
}

impl Work for Sort {
    fn step(&mut self) -> Result<bool> {
        self.ticks += 1.0;
        match std::mem::replace(&mut self.stage, Stage::Done) {
            Stage::Done => return Ok(true),
            Stage::Next => {
                if self.left == 0 {
                    return Ok(true);
                }
                self.left -= 1;
                let key = &self.keys[self.left];
                let c = self.table.cols[key.col].clone();
                for s in &mut self.split {
                    s.clear();
                }
                self.split[0]
                    .try_reserve(self.order.len())
                    .map_err(|_| Error::NoMemory)?;
                for &id in &self.order {
                    let r = id as usize;
                    let k = if c.blank(r) {
                        2
                    } else {
                        usize::from(c.problem(r))
                    };
                    self.split[k].push(id);
                }
                let typed = c
                    .values
                    .as_ref()
                    .is_some_and(|v| !matches!(v.data, Data::Text));
                self.stage = if typed {
                    Stage::Numbers(room(self.split[0].len())?)
                } else {
                    let rows = self.table.with_view(self.split[0].clone());
                    Stage::Values(DistinctWork::new(&rows, key.col, None)?.with_codes()?)
                };
            }
            Stage::Numbers(mut made) => {
                let key = &self.keys[self.left];
                let rows = &self.split[0];
                let to = (made.len() + 4 * CHUNK).min(rows.len());
                let v = self.table.cols[key.col]
                    .values
                    .as_ref()
                    .ok_or(Error::BadOptions)?;
                let flip = if key.desc { u64::MAX } else { 0 };
                const SIGN: u64 = 1 << 63;
                for &id in &rows[made.len()..to] {
                    let r = id as usize;
                    let k = match &v.data {
                        Data::Exact(v, _) | Data::Time(v) => v[r] as u64 ^ SIGN,
                        Data::Date(v) => i64::from(v[r]) as u64 ^ SIGN,
                        Data::Bool(v) => u64::from(v[r]),
                        Data::Approx(v) => {
                            // −0 is 0; negative numbers count down.
                            let b = (v[r] + 0.0).to_bits();
                            if b & SIGN != 0 { !b } else { b | SIGN }
                        }
                        Data::Text => 0,
                    };
                    made.push(k ^ flip);
                }
                if made.len() < rows.len() {
                    self.stage = Stage::Numbers(made);
                } else {
                    let mut keys = room(made.len())?;
                    keys.extend(made.into_iter().zip(rows.iter().copied()));
                    self.stage = self.radix(keys)?;
                }
            }
            Stage::Values(mut w) => {
                if !w.step()? {
                    self.stage = Stage::Values(w);
                    return Ok(false);
                }
                let (Output::Distinct(d), _) = Box::new(w).finish()? else {
                    return Err(Error::BadOptions);
                };
                let key = &self.keys[self.left];
                let n = d.len();
                let mut spare = Vec::new();
                spare.try_reserve(n).map_err(|_| Error::NoMemory)?;
                self.stage = Stage::Text(
                    Box::new(TextSort {
                        weights: key.weights.clone(),
                        text: self.table.cols[key.col].text.clone(),
                        ids: d.first.clone(),
                        entries: room(n)?,
                        spare,
                        tails: Vec::new(),
                        ends: room(n)?,
                        run: RUN,
                        pair: 0,
                        a: 0,
                        b: RUN.min(n),
                    }),
                    d,
                    false,
                );
            }
            Stage::Text(mut t, d, keyed) => {
                if !keyed {
                    let keyed = t.keys()?;
                    self.stage = Stage::Text(t, d, keyed);
                    return Ok(false);
                }
                if !t.merge() {
                    self.stage = Stage::Text(t, d, true);
                    return Ok(false);
                }
                self.stage = Stage::Rank {
                    ranks: crate::filled(d.len(), 0u32)?,
                    sort: t,
                    found: d,
                    at: 0,
                    last: 0,
                };
            }
            Stage::Rank {
                sort,
                found,
                mut ranks,
                at,
                mut last,
            } => {
                let e = &sort.entries;
                let to = (at + CHUNK).min(e.len());
                for i in at..to {
                    if i > 0 && sort.cmp(e[i - 1], e[i]) != Ordering::Equal {
                        last += 1;
                    }
                    ranks[e[i].n as usize] = last;
                }
                if to < e.len() {
                    self.stage = Stage::Rank {
                        sort,
                        found,
                        ranks,
                        at: to,
                        last,
                    };
                    return Ok(false);
                }
                let flip = if self.keys[self.left].desc {
                    u64::MAX
                } else {
                    0
                };
                let codes = found.codes.ok_or(Error::BadOptions)?;
                let rows = &self.split[0];
                let mut keys = room(rows.len())?;
                keys.extend(
                    codes
                        .iter()
                        .zip(rows)
                        .map(|(&k, &id)| (u64::from(ranks[k as usize]) ^ flip, id)),
                );
                self.stage = self.radix(keys)?;
            }
            Stage::Radix {
                mut keys,
                mut spare,
                mut shift,
                mut counts,
                mut at,
                mut placing,
            } => {
                let n = keys.len();
                let to = (at + MOVE).min(n);
                let digit = |k: u64| (k >> shift) as usize & ((1 << DIGIT) - 1);
                if !placing {
                    for k in &keys[at..to] {
                        counts[digit(k.0)] += 1;
                    }
                    at = to;
                    if to == n {
                        at = 0;
                        if counts.iter().any(|&c| c as usize == n) {
                            // One digit everywhere: nothing to move.
                            shift += DIGIT;
                            counts.fill(0);
                        } else {
                            let mut sum = 0;
                            for c in &mut counts {
                                let here = *c;
                                *c = sum;
                                sum += here;
                            }
                            placing = true;
                        }
                    }
                } else {
                    for k in &keys[at..to] {
                        let c = &mut counts[digit(k.0)];
                        spare[*c as usize] = *k;
                        *c += 1;
                    }
                    at = to;
                    if to == n {
                        std::mem::swap(&mut keys, &mut spare);
                        at = 0;
                        shift += DIGIT;
                        placing = false;
                        counts.fill(0);
                    }
                }
                if shift >= 64 || n == 0 {
                    self.join(keys.into_iter().map(|k| k.1));
                } else {
                    self.stage = Stage::Radix {
                        keys,
                        spare,
                        shift,
                        counts,
                        at,
                        placing,
                    };
                }
            }
        }
        Ok(false)
    }

    fn progress(&self) -> f32 {
        let keys = self.keys.len().max(1) as f32;
        let done = (self.keys.len() - self.left) as f32;
        // How many steps a key takes depends on the data: close in on it.
        let chunks = self.table.rows() as f32 / CHUNK as f32;
        let here = self.ticks / (self.ticks + chunks + 4.0);
        ((done - 1.0).max(0.0) + here) / keys
    }

    fn finish(self: Box<Self>) -> Result<(Output, u64)> {
        let moved = (0..self.order.len())
            .filter(|&i| self.order[i] as usize != self.table.id(i))
            .count();
        Ok((
            Output::Table(self.table.with_view(self.order)),
            moved as u64,
        ))
    }
}

/// Marks the rows of `ids` in a bitmap over ids.
pub(crate) fn mark(base: usize, ids: &[u32]) -> Result<Bits> {
    let mut b = Bits::new(base)?;
    ids.iter().for_each(|&i| b.set(i as usize));
    Ok(b)
}
