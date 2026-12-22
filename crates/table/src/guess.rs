//! Finding the reading that fits **every** cell of a column.
//!
//! Each cell rules readings out; what is left at the end fits them all. A
//! column where one cell does not fit stays text, and says how close it
//! was. When two readings are left that would give different values
//! (`03/04/2026`, `1,234`), the guess says so: the host asks.

use crate::column::CHUNK;
use crate::date::{Look, Months, Order, parse as date};
use crate::job::{Output, Work, part};
use crate::number::{self, Digits};
use crate::read::Kind;
use crate::text::{cut, fold, json, trim};
use crate::wire::Wire;
use crate::{Error, Result, Table};

/// What the host knows around the column.
#[derive(Clone, Default, Debug)]
pub struct Hints {
    /// Prefer the decimal comma when both marks fit.
    pub comma: bool,
    /// Prefer month before day when both fit.
    pub month_first: bool,
    pub months: Months,
    /// Words that count as blank among numbers and dates.
    pub blanks: Vec<Vec<u8>>,
    /// Pairs of yes and no.
    pub pairs: Vec<(Vec<u8>, Vec<u8>)>,
}

impl Hints {
    /// comma, month first (`u8` each); month names and a `u8` month each;
    /// blank words; yes words; no words.
    pub fn from_wire(w: &mut Wire) -> Result<Hints> {
        let (comma, month_first) = (w.u8()? != 0, w.u8()? != 0);
        let low = |v: Vec<Vec<u8>>| {
            v.iter()
                .map(|s| {
                    let mut o = Vec::new();
                    fold(s, &mut o);
                    o
                })
                .collect::<Vec<_>>()
        };
        let names = low(w.list()?);
        let of = w.take(names.len())?;
        let blanks = w.list()?;
        let yes = low(w.list()?);
        let no = low(w.list()?);
        if yes.len() != no.len() {
            return Err(Error::BadOptions);
        }
        Ok(Hints {
            comma,
            month_first,
            months: Months(names.into_iter().zip(of.iter().copied()).collect()),
            blanks,
            pairs: yes.into_iter().zip(no).collect(),
        })
    }
}

/// Decimal mark and grouping, the readings a number can have.
const MARKS: [(u8, u8); 6] = [
    (b'.', b','),
    (b'.', b' '),
    (b'.', b'\''),
    (b',', b'.'),
    (b',', b' '),
    (b',', b'\''),
];
const POINT: u8 = 0b000_111;
const COMMA: u8 = 0b111_000;
const ORDERS: [Order; 3] = [Order::Ymd, Order::Dmy, Order::Mdy];

/// Why a column stayed text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    /// It is a type, or plainly text.
    None,
    /// Numbers that are more likely codes: `007`, 16 digits, `1E5`.
    Codes,
    /// 95% or more fit one type.
    Nearly,
    MixedMarks,
    MixedCurrency,
    MixedPercent,
    MixedOrder,
    MixedOffsets,
}

impl Why {
    fn name(self) -> &'static str {
        match self {
            Why::None => "",
            Why::Codes => "codes",
            Why::Nearly => "nearly",
            Why::MixedMarks => "mixed-marks",
            Why::MixedCurrency => "mixed-currency",
            Why::MixedPercent => "mixed-percent",
            Why::MixedOrder => "mixed-order",
            Why::MixedOffsets => "mixed-offsets",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Guess {
    pub kind: Kind,
    /// The type that nearly fits, or would but for `why`.
    pub near: Kind,
    /// Cells that do not fit `near`.
    pub misfits: u64,
    pub why: Why,
    /// Two readings fit and differ.
    pub ask: bool,
    /// The cells themselves settle the decimal mark, or the order of day
    /// and month: evidence for the file's other columns.
    pub sure: bool,
    pub example: Vec<u8>,
    pub mark: u8,
    pub group: u8,
    pub percent: bool,
    pub order: Order,
    pub offset: Option<i16>,
    pub look: Look,
    /// Blank words met, with how many cells.
    pub blanks: Vec<(Vec<u8>, u64)>,
    pub yes: Vec<u8>,
    pub no: Vec<u8>,
    pub filled: u64,
}

fn kind_name(k: Kind) -> &'static str {
    match k {
        Kind::Text => "text",
        Kind::Number => "number",
        Kind::Date => "date",
        Kind::DateTime => "datetime",
        Kind::Bool => "bool",
    }
}

impl Guess {
    pub fn to_json(&self) -> String {
        let l = &self.look;
        let order = match self.order {
            Order::Ymd => "ymd",
            Order::Dmy => "dmy",
            _ => "mdy",
        };
        let mut o = format!(
            "{{\"kind\":\"{}\",\"near\":\"{}\",\"misfits\":{},\"why\":\"{}\",\"ask\":{},\"sure\":{},\"mark\":{},\"group\":{},\"percent\":{},\"order\":\"{order}\",\"offset\":{},\"filled\":{},\"look\":{{\"sep\":{},\"shortYear\":{},\"names\":{},\"padded\":{},\"time\":{},\"seconds\":{},\"half\":{},\"tee\":{}}},\"example\":",
            kind_name(self.kind),
            kind_name(self.near),
            self.misfits,
            self.why.name(),
            self.ask,
            self.sure,
            self.mark,
            self.group,
            self.percent,
            self.offset.map_or("null".into(), |x| x.to_string()),
            self.filled,
            l.sep,
            l.short_year,
            l.names,
            l.padded,
            l.time,
            l.seconds,
            l.half,
            l.tee,
        )
        .into_bytes();
        json(cut(&self.example, 80), &mut o);
        o.extend_from_slice(b",\"yes\":");
        json(&self.yes, &mut o);
        o.extend_from_slice(b",\"no\":");
        json(&self.no, &mut o);
        o.extend_from_slice(b",\"blanks\":[");
        for (i, (b, n)) in self.blanks.iter().enumerate() {
            o.extend_from_slice(if i > 0 { b",[" } else { b"[" });
            json(b, &mut o);
            o.extend_from_slice(format!(",{n}]").as_bytes());
        }
        o.extend_from_slice(b"]}");
        String::from_utf8(o).unwrap_or_default()
    }
}

/// What the cells so far allow.
pub struct Evidence {
    hints: Hints,
    /// Cells with text that is not a blank word.
    filled: u64,
    blanks: Vec<u64>,
    // Numbers.
    numbers: u64,
    marks: u8,
    /// Cells only one mark explains.
    point: u64,
    comma: u64,
    /// A mark or a group was seen under these readings.
    grouped: u8,
    marked: Vec<u8>,
    codes: u64,
    currency: Option<Vec<u8>>,
    currencies: bool,
    percents: u64,
    // Dates.
    dates: u64,
    orders: u8,
    /// Cells only one of day first and month first explains.
    day_first: u64,
    month_first: u64,
    other_order: bool,
    timed: u64,
    offset: Option<Option<i16>>,
    offsets: bool,
    look: Look,
    dated: Vec<u8>,
    // Yes and no.
    /// Pairs still possible, and which of their words were met.
    pairs: Vec<(usize, bool, bool)>,
    words: bool,
}

impl Evidence {
    pub fn new(hints: Hints) -> Evidence {
        Evidence {
            blanks: vec![0; hints.blanks.len()],
            pairs: (0..hints.pairs.len()).map(|k| (k, false, false)).collect(),
            hints,
            filled: 0,
            numbers: 0,
            marks: POINT | COMMA,
            point: 0,
            comma: 0,
            grouped: 0,
            marked: Vec::new(),
            codes: 0,
            currency: None,
            currencies: false,
            percents: 0,
            dates: 0,
            orders: 7,
            day_first: 0,
            month_first: 0,
            other_order: false,
            timed: 0,
            offset: None,
            offsets: false,
            look: Look::default(),
            dated: Vec::new(),
            words: true,
        }
    }

    /// One text and how many cells have it.
    pub fn add(&mut self, t: &[u8], n: u64) {
        if t.is_empty() {
            return;
        }
        if let Some(k) = self.hints.blanks.iter().position(|b| b == t) {
            self.blanks[k] += n;
            // Among yes and no, or text, it is a word like any other.
            self.words = false;
            return;
        }
        // What came before this value: it may stand for many cells itself.
        let before = self.filled;
        self.filled += n;
        if self.words {
            self.word(t);
        }
        // Far past any hope of a type, stop looking.
        let hopeless = |fit: u64| before > 10_000 && fit * 2 < before;
        let digit = t.iter().take(400).any(u8::is_ascii_digit);
        if !digit {
            return;
        }
        if !hopeless(self.dates) && self.date(t, n) {
            return;
        }
        if !hopeless(self.numbers + self.codes) {
            self.number(t, n);
        }
    }

    fn word(&mut self, t: &[u8]) {
        let mut low = Vec::new();
        if t.len() < 40 {
            fold(trim(t), &mut low);
        }
        // A word rules out every pair it is not in.
        let words = &self.hints.pairs;
        self.pairs.retain_mut(|p| {
            let (yes, no) = &words[p.0];
            p.1 |= low == *yes;
            p.2 |= low == *no;
            low == *yes || low == *no
        });
        self.words = !self.pairs.is_empty();
    }

    fn number(&mut self, t: &[u8], n: u64) {
        let mut d = Digits::default();
        let (fit, grouped, shape) = match simple(t) {
            Some(fit) => (fit, 0, Some((None, false))),
            None => readings(t, &mut d),
        };
        let Some((currency, percent)) = shape else {
            let lenient = MARKS
                .iter()
                .any(|&(m, g)| number::parse(t, m, g, false, &mut d).is_some());
            if lenient {
                self.codes += n;
            }
            return;
        };
        self.numbers += n;
        self.percents += if percent { n } else { 0 };
        match (fit & POINT != 0, fit & COMMA != 0) {
            (true, false) => self.point += n,
            (false, true) => self.comma += n,
            _ => {
                // Both fit: they differ when there is a mark to disagree on.
                if self.marked.is_empty() && t.iter().any(|b| matches!(b, b'.' | b',')) {
                    self.marked = t.to_vec();
                }
            }
        }
        self.marks &= fit;
        self.grouped |= grouped;
        match (&self.currency, currency) {
            (None, Some(c)) => {
                self.currency = Some(c);
            }
            (Some(a), Some(b)) if *a != b => self.currencies = true,
            _ => {}
        }
    }

    fn date(&mut self, t: &[u8], n: u64) -> bool {
        if t.len() < 6 || t.len() > 80 {
            return false;
        }
        let mut fit = 0u8;
        let mut last = None;
        for (k, &o) in ORDERS.iter().enumerate() {
            if let Some(m) = date(t, o, &self.hints.months, true) {
                fit |= 1 << k;
                last = Some(m);
            }
        }
        let Some(m) = last else {
            return false;
        };
        if self.dates == 0 {
            self.look = m.look;
        } else {
            let l = &mut self.look;
            l.padded &= m.look.padded;
            l.short_year |= m.look.short_year;
            l.time |= m.look.time;
            l.seconds |= m.look.seconds;
            l.half |= m.look.half;
            l.tee |= m.look.tee;
        }
        self.dates += n;
        match fit {
            2 => self.day_first += n,
            4 => self.month_first += n,
            6 if self.dated.is_empty() && !same_day(t, &self.hints.months) => {
                self.dated = t.to_vec();
            }
            _ => {}
        }
        self.orders &= fit;
        self.other_order |= self.orders == 0;
        if m.look.time {
            self.timed += n;
            match self.offset {
                None => self.offset = Some(m.offset),
                Some(o) if o != m.offset => self.offsets = true,
                _ => {}
            }
        }
        true
    }

    pub fn guess(self) -> Guess {
        let words: u64 = self.blanks.iter().sum();
        let mut g = Guess {
            kind: Kind::Text,
            near: Kind::Text,
            misfits: 0,
            why: Why::None,
            ask: false,
            sure: false,
            example: Vec::new(),
            mark: b'.',
            group: 0,
            percent: false,
            order: Order::Ymd,
            offset: None,
            look: self.look,
            blanks: Vec::new(),
            yes: Vec::new(),
            no: Vec::new(),
            filled: self.filled + words,
        };
        if self.filled == 0 {
            return g;
        }
        if self.words
            && let Some(&(k, _, _)) = self.pairs.iter().find(|p| p.1 && p.2)
        {
            g.kind = Kind::Bool;
            (g.yes, g.no) = self.hints.pairs[k].clone();
            return g;
        }
        let nearly = |fit: u64| fit * 100 >= self.filled * 95;
        if self.dates > 0 && nearly(self.dates) {
            g.near = if self.timed > 0 {
                Kind::DateTime
            } else {
                Kind::Date
            };
            g.misfits = self.filled - self.dates;
            let both = self.orders & 6 == 6;
            g.order = match self.orders {
                o if o & 1 != 0 => Order::Ymd,
                2 => Order::Dmy,
                4 => Order::Mdy,
                _ if self.month_first > self.day_first
                    || (self.month_first == self.day_first && self.hints.month_first) =>
                {
                    Order::Mdy
                }
                _ => Order::Dmy,
            };
            g.offset = self.offset.flatten();
            g.why = if self.other_order {
                Why::MixedOrder
            } else if self.offsets {
                Why::MixedOffsets
            } else if g.misfits > 0 {
                Why::Nearly
            } else {
                Why::None
            };
            if g.why == Why::None {
                g.kind = g.near;
                g.ask = both && !self.dated.is_empty();
                g.sure = matches!(self.orders, 2 | 4);
                g.example = self.dated;
            }
        } else if self.numbers > 0 && self.codes > 0 && nearly(self.numbers + self.codes) {
            g.near = Kind::Number;
            g.why = Why::Codes;
            g.misfits = self.codes;
        } else if self.codes == 0 && self.numbers > 0 && nearly(self.numbers) {
            g.near = Kind::Number;
            g.misfits = self.filled - self.numbers;
            let (p, c) = (self.marks & POINT, self.marks & COMMA);
            let comma = match (p != 0, c != 0) {
                (true, false) => false,
                (false, true) => true,
                (true, true) => self.hints.comma,
                _ => self.comma > self.point,
            };
            g.mark = if comma { b',' } else { b'.' };
            let left = if comma { c } else { p };
            g.group = MARKS
                .iter()
                .enumerate()
                .find(|(k, _)| left & self.grouped & (1 << k) != 0)
                .map_or(0, |(_, m)| m.1);
            g.percent = self.percents == self.numbers;
            g.why = if self.marks == 0 {
                Why::MixedMarks
            } else if self.currencies {
                Why::MixedCurrency
            } else if self.percents > 0 && !g.percent {
                Why::MixedPercent
            } else if g.misfits > 0 {
                Why::Nearly
            } else {
                Why::None
            };
            if g.why == Why::None {
                g.kind = Kind::Number;
                g.ask = p != 0 && c != 0 && !self.marked.is_empty();
                g.sure = (p != 0) != (c != 0);
                g.example = self.marked;
            }
        } else if self.codes > 0 && nearly(self.codes) {
            g.near = Kind::Number;
            g.why = Why::Codes;
            g.misfits = self.codes;
        }
        if g.near != Kind::Text {
            g.blanks = self
                .hints
                .blanks
                .iter()
                .cloned()
                .zip(self.blanks)
                .filter(|b| b.1 > 0)
                .collect();
        }
        g
    }
}

/// Which of [`MARKS`] take `t`, which of those saw it grouped, and its
/// currency and whether it is a percentage.
#[allow(clippy::type_complexity)]
fn readings(t: &[u8], d: &mut Digits) -> (u8, u8, Option<(Option<Vec<u8>>, bool)>) {
    let (mut fit, mut grouped, mut shape) = (0, 0, None);
    for (k, &(mark, group)) in MARKS.iter().enumerate() {
        if let Some(s) = number::parse(t, mark, group, true, d) {
            fit |= 1 << k;
            grouped |= u8::from(s.grouped) << k;
            shape = Some((s.currency.map(<[u8]>::to_vec), s.percent));
        }
    }
    (fit, grouped, shape)
}

/// The same answer at once for the commonest numbers: digits, perhaps a
/// minus, and perhaps a point whose decimals can be no group of three.
fn simple(t: &[u8]) -> Option<u8> {
    let s = t.strip_prefix(b"-").unwrap_or(t);
    let whole = s
        .iter()
        .position(|b| !b.is_ascii_digit())
        .unwrap_or(s.len());
    if whole == 0 || whole > 15 || (whole > 1 && s[0] == b'0') {
        return None;
    }
    let (point, rest) = match s[whole..].split_first() {
        None => return Some(POINT | COMMA),
        Some(x) => x,
    };
    let plain = *point == b'.'
        && !rest.is_empty()
        && rest.len() != 3
        && rest.len() < 100
        && rest.iter().all(u8::is_ascii_digit);
    plain.then_some(POINT)
}

/// Day first and month first give the same date (`04/04/2026`).
fn same_day(t: &[u8], months: &Months) -> bool {
    date(t, Order::Dmy, months, true).map(|m| m.days)
        == date(t, Order::Mdy, months, true).map(|m| m.days)
}

/// [`Work`] that guesses one column.
pub struct GuessWork {
    table: Table,
    col: usize,
    evidence: Option<Evidence>,
    at: usize,
}

impl GuessWork {
    pub fn new(table: &Table, col: usize, hints: Hints) -> Result<GuessWork> {
        table.col(col)?;
        Ok(GuessWork {
            table: table.clone(),
            col,
            evidence: Some(Evidence::new(hints)),
            at: 0,
        })
    }
}

impl Work for GuessWork {
    fn step(&mut self) -> Result<bool> {
        let text = &self.table.cols[self.col].text;
        let Some(e) = &mut self.evidence else {
            return Ok(true);
        };
        match &self.table.view {
            // Whole chunks, each different value once.
            None => {
                if let Some(c) = text.chunks.get(self.at) {
                    c.tally(|t, n| {
                        if let Some(t) = t {
                            e.add(t, n as u64);
                        }
                    });
                }
            }
            Some(v) => {
                for &i in v.iter().skip(self.at * CHUNK).take(CHUNK) {
                    if let Some(t) = text.get(i as usize) {
                        e.add(t, 1);
                    }
                }
            }
        }
        self.at += 1;
        Ok(self.at * CHUNK >= self.table.rows())
    }

    fn progress(&self) -> f32 {
        part(self.at * CHUNK, self.table.rows())
    }

    fn finish(mut self: Box<Self>) -> Result<(Output, u64)> {
        let e = self.evidence.take().ok_or(Error::BadHandle)?;
        Ok((Output::Json(e.guess().to_json()), 0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_short_way_agrees() {
        let bits = [
            "0",
            "7",
            "12",
            "123",
            "999999999999999",
            "-",
            ".",
            ",",
            "+",
            " ",
            "%",
            "5.50",
        ];
        let mut met = 0;
        for a in bits {
            for b in bits {
                for c in bits {
                    for e in bits {
                        let t = [a, b, c, e].concat();
                        if let Some(fit) = simple(t.as_bytes()) {
                            met += 1;
                            let (f, g, s) = readings(t.as_bytes(), &mut Digits::default());
                            assert_eq!((f, g, s), (fit, 0, Some((None, false))), "{t}");
                        }
                    }
                }
            }
        }
        assert!(met > 200, "{met}");
    }
}
