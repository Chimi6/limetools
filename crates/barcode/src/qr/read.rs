//! From a sampled module grid to the symbol's content: format and version
//! information, unmasking, codewords, Reed-Solomon correction per block,
//! and the data stream.

use super::data::{self, Dialect, Payload};
use super::gf;
use super::symbol::{self, Ec};
use alloc::vec::Vec;

/// A sampled symbol: `n * n` modules, row by row, each dark or light with
/// a confidence (how far its sample was from the threshold, 0 to 255).
#[derive(Default, Clone)]
pub struct Grid {
    pub n: usize,
    pub dark: Vec<bool>,
    pub conf: Vec<u8>,
}

impl Grid {
    #[inline]
    pub fn at(&self, row: usize, col: usize) -> bool {
        self.dark[row * self.n + col]
    }

    /// The grid mirrored about its main diagonal (a symbol seen from the
    /// back, or printed mirrored).
    pub fn transpose(&mut self) {
        let n = self.n;
        for r in 0..n {
            for c in r + 1..n {
                self.dark.swap(r * n + c, c * n + r);
                self.conf.swap(r * n + c, c * n + r);
            }
        }
    }
}

/// A decoded QR symbol.
#[derive(Clone, Debug, PartialEq)]
pub struct Symbol {
    pub payload: Payload,
    pub version: usize,
    pub ec: Ec,
    pub mask: u8,
    /// Codewords Reed-Solomon corrected (erasures included).
    pub corrected: usize,
}

/// Buffers kept between symbols.
#[derive(Default)]
pub struct Work {
    map_version: usize,
    map: Vec<bool>,
    codewords: Vec<u8>,
    conf: Vec<u8>,
    order: Vec<(u16, u16)>,
    block: Vec<u8>,
    block_conf: Vec<(u8, u16)>,
    erasures: Vec<usize>,
    data: Vec<u8>,
}

/// The format information of a grid: both copies, nearest valid code.
pub fn format(g: &Grid) -> Option<(Ec, u8, u32)> {
    let (a, b) = symbol::format_positions(g.n);
    let read = |pos: &[(usize, usize); 15]| {
        pos.iter()
            .enumerate()
            .fold(0u32, |v, (i, &(r, c))| v | (u32::from(g.at(r, c)) << i))
    };
    symbol::nearest_format(&[read(&a), read(&b)])
}

/// The version information of a grid of 45 modules or more.
pub fn version(g: &Grid) -> Option<(usize, u32)> {
    if g.n < 45 {
        return None;
    }
    let (a, b) = symbol::version_positions(g.n);
    let read = |pos: &[(usize, usize); 18]| {
        pos.iter()
            .enumerate()
            .fold(0u32, |v, (i, &(r, c))| v | (u32::from(g.at(r, c)) << i))
    };
    symbol::nearest_version(&[read(&a), read(&b)])
}

/// Decodes a grid as a QR symbol of the version its size gives.
pub fn decode(g: &Grid, w: &mut Work) -> Option<Symbol> {
    if g.n < 21 || (g.n - 17) % 4 != 0 || g.n > 177 {
        return None;
    }
    let version = (g.n - 17) / 4;
    let (ec, mask, _) = format(g)?;
    if w.map_version != version {
        symbol::function_map(version, &mut w.map);
        w.map_version = version;
    }
    let layout = symbol::layout(version, ec);
    // Codewords in placement order, unmasked, each with the lowest
    // confidence of its eight modules.
    w.codewords.clear();
    w.conf.clear();
    let (mut byte, mut bits, mut low) = (0u8, 0, 255u8);
    let total = layout.total;
    symbol::for_each_data_module(version, &w.map, |r, c| {
        if w.codewords.len() >= total {
            return;
        }
        let i = r * g.n + c;
        let bit = g.dark[i] ^ symbol::mask_bit(mask, r, c);
        byte = (byte << 1) | u8::from(bit);
        low = low.min(g.conf[i]);
        bits += 1;
        if bits == 8 {
            w.codewords.push(byte);
            w.conf.push(low);
            byte = 0;
            bits = 0;
            low = 255;
        }
    });
    if w.codewords.len() != total {
        return None;
    }
    symbol::deinterleave(&layout, &mut w.order);
    let corrected = correct_blocks(&layout, w)?;
    let dialect = Dialect::qr(version);
    let payload = data::parse(&w.data, w.data.len() * 8, &dialect)?;
    // A symbol with nothing in it is a random grid that happened to pass:
    // no encoder writes one.
    if payload.bytes.is_empty() {
        return None;
    }
    Some(Symbol {
        payload,
        version,
        ec,
        mask,
        corrected,
    })
}

/// Splits `w.codewords` into the layout's blocks, corrects each, and
/// leaves the data codewords in `w.data`. Returns the count of codewords
/// corrected.
pub(crate) fn correct_blocks(l: &symbol::Layout, w: &mut Work) -> Option<usize> {
    w.data.clear();
    let mut corrected = 0;
    for b in 0..l.blocks {
        let data_len = l.short_data + usize::from(b >= l.short_blocks);
        let len = data_len + l.ec;
        w.block.clear();
        w.block.resize(len, 0);
        w.block_conf.clear();
        for (k, &(blk, idx)) in w.order.iter().enumerate() {
            if blk as usize == b {
                w.block[idx as usize] = w.codewords[k];
                w.block_conf.push((w.conf[k], idx));
            }
        }
        corrected += correct_block(&mut w.block, &mut w.block_conf, &mut w.erasures, l)?;
        w.data.extend_from_slice(&w.block[..data_len]);
    }
    Some(corrected)
}

/// Errors only first; then, if that fails, with the least certain
/// codewords as erasures (each erasure costs half an error), which reads
/// blocks a little past the error-only limit when the doubtful modules
/// are the wrong ones.
fn correct_block(
    block: &mut [u8],
    conf: &mut [(u8, u16)],
    erasures: &mut Vec<usize>,
    l: &symbol::Layout,
) -> Option<usize> {
    let budget = l.ec - l.spare;
    // Errors alone at the full capacity: a wrong block that lands within
    // t errors of another codeword is rare enough (under one in a million
    // for the smallest symbol) that the standard's reserve is kept only
    // for the erasure passes below, which trust weaker evidence.
    if let Some(n) = gf::correct(block, l.ec, &[], 0) {
        return Some(n);
    }
    crate::math::sort_small(conf, |&(c, _)| c as f32);
    let saved: Vec<u8> = block.to_vec();
    for k in [budget / 2, budget.saturating_sub(3)] {
        if k < 2 || k > conf.len() {
            continue;
        }
        erasures.clear();
        erasures.extend(conf[..k].iter().map(|&(_, i)| i as usize));
        block.copy_from_slice(&saved);
        if let Some(n) = gf::correct(block, l.ec, erasures, l.spare) {
            return Some(n.max(k));
        }
    }
    block.copy_from_slice(&saved);
    None
}
