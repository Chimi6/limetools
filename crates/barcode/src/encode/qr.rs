//! QR code encoding, after ISO/IEC 18004:2015.
//!
//! 1. Segmentation. Text is split into numeric, alphanumeric, byte and
//!    (when the host can map characters to Shift JIS) Kanji segments by an
//!    exact shortest-path search over seven states: the mode, plus where a
//!    numeric segment stands in its group of three digits and an
//!    alphanumeric one in its pair. Each step costs whole bits (a numeric
//!    group is 4 + 3 + 3 bits, an alphanumeric pair 6 + 5), so the result
//!    is the fewest bits any segmentation can take, not an estimate in
//!    fractions of a bit. The search runs once per range of versions that
//!    share character count lengths (1-9, 10-26, 27-40), smallest first,
//!    and stops at the first range with a version that holds the data.
//! 2. Codewords: terminator, padding, Reed-Solomon check codewords per
//!    block from a generator kept in log form, interleaving.
//! 3. The matrix: function patterns, every module labelled with its
//!    [`Kind`], the data placed in the standard's zigzag, then each of the
//!    eight masks scored by the standard's four penalties (runs, 2x2
//!    blocks, finder-like patterns against four light modules, the dark
//!    share; outside the symbol counts as light) and the lowest kept,
//!    unless the caller fixed the mask.

use super::EncodeError;
use crate::qr::data::ALNUM;
use crate::qr::gf::{EXP, LOG};
use crate::qr::symbol::{self, Ec};
use alloc::vec;
use alloc::vec::Vec;

/// What a module of the symbol is, for renderers that draw parts of the
/// symbol differently (rounded finders, a logo over the data only).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Kind {
    /// Data and error correction codewords (and remainder bits).
    Data = 0,
    /// The three 7x7 finder patterns.
    Finder = 1,
    /// The light band around each finder pattern.
    Separator = 2,
    /// The two timing patterns (row and column 6).
    Timing = 3,
    /// The 5x5 alignment patterns.
    Alignment = 4,
    /// Format information (both copies).
    Format = 5,
    /// Version information (versions 7 and up, both copies).
    Version = 6,
    /// The single dark module beside the bottom-left finder.
    DarkModule = 7,
}

impl Kind {
    fn from_bits(b: u8) -> Kind {
        match b & 7 {
            0 => Kind::Data,
            1 => Kind::Finder,
            2 => Kind::Separator,
            3 => Kind::Timing,
            4 => Kind::Alignment,
            5 => Kind::Format,
            6 => Kind::Version,
            _ => Kind::DarkModule,
        }
    }
}

/// An encoded QR symbol.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QrCode {
    /// 1 to 40.
    pub version: u8,
    pub ec: Ec,
    /// The data mask, 0 to 7.
    pub mask: u8,
    /// Modules per side, `17 + 4 * version`.
    pub size: usize,
    /// `size * size` modules, row by row from the top: bit 0 is set for a
    /// dark module, bits 1 to 3 hold its [`Kind`].
    pub modules: Vec<u8>,
    /// Bits of data (segments, before terminator and padding).
    pub data_bits: usize,
    /// Bits of data the symbol can hold at its version and level.
    pub capacity_bits: usize,
}

impl QrCode {
    pub fn is_dark(&self, row: usize, col: usize) -> bool {
        self.modules[row * self.size + col] & 1 == 1
    }

    pub fn kind(&self, row: usize, col: usize) -> Kind {
        Kind::from_bits(self.modules[row * self.size + col] >> 1)
    }
}

/// How to encode.
#[derive(Clone, Copy)]
pub struct QrOptions<'a> {
    /// The error correction level (the least, with `boost_ec`).
    pub ec: Ec,
    /// The smallest and largest version to use, 1 to 40; equal values fix
    /// the version.
    pub min_version: u8,
    pub max_version: u8,
    /// A fixed data mask (0 to 7), or `None` for the one of least penalty.
    pub mask: Option<u8>,
    /// Raise the level as far as the chosen version still holds the data
    /// (more error correction at no cost in size).
    pub boost_ec: bool,
    /// An ECI designator to put first (26 is UTF-8), or `None`. Text is
    /// written as UTF-8 either way; most readers assume UTF-8 without an
    /// ECI, and a few old ones mishandle one.
    pub eci: Option<u32>,
    /// Maps a character to its Shift JIS value for Kanji mode (13 bits a
    /// character instead of 24 for UTF-8), or `None` to write no Kanji
    /// segments. Values outside Kanji mode's ranges are ignored. Not
    /// used with an `eci`: readers disagree on whether an ECI applies to
    /// Kanji segments (zxing-cpp decodes them in the ECI's character set,
    /// this crate's decoder as Shift JIS), so text with an ECI has no Kanji
    /// segments.
    pub kanji: Option<&'a dyn Fn(char) -> Option<u16>>,
}

impl Default for QrOptions<'_> {
    fn default() -> Self {
        QrOptions {
            ec: Ec::M,
            min_version: 1,
            max_version: 40,
            mask: None,
            boost_ec: false,
            eci: None,
            kanji: None,
        }
    }
}

/// One segment of a data stream given explicitly.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Segment<'a> {
    /// ASCII digits.
    Numeric(&'a [u8]),
    /// Characters of `0-9A-Z $%*+-./:`.
    Alnum(&'a [u8]),
    Bytes(&'a [u8]),
    /// Shift JIS values (0x8140-0x9ffc, 0xe040-0xebbf).
    Kanji(&'a [u16]),
    Eci(u32),
    /// FNC1 in the first position (GS1).
    Fnc1First,
    /// FNC1 in the second position, with its application indicator.
    Fnc1Second(u8),
    /// Structured append: this symbol's index (0-15), the count of
    /// symbols (1-16), and the parity of the whole message.
    StructuredAppend {
        index: u8,
        total: u8,
        parity: u8,
    },
}

/// Encodes `text`, choosing the segments.
pub fn encode_qr(text: &str, options: &QrOptions) -> Result<QrCode, EncodeError> {
    encode_qr_utf8(text.as_bytes(), options)
}

/// Encodes UTF-8 text given as bytes, choosing the segments; text that is
/// not UTF-8 is [`EncodeError::Invalid`]. (The same as [`encode_qr`],
/// with the check made in the one pass over the characters.)
pub fn encode_qr_utf8(bytes: &[u8], options: &QrOptions) -> Result<QrCode, EncodeError> {
    let mut units = Vec::with_capacity(bytes.len().min(MAX_UNITS));
    let mut at = 0;
    while at < bytes.len() {
        if units.len() >= MAX_UNITS {
            return Err(EncodeError::TooLong);
        }
        let b = bytes[at];
        let len = match b {
            0..=0x7f => 1,
            0xc2..=0xdf => 2,
            0xe0..=0xef => 3,
            0xf0..=0xf4 => 4,
            _ => return Err(EncodeError::Invalid),
        };
        let tail = bytes.get(at + 1..at + len).ok_or(EncodeError::Invalid)?;
        let mut cp = if len == 1 {
            b as u32
        } else {
            b as u32 & (0x7f >> len)
        };
        for &c in tail {
            if c & 0xc0 != 0x80 {
                return Err(EncodeError::Invalid);
            }
            cp = cp << 6 | (c & 0x3f) as u32;
        }
        // Overlong forms, surrogates and values past U+10FFFF.
        let least = [0, 0, 0x80, 0x800, 0x10000][len];
        let ch = char::from_u32(cp)
            .filter(|_| cp >= least)
            .ok_or(EncodeError::Invalid)?;
        let sjis = match options.kanji {
            Some(f) if len > 1 && options.eci.is_none() => {
                f(ch).filter(|&v| kanji_value(v).is_some()).unwrap_or(0)
            }
            _ => 0,
        };
        units.push(Unit::new(at, len, ch, sjis));
        at += len;
    }
    encode_units(bytes, &units, options)
}

/// Encodes binary data, choosing the segments (digit and alphanumeric
/// runs still go in their own modes; everything else is byte mode).
pub fn encode_qr_bytes(bytes: &[u8], options: &QrOptions) -> Result<QrCode, EncodeError> {
    if bytes.len() > MAX_UNITS {
        return Err(EncodeError::TooLong);
    }
    let units: Vec<Unit> = bytes
        .iter()
        .enumerate()
        .map(|(at, &b)| Unit::new(at, 1, if b < 128 { b as char } else { '\u{80}' }, 0))
        .collect();
    encode_units(bytes, &units, options)
}

/// Encodes the segments as given.
pub fn encode_qr_segments(
    segments: &[Segment],
    options: &QrOptions,
) -> Result<QrCode, EncodeError> {
    for s in segments {
        let ok = match *s {
            Segment::Numeric(d) => d.iter().all(u8::is_ascii_digit),
            Segment::Alnum(t) => t.iter().all(|&c| alnum_index(c).is_some()),
            Segment::Bytes(_) => true,
            Segment::Kanji(k) => k.iter().all(|&v| kanji_value(v).is_some()),
            Segment::Eci(v) => v < 1_000_000,
            Segment::Fnc1First | Segment::Fnc1Second(_) => true,
            Segment::StructuredAppend { index, total, .. } => {
                (1..=16).contains(&total) && index < total
            }
        };
        if !ok {
            return Err(EncodeError::Invalid);
        }
    }
    let mut cache = [None; 3];
    let pick = choose(options, |class| {
        *cache[class].get_or_insert_with(|| {
            segments
                .iter()
                .map(|s| segment_bits(s, class))
                .try_fold(0usize, |a, b| Some(a + b?))
        })
    })?;
    let mut bits = Bits::with_capacity(pick.capacity_bits / 8 + 1);
    for s in segments {
        write_segment(&mut bits, s, pick.version);
    }
    Ok(finish(bits, &pick, options.mask))
}

// ---------------------------------------------------------------------------
// Segmentation

/// Kanji mode's 13-bit value for a Shift JIS character, if it has one.
fn kanji_value(c: u16) -> Option<u32> {
    let v = match c {
        0x8140..=0x9ffc => c - 0x8140,
        0xe040..=0xebbf => c - 0xc140,
        _ => return None,
    } as u32;
    let lo = c & 0xff;
    ((0x40..=0xfc).contains(&lo) && lo != 0x7f).then_some((v >> 8) * 0xc0 + (v & 0xff))
}

/// Each ASCII character's alphanumeric value, 255 for none.
const ALNUM_INDEX: [u8; 128] = {
    let mut t = [255u8; 128];
    let mut i = 0;
    while i < ALNUM.len() {
        t[ALNUM[i] as usize] = i as u8;
        i += 1;
    }
    t
};

fn alnum_index(c: u8) -> Option<u32> {
    match ALNUM_INDEX.get(c as usize) {
        Some(&v) if v != 255 => Some(v as u32),
        _ => None,
    }
}

/// No symbol holds more characters than version 40-L's 7,089 digits.
const MAX_UNITS: usize = 7089;

/// One character of the input.
#[derive(Clone, Copy)]
struct Unit {
    /// Where its bytes are.
    at: u32,
    len: u8,
    /// Bit 0: a digit; bit 1: alphanumeric.
    class: u8,
    /// Its Shift JIS value, 0 for none.
    sjis: u16,
}

impl Unit {
    fn new(at: usize, len: usize, ch: char, sjis: u16) -> Unit {
        let class = if ch.is_ascii_digit() {
            3
        } else if ch.is_ascii() && alnum_index(ch as u8).is_some() {
            2
        } else {
            0
        };
        Unit {
            at: at as u32,
            len: len as u8,
            class,
            sjis,
        }
    }
}

/// Character count bits: mode (numeric, alphanumeric, byte, Kanji) by
/// version range.
const COUNT_BITS: [[u8; 3]; 4] = [[10, 12, 14], [9, 11, 13], [8, 16, 16], [8, 10, 12]];

fn class_of(version: u8) -> usize {
    match version {
        0..=9 => 0,
        10..=26 => 1,
        _ => 2,
    }
}

fn eci_bits(v: u32) -> usize {
    4 + match v {
        0..=127 => 8,
        128..=16383 => 16,
        _ => 24,
    }
}

// The search's states: numeric with 0, 1 or 2 digits into a group of
// three, alphanumeric with 0 or 1 characters into a pair, byte, Kanji.
const N0: usize = 0;
const N1: usize = 1;
const N2: usize = 2;
const A0: usize = 3;
const A1: usize = 4;
const BY: usize = 5;
const KJ: usize = 6;
const STATES: usize = 7;
/// The mode of each state (0 numeric, 1 alphanumeric, 2 byte, 3 Kanji).
const MODE_OF: [u8; STATES] = [0, 0, 0, 1, 1, 2, 3];
/// In a back pointer: this character starts a new segment.
const NEW: u8 = 0x80;
const INF: u32 = u32::MAX / 4;

/// The fewest bits for `units` with the count lengths of `class` and the
/// state they end in, and, in `back`, how to get them.
fn search(units: &[Unit], class: usize, back: &mut Vec<[u8; STATES]>) -> (usize, usize) {
    back.clear();
    back.resize(units.len(), [0; STATES]);
    let head = |m: usize| 4 + COUNT_BITS[m][class] as u32;
    let mut cost = [INF; STATES];
    for (i, u) in units.iter().enumerate() {
        // The cheapest way to have written everything before this
        // character, which a new segment of any mode may follow.
        let (mut best, mut from) = (if i == 0 { 0 } else { INF }, 0u8);
        if i > 0 {
            for (s, &c) in cost.iter().enumerate() {
                if c < best {
                    best = c;
                    from = s as u8;
                }
            }
        }
        let mut next = [INF; STATES];
        let b = &mut back[i];
        let mut set = |s: usize, cont: u32, cont_from: usize, fresh: u32| {
            if cont <= fresh {
                next[s] = cont;
                b[s] = cont_from as u8;
            } else {
                next[s] = fresh;
                b[s] = NEW | from;
            }
        };
        if u.class & 1 != 0 {
            set(N1, cost[N0] + 4, N0, best + head(0) + 4);
            set(N2, cost[N1] + 3, N1, INF);
            set(N0, cost[N2] + 3, N2, INF);
        }
        if u.class & 2 != 0 {
            set(A1, cost[A0] + 6, A0, best + head(1) + 6);
            set(A0, cost[A1] + 5, A1, INF);
        }
        let w = 8 * u.len as u32;
        set(BY, cost[BY] + w, BY, best + head(2) + w);
        if u.sjis != 0 {
            set(KJ, cost[KJ] + 13, KJ, best + head(3) + 13);
        }
        cost = next;
    }
    let end = (0..STATES).min_by_key(|&s| cost[s]).unwrap_or(BY);
    (
        if units.is_empty() {
            0
        } else {
            cost[end] as usize
        },
        end,
    )
}

/// The modes chosen, one per unit, with [`NEW`] where a segment starts.
fn trace(back: &[[u8; STATES]], end_state: usize, out: &mut Vec<u8>) {
    out.clear();
    out.resize(back.len(), 0);
    let mut s = end_state;
    for i in (0..back.len()).rev() {
        let b = back[i][s];
        out[i] = MODE_OF[s] | (b & NEW);
        s = (b & 7) as usize;
    }
}

/// The version, level and capacity chosen.
struct Pick {
    version: u8,
    ec: Ec,
    data_bits: usize,
    capacity_bits: usize,
}

fn capacity(version: u8, ec: Ec) -> usize {
    symbol::layout(version as usize, ec).data_codewords() * 8
}

/// The most bytes one byte-mode segment holds in a version and level.
pub fn capacity_bytes(version: u8, ec: Ec) -> usize {
    let v = version.clamp(1, 40);
    (capacity(v, ec) - 4 - COUNT_BITS[2][class_of(v)] as usize) / 8
}

/// The smallest allowed version whose capacity holds `bits(class)`.
fn choose(
    options: &QrOptions,
    mut bits: impl FnMut(usize) -> Option<usize>,
) -> Result<Pick, EncodeError> {
    let (lo, hi) = (options.min_version.max(1), options.max_version.min(40));
    if lo > hi || options.mask.is_some_and(|m| m > 7) {
        return Err(EncodeError::Invalid);
    }
    let eci = options.eci.map_or(0, eci_bits);
    for version in lo..=hi {
        let Some(need) = bits(class_of(version)) else {
            continue;
        };
        let need = need + eci;
        if need <= capacity(version, options.ec) {
            let mut ec = options.ec;
            if options.boost_ec {
                for better in [Ec::M, Ec::Q, Ec::H] {
                    if better as u8 > ec as u8 && need <= capacity(version, better) {
                        ec = better;
                    }
                }
            }
            return Ok(Pick {
                version,
                ec,
                data_bits: need,
                capacity_bits: capacity(version, ec),
            });
        }
    }
    Err(EncodeError::TooLong)
}

fn encode_units(bytes: &[u8], units: &[Unit], options: &QrOptions) -> Result<QrCode, EncodeError> {
    let mut back = Vec::new();
    // (class searched, its bits, its end state): the search runs once per
    // version range, and `back` holds the last range searched, which is
    // the chosen version's.
    let mut searched = (usize::MAX, 0, 0);
    let pick = choose(options, |class| {
        if searched.0 != class {
            let (bits, end) = search(units, class, &mut back);
            searched = (class, bits, end);
        }
        Some(searched.1)
    })?;
    let mut modes = Vec::new();
    trace(&back, searched.2, &mut modes);

    let mut bits = Bits::with_capacity(pick.capacity_bits / 8 + 1);
    if let Some(v) = options.eci {
        write_segment(&mut bits, &Segment::Eci(v), pick.version);
    }
    let mut i = 0;
    let mut kanji = Vec::new();
    while i < units.len() {
        let mode = modes[i] & 3;
        let mut j = i + 1;
        while j < units.len() && modes[j] & NEW == 0 {
            j += 1;
        }
        let (first, last) = (&units[i], &units[j - 1]);
        let span = &bytes[first.at as usize..last.at as usize + last.len as usize];
        let seg = match mode {
            0 => Segment::Numeric(span),
            1 => Segment::Alnum(span),
            2 => Segment::Bytes(span),
            _ => {
                kanji.clear();
                kanji.extend(units[i..j].iter().map(|u| u.sjis));
                Segment::Kanji(&kanji)
            }
        };
        write_segment(&mut bits, &seg, pick.version);
        i = j;
    }
    debug_assert_eq!(bits.len, pick.data_bits);
    Ok(finish(bits, &pick, options.mask))
}

/// Bits of one segment in a version range, or `None` when its count does
/// not fit the range's count field.
fn segment_bits(s: &Segment, class: usize) -> Option<usize> {
    let count = |m: usize, n: usize| -> Option<usize> {
        let cb = COUNT_BITS[m][class] as usize;
        (n < 1 << cb).then_some(4 + cb)
    };
    Some(match *s {
        Segment::Numeric(d) => count(0, d.len())? + d.len() / 3 * 10 + [0, 4, 7][d.len() % 3],
        Segment::Alnum(t) => count(1, t.len())? + t.len() / 2 * 11 + t.len() % 2 * 6,
        Segment::Bytes(b) => count(2, b.len())? + b.len() * 8,
        Segment::Kanji(k) => count(3, k.len())? + k.len() * 13,
        Segment::Eci(v) => eci_bits(v),
        Segment::Fnc1First => 4,
        Segment::Fnc1Second(_) => 12,
        Segment::StructuredAppend { .. } => 20,
    })
}

// ---------------------------------------------------------------------------
// The bit stream

struct Bits {
    buf: Vec<u8>,
    acc: u32,
    /// Bits waiting in `acc` (fewer than 8 between calls).
    pending: u32,
    len: usize,
}

impl Bits {
    fn with_capacity(bytes: usize) -> Bits {
        Bits {
            buf: Vec::with_capacity(bytes),
            acc: 0,
            pending: 0,
            len: 0,
        }
    }

    /// Appends the low `n` bits of `v` (`n` at most 24). Not inlined: it
    /// is called from a dozen places, and inlined it was 4 KB of module.
    #[inline(never)]
    fn put(&mut self, v: u32, n: u32) {
        self.acc = (self.acc << n) | (v & ((1 << n) - 1));
        self.pending += n;
        self.len += n as usize;
        while self.pending >= 8 {
            self.pending -= 8;
            self.buf.push((self.acc >> self.pending) as u8);
        }
        self.acc &= (1 << self.pending) - 1;
    }
}

fn write_segment(b: &mut Bits, s: &Segment, version: u8) {
    let class = class_of(version);
    let cb = |m: usize| COUNT_BITS[m][class] as u32;
    match *s {
        Segment::Numeric(d) => {
            b.put(1, 4);
            b.put(d.len() as u32, cb(0));
            for g in d.chunks(3) {
                let v = g.iter().fold(0, |v, &c| v * 10 + (c - b'0') as u32);
                b.put(v, [4, 7, 10][g.len() - 1]);
            }
        }
        Segment::Alnum(t) => {
            b.put(2, 4);
            b.put(t.len() as u32, cb(1));
            for p in t.chunks(2) {
                let a = alnum_index(p[0]).unwrap_or(0);
                match p.get(1) {
                    Some(&c) => b.put(a * 45 + alnum_index(c).unwrap_or(0), 11),
                    None => b.put(a, 6),
                }
            }
        }
        Segment::Bytes(bytes) => {
            b.put(4, 4);
            b.put(bytes.len() as u32, cb(2));
            for &x in bytes {
                b.put(x as u32, 8);
            }
        }
        Segment::Kanji(k) => {
            b.put(8, 4);
            b.put(k.len() as u32, cb(3));
            for &c in k {
                b.put(kanji_value(c).unwrap_or(0), 13);
            }
        }
        Segment::Eci(v) => {
            b.put(7, 4);
            match v {
                0..=127 => b.put(v, 8),
                128..=16383 => b.put(0x8000 | v, 16),
                _ => b.put(0xc0_0000 | v, 24),
            }
        }
        Segment::Fnc1First => b.put(5, 4),
        Segment::Fnc1Second(ai) => {
            b.put(9, 4);
            b.put(ai as u32, 8);
        }
        Segment::StructuredAppend {
            index,
            total,
            parity,
        } => {
            b.put(3, 4);
            b.put(index as u32, 4);
            b.put(total as u32 - 1, 4);
            b.put(parity as u32, 8);
        }
    }
}

// ---------------------------------------------------------------------------
// Codewords and the matrix

fn finish(mut bits: Bits, pick: &Pick, mask: Option<u8>) -> QrCode {
    let cap = pick.capacity_bits;
    let data_bits = bits.len;
    // Terminator (up to four zeros), then to a byte boundary.
    bits.put(0, (cap - bits.len).min(4) as u32);
    let pad = (8 - bits.len % 8) % 8;
    bits.put(0, pad as u32);
    let mut data = bits.buf;
    let mut fill = 0xec;
    while data.len() < cap / 8 {
        data.push(fill);
        fill ^= 0xec ^ 0x11;
    }
    let codewords = interleave(pick.version, pick.ec, &data);
    let mut q = place(pick.version, pick.ec, &codewords, mask);
    q.data_bits = data_bits;
    q.capacity_bits = cap;
    q
}

/// The blocks' data and check codewords in transmission order.
fn interleave(version: u8, ec: Ec, data: &[u8]) -> Vec<u8> {
    let l = symbol::layout(version as usize, ec);
    let e = l.ec;
    // The generator Π (x - α^i), i < e, highest power first, as logs.
    let mut g = [0u8; 31];
    g[0] = 1;
    for i in 0..e {
        for j in (1..=i + 1).rev() {
            if g[j - 1] != 0 {
                g[j] ^= EXP[LOG[g[j - 1] as usize] as usize + i];
            }
        }
    }
    let mut glog = [0u8; 31];
    for j in 0..=e {
        glog[j] = LOG[g[j] as usize];
    }
    let mut checks = vec![0u8; l.blocks * e];
    let mut at = 0;
    for b in 0..l.blocks {
        let len = l.short_data + usize::from(b >= l.short_blocks);
        let rem = &mut checks[b * e..(b + 1) * e];
        for &d in &data[at..at + len] {
            let f = d ^ rem[0];
            rem.copy_within(1.., 0);
            rem[e - 1] = 0;
            if f != 0 {
                let lf = LOG[f as usize] as usize;
                for (r, &gl) in rem.iter_mut().zip(&glog[1..=e]) {
                    *r ^= EXP[lf + gl as usize];
                }
            }
        }
        at += len;
    }
    let mut out = Vec::with_capacity(l.total);
    let starts: Vec<usize> = (0..l.blocks)
        .map(|b| b * l.short_data + b.saturating_sub(l.short_blocks))
        .collect();
    for i in 0..=l.short_data {
        for (b, &s) in starts.iter().enumerate() {
            if i < l.short_data || b >= l.short_blocks {
                out.push(data[s + i]);
            }
        }
    }
    for i in 0..e {
        for b in 0..l.blocks {
            out.push(checks[b * e + i]);
        }
    }
    out
}

const fn tag(kind: Kind) -> u8 {
    (kind as u8) << 1
}

fn place(version: u8, ec: Ec, codewords: &[u8], mask: Option<u8>) -> QrCode {
    let v = version as usize;
    let n = symbol::size(v);
    let mut m = vec![0u8; n * n];
    for i in 0..n {
        let d = (i % 2 == 0) as u8;
        m[6 * n + i] = tag(Kind::Timing) | d;
        m[i * n + 6] = tag(Kind::Timing) | d;
    }
    for (r0, c0) in [(0, 0), (0, n - 7), (n - 7, 0)] {
        for dr in -1i32..=7 {
            for dc in -1i32..=7 {
                let (r, c) = (r0 as i32 + dr, c0 as i32 + dc);
                if r < 0 || c < 0 || r >= n as i32 || c >= n as i32 {
                    continue;
                }
                let d = (dr - 3).abs().max((dc - 3).abs());
                m[r as usize * n + c as usize] = if d == 4 {
                    tag(Kind::Separator)
                } else {
                    tag(Kind::Finder) | (d != 2) as u8
                };
            }
        }
    }
    let mut pos = Vec::new();
    symbol::alignment_positions(v, &mut pos);
    let last = pos.len().wrapping_sub(1);
    for (i, &r) in pos.iter().enumerate() {
        for (j, &c) in pos.iter().enumerate() {
            if (i == 0 && (j == 0 || j == last)) || (i == last && j == 0) {
                continue;
            }
            for dr in 0..5 {
                for dc in 0..5 {
                    let d = (dr as i32 - 2).abs().max((dc as i32 - 2).abs());
                    m[(r + dr - 2) * n + c + dc - 2] = tag(Kind::Alignment) | (d != 1) as u8;
                }
            }
        }
    }
    let (fa, fb) = symbol::format_positions(n);
    for &(r, c) in fa.iter().chain(&fb) {
        m[r * n + c] = tag(Kind::Format);
    }
    m[(n - 8) * n + 8] = tag(Kind::DarkModule) | 1;
    if v >= 7 {
        let bits = symbol::version_bits(v);
        let (va, vb) = symbol::version_positions(n);
        for i in 0..18 {
            let d = ((bits >> i) & 1) as u8;
            m[va[i].0 * n + va[i].1] = tag(Kind::Version) | d;
            m[vb[i].0 * n + vb[i].1] = tag(Kind::Version) | d;
        }
    }
    // Data, in two-module columns zigzagging from the bottom right.
    let total = codewords.len() * 8;
    let mut k = 0;
    let mut right = n as isize - 1;
    while right >= 1 {
        if right == 6 {
            right = 5;
        }
        let upward = ((right + 1) & 2) == 0;
        for step in 0..n {
            let row = if upward { n - 1 - step } else { step };
            for col in [right as usize, right as usize - 1] {
                let cell = &mut m[row * n + col];
                if *cell == 0 {
                    if k < total && (codewords[k >> 3] >> (7 - (k & 7))) & 1 == 1 {
                        *cell = 1;
                    }
                    k += 1;
                }
            }
        }
        right -= 2;
    }

    let mut best = m.clone();
    let chosen = match mask {
        Some(k) => {
            apply(&mut best, n, ec, k);
            k
        }
        None => {
            let mut work = m.clone();
            let mut line = vec![0u8; n];
            let mut best_score = u32::MAX;
            let mut chosen = 0;
            for k in 0..8u8 {
                work.copy_from_slice(&m);
                apply(&mut work, n, ec, k);
                let score = penalty(&work, n, &mut line, best_score);
                if score < best_score {
                    best_score = score;
                    chosen = k;
                    core::mem::swap(&mut best, &mut work);
                }
            }
            chosen
        }
    };
    QrCode {
        version,
        ec,
        mask: chosen,
        size: n,
        modules: best,
        data_bits: 0,
        capacity_bits: 0,
    }
}

/// Masks the data modules with `mask` and writes the format information.
fn apply(m: &mut [u8], n: usize, ec: Ec, mask: u8) {
    for r in 0..n {
        let row = &mut m[r * n..(r + 1) * n];
        for (c, cell) in row.iter_mut().enumerate() {
            if *cell < 2 && symbol::mask_bit(mask, r, c) {
                *cell ^= 1;
            }
        }
    }
    let bits = symbol::format_bits(ec, mask);
    let (a, b) = symbol::format_positions(n);
    for i in 0..15 {
        let d = ((bits >> i) & 1) as u8;
        m[a[i].0 * n + a[i].1] = tag(Kind::Format) | d;
        m[b[i].0 * n + b[i].1] = tag(Kind::Format) | d;
    }
}

/// The mask penalty (ISO/IEC 18004 7.8.3). Stops early, returning
/// something at least `limit`, once the score reaches `limit`.
fn penalty(m: &[u8], n: usize, line: &mut [u8], limit: u32) -> u32 {
    let mut p = 0;
    let mut dark = 0u32;
    // Adjacent same-colour modules in 2x2 blocks, and the dark count.
    for r in 0..n {
        let a = &m[r * n..(r + 1) * n];
        for &x in a {
            dark += (x & 1) as u32;
        }
        if r + 1 < n {
            let b = &m[(r + 1) * n..(r + 2) * n];
            for c in 0..n - 1 {
                let x = (a[c] ^ a[c + 1]) | (a[c] ^ b[c]) | (a[c] ^ b[c + 1]);
                p += 3 * (x & 1 == 0) as u32;
            }
        }
    }
    let total = (n * n) as u32;
    let k = (dark * 20).abs_diff(total * 10).div_ceil(total);
    p += k.saturating_sub(1) * 10;
    for r in 0..n {
        for (c, x) in line.iter_mut().enumerate() {
            *x = m[r * n + c] & 1;
        }
        p += line_penalty(line);
        if p >= limit {
            return p;
        }
    }
    for c in 0..n {
        for (r, x) in line.iter_mut().enumerate() {
            *x = m[r * n + c] & 1;
        }
        p += line_penalty(line);
        if p >= limit {
            return p;
        }
    }
    p
}

/// Runs of five or more (3 + the excess) and 1:1:3:1:1 dark:light patterns
/// with four light modules' worth (in the pattern's unit) on a side, 40
/// for each side; outside the symbol is light.
fn line_penalty(line: &[u8]) -> u32 {
    let mut runs = [0u16; 180];
    let mut count = 0;
    let mut len = 1u16;
    for j in 1..line.len() {
        if line[j] == line[j - 1] {
            len += 1;
        } else {
            runs[count] = len;
            count += 1;
            len = 1;
        }
    }
    runs[count] = len;
    count += 1;
    let mut p = 0;
    for &r in &runs[..count] {
        if r >= 5 {
            p += r as u32 - 2;
        }
    }
    // Run k is dark when its parity matches the first module's colour.
    let first = if line[0] == 1 { 0 } else { 1 };
    let mut k = first;
    while k + 4 < count {
        let u = runs[k];
        if runs[k + 1] == u && runs[k + 2] == 3 * u && runs[k + 3] == u && runs[k + 4] == u {
            let before = if k == 0 { u16::MAX } else { runs[k - 1] };
            let after = if k + 5 >= count {
                u16::MAX
            } else {
                runs[k + 5]
            };
            p += 40 * (before >= 4 * u) as u32 + 40 * (after >= 4 * u) as u32;
        }
        k += 2;
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts() -> QrOptions<'static> {
        QrOptions::default()
    }

    #[test]
    fn known_symbol_hello_world() {
        // "HELLO WORLD" at level Q is the standard textbook example: version
        // 1, alphanumeric, data codewords 32 5b 0b 78 d1 72 dc 4d 43 40 ec
        // 11 ec, check codewords a8 48 16 52 d9 36 9c 00 2e 0f b4 7a 10.
        let o = QrOptions {
            ec: Ec::Q,
            ..opts()
        };
        let q = encode_qr("HELLO WORLD", &o).unwrap();
        assert_eq!(q.version, 1);
        let mut bits = Bits::with_capacity(16);
        write_segment(&mut bits, &Segment::Alnum(b"HELLO WORLD"), 1);
        assert_eq!(bits.len, 74);
        let data = [
            0x20, 0x5b, 0x0b, 0x78, 0xd1, 0x72, 0xdc, 0x4d, 0x43, 0x40, 0xec, 0x11, 0xec,
        ];
        let cw = interleave(1, Ec::Q, &data);
        assert_eq!(
            &cw[13..],
            &[
                0xa8, 0x48, 0x16, 0x52, 0xd9, 0x36, 0x9c, 0x00, 0x2e, 0x0f, 0xb4, 0x7a, 0x10
            ]
        );
    }

    #[test]
    fn exact_segmentation() {
        // All digits: one numeric segment, 4 + 10 + 10*3 + 4 bits.
        let o = opts();
        let q = encode_qr("01234567890", &o).unwrap();
        assert_eq!(q.data_bits, 4 + 10 + 30 + 7);
        // A long digit run inside bytes is worth its own segment.
        let q = encode_qr("a12345678901234567890b", &o).unwrap();
        let bytes_only = 4 + 8 + 22 * 8;
        assert!(q.data_bits < bytes_only, "{}", q.data_bits);
        assert_eq!(q.data_bits, 2 * (4 + 8 + 8) + 4 + 10 + 60 + 7);
        // A short digit run is not.
        let q = encode_qr("a12b", &o).unwrap();
        assert_eq!(q.data_bits, 4 + 8 + 32);
        // Uppercase URL-ish text: alphanumeric for the uppercase run.
        let q = encode_qr("HTTPS://EXAMPLE.COM/ABC", &o).unwrap();
        assert_eq!(q.data_bits, 4 + 9 + 11 * 11 + 6);
    }

    #[test]
    fn segmentation_is_minimal() {
        // Against brute force over every segmentation of short strings.
        let alphabet = ['0', '7', 'A', ':', 'a', 'é'];
        let mut rng = 12345u32;
        for _ in 0..400 {
            rng = rng.wrapping_mul(1_103_515_245).wrapping_add(12345);
            let len = 1 + (rng >> 16) as usize % 9;
            let mut s = alloc::string::String::new();
            for _ in 0..len {
                rng = rng.wrapping_mul(1_103_515_245).wrapping_add(12345);
                s.push(alphabet[(rng >> 16) as usize % alphabet.len()]);
            }
            let units: Vec<Unit> = s
                .char_indices()
                .map(|(at, ch)| Unit::new(at, ch.len_utf8(), ch, 0))
                .collect();
            for class in 0..3 {
                let mut back = Vec::new();
                let (got, end) = search(&units, class, &mut back);
                assert_eq!(got, brute(&units, class), "{s} class {class}");
                // The traced plan costs what the search said.
                let mut modes = Vec::new();
                trace(&back, end, &mut modes);
                assert_eq!(plan_bits(&units, &modes, class), got, "{s}");
            }
        }
    }

    fn plan_bits(units: &[Unit], modes: &[u8], class: usize) -> usize {
        let mut total = 0;
        let mut i = 0;
        while i < units.len() {
            let mut j = i + 1;
            while j < units.len() && modes[j] & NEW == 0 {
                j += 1;
            }
            total += cost_of(&units[i..j], (modes[i] & 3) as usize, class).unwrap();
            i = j;
        }
        total
    }

    fn cost_of(u: &[Unit], mode: usize, class: usize) -> Option<usize> {
        let n = u.len();
        let head = 4 + COUNT_BITS[mode][class] as usize;
        match mode {
            0 if u.iter().all(|x| x.class & 1 != 0) => Some(head + n / 3 * 10 + [0, 4, 7][n % 3]),
            1 if u.iter().all(|x| x.class & 2 != 0) => Some(head + n / 2 * 11 + n % 2 * 6),
            2 => Some(head + 8 * u.iter().map(|x| x.len as usize).sum::<usize>()),
            _ => None,
        }
    }

    fn brute(units: &[Unit], class: usize) -> usize {
        if units.is_empty() {
            return 0;
        }
        let mut best = usize::MAX;
        for cut in 1..=units.len() {
            for mode in 0..3 {
                if let Some(c) = cost_of(&units[..cut], mode, class) {
                    best = best.min(c + brute(&units[cut..], class));
                }
            }
        }
        best
    }

    #[test]
    fn version_limits_and_errors() {
        let o = QrOptions {
            ec: Ec::L,
            ..opts()
        };
        let digits = "7".repeat(7089);
        assert_eq!(encode_qr(&digits, &o).unwrap().version, 40);
        assert_eq!(encode_qr(&"7".repeat(7090), &o), Err(EncodeError::TooLong));
        let bytes = "x".repeat(2953);
        assert_eq!(encode_qr(&bytes, &o).unwrap().version, 40);
        assert_eq!(encode_qr(&"x".repeat(2954), &o), Err(EncodeError::TooLong));
        let fixed = QrOptions {
            min_version: 5,
            max_version: 5,
            mask: Some(3),
            ..o
        };
        let q = encode_qr("hi", &fixed).unwrap();
        assert_eq!((q.version, q.mask, q.size), (5, 3, 37));
        let small = QrOptions {
            max_version: 2,
            ..o
        };
        assert_eq!(
            encode_qr(&"x".repeat(40), &small),
            Err(EncodeError::TooLong)
        );
        let bad = QrOptions { mask: Some(8), ..o };
        assert_eq!(encode_qr("x", &bad), Err(EncodeError::Invalid));
    }

    #[test]
    fn boost() {
        let o = QrOptions {
            ec: Ec::L,
            boost_ec: true,
            ..opts()
        };
        let q = encode_qr("hi", &o).unwrap();
        assert_eq!((q.version, q.ec), (1, Ec::H));
    }

    #[test]
    fn kinds() {
        let q = encode_qr(
            "kinds",
            &QrOptions {
                min_version: 7,
                ..opts()
            },
        )
        .unwrap();
        let n = q.size;
        assert_eq!(q.kind(0, 0), Kind::Finder);
        assert_eq!(q.kind(7, 7), Kind::Separator);
        assert_eq!(q.kind(6, 10), Kind::Timing);
        assert_eq!(q.kind(n - 8, 8), Kind::DarkModule);
        assert_eq!(q.kind(8, 0), Kind::Format);
        assert_eq!(q.kind(0, n - 11), Kind::Version);
        assert_eq!(q.kind(22, 22), Kind::Alignment);
        assert!(q.is_dark(22, 22) && !q.is_dark(21, 22) && q.is_dark(20, 22));
        assert_eq!(q.kind(12, 12), Kind::Data);
        let count = |k| {
            q.modules
                .iter()
                .filter(|&&m| Kind::from_bits(m >> 1) == k)
                .count()
        };
        assert_eq!(count(Kind::Finder), 3 * 49);
        assert_eq!(count(Kind::Data), symbol::raw_data_modules(7));
    }
}
