//! A QR encoder for the tests: every version, level, mode and mask, with
//! ECI, FNC1 and structured append. Written from ISO/IEC 18004 alongside
//! the decoder, sharing only the layout tables (`qr::symbol`), and checked
//! against zxing-cpp at test time (`bench/compare.py`).

use crate::qr::data::{ALNUM, Dialect};
use crate::qr::gf;
use crate::qr::symbol::{self, Ec};
use std::vec::Vec;

pub use crate::qr::symbol::Ec as Level;

/// One segment of the data stream.
#[derive(Clone, Debug, PartialEq)]
pub enum Segment {
    Numeric(Vec<u8>),
    Alnum(Vec<u8>),
    Bytes(Vec<u8>),
    /// Shift JIS double-byte values (0x8140-0x9ffc, 0xe040-0xebbf).
    Kanji(Vec<u16>),
    Eci(u32),
    Fnc1First,
    /// Index, total (1-16), parity.
    StructuredAppend(u8, u8, u8),
}

/// An encoded symbol: `n * n` modules, row by row, `true` dark.
#[derive(Clone, Debug)]
pub struct Symbol {
    pub n: usize,
    pub version: usize,
    pub ec: Ec,
    pub mask: u8,
    pub modules: Vec<bool>,
}

impl Symbol {
    pub fn get(&self, row: usize, col: usize) -> bool {
        self.modules[row * self.n + col]
    }
}

struct BitBuf {
    bytes: Vec<u8>,
    len: usize,
}

impl BitBuf {
    fn push(&mut self, v: u32, n: usize) {
        for i in (0..n).rev() {
            if self.len % 8 == 0 {
                self.bytes.push(0);
            }
            if (v >> i) & 1 == 1 {
                *self.bytes.last_mut().unwrap() |= 0x80 >> (self.len % 8);
            }
            self.len += 1;
        }
    }
}

fn stream(segments: &[Segment], version: usize) -> Option<BitBuf> {
    let d = Dialect::qr(version);
    let mut b = BitBuf {
        bytes: Vec::new(),
        len: 0,
    };
    for s in segments {
        match s {
            Segment::Numeric(digits) => {
                b.push(1, 4);
                if digits.len() >= 1 << d.count_bits[0] {
                    return None;
                }
                b.push(digits.len() as u32, d.count_bits[0]);
                for chunk in digits.chunks(3) {
                    let v = chunk.iter().fold(0u32, |v, &c| v * 10 + (c - b'0') as u32);
                    b.push(v, [4, 7, 10][chunk.len() - 1]);
                }
            }
            Segment::Alnum(text) => {
                b.push(2, 4);
                if text.len() >= 1 << d.count_bits[1] {
                    return None;
                }
                b.push(text.len() as u32, d.count_bits[1]);
                let idx = |c: u8| ALNUM.iter().position(|&a| a == c).unwrap() as u32;
                for pair in text.chunks(2) {
                    if pair.len() == 2 {
                        b.push(idx(pair[0]) * 45 + idx(pair[1]), 11);
                    } else {
                        b.push(idx(pair[0]), 6);
                    }
                }
            }
            Segment::Bytes(bytes) => {
                b.push(4, 4);
                if bytes.len() >= 1 << d.count_bits[2] {
                    return None;
                }
                b.push(bytes.len() as u32, d.count_bits[2]);
                for &x in bytes {
                    b.push(x as u32, 8);
                }
            }
            Segment::Kanji(chars) => {
                b.push(8, 4);
                if chars.len() >= 1 << d.count_bits[3] {
                    return None;
                }
                b.push(chars.len() as u32, d.count_bits[3]);
                for &c in chars {
                    let v = if c <= 0x9ffc { c - 0x8140 } else { c - 0xc140 } as u32;
                    b.push((v >> 8) * 0xc0 + (v & 0xff), 13);
                }
            }
            Segment::Eci(v) => {
                b.push(7, 4);
                if *v < 128 {
                    b.push(*v, 8);
                } else if *v < 16384 {
                    b.push(0x8000 | v, 16);
                } else {
                    b.push(0xc0_0000 | v, 24);
                }
            }
            Segment::Fnc1First => b.push(5, 4),
            Segment::StructuredAppend(i, n, p) => {
                b.push(3, 4);
                b.push(*i as u32, 4);
                b.push(*n as u32 - 1, 4);
                b.push(*p as u32, 8);
            }
        }
    }
    Some(b)
}

/// Encodes `segments` at level `ec`, in the smallest version from
/// `min_version` that holds them, with `mask` or the one of least penalty.
pub fn encode_segments(
    segments: &[Segment],
    ec: Ec,
    min_version: usize,
    mask: Option<u8>,
) -> Option<Symbol> {
    for version in min_version.max(1)..=40 {
        let l = symbol::layout(version, ec);
        let capacity = l.data_codewords() * 8;
        let Some(mut b) = stream(segments, version) else {
            continue;
        };
        if b.len > capacity {
            continue;
        }
        // Terminator, byte alignment, pad codewords.
        b.push(0, 4.min(capacity - b.len));
        b.push(0, (8 - b.len % 8) % 8);
        let mut pad = 0xec;
        while b.bytes.len() < l.data_codewords() {
            b.bytes.push(pad);
            pad ^= 0xec ^ 0x11;
        }
        return Some(place(version, ec, &b.bytes, mask));
    }
    None
}

/// Text as one segment in the most compact single mode.
pub fn encode_text(text: &[u8], ec: Ec, min_version: usize, mask: Option<u8>) -> Option<Symbol> {
    let seg = if !text.is_empty() && text.iter().all(u8::is_ascii_digit) {
        Segment::Numeric(text.to_vec())
    } else if !text.is_empty() && text.iter().all(|c| ALNUM.contains(c)) {
        Segment::Alnum(text.to_vec())
    } else {
        Segment::Bytes(text.to_vec())
    };
    encode_segments(&[seg], ec, min_version, mask)
}

fn place(version: usize, ec: Ec, data: &[u8], mask: Option<u8>) -> Symbol {
    let l = symbol::layout(version, ec);
    // Blocks, their check codewords, and the interleaved sequence.
    let mut blocks: Vec<Vec<u8>> = Vec::new();
    let mut at = 0;
    for b in 0..l.blocks {
        let len = l.short_data + usize::from(b >= l.short_blocks);
        let mut block = data[at..at + len].to_vec();
        at += len;
        let check = gf::encode(&block, l.ec);
        block.extend(check);
        blocks.push(block);
    }
    let mut order = Vec::new();
    symbol::deinterleave(&l, &mut order);
    let seq: Vec<u8> = order
        .iter()
        .map(|&(b, i)| blocks[b as usize][i as usize])
        .collect();

    let n = symbol::size(version);
    let mut m = std::vec![false; n * n];
    let mut map = Vec::new();
    symbol::function_map(version, &mut map);
    // Finders (separators stay light).
    for (r0, c0) in [(0, 0), (0, n - 7), (n - 7, 0)] {
        for r in 0..7 {
            for c in 0..7 {
                let ring = r.min(c).min(6 - r).min(6 - c);
                m[(r0 + r) * n + c0 + c] = ring != 1;
            }
        }
    }
    for i in 8..n - 8 {
        m[6 * n + i] = i % 2 == 0;
        m[i * n + 6] = i % 2 == 0;
    }
    let mut pos = Vec::new();
    symbol::alignment_positions(version, &mut pos);
    let last = pos.len().wrapping_sub(1);
    for (i, &r) in pos.iter().enumerate() {
        for (j, &c) in pos.iter().enumerate() {
            if (i == 0 && j == 0) || (i == 0 && j == last) || (i == last && j == 0) {
                continue;
            }
            for dr in 0..5 {
                for dc in 0..5 {
                    let ring = dr.min(dc).min(4 - dr).min(4 - dc);
                    m[(r + dr - 2) * n + c + dc - 2] = ring != 1;
                }
            }
        }
    }
    m[(n - 8) * n + 8] = true;
    if version >= 7 {
        let bits = symbol::version_bits(version);
        let (a, b) = symbol::version_positions(n);
        for i in 0..18 {
            let bit = (bits >> i) & 1 == 1;
            m[a[i].0 * n + a[i].1] = bit;
            m[b[i].0 * n + b[i].1] = bit;
        }
    }
    let mut k = 0;
    let total_bits = seq.len() * 8;
    symbol::for_each_data_module(version, &map, |r, c| {
        if k < total_bits {
            m[r * n + c] = (seq[k / 8] >> (7 - k % 8)) & 1 == 1;
        }
        k += 1;
    });

    let apply = |mask: u8| {
        let mut out = m.clone();
        for r in 0..n {
            for c in 0..n {
                if !map[r * n + c] && symbol::mask_bit(mask, r, c) {
                    out[r * n + c] ^= true;
                }
            }
        }
        let bits = symbol::format_bits(ec, mask);
        let (a, b) = symbol::format_positions(n);
        for i in 0..15 {
            let bit = (bits >> i) & 1 == 1;
            out[a[i].0 * n + a[i].1] = bit;
            out[b[i].0 * n + b[i].1] = bit;
        }
        out
    };
    let (mask, modules) = match mask {
        Some(k) => (k, apply(k)),
        None => (0..8u8)
            .map(|k| (k, apply(k)))
            .min_by_key(|(_, out)| penalty(out, n))
            .unwrap(),
    };
    Symbol {
        n,
        version,
        ec,
        mask,
        modules,
    }
}

/// The standard's mask penalty (7.8.3): runs of five or more, 2x2 blocks,
/// finder-like 1:1:3:1:1 runs, and the dark share.
fn penalty(m: &[bool], n: usize) -> u32 {
    let mut p = 0u32;
    for pass in 0..2 {
        for i in 0..n {
            let get = |j: usize| {
                if pass == 0 {
                    m[i * n + j]
                } else {
                    m[j * n + i]
                }
            };
            let mut run = 1;
            for j in 1..=n {
                if j < n && get(j) == get(j - 1) {
                    run += 1;
                } else {
                    if run >= 5 {
                        p += run - 2;
                    }
                    run = 1;
                }
            }
            for j in 0..n.saturating_sub(10) {
                let pat = [true, false, true, true, true, false, true];
                let core = (0..7).all(|k| get(j + 2 + k) == pat[k]);
                if core
                    && ((0..2).all(|k| !get(j + k))
                        && (0..2).all(|k| !get(j + 9 + k) || j + 9 + k >= n))
                {
                    p += 40;
                }
            }
        }
    }
    for r in 0..n - 1 {
        for c in 0..n - 1 {
            let v = m[r * n + c];
            if m[r * n + c + 1] == v && m[(r + 1) * n + c] == v && m[(r + 1) * n + c + 1] == v {
                p += 3;
            }
        }
    }
    let dark = m.iter().filter(|&&d| d).count() as u32;
    let total = (n * n) as u32;
    let k = (dark * 20).abs_diff(total * 10) / total;
    p + k * 10
}

/// How a QR symbol sits in a scene.
#[derive(Clone, Copy, Debug)]
pub struct QrPlacement {
    /// Centre, pixels.
    pub cx: f32,
    pub cy: f32,
    /// Module size, pixels.
    pub module: f32,
    /// Rotation, radians, clockwise on screen.
    pub angle: f32,
    /// Quiet zone, modules.
    pub quiet: f32,
    /// Perspective: the right edge (`yaw`) and the bottom edge (`pitch`)
    /// shrink by this fraction (0 none, 0.4 strong).
    pub yaw: f32,
    pub pitch: f32,
    pub dark: f32,
    pub light: f32,
    /// Light modules on a dark ground.
    pub inverted: bool,
    /// Drawn mirrored (transposed).
    pub mirrored: bool,
}

impl Default for QrPlacement {
    fn default() -> Self {
        QrPlacement {
            cx: 0.0,
            cy: 0.0,
            module: 4.0,
            angle: 0.0,
            quiet: 4.0,
            yaw: 0.0,
            pitch: 0.0,
            dark: 25.0,
            light: 235.0,
            inverted: false,
            mirrored: false,
        }
    }
}

/// Draws `sym` into `scene` (3x3 samples a pixel); returns the symbol's
/// corners (its modules, quiet zone excluded) in reading order.
pub fn draw(scene: &mut super::Scene, sym: &Symbol, p: &QrPlacement) -> [(f32, f32); 4] {
    use super::render::{apply, invert, square_to_quad};
    let n = sym.n as f32;
    let total = n + 2.0 * p.quiet;
    let half = 0.5 * total * p.module;
    let (ry, py) = (1.0 - p.yaw, 1.0 - p.pitch);
    // Left edge full, right edge shrunk by yaw; top edge full, bottom by pitch.
    let local = [
        (-half, -half),
        (half * (0.5 + 0.5 * py), -half * ry),
        (
            half * (0.5 + 0.5 * py) * ry.max(0.0),
            half * ry * (0.5 + 0.5 * py),
        ),
        (-half * (0.5 + 0.5 * py), half * (0.5 + 0.5 * py)),
    ];
    let (s, c) = p.angle.sin_cos();
    let quad: [(f32, f32); 4] = local.map(|(x, y)| (p.cx + x * c - y * s, p.cy + x * s + y * c));
    let to_img = square_to_quad(&quad);
    let to_unit = invert(to_img);
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for &(x, y) in &quad {
        x0 = x0.min(x);
        y0 = y0.min(y);
        x1 = x1.max(x);
        y1 = y1.max(y);
    }
    let xs = (x0.floor().max(0.0) as usize)..((x1.ceil().max(0.0) as usize).min(scene.width));
    let ys = (y0.floor().max(0.0) as usize)..((y1.ceil().max(0.0) as usize).min(scene.height));
    let (dark, light) = if p.inverted {
        (p.light, p.dark)
    } else {
        (p.dark, p.light)
    };
    const SS: usize = 3;
    for y in ys {
        for x in xs.clone() {
            let (mut inside, mut sum) = (0, 0.0);
            for sy in 0..SS {
                for sx in 0..SS {
                    let fx = x as f32 + (sx as f32 + 0.5) / SS as f32;
                    let fy = y as f32 + (sy as f32 + 0.5) / SS as f32;
                    let (u, v) = apply(&to_unit, fx, fy);
                    if !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&v) {
                        continue;
                    }
                    inside += 1;
                    let mx = u * total - p.quiet;
                    let my = v * total - p.quiet;
                    let on = mx >= 0.0 && my >= 0.0 && mx < n && my < n && {
                        let (r, c) = (my as usize, mx as usize);
                        if p.mirrored {
                            sym.get(c, r)
                        } else {
                            sym.get(r, c)
                        }
                    };
                    sum += if on { dark } else { light };
                }
            }
            if inside > 0 {
                let cover = inside as f32 / (SS * SS) as f32;
                let i = y * scene.width + x;
                scene.px[i] = scene.px[i] * (1.0 - cover) + sum / inside as f32 * cover;
            }
        }
    }
    let corner = |u: f32, v: f32| apply(&to_img, (u + p.quiet) / total, (v + p.quiet) / total);
    [
        corner(0.0, 0.0),
        corner(n, 0.0),
        corner(n, n),
        corner(0.0, n),
    ]
}

/// A bright spot of glare: light added (to white) in a soft disc.
pub fn glare(scene: &mut super::Scene, cx: f32, cy: f32, radius: f32, strength: f32) {
    for y in 0..scene.height {
        for x in 0..scene.width {
            let d2 = ((x as f32 - cx).powi(2) + (y as f32 - cy).powi(2)) / (radius * radius);
            if d2 < 1.0 {
                let k = strength * (1.0 - d2).powi(2);
                let i = y * scene.width + x;
                scene.px[i] += (255.0 - scene.px[i]) * k;
            }
        }
    }
}

/// Flips every module of `count` codewords in each block, chosen at
/// random: damage the decoder must correct. With `count` at most half a
/// block's check codewords (less the misdecode reserve) every block still
/// decodes.
pub fn damage(sym: &mut Symbol, count: usize, rng: &mut super::Rng) {
    let n = sym.n;
    let l = symbol::layout(sym.version, sym.ec);
    let mut map = Vec::new();
    symbol::function_map(sym.version, &mut map);
    let mut cells = Vec::new();
    symbol::for_each_data_module(sym.version, &map, |r, c| cells.push((r, c)));
    let mut order = Vec::new();
    symbol::deinterleave(&l, &mut order);
    for b in 0..l.blocks {
        let mine: Vec<usize> = (0..order.len())
            .filter(|&k| order[k].0 as usize == b)
            .collect();
        let mut picked: Vec<usize> = Vec::new();
        while picked.len() < count.min(mine.len()) {
            let k = mine[rng.below(mine.len())];
            if !picked.contains(&k) {
                picked.push(k);
            }
        }
        for k in picked {
            // Flip a random non-empty subset of its eight modules.
            let bits = 1 + rng.below(255);
            for i in 0..8 {
                if bits & (1 << i) != 0 {
                    let (r, c) = cells[k * 8 + i];
                    sym.modules[r * n + c] ^= true;
                }
            }
        }
    }
}

/// Data codewords of a version and level.
pub fn data_codewords(version: usize, ec: Ec) -> usize {
    symbol::layout(version, ec).data_codewords()
}

/// The most codewords a block of `sym` can lose and still decode by
/// errors alone.
pub fn correctable(sym: &Symbol) -> usize {
    let l = symbol::layout(sym.version, sym.ec);
    (l.ec - l.spare) / 2
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::qr::read::{self, Grid};

    fn grid(s: &Symbol) -> Grid {
        Grid {
            n: s.n,
            dark: s.modules.clone(),
            conf: std::vec![200; s.n * s.n],
        }
    }

    #[test]
    fn every_version_and_level_round_trips() {
        let mut w = read::Work::default();
        for v in 1..=40 {
            for ec in Ec::ALL {
                let cap = symbol::layout(v, ec).data_codewords();
                let len = (cap - 3).min(200);
                let text: Vec<u8> = (0..len).map(|i| (i * 7 + v) as u8).collect();
                let s =
                    encode_segments(&[Segment::Bytes(text.clone())], ec, v, Some((v % 8) as u8))
                        .unwrap();
                assert_eq!(s.version, v);
                let got = read::decode(&grid(&s), &mut w).unwrap_or_else(|| panic!("v{v} {ec:?}"));
                assert_eq!(got.payload.bytes, text, "v{v} {ec:?}");
                assert_eq!(got.ec, ec);
            }
        }
    }

    #[test]
    fn modes_and_masks() {
        let mut w = read::Work::default();
        let segs = std::vec![
            Segment::StructuredAppend(2, 4, 0x33),
            Segment::Numeric(b"0123456789012".to_vec()),
            Segment::Alnum(b"HELLO WORLD $%*+-./:".to_vec()),
            Segment::Eci(26),
            Segment::Bytes("Grüße".as_bytes().to_vec()),
            Segment::Kanji(std::vec![0x935f, 0xe4aa]),
        ];
        for mask in 0..8 {
            let s = encode_segments(&segs, Ec::Q, 1, Some(mask)).unwrap();
            let got = read::decode(&grid(&s), &mut w).unwrap();
            assert_eq!(got.mask, mask);
            assert_eq!(got.payload.sequence, Some((2, 4, 0x33)));
            let mut want = b"0123456789012HELLO WORLD $%*+-./:".to_vec();
            want.extend("Grüße".as_bytes());
            want.extend([0x93, 0x5f, 0xe4, 0xaa]);
            assert_eq!(got.payload.bytes, want);
        }
    }

    #[test]
    fn damage_up_to_the_limit_and_mirroring() {
        let mut w = read::Work::default();
        let s = encode_text(b"https://example.com/limetools/qr", Ec::H, 1, None).unwrap();
        let mut g = grid(&s);
        // Flip modules of whole codewords: v3-H has 2 blocks of 22 check
        // codewords, so 11 a block; damage 8 codewords' worth in each region.
        let mut map = Vec::new();
        symbol::function_map(s.version, &mut map);
        let mut flipped = 0;
        for r in 9..s.n {
            for c in 9..s.n {
                if !map[r * s.n + c] && (r + 3 * c) % 11 == 0 && flipped < 14 {
                    g.dark[r * s.n + c] ^= true;
                    flipped += 1;
                }
            }
        }
        assert_eq!(
            read::decode(&g, &mut w).unwrap().payload.bytes,
            b"https://example.com/limetools/qr"
        );
        g.transpose();
        assert!(read::decode(&g, &mut w).is_none());
        g.transpose();
        assert!(read::decode(&g, &mut w).is_some());
    }
}
