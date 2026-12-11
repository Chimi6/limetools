//! DEFLATE (RFC 1951) and its zlib wrapper (RFC 1950), the compressor.
//!
//! TEMPORARY(sublime): a codec; Sublime will own it (see `codec`).
//!
//! Written for PNG and APNG, where the data is filtered pixel rows: long
//! runs, repeats a row or a frame apart, few distinct byte values. Effort
//! picks the method:
//!
//! - `0`: stored blocks (no compression).
//! - `1` to `3`: greedy matching through hash chains of 4 to 16 links.
//! - `4` to `6`: lazy matching (a match is deferred when the next byte
//!   starts a longer one), 32 to 128 links; `6` is the default.
//! - `7` to `9`: optimal parsing. Every match length at every position is
//!   found once (the closest distance for each length, from chains of 512
//!   to 4096 links); then a shortest path through the bytes, priced by a
//!   model of the block's Huffman codes, picks the symbols, and the model
//!   is re-estimated from the result and the path found again (4, 4 or 8
//!   times), keeping the cheapest. A match of 128 bytes (258 at 8 and 9)
//!   is taken without searching the positions it covers. That is Zopfli's method (Alakuijala and
//!   Vandevenne, 2013), re-derived here; Zopfli itself is not used.
//!
//! Matching compares eight bytes at a time; the hash of three bytes heads
//! chains through a 32 KB ring. A match at least `nice` long is taken at
//! once and the bytes it covers are only inserted, never searched (runs of
//! one colour cost nothing). Blocks are chosen by cost: the symbols are cut
//! into pieces of 2048, and a piece joins the block before it whenever one
//! block of both is smaller than two; each block is written as whichever of
//! stored, fixed or dynamic Huffman is smallest, computed exactly. Huffman codes are limited
//! to 15 bits (7 for the code-length code) by package-merge (Larmore and
//! Hirschberg, 1990), which is optimal, rather than zlib's heuristic.

use alloc::vec;
use alloc::vec::Vec;

/// Highest effort.
pub const MAX_EFFORT: u8 = 9;
/// The default effort.
pub const DEFAULT_EFFORT: u8 = 6;

pub(crate) const LEN_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
pub(crate) const LEN_EXTRA: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
pub(crate) const DIST_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
pub(crate) const DIST_EXTRA: [u8; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];
/// The order code-length code lengths are stored in.
pub(crate) const CL_ORDER: [usize; 19] = [
    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
];

const WINDOW: usize = 32768;
const WMASK: usize = WINDOW - 1;
const HASH_BITS: u32 = 15;
const MIN_MATCH: usize = 3;
const MAX_MATCH: usize = 258;
/// Symbols gathered before blocks are chosen (greedy and lazy).
const SEGMENT_SYMBOLS: usize = 1 << 18;
/// Input bytes parsed together (optimal parsing).
const OPT_BLOCK: usize = 1 << 18;
/// The pieces a segment is cut into before neighbours are merged.
const CHUNK_SYMBOLS: usize = 2048;

/// Length symbol (0 to 28, add 257) of a match length 3 to 258.
fn len_code(len: usize) -> usize {
    debug_assert!((3..=258).contains(&len));
    // A short search: 29 entries.
    let mut c = 28;
    while LEN_BASE[c] as usize > len {
        c -= 1;
    }
    c
}

/// Distance code (0 to 29) of a distance 1 to 32768.
fn dist_code(dist: usize) -> usize {
    debug_assert!((1..=32768).contains(&dist));
    if dist <= 4 {
        return dist - 1;
    }
    // Two codes per power of two above 4.
    let d = dist - 1;
    let bits = usize::BITS - 1 - d.leading_zeros(); // floor(log2(d)), >= 2
    let half = (d >> (bits - 1)) & 1;
    (bits as usize) * 2 + half
}

/// Tables computed once per compressor.
struct Codes {
    len_code: [u8; 259],
    /// Distance code for distances 1..=256 (index dist - 1), and for larger
    /// ones by `(dist - 1) >> 7` (index 256 + that).
    dist_code: [u8; 512],
}

impl Codes {
    fn new() -> Self {
        let mut len = [0u8; 259];
        for (l, c) in len.iter_mut().enumerate().skip(3) {
            *c = len_code(l) as u8;
        }
        let mut dist = [0u8; 512];
        for d in 1..=256usize {
            dist[d - 1] = dist_code(d) as u8;
        }
        for k in 2..256usize {
            dist[256 + k] = dist_code((k << 7) + 1) as u8;
        }
        Codes {
            len_code: len,
            dist_code: dist,
        }
    }
    #[inline(always)]
    fn dist(&self, d: usize) -> usize {
        if d <= 256 {
            self.dist_code[d - 1] as usize
        } else {
            self.dist_code[256 + ((d - 1) >> 7)] as usize
        }
    }
}

/// An LZ77 symbol: a literal byte (`< 256`), or `dist << 9 | len`.
type Sym = u32;

#[inline(always)]
fn sym_match(len: usize, dist: usize) -> Sym {
    ((dist as u32) << 9) | len as u32
}

/// LSB-first bit writer.
struct BitWriter<'a> {
    out: &'a mut Vec<u8>,
    acc: u64,
    n: u32,
}

impl<'a> BitWriter<'a> {
    fn new(out: &'a mut Vec<u8>) -> Self {
        BitWriter { out, acc: 0, n: 0 }
    }
    #[inline(always)]
    fn put(&mut self, bits: u32, count: u32) {
        debug_assert!(count <= 32);
        self.acc |= (bits as u64) << self.n;
        self.n += count;
        if self.n >= 32 {
            self.out.extend_from_slice(&(self.acc as u32).to_le_bytes());
            self.acc >>= 32;
            self.n -= 32;
        }
    }
    fn align(&mut self) {
        while self.n > 0 {
            self.out.push(self.acc as u8);
            self.acc >>= 8;
            self.n = self.n.saturating_sub(8);
        }
        self.acc = 0;
    }
}

/// Reverses the low `len` bits of `code`.
#[inline(always)]
fn reverse(code: u32, len: u32) -> u32 {
    code.reverse_bits() >> (32 - len)
}

/// Code lengths for `freq`, at most `limit` bits, by package-merge.
/// Symbols with zero frequency get length 0. A single used symbol gets 1.
pub(crate) fn huffman_lengths(freq: &[u32], limit: u32, lengths: &mut [u8]) {
    lengths.iter_mut().for_each(|l| *l = 0);
    let mut leaves: Vec<(u32, u16)> = freq
        .iter()
        .enumerate()
        .filter(|&(_, &f)| f > 0)
        .map(|(i, &f)| (f, i as u16))
        .collect();
    match leaves.len() {
        0 => return,
        1 => {
            lengths[leaves[0].1 as usize] = 1;
            return;
        }
        _ => {}
    }
    // Stable by (frequency, symbol): insertion sort is fine for <= 288.
    for i in 1..leaves.len() {
        let mut j = i;
        while j > 0 && leaves[j - 1].0 > leaves[j].0 {
            leaves.swap(j - 1, j);
            j -= 1;
        }
    }
    let n = leaves.len();
    debug_assert!(n <= 1 << limit);
    // Each level's merged list, as (weight, is_leaf) in order. Level 0 is
    // the leaves alone.
    let mut levels: Vec<Vec<(u64, bool)>> = Vec::with_capacity(limit as usize);
    levels.push(leaves.iter().map(|&(f, _)| (f as u64, true)).collect());
    for _ in 1..limit {
        let prev = levels.last().expect("a level");
        let mut merged = Vec::with_capacity(n + prev.len() / 2);
        let mut li = 0;
        let mut pi = 0;
        let packages = prev.len() / 2;
        while li < n || pi < packages {
            let pw = if pi < packages {
                prev[2 * pi].0 + prev[2 * pi + 1].0
            } else {
                u64::MAX
            };
            let lw = if li < n {
                leaves[li].0 as u64
            } else {
                u64::MAX
            };
            if lw <= pw {
                merged.push((lw, true));
                li += 1;
            } else {
                merged.push((pw, false));
                pi += 1;
            }
        }
        levels.push(merged);
    }
    // Select the first 2n - 2 items of the top list; walk down.
    let mut m = 2 * n - 2;
    let mut counts = vec![0u8; n];
    for level in levels.iter().rev() {
        let mut leaf_k = 0;
        let mut packages = 0;
        for &(_, is_leaf) in &level[..m.min(level.len())] {
            if is_leaf {
                leaf_k += 1;
            } else {
                packages += 1;
            }
        }
        for c in counts.iter_mut().take(leaf_k) {
            *c += 1;
        }
        m = packages * 2;
        if m == 0 {
            break;
        }
    }
    for (k, &(_, sym)) in leaves.iter().enumerate() {
        lengths[sym as usize] = counts[k];
    }
}

/// Canonical codes (already bit-reversed for writing) from lengths.
pub(crate) fn canonical(lengths: &[u8], codes: &mut [u32]) {
    let mut bl_count = [0u32; 16];
    for &l in lengths {
        bl_count[l as usize] += 1;
    }
    bl_count[0] = 0;
    let mut next = [0u32; 16];
    let mut code = 0u32;
    for bits in 1..16 {
        code = (code + bl_count[bits - 1]) << 1;
        next[bits] = code;
    }
    for (i, &l) in lengths.iter().enumerate() {
        if l > 0 {
            codes[i] = reverse(next[l as usize], l as u32);
            next[l as usize] += 1;
        } else {
            codes[i] = 0;
        }
    }
}

fn fixed_lengths() -> ([u8; 288], [u8; 30]) {
    let mut ll = [0u8; 288];
    for (i, l) in ll.iter_mut().enumerate() {
        *l = match i {
            0..=143 => 8,
            144..=255 => 9,
            256..=279 => 7,
            _ => 8,
        };
    }
    (ll, [5u8; 30])
}

/// A dynamic block's header, ready to write.
struct DynHeader {
    hlit: usize,
    hdist: usize,
    hclen: usize,
    cl_lengths: [u8; 19],
    cl_codes: [u32; 19],
    /// The run-length-coded lengths: (symbol, extra value).
    rle: Vec<(u8, u8)>,
    bits: u64,
}

fn dyn_header(ll: &[u8; 288], dl: &[u8; 30]) -> DynHeader {
    let mut hlit = 286;
    while hlit > 257 && ll[hlit - 1] == 0 {
        hlit -= 1;
    }
    let mut hdist = 30;
    while hdist > 1 && dl[hdist - 1] == 0 {
        hdist -= 1;
    }
    let mut all = Vec::with_capacity(hlit + hdist);
    all.extend_from_slice(&ll[..hlit]);
    all.extend_from_slice(&dl[..hdist]);
    // Run-length code the lengths (16: repeat previous 3-6, 17: zeros 3-10,
    // 18: zeros 11-138).
    let mut rle = Vec::new();
    let mut i = 0;
    while i < all.len() {
        let v = all[i];
        let mut run = 1;
        while i + run < all.len() && all[i + run] == v {
            run += 1;
        }
        let mut left = run;
        if v == 0 {
            while left >= 11 {
                let k = left.min(138);
                rle.push((18, (k - 11) as u8));
                left -= k;
            }
            if left >= 3 {
                rle.push((17, (left - 3) as u8));
                left = 0;
            }
            for _ in 0..left {
                rle.push((0, 0));
            }
        } else {
            rle.push((v, 0));
            left -= 1;
            while left >= 3 {
                let k = left.min(6);
                rle.push((16, (k - 3) as u8));
                left -= k;
            }
            for _ in 0..left {
                rle.push((v, 0));
            }
        }
        i += run;
    }
    let mut cl_freq = [0u32; 19];
    for &(s, _) in &rle {
        cl_freq[s as usize] += 1;
    }
    let mut cl_lengths = [0u8; 19];
    huffman_lengths(&cl_freq, 7, &mut cl_lengths);
    let mut cl_codes = [0u32; 19];
    canonical(&cl_lengths, &mut cl_codes);
    let mut hclen = 19;
    while hclen > 4 && cl_lengths[CL_ORDER[hclen - 1]] == 0 {
        hclen -= 1;
    }
    let mut bits = 5 + 5 + 4 + 3 * hclen as u64;
    for &(s, _) in &rle {
        bits += cl_lengths[s as usize] as u64
            + match s {
                16 => 2,
                17 => 3,
                18 => 7,
                _ => 0,
            };
    }
    DynHeader {
        hlit,
        hdist,
        hclen,
        cl_lengths,
        cl_codes,
        rle,
        bits,
    }
}

/// The compressor; reuse it to keep its tables.
pub struct Deflater {
    codes: Codes,
    head: Vec<u32>,
    prev: Vec<u32>,
    syms: Vec<Sym>,
}

impl Default for Deflater {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Copy)]
struct Params {
    chain: usize,
    nice: usize,
    lazy: bool,
    iterations: usize,
}

fn params(effort: u8) -> Params {
    let (chain, nice, lazy, iterations) = match effort {
        1 => (4, 8, false, 0),
        2 => (8, 16, false, 0),
        3 => (16, 32, true, 0),
        4 => (32, 64, true, 0),
        5 => (64, 128, true, 0),
        6 => (128, 258, true, 0),
        7 => (512, 128, true, 4),
        8 => (1024, 258, true, 4),
        _ => (4096, 258, true, 8),
    };
    Params {
        chain,
        nice,
        lazy,
        iterations,
    }
}

#[inline(always)]
fn hash3(d: &[u8], p: usize) -> usize {
    let v = (d[p] as u32) | (d[p + 1] as u32) << 8 | (d[p + 2] as u32) << 16;
    (v.wrapping_mul(0x9E37_79B1) >> (32 - HASH_BITS)) as usize
}

/// Length of the common prefix of `d[a..]` and `d[b..]` (a < b), at most `max`.
#[inline(always)]
fn match_len(d: &[u8], a: usize, b: usize, max: usize) -> usize {
    let mut l = 0;
    while l + 8 <= max {
        let x = u64::from_le_bytes(d[a + l..a + l + 8].try_into().expect("8 bytes"));
        let y = u64::from_le_bytes(d[b + l..b + l + 8].try_into().expect("8 bytes"));
        let diff = x ^ y;
        if diff != 0 {
            return l + (diff.trailing_zeros() / 8) as usize;
        }
        l += 8;
    }
    while l < max && d[a + l] == d[b + l] {
        l += 1;
    }
    l
}

impl Deflater {
    pub fn new() -> Self {
        Deflater {
            codes: Codes::new(),
            head: vec![0; 1 << HASH_BITS],
            prev: vec![0; WINDOW],
            syms: Vec::new(),
        }
    }

    /// Compresses `data` as a raw DEFLATE stream, appended to `out`.
    pub fn deflate(&mut self, data: &[u8], effort: u8, out: &mut Vec<u8>) {
        let effort = effort.min(MAX_EFFORT);
        let mut w = BitWriter::new(out);
        if effort == 0 || data.is_empty() {
            write_stored(&mut w, data, true);
            w.align();
            return;
        }
        self.head.iter_mut().for_each(|h| *h = 0);
        let p = params(effort);
        if p.iterations > 0 {
            self.optimal(data, p, &mut w);
        } else {
            self.greedy(data, p, &mut w);
        }
        w.align();
    }

    /// `deflate` with explicit settings, for tuning the effort levels:
    /// hash-chain links, the length taken without looking further, lazy
    /// matching, and optimal-parsing passes (0: none).
    #[doc(hidden)]
    pub fn deflate_tuned(
        &mut self,
        data: &[u8],
        chain: usize,
        nice: usize,
        lazy: bool,
        iterations: usize,
        out: &mut Vec<u8>,
    ) {
        let mut w = BitWriter::new(out);
        self.head.iter_mut().for_each(|h| *h = 0);
        let p = Params {
            chain,
            nice,
            lazy,
            iterations,
        };
        if iterations > 0 {
            self.optimal(data, p, &mut w);
        } else {
            self.greedy(data, p, &mut w);
        }
        w.align();
    }

    /// Compresses `data` as a zlib stream (header, DEFLATE, Adler-32).
    pub fn zlib(&mut self, data: &[u8], effort: u8, out: &mut Vec<u8>) {
        let flevel = match effort {
            0 | 1 => 0u8,
            2..=5 => 1,
            6 => 2,
            _ => 3,
        };
        let cmf = 0x78u8;
        let mut flg = flevel << 6;
        flg += 31 - ((cmf as u16 * 256 + flg as u16) % 31) as u8;
        out.push(cmf);
        out.push(flg);
        self.deflate(data, effort, out);
        out.extend_from_slice(&adler32(1, data).to_be_bytes());
    }

    #[inline(always)]
    fn insert(&mut self, d: &[u8], p: usize) {
        if p + MIN_MATCH <= d.len() {
            let h = hash3(d, p);
            self.prev[p & WMASK] = self.head[h];
            self.head[h] = p as u32 + 1;
        }
    }

    /// The longest match at `p` (length, distance), or length 0.
    #[inline(always)]
    fn longest(
        &self,
        d: &[u8],
        p: usize,
        chain: usize,
        nice: usize,
        at_least: usize,
    ) -> (usize, usize) {
        let max = (d.len() - p).min(MAX_MATCH);
        if max < MIN_MATCH {
            return (0, 0);
        }
        let h = hash3(d, p);
        let mut cand = self.head[h] as usize;
        let mut best = (at_least.max(MIN_MATCH - 1), 0usize);
        let mut links = chain;
        let mut last = p;
        while cand > 0 && links > 0 {
            let c = cand - 1;
            if c >= last || p - c > WINDOW - 1 {
                break;
            }
            last = c;
            // Quick reject: the byte just past the best length must match.
            if d[c + best.0.min(max - 1)] == d[p + best.0.min(max - 1)] {
                let l = match_len(d, c, p, max);
                if l > best.0 {
                    best = (l, p - c);
                    if l >= nice || l == max {
                        break;
                    }
                }
            }
            cand = self.prev[c & WMASK] as usize;
            links -= 1;
        }
        if best.1 == 0 { (0, 0) } else { best }
    }

    fn greedy(&mut self, d: &[u8], p: Params, w: &mut BitWriter) {
        let mut syms = core::mem::take(&mut self.syms);
        syms.clear();
        let mut block_start = 0usize;
        let mut i = 0usize;
        let n = d.len();
        // Lazy evaluation state: a match found at i - 1 not yet emitted.
        let mut pending: Option<(usize, usize)> = None;
        while i < n {
            let (len, dist) = self.longest(d, i, p.chain, p.nice, 0);
            self.insert(d, i);
            if let Some((plen, pdist)) = pending {
                if len > plen {
                    // The match here is better: the byte before is a literal.
                    syms.push(d[i - 1] as Sym);
                    if len >= p.nice {
                        syms.push(sym_match(len, dist));
                        for k in i + 1..i + len {
                            self.insert(d, k);
                        }
                        i += len;
                        pending = None;
                    } else {
                        pending = Some((len, dist));
                        i += 1;
                    }
                } else {
                    syms.push(sym_match(plen, pdist));
                    // i - 1 + plen is the next position; i is inserted.
                    for k in i + 1..i - 1 + plen {
                        self.insert(d, k);
                    }
                    i = i - 1 + plen;
                    pending = None;
                }
            } else if len >= MIN_MATCH {
                if p.lazy && len < p.nice {
                    pending = Some((len, dist));
                    i += 1;
                } else {
                    syms.push(sym_match(len, dist));
                    for k in i + 1..i + len {
                        self.insert(d, k);
                    }
                    i += len;
                }
            } else {
                syms.push(d[i] as Sym);
                i += 1;
            }
            if pending.is_none() && syms.len() >= SEGMENT_SYMBOLS {
                self.emit_segment(w, &syms, &d[block_start..i], false);
                syms.clear();
                block_start = i;
            }
        }
        if let Some((plen, pdist)) = pending {
            syms.push(sym_match(plen, pdist));
        }
        self.emit_segment(w, &syms, &d[block_start..n], true);
        self.syms = syms;
    }

    /// Optimal parsing, block by block of `OPT_BLOCK` input bytes.
    fn optimal(&mut self, d: &[u8], p: Params, w: &mut BitWriter) {
        let n = d.len();
        let mut start = 0;
        // Matches per position of the block: `ends[k]..ends[k+1]` index
        // `recs`, each (length, distance), lengths increasing; the closest
        // distance for every length up to a record's length is that record's.
        let mut recs: Vec<(u16, u16)> = Vec::new();
        let mut ends: Vec<u32> = Vec::new();
        let mut cost: Vec<f32> = Vec::new();
        let mut from: Vec<u32> = Vec::new();
        let mut best_syms: Vec<Sym> = Vec::new();
        let mut syms: Vec<Sym> = Vec::new();
        while start < n {
            let end = (start + OPT_BLOCK).min(n);
            let bn = end - start;
            // 1. Find the matches.
            recs.clear();
            ends.clear();
            ends.push(0);
            let mut skip_to = start;
            for i in start..end {
                if i >= skip_to {
                    self.find_all(d, i, p.chain, p.nice, &mut recs);
                    if let Some(&(l, _)) = recs.last() {
                        // A long match: take it; do not search inside it.
                        let first_rec = ends[ends.len() - 1] as usize;
                        if recs.len() > first_rec && l as usize >= p.nice {
                            let r = recs[recs.len() - 1];
                            recs.truncate(first_rec);
                            recs.push(r);
                            skip_to = i + l as usize;
                        }
                    }
                }
                self.insert(d, i);
                ends.push(recs.len() as u32);
            }
            // 2. Starting statistics: a lazy parse of the block, priced
            // as its own block.
            let mut model = {
                syms.clear();
                self.lazy_from_recs(d, start, end, &recs, &ends, &mut syms);
                Model::from_syms(&syms, &self.codes)
            };
            best_syms.clear();
            best_syms.extend_from_slice(&syms);
            let mut best_bits = self.block_bits(&best_syms);
            // 3. Shortest paths, re-estimating the model.
            cost.clear();
            cost.resize(bn + 1, f32::INFINITY);
            from.clear();
            from.resize(bn + 1, 0);
            for _ in 0..p.iterations {
                cost.iter_mut().for_each(|c| *c = f32::INFINITY);
                cost[0] = 0.0;
                for k in 0..bn {
                    let c0 = cost[k];
                    if c0 == f32::INFINITY {
                        continue;
                    }
                    let lit = c0 + model.lit[d[start + k] as usize];
                    if lit < cost[k + 1] {
                        cost[k + 1] = lit;
                        from[k + 1] = 1;
                    }
                    let (a, b) = (ends[k] as usize, ends[k + 1] as usize);
                    let mut lo = MIN_MATCH;
                    for &(rl, rd) in &recs[a..b] {
                        let rl = (rl as usize).min(bn - k);
                        let dc = model.dist[self.codes.dist(rd as usize)];
                        for l in lo..=rl {
                            let c = c0 + dc + model.len[l];
                            if c < cost[k + l] {
                                cost[k + l] = c;
                                from[k + l] = (rd as u32) << 9 | l as u32;
                            }
                        }
                        lo = lo.max(rl + 1);
                    }
                }
                // Walk back.
                syms.clear();
                let mut k = bn;
                while k > 0 {
                    let f = from[k];
                    if f == 1 {
                        syms.push(d[start + k - 1] as Sym);
                        k -= 1;
                    } else {
                        syms.push(f);
                        k -= (f & 511) as usize;
                    }
                }
                syms.reverse();
                let bits = self.block_bits(&syms);
                if bits < best_bits {
                    best_bits = bits;
                    best_syms.clear();
                    best_syms.extend_from_slice(&syms);
                }
                model = Model::from_syms(&syms, &self.codes);
            }
            self.emit_segment(w, &best_syms, &d[start..end], end == n);
            start = end;
        }
    }

    /// Every useful match at `i`, appended to `recs` as (length, distance)
    /// with increasing lengths.
    fn find_all(&self, d: &[u8], i: usize, chain: usize, nice: usize, recs: &mut Vec<(u16, u16)>) {
        let max = (d.len() - i).min(MAX_MATCH);
        if max < MIN_MATCH {
            return;
        }
        let h = hash3(d, i);
        let mut cand = self.head[h] as usize;
        let mut best = MIN_MATCH - 1;
        let mut links = chain;
        let mut last = i;
        while cand > 0 && links > 0 {
            let c = cand - 1;
            if c >= last || i - c > WINDOW - 1 {
                break;
            }
            last = c;
            if d[c + best.min(max - 1)] == d[i + best.min(max - 1)] {
                let l = match_len(d, c, i, max);
                if l > best {
                    recs.push((l as u16, (i - c) as u16));
                    best = l;
                    if l >= nice || l == max {
                        break;
                    }
                }
            }
            cand = self.prev[c & WMASK] as usize;
            links -= 1;
        }
    }

    /// A lazy parse from the found matches (the optimal parser's start).
    fn lazy_from_recs(
        &self,
        d: &[u8],
        start: usize,
        end: usize,
        recs: &[(u16, u16)],
        ends: &[u32],
        syms: &mut Vec<Sym>,
    ) {
        let longest = |k: usize| -> (usize, usize) {
            let (a, b) = (ends[k] as usize, ends[k + 1] as usize);
            if b > a {
                let (l, dd) = recs[b - 1];
                ((l as usize).min(end - start - k), dd as usize)
            } else {
                (0, 0)
            }
        };
        let mut k = 0;
        let bn = end - start;
        while k < bn {
            let (l, dd) = longest(k);
            if l >= MIN_MATCH {
                let (l2, _) = if k + 1 < bn { longest(k + 1) } else { (0, 0) };
                if l2 > l {
                    syms.push(d[start + k] as Sym);
                    k += 1;
                    continue;
                }
                syms.push(sym_match(l, dd));
                k += l;
            } else {
                syms.push(d[start + k] as Sym);
                k += 1;
            }
        }
    }

    fn freqs(&self, syms: &[Sym]) -> ([u32; 288], [u32; 30]) {
        let mut lf = [0u32; 288];
        let mut df = [0u32; 30];
        for &s in syms {
            if s < 256 {
                lf[s as usize] += 1;
            } else {
                let len = (s & 511) as usize;
                let dist = (s >> 9) as usize;
                lf[257 + self.codes.len_code[len] as usize] += 1;
                df[self.codes.dist(dist)] += 1;
            }
        }
        lf[256] = 1;
        (lf, df)
    }

    /// The bits a dynamic block of these symbols takes (header included).
    fn block_bits(&self, syms: &[Sym]) -> u64 {
        let (lf, df) = self.freqs(syms);
        let mut ll = [0u8; 288];
        let mut dl = [0u8; 30];
        huffman_lengths(&lf, 15, &mut ll);
        huffman_lengths(&df, 15, &mut dl);
        dyn_header(&ll, &dl).bits + data_bits(&lf, &df, &ll, &dl)
    }

    /// Writes a segment's symbols as blocks: pieces of `CHUNK_SYMBOLS`, each
    /// joined to the block before it when that costs fewer bits.
    fn emit_segment(&self, w: &mut BitWriter, syms: &[Sym], raw: &[u8], last: bool) {
        // Piece boundaries: (symbol index, input offset).
        let mut bounds = vec![(0usize, 0usize)];
        let mut pos = 0usize;
        for (i, &s) in syms.iter().enumerate() {
            if i > 0 && i % CHUNK_SYMBOLS == 0 {
                bounds.push((i, pos));
            }
            pos += if s < 256 { 1 } else { (s & 511) as usize };
        }
        bounds.push((syms.len(), raw.len()));
        let pieces = bounds.len() - 1;
        let freqs = |k: usize| self.freqs(&syms[bounds[k].0..bounds[k + 1].0]);
        let mut start = 0;
        let (mut cl, mut cd) = freqs(0);
        let mut cur_bits = block_cost(&cl, &cd, bounds[1].1 - bounds[0].1);
        for k in 1..pieces {
            let (nl, nd) = freqs(k);
            let next_bits = block_cost(&nl, &nd, bounds[k + 1].1 - bounds[k].1);
            let mut ml = cl;
            let mut md = cd;
            for (a, b) in ml.iter_mut().zip(&nl) {
                *a += b;
            }
            for (a, b) in md.iter_mut().zip(&nd) {
                *a += b;
            }
            ml[256] = 1;
            let merged = block_cost(&ml, &md, bounds[k + 1].1 - bounds[start].1);
            if merged <= cur_bits + next_bits {
                (cl, cd, cur_bits) = (ml, md, merged);
            } else {
                let (a, b) = (bounds[start], bounds[k]);
                self.write_block(w, &syms[a.0..b.0], &raw[a.1..b.1], false);
                start = k;
                (cl, cd, cur_bits) = (nl, nd, next_bits);
            }
        }
        let a = bounds[start];
        self.write_block(w, &syms[a.0..], &raw[a.1..], last);
    }

    /// Writes one block as the smallest of stored, fixed and dynamic.
    fn write_block(&self, w: &mut BitWriter, syms: &[Sym], raw: &[u8], last: bool) {
        let (lf, mut df) = self.freqs(syms);
        let mut ll = [0u8; 288];
        let mut dl = [0u8; 30];
        huffman_lengths(&lf, 15, &mut ll);
        // A block without matches still needs one distance code.
        if df.iter().all(|&f| f == 0) {
            df[0] = 1;
        }
        huffman_lengths(&df, 15, &mut dl);
        let header = dyn_header(&ll, &dl);
        let dyn_bits = 3 + header.bits + data_bits(&lf, &df, &ll, &dl);
        let (fll, fdl) = fixed_lengths();
        let fixed_bits = 3 + data_bits(&lf, &df, &fll, &fdl);
        // Stored: 3 bits, align (up to 7), then 4 bytes a 65535-byte piece.
        let stored_bits =
            3 + 7 + (raw.len().div_ceil(65535).max(1) as u64) * 32 + raw.len() as u64 * 8;
        if stored_bits <= fixed_bits && stored_bits <= dyn_bits {
            write_stored(w, raw, last);
            return;
        }
        let mut lc = [0u32; 288];
        let mut dc = [0u32; 30];
        if fixed_bits <= dyn_bits {
            w.put(last as u32 | 1 << 1, 3);
            canonical(&fll, &mut lc);
            canonical(&fdl, &mut dc);
            self.write_syms(w, syms, &fll, &lc, &fdl, &dc);
        } else {
            w.put(last as u32 | 2 << 1, 3);
            w.put((header.hlit - 257) as u32, 5);
            w.put((header.hdist - 1) as u32, 5);
            w.put((header.hclen - 4) as u32, 4);
            for &k in &CL_ORDER[..header.hclen] {
                w.put(header.cl_lengths[k] as u32, 3);
            }
            for &(s, extra) in &header.rle {
                w.put(
                    header.cl_codes[s as usize],
                    header.cl_lengths[s as usize] as u32,
                );
                match s {
                    16 => w.put(extra as u32, 2),
                    17 => w.put(extra as u32, 3),
                    18 => w.put(extra as u32, 7),
                    _ => {}
                }
            }
            canonical(&ll, &mut lc);
            canonical(&dl, &mut dc);
            self.write_syms(w, syms, &ll, &lc, &dl, &dc);
        }
    }

    fn write_syms(
        &self,
        w: &mut BitWriter,
        syms: &[Sym],
        ll: &[u8],
        lc: &[u32],
        dl: &[u8],
        dc: &[u32],
    ) {
        for &s in syms {
            if s < 256 {
                w.put(lc[s as usize], ll[s as usize] as u32);
            } else {
                let len = (s & 511) as usize;
                let dist = (s >> 9) as usize;
                let c = self.codes.len_code[len] as usize;
                w.put(lc[257 + c], ll[257 + c] as u32);
                if LEN_EXTRA[c] > 0 {
                    w.put((len - LEN_BASE[c] as usize) as u32, LEN_EXTRA[c] as u32);
                }
                let k = self.codes.dist(dist);
                w.put(dc[k], dl[k] as u32);
                if DIST_EXTRA[k] > 0 {
                    w.put((dist - DIST_BASE[k] as usize) as u32, DIST_EXTRA[k] as u32);
                }
            }
        }
        w.put(lc[256], ll[256] as u32);
    }
}

/// The bits of the cheapest block for these frequencies and input length.
fn block_cost(lf: &[u32; 288], df: &[u32; 30], raw_len: usize) -> u64 {
    let mut ll = [0u8; 288];
    let mut dl = [0u8; 30];
    huffman_lengths(lf, 15, &mut ll);
    let mut df1 = *df;
    if df1.iter().all(|&f| f == 0) {
        df1[0] = 1;
    }
    huffman_lengths(&df1, 15, &mut dl);
    let dynamic = dyn_header(&ll, &dl).bits + data_bits(lf, &df1, &ll, &dl);
    let (fll, fdl) = fixed_lengths();
    let fixed = data_bits(lf, df, &fll, &fdl);
    let stored = 7 + (raw_len.div_ceil(65535).max(1) as u64) * 32 + raw_len as u64 * 8;
    3 + dynamic.min(fixed).min(stored)
}

fn data_bits(lf: &[u32; 288], df: &[u32; 30], ll: &[u8], dl: &[u8]) -> u64 {
    let mut bits = 0u64;
    for s in 0..286 {
        let extra = if s >= 257 {
            LEN_EXTRA[s - 257] as u64
        } else {
            0
        };
        bits += lf[s] as u64 * (ll[s] as u64 + extra);
    }
    for k in 0..30 {
        bits += df[k] as u64 * (dl[k] as u64 + DIST_EXTRA[k] as u64);
    }
    bits
}

fn write_stored(w: &mut BitWriter, raw: &[u8], last: bool) {
    let mut pieces = raw.chunks(65535).peekable();
    if raw.is_empty() {
        w.put(last as u32, 3);
        w.align();
        w.out.extend_from_slice(&[0, 0, 0xff, 0xff]);
        return;
    }
    while let Some(piece) = pieces.next() {
        let final_piece = last && pieces.peek().is_none();
        w.put(final_piece as u32, 3);
        w.align();
        let len = piece.len() as u16;
        w.out.extend_from_slice(&len.to_le_bytes());
        w.out.extend_from_slice(&(!len).to_le_bytes());
        w.out.extend_from_slice(piece);
    }
}

/// Symbol prices in bits for the optimal parser.
struct Model {
    lit: [f32; 256],
    /// By match length (3 to 258): its symbol plus extra bits.
    len: [f32; 259],
    /// By distance code: its symbol plus extra bits.
    dist: [f32; 30],
}

impl Model {
    fn from_syms(syms: &[Sym], codes: &Codes) -> Self {
        let mut lf = [0u32; 288];
        let mut df = [0u32; 30];
        for &s in syms {
            if s < 256 {
                lf[s as usize] += 1;
            } else {
                lf[257 + codes.len_code[(s & 511) as usize] as usize] += 1;
                df[codes.dist((s >> 9) as usize)] += 1;
            }
        }
        lf[256] = 1;
        // Entropy prices, with unseen symbols priced as rarer than any seen.
        let price = |f: &[u32]| -> Vec<f32> {
            let total: u32 = f.iter().sum::<u32>().max(1);
            let lt = log2(total as f32);
            f.iter()
                .map(|&c| {
                    if c == 0 {
                        lt + 2.0
                    } else {
                        lt - log2(c as f32)
                    }
                })
                .collect()
        };
        let lp = price(&lf);
        let dp = price(&df);
        let mut m = Model {
            lit: [0.0; 256],
            len: [0.0; 259],
            dist: [0.0; 30],
        };
        m.lit.copy_from_slice(&lp[..256]);
        for l in 3..=258 {
            let c = codes.len_code[l] as usize;
            m.len[l] = lp[257 + c] + LEN_EXTRA[c] as f32;
        }
        for k in 0..30 {
            m.dist[k] = dp[k] + DIST_EXTRA[k] as f32;
        }
        m
    }
}

/// log2 for positive values (no_std): exponent plus a polynomial.
fn log2(x: f32) -> f32 {
    let bits = x.to_bits();
    let e = ((bits >> 23) & 0xff) as i32 - 127;
    let m = f32::from_bits((bits & 0x007f_ffff) | 0x3f80_0000); // [1, 2)
    // Minimax-ish cubic for log2 on [1, 2), error about 1e-3.
    let t = m - 1.0;
    let p = t * (1.441_740_9 + t * (-0.708_103_4 + t * 0.266_362_5));
    e as f32 + p
}

/// Adler-32 of `data`, continuing from `adler` (start with 1).
pub fn adler32(adler: u32, data: &[u8]) -> u32 {
    let mut a = adler & 0xffff;
    let mut b = adler >> 16;
    for chunk in data.chunks(5552) {
        for &x in chunk {
            a += x as u32;
            b += a;
        }
        a %= 65521;
        b %= 65521;
    }
    b << 16 | a
}

/// Compresses `data` as a zlib stream at `effort` (0 to 9).
pub fn zlib_compress(data: &[u8], effort: u8) -> Vec<u8> {
    let mut out = Vec::new();
    Deflater::new().zlib(data, effort, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inflate::{inflate, zlib_decompress};

    fn rnd(seed: &mut u32) -> u32 {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 17;
        *seed ^= *seed << 5;
        *seed
    }

    fn samples() -> Vec<Vec<u8>> {
        let mut seed = 5u32;
        let mut v = vec![
            vec![],
            vec![7],
            vec![0; 100_000],
            b"abcabcabcabcabcabcabcabcabcabcabcabcabcabcabcabcabcabcabcabcabcabc".to_vec(),
        ];
        v.push((0..70_000).map(|_| rnd(&mut seed) as u8).collect());
        v.push((0..90_000).map(|_| (rnd(&mut seed) % 4) as u8).collect());
        let tile: Vec<u8> = (0..1000).map(|_| (rnd(&mut seed) % 16) as u8).collect();
        v.push(tile.iter().cycle().take(150_000).copied().collect());
        // Sprite-like rows: runs with a pattern.
        v.push(
            (0..40_000u32)
                .map(|i| ((i / 7) % 5) as u8 * ((i % 64 > 40) as u8))
                .collect(),
        );
        v
    }

    #[test]
    fn distance_and_length_codes() {
        for d in 1..=32768 {
            let c = dist_code(d);
            assert!(DIST_BASE[c] as usize <= d);
            assert!(d < DIST_BASE[c] as usize + (1 << DIST_EXTRA[c]));
        }
        for l in 3..=258 {
            let c = len_code(l);
            assert!(LEN_BASE[c] as usize <= l);
            if c < 28 {
                assert!(l < LEN_BASE[c] as usize + (1 << LEN_EXTRA[c]));
            }
        }
        let codes = Codes::new();
        for d in 1..=32768 {
            assert_eq!(codes.dist(d), dist_code(d), "{d}");
        }
    }

    #[test]
    fn package_merge_is_limited_and_complete() {
        // Fibonacci frequencies force long codes without a limit.
        let mut f = vec![1u32, 1];
        while f.len() < 40 {
            let k = f.len();
            f.push(f[k - 1] + f[k - 2]);
        }
        for limit in [7u32, 9, 15] {
            let mut l = vec![0u8; f.len()];
            huffman_lengths(&f, limit, &mut l);
            assert!(l.iter().all(|&x| x as u32 <= limit && x > 0));
            let kraft: f64 = l.iter().map(|&x| 1.0 / (1u64 << x) as f64).sum();
            assert!((kraft - 1.0).abs() < 1e-9, "{kraft}");
        }
    }

    #[test]
    fn round_trips_at_every_effort() {
        for data in samples() {
            for effort in 0..=MAX_EFFORT {
                let mut out = Vec::new();
                Deflater::new().deflate(&data, effort, &mut out);
                let back = inflate(&out, data.len() + 1).expect("inflates");
                assert!(back == data, "effort {effort}, {} bytes", data.len());
                let z = zlib_compress(&data, effort);
                assert_eq!(zlib_decompress(&z, usize::MAX).expect("zlib"), data);
            }
        }
    }

    #[test]
    fn more_effort_is_not_larger() {
        let mut seed = 11u32;
        let tile: Vec<u8> = (0..3000).map(|_| (rnd(&mut seed) % 8) as u8).collect();
        let data: Vec<u8> = tile.iter().cycle().take(60_000).copied().collect();
        let size = |e| zlib_compress(&data, e).len();
        assert!(size(9) <= size(6), "{} {}", size(9), size(6));
        assert!(size(6) <= size(1) + 16, "{} {}", size(6), size(1));
    }

    #[test]
    fn adler() {
        assert_eq!(adler32(1, b"Wikipedia"), 0x11E6_0398);
    }
}
