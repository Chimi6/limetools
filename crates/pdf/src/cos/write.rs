//! Serialising objects. TEMPORARY(sublime): Sublime's writer formats the
//! objects of its own pages by hand and has no general serialiser.
//!
//! Output is compact (a space only where two tokens would run together)
//! and deterministic: reals are written with at most six decimals,
//! without the standard formatting machinery (which would be a large part
//! of the module).

use super::{Dictionary, Object};

#[inline]
fn is_regular(byte: u8) -> bool {
    !matches!(
        byte,
        0 | 9
            | 10
            | 12
            | 13
            | 32
            | b'('
            | b')'
            | b'<'
            | b'>'
            | b'['
            | b']'
            | b'{'
            | b'}'
            | b'/'
            | b'%'
    )
}

/// A space when the last byte written and the next token would merge.
#[inline]
fn separate(out: &mut Vec<u8>) {
    if out.last().is_some_and(|&b| is_regular(b)) {
        out.push(b' ');
    }
}

pub fn write_integer(out: &mut Vec<u8>, value: i64) {
    if value < 0 {
        out.push(b'-');
    }
    let mut v = value.unsigned_abs();
    let mut digits = [0u8; 20];
    let mut n = 0;
    loop {
        digits[n] = b'0' + (v % 10) as u8;
        n += 1;
        v /= 10;
        if v == 0 {
            break;
        }
    }
    for &d in digits[..n].iter().rev() {
        out.push(d);
    }
}

/// A real with at most six decimals, trailing zeros dropped (`0.5`,
/// `-12`, `3.141593`). Not-a-number and infinities are written as 0.
pub fn write_real(out: &mut Vec<u8>, value: f64) {
    if !value.is_finite() {
        out.push(b'0');
        return;
    }
    let scaled = (value * 1e6).round();
    if scaled.abs() >= 9.0e18 {
        // Too large for six decimals: the whole part (up to 3.4e38).
        if value < 0.0 {
            out.push(b'-');
        }
        let mut v = value.abs().min(3.4e38) as u128;
        let mut digits = Vec::new();
        while v > 0 {
            digits.push(b'0' + (v % 10) as u8);
            v /= 10;
        }
        out.extend(digits.iter().rev());
        // A real, so readers do not try it as an integer.
        out.extend_from_slice(b".0");
        return;
    }
    let scaled = scaled as i64;
    if scaled == 0 {
        out.push(b'0');
        return;
    }
    if scaled < 0 {
        out.push(b'-');
    }
    let magnitude = scaled.unsigned_abs();
    write_integer(out, (magnitude / 1_000_000) as i64);
    let mut fraction = magnitude % 1_000_000;
    if fraction != 0 {
        out.push(b'.');
        let mut digits = [b'0'; 6];
        for d in digits.iter_mut().rev() {
            *d = b'0' + (fraction % 10) as u8;
            fraction /= 10;
        }
        let keep = 6 - digits.iter().rev().take_while(|&&d| d == b'0').count();
        out.extend_from_slice(&digits[..keep]);
    }
}

pub fn write_name(out: &mut Vec<u8>, name: &[u8]) {
    out.push(b'/');
    for &byte in name {
        if byte == b'#' || !(0x21..=0x7e).contains(&byte) || !is_regular(byte) {
            out.push(b'#');
            out.push(HEX[(byte >> 4) as usize]);
            out.push(HEX[(byte & 15) as usize]);
        } else {
            out.push(byte);
        }
    }
}

const HEX: &[u8; 16] = b"0123456789ABCDEF";

/// A string: literal when mostly printable, hexadecimal otherwise
/// (binary data such as encrypted strings and IDs).
pub fn write_string(out: &mut Vec<u8>, bytes: &[u8]) {
    let unprintable = bytes
        .iter()
        .filter(|&&b| !(0x20..0x7f).contains(&b) && !matches!(b, b'\n' | b'\r' | b'\t'))
        .count();
    if unprintable * 4 > bytes.len() {
        out.push(b'<');
        for &b in bytes {
            out.push(HEX[(b >> 4) as usize]);
            out.push(HEX[(b & 15) as usize]);
        }
        out.push(b'>');
        return;
    }
    out.push(b'(');
    for &b in bytes {
        match b {
            b'(' | b')' | b'\\' => {
                out.push(b'\\');
                out.push(b);
            }
            b'\r' => out.extend_from_slice(b"\\r"),
            b'\n' => out.extend_from_slice(b"\\n"),
            0x20..=0x7e | b'\t' => out.push(b),
            _ => {
                out.push(b'\\');
                out.push(b'0' + (b >> 6));
                out.push(b'0' + ((b >> 3) & 7));
                out.push(b'0' + (b & 7));
            }
        }
    }
    out.push(b')');
}

/// Writes an object; `renumber` maps each reference (None: write null).
pub fn write_object(
    out: &mut Vec<u8>,
    object: &Object,
    renumber: &mut dyn FnMut(u32, u16) -> Option<u32>,
) {
    match object {
        Object::Null => {
            separate(out);
            out.extend_from_slice(b"null");
        }
        Object::Bool(value) => {
            separate(out);
            out.extend_from_slice(if *value { b"true" } else { b"false" });
        }
        Object::Integer(value) => {
            separate(out);
            write_integer(out, *value);
        }
        Object::Real(value) => {
            separate(out);
            write_real(out, *value);
        }
        Object::String(bytes) => write_string(out, bytes),
        Object::Name(name) => write_name(out, name),
        Object::Array(items) => {
            out.push(b'[');
            for item in items {
                write_object(out, item, renumber);
            }
            out.push(b']');
        }
        Object::Dictionary(dictionary) | Object::Stream(dictionary, _) => {
            write_dictionary(out, dictionary, renumber)
        }
        Object::Reference(number, generation) => {
            separate(out);
            match renumber(*number, *generation) {
                Some(n) => {
                    write_integer(out, i64::from(n));
                    out.extend_from_slice(b" 0 R");
                }
                None => out.extend_from_slice(b"null"),
            }
        }
    }
}

pub fn write_dictionary(
    out: &mut Vec<u8>,
    dictionary: &Dictionary,
    renumber: &mut dyn FnMut(u32, u16) -> Option<u32>,
) {
    out.extend_from_slice(b"<<");
    for (key, value) in &dictionary.0 {
        write_name(out, key);
        write_object(out, value, renumber);
    }
    out.extend_from_slice(b">>");
}

/// Writes an object as it is (references unchanged).
pub fn to_bytes(object: &Object) -> Vec<u8> {
    let mut out = Vec::new();
    write_object(&mut out, object, &mut |n, _| Some(n));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cos::{Parser, dict, name};

    #[test]
    fn reals_are_short_and_exact_enough() {
        let text = |v: f64| {
            let mut out = Vec::new();
            write_real(&mut out, v);
            String::from_utf8(out).unwrap()
        };
        assert_eq!(text(0.5), "0.5");
        assert_eq!(text(-12.0), "-12");
        assert_eq!(text(std::f64::consts::PI), "3.141593");
        assert_eq!(text(-0.0000001), "0");
        assert_eq!(text(-0.25), "-0.25");
        assert_eq!(text(612.0), "612");
        assert_eq!(text(f64::NAN), "0");
        assert_eq!(text(1e24), "999999999999999983222784.0");
    }

    #[test]
    fn objects_round_trip_through_sublimes_parser() {
        let object = Object::Dictionary(dict(vec![
            (b"Type", name(b"Page")),
            (
                b"Kids",
                Object::Array(vec![
                    Object::Reference(4, 0),
                    Object::Reference(5, 0),
                    Object::Integer(-3),
                ]),
            ),
            (b"Odd Name#", name(b"A/B")),
            (b"Text", Object::String(b"a (b) \\ \r\n\x01\xff".to_vec())),
            (b"Binary", Object::String(vec![0, 1, 2, 255])),
            (b"Real", Object::Real(1.5)),
            (b"Flag", Object::Bool(false)),
            (b"None", Object::Null),
        ]));
        let bytes = to_bytes(&object);
        let back = Parser::new(&bytes, 0).object().unwrap();
        assert_eq!(back, object, "{}", String::from_utf8_lossy(&bytes));
    }
}
