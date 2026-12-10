//! The barcode decoder as a WebAssembly module: a few C-ABI exports over
//! the module's linear memory, used by `barcode.js`.
//!
//! - `frame(len) -> ptr`: the module's pixel buffer, at least `len` bytes,
//!   kept from call to call (it only grows). The host writes the pixels
//!   there, RGBA or one byte per pixel.
//! - `decode(width, height, formats, flags) -> count`: decodes the frame.
//!   `formats` is a bit mask over [`barcode::Format::ALL`] (bit 8 is QR);
//!   `flags` bit 0 is
//!   `try_harder`, bit 1 says the frame is grayscale (one byte per pixel).
//!   Returns how many barcodes were found, or -1 when the buffer is smaller
//!   than the size given.
//! - `result_ptr()`, `result_len()`: the results of the last call as JSON
//!   (see `barcode.js` for the shape).
//! - `version_ptr()`, `version_len()`: the module's version.
//!
//! There is no `unsafe` here: the host reads and writes memory through the
//! pointers these return, and Rust only ever sees its own `Vec`s.

use barcode::{Barcode, Decoder, Formats, Options};
use std::cell::RefCell;

struct State {
    decoder: Decoder,
    frame: Vec<u8>,
    out: String,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State {
        decoder: Decoder::new(),
        frame: Vec::new(),
        out: String::new(),
    });
}

const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The pixel buffer, grown to at least `len` bytes. Its address can change
/// when it grows (and the host's views of memory go stale when memory
/// grows), so the host asks again before each frame.
#[unsafe(no_mangle)]
pub extern "C" fn frame(len: usize) -> *mut u8 {
    STATE.with_borrow_mut(|s| {
        if s.frame.len() < len {
            s.frame.resize(len, 0);
        }
        s.frame.as_mut_ptr()
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn decode(width: u32, height: u32, formats: u32, flags: u32) -> i32 {
    STATE.with_borrow_mut(|s| {
        let (w, h) = (width as usize, height as usize);
        let gray = flags & 2 != 0;
        let Some(len) = w
            .checked_mul(h)
            .and_then(|n| n.checked_mul(if gray { 1 } else { 4 }))
        else {
            return -1;
        };
        if s.frame.len() < len {
            return -1;
        }
        let options = Options {
            formats: Formats(formats as u16 & Formats::ALL.0),
            try_harder: flags & 1 != 0,
        };
        let pixels = &s.frame[..len];
        let found = if gray {
            s.decoder.decode_luma(pixels, w, h, &options)
        } else {
            s.decoder.decode_rgba(pixels, w, h, &options)
        };
        write_json(&found, &mut s.out);
        found.len() as i32
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn result_ptr() -> *const u8 {
    STATE.with_borrow(|s| s.out.as_ptr())
}

#[unsafe(no_mangle)]
pub extern "C" fn result_len() -> usize {
    STATE.with_borrow(|s| s.out.len())
}

#[unsafe(no_mangle)]
pub extern "C" fn version_ptr() -> *const u8 {
    VERSION.as_ptr()
}

#[unsafe(no_mangle)]
pub extern "C" fn version_len() -> usize {
    VERSION.len()
}

/// `[{"format","text","bytes","gs1","corners":[[x,y]x4],"lines"}]`, with
/// corner coordinates to a tenth of a pixel, and for a QR code also
/// `"qr":{"version","ec","mask","mirrored","inverted","sequence":[i,n,p]
/// or null,"chunks":[[charset,start,end]...],"corrected"}`. Written by
/// hand: the standard formatting machinery would be most of the module's
/// size.
pub fn write_json(found: &[Barcode], out: &mut String) {
    out.clear();
    out.push('[');
    for (i, b) in found.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str("{\"format\":\"");
        out.push_str(b.format.name());
        out.push_str("\",\"text\":\"");
        for c in b.text.chars() {
            match c {
                '"' => out.push_str("\\\""),
                '\\' => out.push_str("\\\\"),
                c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                    out.push_str("\\u00");
                    let v = c as u32;
                    out.push(HEX[(v >> 4) as usize] as char);
                    out.push(HEX[(v & 15) as usize] as char);
                }
                c => out.push(c),
            }
        }
        out.push_str("\",\"bytes\":[");
        for (k, &byte) in b.bytes.iter().enumerate() {
            if k > 0 {
                out.push(',');
            }
            push_int(out, byte as i64);
        }
        out.push_str("],\"gs1\":");
        out.push_str(if b.gs1 { "true" } else { "false" });
        out.push_str(",\"corners\":[");
        for (k, p) in b.corners.iter().enumerate() {
            if k > 0 {
                out.push(',');
            }
            out.push('[');
            push_tenths(out, p.x);
            out.push(',');
            push_tenths(out, p.y);
            out.push(']');
        }
        out.push_str("],\"lines\":");
        push_int(out, b.lines as i64);
        if let Some(q) = &b.qr {
            out.push_str(",\"qr\":{\"version\":");
            push_int(out, q.version as i64);
            out.push_str(",\"ec\":\"");
            out.push(q.ec);
            out.push_str("\",\"mask\":");
            push_int(out, q.mask as i64);
            out.push_str(",\"mirrored\":");
            out.push_str(if q.mirrored { "true" } else { "false" });
            out.push_str(",\"inverted\":");
            out.push_str(if q.inverted { "true" } else { "false" });
            out.push_str(",\"sequence\":");
            match q.sequence {
                Some((i, n, p)) => {
                    out.push('[');
                    push_int(out, i as i64);
                    out.push(',');
                    push_int(out, n as i64);
                    out.push(',');
                    push_int(out, p as i64);
                    out.push(']');
                }
                None => out.push_str("null"),
            }
            out.push_str(",\"chunks\":[");
            for (k, (label, a, e)) in q.chunks.iter().enumerate() {
                if k > 0 {
                    out.push(',');
                }
                out.push_str("[\"");
                out.push_str(label);
                out.push_str("\",");
                push_int(out, *a as i64);
                out.push(',');
                push_int(out, *e as i64);
                out.push(']');
            }
            out.push_str("],\"corrected\":");
            push_int(out, q.corrected as i64);
            out.push('}');
        }
        out.push('}');
    }
    out.push(']');
}

const HEX: &[u8; 16] = b"0123456789abcdef";

fn push_int(out: &mut String, v: i64) {
    if v < 0 {
        out.push('-');
    }
    let mut v = v.unsigned_abs();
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
        out.push(d as char);
    }
}

/// `v` with one decimal, rounded.
fn push_tenths(out: &mut String, v: f32) {
    let t = (v * 10.0 + if v < 0.0 { -0.5 } else { 0.5 }) as i64;
    if t < 0 {
        out.push('-');
    }
    let t = t.unsigned_abs();
    push_int(out, (t / 10) as i64);
    out.push('.');
    out.push((b'0' + (t % 10) as u8) as char);
}

#[cfg(test)]
mod tests {
    use super::*;
    use barcode::{Format, Point, QrInfo};

    #[test]
    fn json_escapes_and_shape() {
        let b = Barcode {
            format: Format::Code128,
            text: "a\"b\\c\u{1d}é".into(),
            bytes: vec![97, 34, 98, 92, 99, 29, 233],
            gs1: true,
            corners: [
                Point { x: 1.0, y: 2.0 },
                Point {
                    x: -0.25,
                    y: 1234.56,
                },
                Point::default(),
                Point { x: 9.96, y: 0.04 },
            ],
            lines: 3,
            qr: None,
        };
        let mut s = String::new();
        write_json(&[b], &mut s);
        assert_eq!(
            s,
            r#"[{"format":"code_128","text":"a\"b\\c\u001dé","bytes":[97,34,98,92,99,29,233],"gs1":true,"corners":[[1.0,2.0],[-0.3,1234.6],[0.0,0.0],[10.0,0.0]],"lines":3}]"#
        );
    }

    #[test]
    fn json_qr_details() {
        let b = Barcode {
            format: Format::QrCode,
            text: "\u{93}_ok".into(),
            bytes: vec![0x93, 0x5f, b'o', b'k'],
            gs1: false,
            corners: [Point::default(); 4],
            lines: 1,
            qr: Some(QrInfo {
                version: 2,
                ec: 'Q',
                mask: 5,
                mirrored: true,
                inverted: false,
                sequence: Some((1, 3, 200)),
                chunks: vec![("shift_jis", 0, 2), ("utf-8", 2, 4)],
                corrected: 4,
            }),
        };
        let mut s = String::new();
        write_json(&[b], &mut s);
        assert!(
            s.ends_with(r#""lines":1,"qr":{"version":2,"ec":"Q","mask":5,"mirrored":true,"inverted":false,"sequence":[1,3,200],"chunks":[["shift_jis",0,2],["utf-8",2,4]],"corrected":4}}]"#),
            "{s}"
        );
    }
}
