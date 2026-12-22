//! Reading a column's text as values, kept beside it.

use crate::column::CHUNK;
use crate::date::{self, Months, Order};
use crate::job::{Output, Work, part};
use crate::number::{self, Digits, MAX_SCALE, pow10};
use crate::text::{fold, trim};
use crate::wire::Wire;
use crate::{Bits, Column, Error, Result, Table, room};
use std::rc::Rc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Text,
    Number,
    Date,
    DateTime,
    Bool,
}

/// How to read a column's text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadSpec {
    pub kind: Kind,
    /// Decimal mark, `.` or `,`.
    pub mark: u8,
    /// Grouping character, a space for every kind of space, 0 for none.
    pub group: u8,
    pub order: Order,
    /// The offset every date and time in the column has; `None` for none.
    pub offset: Option<i16>,
    pub months: Months,
    /// Words for yes and no, in lower case.
    pub yes: Vec<Vec<u8>>,
    pub no: Vec<Vec<u8>>,
    /// Texts this column reads as blank, exactly as written.
    pub blanks: Vec<Vec<u8>>,
}

impl ReadSpec {
    pub fn new(kind: Kind) -> ReadSpec {
        ReadSpec {
            kind,
            mark: b'.',
            group: 0,
            order: Order::Ymd,
            offset: None,
            months: Months::default(),
            yes: Vec::new(),
            no: Vec::new(),
            blanks: Vec::new(),
        }
    }

    pub fn number(mark: u8, group: u8) -> ReadSpec {
        ReadSpec {
            mark,
            group,
            ..ReadSpec::new(Kind::Number)
        }
    }

    /// kind, mark, group, order (`u8` each), offset (`u16`, 0x7fff for
    /// none), then the lists: blanks, yes, no, month names; and a `u8`
    /// month for each name.
    pub fn from_wire(w: &mut Wire) -> Result<ReadSpec> {
        let kind = match w.u8()? {
            0 => Kind::Text,
            1 => Kind::Number,
            2 => Kind::Date,
            3 => Kind::DateTime,
            4 => Kind::Bool,
            _ => return Err(Error::BadOptions),
        };
        let mark = w.u8()?;
        let group = w.u8()?;
        if !matches!(mark, b'.' | b',')
            || !matches!(group, 0 | b'.' | b',' | b' ' | b'\'')
            || mark == group
        {
            return Err(Error::BadOptions);
        }
        let order = Order::from_code(w.u8()?).ok_or(Error::BadOptions)?;
        let offset = match w.u16()? as i16 {
            0x7fff => None,
            o => Some(o),
        };
        let blanks = w.list()?;
        let mut yes = w.list()?;
        let mut no = w.list()?;
        for v in yes.iter_mut().chain(&mut no) {
            let mut low = Vec::new();
            fold(v, &mut low);
            *v = low;
        }
        let mut names = w.list()?;
        let of = w.take(names.len())?;
        for n in &mut names {
            let mut low = Vec::new();
            fold(n, &mut low);
            *n = low;
        }
        Ok(ReadSpec {
            kind,
            mark,
            group,
            order,
            offset,
            months: Months(names.into_iter().zip(of.iter().copied()).collect()),
            yes,
            no,
            blanks,
        })
    }

    pub fn is_blank(&self, text: Option<&[u8]>) -> bool {
        match text {
            None => true,
            Some(t) => t.is_empty() || self.blanks.iter().any(|b| b == t),
        }
    }

    fn digits(&self, t: &[u8], d: &mut Digits) -> bool {
        number::parse(t, self.mark, self.group, false, d).is_some()
    }

    fn moment(&self, t: &[u8]) -> Option<(i64, bool)> {
        let m = date::parse(t, self.order, &self.months, false)?;
        // A clock reading from another offset would sort wrongly.
        if m.look.time && m.offset != self.offset {
            return None;
        }
        Some((
            i64::from(m.days) * 86_400_000 + i64::from(m.ms),
            m.look.time,
        ))
    }

    fn yes_no(&self, t: &[u8]) -> Option<bool> {
        let mut low = Vec::new();
        fold(trim(t), &mut low);
        if self.yes.contains(&low) {
            Some(true)
        } else {
            self.no.contains(&low).then_some(false)
        }
    }

    /// The cell in the form other programs take, for typed output: a plain
    /// number, an ISO date, `true` or `false`. `None` when it is blank, a
    /// problem, or the column is text.
    pub fn canonical(&self, text: &[u8], out: &mut Vec<u8>) -> bool {
        out.clear();
        if self.is_blank(Some(text)) {
            return false;
        }
        match self.kind {
            Kind::Text => false,
            Kind::Number => {
                let mut d = Digits::default();
                let ok = self.digits(text, &mut d);
                if ok {
                    d.plain(out);
                }
                ok
            }
            Kind::Date => match self.moment(text) {
                Some((ms, false)) => {
                    date::iso_date((ms / 86_400_000) as i32, out);
                    true
                }
                _ => false,
            },
            Kind::DateTime => match self.moment(text) {
                Some((ms, _)) => {
                    date::iso_time(ms, self.offset, out);
                    true
                }
                None => false,
            },
            Kind::Bool => match self.yes_no(text) {
                Some(b) => {
                    out.extend_from_slice(if b { b"true" } else { b"false" });
                    true
                }
                None => false,
            },
        }
    }
}

/// A column's values; those of blank and problem cells mean nothing.
#[derive(Clone, Debug)]
pub enum Data {
    /// Only which cells are blank.
    Text,
    /// Exact: `v × 10^−scale`.
    Exact(Vec<i64>, u32),
    Approx(Vec<f64>),
    /// Days.
    Date(Vec<i32>),
    /// Milliseconds of the clock reading.
    Time(Vec<i64>),
    Bool(Vec<bool>),
}

#[derive(Clone, Debug)]
pub struct Values {
    pub spec: ReadSpec,
    /// The most decimals a cell was written with, up to [`MAX_SCALE`]: what
    /// a sum is shown with (`349.00` and `1.10` make `350.10`).
    pub decimals: u32,
    pub data: Data,
    pub blank: Bits,
    pub problem: Bits,
}

#[derive(Clone)]
enum Cell {
    Blank,
    Problem,
    Exact(i64, u32),
    Approx(f64),
    Int(i64),
}

/// [`Work`] that reads one column.
pub struct ReadAs {
    table: Table,
    col: usize,
    spec: ReadSpec,
    values: Values,
    /// Numbers take a first pass that finds the scale, or that some cell
    /// has no exact form.
    scale: Option<u32>,
    inexact: bool,
    widest: u32,
    whole: u64,
    at: usize,
}

impl ReadAs {
    pub fn new(table: &Table, col: usize, spec: ReadSpec) -> Result<ReadAs> {
        table.col(col)?;
        let n = table.base;
        let data = match spec.kind {
            Kind::Text => Data::Text,
            Kind::Number => Data::Text, // made after the first pass
            Kind::Date => Data::Date(room(n)?),
            Kind::DateTime => Data::Time(room(n)?),
            Kind::Bool => Data::Bool(room(n)?),
        };
        Ok(ReadAs {
            values: Values {
                spec: spec.clone(),
                decimals: 0,
                data,
                blank: Bits::new(n)?,
                problem: Bits::new(n)?,
            },
            scale: (spec.kind != Kind::Number).then_some(0),
            table: table.clone(),
            col,
            spec,
            inexact: false,
            widest: 0,
            whole: 0,
            at: 0,
        })
    }

    fn chunks(&self) -> usize {
        self.table.base.div_ceil(CHUNK)
    }
}

impl Work for ReadAs {
    fn step(&mut self) -> Result<bool> {
        let text = self.table.cols[self.col].text.clone();
        let Some(chunk) = text.chunks.get(self.at) else {
            // An empty table.
            if self.scale.is_none() {
                self.values.data = Data::Exact(Vec::new(), 0);
            }
            return Ok(true);
        };
        let from = self.at * CHUNK;
        let spec = &self.spec;
        let mut d = Digits::default();
        let Some(scale) = self.scale else {
            chunk.tally(|t, _| {
                if let Some(t) = t
                    && !spec.is_blank(Some(t))
                    && spec.digits(t, &mut d)
                {
                    let written = (d.frac as i64 - i64::from(d.exp)).clamp(0, i64::from(MAX_SCALE));
                    self.values.decimals = self.values.decimals.max(written as u32);
                    match d.exact() {
                        Some((m, s)) => {
                            self.widest = self.widest.max(s);
                            self.whole = self.whole.max(m.unsigned_abs() / pow10(s) as u64);
                        }
                        None => self.inexact = true,
                    }
                }
            });
            self.at += 1;
            if self.at == self.chunks() {
                self.at = 0;
                let scale = self.widest.min(MAX_SCALE);
                let fits = self
                    .whole
                    .checked_add(1)
                    .and_then(|w| w.checked_mul(pow10(scale) as u64))
                    .is_some_and(|x| x <= i64::MAX as u64);
                self.values.data = if self.inexact || !fits {
                    Data::Approx(room(self.table.base)?)
                } else {
                    Data::Exact(room(self.table.base)?, scale)
                };
                self.scale = Some(scale);
            }
            return Ok(false);
        };
        let approx = matches!(self.values.data, Data::Approx(_));
        let (blank, problem) = (&mut self.values.blank, &mut self.values.problem);
        let data = &mut self.values.data;
        chunk.each(
            |t| {
                let Some(t) = t.filter(|t| !spec.is_blank(Some(t))) else {
                    return Cell::Blank;
                };
                match spec.kind {
                    Kind::Text => Cell::Int(0),
                    Kind::Number if !spec.digits(t, &mut d) => Cell::Problem,
                    Kind::Number if approx => Cell::Approx(d.approx()),
                    Kind::Number => match d.exact() {
                        Some((m, s)) => Cell::Exact(m, s),
                        None => Cell::Problem,
                    },
                    Kind::Date => match spec.moment(t) {
                        Some((ms, false)) => Cell::Int(ms / 86_400_000),
                        _ => Cell::Problem,
                    },
                    Kind::DateTime => spec
                        .moment(t)
                        .map_or(Cell::Problem, |(ms, _)| Cell::Int(ms)),
                    Kind::Bool => spec
                        .yes_no(t)
                        .map_or(Cell::Problem, |b| Cell::Int(i64::from(b))),
                }
            },
            |i, c| {
                let mut n = 0;
                let mut x = 0.0;
                match *c {
                    Cell::Blank => blank.set(from + i),
                    Cell::Problem => problem.set(from + i),
                    Cell::Exact(m, s) => n = m * pow10(scale - s),
                    Cell::Approx(a) => x = a,
                    Cell::Int(v) => n = v,
                }
                match data {
                    Data::Text => {}
                    Data::Exact(v, _) | Data::Time(v) => v.push(n),
                    Data::Approx(v) => v.push(x),
                    Data::Date(v) => v.push(n as i32),
                    Data::Bool(v) => v.push(n != 0),
                }
            },
        );
        self.at += 1;
        Ok(self.at == self.chunks())
    }

    fn progress(&self) -> f32 {
        let n = self.chunks();
        match (self.spec.kind, self.scale) {
            (Kind::Number, None) => part(self.at, 2 * n),
            (Kind::Number, Some(_)) => part(n + self.at, 2 * n),
            _ => part(self.at, n),
        }
    }

    fn finish(self: Box<Self>) -> Result<(Output, u64)> {
        let ReadAs {
            table,
            col,
            spec,
            values,
            ..
        } = *self;
        let plain = spec.kind == Kind::Text && spec.blanks.is_empty();
        let text = table.cols[col].text.clone();
        let problems = table.count(&values.problem);
        let column = Column {
            text,
            values: (!plain).then(|| Rc::new(values)),
        };
        Ok((Output::Table(table.with_col(col, column)), problems))
    }
}
