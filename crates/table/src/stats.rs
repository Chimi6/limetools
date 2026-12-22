//! A column's summary, exact where its numbers are.

use crate::column::{CHUNK, Table};
use crate::date::{iso_date, iso_time};
use crate::job::{Output, Work, across};
use crate::number::{decimal, fifteen, mean};
use crate::read::Data;
use crate::text::json;
use crate::{Error, Result};

/// [`Work`] over some rows and columns: a column's summary, or that of a
/// selected block.
pub struct Stats {
    table: Table,
    cols: Vec<usize>,
    from: usize,
    to: usize,
    at: usize,
    c: usize,
    filled: u64,
    missing: u64,
    problems: u64,
    longest: usize,
    /// Smallest and largest, as the column's own steps.
    low: Option<(i64, i64)>,
    lowf: Option<(f64, f64)>,
    /// Exact sums by scale, and a compensated one of the rest.
    exact: [i128; 10],
    sum: f64,
    lost: f64,
    approx: bool,
    numbers: u64,
}

impl Stats {
    pub fn new(table: &Table, cols: &[usize], from: usize, n: usize) -> Result<Stats> {
        for &c in cols {
            table.col(c)?;
        }
        let from = from.min(table.rows());
        Ok(Stats {
            to: from.saturating_add(n).min(table.rows()),
            table: table.clone(),
            cols: cols.to_vec(),
            from,
            at: from,
            c: 0,
            filled: 0,
            missing: 0,
            problems: 0,
            longest: 0,
            low: None,
            lowf: None,
            exact: [0; 10],
            sum: 0.0,
            lost: 0.0,
            approx: false,
            numbers: 0,
        })
    }

    /// Neumaier's sum.
    fn add(&mut self, x: f64) {
        let t = self.sum + x;
        self.lost += if self.sum.abs() >= x.abs() {
            (self.sum - t) + x
        } else {
            (x - t) + self.sum
        };
        self.sum = t;
    }
}

impl Work for Stats {
    fn step(&mut self) -> Result<bool> {
        let Some(&col) = self.cols.get(self.c) else {
            return Ok(true);
        };
        let c = self.table.cols[col].clone();
        let to = (self.at + CHUNK).min(self.to);
        for i in self.at..to {
            let id = self.table.id(i);
            if c.blank(id) {
                self.missing += 1;
                continue;
            }
            self.filled += 1;
            // Characters, not bytes; bytes that are no text count one each.
            let t = c.text.get(id).unwrap_or_default();
            if t.len() > self.longest {
                let n = t.iter().filter(|&&b| b & 0xc0 != 0x80).count();
                self.longest = self.longest.max(n);
            }
            let Some(v) = &c.values else { continue };
            if v.problem.get(id) {
                self.problems += 1;
                continue;
            }
            match &v.data {
                Data::Exact(v, s) => {
                    let n = v[id];
                    self.exact[*s as usize] += i128::from(n);
                    self.numbers += 1;
                    self.low = Some(self.low.map_or((n, n), |l| (l.0.min(n), l.1.max(n))));
                }
                Data::Approx(v) => {
                    let x = v[id];
                    self.approx = true;
                    self.numbers += 1;
                    self.add(x);
                    self.lowf = Some(self.lowf.map_or((x, x), |l| (l.0.min(x), l.1.max(x))));
                }
                Data::Date(v) => {
                    let n = i64::from(v[id]);
                    self.low = Some(self.low.map_or((n, n), |l| (l.0.min(n), l.1.max(n))));
                }
                Data::Time(v) => {
                    let n = v[id];
                    self.low = Some(self.low.map_or((n, n), |l| (l.0.min(n), l.1.max(n))));
                }
                Data::Bool(_) | Data::Text => {}
            }
        }
        self.at = to;
        if to == self.to {
            self.at = self.from;
            self.c += 1;
        }
        Ok(self.c == self.cols.len())
    }

    fn progress(&self) -> f32 {
        across(
            self.c,
            self.cols.len(),
            self.at - self.from,
            self.to - self.from,
        )
    }

    fn finish(mut self: Box<Self>) -> Result<(Output, u64)> {
        let mut o = format!(
            "{{\"filled\":{},\"missing\":{},\"problems\":{},\"longest\":{},\"numbers\":{},\"exact\":{}",
            self.filled, self.missing, self.problems, self.longest, self.numbers, !self.approx
        )
        .into_bytes();
        let mut put = |name: &str, v: &[u8]| {
            o.extend_from_slice(format!(",\"{name}\":").as_bytes());
            json(v, &mut o);
        };
        if let [col] = self.cols[..] {
            let v = self.table.cols[col].values.clone();
            let show = |n: i64| {
                let mut b = Vec::new();
                match v.as_ref().map(|v| (&v.data, v.spec.offset)) {
                    Some((Data::Exact(_, s), _)) => b = decimal(i128::from(n), *s).into_bytes(),
                    Some((Data::Date(_), _)) => iso_date(n as i32, &mut b),
                    Some((Data::Time(_), at)) => iso_time(n, at, &mut b),
                    _ => {}
                }
                b
            };
            if let Some((a, b)) = self.low {
                put("min", &show(a));
                put("max", &show(b));
            } else if let Some((a, b)) = self.lowf {
                put("min", fifteen(a).as_bytes());
                put("max", fifteen(b).as_bytes());
            }
        }
        if self.numbers > 0 {
            // All scales as one.
            let scale = self.exact.iter().rposition(|&x| x != 0).unwrap_or(0);
            let mut total = Some(0i128);
            for (s, &x) in self.exact.iter().enumerate() {
                let up = 10i128.pow((scale.max(s) - s) as u32);
                total = total.and_then(|t| t.checked_add(x.checked_mul(up)?));
            }
            match total {
                Some(t) if !self.approx => {
                    put("sum", decimal(t, scale as u32).as_bytes());
                    let m = mean(t, scale as u32, self.numbers).ok_or(Error::BadOptions)?;
                    put("mean", m.as_bytes());
                }
                _ => {
                    for s in 0..10 {
                        let x = self.exact[s] as f64 / 10f64.powi(s as i32);
                        self.add(x);
                    }
                    let x = self.sum + self.lost;
                    put("sum", fifteen(x).as_bytes());
                    put("mean", fifteen(x / self.numbers as f64).as_bytes());
                }
            }
        }
        o.push(b'}');
        Ok((
            Output::Json(String::from_utf8(o).unwrap_or_default()),
            self.filled,
        ))
    }
}
