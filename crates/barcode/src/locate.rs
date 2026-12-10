//! Finding where barcodes are, and at what angle, before reading any line.
//!
//! The image is cut into tiles of 8 by 8 gradient samples. In each tile the
//! structure tensor (the sums of gx², gy² and gx·gy) gives how much edge
//! there is and how much of it runs one way: a barcode's tiles have strong
//! gradients that all point across the bars (high energy, coherence near
//! 1), where text, texture and noise point every way. Neighbouring tiles
//! whose directions agree within 15 degrees are joined; each group is a
//! candidate with a direction to read along, a centre, a length and a
//! height, and the collector scans a few lines across it in that direction.
//!
//! The approach (orientation from tile statistics) is the one QuaggaJS and
//! others use; here it is the structure tensor rather than a histogram of
//! edge angles, which needs no trigonometry and handles the 180-degree
//! ambiguity of a gradient by working in double angles.

use crate::image::Gray;
use crate::math::sqrt;
use alloc::vec::Vec;

/// A candidate: read along `(ux, uy)` through `(cx, cy)`.
#[derive(Clone, Copy, Debug)]
pub struct Region {
    pub cx: f32,
    pub cy: f32,
    pub ux: f32,
    pub uy: f32,
    /// Half the extent along the reading direction and across it, in pixels.
    pub half_len: f32,
    pub half_width: f32,
    /// The tile size in pixels, a scale for margins and line spacing.
    pub tile: f32,
    score: f32,
}

#[derive(Clone, Copy, Default)]
struct Tile {
    /// Double-angle unit vector of the dominant gradient direction.
    c2: f32,
    s2: f32,
    energy: f32,
    coherence: f32,
    ok: bool,
    seen: bool,
}

/// Samples per tile side.
const SAMPLES: usize = 8;

/// Finds up to `max` candidates, strongest first.
pub fn locate(img: &Gray, max: usize, out: &mut Vec<Region>) {
    out.clear();
    let (w, h) = (img.width, img.height);
    if w < 24 || h < 24 {
        return;
    }
    // One gradient sample every `stride` pixels, keeping the work near a
    // quarter-million samples whatever the image size.
    let stride = (sqrt((w * h) as f32 / 250_000.0) + 0.5).max(1.0) as usize;
    let tile_px = SAMPLES * stride;
    let tw = (w - 2) / tile_px;
    let th = (h - 2) / tile_px;
    if tw < 1 || th < 1 {
        return;
    }
    let mut tiles = alloc::vec![Tile::default(); tw * th];
    let g = img.data;
    for ty in 0..th {
        for tx in 0..tw {
            let (mut xx, mut yy, mut xy) = (0i64, 0i64, 0i64);
            let x0 = 1 + tx * tile_px;
            let y0 = 1 + ty * tile_px;
            for a in 0..SAMPLES {
                let y = y0 + a * stride;
                let row = y * w;
                for b in 0..SAMPLES {
                    let x = x0 + b * stride;
                    let gx = g[row + x + 1] as i32 - g[row + x - 1] as i32;
                    let gy = g[row + w + x] as i32 - g[row - w + x] as i32;
                    xx += (gx * gx) as i64;
                    yy += (gy * gy) as i64;
                    xy += (gx * gy) as i64;
                }
            }
            let energy = (xx + yy) as f32;
            let t = &mut tiles[ty * tw + tx];
            if energy <= 0.0 {
                continue;
            }
            let d = (xx - yy) as f32;
            let e = 2.0 * xy as f32;
            let norm = sqrt(d * d + e * e);
            t.energy = energy;
            t.coherence = norm / energy;
            if norm > 0.0 {
                t.c2 = d / norm;
                t.s2 = e / norm;
            }
            let mean = energy / (SAMPLES * SAMPLES) as f32;
            t.ok = mean >= 25.0 && t.coherence >= 0.6;
        }
    }

    // Join agreeing neighbours (8-connected, directions within 15 degrees:
    // double angles within 30, a dot product of cos 30).
    let mut stack = Vec::new();
    let mut members = Vec::new();
    for start in 0..tiles.len() {
        if !tiles[start].ok || tiles[start].seen {
            continue;
        }
        tiles[start].seen = true;
        stack.push(start);
        members.clear();
        while let Some(i) = stack.pop() {
            members.push(i);
            let (x, y) = ((i % tw) as isize, (i / tw) as isize);
            for dy in -1..=1isize {
                for dx in -1..=1isize {
                    let (nx, ny) = (x + dx, y + dy);
                    if (dx == 0 && dy == 0)
                        || nx < 0
                        || ny < 0
                        || nx >= tw as isize
                        || ny >= th as isize
                    {
                        continue;
                    }
                    let j = ny as usize * tw + nx as usize;
                    let (a, b) = (&tiles[i], &tiles[j]);
                    if b.ok && !b.seen && a.c2 * b.c2 + a.s2 * b.s2 >= 0.866 {
                        tiles[j].seen = true;
                        stack.push(j);
                    }
                }
            }
        }
        if members.len() < 2 {
            continue;
        }
        let (mut c2, mut s2, mut score) = (0.0f32, 0.0f32, 0.0f32);
        for &i in &members {
            let t = &tiles[i];
            let weight = t.energy * t.coherence;
            c2 += t.c2 * weight;
            s2 += t.s2 * weight;
            score += weight;
        }
        let norm = sqrt(c2 * c2 + s2 * s2);
        if norm <= 0.0 {
            continue;
        }
        let (c2, s2) = (c2 / norm, s2 / norm);
        // Half the double angle: cos is non-negative, sin takes sin 2a's sign.
        let ux = sqrt(0.5 * (1.0 + c2));
        let uy = sqrt(0.5 * (1.0 - c2)) * if s2 < 0.0 { -1.0 } else { 1.0 };
        let (vx, vy) = (-uy, ux);
        let (mut amin, mut amax, mut bmin, mut bmax) = (f32::MAX, f32::MIN, f32::MAX, f32::MIN);
        for &i in &members {
            let px = (1 + (i % tw) * tile_px) as f32 + tile_px as f32 * 0.5;
            let py = (1 + (i / tw) * tile_px) as f32 + tile_px as f32 * 0.5;
            let a = px * ux + py * uy;
            let b = px * vx + py * vy;
            amin = amin.min(a);
            amax = amax.max(a);
            bmin = bmin.min(b);
            bmax = bmax.max(b);
        }
        let (am, bm) = (0.5 * (amin + amax), 0.5 * (bmin + bmax));
        out.push(Region {
            cx: am * ux + bm * vx,
            cy: am * uy + bm * vy,
            ux,
            uy,
            half_len: 0.5 * (amax - amin) + 0.5 * tile_px as f32,
            half_width: 0.5 * (bmax - bmin) + 0.5 * tile_px as f32,
            tile: tile_px as f32,
            score,
        });
    }
    out.sort_unstable_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(core::cmp::Ordering::Equal)
    });
    out.truncate(max);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_vertical_stripes_and_their_direction() {
        // 200 x 120, stripes 3 px wide in x from 60 to 140, rows 30 to 90.
        let (w, h) = (200, 120);
        let mut data = alloc::vec![200u8; w * h];
        for y in 30..90 {
            for x in 60..140 {
                if (x / 3) % 2 == 0 {
                    data[y * w + x] = 30;
                }
            }
        }
        let img = Gray {
            data: &data,
            width: w,
            height: h,
        };
        let mut out = Vec::new();
        locate(&img, 4, &mut out);
        assert!(!out.is_empty());
        let r = out[0];
        assert!(r.ux > 0.99, "{r:?}");
        assert!(
            (r.cx - 100.0).abs() < 10.0 && (r.cy - 60.0).abs() < 10.0,
            "{r:?}"
        );
    }
}
