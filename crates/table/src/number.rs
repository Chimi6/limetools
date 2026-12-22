//! Numbers as people and programs write them.
//!
//! A number is read under a *decimal mark* and a *grouping character*; which
//! ones a column uses is found from all of its cells ([`crate::guess`]).

use crate::text::{space_at, trim};

/// Longest text looked at: past this it is not a number.
const LONGEST: usize = 400;

/// A number's digits, without grouping. The value is
/// `±digits × 10^(exp − frac)`.
#[derive(Default, Clone, Debug, PartialEq, Eq)]
pub struct Digits {
    pub neg: bool,
    pub digits: Vec<u8>,
    /// How many of the digits are after the mark.
    pub frac: usize,
    /// The exponent, with −2 for a percent sign.
    pub exp: i32,
}

/// What else the text had.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shape<'a> {
    pub currency: Option<&'a [u8]>,
    pub percent: bool,
    pub grouped: bool,
    pub exponent: bool,
}

/// Currency signs and codes. A code must be one of these: "SKU 12" is not
/// an amount of money.
const CURRENCIES: &[&str] = &[
    "$", "€", "£", "¥", "₩", "₹", "₽", "₺", "₪", "฿", "₫", "₴", "₦", "₱", "R$", "US$", "A$", "C$",
    "kr.", "kr", "Kr", "zł", "Kč", "Ft", "lei", "Rs", "USD", "EUR", "GBP", "JPY", "CNY", "SEK",
    "NOK", "DKK", "ISK", "CHF", "PLN", "CZK", "HUF", "RON", "BGN", "TRY", "RUB", "UAH", "INR",
    "AUD", "CAD", "NZD", "MXN", "BRL", "ZAR", "SGD", "HKD", "KRW", "THB", "ILS", "AED", "SAR",
];

fn sign_at(s: &[u8]) -> Option<(bool, usize)> {
    match s.first()? {
        b'-' => Some((true, 1)),
        b'+' => Some((false, 1)),
        0xe2 if s.starts_with("\u{2212}".as_bytes()) => Some((true, 3)),
        _ => None,
    }
}

fn sign_before(s: &[u8]) -> Option<(bool, usize)> {
    match s.last()? {
        b'-' => Some((true, 1)),
        b'+' => Some((false, 1)),
        0x92 if s.ends_with("\u{2212}".as_bytes()) => Some((true, 3)),
        _ => None,
    }
}

/// Reads `text` with decimal mark `mark` and grouping `group` (`b' '` takes
/// every kind of space; 0 allows none). `strict` refuses what is more likely
/// an identifier than an amount: a leading zero (`007`), more than 15 whole
/// digits, `+` before 7 digits or more, an exponent without a mark (`1E5`).
pub fn parse<'a>(
    text: &'a [u8],
    mark: u8,
    group: u8,
    strict: bool,
    out: &mut Digits,
) -> Option<Shape<'a>> {
    let mut s = trim(text);
    if s.is_empty() || s.len() > LONGEST {
        return None;
    }
    out.digits.clear();
    let mut sign = None;
    let mut currency = None;
    let mut percent = false;
    let mut plus = false;
    if s[0] == b'(' && s[s.len() - 1] == b')' {
        sign = Some(true);
        s = trim(&s[1..s.len() - 1]);
    }
    while !s.first()?.is_ascii_digit() && s[0] != mark {
        if let Some((neg, n)) = sign_at(s) {
            if sign.replace(neg).is_some() {
                return None;
            }
            plus = !neg;
            s = trim(&s[n..]);
        } else {
            let c = CURRENCIES
                .iter()
                .filter(|c| s.starts_with(c.as_bytes()))
                .max_by_key(|c| c.len())?;
            if currency.replace(&s[..c.len()]).is_some() {
                return None;
            }
            s = trim(&s[c.len()..]);
        }
    }
    loop {
        let last = *s.last()?;
        if last.is_ascii_digit() {
            break;
        }
        let rest;
        if last == b'%' {
            if percent {
                return None;
            }
            percent = true;
            rest = &s[..s.len() - 1];
        } else if let Some((neg, n)) = sign_before(s) {
            if sign.replace(neg).is_some() {
                return None;
            }
            rest = &s[..s.len() - n];
        } else {
            let c = CURRENCIES
                .iter()
                .filter(|c| s.ends_with(c.as_bytes()))
                .max_by_key(|c| c.len())?;
            rest = &s[..s.len() - c.len()];
            if currency.replace(&s[rest.len()..]).is_some() {
                return None;
            }
        }
        s = trim(rest);
    }
    // Digits and groups. `len` counts the current group.
    let (mut i, mut len, mut groups) = (0, 0usize, 0usize);
    let (mut threes, mut twos) = (true, group == b',');
    while i < s.len() {
        let b = s[i];
        if b.is_ascii_digit() {
            out.digits.push(b);
            len += 1;
            i += 1;
            continue;
        }
        let n = match group {
            0 => 0,
            b' ' if b != b'\t' && b != b'\n' && b != b'\r' => space_at(&s[i..]),
            g if b == g => 1,
            _ => 0,
        };
        if n == 0 {
            break;
        }
        if groups == 0 {
            threes &= (1..=3).contains(&len);
            twos &= (1..=2).contains(&len);
        } else {
            threes &= len == 3;
            twos &= len == 2;
        }
        groups += 1;
        len = 0;
        i += n;
    }
    if groups > 0 && (len != 3 || !(threes || twos)) {
        return None;
    }
    let whole = out.digits.len();
    let mut frac = 0;
    if s.get(i) == Some(&mark) {
        i += 1;
        while let Some(b) = s.get(i).filter(|b| b.is_ascii_digit()) {
            out.digits.push(*b);
            frac += 1;
            i += 1;
        }
        if frac == 0 {
            return None;
        }
    }
    if whole + frac == 0 {
        return None;
    }
    let mut exp = 0i32;
    let mut exponent = false;
    if matches!(s.get(i), Some(b'e' | b'E')) {
        i += 1;
        exponent = true;
        let neg = match s.get(i) {
            Some(b'-') => {
                i += 1;
                true
            }
            Some(b'+') => {
                i += 1;
                false
            }
            _ => false,
        };
        let from = i;
        while let Some(b) = s.get(i).filter(|b| b.is_ascii_digit()) {
            exp = exp * 10 + i32::from(b - b'0');
            i += 1;
            if i - from > 3 {
                return None;
            }
        }
        if i == from {
            return None;
        }
        if neg {
            exp = -exp;
        }
    }
    if i != s.len() {
        return None;
    }
    if strict {
        let zero = whole > 1 && out.digits[0] == b'0';
        let phone = plus && currency.is_none() && whole + frac >= 7;
        if zero || phone || whole > 15 || (exponent && frac == 0) {
            return None;
        }
    }
    out.neg = sign == Some(true);
    out.frac = frac;
    out.exp = if percent { exp - 2 } else { exp };
    Some(Shape {
        currency,
        percent,
        grouped: groups > 0,
        exponent,
    })
}

/// Most decimals an exact column keeps.
pub const MAX_SCALE: u32 = 9;

pub fn pow10(n: u32) -> i64 {
    10i64.pow(n.min(18))
}

impl Digits {
    /// The value as `mantissa × 10^−scale` with the smallest scale, when it
    /// fits 18 digits.
    pub fn exact(&self) -> Option<(i64, u32)> {
        let lead = self.digits.iter().position(|&d| d != b'0');
        let Some(lead) = lead else {
            return Some((0, 0));
        };
        let end = self.digits.iter().rposition(|&d| d != b'0')? + 1;
        let kept = &self.digits[lead..end];
        // Decimals of the kept digits: zeros cut at the end count back.
        let scale = self.frac as i64 - self.exp as i64 - (self.digits.len() - end) as i64;
        let more = (-scale).max(0) as usize;
        if kept.len() + more > 18 || scale > i64::from(MAX_SCALE) {
            return None;
        }
        let mut m = 0i64;
        for &d in kept {
            m = m * 10 + i64::from(d - b'0');
        }
        m *= pow10(more as u32);
        Some((if self.neg { -m } else { m }, scale.max(0) as u32))
    }

    /// The nearest double.
    pub fn approx(&self) -> f64 {
        let mut s = String::with_capacity(self.digits.len() + 8);
        if self.neg {
            s.push('-');
        }
        s.extend(self.digits.iter().map(|&d| d as char));
        s.push('e');
        s.push_str(&(i64::from(self.exp) - self.frac as i64).to_string());
        s.parse().unwrap_or(f64::NAN)
    }

    /// The number in plain form with the digits as written: `-1234.50`. An
    /// exponent moves the point, up to 40 places, else it stays.
    pub fn plain(&self, out: &mut Vec<u8>) {
        let nonzero = self.digits.iter().any(|&d| d != b'0');
        if self.neg && nonzero {
            out.push(b'-');
        }
        let point = self.digits.len() as i64 - self.frac as i64 + i64::from(self.exp);
        if !(-40..=40 + self.digits.len() as i64).contains(&point) {
            let d = self.digits.iter().position(|&d| d != b'0').unwrap_or(0);
            let rest = &self.digits[d..];
            out.push(rest[0]);
            if rest.len() > 1 {
                out.push(b'.');
                out.extend_from_slice(&rest[1..]);
            }
            let e = if nonzero { point - d as i64 - 1 } else { 0 };
            out.extend_from_slice(format!("e{e}").as_bytes());
            return;
        }
        let n = self.digits.len() as i64;
        let whole_to = point.clamp(0, n) as usize;
        let whole = &self.digits[..whole_to];
        let skip = whole.iter().position(|&d| d != b'0').unwrap_or(whole.len());
        if skip == whole.len() {
            out.push(b'0');
        } else {
            out.extend_from_slice(&whole[skip..]);
            out.extend(std::iter::repeat_n(b'0', (point - n).max(0) as usize));
        }
        if whole_to < self.digits.len() || point < 0 {
            out.push(b'.');
            out.extend(std::iter::repeat_n(b'0', (-point).max(0) as usize));
            out.extend_from_slice(&self.digits[whole_to..]);
        }
    }
}

/// `m × 10^−scale` in plain form, without zeros at the end.
pub fn decimal(m: i128, scale: u32) -> String {
    let mut d = m.unsigned_abs().to_string();
    let scale = scale as usize;
    if d.len() <= scale {
        d.insert_str(0, &"0".repeat(scale + 1 - d.len()));
    }
    if scale > 0 {
        d.insert(d.len() - scale, '.');
        d.truncate(d.trim_end_matches('0').trim_end_matches('.').len());
    }
    if m < 0 {
        d.insert(0, '-');
    }
    d
}

/// A double to 15 significant digits, in plain form up to 21 digits.
pub fn fifteen(x: f64) -> String {
    if !x.is_finite() {
        return x.to_string();
    }
    let s = format!("{x:.14e}");
    let (m, e) = s.split_once('e').unwrap_or((&s, "0"));
    let d = Digits {
        neg: m.starts_with('-'),
        digits: m.bytes().filter(u8::is_ascii_digit).collect(),
        frac: 14,
        exp: e.parse().unwrap_or(0),
    };
    let mut out = Vec::new();
    d.plain(&mut out);
    let mut s = String::from_utf8(out).unwrap_or_default();
    if s.contains('.') && !s.contains('e') {
        s.truncate(s.trim_end_matches('0').trim_end_matches('.').len());
    }
    s
}

/// `sum × 10^−scale / n`, rounded half away from zero to 15 significant
/// digits.
pub fn mean(sum: i128, scale: u32, n: u64) -> Option<String> {
    if n == 0 {
        return None;
    }
    let (mut top, mut places) = (sum.unsigned_abs(), scale);
    let n = u128::from(n);
    // Digits until the quotient has 16 or the room runs out.
    while top / n < 1_000_000_000_000_000 && places < 40 {
        match top.checked_mul(10) {
            Some(t) if top != 0 => top = t,
            _ => break,
        }
        places += 1;
    }
    let mut q = top / n;
    // Down to 15 digits. Half away from zero needs only the first one cut.
    let mut last = 0;
    while q >= 1_000_000_000_000_000 {
        last = q % 10;
        q /= 10;
        if places == 0 {
            // Whole numbers past 15 digits keep their size.
            return Some(fifteen(sum as f64 / 10f64.powi(scale as i32) / n as f64));
        }
        places -= 1;
    }
    if last >= 5 {
        q += 1;
    }
    let q = q as i128;
    Some(decimal(if sum < 0 { -q } else { q }, places))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(s: &str, mark: u8, group: u8) -> Option<String> {
        let mut d = Digits::default();
        parse(s.as_bytes(), mark, group, true, &mut d)?;
        let mut out = Vec::new();
        d.plain(&mut out);
        String::from_utf8(out).ok()
    }

    #[test]
    fn forms() {
        for (s, mark, group, want) in [
            ("1,234.50", b'.', b',', Some("1234.50")),
            ("1.234,5", b',', b'.', Some("1234.5")),
            ("1\u{a0}234,5", b',', b' ', Some("1234.5")),
            ("1\u{202f}234\u{202f}567", b',', b' ', Some("1234567")),
            ("1'234.5", b'.', b'\'', Some("1234.5")),
            ("12,34,567.8", b'.', b',', Some("1234567.8")),
            ("1,23,45", b'.', b',', None),
            ("1,2345", b'.', b',', None),
            ("(12.50)", b'.', 0, Some("-12.50")),
            ("12-", b'.', 0, Some("-12")),
            ("\u{2212}5", b'.', 0, Some("-5")),
            ("$ -5.10", b'.', 0, Some("-5.10")),
            ("5 €", b',', b'.', Some("5")),
            ("SEK 100", b'.', 0, Some("100")),
            ("SKU 100", b'.', 0, None),
            ("--5", b'.', 0, None),
            ("(-5)", b'.', 0, None),
            ("12.5%", b'.', 0, Some("0.125")),
            ("007", b'.', 0, None),
            ("0", b'.', 0, Some("0")),
            ("0.5", b'.', 0, Some("0.5")),
            (".5", b'.', 0, Some("0.5")),
            ("5.", b'.', 0, None),
            ("1E5", b'.', 0, None),
            ("1.2E+05", b'.', 0, Some("120000")),
            ("+46701234567", b'.', 0, None),
            ("+5", b'.', 0, Some("5")),
            ("1234567890123456", b'.', 0, None),
            ("-", b'.', 0, None),
            ("%", b'.', 0, None),
            ("$", b'.', 0, None),
            ("", b'.', 0, None),
            ("()", b'.', 0, None),
        ] {
            assert_eq!(read(s, mark, group).as_deref(), want, "{s:?}");
        }
    }

    #[test]
    fn exact_and_plain() {
        let mut d = Digits::default();
        parse(b"-0012.3400", b'.', 0, false, &mut d).unwrap();
        assert_eq!(d.exact(), Some((-1234, 2)));
        parse(b"1.5e-12", b'.', 0, false, &mut d).unwrap();
        assert_eq!(d.exact(), None);
        assert_eq!(d.approx(), 1.5e-12);
        parse(b"12e300", b'.', 0, false, &mut d).unwrap();
        let mut o = Vec::new();
        d.plain(&mut o);
        assert_eq!(o, b"1.2e301");
    }

    #[test]
    fn means() {
        assert_eq!(mean(10, 0, 4).as_deref(), Some("2.5"));
        assert_eq!(mean(-10, 0, 3).as_deref(), Some("-3.33333333333333"));
        assert_eq!(mean(20, 0, 3).as_deref(), Some("6.66666666666667"));
        assert_eq!(mean(0, 2, 3).as_deref(), Some("0"));
        assert_eq!(
            mean(999_890_387_103, 2, 1_000_000).as_deref(),
            Some("9998.90387103")
        );
        assert_eq!(decimal(1005, 3), "1.005");
        assert_eq!(decimal(-5, 2), "-0.05");
        assert_eq!(fifteen(0.1 + 0.2), "0.3");
        assert_eq!(fifteen(-1234.5), "-1234.5");
    }
}
