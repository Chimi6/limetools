//! GIF's variable-length-code LZW compressor (GIF89a, appendix F).
//!
//! TEMPORARY(sublime): a codec; Sublime will own it (see `codec`).
//!
//! The string table is a trie stored as a flat array, `child[code * 2^n +
//! symbol]`, so extending the current string is one array read: no hashing,
//! no probing (the classic `compress` and gifenc hash `(code, symbol)` into
//! a 5003-slot table). The table is 4096 x 2^n 16-bit entries, grown to
//! the widest alphabet seen (32 KB for 4-bit pixel art, 2 MB for 8-bit);
//! a reset clears only the entries that were set.
//!
//! When the table fills (4096 codes), the classic encoder emits a clear code
//! at once. This one keeps coding with the full table ("deferred clear",
//! which the GIF specification allows and every decoder handles) for as long
//! as the codes it produces are as short as they were while the table was
//! being built, and clears when they get longer: a frame whose content
//! repeats compresses better without throwing a good table away.

#[cfg(any(test, feature = "testkit"))]
use alloc::vec;
use alloc::vec::Vec;

/// A reusable LZW encoder (its table is kept between frames).
pub struct LzwEncoder {
    child: Vec<u16>,
    used: Vec<u32>,
    bytes: Vec<u8>,
    /// Keep coding with a full table while it does well (on by default).
    pub defer_clear: bool,
}

impl Default for LzwEncoder {
    fn default() -> Self {
        Self::new()
    }
}

struct Bits<'a> {
    out: &'a mut Vec<u8>,
    acc: u64,
    n: u32,
    total: u64,
}

impl Bits<'_> {
    #[inline(always)]
    fn put(&mut self, code: u32, size: u32) {
        self.acc |= (code as u64) << self.n;
        self.n += size;
        self.total += size as u64;
        while self.n >= 8 {
            self.out.push(self.acc as u8);
            self.acc >>= 8;
            self.n -= 8;
        }
    }

    fn flush(&mut self) {
        if self.n > 0 {
            self.out.push(self.acc as u8);
            self.acc = 0;
            self.n = 0;
        }
    }
}

const MAX_CODES: u32 = 4096;
/// Pixels per window when judging a full table.
const WINDOW: u64 = 4096;

impl LzwEncoder {
    pub fn new() -> Self {
        LzwEncoder {
            child: Vec::new(),
            used: Vec::with_capacity(4096),
            bytes: Vec::new(),
            defer_clear: true,
        }
    }

    /// Compresses `data` (every value below `2^min_code_size`) and appends
    /// the image data as GIF stores it: the minimum code size byte, the
    /// codes in sub-blocks of at most 255 bytes, and the empty block.
    pub fn encode(&mut self, data: &[u8], min_code_size: u8, out: &mut Vec<u8>) {
        let mcs = min_code_size.clamp(2, 8) as u32;
        let alpha = 1usize << mcs;
        let clear = alpha as u32;
        let eoi = clear + 1;
        self.reset();
        // The table grows to the alphabet: 4096 codes x 2^n symbols (32 KB
        // for a 4-bit sprite, 2 MB only for 8-bit pictures).
        if self.child.len() < 4096 * alpha {
            self.child.resize(4096 * alpha, 0);
        }
        let mut bytes = core::mem::take(&mut self.bytes);
        bytes.clear();
        {
            let mut w = Bits {
                out: &mut bytes,
                acc: 0,
                n: 0,
                total: 0,
            };
            let mut size = mcs + 1;
            let mut next = clear + 2;
            w.put(clear, size);
            if let Some((&first, rest)) = data.split_first() {
                let mut prefix = first as u32;
                // Deferred-clear bookkeeping: bits per pixel of the window
                // before the table filled, and of each window since.
                let mut frozen = false;
                let mut baseline = f64::INFINITY;
                let mut window_start_bits = 0u64;
                let mut window_pixels = 0u64;
                for &s in rest {
                    window_pixels += 1;
                    let slot = prefix as usize * alpha + s as usize;
                    let c = self.child[slot];
                    if c != 0 {
                        prefix = c as u32;
                        continue;
                    }
                    w.put(prefix, size);
                    if next >= 1 << size && size < 12 {
                        size += 1;
                    }
                    if next < MAX_CODES {
                        self.child[slot] = next as u16;
                        self.used.push(slot as u32);
                        next += 1;
                    } else if !self.defer_clear {
                        w.put(clear, size);
                        self.reset();
                        size = mcs + 1;
                        next = clear + 2;
                    } else if !frozen {
                        frozen = true;
                        window_start_bits = w.total;
                        window_pixels = 0;
                    }
                    if window_pixels >= WINDOW {
                        let ratio = (w.total - window_start_bits) as f64 / window_pixels as f64;
                        if frozen && ratio > baseline * 1.06 {
                            w.put(clear, size);
                            self.reset();
                            size = mcs + 1;
                            next = clear + 2;
                            frozen = false;
                            baseline = f64::INFINITY;
                        } else if !frozen || ratio < baseline {
                            baseline = ratio;
                        }
                        window_start_bits = w.total;
                        window_pixels = 0;
                    }
                    prefix = s as u32;
                }
                w.put(prefix, size);
                if next >= 1 << size && size < 12 {
                    size += 1;
                }
            }
            w.put(eoi, size);
            w.flush();
        }
        write_blocks(mcs as u8, &bytes, out);
        self.bytes = bytes;
    }

    fn reset(&mut self) {
        for &slot in &self.used {
            self.child[slot as usize] = 0;
        }
        self.used.clear();
    }
}

/// What each pixel may be written as, for `LossyLzw`.
pub struct Choices<'a> {
    /// Per pixel, a row of `costs` and `candidates`.
    pub ids: &'a [u16],
    /// `costs[id * 256 + symbol]`: how far the symbol's colour is from the
    /// one wanted, or `NEVER`.
    pub costs: &'a [u32],
    /// Per id, the symbols that may stand for it, nearest first. Never empty.
    pub candidates: &'a [Vec<u8>],
}

/// In `Choices::costs`: this symbol may not stand for this pixel.
pub const NEVER: u32 = u32::MAX;

const NONE: u16 = u16::MAX;
/// Strings looked at for one match before the best so far is taken: the
/// flat areas of a full table hold thousands of near matches.
const SEARCH: u32 = 1500;

/// A lossy LZW encoder: instead of the longest string of exactly these
/// pixels, it writes the longest string in the table whose every pixel is a
/// colour that may stand for the one wanted (`Choices`). Longer strings are
/// fewer codes. The error of each pixel is bounded by the caller, and is not
/// carried to the next. Any decoder reads the result: only the choice of
/// strings differs.
///
/// The table is a trie as linked lists of children (near matches need every
/// child of a node, not one). An entry added after a code is that code's
/// string plus the first symbol of the *next* string, which is only known
/// once that is chosen, so the entry goes in guessing it repeats (the
/// "KwKwK" case that makes runs cheap) and is corrected after.
#[derive(Default)]
pub struct LossyLzw {
    first: Vec<u16>,
    sibling: Vec<u16>,
    symbol: Vec<u8>,
    parent: Vec<u16>,
    /// The first symbol of a node's string.
    head: Vec<u8>,
    bytes: Vec<u8>,
    stack: Vec<(u16, u32, u32)>,
}

impl LossyLzw {
    fn clear(&mut self, alpha: usize) {
        self.first.clear();
        self.first.resize(4096, NONE);
        for v in [&mut self.sibling, &mut self.parent] {
            v.resize(4096, NONE);
        }
        for v in [&mut self.symbol, &mut self.head] {
            v.resize(4096, 0);
        }
        for i in 0..alpha {
            self.symbol[i] = i as u8;
            self.head[i] = i as u8;
            self.parent[i] = NONE;
        }
    }

    /// The longest string matching from `at` (the cheapest of those as
    /// long): its node, length and cost.
    fn longest(&mut self, c: &Choices, at: usize) -> (u16, u32) {
        let id = c.ids[at] as usize;
        let mut best = (c.candidates[id][0] as u16, 0u32, NEVER);
        let mut seen = 0;
        self.stack.clear();
        // Last pushed is looked at first: the nearest colour's strings.
        for &s in c.candidates[id].iter().rev() {
            self.stack
                .push((s as u16, 1, c.costs[id * 256 + s as usize]));
        }
        while let Some((node, len, cost)) = self.stack.pop() {
            if len > best.1 || (len == best.1 && cost < best.2) {
                best = (node, len, cost);
            }
            seen += 1;
            if seen >= SEARCH {
                break;
            }
            let Some(&id) = c.ids.get(at + len as usize) else {
                continue;
            };
            let row = &c.costs[id as usize * 256..id as usize * 256 + 256];
            let mut child = self.first[node as usize];
            while child != NONE {
                let d = row[self.symbol[child as usize] as usize];
                if d != NEVER {
                    self.stack.push((child, len + 1, cost.saturating_add(d)));
                }
                child = self.sibling[child as usize];
            }
        }
        (best.0, best.1)
    }

    /// Compresses, appending image data to `out` as `LzwEncoder::encode`
    /// does, and leaves the symbols chosen in `chosen`.
    pub fn encode(
        &mut self,
        c: &Choices,
        min_code_size: u8,
        out: &mut Vec<u8>,
        chosen: &mut Vec<u8>,
    ) {
        let mcs = min_code_size.clamp(2, 8) as u32;
        let alpha = 1usize << mcs;
        let clear = alpha as u32;
        let n = c.ids.len();
        chosen.clear();
        chosen.resize(n, 0);
        self.clear(alpha);
        let mut bytes = core::mem::take(&mut self.bytes);
        bytes.clear();
        let mut w = Bits {
            out: &mut bytes,
            acc: 0,
            n: 0,
            total: 0,
        };
        let mut size = mcs + 1;
        let mut next = clear + 2;
        w.put(clear, size);
        // As in `LzwEncoder`: a full table is kept while it does well.
        let (mut baseline, mut start_bits, mut pixels) = (f64::INFINITY, w.total, 0u64);
        let mut frozen = false;
        let mut guess = NONE;
        let mut at = 0;
        while at < n {
            let (node, len) = self.longest(c, at);
            let mut k = node;
            for i in (at..at + len as usize).rev() {
                chosen[i] = self.symbol[k as usize];
                k = self.parent[k as usize];
            }
            if guess != NONE {
                self.symbol[guess as usize] = self.head[node as usize];
            }
            guess = NONE;
            at += len as usize;
            pixels += len as u64;
            w.put(node as u32, size);
            if next >= 1 << size && size < 12 {
                size += 1;
            }
            if next < MAX_CODES {
                let e = next as usize;
                self.symbol[e] = self.head[node as usize];
                self.head[e] = self.head[node as usize];
                self.parent[e] = node;
                self.sibling[e] = self.first[node as usize];
                self.first[node as usize] = e as u16;
                self.first[e] = NONE;
                guess = e as u16;
                next += 1;
            } else if !frozen {
                frozen = true;
                start_bits = w.total;
                pixels = 0;
            }
            if pixels >= WINDOW {
                let ratio = (w.total - start_bits) as f64 / pixels as f64;
                if frozen && ratio > baseline * 1.06 {
                    w.put(clear, size);
                    self.clear(alpha);
                    size = mcs + 1;
                    next = clear + 2;
                    guess = NONE;
                    frozen = false;
                    baseline = f64::INFINITY;
                } else if !frozen || ratio < baseline {
                    baseline = ratio;
                }
                start_bits = w.total;
                pixels = 0;
            }
        }
        w.put(clear + 1, size);
        w.flush();
        write_blocks(mcs as u8, &bytes, out);
        self.bytes = bytes;
    }
}

/// The minimum code size, then the codes in sub-blocks and the empty block.
fn write_blocks(mcs: u8, bytes: &[u8], out: &mut Vec<u8>) {
    out.push(mcs);
    for chunk in bytes.chunks(255) {
        out.push(chunk.len() as u8);
        out.extend_from_slice(chunk);
    }
    out.push(0);
}

/// Decodes GIF image data (minimum code size byte, sub-blocks, terminator)
/// into at most `limit` values. Returns the values and the bytes read. For
/// tests and the test kit; the shipped module never decodes.
#[cfg(any(test, feature = "testkit"))]
pub fn decode(data: &[u8], limit: usize) -> Option<(Vec<u8>, usize)> {
    let mcs = *data.first()? as u32;
    if !(1..=11).contains(&mcs) {
        return None;
    }
    let mut pos = 1;
    let mut stream = Vec::new();
    loop {
        let len = *data.get(pos)? as usize;
        pos += 1;
        if len == 0 {
            break;
        }
        stream.extend_from_slice(data.get(pos..pos + len)?);
        pos += len;
    }
    let clear = 1u32 << mcs;
    let eoi = clear + 1;
    let mut prefix = vec![0u16; 4096];
    let mut suffix = vec![0u8; 4096];
    let mut length = vec![0u16; 4096];
    for i in 0..clear as usize {
        suffix[i] = i as u8;
        length[i] = 1;
    }
    let mut out = Vec::with_capacity(limit);
    let mut size = mcs + 1;
    let mut next = clear + 2;
    let mut old: Option<u32> = None;
    let (mut acc, mut n, mut i) = (0u64, 0u32, 0usize);
    let mut buf = Vec::new();
    loop {
        while n < size {
            if i >= stream.len() {
                return Some((out, pos));
            }
            acc |= (stream[i] as u64) << n;
            i += 1;
            n += 8;
        }
        let code = (acc & ((1 << size) - 1)) as u32;
        acc >>= size;
        n -= size;
        if code == clear {
            size = mcs + 1;
            next = clear + 2;
            old = None;
            continue;
        }
        if code == eoi {
            return Some((out, pos));
        }
        fn emit(c: u32, buf: &mut Vec<u8>, prefix: &[u16], suffix: &[u8], length: &[u16]) {
            buf.clear();
            let mut c = c;
            loop {
                buf.push(suffix[c as usize]);
                if length[c as usize] <= 1 {
                    break;
                }
                c = prefix[c as usize] as u32;
            }
            buf.reverse();
        }
        match old {
            None => {
                if code >= clear {
                    return None;
                }
                emit(code, &mut buf, &prefix, &suffix, &length);
            }
            Some(o) => {
                if code < next {
                    emit(code, &mut buf, &prefix, &suffix, &length);
                    let first = buf[0];
                    if next < 4096 {
                        prefix[next as usize] = o as u16;
                        suffix[next as usize] = first;
                        length[next as usize] = length[o as usize] + 1;
                        next += 1;
                    }
                } else if code == next && next < 4096 {
                    emit(o, &mut buf, &prefix, &suffix, &length);
                    let first = buf[0];
                    buf.push(first);
                    prefix[next as usize] = o as u16;
                    suffix[next as usize] = first;
                    length[next as usize] = length[o as usize] + 1;
                    next += 1;
                } else {
                    return None;
                }
                if next == 1 << size && size < 12 {
                    size += 1;
                }
            }
        }
        old = Some(code);
        out.extend_from_slice(&buf);
        if out.len() > limit {
            out.truncate(limit);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round_trip(data: &[u8], mcs: u8, defer: bool) -> usize {
        let mut e = LzwEncoder::new();
        e.defer_clear = defer;
        let mut out = Vec::new();
        e.encode(data, mcs, &mut out);
        let (back, used) = decode(&out, data.len()).expect("decodes");
        assert_eq!(used, out.len());
        assert_eq!(back.len(), data.len());
        assert!(
            back == data,
            "round trip differs (mcs {mcs}, defer {defer})"
        );
        out.len()
    }

    #[test]
    fn round_trips() {
        let mut seed = 7u32;
        let mut rnd = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        for defer in [false, true] {
            round_trip(&[], 2, defer);
            round_trip(&[0], 2, defer);
            round_trip(&[1, 1, 1, 1, 1, 1, 1, 1, 1, 1], 2, defer);
            for mcs in 2..=8u8 {
                let max = 1u32 << mcs;
                // Noise (fills the table quickly), runs, and repeats.
                let noise: Vec<u8> = (0..100_000).map(|_| (rnd() % max) as u8).collect();
                round_trip(&noise, mcs, defer);
                let runs: Vec<u8> = (0..100_000u32).map(|i| ((i / 37) % max) as u8).collect();
                round_trip(&runs, mcs, defer);
                let mut rep = Vec::new();
                let tile: Vec<u8> = (0..900).map(|_| (rnd() % max) as u8).collect();
                for _ in 0..200 {
                    rep.extend_from_slice(&tile);
                }
                round_trip(&rep, mcs, defer);
            }
        }
    }

    #[test]
    fn deferred_clear_is_not_worse_on_repeating_content() {
        let mut seed = 99u32;
        let mut rnd = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        let tile: Vec<u8> = (0..3000).map(|_| (rnd() % 16) as u8).collect();
        let mut rep = Vec::new();
        for _ in 0..100 {
            rep.extend_from_slice(&tile);
        }
        let classic = round_trip(&rep, 4, false);
        let deferred = round_trip(&rep, 4, true);
        assert!(deferred <= classic, "{deferred} vs {classic}");
    }

    /// With only the exact symbol allowed the lossy coder is a plain one;
    /// with neighbours allowed it stays within them and is smaller. Both
    /// must decode to exactly what it says it wrote, through table resets.
    #[test]
    fn lossy_writes_what_it_says() {
        let mut seed = 99u32;
        let mut rnd = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        for mcs in [2u8, 5, 8] {
            let max = 1usize << mcs;
            let mut ids: Vec<u16> = vec![1; 5000];
            ids.extend((0..60_000).map(|i| (((i / 90) + (rnd() % 4) as usize) % max) as u16));
            ids.extend((0..20_000).map(|_| (rnd() as usize % max) as u16));
            let mut sizes = Vec::new();
            for near in [0usize, 2] {
                let mut costs = vec![NEVER; max * 256];
                let mut candidates = Vec::new();
                for id in 0..max {
                    let mut row: Vec<u8> = (0..max)
                        .filter(|s| s.abs_diff(id) <= near)
                        .map(|s| s as u8)
                        .collect();
                    row.sort_by_key(|&s| (s as usize).abs_diff(id));
                    for &s in &row {
                        costs[id * 256 + s as usize] = (s as usize).abs_diff(id) as u32;
                    }
                    candidates.push(row);
                }
                let c = Choices {
                    ids: &ids,
                    costs: &costs,
                    candidates: &candidates,
                };
                let (mut out, mut chosen) = (Vec::new(), Vec::new());
                LossyLzw::default().encode(&c, mcs, &mut out, &mut chosen);
                let (back, used) = decode(&out, ids.len() + 1).expect("decodes");
                assert_eq!(used, out.len());
                assert!(back == chosen, "mcs {mcs}, near {near}");
                assert!(
                    chosen
                        .iter()
                        .zip(&ids)
                        .all(|(&s, &id)| (s as usize).abs_diff(id as usize) <= near)
                );
                sizes.push(out.len());
            }
            assert!(sizes[1] * 10 < sizes[0] * 9, "mcs {mcs}: {sizes:?}");
        }
    }
}
