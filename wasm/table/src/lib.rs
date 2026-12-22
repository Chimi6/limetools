//! The table module as WebAssembly: C-ABI exports over the module's linear
//! memory, used by `table.js`.
//!
//! Options go in through the input buffer (`input(len) -> ptr`) as
//! little-endian fields (`crates/table/src/wire.rs`); answers come out in
//! the output buffer (`output_ptr`, `output_len`). Tables, readers, jobs,
//! writers and lists of different values are handles, freed with `release`.
//!
//! Every call that can fail returns a negative code: -1 bad handle, -2 bad
//! options, -3 bad program, -4 too large, -5 out of memory. Where memory
//! runs out in a place that cannot say so, the module traps, `refused()` is
//! then 1, and the instance must be dropped.
//!
//! There is no `unsafe` but the allocator's: the host reads and writes
//! memory through the pointers these return, and Rust only sees its own
//! `Vec`s.

mod heap;

use std::cell::RefCell;
use std::rc::Rc;
use table::csv::{CsvOptions, CsvOut, JsonOut, Reader, SheetOut, Writer, sniff as sniff_csv};
use table::distinct::{Characters, Distinct, DistinctWork};
use table::filter::Filter;
use table::group::{Figure, Group, Part};
use table::guess::{GuessWork, Hints};
use table::join::{Check, Join, Keep, Like, Stack, Under};
use table::ops::{self, Change, Cut, Dedupe, Edit, FillDown, Find, Formulas, Merge, Split};
use table::read::ReadAs;
use table::sort::{Key, Sort, Weights};
use table::stats::Stats;
use table::wire::Wire;
use table::{Error, Job, Output, ReadSpec, Result, Table};

#[global_allocator]
static HEAP: heap::Counting = heap::Counting;

const VERSION: &str = env!("CARGO_PKG_VERSION");

enum Out {
    Csv(Writer<CsvOut>),
    Json(Writer<JsonOut>),
    Sheet(Writer<SheetOut>),
}

enum Slot {
    Table(Table),
    Reader(Box<Reader>),
    Job(Job),
    Distinct(Rc<Distinct>),
    Writer(Box<Out>),
}

struct State {
    input: Vec<u8>,
    output: Vec<u8>,
    slots: Vec<Option<Slot>>,
    /// Cells or rows the last finished step changed.
    changed: u64,
}

thread_local! {
    static STATE: RefCell<State> = const { RefCell::new(State {
        input: Vec::new(), output: Vec::new(), slots: Vec::new(), changed: 0,
    }) };
}

fn code(e: Error) -> i32 {
    match e {
        Error::BadHandle => -1,
        Error::BadOptions => -2,
        Error::BadProgram => -3,
        Error::TooLarge => -4,
        Error::NoMemory => -5,
    }
}

impl State {
    fn add(&mut self, s: Slot) -> i32 {
        let k = match self.slots.iter().position(Option::is_none) {
            Some(k) => k,
            None => {
                self.slots.push(None);
                self.slots.len() - 1
            }
        };
        self.slots[k] = Some(s);
        k as i32 + 1
    }

    fn slot(&mut self, h: u32) -> Result<&mut Slot> {
        self.slots
            .get_mut((h as usize).wrapping_sub(1))
            .and_then(Option::as_mut)
            .ok_or(Error::BadHandle)
    }

    fn table(&mut self, h: u32) -> Result<Table> {
        match self.slot(h)? {
            Slot::Table(t) => Ok(t.clone()),
            _ => Err(Error::BadHandle),
        }
    }

    fn distinct(&mut self, h: u32) -> Result<Rc<Distinct>> {
        match self.slot(h)? {
            Slot::Distinct(d) => Ok(d.clone()),
            _ => Err(Error::BadHandle),
        }
    }

    fn options(&self, len: usize) -> Result<Vec<u8>> {
        Ok(self.input.get(..len).ok_or(Error::BadOptions)?.to_vec())
    }
}

fn call(f: impl FnOnce(&mut State) -> Result<i32>) -> i32 {
    STATE.with_borrow_mut(|s| f(s).unwrap_or_else(code))
}

/// Refuses what went past the memory limit, now that a piece is done.
fn within<T>(x: T) -> Result<T> {
    if heap::over() {
        Err(Error::NoMemory)
    } else {
        Ok(x)
    }
}

/// The input buffer, at least `len` bytes; null when there is no memory.
#[unsafe(no_mangle)]
pub extern "C" fn input(len: usize) -> *mut u8 {
    STATE.with_borrow_mut(|s| {
        if s.input.len() < len {
            let more = len - s.input.len();
            if s.input.try_reserve_exact(more).is_err() {
                return std::ptr::null_mut();
            }
            s.input.resize(len, 0);
        }
        s.input.as_mut_ptr()
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn output_ptr() -> *const u8 {
    STATE.with_borrow(|s| s.output.as_ptr())
}

#[unsafe(no_mangle)]
pub extern "C" fn output_len() -> usize {
    STATE.with_borrow(|s| s.output.len())
}

#[unsafe(no_mangle)]
pub extern "C" fn version_ptr() -> *const u8 {
    VERSION.as_ptr()
}

#[unsafe(no_mangle)]
pub extern "C" fn version_len() -> usize {
    VERSION.len()
}

/// Bytes in use.
#[unsafe(no_mangle)]
pub extern "C" fn used() -> usize {
    heap::used()
}

/// Work that uses more than this many bytes is refused with -5.
#[unsafe(no_mangle)]
pub extern "C" fn set_limit(bytes: usize) {
    heap::set_limit(bytes);
}

/// 1 when memory was refused since the last call. Works after a trap.
#[unsafe(no_mangle)]
pub extern "C" fn refused() -> u32 {
    u32::from(heap::refused())
}

/// Frees any handle.
#[unsafe(no_mangle)]
pub extern "C" fn release(h: u32) -> i32 {
    call(|s| {
        s.slot(h)?;
        s.slots[h as usize - 1] = None;
        Ok(0)
    })
}

/// How a CSV is written, from its first `len` bytes (JSON out). `whole`: it
/// has no more.
#[unsafe(no_mangle)]
pub extern "C" fn sniff(len: usize, whole: u32) -> i32 {
    call(|s| {
        let head = s.input.get(..len).ok_or(Error::BadOptions)?;
        s.output = sniff_csv(head, whole != 0).to_json().into_bytes();
        Ok(0)
    })
}

/// A CSV reader. `flags`: 1 a lone CR ends a row, 2 there is a header.
#[unsafe(no_mangle)]
pub extern "C" fn reader_new(
    separator: u32,
    quote: u32,
    flags: u32,
    skip: u32,
    max_rows: u32,
) -> i32 {
    call(|s| {
        let byte = |b: u32| u8::try_from(b).map_err(|_| Error::BadOptions);
        let r = Reader::new(CsvOptions {
            separator: byte(separator)?,
            quote: byte(quote)?,
            cr: flags & 1 != 0,
            header: flags & 2 != 0,
            skip,
            max_rows: max_rows.min(table::MAX_ROWS as u32),
        })?;
        Ok(s.add(Slot::Reader(Box::new(r))))
    })
}

/// Reads the first `len` bytes of the input.
#[unsafe(no_mangle)]
pub extern "C" fn reader_feed(h: u32, len: usize, last: u32) -> i32 {
    call(|s| {
        // Lent out of the state while the reader works on it.
        let input = std::mem::take(&mut s.input);
        let r = match s.slot(h) {
            Ok(Slot::Reader(r)) => match input.get(..len) {
                Some(piece) => r.feed(piece, last != 0),
                None => Err(Error::BadOptions),
            },
            _ => Err(Error::BadHandle),
        };
        s.input = input;
        r.map(|()| 0).and_then(within)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn reader_rows(h: u32) -> i32 {
    call(|s| match s.slot(h)? {
        Slot::Reader(r) => Ok(r.rows() as i32),
        _ => Err(Error::BadHandle),
    })
}

/// What the reader met, as JSON.
#[unsafe(no_mangle)]
pub extern "C" fn reader_notes(h: u32) -> i32 {
    call(|s| {
        let Slot::Reader(r) = s.slot(h)? else {
            return Err(Error::BadHandle);
        };
        let n = r.notes();
        let o = format!(
            "{{\"shortRows\":{},\"longRows\":{},\"blankLines\":{},\"strayQuotes\":{},\"nulBytes\":{},\"badUtf8\":{},\"bom\":{},\"lf\":{},\"crlf\":{},\"cr\":{},\"endAtEnd\":{},\"quoted\":{},\"unquoted\":{},\"needless\":{},\"cut\":{},\"shortAt\":{:?},\"longAt\":{:?},\"strayAt\":{:?}}}",
            n.short_rows,
            n.long_rows,
            n.blank_lines,
            n.stray_quotes,
            n.nul_bytes,
            n.bad_utf8.map_or(-1, |x| x as i64),
            n.bom,
            n.ends[0],
            n.ends[1],
            n.ends[2],
            n.end_at_end,
            n.quoted,
            n.unquoted,
            n.needless,
            n.cut,
            n.examples[0],
            n.examples[1],
            n.examples[2],
        );
        s.output = o.into_bytes();
        Ok(0)
    })
}

/// The header's cells: for each a `u32` length (all ones: missing) and text.
#[unsafe(no_mangle)]
pub extern "C" fn reader_names(h: u32) -> i32 {
    call(|s| {
        let Slot::Reader(r) = s.slot(h)? else {
            return Err(Error::BadHandle);
        };
        let mut o = Vec::new();
        for n in r.names() {
            let len = n.as_ref().map_or(u32::MAX, |n| n.len() as u32);
            o.extend_from_slice(&len.to_le_bytes());
            o.extend_from_slice(n.as_deref().unwrap_or_default());
        }
        let n = r.names().len() as i32;
        s.output = o;
        Ok(n)
    })
}

/// What was read so far (whole chunks), or everything after the last piece.
#[unsafe(no_mangle)]
pub extern "C" fn reader_table(h: u32) -> i32 {
    call(|s| {
        let Slot::Reader(r) = s.slot(h)? else {
            return Err(Error::BadHandle);
        };
        let t = r.table();
        Ok(s.add(Slot::Table(t)))
    })
}

fn usizes(v: Vec<u32>) -> Vec<usize> {
    v.into_iter().map(|x| x as usize).collect()
}

fn pairs(w: &mut Wire) -> Result<Vec<(usize, usize)>> {
    (0..w.count(8)?)
        .map(|_| Ok((w.u32()? as usize, w.u32()? as usize)))
        .collect()
}

fn job(s: &mut State, kind: u32, t: &Table, w: &mut Wire) -> Result<Job> {
    let text = |w: &mut Wire| w.bytes().map(<[u8]>::to_vec);
    Ok(match kind {
        // A column's reading.
        1 => {
            let c = w.u32()? as usize;
            Job::new(ReadAs::new(t, c, ReadSpec::from_wire(w)?)?)
        }
        2 => {
            let c = w.u32()? as usize;
            Job::new(GuessWork::new(t, c, Hints::from_wire(w)?)?)
        }
        // The program is the rest of the options.
        3 => {
            let n = w.u32()? as usize;
            Job::new(Filter::new(t, w.take(n)?)?)
        }
        4 => {
            let mut keys = Vec::new();
            for _ in 0..w.count(6)? {
                keys.push(Key {
                    col: w.u32()? as usize,
                    desc: w.u8()? != 0,
                    weights: if w.u8()? != 0 {
                        Some(Rc::new(Weights::from_wire(w)?))
                    } else {
                        None
                    },
                });
            }
            Job::new(Sort::new(t, keys)?)
        }
        // How many to list, commonest first; all ones for all, in order.
        5 => {
            let c = w.u32()? as usize;
            let n = w.u32()?;
            Job::new(DistinctWork::new(
                t,
                c,
                (n != u32::MAX).then_some(n as usize),
            )?)
        }
        6 => {
            let c = w.u32()? as usize;
            let d = s.distinct(w.u32()?)?;
            Job::new(Change::map(t, c, d, w.list()?)?)
        }
        7 => {
            let (last, loose) = (w.u8()? != 0, w.u8()? != 0);
            Job::new(Dedupe::new(t, &usizes(w.u32s()?), last, loose)?)
        }
        8 => {
            let (whole, case) = (w.u8()? != 0, w.u8()? != 0);
            let cols = usizes(w.u32s()?);
            let what = text(w)?;
            Job::new(Change::replace(t, &cols, &what, w.bytes()?, whole, case)?)
        }
        9 => {
            let inner = w.u8()? != 0;
            Job::new(Change::trim(t, &usizes(w.u32s()?), inner)?)
        }
        10 => {
            let c = w.u32()? as usize;
            let parts = w.u32()? as usize;
            let cut = if w.u8()? == 0 {
                Cut::At(text(w)?)
            } else {
                Cut::Places(w.u32s()?)
            };
            Job::new(Split::new(t, c, cut, parts)?)
        }
        11 => {
            let skip = w.u8()? != 0;
            let cols = usizes(w.u32s()?);
            Job::new(Merge::new(t, &cols, w.bytes()?, skip)?)
        }
        12 => {
            let above = w.u8()? != 0;
            let cols = usizes(w.u32s()?);
            let with = text(w)?;
            if above {
                Job::new(FillDown::new(t, &cols)?)
            } else {
                Job::new(Change::fill(t, &cols, &with)?)
            }
        }
        13 => {
            let (from, n) = (w.u32()? as usize, w.u32()? as usize);
            Job::new(Stats::new(t, &usizes(w.u32s()?), from, n)?)
        }
        14 => {
            let back = w.u8()? != 0;
            let (row, col) = (u64::from(w.u32()?), u64::from(w.u32()?));
            let cols = usizes(w.u32s()?);
            let from = row * cols.len() as u64 + col;
            Job::new(Find::new(t, &cols, w.bytes()?, from, back)?)
        }
        15 => Job::new(Characters::new(t, w.u32()? as usize)?),
        16 => Job::new(Formulas::new(t)),
        // The other table, pairs of columns, then ways to compare them.
        17 => {
            let other = s.table(w.u32()?)?;
            let on = pairs(w)?;
            let ways: Vec<Like> = (0..w.count(1)?)
                .map(|_| w.u8().map(Like::from_bits))
                .collect::<Result<_>>()?;
            if ways.len() > 4 {
                return Err(Error::BadOptions);
            }
            Job::new(Check::new(t, &other, &on, &ways)?)
        }
        18 => {
            let other = s.table(w.u32()?)?;
            let on = pairs(w)?;
            let like = Like::from_bits(w.u8()?);
            let keep = match w.u8()? {
                0 => Keep::Left,
                1 => Keep::Inner,
                2 => Keep::Unmatched,
                3 => Keep::Full,
                _ => return Err(Error::BadOptions),
            };
            let all = w.u8()? != 0;
            let most = w.u32()? as usize;
            let take = usizes(w.u32s()?);
            Job::new(Join::new(t, &other, &on, like, keep, all, &take, most)?)
        }
        // How many new columns, the label of the rows here (or none), and
        // for each table its label and where its columns go, one up.
        19 => {
            let extra = w.u32()? as usize;
            let label = if w.u8()? != 0 { Some(text(w)?) } else { None };
            let mut under = Vec::new();
            for _ in 0..w.count(12)? {
                let table = s.table(w.u32()?)?;
                let label = text(w)?;
                let from = w.u32s()?;
                under.push(Under {
                    table,
                    label,
                    from: from
                        .into_iter()
                        .map(|c| (c as usize).checked_sub(1))
                        .collect(),
                });
            }
            Job::new(Stack::new(t, under, extra, label)?)
        }
        // Keys, a key across (or none), whether to total it, and figures.
        20 => {
            let part = |w: &mut Wire| Part::from_code(w.u8()?).ok_or(Error::BadOptions);
            let mut by = Vec::new();
            for _ in 0..w.count(5)? {
                by.push((w.u32()? as usize, part(w)?));
            }
            let across = if w.u8()? != 0 {
                Some((w.u32()? as usize, part(w)?))
            } else {
                None
            };
            let total = w.u8()? != 0;
            let mut figures = Vec::new();
            for _ in 0..w.count(5)? {
                let f = Figure::from_code(w.u8()?).ok_or(Error::BadOptions)?;
                figures.push((f, w.u32()? as usize));
            }
            let loose = w.u8()? != 0;
            Job::new(Group::new(t, by, across, total, figures, loose)?)
        }
        _ => return Err(Error::BadOptions),
    })
}

/// Starts a job on a table; its options are the first `len` bytes of input.
#[unsafe(no_mangle)]
pub extern "C" fn job_new(kind: u32, table: u32, len: usize) -> i32 {
    call(|s| {
        let options = s.options(len)?;
        let t = s.table(table)?;
        let mut w = Wire::new(&options);
        let j = job(s, kind, &t, &mut w)?;
        w.end()?;
        Ok(s.add(Slot::Job(j)))
    })
}

/// One piece of work: 1 when it was the last.
#[unsafe(no_mangle)]
pub extern "C" fn job_step(h: u32) -> i32 {
    call(|s| match s.slot(h)? {
        Slot::Job(j) => j.step().map(i32::from).and_then(within),
        _ => Err(Error::BadHandle),
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn job_progress(h: u32) -> f32 {
    STATE.with_borrow_mut(|s| match s.slot(h) {
        Ok(Slot::Job(j)) => j.progress(),
        _ => 0.0,
    })
}

/// The result: a table's or a list's handle, or 0 with JSON in the output.
/// Frees the job.
#[unsafe(no_mangle)]
pub extern "C" fn job_finish(h: u32) -> i32 {
    call(|s| {
        let Slot::Job(j) = s.slot(h)? else {
            return Err(Error::BadHandle);
        };
        let (out, changed) = j.finish()?;
        s.slots[h as usize - 1] = None;
        s.changed = changed;
        Ok(match out {
            Output::Table(t) => s.add(Slot::Table(t)),
            Output::Distinct(d) => s.add(Slot::Distinct(Rc::new(d))),
            Output::Json(j) => {
                s.output = j.into_bytes();
                0
            }
        })
    })
}

/// Cells or rows the last finished job or edit changed.
#[unsafe(no_mangle)]
pub extern "C" fn changed() -> f64 {
    STATE.with_borrow(|s| s.changed as f64)
}

/// `what`: 0 rows, 1 columns, 2 rows the columns hold.
#[unsafe(no_mangle)]
pub extern "C" fn table_size(h: u32, what: u32) -> i32 {
    call(|s| {
        let t = s.table(h)?;
        Ok(match what {
            0 => t.rows(),
            1 => t.cols.len(),
            _ => t.base,
        } as i32)
    })
}

/// These columns, in this order (`u32`s in the input).
#[unsafe(no_mangle)]
pub extern "C" fn table_pick(h: u32, len: usize) -> i32 {
    call(|s| {
        let o = s.options(len)?;
        let t = s.table(h)?.pick(&usizes(Wire::new(&o).u32s()?))?;
        Ok(s.add(Slot::Table(t)))
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn table_slice(h: u32, from: usize, n: usize) -> i32 {
    call(|s| {
        let t = s.table(h)?.slice(from, n)?;
        Ok(s.add(Slot::Table(t)))
    })
}

/// Rows for the screen (`ops::window`); the columns are in the input. With
/// `most` 0, rows for a typed writer (`ops::typed`).
#[unsafe(no_mangle)]
pub extern "C" fn window(h: u32, from: usize, n: usize, most: usize, len: usize) -> i32 {
    call(|s| {
        let o = s.options(len)?;
        let cols = usizes(Wire::new(&o).u32s()?);
        let t = s.table(h)?;
        let mut out = std::mem::take(&mut s.output);
        let r = if most == 0 {
            ops::typed(&t, &cols, from, n, &mut out)
        } else {
            ops::window(&t, &cols, from, n, most, &mut out)
        };
        s.output = out;
        r.map(|()| 0)
    })
}

/// The ids of rows `from..from + n`, as `u32`s in the output.
#[unsafe(no_mangle)]
pub extern "C" fn table_ids(h: u32, from: usize, n: usize) -> i32 {
    call(|s| {
        let t = s.table(h)?;
        let to = from.saturating_add(n).min(t.rows());
        s.output.clear();
        for i in from.min(to)..to {
            s.output.extend_from_slice(&(t.id(i) as u32).to_le_bytes());
        }
        Ok(0)
    })
}

/// The hash of cells: pairs of `u32` id and column in the input, a `u64`
/// each in the output.
#[unsafe(no_mangle)]
pub extern "C" fn cell_hashes(h: u32, len: usize) -> i32 {
    call(|s| {
        let o = s.options(len)?;
        let t = s.table(h)?;
        let v = Wire::new(&o).u32s()?;
        s.output.clear();
        for p in v.chunks_exact(2) {
            let x = table::hash::cell(t.col(p[1] as usize)?.text.get(p[0] as usize));
            s.output.extend_from_slice(&x.to_le_bytes());
        }
        Ok(0)
    })
}

/// Edits: a count, then for each `u32` id, `u32` column, `u64` hash of the
/// old cell, `u8` whether there is a text, and the text.
#[unsafe(no_mangle)]
pub extern "C" fn set_cells(h: u32, len: usize) -> i32 {
    call(|s| {
        let o = s.options(len)?;
        let t = s.table(h)?;
        let mut w = Wire::new(&o);
        let mut edits = Vec::new();
        for _ in 0..w.count(21)? {
            edits.push(Edit {
                row: w.u32()?,
                col: w.u32()? as usize,
                was: w.u64()?,
                text: {
                    let some = w.u8()? != 0;
                    let t = w.bytes()?;
                    some.then(|| t.to_vec())
                },
            });
        }
        let (t, n) = ops::set_cells(&t, &edits)?;
        s.changed = n;
        Ok(s.add(Slot::Table(t)))
    })
}

/// Leaves out the rows with the ids in the input.
#[unsafe(no_mangle)]
pub extern "C" fn drop_rows(h: u32, len: usize) -> i32 {
    call(|s| {
        let o = s.options(len)?;
        let (t, n) = ops::drop_rows(&s.table(h)?, &Wire::new(&o).u32s()?)?;
        s.changed = n;
        Ok(s.add(Slot::Table(t)))
    })
}

/// One hash of the rows with the ids in the input, 8 bytes out.
#[unsafe(no_mangle)]
pub extern "C" fn rows_hash(h: u32, len: usize) -> i32 {
    call(|s| {
        let o = s.options(len)?;
        let x = ops::rows_hash(&s.table(h)?, &Wire::new(&o).u32s()?);
        s.output = x.to_le_bytes().to_vec();
        Ok(0)
    })
}

/// `what`: 0 values listed, 1 different values in all, 2 blank rows.
#[unsafe(no_mangle)]
pub extern "C" fn distinct_size(h: u32, what: u32) -> i32 {
    call(|s| {
        let d = s.distinct(h)?;
        Ok(match what {
            0 => d.listed(),
            1 => d.len(),
            _ => d.blanks as usize,
        } as i32)
    })
}

/// Values `from..from + n`: for each a `u32` count, a `u32` length and the
/// text. Returns how many.
#[unsafe(no_mangle)]
pub extern "C" fn distinct_read(h: u32, from: usize, n: usize) -> i32 {
    call(|s| {
        let d = s.distinct(h)?;
        let to = from.saturating_add(n).min(d.listed());
        s.output.clear();
        for k in from.min(to)..to {
            let v = d.value(k);
            s.output.extend_from_slice(&d.count(k).to_le_bytes());
            s.output.extend_from_slice(&(v.len() as u32).to_le_bytes());
            s.output.extend_from_slice(v);
        }
        Ok((to - from.min(to)) as i32)
    })
}

/// A writer. `kind` 0, CSV: `u8` separator, `u8` flags (1 quote all, 2 BOM,
/// 4 CRLF, 8 line end after the last row, 16 guard formulas, 32 a header
/// follows), then the header as a count and, for each name, `u8` whether
/// there is one and the text. `kind` 1, JSON: `u8` lines, the keys. `kind`
/// 2, a worksheet's rows: the header, a style for each column's dates, and
/// the first style for number formats.
#[unsafe(no_mangle)]
pub extern "C" fn writer_new(kind: u32, h: u32, len: usize) -> i32 {
    call(|s| {
        let o = s.options(len)?;
        let t = s.table(h)?;
        let mut w = Wire::new(&o);
        let out = if kind == 0 {
            let separator = w.u8()?;
            let f = w.u8()?;
            let header = if f & 32 != 0 {
                let mut names = Vec::new();
                for _ in 0..w.count(5)? {
                    let some = w.u8()? != 0;
                    let t = w.bytes()?;
                    names.push(some.then(|| t.to_vec()));
                }
                Some(names)
            } else {
                None
            };
            let c = CsvOut {
                separator,
                quote_all: f & 1 != 0,
                bom: f & 2 != 0,
                crlf: f & 4 != 0,
                end_at_end: f & 8 != 0,
                guard: f & 16 != 0,
                header,
                guarded: 0,
            };
            c.check(&t)?;
            Out::Csv(Writer::new(t, c))
        } else if kind == 2 {
            let names = w.list()?;
            let dates = w.u32s()?;
            let first = w.u32()?;
            Out::Sheet(Writer::new(
                t.clone(),
                SheetOut::new(&t, names, dates, first)?,
            ))
        } else {
            let lines = w.u8()? != 0;
            let j = JsonOut::new(&t, &w.list()?, lines)?;
            Out::Json(Writer::new(t, j))
        };
        Ok(s.add(Slot::Writer(Box::new(out))))
    })
}

/// The next piece, in the output: 1, or 0 when there is none left.
#[unsafe(no_mangle)]
pub extern "C" fn writer_next(h: u32) -> i32 {
    call(|s| {
        let mut out = std::mem::take(&mut s.output);
        let r = match s.slot(h) {
            Ok(Slot::Writer(w)) => Ok(match &mut **w {
                Out::Csv(w) => w.next(&mut out),
                Out::Json(w) => w.next(&mut out),
                Out::Sheet(w) => w.next(&mut out),
            }),
            _ => Err(Error::BadHandle),
        };
        s.output = out;
        r.map(i32::from)
    })
}

/// `what`: 0 progress (0 to 1), 1 cells guarded so far.
#[unsafe(no_mangle)]
pub extern "C" fn writer_state(h: u32, what: u32) -> f64 {
    STATE.with_borrow_mut(|s| match s.slot(h) {
        Ok(Slot::Writer(w)) => match (&**w, what) {
            (Out::Csv(w), 0) => f64::from(w.progress()),
            (Out::Json(w), 0) => f64::from(w.progress()),
            (Out::Sheet(w), 0) => f64::from(w.progress()),
            (Out::Csv(w), _) => w.format().guarded as f64,
            _ => 0.0,
        },
        _ => 0.0,
    })
}

/// What a worksheet writer met, as JSON: number formats in the order of
/// their styles, and what went in as text.
#[unsafe(no_mangle)]
pub extern "C" fn writer_sheet(h: u32) -> i32 {
    call(|s| {
        let mut o = Vec::new();
        match s.slot(h)? {
            Slot::Writer(w) => match &**w {
                Out::Sheet(w) => {
                    let f = w.format();
                    let (row, col) = f.too_long.map_or((-1, -1), |x| (x.0 as i64, x.1 as i64));
                    o.extend_from_slice(
                        format!(
                            "{{\"longNumbers\":{},\"earlyDates\":{},\"offsets\":{},\"longRow\":{row},\"longCol\":{col},\"formats\":[",
                            f.long_numbers, f.early_dates, f.offsets
                        )
                        .as_bytes(),
                    );
                    for (i, x) in f.formats.iter().enumerate() {
                        if i > 0 {
                            o.push(b',');
                        }
                        table::text::json(x.as_bytes(), &mut o);
                    }
                    o.extend_from_slice(b"]}");
                }
                _ => return Err(Error::BadHandle),
            },
            _ => return Err(Error::BadHandle),
        }
        s.output = o;
        Ok(0)
    })
}
