//! Shared by the tests: a small generator, and tables to and from rows.
#![allow(dead_code)]

use std::rc::Rc;
use table::csv::{CsvOptions, Reader};
use table::{
    CHUNK, ChunkBuilder, Column, Data, Job, Output, ReadSpec, Table, TextCol, read::ReadAs,
};

pub struct Rng(pub u64);

impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    pub fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    pub fn pick<'a, T>(&mut self, of: &'a [T]) -> &'a T {
        &of[self.below(of.len())]
    }
}

pub type Rows = Vec<Vec<Option<Vec<u8>>>>;

pub fn cell(s: &str) -> Option<Vec<u8>> {
    Some(s.as_bytes().to_vec())
}

/// Rows with `-` for a missing cell.
pub fn rows(of: &[&[&str]]) -> Rows {
    of.iter()
        .map(|r| {
            r.iter()
                .map(|s| if *s == "\0" { None } else { cell(s) })
                .collect()
        })
        .collect()
}

pub fn table(rows: &Rows) -> Table {
    let width = rows.iter().map(Vec::len).max().unwrap_or(4);
    let cols = (0..width)
        .map(|c| {
            let mut t = TextCol::default();
            for part in rows.chunks(CHUNK) {
                let mut b = ChunkBuilder::default();
                for (i, r) in part.iter().enumerate() {
                    if let Some(Some(v)) = r.get(c) {
                        b.push(i, v).unwrap();
                    }
                }
                t.chunks.push(Rc::new(b.seal(part.len())));
            }
            Rc::new(Column::new(t))
        })
        .collect();
    Table {
        base: rows.len(),
        view: None,
        cols,
    }
}

pub fn back(t: &Table) -> Rows {
    (0..t.rows())
        .map(|i| {
            let id = t.id(i);
            t.cols
                .iter()
                .map(|c| c.text.get(id).map(<[u8]>::to_vec))
                .collect()
        })
        .collect()
}

pub fn read(bytes: &[u8], o: CsvOptions) -> Reader {
    let mut r = Reader::new(o).unwrap();
    r.feed(bytes, true).unwrap();
    r
}

pub fn typed(t: &Table, c: usize, s: ReadSpec) -> Table {
    Job::new(ReadAs::new(t, c, s).unwrap()).table().unwrap()
}

pub fn run(j: Job) -> (Table, u64) {
    match j.run().unwrap() {
        (Output::Table(t), n) => (t, n),
        _ => panic!("not a table"),
    }
}

pub fn json(j: Job) -> String {
    match j.run().unwrap() {
        (Output::Json(s), _) => s,
        _ => panic!("not JSON"),
    }
}

pub fn exact(t: &Table, c: usize) -> (Vec<i64>, u32) {
    match &t.cols[c].values.as_ref().unwrap().data {
        Data::Exact(v, s) => (v.clone(), *s),
        d => panic!("not exact: {d:?}"),
    }
}
