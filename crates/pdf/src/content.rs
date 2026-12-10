//! Content streams as operators: parsed with Sublime's content lexer
//! (operands are PDF objects, operators the bare words between them),
//! inline images (`BI` ... `ID` data `EI`) kept whole, and written back
//! compactly. Unknown operators pass through unchanged.

use sublime::io::pdf::lexer::{Lexer, Token};

use crate::cos::write::{write_name, write_object};
use crate::cos::{Dictionary, Object};

#[derive(Debug, Clone, PartialEq)]
pub struct Op {
    pub operator: Vec<u8>,
    pub operands: Vec<Object>,
    /// For `BI`: the image's dictionary (keys as written, abbreviations
    /// kept) and its data.
    pub inline: Option<InlineImage>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct InlineImage {
    pub dict: Dictionary,
    pub data: Vec<u8>,
}

impl Op {
    pub fn new(operator: &[u8], operands: Vec<Object>) -> Op {
        Op {
            operator: operator.to_vec(),
            operands,
            inline: None,
        }
    }

    pub fn is(&self, operator: &[u8]) -> bool {
        self.operator == operator
    }

    pub fn number(&self, index: usize) -> f64 {
        self.operands
            .get(index)
            .and_then(Object::as_number)
            .unwrap_or(0.0)
    }

    /// The last `count` operands as numbers (operators take theirs from
    /// the end of the list; extra ones before are ignored, as viewers do).
    pub fn numbers<const N: usize>(&self) -> Option<[f64; N]> {
        if self.operands.len() < N {
            return None;
        }
        let start = self.operands.len() - N;
        let mut out = [0.0; N];
        for (slot, value) in out.iter_mut().zip(&self.operands[start..]) {
            *slot = value.as_number()?;
        }
        Some(out)
    }

    pub fn name(&self) -> Option<&[u8]> {
        self.operands.iter().rev().find_map(Object::as_name)
    }
}

/// Parses a content stream.
pub fn parse(bytes: &[u8]) -> Vec<Op> {
    let mut lexer = Lexer::new(bytes);
    let mut ops = Vec::new();
    let mut operands = Vec::new();
    while let Some(token) = lexer.next_token() {
        match token {
            Token::Operand(object) => {
                // A runaway stream of operands (garbage) is bounded.
                if operands.len() < 4096 {
                    operands.push(object);
                }
            }
            Token::Operator(b"BI") => {
                operands.clear();
                if let Some(image) = inline_image(&mut lexer) {
                    ops.push(Op {
                        operator: b"BI".to_vec(),
                        operands: Vec::new(),
                        inline: Some(image),
                    });
                }
            }
            Token::Operator(word) => {
                ops.push(Op {
                    operator: word.to_vec(),
                    operands: std::mem::take(&mut operands),
                    inline: None,
                });
            }
        }
    }
    ops
}

/// After `BI`: the dictionary up to `ID`, then the data up to `EI`.
fn inline_image(lexer: &mut Lexer<'_>) -> Option<InlineImage> {
    let mut dict = Dictionary::default();
    let mut key: Option<Vec<u8>> = None;
    loop {
        match lexer.next_token()? {
            Token::Operator(b"ID") => break,
            Token::Operator(_) => return None,
            Token::Operand(Object::Name(name)) if key.is_none() => key = Some(name),
            Token::Operand(value) => {
                if let Some(k) = key.take() {
                    dict.0.push((k, value));
                }
            }
        }
        if dict.0.len() > 64 {
            return None;
        }
    }
    let bytes = lexer.bytes();
    // One white-space byte follows ID.
    let mut start = lexer.position();
    if bytes.get(start).is_some_and(|b| b.is_ascii_whitespace()) {
        start += 1;
    }
    let end = inline_end(&dict, bytes, start);
    let data = bytes.get(start..end.min(bytes.len()))?.to_vec();
    // Past `EI`.
    let mut at = end;
    while at < bytes.len() && bytes[at].is_ascii_whitespace() {
        at += 1;
    }
    if bytes.get(at..at + 2) == Some(b"EI") {
        at += 2;
    }
    lexer.set_position(at);
    Some(InlineImage { dict, data })
}

/// Where an inline image's data ends: its stated length when it is
/// unfiltered (or carries /L), else the first `EI` between white space
/// that is followed by something that reads as content.
fn inline_end(dict: &Dictionary, bytes: &[u8], start: usize) -> usize {
    let get = |long: &[u8], short: &[u8]| dict.get(long).or_else(|| dict.get(short));
    let filtered = get(b"Filter", b"F").is_some_and(|f| match f {
        Object::Array(items) => !items.is_empty(),
        Object::Null => false,
        _ => true,
    });
    let length = get(b"Length", b"L").and_then(Object::as_integer);
    if let Some(n) = length.filter(|&n| n >= 0) {
        return start.saturating_add(n as usize).min(bytes.len());
    }
    if !filtered {
        let w = get(b"Width", b"W")
            .and_then(Object::as_integer)
            .unwrap_or(0)
            .max(0) as usize;
        let h = get(b"Height", b"H")
            .and_then(Object::as_integer)
            .unwrap_or(0)
            .max(0) as usize;
        let mask = matches!(get(b"ImageMask", b"IM"), Some(Object::Bool(true)));
        let bpc = if mask {
            1
        } else {
            get(b"BitsPerComponent", b"BPC")
                .and_then(Object::as_integer)
                .unwrap_or(8)
                .clamp(1, 16) as usize
        };
        let comps = if mask {
            1
        } else {
            match get(b"ColorSpace", b"CS") {
                Some(Object::Name(n)) => match n.as_slice() {
                    b"DeviceRGB" | b"RGB" | b"CalRGB" | b"Lab" => 3,
                    b"DeviceCMYK" | b"CMYK" => 4,
                    _ => 1,
                },
                Some(Object::Array(items)) => match items.first().and_then(Object::as_name) {
                    Some(b"Indexed" | b"I") => 1,
                    Some(b"CalRGB" | b"Lab") => 3,
                    _ => 1,
                },
                _ => 1,
            }
        };
        let row = (w * comps * bpc).div_ceil(8);
        let n = row.saturating_mul(h);
        let end = start.saturating_add(n);
        // Trust the size when EI follows it.
        let mut at = end;
        while at < bytes.len() && bytes[at].is_ascii_whitespace() {
            at += 1;
        }
        if bytes.get(at..at + 2) == Some(b"EI") {
            return end;
        }
    }
    let mut at = start;
    while at + 2 <= bytes.len() {
        if &bytes[at..at + 2] == b"EI"
            && at > start
            && bytes[at - 1].is_ascii_whitespace()
            && bytes
                .get(at + 2)
                .is_none_or(|b| b.is_ascii_whitespace() || b"/[<(%".contains(b))
        {
            // Data ends at the white space before EI.
            return at - 1;
        }
        at += 1;
    }
    bytes.len()
}

/// An inline image's dictionary with its abbreviations spelled out, as an
/// image XObject's would be.
pub fn expand_inline(dict: &Dictionary) -> Dictionary {
    let key = |k: &[u8]| -> &'static [u8] {
        match k {
            b"BPC" => b"BitsPerComponent",
            b"CS" => b"ColorSpace",
            b"D" => b"Decode",
            b"DP" => b"DecodeParms",
            b"F" => b"Filter",
            b"H" => b"Height",
            b"IM" => b"ImageMask",
            b"I" => b"Interpolate",
            b"W" => b"Width",
            b"L" => b"Length",
            _ => b"",
        }
    };
    let value = |v: &Object| -> Object {
        let n = |name: &[u8]| -> Option<&'static [u8]> {
            Some(match name {
                b"G" => b"DeviceGray",
                b"RGB" => b"DeviceRGB",
                b"CMYK" => b"DeviceCMYK",
                b"I" => b"Indexed",
                b"AHx" => b"ASCIIHexDecode",
                b"A85" => b"ASCII85Decode",
                b"LZW" => b"LZWDecode",
                b"Fl" => b"FlateDecode",
                b"RL" => b"RunLengthDecode",
                b"CCF" => b"CCITTFaxDecode",
                b"DCT" => b"DCTDecode",
                _ => return None,
            })
        };
        match v {
            Object::Name(name) => n(name).map_or(v.clone(), |full| Object::Name(full.to_vec())),
            Object::Array(items) => Object::Array(
                items
                    .iter()
                    .map(|i| match i {
                        Object::Name(name) => {
                            n(name).map_or(i.clone(), |full| Object::Name(full.to_vec()))
                        }
                        other => other.clone(),
                    })
                    .collect(),
            ),
            other => other.clone(),
        }
    };
    Dictionary(
        dict.0
            .iter()
            .map(|(k, v)| {
                let full = key(k);
                let k = if full.is_empty() {
                    k.clone()
                } else {
                    full.to_vec()
                };
                (k, value(v))
            })
            .collect(),
    )
}

/// Writes operators back as a content stream, one per line.
pub fn write(ops: &[Op]) -> Vec<u8> {
    let mut out = Vec::with_capacity(ops.len() * 16);
    for op in ops {
        write_op(&mut out, op);
    }
    out
}

pub fn write_op(out: &mut Vec<u8>, op: &Op) {
    if let Some(image) = &op.inline {
        out.extend_from_slice(b"BI");
        for (k, v) in &image.dict.0 {
            write_name(out, k);
            write_object(out, v, &mut |n, _| Some(n));
        }
        out.extend_from_slice(b" ID ");
        out.extend_from_slice(&image.data);
        out.extend_from_slice(b"\nEI\n");
        return;
    }
    for operand in &op.operands {
        write_object(out, operand, &mut |n, _| Some(n));
    }
    if out.last().is_some_and(|&b| !b"\n )]>".contains(&b)) {
        out.push(b' ');
    }
    out.extend_from_slice(&op.operator);
    out.push(b'\n');
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_with_inline_image() {
        let src = b"q 1 0 0 1 0 0 cm BT /F1 12 Tf (Hi) Tj [(a)-20(b)] TJ ET\nBI /W 2 /H 1 /CS /G /BPC 8 ID \x00\xff\nEI Q";
        let ops = parse(src);
        let names: Vec<&[u8]> = ops.iter().map(|o| o.operator.as_slice()).collect();
        assert_eq!(
            names,
            [
                &b"q"[..],
                b"cm",
                b"BT",
                b"Tf",
                b"Tj",
                b"TJ",
                b"ET",
                b"BI",
                b"Q"
            ]
        );
        assert_eq!(ops[7].inline.as_ref().unwrap().data, b"\x00\xff");
        let again = parse(&write(&ops));
        assert_eq!(again, ops);
    }

    #[test]
    fn filtered_inline_image_ends_at_ei() {
        let src = b"BI /W 1 /H 1 /F /AHx ID 00>\nEI 1 0 0 RG";
        let ops = parse(src);
        assert_eq!(ops[0].inline.as_ref().unwrap().data, b"00>");
        assert!(ops[1].is(b"RG"));
    }
}
