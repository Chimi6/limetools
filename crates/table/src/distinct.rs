//! The different values of a column.

use crate::column::{CHUNK, Column, Table, TextCol};
use crate::hash;
use crate::job::{Output, Work, part};
use crate::{Error, Result, filled};
use std::rc::Rc;

/// Finds equal things by hash: open addressing over the place of each
/// thing's first appearance, which the caller compares.
pub struct Interner {
    slots: Vec<u32>,
    /// The hash of each different thing.
    hashes: Vec<u32>,
    mask: usize,
}

const FREE: u32 = u32::MAX;

impl Interner {
    pub fn new() -> Result<Interner> {
        Ok(Interner {
            slots: filled(1024, FREE)?,
            hashes: Vec::new(),
            mask: 1023,
        })
    }

    pub fn len(&self) -> usize {
        self.hashes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.hashes.is_empty()
    }

    /// The number of the thing with this hash that `same` accepts, or a new
    /// number (`true`).
    pub fn add(&mut self, h: u64, mut same: impl FnMut(usize) -> bool) -> Result<(usize, bool)> {
        let h = hash::finish(h);
        let short = (h >> 32) as u32;
        let mut i = h as usize & self.mask;
        loop {
            let s = self.slots[i];
            if s == FREE {
                break;
            }
            if self.hashes[s as usize] == short && same(s as usize) {
                return Ok((s as usize, false));
            }
            i = (i + 1) & self.mask;
        }
        let n = self.hashes.len();
        self.hashes.try_reserve(1).map_err(|_| Error::NoMemory)?;
        self.hashes.push(short);
        self.slots[i] = n as u32;
        Ok((n, true))
    }

    /// Whether [`Interner::grow`] is due: call it before adding more.
    pub fn full(&self) -> bool {
        self.hashes.len() * 2 > self.slots.len()
    }

    /// Doubles the room; `of` gives each thing's hash again.
    pub fn grow(&mut self, mut of: impl FnMut(usize) -> u64) -> Result<()> {
        let n = self.slots.len() * 2;
        self.slots = filled(n, FREE)?;
        self.mask = n - 1;
        for k in 0..self.hashes.len() {
            let mut i = hash::finish(of(k)) as usize & self.mask;
            while self.slots[i] != FREE {
                i = (i + 1) & self.mask;
            }
            self.slots[i] = k as u32;
        }
        Ok(())
    }

    /// Looks without adding.
    pub fn get(&self, h: u64, mut same: impl FnMut(usize) -> bool) -> Option<usize> {
        let h = hash::finish(h);
        let short = (h >> 32) as u32;
        let mut i = h as usize & self.mask;
        while self.slots[i] != FREE {
            let s = self.slots[i] as usize;
            if self.hashes[s] == short && same(s) {
                return Some(s);
            }
            i = (i + 1) & self.mask;
        }
        None
    }
}

/// The different texts of a column, in the order they first appear (or the
/// commonest first), blanks left out.
pub struct Distinct {
    column: Rc<Column>,
    set: Interner,
    /// The id of a row with each value.
    pub first: Vec<u32>,
    pub counts: Vec<u32>,
    /// Which values are listed, commonest first; `None` for all in order.
    pub listed: Option<Vec<u32>>,
    /// Rows whose cell is blank.
    pub blanks: u64,
}

impl Distinct {
    pub fn len(&self) -> usize {
        self.first.len()
    }

    pub fn is_empty(&self) -> bool {
        self.first.is_empty()
    }

    pub fn listed(&self) -> usize {
        self.listed.as_ref().map_or(self.first.len(), Vec::len)
    }

    fn at(&self, k: usize) -> usize {
        self.listed.as_ref().map_or(k, |l| l[k] as usize)
    }

    pub fn value(&self, k: usize) -> &[u8] {
        self.column
            .text
            .get(self.first[self.at(k)] as usize)
            .unwrap_or_default()
    }

    pub fn count(&self, k: usize) -> u32 {
        self.counts[self.at(k)]
    }

    /// The place of `text` among all the values.
    pub fn find(&self, text: &[u8]) -> Option<usize> {
        self.set.get(hash::bytes(0, text), |k| {
            self.column.text.get(self.first[k] as usize) == Some(text)
        })
    }
}

/// [`Work`] that collects them.
pub struct DistinctWork {
    table: Table,
    d: Option<Distinct>,
    /// List only this many, commonest first.
    limit: Option<usize>,
    at: usize,
}

impl DistinctWork {
    pub fn new(table: &Table, col: usize, limit: Option<usize>) -> Result<DistinctWork> {
        Ok(DistinctWork {
            d: Some(Distinct {
                column: table.col(col)?.clone(),
                set: Interner::new()?,
                first: Vec::new(),
                counts: Vec::new(),
                listed: None,
                blanks: 0,
            }),
            table: table.clone(),
            limit,
            at: 0,
        })
    }
}

fn hash_of(text: &TextCol, id: u32) -> u64 {
    hash::bytes(0, text.get(id as usize).unwrap_or_default())
}

impl Work for DistinctWork {
    fn step(&mut self) -> Result<bool> {
        let d = self.d.as_mut().ok_or(Error::BadHandle)?;
        let text = d.column.text.clone();
        let to = (self.at + CHUNK).min(self.table.rows());
        for i in self.at..to {
            let id = self.table.id(i);
            let t = text.get(id).unwrap_or_default();
            if t.is_empty() {
                d.blanks += 1;
                continue;
            }
            if d.set.full() {
                let first = &d.first;
                d.set.grow(|k| hash_of(&text, first[k]))?;
            }
            let first = &d.first;
            let (k, new) = d.set.add(hash::bytes(0, t), |k| {
                text.get(first[k] as usize) == Some(t)
            })?;
            if new {
                d.first.push(id as u32);
                d.counts.push(0);
            }
            d.counts[k] += 1;
        }
        self.at = to;
        Ok(to == self.table.rows())
    }

    fn progress(&self) -> f32 {
        part(self.at, self.table.rows())
    }

    fn finish(mut self: Box<Self>) -> Result<(Output, u64)> {
        let mut d = self.d.take().ok_or(Error::BadHandle)?;
        if let Some(limit) = self.limit {
            let mut l: Vec<u32> = (0..d.first.len() as u32).collect();
            let key = |&k: &u32| (std::cmp::Reverse(d.counts[k as usize]), k);
            let limit = limit.min(l.len());
            if limit > 0 && limit < l.len() {
                l.select_nth_unstable_by_key(limit - 1, key);
            }
            l.truncate(limit);
            l.sort_unstable_by_key(key);
            d.listed = Some(l);
        }
        let n = d.len() as u64;
        Ok((Output::Distinct(d), n))
    }
}

/// The different characters of a column, each with the combining marks
/// that follow it: what the host needs to give every one its sorting weight.
pub struct Characters {
    table: Table,
    col: usize,
    seen: crate::hash::Map<Vec<u8>, ()>,
    ascii: [bool; 128],
    at: usize,
}

impl Characters {
    pub fn new(table: &Table, col: usize) -> Result<Characters> {
        table.col(col)?;
        Ok(Characters {
            table: table.clone(),
            col,
            seen: Default::default(),
            ascii: [false; 128],
            at: 0,
        })
    }
}

/// Combining marks that make one letter with the character before them.
pub(crate) fn combining(c: char) -> bool {
    matches!(c, '\u{300}'..='\u{36f}' | '\u{3099}' | '\u{309a}')
}

/// The length of the character at the start of `s` and its marks (3 at most).
pub(crate) fn cluster(s: &str) -> usize {
    let mut it = s.char_indices().skip(1);
    for _ in 0..4 {
        match it.next() {
            Some((_, c)) if combining(c) => {}
            Some((i, _)) => return i,
            None => return s.len(),
        }
    }
    it.next().map_or(s.len(), |(i, _)| i)
}

impl Work for Characters {
    fn step(&mut self) -> Result<bool> {
        if let Some(c) = self.table.cols[self.col].text.chunks.get(self.at) {
            c.tally(|t, _| {
                let Some(t) = t else { return };
                if t.is_ascii() {
                    for &b in t {
                        self.ascii[b as usize] = true;
                    }
                    return;
                }
                let s = String::from_utf8_lossy(t);
                let mut s = &s[..];
                while !s.is_empty() {
                    let n = cluster(s);
                    if n == 1 {
                        self.ascii[s.as_bytes()[0] as usize] = true;
                    } else if !self.seen.contains_key(&s.as_bytes()[..n])
                        && self.seen.len() < 200_000
                    {
                        self.seen.insert(s.as_bytes()[..n].to_vec(), ());
                    }
                    s = &s[n..];
                }
            });
        }
        self.at += 1;
        Ok(self.at * CHUNK >= self.table.base)
    }

    fn progress(&self) -> f32 {
        part(self.at * CHUNK, self.table.base)
    }

    fn finish(self: Box<Self>) -> Result<(Output, u64)> {
        let mut all: Vec<Vec<u8>> = (0u8..128)
            .filter(|&b| self.ascii[b as usize])
            .map(|b| vec![b])
            .chain(self.seen.into_keys())
            .collect();
        all.sort_unstable();
        let mut o = vec![b'['];
        for (i, c) in all.iter().enumerate() {
            if i > 0 {
                o.push(b',');
            }
            crate::text::json(c, &mut o);
        }
        o.push(b']');
        Ok((
            Output::Json(String::from_utf8(o).unwrap_or_default()),
            all.len() as u64,
        ))
    }
}
