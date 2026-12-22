//! Dates and times of day, as written. Clock readings are never shifted: an
//! offset is noted, not applied.

use crate::text::{char_len, fold, trim};

/// The order of a date's parts, or how a number stands for one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Order {
    Ymd,
    Dmy,
    Mdy,
    /// Excel's day numbers: 1 is 1900-01-01, with its 29 February 1900.
    Excel1900,
    /// Day 0 is 1904-01-01.
    Excel1904,
}

impl Order {
    pub fn from_code(c: u8) -> Option<Order> {
        Some(match c {
            0 => Order::Ymd,
            1 => Order::Dmy,
            2 => Order::Mdy,
            3 => Order::Excel1900,
            4 => Order::Excel1904,
            _ => return None,
        })
    }
}

/// Names of the months, lower case and without a point, from the host.
#[derive(Clone, Default, Debug, PartialEq, Eq)]
pub struct Months(pub Vec<(Vec<u8>, u8)>);

impl Months {
    fn find(&self, s: &[u8]) -> Option<u32> {
        let mut low = Vec::new();
        fold(s, &mut low);
        self.0.iter().find(|m| m.0 == low).map(|m| u32::from(m.1))
    }
}

/// How the text looked, to show dates the same way elsewhere.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Look {
    pub sep: u8,
    pub short_year: bool,
    pub names: bool,
    /// Day and month in two digits.
    pub padded: bool,
    pub time: bool,
    pub seconds: bool,
    pub half: bool,
    pub tee: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Moment {
    /// Days since 1970-01-01.
    pub days: i32,
    /// Milliseconds since midnight.
    pub ms: u32,
    /// Minutes east of Greenwich, when written.
    pub offset: Option<i16>,
    pub look: Look,
}

pub fn leap(y: i32) -> bool {
    y % 4 == 0 && (y % 100 != 0 || y % 400 == 0)
}

pub fn month_days(y: i32, m: u32) -> u32 {
    match m {
        2 => 28 + u32::from(leap(y)),
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Days since 1970-01-01 of a Gregorian date, for years 1 to 9999.
pub fn days(y: i32, m: u32, d: u32) -> Option<i32> {
    if !(1..=9999).contains(&y) || !(1..=12).contains(&m) || d == 0 || d > month_days(y, m) {
        return None;
    }
    // Years from March, so the leap day is last.
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let of_era = y.rem_euclid(400);
    let doy = (153 * ((m as i32 + 9) % 12) + 2) / 5 + d as i32 - 1;
    Some(era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + doy - 719_468)
}

/// Year, month, day of a day number.
pub fn civil(days: i32) -> (i32, u32, u32) {
    let z = i64::from(days) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y as i32, m as u32, (doy - (153 * mp + 2) / 5 + 1) as u32)
}

enum Tok {
    Num(u32, usize),
    Name(u32),
}

fn number(s: &[u8], i: &mut usize, most: usize) -> Option<(u32, usize)> {
    let from = *i;
    let mut n = 0;
    while let Some(b) = s.get(*i).filter(|b| b.is_ascii_digit()) {
        if *i - from == most {
            return None;
        }
        n = n * 10 + u32::from(b - b'0');
        *i += 1;
    }
    (*i > from).then_some((n, *i - from))
}

fn token(s: &[u8], i: &mut usize, months: &Months) -> Option<Tok> {
    if s.get(*i)?.is_ascii_digit() {
        return number(s, i, 4).map(|(n, w)| Tok::Num(n, w));
    }
    let from = *i;
    while let Some(&b) = s.get(*i) {
        if !b.is_ascii_alphabetic() && b < 0x80 {
            break;
        }
        *i += char_len(&s[*i..]);
    }
    months.find(&s[from..*i]).map(Tok::Name)
}

/// One or two characters between the parts.
fn separator<'a>(s: &'a [u8], i: &mut usize) -> Option<&'a [u8]> {
    let from = *i;
    while *i - from < 2 && matches!(s.get(*i), Some(b'-' | b'/' | b'.' | b' ' | b',')) {
        *i += 1;
    }
    (*i > from).then(|| &s[from..*i])
}

/// Reads a date, with a time of day or without.
pub fn parse(text: &[u8], order: Order, months: &Months, strict: bool) -> Option<Moment> {
    let s = trim(text);
    if s.len() > 80 {
        return None;
    }
    let mut look = Look::default();
    if matches!(order, Order::Excel1900 | Order::Excel1904) {
        return serial(s, order);
    }
    if s.len() < 6 {
        return None;
    }
    let mut i = 0;
    let (y, m, d);
    if !strict && order == Order::Ymd && s.len() >= 8 && s[..8].iter().all(u8::is_ascii_digit) {
        let n = s[..8].iter().fold(0, |n, b| n * 10 + u32::from(b - b'0'));
        (y, m, d) = (n / 10_000, n / 100 % 100, n % 100);
        i = 8;
        look.padded = true;
    } else {
        let a = token(s, &mut i, months)?;
        let one = separator(s, &mut i)?;
        let b = token(s, &mut i, months)?;
        let two = separator(s, &mut i)?;
        let c = token(s, &mut i, months)?;
        look.sep = one[0];
        look.names = matches!((&a, &b, &c), (Tok::Name(_), _, _) | (_, Tok::Name(_), _));
        // "4-3/2026" is no date; "March 4, 2026" is.
        if !look.names && (one != two || one[0] == b',' || one == b"  ") {
            return None;
        }
        let (yt, mt, dt) = match order {
            Order::Ymd => (a, b, c),
            Order::Dmy => (c, b, a),
            _ => (c, a, b),
        };
        let Tok::Num(yn, yw) = yt else { return None };
        let Tok::Num(dn, dw) = dt else { return None };
        let (mn, mw) = match mt {
            Tok::Name(n) => (n, 2),
            Tok::Num(n, w) => (n, w),
        };
        if dw > 2 || mw > 2 {
            return None;
        }
        y = match yw {
            4 => yn,
            2 if order != Order::Ymd => {
                look.short_year = true;
                // Excel's window: 00 to 29 are 2000 to 2029.
                if yn < 30 { 2000 + yn } else { 1900 + yn }
            }
            _ => return None,
        };
        look.padded = dw == 2 && mw == 2;
        (m, d) = (mn, dn);
    }
    let days = days(y as i32, m, d)?;
    if i == s.len() {
        return Some(Moment {
            days,
            ms: 0,
            offset: None,
            look,
        });
    }
    match s[i] {
        b'T' | b't' => {
            look.tee = true;
            i += 1;
        }
        b' ' => i += 1,
        b',' if s.get(i + 1) == Some(&b' ') => i += 2,
        _ => return None,
    }
    let (ms, offset) = clock(&s[i..], &mut look)?;
    Some(Moment {
        days,
        ms,
        offset,
        look,
    })
}

/// `HH:mm`, `HH:mm:ss`, `HH:mm:ss.fff`, then AM or PM, then an offset.
fn clock(s: &[u8], look: &mut Look) -> Option<(u32, Option<i16>)> {
    look.time = true;
    let mut i = 0;
    let (mut h, _) = number(s, &mut i, 2)?;
    if s.get(i) != Some(&b':') {
        return None;
    }
    i += 1;
    let (m, w) = number(s, &mut i, 2)?;
    if w != 2 {
        return None;
    }
    let (mut sec, mut ms) = (0, 0);
    if s.get(i) == Some(&b':') {
        i += 1;
        let (n, w) = number(s, &mut i, 2)?;
        if w != 2 {
            return None;
        }
        sec = n;
        look.seconds = true;
        if matches!(s.get(i), Some(b'.' | b',')) {
            i += 1;
            let from = i;
            let mut unit = 100;
            while let Some(b) = s.get(i).filter(|b| b.is_ascii_digit()) {
                ms += u32::from(b - b'0') * unit;
                unit /= 10;
                i += 1;
            }
            if i == from {
                return None;
            }
        }
    }
    if s.get(i) == Some(&b' ') {
        i += 1;
    }
    if let (Some(a), Some(b'm' | b'M')) = (s.get(i), s.get(i + 1)) {
        let pm = match a {
            b'a' | b'A' => false,
            b'p' | b'P' => true,
            _ => return None,
        };
        if !(1..=12).contains(&h) {
            return None;
        }
        h = h % 12 + if pm { 12 } else { 0 };
        look.half = true;
        i += 2;
        if s.get(i) == Some(&b' ') {
            i += 1;
        }
    }
    if h > 23 || m > 59 || sec > 59 {
        return None;
    }
    let mut offset = None;
    match s.get(i) {
        None => {}
        Some(b'Z' | b'z') => {
            offset = Some(0);
            i += 1;
        }
        Some(&c @ (b'+' | b'-')) => {
            i += 1;
            let (n, w) = number(s, &mut i, 4)?;
            let (oh, om) = match w {
                4 => (n / 100, n % 100),
                1 | 2 if s.get(i) == Some(&b':') => {
                    i += 1;
                    let (m, w) = number(s, &mut i, 2)?;
                    if w != 2 {
                        return None;
                    }
                    (n, m)
                }
                1 | 2 => (n, 0),
                _ => return None,
            };
            if oh > 14 || om > 59 {
                return None;
            }
            let min = (oh * 60 + om) as i16;
            offset = Some(if c == b'-' { -min } else { min });
        }
        _ => return None,
    }
    // A space with nothing after it was trimmed away, so it is a mistake.
    (i == s.len() && s.last() != Some(&b' '))
        .then_some((((h * 60 + m) * 60 + sec) * 1000 + ms, offset))
}

fn serial(s: &[u8], order: Order) -> Option<Moment> {
    let mut d = crate::number::Digits::default();
    crate::number::parse(s, b'.', 0, false, &mut d)
        .or_else(|| crate::number::parse(s, b',', 0, false, &mut d))?;
    let x = d.approx();
    if !(0.0..2_958_466.0).contains(&x) {
        return None;
    }
    let mut n = x.floor() as i32;
    let mut ms = ((x - x.floor()) * 86_400_000.0).round() as u32;
    if ms >= 86_400_000 {
        ms = 0;
        n += 1;
    }
    let base = match order {
        Order::Excel1904 => days(1904, 1, 1)?,
        // Day 60 is Excel's 29 February 1900, which never was.
        _ if n == 60 || n == 0 => return None,
        _ if n < 60 => days(1899, 12, 31)?,
        _ => days(1899, 12, 30)?,
    };
    if civil(base + n).0 > 9999 {
        return None;
    }
    Some(Moment {
        days: base + n,
        ms,
        offset: None,
        look: Look {
            time: ms != 0,
            seconds: ms != 0,
            ..Look::default()
        },
    })
}

/// `2026-03-04`.
pub fn iso_date(days: i32, out: &mut Vec<u8>) {
    let (y, m, d) = civil(days);
    out.extend_from_slice(format!("{y:04}-{m:02}-{d:02}").as_bytes());
}

/// `2026-03-04T13:05:09`, with thousandths when there are any, and the
/// offset when the column has one.
pub fn iso_time(ms: i64, offset: Option<i16>, out: &mut Vec<u8>) {
    const DAY: i64 = 86_400_000;
    iso_date(ms.div_euclid(DAY) as i32, out);
    let t = ms.rem_euclid(DAY);
    let (h, m, s, f) = (t / 3_600_000, t / 60_000 % 60, t / 1000 % 60, t % 1000);
    out.extend_from_slice(format!("T{h:02}:{m:02}:{s:02}").as_bytes());
    if f != 0 {
        out.extend_from_slice(format!(".{f:03}").as_bytes());
    }
    match offset {
        None => {}
        Some(0) => out.push(b'Z'),
        Some(o) => {
            let sign = if o < 0 { '-' } else { '+' };
            let a = o.unsigned_abs();
            out.extend_from_slice(format!("{sign}{:02}:{:02}", a / 60, a % 60).as_bytes());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calendar_round_trip() {
        assert_eq!(days(1970, 1, 1), Some(0));
        assert_eq!(days(2000, 3, 1), Some(11_017));
        assert_eq!(days(2025, 2, 29), None);
        let (a, b) = (days(1, 1, 1).unwrap(), days(9999, 12, 31).unwrap());
        let mut n = a;
        let mut want = (1, 1, 1);
        while n <= b {
            let got = civil(n);
            assert_eq!(got, want);
            assert_eq!(days(got.0, got.1, got.2), Some(n));
            want = if want.2 < month_days(want.0, want.1) {
                (want.0, want.1, want.2 + 1)
            } else if want.1 < 12 {
                (want.0, want.1 + 1, 1)
            } else {
                (want.0 + 1, 1, 1)
            };
            n += 1;
        }
    }

    #[test]
    fn forms() {
        let months = Months(vec![
            (b"mar".to_vec(), 3),
            (b"mars".to_vec(), 3),
            ("août".into(), 8),
        ]);
        let iso = |s: &str, o| {
            let m = parse(s.as_bytes(), o, &months, true)?;
            let mut b = Vec::new();
            iso_time(
                i64::from(m.days) * 86_400_000 + i64::from(m.ms),
                m.offset,
                &mut b,
            );
            String::from_utf8(b).ok()
        };
        use Order::*;
        for (s, o, want) in [
            ("2026-03-04", Ymd, Some("2026-03-04T00:00:00")),
            ("03/04/2026", Dmy, Some("2026-04-03T00:00:00")),
            ("03/04/2026", Mdy, Some("2026-03-04T00:00:00")),
            ("4.3.26", Dmy, Some("2026-03-04T00:00:00")),
            ("4.3.30", Dmy, Some("1930-03-04T00:00:00")),
            ("4 mars 2026", Dmy, Some("2026-03-04T00:00:00")),
            ("15 AOÛT 2026", Dmy, Some("2026-08-15T00:00:00")),
            ("Mar 4, 2026", Mdy, Some("2026-03-04T00:00:00")),
            ("2026-03-04T13:05:09Z", Ymd, Some("2026-03-04T13:05:09Z")),
            (
                "2026-03-04 13:05:09.5 +01:00",
                Ymd,
                Some("2026-03-04T13:05:09.500+01:00"),
            ),
            ("3/4/2026 1:05 PM", Mdy, Some("2026-03-04T13:05:00")),
            ("3/4/2026 12:05 AM", Mdy, Some("2026-03-04T00:05:00")),
            ("30/02/2026", Dmy, None),
            ("29/02/2025", Dmy, None),
            ("2026-13-01", Ymd, None),
            ("4-3/2026", Dmy, None),
            ("4-3-026", Dmy, None),
            ("2026-03-04 25:00", Ymd, None),
            ("2026-03-04 13:05 PMx", Ymd, None),
            ("1.234.567", Dmy, None),
            ("2026-03-04 ", Ymd, Some("2026-03-04T00:00:00")),
        ] {
            assert_eq!(iso(s, o).as_deref(), want, "{s:?}");
        }
        let x = |s: &str, o| parse(s.as_bytes(), o, &months, false).map(|m| civil(m.days));
        assert_eq!(x("1", Excel1900), Some((1900, 1, 1)));
        assert_eq!(x("59", Excel1900), Some((1900, 2, 28)));
        assert_eq!(x("60", Excel1900), None);
        assert_eq!(x("61", Excel1900), Some((1900, 3, 1)));
        assert_eq!(x("46085", Excel1900), Some((2026, 3, 4)));
        assert_eq!(x("0", Excel1904), Some((1904, 1, 1)));
        assert_eq!(x("20260304", Ymd), Some((2026, 3, 4)));
    }
}
