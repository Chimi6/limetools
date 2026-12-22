//! Conditions on rows: a small stack program, checked before it runs, and
//! worked out a chunk of rows at a time, once per different value where a
//! chunk has a dictionary.
//!
//! Every condition is yes or no: a blank cell is not "between", not
//! "containing", and so "not containing" is true of it.

use crate::column::{CHUNK, Column, Table};
use crate::date::parse as date;
use crate::hash::Map;
use crate::job::{Output, Work, part};
use crate::number::{Digits, parse as number, pow10};
use crate::read::Data;
use crate::text::{find, fold};
use crate::wire::Wire;
use crate::{Bits, Error, Result, room};
use std::rc::Rc;

/// Most operations in a program.
const MAX_OPS: usize = 10_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Test {
    Contains,
    Starts,
    Ends,
    Equals,
}

/// A bound of a range, exact where the column is.
#[derive(Clone, Copy, Debug)]
enum Bound {
    /// The least (or greatest) whole step of the column inside the bound.
    Int(i64),
    Real(f64),
}

enum Op {
    And(usize),
    Or(usize),
    Not,
    Text {
        col: usize,
        test: Test,
        case: bool,
        what: Vec<u8>,
    },
    In {
        col: usize,
        blank: bool,
        set: Map<Vec<u8>, ()>,
    },
    Between {
        col: usize,
        from: Option<Bound>,
        to: Option<Bound>,
    },
    Blank(usize),
    Problem(usize),
}

pub struct Program {
    ops: Vec<Op>,
}

impl Program {
    /// Operations, each a `u8` code and its operands (little-endian):
    /// 1 and, 2 or (`u32` how many); 3 not; 4 text (`u32` column, `u8`
    /// test, `u8` match case, text); 5 in (`u32` column, `u8` blank too,
    /// list); 6 between (`u32` column, `u8` which bounds are given, then
    /// each as text: a plain number, or an ISO date or date and time);
    /// 7 blank, 8 problem (`u32` column).
    pub fn new(code: &[u8], t: &Table) -> Result<Program> {
        Program::read(code, t).map_err(|_| Error::BadProgram)
    }

    fn read(code: &[u8], t: &Table) -> Result<Program> {
        let mut w = Wire::new(code);
        let mut ops = Vec::new();
        let mut depth = 0usize;
        while w.end().is_err() {
            if ops.len() == MAX_OPS {
                return Err(Error::BadProgram);
            }
            let code = w.u8()?;
            let col = |w: &mut Wire| -> Result<usize> {
                let c = w.u32()? as usize;
                t.col(c).map(|_| c)
            };
            let op = match code {
                1 | 2 => {
                    let n = w.u32()? as usize;
                    if n > depth {
                        return Err(Error::BadProgram);
                    }
                    depth -= n;
                    if code == 1 { Op::And(n) } else { Op::Or(n) }
                }
                3 => {
                    depth = depth.checked_sub(1).ok_or(Error::BadProgram)?;
                    Op::Not
                }
                4 => {
                    let c = col(&mut w)?;
                    let test = match w.u8()? {
                        0 => Test::Contains,
                        1 => Test::Starts,
                        2 => Test::Ends,
                        3 => Test::Equals,
                        _ => return Err(Error::BadProgram),
                    };
                    let case = w.u8()? != 0;
                    let mut what = w.bytes()?.to_vec();
                    if !case {
                        let raw = what.clone();
                        fold(&raw, &mut what);
                    }
                    Op::Text {
                        col: c,
                        test,
                        case,
                        what,
                    }
                }
                5 => Op::In {
                    col: col(&mut w)?,
                    blank: w.u8()? != 0,
                    set: w.list()?.into_iter().map(|v| (v, ())).collect(),
                },
                6 => {
                    let c = col(&mut w)?;
                    let which = w.u8()?;
                    let from = if which & 1 != 0 {
                        Some(bound(&t.cols[c], w.bytes()?, false)?)
                    } else {
                        None
                    };
                    let to = if which & 2 != 0 {
                        Some(bound(&t.cols[c], w.bytes()?, true)?)
                    } else {
                        None
                    };
                    Op::Between { col: c, from, to }
                }
                7 => Op::Blank(col(&mut w)?),
                8 => Op::Problem(col(&mut w)?),
                _ => return Err(Error::BadProgram),
            };
            depth += 1;
            ops.push(op);
        }
        if depth == 1 {
            Ok(Program { ops })
        } else {
            Err(Error::BadProgram)
        }
    }

    /// The rows of chunk `k` that pass, by place in the chunk.
    pub fn run(&self, t: &Table, k: usize) -> Result<Bits> {
        let from = k * CHUNK;
        let n = (t.base - from).min(CHUNK);
        let mut stack: Vec<Bits> = Vec::new();
        for op in &self.ops {
            let bits = match op {
                Op::And(m) | Op::Or(m) => {
                    let mut all = Bits::new(n)?;
                    let and = matches!(op, Op::And(_));
                    if and {
                        all.not();
                    }
                    for _ in 0..*m {
                        let b = stack.pop().ok_or(Error::BadProgram)?;
                        if and { all.and(&b) } else { all.or(&b) }
                    }
                    all
                }
                Op::Not => {
                    let mut b = stack.pop().ok_or(Error::BadProgram)?;
                    b.not();
                    b
                }
                Op::Text {
                    col,
                    test,
                    case,
                    what,
                } => {
                    let mut low = Vec::new();
                    self.each(t, *col, k, n, |c| {
                        let Some(mut c) = c else { return false };
                        if !case {
                            fold(c, &mut low);
                            c = &low;
                        }
                        match test {
                            Test::Contains => find(c, what, 0).is_some(),
                            Test::Starts => c.starts_with(what),
                            Test::Ends => c.ends_with(what),
                            Test::Equals => c == &what[..],
                        }
                    })?
                }
                Op::In { col, blank, set } => {
                    let mut b =
                        self.each(t, *col, k, n, |c| c.is_some_and(|c| set.contains_key(c)))?;
                    if *blank {
                        for i in 0..n {
                            if t.cols[*col].blank(from + i) {
                                b.set(i);
                            }
                        }
                    }
                    b
                }
                Op::Between { col, from: a, to } => {
                    let mut b = Bits::new(n)?;
                    let Some(v) = &t.cols[*col].values else {
                        return Err(Error::BadProgram);
                    };
                    for i in 0..n {
                        let r = from + i;
                        if !v.blank.get(r) && !v.problem.get(r) && inside(&v.data, r, a, to) {
                            b.set(i);
                        }
                    }
                    b
                }
                Op::Blank(c) | Op::Problem(c) => {
                    let col = &t.cols[*c];
                    let blank = matches!(op, Op::Blank(_));
                    let mut b = Bits::new(n)?;
                    for i in 0..n {
                        let r = from + i;
                        if if blank { col.blank(r) } else { col.problem(r) } {
                            b.set(i);
                        }
                    }
                    b
                }
            };
            stack.push(bits);
        }
        stack.pop().ok_or(Error::BadProgram)
    }

    fn each(
        &self,
        t: &Table,
        col: usize,
        k: usize,
        n: usize,
        f: impl FnMut(Option<&[u8]>) -> bool,
    ) -> Result<Bits> {
        let mut b = Bits::new(n)?;
        if let Some(c) = t.cols[col].text.chunks.get(k) {
            c.each(f, |i, &yes| {
                if yes {
                    b.set(i);
                }
            });
        }
        Ok(b)
    }
}

/// Reads a bound for a column. An upper bound that is a date takes in the
/// whole day.
fn bound(c: &Column, text: &[u8], upper: bool) -> Result<Bound> {
    let v = c.values.as_ref().ok_or(Error::BadProgram)?;
    match &v.data {
        Data::Exact(_, scale) => {
            let mut d = Digits::default();
            number(text, b'.', 0, false, &mut d).ok_or(Error::BadProgram)?;
            match d.exact() {
                Some((m, s)) if s <= *scale => match m.checked_mul(pow10(scale - s)) {
                    Some(m) => Ok(Bound::Int(m)),
                    None => Ok(Bound::Real(d.approx())),
                },
                // Finer than the column: the next step inside.
                Some((m, s)) => {
                    let p = pow10(s - scale);
                    let down = m.div_euclid(p);
                    let up = down + i64::from(m.rem_euclid(p) != 0);
                    Ok(Bound::Int(if upper { down } else { up }))
                }
                None => Ok(Bound::Real(d.approx())),
            }
        }
        Data::Approx(_) => {
            let mut d = Digits::default();
            number(text, b'.', 0, false, &mut d).ok_or(Error::BadProgram)?;
            Ok(Bound::Real(d.approx()))
        }
        Data::Date(_) | Data::Time(_) => {
            let m = date(
                text,
                crate::date::Order::Ymd,
                &crate::date::Months::default(),
                true,
            )
            .ok_or(Error::BadProgram)?;
            if matches!(v.data, Data::Date(_)) {
                return Ok(Bound::Int(i64::from(m.days)));
            }
            let ms = i64::from(m.days) * 86_400_000 + i64::from(m.ms);
            Ok(Bound::Int(if upper && !m.look.time {
                ms + 86_399_999
            } else {
                ms
            }))
        }
        _ => Err(Error::BadProgram),
    }
}

fn inside(d: &Data, r: usize, from: &Option<Bound>, to: &Option<Bound>) -> bool {
    let (n, x) = match d {
        Data::Exact(v, s) => (Some(v[r]), v[r] as f64 / pow10(*s) as f64),
        Data::Approx(v) => (None, v[r]),
        Data::Date(v) => (Some(i64::from(v[r])), 0.0),
        Data::Time(v) => (Some(v[r]), 0.0),
        _ => return false,
    };
    let above = match (from, n) {
        (None, _) => true,
        (Some(Bound::Int(b)), Some(n)) => n >= *b,
        (Some(Bound::Real(b)), _) => x >= *b,
        _ => false,
    };
    let below = match (to, n) {
        (None, _) => true,
        (Some(Bound::Int(b)), Some(n)) => n <= *b,
        (Some(Bound::Real(b)), _) => x <= *b,
        _ => false,
    };
    above && below
}

/// [`Work`] that keeps the rows a program passes, in their order.
pub struct Filter {
    table: Table,
    program: Program,
    pass: Vec<Bits>,
    kept: Vec<u32>,
    at: usize,
}

impl Filter {
    pub fn new(table: &Table, code: &[u8]) -> Result<Filter> {
        Ok(Filter {
            program: Program::new(code, table)?,
            table: table.clone(),
            pass: Vec::new(),
            kept: Vec::new(),
            at: 0,
        })
    }
}

impl Work for Filter {
    fn step(&mut self) -> Result<bool> {
        let chunks = self.table.base.div_ceil(CHUNK);
        if self.pass.len() < chunks {
            let b = self.program.run(&self.table, self.pass.len())?;
            self.pass.push(b);
            return Ok(false);
        }
        let to = (self.at + 4 * CHUNK).min(self.table.rows());
        if self.at == 0 {
            // Filled below without growing twice for big results.
            self.kept = room(self.table.rows().min(CHUNK))?;
        }
        self.kept
            .try_reserve(to - self.at)
            .map_err(|_| Error::NoMemory)?;
        for i in self.at..to {
            let id = self.table.id(i);
            if self.pass[id / CHUNK].get(id % CHUNK) {
                self.kept.push(id as u32);
            }
        }
        self.at = to;
        Ok(to == self.table.rows())
    }

    fn progress(&self) -> f32 {
        let chunks = self.table.base.div_ceil(CHUNK);
        0.8 * part(self.pass.len(), chunks) + 0.2 * part(self.at, self.table.rows())
    }

    fn finish(mut self: Box<Self>) -> Result<(Output, u64)> {
        let gone = self.table.rows() - self.kept.len();
        self.kept.shrink_to_fit();
        Ok((
            Output::Table(Table {
                view: Some(Rc::new(self.kept)),
                ..self.table
            }),
            gone as u64,
        ))
    }
}
