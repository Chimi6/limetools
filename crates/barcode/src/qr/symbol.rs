//! The QR symbol's layout (ISO/IEC 18004): sizes, error correction block
//! structure, alignment pattern positions, the BCH-coded format and version
//! information, data masks, and the order data modules are placed in. The
//! decoder and the test encoder share these.

use alloc::vec::Vec;

/// Error correction level, in the order of the standard's tables.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ec {
    L = 0,
    M = 1,
    Q = 2,
    H = 3,
}

impl Ec {
    #[cfg(any(test, feature = "testkit"))]
    pub const ALL: [Ec; 4] = [Ec::L, Ec::M, Ec::Q, Ec::H];

    pub fn letter(self) -> char {
        ['L', 'M', 'Q', 'H'][self as usize]
    }

    /// The two bits the format information carries (L 01, M 00, Q 11, H 10).
    pub fn bits(self) -> u32 {
        [1, 0, 3, 2][self as usize]
    }

    pub fn from_bits(b: u32) -> Ec {
        [Ec::M, Ec::L, Ec::H, Ec::Q][(b & 3) as usize]
    }
}

/// Modules per side for a version.
pub fn size(version: usize) -> usize {
    17 + 4 * version
}

/// Error correction codewords per block, by level then version (index 0
/// unused).
const EC_PER_BLOCK: [[u8; 41]; 4] = [
    [
        0, 7, 10, 15, 20, 26, 18, 20, 24, 30, 18, 20, 24, 26, 30, 22, 24, 28, 30, 28, 28, 28, 28,
        30, 30, 26, 28, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30,
    ],
    [
        0, 10, 16, 26, 18, 24, 16, 18, 22, 22, 26, 30, 22, 22, 24, 24, 28, 28, 26, 26, 26, 26, 28,
        28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28,
    ],
    [
        0, 13, 22, 18, 26, 18, 24, 18, 22, 20, 24, 28, 26, 24, 20, 30, 24, 28, 28, 26, 30, 28, 30,
        30, 30, 30, 28, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30,
    ],
    [
        0, 17, 28, 22, 16, 22, 28, 26, 26, 24, 28, 24, 28, 22, 24, 24, 30, 28, 28, 26, 28, 30, 24,
        30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30,
    ],
];

/// Error correction blocks, by level then version.
const BLOCKS: [[u8; 41]; 4] = [
    [
        0, 1, 1, 1, 1, 1, 2, 2, 2, 2, 4, 4, 4, 4, 4, 6, 6, 6, 6, 7, 8, 8, 9, 9, 10, 12, 12, 12, 13,
        14, 15, 16, 17, 18, 19, 19, 20, 21, 22, 24, 25,
    ],
    [
        0, 1, 1, 1, 2, 2, 4, 4, 4, 5, 5, 5, 8, 9, 9, 10, 10, 11, 13, 14, 16, 17, 17, 18, 20, 21,
        23, 25, 26, 28, 29, 31, 33, 35, 37, 38, 40, 43, 45, 47, 49,
    ],
    [
        0, 1, 1, 2, 2, 4, 4, 6, 6, 8, 8, 8, 10, 12, 16, 12, 17, 16, 18, 21, 20, 23, 23, 25, 27, 29,
        34, 34, 35, 38, 40, 43, 45, 48, 51, 53, 56, 59, 62, 65, 68,
    ],
    [
        0, 1, 1, 2, 4, 4, 4, 5, 6, 8, 8, 11, 11, 16, 16, 18, 16, 19, 21, 25, 25, 25, 34, 30, 32,
        35, 37, 40, 42, 45, 48, 51, 54, 57, 60, 63, 66, 70, 74, 77, 81,
    ],
];

/// The data and check codewords of a symbol, split into blocks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    /// Every codeword, data and check.
    pub total: usize,
    pub blocks: usize,
    /// Check codewords per block.
    pub ec: usize,
    /// Blocks with one data codeword fewer than the rest come first.
    pub short_blocks: usize,
    /// Data codewords in a short block.
    pub short_data: usize,
    /// Codewords of each block's check budget held back against misdecodes
    /// (ISO/IEC 18004 Table 9, the "p" of the smallest symbols).
    pub spare: usize,
}

impl Layout {
    #[cfg(any(test, feature = "testkit"))]
    pub fn data_codewords(&self) -> usize {
        self.total - self.blocks * self.ec
    }
}

/// Modules that carry data or check bits (everything but function
/// patterns, format and version information).
pub fn raw_data_modules(version: usize) -> usize {
    let v = version;
    let mut n = (16 * v + 128) * v + 64;
    if v >= 2 {
        let a = v / 7 + 2;
        n -= (25 * a - 10) * a - 55;
        if v >= 7 {
            n -= 36;
        }
    }
    n
}

pub fn layout(version: usize, ec: Ec) -> Layout {
    let total = raw_data_modules(version) / 8;
    let blocks = BLOCKS[ec as usize][version] as usize;
    let per = EC_PER_BLOCK[ec as usize][version] as usize;
    let short_len = total / blocks;
    let spare = match (version, ec) {
        (1, Ec::L) => 3,
        (1, Ec::M) | (2, Ec::L) => 2,
        (1, _) | (3, Ec::L) => 1,
        _ => 0,
    };
    Layout {
        total,
        blocks,
        ec: per,
        short_blocks: blocks - total % blocks,
        short_data: short_len - per,
        spare,
    }
}

/// The centres (row and column alike) of the alignment patterns.
pub fn alignment_positions(version: usize, out: &mut Vec<usize>) {
    out.clear();
    if version < 2 {
        return;
    }
    let count = version / 7 + 2;
    let step = if version == 32 {
        26
    } else {
        (version * 4 + count * 2 + 1) / (count * 2 - 2) * 2
    };
    out.resize(count, 0);
    out[0] = 6;
    let mut pos = size(version) - 7;
    for i in (1..count).rev() {
        out[i] = pos;
        pos = pos.wrapping_sub(step);
    }
}

/// The remainder of `value << bits_of(generator) - 1` divided by the BCH
/// `generator`, appended to `value`.
pub fn bch(value: u32, data_bits: u32, generator: u32) -> u32 {
    let gbits = 32 - generator.leading_zeros();
    let mut r = value << (gbits - 1);
    for i in (gbits - 1..data_bits + gbits - 1).rev() {
        if r & (1 << i) != 0 {
            r ^= generator << (i - (gbits - 1));
        }
    }
    (value << (gbits - 1)) | r
}

/// The 15-bit format information for a level and mask, masked.
pub fn format_bits(ec: Ec, mask: u8) -> u32 {
    bch((ec.bits() << 3) | mask as u32, 5, 0x537) ^ 0x5412
}

/// The 18-bit version information (versions 7 and up).
pub fn version_bits(version: usize) -> u32 {
    bch(version as u32, 6, 0x1f25)
}

/// The format information nearest to `read` (both copies' bits), as
/// `(level, mask, distance)`.
pub fn nearest_format(reads: &[u32]) -> Option<(Ec, u8, u32)> {
    let mut best: Option<(Ec, u8, u32)> = None;
    for data in 0..32u32 {
        let ec = Ec::from_bits(data >> 3);
        let mask = (data & 7) as u8;
        let code = format_bits(ec, mask);
        let d = reads
            .iter()
            .map(|&r| (r ^ code).count_ones())
            .min()
            .unwrap_or(99);
        if best.is_none_or(|b| d < b.2) {
            best = Some((ec, mask, d));
        }
    }
    best.filter(|b| b.2 <= 3)
}

/// The version whose information is nearest to `reads`, within 3 bits.
pub fn nearest_version(reads: &[u32]) -> Option<(usize, u32)> {
    let mut best: Option<(usize, u32)> = None;
    for v in 7..=40 {
        let code = version_bits(v);
        let d = reads
            .iter()
            .map(|&r| (r ^ code).count_ones())
            .min()
            .unwrap_or(99);
        if best.is_none_or(|b| d < b.1) {
            best = Some((v, d));
        }
    }
    best.filter(|b| b.1 <= 3)
}

/// Whether data mask `mask` flips the module at `row`, `col`.
#[inline]
pub fn mask_bit(mask: u8, row: usize, col: usize) -> bool {
    let (i, j) = (row, col);
    match mask {
        0 => (i + j) % 2 == 0,
        1 => i % 2 == 0,
        2 => j % 3 == 0,
        3 => (i + j) % 3 == 0,
        4 => (i / 2 + j / 3) % 2 == 0,
        5 => (i * j) % 2 + (i * j) % 3 == 0,
        6 => ((i * j) % 2 + (i * j) % 3) % 2 == 0,
        _ => ((i + j) % 2 + (i * j) % 3) % 2 == 0,
    }
}

/// Module positions, `(row, col)`.
pub type Positions<const N: usize> = [(usize, usize); N];

/// Positions (row, col) of the format information's 15 bits, bit 0 first,
/// in the copy around the top-left finder and in the split copy.
pub fn format_positions(size: usize) -> (Positions<15>, Positions<15>) {
    let mut a = [(0, 0); 15];
    let mut b = [(0, 0); 15];
    for (i, p) in a.iter_mut().enumerate() {
        *p = match i {
            0..=5 => (i, 8),
            6 => (7, 8),
            7 => (8, 8),
            8 => (8, 7),
            _ => (8, 14 - i),
        };
    }
    for (i, p) in b.iter_mut().enumerate() {
        *p = if i < 8 {
            (8, size - 1 - i)
        } else {
            (size - 15 + i, 8)
        };
    }
    (a, b)
}

/// Positions (row, col) of the version information's 18 bits, bit 0 first:
/// the block above the bottom-left finder and the one left of the
/// top-right finder.
pub fn version_positions(size: usize) -> (Positions<18>, Positions<18>) {
    let mut a = [(0, 0); 18];
    let mut b = [(0, 0); 18];
    for i in 0..18 {
        let (p, q) = (size - 11 + i % 3, i / 3);
        a[i] = (p, q);
        b[i] = (q, p);
    }
    (a, b)
}

/// Marks every function module (finders and separators, timing patterns,
/// alignment patterns, format and version information, the dark module)
/// in a `size * size` map.
pub fn function_map(version: usize, map: &mut Vec<bool>) {
    let n = size(version);
    map.clear();
    map.resize(n * n, false);
    let mut set = |r: usize, c: usize| map[r * n + c] = true;
    for i in 0..n {
        set(6, i);
        set(i, 6);
    }
    for r in 0..9 {
        for c in 0..9 {
            set(r, c);
            if c < 8 {
                set(r, n - 8 + c);
            }
            if r < 8 {
                set(n - 8 + r, c);
            }
        }
    }
    for r in 0..9 {
        set(r, n - 8);
    }
    let mut pos = Vec::new();
    alignment_positions(version, &mut pos);
    let last = pos.len().wrapping_sub(1);
    for (i, &r) in pos.iter().enumerate() {
        for (j, &c) in pos.iter().enumerate() {
            if (i == 0 && j == 0) || (i == 0 && j == last) || (i == last && j == 0) {
                continue;
            }
            for dr in 0..5 {
                for dc in 0..5 {
                    set(r + dr - 2, c + dc - 2);
                }
            }
        }
    }
    if version >= 7 {
        for i in 0..18 {
            let (p, q) = (n - 11 + i % 3, i / 3);
            set(p, q);
            set(q, p);
        }
    }
}

/// The data modules in placement order (two-module columns zigzagging up
/// and down from the bottom-right, skipping the vertical timing pattern):
/// calls `f(row, col)` for each.
pub fn for_each_data_module(version: usize, map: &[bool], mut f: impl FnMut(usize, usize)) {
    let n = size(version);
    let mut right = n as isize - 1;
    while right >= 1 {
        if right == 6 {
            right = 5;
        }
        let upward = ((right + 1) & 2) == 0;
        for vert in 0..n {
            let row = if upward { n - 1 - vert } else { vert };
            for j in 0..2 {
                let col = (right - j) as usize;
                if !map[row * n + col] {
                    f(row, col);
                }
            }
        }
        right -= 2;
    }
}

/// Which block each codeword of the interleaved sequence belongs to, and
/// its index inside that block: data codewords are taken one from each
/// block in turn (short blocks run out first), then the check codewords.
pub fn deinterleave(l: &Layout, out: &mut Vec<(u16, u16)>) {
    out.clear();
    let long_data = l.short_data + 1;
    for i in 0..long_data {
        for b in 0..l.blocks {
            let short = b < l.short_blocks;
            if i < l.short_data || !short {
                out.push((b as u16, i as u16));
            }
        }
    }
    for i in 0..l.ec {
        for b in 0..l.blocks {
            let data = l.short_data + usize::from(b >= l.short_blocks);
            out.push((b as u16, (data + i) as u16));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codeword_totals() {
        // Spot checks against the standard's Table 9.
        assert_eq!(raw_data_modules(1) / 8, 26);
        assert_eq!(raw_data_modules(7) / 8, 196);
        assert_eq!(raw_data_modules(40) / 8, 3706);
        assert_eq!(layout(5, Ec::Q).data_codewords(), 62);
        assert_eq!(layout(40, Ec::H).data_codewords(), 1276);
        assert_eq!(layout(40, Ec::L).data_codewords(), 2956);
        for v in 1..=40 {
            let mut map = Vec::new();
            function_map(v, &mut map);
            let free = map.iter().filter(|&&f| !f).count();
            assert_eq!(free, raw_data_modules(v), "version {v}");
            for ec in Ec::ALL {
                let l = layout(v, ec);
                let mut order = Vec::new();
                deinterleave(&l, &mut order);
                assert_eq!(order.len(), l.total);
            }
        }
    }

    #[test]
    fn alignment_tables() {
        let mut p = Vec::new();
        alignment_positions(2, &mut p);
        assert_eq!(p, [6, 18]);
        alignment_positions(7, &mut p);
        assert_eq!(p, [6, 22, 38]);
        alignment_positions(32, &mut p);
        assert_eq!(p, [6, 34, 60, 86, 112, 138]);
        alignment_positions(40, &mut p);
        assert_eq!(p, [6, 30, 58, 86, 114, 142, 170]);
    }

    #[test]
    fn bch_codes() {
        // Known values: level M mask 5 is 100000011001110 (Table C.1),
        // version 7 information 000111110010010100.
        assert_eq!(format_bits(Ec::M, 5), 0b100_0000_1100_1110);
        assert_eq!(version_bits(7), 0b00_0111_1100_1001_0100);
        assert_eq!(
            nearest_format(&[format_bits(Ec::H, 3) ^ 0b101]),
            Some((Ec::H, 3, 2))
        );
        assert_eq!(nearest_version(&[version_bits(23) ^ 0b1001]), Some((23, 2)));
    }
}
