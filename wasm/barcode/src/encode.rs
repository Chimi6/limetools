//! The encoder's exports: the QR ones with feature `encode-qr`, the 1D
//! ones with `encode-linear`. Rust never dereferences a raw pointer here:
//! the host reads and writes memory through the addresses these return,
//! and Rust only sees its own `Vec`s.
//!
//! - `enc_input(len) -> ptr`: the input buffer, at least `len` bytes, kept
//!   from call to call (it only grows). The host writes the text there.
//! - `qr_encode(len, ec, min_version, max_version, mask, flags, eci,
//!   kanji) -> n`: encodes the first `len` bytes of the input as a QR
//!   symbol. `ec` 0 to 3 is L, M, Q, H; `mask` is 0 to 7, or -1 for the
//!   one of least penalty; `flags` bit 0: the input is binary (else UTF-8
//!   text), bit 1: raise the level while the version holds the data;
//!   `eci` is an ECI designator to put first, or -1. `kanji` is the count
//!   of (code point, Shift JIS) pairs, two little-endian `u32`s each,
//!   after the text at the next multiple of 4, sorted by code point: the
//!   characters that may go in Kanji mode. Returns the modules per side,
//!   -1 for input or options the symbol cannot take, -2 when the data
//!   does not fit.
//! - `qr_modules() -> ptr`: the last symbol's `n * n` modules, a byte
//!   each, row by row: bit 0 dark, bits 1 to 3 the kind (0 data, 1 finder,
//!   2 separator, 3 timing, 4 alignment, 5 format, 6 version, 7 the dark
//!   module).
//! - `qr_info() -> u32`: version, level (0-3) `<< 8`, mask `<< 12`.
//! - `qr_bits() -> u32`: data bits, capacity bits `<< 16`.
//! - `linear_encode(format, len, flags, wide) -> count`: encodes the input
//!   as `format` (its index in the format list: 0 EAN-13, 1 EAN-8, 2 UPC-A,
//!   3 UPC-E, 4 Code 128, 5 Code 39, 6 ITF, 7 Codabar); `flags` bit 0 a
//!   check character (Code 39, ITF), bit 1 Full ASCII (Code 39), bit 2
//!   GS1-128; `wide` the wide-to-narrow ratio in tenths (20 to 30).
//!   Returns the count of bars and spaces, or -1, and writes
//!   `{"text","widths":[...],"guards":[...],"quiet":[l,r]}` to the output.
//! - `enc_output_ptr()`, `enc_output_len()`: that output.

extern crate alloc;

#[cfg(feature = "encode-linear")]
use alloc::string::String;
use alloc::vec::Vec;
use barcode::encode::EncodeError;
#[cfg(feature = "encode-qr")]
use barcode::{
    Ec,
    encode::{QrOptions, qr},
};
#[cfg(feature = "encode-linear")]
use barcode::{
    Format,
    encode::{LinearOptions, encode_linear},
};
use core::cell::RefCell;

struct State {
    input: Vec<u8>,
    #[cfg(feature = "encode-qr")]
    modules: Vec<u8>,
    #[cfg(feature = "encode-qr")]
    info: u32,
    #[cfg(feature = "encode-qr")]
    bits: u32,
    #[cfg(feature = "encode-linear")]
    out: String,
}

/// The encoder's state. A `static` must be `Sync`; this one is only ever
/// touched from the one thread a WebAssembly instance without the atomics
/// feature has, and every access goes through the `RefCell`, so a
/// reentrant call would trap rather than alias.
struct OneThread(RefCell<State>);
// SAFETY: see above; there is no second thread to share it with.
unsafe impl Sync for OneThread {}

#[cfg(target_feature = "atomics")]
compile_error!("the encoder's state assumes one thread: build without the atomics feature");

static STATE: OneThread = OneThread(RefCell::new(State {
    input: Vec::new(),
    #[cfg(feature = "encode-qr")]
    modules: Vec::new(),
    #[cfg(feature = "encode-qr")]
    info: 0,
    #[cfg(feature = "encode-qr")]
    bits: 0,
    #[cfg(feature = "encode-linear")]
    out: String::new(),
}));

fn code(e: EncodeError) -> i32 {
    match e {
        EncodeError::Invalid => -1,
        EncodeError::TooLong => -2,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn enc_input(len: usize) -> *mut u8 {
    let s = &mut *STATE.0.borrow_mut();
    if s.input.len() < len {
        s.input.resize(len, 0);
    }
    s.input.as_mut_ptr()
}

#[cfg(feature = "encode-qr")]
fn le32(b: &[u8]) -> u32 {
    u32::from_le_bytes([b[0], b[1], b[2], b[3]])
}

#[cfg(feature = "encode-qr")]
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub extern "C" fn qr_encode(
    len: usize,
    ec: u32,
    min_version: u32,
    max_version: u32,
    mask: i32,
    flags: u32,
    eci: i32,
    kanji: u32,
) -> i32 {
    let s = &mut *STATE.0.borrow_mut();
    let pairs_at = len.next_multiple_of(4);
    let Some(pairs_end) = (kanji as usize)
        .checked_mul(8)
        .and_then(|n| n.checked_add(pairs_at))
    else {
        return -1;
    };
    if ec > 3 || mask > 7 || pairs_end > s.input.len().max(len) || len > s.input.len() {
        return -1;
    }
    let table: Vec<(u32, u16)> = s.input[pairs_at..pairs_end]
        .chunks_exact(8)
        .map(|p| (le32(p), le32(&p[4..]) as u16))
        .collect();
    // The host sorts the pairs (a sort here would be 3 KB of module).
    if table.windows(2).any(|w| w[0].0 >= w[1].0) {
        return -1;
    }
    let lookup = |c: char| {
        table
            .binary_search_by_key(&(c as u32), |p| p.0)
            .ok()
            .map(|i| table[i].1)
    };
    let options = QrOptions {
        ec: [Ec::L, Ec::M, Ec::Q, Ec::H][ec as usize],
        min_version: min_version.clamp(1, 41) as u8,
        max_version: max_version.min(40) as u8,
        mask: (mask >= 0).then_some(mask as u8),
        boost_ec: flags & 2 != 0,
        eci: (eci >= 0).then_some(eci as u32),
        kanji: if table.is_empty() {
            None
        } else {
            Some(&lookup)
        },
    };
    let data = &s.input[..len];
    let result = if flags & 1 != 0 {
        qr::encode_qr_bytes(data, &options)
    } else {
        qr::encode_qr_utf8(data, &options)
    };
    match result {
        Ok(q) => {
            s.info = q.version as u32 | (q.ec as u32) << 8 | (q.mask as u32) << 12;
            s.bits = q.data_bits as u32 | (q.capacity_bits as u32) << 16;
            s.modules = q.modules;
            q.size as i32
        }
        Err(e) => code(e),
    }
}

#[cfg(feature = "encode-qr")]
#[unsafe(no_mangle)]
pub extern "C" fn qr_modules() -> *const u8 {
    STATE.0.borrow().modules.as_ptr()
}

#[cfg(feature = "encode-qr")]
#[unsafe(no_mangle)]
pub extern "C" fn qr_info() -> u32 {
    STATE.0.borrow().info
}

#[cfg(feature = "encode-qr")]
#[unsafe(no_mangle)]
pub extern "C" fn qr_bits() -> u32 {
    STATE.0.borrow().bits
}

#[cfg(feature = "encode-linear")]
#[unsafe(no_mangle)]
pub extern "C" fn linear_encode(format: u32, len: usize, flags: u32, wide: u32) -> i32 {
    let s = &mut *STATE.0.borrow_mut();
    if format > 7 || len > s.input.len() {
        return -1;
    }
    let options = LinearOptions {
        wide: wide.clamp(20, 30) as f32 / 10.0,
        check: flags & 1 != 0,
        full_ascii: flags & 2 != 0,
        gs1: flags & 4 != 0,
    };
    match encode_linear(Format::ALL[format as usize], &s.input[..len], &options) {
        Ok(l) => {
            let out = &mut s.out;
            out.clear();
            out.push_str("{\"text\":\"");
            for c in l.text.chars() {
                match c {
                    '"' => out.push_str("\\\""),
                    '\\' => out.push_str("\\\\"),
                    c if (c as u32) < 0x20 || (0x7f..0xa0).contains(&(c as u32)) => {
                        out.push_str("\\u00");
                        out.push(HEX[(c as usize >> 4) & 15] as char);
                        out.push(HEX[c as usize & 15] as char);
                    }
                    c => out.push(c),
                }
            }
            out.push_str("\",\"widths\":[");
            for (i, &w) in l.widths.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                let tenths = (w * 10.0 + 0.5) as u32;
                push_int(out, tenths / 10);
                if tenths % 10 != 0 {
                    out.push('.');
                    out.push((b'0' + (tenths % 10) as u8) as char);
                }
            }
            out.push_str("],\"guards\":[");
            for (i, &g) in l.guards.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                push_int(out, g as u32);
            }
            out.push_str("],\"quiet\":[");
            push_int(out, l.quiet[0] as u32);
            out.push(',');
            push_int(out, l.quiet[1] as u32);
            out.push_str("]}");
            l.widths.len() as i32
        }
        Err(e) => code(e),
    }
}

#[cfg(feature = "encode-linear")]
#[unsafe(no_mangle)]
pub extern "C" fn enc_output_ptr() -> *const u8 {
    STATE.0.borrow().out.as_ptr()
}

#[cfg(feature = "encode-linear")]
#[unsafe(no_mangle)]
pub extern "C" fn enc_output_len() -> usize {
    STATE.0.borrow().out.len()
}

#[cfg(feature = "encode-linear")]
const HEX: &[u8; 16] = b"0123456789abcdef";

#[cfg(feature = "encode-linear")]
fn push_int(out: &mut String, mut v: u32) {
    let mut digits = [0u8; 10];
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
