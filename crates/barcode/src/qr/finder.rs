//! Finder patterns: the three nested squares (7, 5 and 3 modules) in a QR
//! symbol's corners.
//!
//! 1. Rows of the cut image are scanned for five runs in the proportions
//!    1:1:3:1:1, which any line through the pattern's centre shows at any
//!    rotation. Both polarities are taken in the same pass: dark-light-
//!    dark-light-dark is a printed symbol, the reverse an inverted one
//!    (light on dark).
//! 2. Each hit is checked down its column and along both diagonals, and
//!    its centre refined from the column; hits of one pattern on nearby
//!    rows are merged.
//! 3. Each pattern's outline is measured: 64 rays from its centre find the
//!    outer edge of the ring to a fraction of a pixel (where the grey
//!    level crosses the local threshold), the four sides are fitted as
//!    lines and intersected. The corners carry the pattern's own
//!    perspective, which the centres alone (ZXing's way) do not; quirc and
//!    BoofCV measure the outline too, from a flood fill and a polygon fit.

use super::binarize::Binary;
use super::geom::{self, Line, Pt, RAYS};
use crate::image::Gray;
use alloc::vec::Vec;

#[derive(Clone, Copy, Debug)]
pub struct Finder {
    pub c: Pt,
    /// Module size from the runs, pixels.
    pub module: f32,
    /// Light on dark.
    pub inverted: bool,
    /// Rows that saw it.
    pub count: u32,
    /// The outer corners in ray order (clockwise on screen), when measured.
    pub quad: Option<[Pt; 4]>,
}

/// Proportions 1:1:3:1:1 within a tolerance: the module size, or `None`.
/// The test is on the distances between like edges (a ring and the gap
/// beside it: 2, 4, 4 and 2 modules), which blur and print gain leave
/// alone where they shift every edge; the runs themselves only need to be
/// there and the centre to be the widest part.
#[inline]
fn ratio(r: [u32; 5]) -> Option<f32> {
    let total: u32 = r.iter().sum();
    // Modules of a pixel and up: smaller ones do not sample anyway.
    if total < 7 || r.contains(&0) {
        return None;
    }
    let m = total as f32 / 7.0;
    let pair = |a: u32, b: u32, want: f32, tol: f32| ((a + b) as f32 - want * m).abs() < tol * m;
    let centre = r[2] as f32;
    if pair(r[0], r[1], 2.0, 0.7)
        && pair(r[3], r[4], 2.0, 0.7)
        && pair(r[1], r[2], 4.0, 1.0)
        && pair(r[2], r[3], 4.0, 1.0)
        && centre > 1.6 * m
        && centre < 4.6 * m
        && r[0].max(r[4]) as f32 <= 2.0 * m
    {
        Some(m)
    } else {
        None
    }
}

/// Runs of the pattern along `(dx, dy)` through `(x, y)` where the centre
/// run has colour `dark`: `[outer, gap, centre, gap, outer]` and the
/// centre run's extent before and after the point. `max` caps each run.
fn cross(
    b: &Binary,
    x: i32,
    y: i32,
    dx: i32,
    dy: i32,
    dark: bool,
    max: u32,
) -> Option<([u32; 5], u32, u32)> {
    let (w, h) = (b.width as i32, b.height as i32);
    let at = |x: i32, y: i32| x >= 0 && y >= 0 && x < w && y < h && b.dark(x as usize, y as usize);
    let inside = |x: i32, y: i32| x >= 0 && y >= 0 && x < w && y < h;
    if !inside(x, y) || at(x, y) != dark {
        return None;
    }
    let mut runs = [0u32; 5];
    let mut ext = [0u32; 2];
    for (side, sign) in [(0usize, -1i32), (1, 1)] {
        let (sx, sy) = (dx * sign, dy * sign);
        let (mut px, mut py) = (x, y);
        let mut n = 0;
        // Centre run, then the gap, then the outer ring.
        while inside(px, py) && at(px, py) == dark && n <= 3 * max {
            n += 1;
            px += sx;
            py += sy;
        }
        ext[side] = n;
        for (k, colour) in [(1usize, !dark), (0, dark)] {
            let mut n = 0;
            while inside(px, py) && at(px, py) == colour && n <= max {
                n += 1;
                px += sx;
                py += sy;
            }
            if n == 0 || n > max {
                return None;
            }
            let slot = if side == 0 { k } else { 4 - k };
            runs[slot] = n;
        }
    }
    runs[2] = ext[0] + ext[1] - 1;
    Some((runs, ext[0], ext[1]))
}

/// Finds finder patterns, scanning every `step`-th row.
#[allow(clippy::needless_range_loop)] // one past the end closes the last run
pub fn find(b: &Binary, step: usize, out: &mut Vec<Finder>) {
    out.clear();
    let (w, h) = (b.width, b.height);
    let mut y = step / 2;
    while y < h {
        let row = &b.bits[y * w..(y + 1) * w];
        // The last five runs: lengths and the end of each.
        let mut len = [0u32; 5];
        let mut end = [0usize; 5];
        let mut colour = row[0];
        let mut n = 0u32;
        let mut runs = 0usize;
        for x in 0..=w {
            let v = if x < w { row[x] } else { 2 };
            if v == colour {
                n += 1;
                continue;
            }
            len.rotate_left(1);
            end.rotate_left(1);
            len[4] = n;
            end[4] = x;
            runs += 1;
            // `colour` is that of the run just ended (the last outer ring).
            // A cheap filter first: the centre is the widest run, and at
            // least as wide as the two beside it together less a pixel.
            if runs >= 5
                && len[2] >= len[1].max(len[3])
                && len[2] + 1 >= len[1] + len[3]
                && len[2] >= len[0].max(len[4])
            {
                if let Some(m) = ratio(len) {
                    let centre_dark = colour == 1;
                    let cx = end[2] as f32 - 0.5 * len[2] as f32;
                    confirm(b, cx, y, m, len.iter().sum(), centre_dark, out);
                }
            }
            colour = v;
            n = 1;
        }
        y += step;
    }
}

fn confirm(b: &Binary, cx: f32, y: usize, m: f32, total: u32, dark: bool, out: &mut Vec<Finder>) {
    // A row through a pattern already confirmed only counts it again: the
    // checks below ran when it was first seen.
    let yf = y as f32 + 0.5;
    for f in out.iter_mut() {
        if f.inverted != !dark || m > 1.6 * f.module || f.module > 1.6 * m {
            continue;
        }
        if (f.c.x - cx).abs() <= f.module && (f.c.y - yf).abs() <= 3.0 * f.module {
            f.count += 1;
            return;
        }
    }
    let max = (2.0 * m + 2.0) as u32;
    let x = cx as i32;
    let Some((v, up, down)) = cross(b, x, y as i32, 0, 1, dark, max) else {
        return;
    };
    let Some(mv) = ratio(v) else { return };
    let vtotal: u32 = v.iter().sum();
    // The column through the centre is about as long as the row (it may
    // differ by perspective).
    if vtotal * 2 < total || vtotal > total * 2 {
        return;
    }
    let cy = y as f32 + 0.5 + 0.5 * (down as f32 - up as f32);
    // The row again through the refined centre.
    let yi = cy as i32;
    let Some((hz, left, right)) = cross(b, x, yi, 1, 0, dark, max) else {
        return;
    };
    let Some(mh) = ratio(hz) else { return };
    let cx = x as f32 + 0.5 + 0.5 * (right as f32 - left as f32);
    // Either diagonal, leniently: text and texture rarely pass one, and a
    // pattern sheared by perspective still passes the other.
    let diagonal = |dy: i32| {
        cross(b, cx as i32, yi, 1, dy, dark, max + max / 2)
            .is_some_and(|(d, _, _)| ratio(d).is_some())
    };
    if !diagonal(1) && !diagonal(-1) {
        return;
    }
    let module = 0.5 * (mv + mh);
    let c = Pt::new(cx, cy);
    for f in out.iter_mut() {
        if f.inverted != !dark {
            continue;
        }
        let near = f.c.dist(c) <= 0.5 * (f.module + module) * 1.5;
        let similar = module < 1.6 * f.module && f.module < 1.6 * module;
        if near && similar {
            let k = f.count as f32;
            f.c = Pt::new((f.c.x * k + c.x) / (k + 1.0), (f.c.y * k + c.y) / (k + 1.0));
            f.module = (f.module * k + module) / (k + 1.0);
            f.count += 1;
            return;
        }
    }
    out.push(Finder {
        c,
        module,
        inverted: !dark,
        count: 1,
        quad: None,
    });
}

/// Whether the grey level at a point is on the dark side of the local
/// threshold (`inverted`: the light side), and by how much.
#[inline]
pub fn level(g: &Gray, b: &Binary, p: Pt, inverted: bool) -> f32 {
    let d = b.threshold(p.x, p.y) - g.sample(p.x, p.y);
    if inverted { -d } else { d }
}

/// Measures the outline of `f` (see the module comment), setting
/// `f.quad` and refining `f.c` and `f.module` from it.
pub fn outline(g: &Gray, b: &Binary, f: &mut Finder) {
    let m = f.module;
    let step = crate::math::clamp(m / 8.0, 0.35, 2.0);
    let reach = 7.0 * m;
    let (w, h) = (g.width as f32, g.height as f32);
    let mut r = [0f32; RAYS];
    let mut ok = [false; RAYS];
    let mut valid = 0;
    for k in 0..RAYS {
        let d = Pt::new(geom::cos_k(k), geom::sin_k(k));
        // States: 0 in the centre square, 1 in the gap, 2 in the ring.
        let mut state = 0;
        let mut prev = level(g, b, f.c, f.inverted);
        let mut inner = 0.0;
        let mut t = step;
        while t < reach {
            let p = f.c.add(d.scale(t));
            if p.x < 0.0 || p.y < 0.0 || p.x >= w || p.y >= h {
                // A symbol cut by the picture's edge: the edge is the ring's.
                if state == 2 {
                    r[k] = t;
                    ok[k] = true;
                }
                break;
            }
            let v = level(g, b, p, f.inverted);
            let crossed = if state == 1 { v > 0.0 } else { v <= 0.0 };
            if crossed {
                let at = t - step * crate::math::clamp(v / (v - prev), 0.0, 1.0);
                if state == 0 {
                    inner = at;
                } else if state == 2 {
                    let ratio = at / inner.max(0.1);
                    if (1.6..=3.6).contains(&ratio) {
                        r[k] = at;
                        ok[k] = true;
                    }
                    break;
                }
                state += 1;
            }
            prev = v;
            t += step;
        }
        valid += usize::from(ok[k]);
    }
    if valid < RAYS * 5 / 8 {
        return;
    }
    // The corners' direction: the four-fold harmonic of the radius.
    let mut best = (f32::MIN, 0usize);
    for k0 in 0..RAYS / 4 {
        let mut s = 0.0;
        for j in 0..RAYS {
            if ok[j] {
                s += r[j] * geom::cos_k((4 * (j + RAYS - k0)) % RAYS);
            }
        }
        if s > best.0 {
            best = (s, k0);
        }
    }
    let k0 = best.1;
    let mut lines = [None; 4];
    let mut pts = Vec::with_capacity(16);
    for (s, line) in lines.iter_mut().enumerate() {
        pts.clear();
        for off in 3..=13 {
            let j = (k0 + s * RAYS / 4 + off) % RAYS;
            if ok[j] {
                let d = Pt::new(geom::cos_k(j), geom::sin_k(j));
                pts.push(f.c.add(d.scale(r[j])));
            }
        }
        if pts.len() < 4 {
            return;
        }
        *line = Line::fit(&pts);
    }
    let mut quad = [Pt::default(); 4];
    for s in 0..4 {
        let (Some(a), Some(b)) = (lines[(s + 3) % 4], lines[s]) else {
            return;
        };
        let Some(p) = a.intersect(&b) else { return };
        quad[s] = p;
    }
    // A plausible outline: convex, sides within 2:1, about 7 modules.
    let mut sides = [0f32; 4];
    for s in 0..4 {
        let (a, b, c) = (quad[s], quad[(s + 1) % 4], quad[(s + 2) % 4]);
        if b.sub(a).cross(c.sub(b)) <= 0.0 {
            return;
        }
        sides[s] = a.dist(b);
    }
    let lo = sides.iter().copied().fold(f32::MAX, f32::min);
    let hi = sides.iter().copied().fold(0.0, f32::max);
    let mean = 0.25 * sides.iter().sum::<f32>();
    if hi > 2.0 * lo || mean < 3.5 * m || mean > 14.0 * m {
        return;
    }
    // Square corners: just inside each corner the ring is dark. (A round
    // finder, which some designer codes use, fits a quad too, but its
    // corners fall outside it; the centre alone serves then.)
    let inside = quad
        .iter()
        .filter(|&&q| level(g, b, q.add(f.c.sub(q).scale(0.14)), f.inverted) > 0.0)
        .count();
    if inside < 2 {
        return;
    }
    f.quad = Some(quad);
    f.module = mean / 7.0;
    // The centre where the diagonals cross.
    if let Some(c) = Line::fit(&[quad[0], quad[2]])
        .zip(Line::fit(&[quad[1], quad[3]]))
        .and_then(|(a, b)| a.intersect(&b))
    {
        f.c = c;
    }
}
