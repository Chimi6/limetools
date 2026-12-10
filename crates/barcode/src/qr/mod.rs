//! QR code decoding, written from scratch after ISO/IEC 18004.
//!
//! 1. `binarize`: a local threshold per 8x8 block (kept for sampling) and
//!    the image cut at it.
//! 2. `finder`: rows scanned for the 1:1:3:1:1 runs of finder patterns in
//!    both polarities, checked down the column and a diagonal, then each
//!    pattern's outline measured by 64 rays and four fitted sides.
//! 3. `detect`: finders grouped in threes that could be one symbol (best
//!    first; several symbols per image), a homography fitted to every
//!    known point and refined by each alignment pattern found, the module
//!    grid sampled against the local threshold with a confidence per
//!    module.
//! 4. `read`: format and version information (nearest BCH code), the
//!    codewords unmasked and deinterleaved, Reed-Solomon (`gf`) with the
//!    least certain codewords as erasures when errors alone do not
//!    correct a block, and the data stream (`data`). A grid that does not
//!    read is read again transposed, for mirrored symbols.

pub(crate) mod binarize;
pub(crate) mod data;
pub(crate) mod detect;
pub(crate) mod finder;
pub(crate) mod geom;
pub(crate) mod gf;
pub(crate) mod read;
pub(crate) mod symbol;

use crate::image::Gray;
use crate::{Barcode, Format, Options, Point, QrInfo};
use alloc::vec::Vec;
use binarize::Binary;
use finder::Finder;

/// Buffers kept between frames.
#[derive(Default)]
pub struct Workspace {
    bin: Binary,
    finders: Vec<Finder>,
    det: detect::Work,
    triples: Vec<(f32, u16, u16, u16)>,
}

/// Finds and reads the QR symbols in `img`.
pub fn run(img: &Gray, options: &Options, ws: &mut Workspace) -> Vec<Barcode> {
    let mut out = Vec::new();
    let (w, h) = (img.width, img.height);
    if w < 21 || h < 21 {
        return out;
    }
    binarize::binarize(img, &mut ws.bin);
    // Every row in a small image; every second or third in a large one
    // (a finder of 1.5-pixel modules still spans ten rows).
    let step = if options.try_harder {
        1
    } else {
        (w.min(h) / 360).clamp(1, 3)
    };
    finder::find(&ws.bin, step, &mut ws.finders);
    // Scanning every second or third row, a real pattern of 1.4-pixel
    // modules or more is crossed by two rows at least: one row is noise.
    if step > 1 {
        ws.finders.retain(|f| f.count >= 2);
    }
    crate::math::sort_small(&mut ws.finders, |f| -(f.count as f32));
    let cap = if options.try_harder { 60 } else { 30 };
    ws.finders.truncate(cap);
    for f in ws.finders.iter_mut() {
        finder::outline(img, &ws.bin, f);
    }

    let fs = &ws.finders;
    ws.triples.clear();
    for i in 0..fs.len() {
        for j in i + 1..fs.len() {
            for k in j + 1..fs.len() {
                if let Some((score, ..)) = detect::triple(&fs[i], &fs[j], &fs[k]) {
                    // Finders seen on few rows rank lower.
                    let seen = fs[i].count.min(fs[j].count).min(fs[k].count).min(4) as f32;
                    ws.triples
                        .push((score + 0.5 / seen, i as u16, j as u16, k as u16));
                }
            }
        }
    }
    let max_tries = if options.try_harder { 300 } else { 60 };
    let mut used = alloc::vec![false; fs.len()];
    // Best first, by selection: only the first few are ever tried.
    for _ in 0..max_tries.min(ws.triples.len()) {
        let Some(best) = (0..ws.triples.len()).min_by(|&p, &q| {
            ws.triples[p]
                .0
                .partial_cmp(&ws.triples[q].0)
                .unwrap_or(core::cmp::Ordering::Equal)
        }) else {
            break;
        };
        let (_, i, j, k) = ws.triples.swap_remove(best);
        let (i, j, k) = (i as usize, j as usize, k as usize);
        if used[i] || used[j] || used[k] {
            continue;
        }
        let Some((_, a, b, c)) = detect::triple(&fs[i], &fs[j], &fs[k]) else {
            continue;
        };
        let mut found = None;
        for n in detect::estimate_sizes(img, &ws.bin, &a, &b, &c) {
            if n == 0 {
                break;
            }
            found = detect::read_triple(img, &ws.bin, &a, &b, &c, n, &mut ws.det);
            if found.is_some() {
                break;
            }
        }
        let Some(f) = found else { continue };
        used[i] = true;
        used[j] = true;
        used[k] = true;
        let corners = f.corners.map(|p| Point { x: p.x, y: p.y });
        let s = f.symbol;
        out.push(Barcode {
            format: Format::QrCode,
            text: data::text(&s.payload),
            gs1: s.payload.gs1,
            corners,
            lines: 1,
            qr: Some(QrInfo {
                version: s.version as u8,
                ec: s.ec.letter(),
                mask: s.mask,
                mirrored: f.mirrored,
                inverted: f.inverted,
                sequence: s.payload.sequence,
                chunks: s.payload.chunks,
                corrected: s.corrected as u32,
            }),
            bytes: s.payload.bytes,
        });
    }
    out
}
