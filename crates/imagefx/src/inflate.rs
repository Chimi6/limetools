//! DEFLATE (RFC 1951) and zlib (RFC 1950) decompression, for the PNG and
//! APNG decoder.
//!
//! TEMPORARY(sublime): a codec; Sublime will own it (see `codec`).
//!
//! Hostile input is the normal case: every length, distance and code table
//! is checked, the output never grows past the limit the caller gives (a
//! decompression bomb stops there), and nothing panics. Huffman codes are
//! decoded through one table indexed by the next `max` bits, where `max`
//! is the longest code in the block (rarely above 12), so a symbol is one
//! read; the bit buffer is refilled eight bytes at a time.

use crate::deflate::{CL_ORDER, DIST_BASE, DIST_EXTRA, LEN_BASE, LEN_EXTRA};
use alloc::vec::Vec;

/// Why a stream did not decode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InflateError {
    /// The data ended before the final block did.
    Truncated,
    /// A malformed block, code table, length or distance.
    Corrupt,
    /// The output would pass the caller's limit.
    TooLarge,
    /// The zlib header or Adler-32 checksum is wrong.
    BadZlib,
}

struct Bits<'a> {
    d: &'a [u8],
    pos: usize,
    acc: u64,
    n: u32,
    /// Bits consumed past the end of the data (read as zeros).
    over: u32,
}

impl<'a> Bits<'a> {
    fn new(d: &'a [u8]) -> Self {
        Bits {
            d,
            pos: 0,
            acc: 0,
            n: 0,
            over: 0,
        }
    }
    #[inline(always)]
    fn refill(&mut self) {
        if self.n <= 56 {
            if self.pos + 8 <= self.d.len() {
                let w = u64::from_le_bytes(self.d[self.pos..self.pos + 8].try_into().expect("8"));
                self.acc |= w << self.n;
                let k = (63 - self.n) / 8;
                self.pos += k as usize;
                self.n += k * 8;
            } else {
                while self.n <= 56 {
                    if self.pos < self.d.len() {
                        self.acc |= (self.d[self.pos] as u64) << self.n;
                        self.pos += 1;
                    } else {
                        self.over += 8;
                    }
                    self.n += 8;
                }
            }
        }
    }
    #[inline(always)]
    fn peek(&self, k: u32) -> u32 {
        (self.acc & ((1u64 << k) - 1)) as u32
    }
    #[inline(always)]
    fn consume(&mut self, k: u32) {
        self.acc >>= k;
        self.n -= k;
    }
    #[inline(always)]
    fn get(&mut self, k: u32) -> u32 {
        self.refill();
        let v = self.peek(k);
        self.consume(k);
        v
    }
    /// Past the end of the input by more than padding allows.
    fn overrun(&self) -> bool {
        self.over > self.n
    }
    fn align(&mut self) {
        let r = self.n % 8;
        self.consume(r);
    }
    /// Bytes consumed so far (whole bytes, after `align`).
    fn byte_pos(&self) -> usize {
        (self.pos + (self.over / 8) as usize).saturating_sub((self.n / 8) as usize)
    }
}

/// A decoding table: entry = symbol << 4 | length, 0 = invalid.
struct Table {
    entries: Vec<u16>,
    bits: u32,
}

impl Table {
    fn new() -> Self {
        Table {
            entries: Vec::new(),
            bits: 0,
        }
    }

    /// Builds from code lengths. Over-subscribed codes fail; an incomplete
    /// code is accepted (unused bit patterns decode as invalid).
    fn build(&mut self, lengths: &[u8]) -> Result<(), InflateError> {
        let mut count = [0u32; 16];
        for &l in lengths {
            count[l as usize] += 1;
        }
        count[0] = 0;
        let max = (1..16).rev().find(|&b| count[b] > 0).unwrap_or(0) as u32;
        let mut left: i32 = 1;
        for &c in count.iter().skip(1) {
            left = left * 2 - c as i32;
            if left < 0 {
                return Err(InflateError::Corrupt);
            }
        }
        let bits = max.max(1);
        self.bits = bits;
        self.entries.clear();
        self.entries.resize(1 << bits, 0);
        let mut next = [0u32; 16];
        let mut code = 0u32;
        for b in 1..16 {
            code = (code + count[b - 1]) << 1;
            next[b] = code;
        }
        for (sym, &l) in lengths.iter().enumerate() {
            if l == 0 {
                continue;
            }
            let c = next[l as usize];
            next[l as usize] += 1;
            let rev = c.reverse_bits() >> (32 - l as u32);
            let entry = (sym as u16) << 4 | l as u16;
            let step = 1usize << l;
            let mut i = rev as usize;
            while i < self.entries.len() {
                self.entries[i] = entry;
                i += step;
            }
        }
        Ok(())
    }

    #[inline(always)]
    fn decode(&self, b: &mut Bits) -> Result<usize, InflateError> {
        b.refill();
        let e = self.entries[b.peek(self.bits) as usize];
        if e == 0 {
            return Err(InflateError::Corrupt);
        }
        b.consume((e & 15) as u32);
        Ok((e >> 4) as usize)
    }
}

/// Inflates a raw DEFLATE stream, at most `limit` bytes of output.
pub fn inflate(data: &[u8], limit: usize) -> Result<Vec<u8>, InflateError> {
    let mut out = Vec::new();
    inflate_into(data, limit, &mut out).map(|_| out)
}

/// Inflates into `out` (appending); returns the input bytes consumed.
pub fn inflate_into(data: &[u8], limit: usize, out: &mut Vec<u8>) -> Result<usize, InflateError> {
    let base = out.len();
    let mut b = Bits::new(data);
    let mut lit = Table::new();
    let mut dist = Table::new();
    let (fixed_lit, fixed_dist) = {
        let mut ll = [0u8; 288];
        for (i, l) in ll.iter_mut().enumerate() {
            *l = match i {
                0..=143 => 8,
                144..=255 => 9,
                256..=279 => 7,
                _ => 8,
            };
        }
        let mut a = Table::new();
        let mut d = Table::new();
        a.build(&ll)?;
        d.build(&[5u8; 30])?;
        (a, d)
    };
    loop {
        let last = b.get(1);
        let kind = b.get(2);
        match kind {
            0 => {
                b.align();
                let len = b.get(16);
                let nlen = b.get(16);
                if len != !nlen & 0xffff {
                    return Err(InflateError::Corrupt);
                }
                // Drain the bit buffer, then copy.
                let mut len = len as usize;
                while len > 0 && b.n >= 8 {
                    if out.len() - base >= limit {
                        return Err(InflateError::TooLarge);
                    }
                    out.push(b.get(8) as u8);
                    len -= 1;
                }
                if b.overrun() {
                    return Err(InflateError::Truncated);
                }
                let p = b.byte_pos();
                let src = data.get(p..p + len).ok_or(InflateError::Truncated)?;
                if out.len() - base + len > limit {
                    return Err(InflateError::TooLarge);
                }
                out.extend_from_slice(src);
                b = Bits {
                    d: data,
                    pos: p + len,
                    acc: 0,
                    n: 0,
                    over: 0,
                };
            }
            1 => decode_block(&mut b, &fixed_lit, &fixed_dist, out, base, limit)?,
            2 => {
                read_dynamic(&mut b, &mut lit, &mut dist)?;
                decode_block(&mut b, &lit, &dist, out, base, limit)?;
            }
            _ => return Err(InflateError::Corrupt),
        }
        if b.overrun() {
            return Err(InflateError::Truncated);
        }
        if last == 1 {
            b.align();
            return Ok(b.byte_pos().min(data.len()));
        }
    }
}

fn read_dynamic(b: &mut Bits, lit: &mut Table, dist: &mut Table) -> Result<(), InflateError> {
    let hlit = b.get(5) as usize + 257;
    let hdist = b.get(5) as usize + 1;
    let hclen = b.get(4) as usize + 4;
    if hlit > 286 || hdist > 30 {
        return Err(InflateError::Corrupt);
    }
    let mut cl = [0u8; 19];
    for &k in &CL_ORDER[..hclen] {
        cl[k] = b.get(3) as u8;
    }
    let mut clt = Table::new();
    clt.build(&cl)?;
    let mut lengths = [0u8; 316];
    let total = hlit + hdist;
    let mut i = 0;
    while i < total {
        if b.overrun() {
            return Err(InflateError::Truncated);
        }
        let s = clt.decode(b)?;
        let (v, rep) = match s {
            0..=15 => (s as u8, 1),
            16 => {
                if i == 0 {
                    return Err(InflateError::Corrupt);
                }
                (lengths[i - 1], 3 + b.get(2) as usize)
            }
            17 => (0, 3 + b.get(3) as usize),
            _ => (0, 11 + b.get(7) as usize),
        };
        if i + rep > total {
            return Err(InflateError::Corrupt);
        }
        lengths[i..i + rep].iter_mut().for_each(|l| *l = v);
        i += rep;
    }
    if lengths[256] == 0 {
        return Err(InflateError::Corrupt);
    }
    lit.build(&lengths[..hlit])?;
    dist.build(&lengths[hlit..total])?;
    Ok(())
}

fn decode_block(
    b: &mut Bits,
    lit: &Table,
    dist: &Table,
    out: &mut Vec<u8>,
    base: usize,
    limit: usize,
) -> Result<(), InflateError> {
    loop {
        if b.overrun() {
            return Err(InflateError::Truncated);
        }
        let s = lit.decode(b)?;
        if s < 256 {
            if out.len() - base >= limit {
                return Err(InflateError::TooLarge);
            }
            out.push(s as u8);
            continue;
        }
        if s == 256 {
            return Ok(());
        }
        let c = s - 257;
        if c >= 29 {
            return Err(InflateError::Corrupt);
        }
        let len = LEN_BASE[c] as usize + b.get(LEN_EXTRA[c] as u32) as usize;
        let dc = dist.decode(b)?;
        if dc >= 30 {
            return Err(InflateError::Corrupt);
        }
        let d = DIST_BASE[dc] as usize + b.get(DIST_EXTRA[dc] as u32) as usize;
        let have = out.len() - base;
        if d > have {
            return Err(InflateError::Corrupt);
        }
        if have + len > limit {
            return Err(InflateError::TooLarge);
        }
        let start = out.len() - d;
        if d >= len {
            out.extend_from_within(start..start + len);
        } else if d == 1 {
            let v = out[start];
            out.resize(out.len() + len, v);
        } else {
            for k in 0..len {
                let v = out[start + k];
                out.push(v);
            }
        }
    }
}

/// Inflates a zlib stream (checking its header and Adler-32), at most
/// `limit` bytes of output.
pub fn zlib_decompress(data: &[u8], limit: usize) -> Result<Vec<u8>, InflateError> {
    let mut out = Vec::new();
    zlib_into(data, limit, &mut out, true)?;
    Ok(out)
}

/// Inflates a zlib stream into `out`. With `check`, a wrong Adler-32 (or a
/// missing one) is an error; without, it is ignored (browsers ignore it).
pub fn zlib_into(
    data: &[u8],
    limit: usize,
    out: &mut Vec<u8>,
    check: bool,
) -> Result<(), InflateError> {
    if data.len() < 2 {
        return Err(InflateError::Truncated);
    }
    let (cmf, flg) = (data[0], data[1]);
    if cmf & 0x0f != 8
        || cmf >> 4 > 7
        || (cmf as u16 * 256 + flg as u16) % 31 != 0
        || flg & 0x20 != 0
    {
        return Err(InflateError::BadZlib);
    }
    let start = out.len();
    let used = inflate_into(&data[2..], limit, out)?;
    if check {
        let tail = data
            .get(2 + used..2 + used + 4)
            .ok_or(InflateError::BadZlib)?;
        let want = u32::from_be_bytes([tail[0], tail[1], tail[2], tail[3]]);
        if crate::deflate::adler32(1, &out[start..]) != want {
            return Err(InflateError::BadZlib);
        }
    }
    Ok(())
}

/// Default output allowance for callers without a better bound.
pub const NO_LIMIT: usize = usize::MAX;

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn known_streams() {
        // Python's zlib output for "hello hello hello hello\n" (level 9).
        let z = [
            0x78, 0xda, 0xcb, 0x48, 0xcd, 0xc9, 0xc9, 0x57, 0xc8, 0x40, 0x27, 0xb9, 0x00, 0x70,
            0xbe, 0x08, 0xbb,
        ];
        assert_eq!(
            zlib_decompress(&z, 100).unwrap(),
            b"hello hello hello hello\n"
        );
        // Python's zlib at level 6 (dynamic blocks, long matches).
        let text: Vec<u8> = (0..=255u8)
            .cycle()
            .take(256 * 40)
            .chain(
                b"The quick brown fox jumps over the lazy dog"
                    .iter()
                    .copied()
                    .cycle()
                    .take(43 * 30),
            )
            .collect();
        let z6 = include_bytes!("../tests/data/zlib6.bin");
        assert_eq!(zlib_decompress(z6, NO_LIMIT).unwrap(), text);
        // A stored block.
        let s = [0x01, 0x03, 0x00, 0xfc, 0xff, b'a', b'b', b'c'];
        assert_eq!(inflate(&s, 10).unwrap(), b"abc");
    }

    #[test]
    fn hostile_streams_fail_cleanly() {
        let mut seed = 3u32;
        for len in 0..300 {
            for _ in 0..20 {
                let d: Vec<u8> = (0..len)
                    .map(|_| {
                        seed ^= seed << 13;
                        seed ^= seed >> 17;
                        seed ^= seed << 5;
                        seed as u8
                    })
                    .collect();
                let _ = inflate(&d, 1 << 16);
                let _ = zlib_decompress(&d, 1 << 16);
            }
        }
        // A bomb stops at the limit.
        let big = crate::deflate::zlib_compress(&vec![0u8; 1 << 20], 6);
        assert_eq!(zlib_decompress(&big, 1000), Err(InflateError::TooLarge));
        // Truncation is reported.
        assert!(zlib_decompress(&big[..big.len() / 2], NO_LIMIT).is_err());
    }
}
