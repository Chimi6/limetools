//! From finder patterns to symbols: which three finders make a symbol,
//! the map from module coordinates to pixels, alignment patterns, and
//! sampling the module grid.
//!
//! The map is a homography fitted by least squares to every point whose
//! module coordinates are known: the three finders' twelve outline
//! corners and centres first, then each alignment pattern found where the
//! current map predicts it (nearest the finders first, refitting after
//! each, so the prediction for the far corner of a tilted symbol comes
//! from the patterns between). A perspective view is a homography, so the
//! fit is exact on a flat symbol however it is tilted; ZXing fits its map
//! to three finder centres and one alignment pattern.

use super::binarize::Binary;
use super::finder::{Finder, level};
use super::geom::{Homography, Pairs, Pt};
use super::read::{self, Grid, Symbol};
use super::symbol;
use crate::image::Gray;
use alloc::vec::Vec;

/// A symbol found and read.
pub struct Found {
    pub symbol: Symbol,
    /// Corners in reading order: top-left, top-right, bottom-right,
    /// bottom-left of the symbol (its modules, not the quiet zone).
    pub corners: [Pt; 4],
    pub mirrored: bool,
    pub inverted: bool,
}

/// Buffers kept between frames.
#[derive(Default)]
pub struct Work {
    pairs: Pairs,
    grid: Grid,
    align: Vec<usize>,
    pending: Vec<(usize, usize, f32)>,
    read: read::Work,
    aligned: usize,
    vals: Vec<(f32, f32)>,
}

/// Three finders as a symbol's top-left `a`, top-right `b` and
/// bottom-left `c` (on screen, for an unmirrored symbol), with a score
/// (lower is better), or `None` if they cannot be one.
pub fn triple(a: &Finder, b: &Finder, c: &Finder) -> Option<(f32, Finder, Finder, Finder)> {
    if a.inverted != b.inverted || a.inverted != c.inverted {
        return None;
    }
    let ms = [a.module, b.module, c.module];
    let lo = ms.iter().copied().fold(f32::MAX, f32::min);
    let hi = ms.iter().copied().fold(0.0, f32::max);
    if hi > 2.5 * lo {
        return None;
    }
    // The corner finder: the one whose own sides point at the other two
    // (a finder's sides run along the symbol's edges, so from the corner
    // both others lie along sides, from another corner one lies along a
    // diagonal). Without outlines, the one opposite the longest side,
    // which strong perspective can mislead.
    let side_fit = |f: &Finder, p: &Finder, q: &Finder| -> Option<f32> {
        let quad = f.quad?;
        let d1 = quad[1].sub(quad[0]);
        let d2 = quad[2].sub(quad[1]);
        let off = |u: Pt| {
            let l = u.len().max(1e-3);
            (u.cross(d1) / (l * d1.len().max(1e-3)))
                .abs()
                .min((u.cross(d2) / (l * d2.len().max(1e-3))).abs())
        };
        Some(off(p.c.sub(f.c)) + off(q.c.sub(f.c)))
    };
    let (ab, bc, ca) = (a.c.dist(b.c), b.c.dist(c.c), c.c.dist(a.c));
    let by_sides = [side_fit(a, b, c), side_fit(b, c, a), side_fit(c, a, b)];
    let pick = if by_sides.iter().all(Option::is_some) {
        let s = by_sides.map(|x| x.unwrap_or(f32::MAX));
        if s[0] <= s[1] && s[0] <= s[2] {
            0
        } else if s[1] <= s[2] {
            1
        } else {
            2
        }
    } else if bc >= ab && bc >= ca {
        0
    } else if ca >= ab && ca >= bc {
        1
    } else {
        2
    };
    let (corner, p, q) = [(a, b, c), (b, c, a), (c, a, b)][pick];
    let (u, v) = (p.c.sub(corner.c), q.c.sub(corner.c));
    let (lu, lv) = (u.len(), v.len());
    if lu < 1.0 || lv < 1.0 {
        return None;
    }
    let ratio = lu.max(lv) / lu.min(lv);
    let cos = u.dot(v) / (lu * lv);
    // Loose: strong perspective opens the corner past 135 degrees; the
    // timing test in `fit` rejects what is not a symbol.
    if ratio > 3.0 || cos.abs() > 0.8 {
        return None;
    }
    // Modules between centres: 14 (version 1) to 170 (version 40).
    let m = (a.module + b.module + c.module) / 3.0;
    let span = 0.5 * (lu + lv) / m;
    if !(9.0..=190.0).contains(&span) {
        return None;
    }
    let (right, down) = if u.cross(v) > 0.0 { (*p, *q) } else { (*q, *p) };
    let score = (ratio - 1.0) + cos.abs() + (hi / lo - 1.0);
    Some((score, *corner, right, down))
}

/// Module coordinates of a finder's outline corners, for the finder whose
/// top-left module is at `(x0, y0)` in a symbol of `n` modules whose rows
/// run along `ex` and columns along `ey` (`ex × ey > 0`: the module frame
/// turns the same way as the image's). The finder's corner furthest
/// against the way into the symbol is the symbol's own corner, and the
/// outline's order (clockwise on screen) names the rest. Under any
/// perspective the order holds, where a test of directions can fail.
fn corner_pairs(f: &Finder, ex: Pt, ey: Pt, x0: f32, y0: f32, n: f32, out: &mut Pairs) {
    out.push((Pt::new(x0 + 3.5, y0 + 3.5), f.c, 1.0));
    let Some(q) = f.quad else { return };
    let (lx, ly) = (ex.len(), ey.len());
    if lx < 1e-3 || ly < 1e-3 {
        return;
    }
    let (ux, uy) = (ex.scale(1.0 / lx), ey.scale(1.0 / ly));
    let (right, down) = (x0 > 0.0, y0 > 0.0);
    // Into the symbol from this finder.
    let inward = ux
        .scale(if right { -1.0 } else { 1.0 })
        .add(uy.scale(if down { -1.0 } else { 1.0 }));
    let o = (0..4)
        .min_by(|&i, &j| {
            q[i].sub(f.c)
                .dot(inward)
                .partial_cmp(&q[j].sub(f.c).dot(inward))
                .unwrap_or(core::cmp::Ordering::Equal)
        })
        .unwrap_or(0);
    // The symbol's corner, then clockwise.
    let (cx, cy) = (if right { n } else { 0.0 }, if down { n } else { 0.0 });
    let order: [(f32, f32); 4] = match (right, down) {
        (false, false) => [(0.0, 0.0), (7.0, 0.0), (7.0, 7.0), (0.0, 7.0)],
        (true, false) => [(0.0, 0.0), (0.0, 7.0), (-7.0, 7.0), (-7.0, 0.0)],
        (false, true) => [(0.0, 0.0), (0.0, -7.0), (7.0, -7.0), (7.0, 0.0)],
        (true, true) => [(0.0, 0.0), (-7.0, 0.0), (-7.0, -7.0), (0.0, -7.0)],
    };
    for (k, &(dx, dy)) in order.iter().enumerate() {
        out.push((Pt::new(cx + dx, cy + dy), q[(o + k) % 4], 1.0));
    }
}

/// The map from a finder's own module coordinates (0 to 7 across it) to
/// pixels, from its outline.
fn local_frame(f: &Finder, ex: Pt, ey: Pt, corner: (bool, bool)) -> Option<Homography> {
    let mut pairs = Pairs::new();
    // In the finder's own frame (a 7-module symbol corner at the origin).
    let x0 = if corner.0 { 1.0 } else { 0.0 };
    let y0 = if corner.1 { 1.0 } else { 0.0 };
    corner_pairs(f, ex, ey, x0, y0, 7.0, &mut pairs);
    if pairs.len() < 5 {
        return None;
    }
    pairs.remove(0);
    Homography::fit(&pairs)
}

/// Dark modules along the straight line from `p` to `q` (the timing
/// pattern between two finders, separators at both ends), from the grey
/// level against the local threshold with a little hysteresis.
fn count_dark_runs(g: &Gray, bin: &Binary, p: Pt, q: Pt, module: f32, inverted: bool) -> usize {
    let len = p.dist(q);
    let steps = ((len / (module * 0.2).max(0.5)) as usize).clamp(8, 4000);
    let mut dark = false;
    let mut runs = 0;
    let mut contrast = 0.0f32;
    for k in 0..=steps {
        let t = k as f32 / steps as f32;
        let v = level(g, bin, p.add(q.sub(p).scale(t)), inverted);
        contrast = contrast.max(v.abs());
    }
    let hyst = 0.15 * contrast;
    for k in 0..=steps {
        let t = k as f32 / steps as f32;
        let v = level(g, bin, p.add(q.sub(p).scale(t)), inverted);
        if !dark && v > hyst {
            dark = true;
            runs += 1;
        } else if dark && v < -hyst {
            dark = false;
        }
    }
    runs
}

/// Sizes in modules to try for the symbol, likeliest first (0 ends the
/// list): counted along the timing patterns when the finders' outlines
/// give their ends (exact under any perspective, as quirc does it; blur
/// can merge modules), then estimated from the finders' spacing and its
/// neighbours. Trying a wrong size costs little: the timing test in `fit`
/// turns it away before any sampling.
pub fn estimate_sizes(g: &Gray, bin: &Binary, a: &Finder, b: &Finder, c: &Finder) -> [usize; 5] {
    let mut out = [0usize; 5];
    let mut k = 0;
    let mut add = |s: usize| {
        if (21..=177).contains(&s) && (s - 17) % 4 == 0 && !out.contains(&s) && k < out.len() {
            out[k] = s;
            k += 1;
        }
    };
    let (first, guess) = estimate_size(g, bin, a, b, c);
    add(first);
    add(guess);
    add(guess + 4);
    add(guess.wrapping_sub(4));
    out
}

/// The likeliest size and the estimate from the finders' spacing alone.
fn estimate_size(g: &Gray, bin: &Binary, a: &Finder, b: &Finder, c: &Finder) -> (usize, usize) {
    let nx = a.c.dist(b.c) / (0.5 * (a.module + b.module)) + 7.0;
    let ny = a.c.dist(c.c) / (0.5 * (a.module + c.module)) + 7.0;
    let n = 0.5 * (nx + ny);
    let guess = symbol::size(crate::math::clamp((n - 17.0) / 4.0 + 0.5, 1.0, 40.0) as usize);
    let (ex, ey) = (b.c.sub(a.c), c.c.sub(a.c));
    let (Some(ha), Some(hb), Some(hc)) = (
        local_frame(a, ex, ey, (false, false)),
        local_frame(b, ex, ey, (true, false)),
        local_frame(c, ex, ey, (false, true)),
    ) else {
        return (guess, guess);
    };
    // Version information (versions 7 and up) sits beside the top-right
    // and bottom-left finders: read it in their own frames, whatever the
    // size turns out to be.
    let block = |h: &Homography, flip: bool| {
        let mut v = 0u32;
        for i in 0..18 {
            let (along, across) = ((i % 3) as f32 - 4.0 + 0.5, (i / 3) as f32 + 0.5);
            let p = if flip {
                h.map(across, along)
            } else {
                h.map(along, across)
            };
            v |= u32::from(level(g, bin, p, a.inverted) > 0.0) << i;
        }
        v
    };
    if let Some((v, _)) = symbol::nearest_version(&[block(&hb, false), block(&hc, true)]) {
        let s = symbol::size(v);
        if (s as f32 - n).abs() <= 0.35 * n + 8.0 {
            return (s, guess);
        }
    }
    let m = (a.module + b.module + c.module) / 3.0;
    // Separator centre to separator centre, along row 6 and column 6.
    let row = count_dark_runs(g, bin, ha.map(7.5, 6.5), hb.map(-0.5, 6.5), m, a.inverted);
    let col = count_dark_runs(g, bin, ha.map(6.5, 7.5), hc.map(6.5, -0.5), m, a.inverted);
    let valid = |runs: usize| {
        let s = 2 * runs + 15;
        ((21..=177).contains(&s) && (s - 17) % 4 == 0).then_some(s)
    };
    let close = |s: usize| (s as f32 - n).abs() <= 0.3 * n + 4.0;
    let first = match (valid(row), valid(col)) {
        (Some(x), Some(y)) if x == y => x,
        (Some(x), Some(y)) => {
            if (x as f32 - n).abs() <= (y as f32 - n).abs() {
                x
            } else {
                y
            }
        }
        (Some(x), None) | (None, Some(x)) if close(x) => x,
        _ => guess,
    };
    (first, guess)
}

/// Tries to read a symbol of `n` modules from three finders.
pub fn read_triple(
    g: &Gray,
    bin: &Binary,
    a: &Finder,
    b: &Finder,
    c: &Finder,
    n: usize,
    w: &mut Work,
) -> Option<Found> {
    attempt(g, bin, a, b, c, n, true, w)
}

#[allow(clippy::too_many_arguments)]
fn attempt(
    g: &Gray,
    bin: &Binary,
    a: &Finder,
    b: &Finder,
    c: &Finder,
    n: usize,
    redo: bool,
    w: &mut Work,
) -> Option<Found> {
    let mut h = Mapper::new(fit(g, bin, a, b, c, n, w)?);
    if n >= 45 && w.aligned >= 4 {
        h.pieces(&w.pairs, &w.align, n);
    }
    let inverted = a.inverted;
    sample(g, bin, &h, n, inverted, &mut w.grid, &mut w.vals);
    // Version information (versions 7 and up) overrides the estimate.
    if n >= 45 {
        if let Some((v, _)) = read::version(&w.grid) {
            let size = symbol::size(v);
            if size != n {
                return if redo {
                    attempt(g, bin, a, b, c, size, false, w)
                } else {
                    None
                };
            }
        }
    }
    let mut mirrored = false;
    let mut found = read::decode(&w.grid, &mut w.read);
    if found.is_none() {
        w.grid.transpose();
        mirrored = true;
        // Version information is mirrored too.
        if n >= 45 {
            if let Some((v, _)) = read::version(&w.grid) {
                if symbol::size(v) != n {
                    return None;
                }
            }
        }
        found = read::decode(&w.grid, &mut w.read);
    }
    let symbol = found?;
    let nf = n as f32;
    let (tl, tr, br, bl) = (
        h.map(0.0, 0.0),
        h.map(nf, 0.0),
        h.map(nf, nf),
        h.map(0.0, nf),
    );
    let corners = if mirrored {
        [tl, bl, br, tr]
    } else {
        [tl, tr, br, bl]
    };
    Some(Found {
        symbol,
        corners,
        mirrored,
        inverted,
    })
}

/// The homography from module coordinates of an `n`-module symbol to
/// pixels.
fn fit(
    g: &Gray,
    bin: &Binary,
    a: &Finder,
    b: &Finder,
    c: &Finder,
    n: usize,
    w: &mut Work,
) -> Option<Homography> {
    let nf = n as f32;
    let (ex, ey) = (b.c.sub(a.c), c.c.sub(a.c));
    w.pairs.clear();
    corner_pairs(a, ex, ey, 0.0, 0.0, nf, &mut w.pairs);
    corner_pairs(b, ex, ey, nf - 7.0, 0.0, nf, &mut w.pairs);
    corner_pairs(c, ex, ey, 0.0, nf - 7.0, nf, &mut w.pairs);
    if w.pairs.len() < 4 {
        // Centres only: complete the parallelogram for a fourth point.
        let d = b.c.add(c.c).sub(a.c);
        w.pairs.push((Pt::new(nf - 3.5, nf - 3.5), d, 0.5));
    }
    let mut h = Homography::fit(&w.pairs)?;
    // Drop correspondences that disagree with the rest by over a module
    // (a corner misplaced by a smudge), once.
    let m = (a.module + b.module + c.module) / 3.0;
    let before = w.pairs.len();
    w.pairs
        .retain(|&(src, dst, _)| h.map(src.x, src.y).dist(dst) < 0.8 * m.max(1.0));
    if w.pairs.len() != before && w.pairs.len() >= 4 {
        h = Homography::fit(&w.pairs)?;
    }
    // A cheap test before the costly part: the timing patterns must
    // alternate where this map puts them. Three finders that are not one
    // symbol (in texture, noise, or two symbols side by side) stop here.
    if !timing_ok(g, bin, &h, n, a.inverted) {
        return None;
    }
    if n < 25 {
        return Some(h);
    }
    // Alignment patterns, nearest the finders first.
    symbol::alignment_positions((n - 17) / 4, &mut w.align);
    let last = w.align.len() - 1;
    w.pending.clear();
    for (i, &r) in w.align.iter().enumerate() {
        for (j, &cc) in w.align.iter().enumerate() {
            if (i == 0 && j == 0) || (i == 0 && j == last) || (i == last && j == 0) {
                continue;
            }
            let (x, y) = (cc as f32 + 0.5, r as f32 + 0.5);
            let dist = [(3.5, 3.5), (nf - 3.5, 3.5), (3.5, nf - 3.5)]
                .iter()
                .map(|&(fx, fy)| (x - fx).abs().max((y - fy).abs()))
                .fold(f32::MAX, f32::min);
            w.pending.push((cc, r, dist));
        }
    }
    crate::math::sort_small(&mut w.pending, |p| p.2);
    // The bottom-right pattern matters most (furthest from the finders);
    // in a version-2 to -6 symbol it is the only one.
    let mut found = 0;
    let spacing = if w.align.len() > 1 {
        (w.align[1] - w.align[0]) as f32
    } else {
        nf
    };
    for k in 0..w.pending.len() {
        let (cc, r, _) = w.pending[k];
        let (x, y) = (cc as f32 + 0.5, r as f32 + 0.5);
        // Predicted from the points nearby once there are some (a curved
        // or wrinkled symbol bends away from any one map).
        let local = if found >= 2 {
            local_fit(&w.pairs, x, y, 1.5 * spacing)
        } else {
            None
        };
        if let Some(p) = find_alignment(g, bin, local.as_ref().unwrap_or(&h), x, y, a.inverted) {
            w.pairs.push((Pt::new(x, y), p, 2.0));
            found += 1;
            if let Some(nh) = Homography::fit(&w.pairs) {
                h = nh;
            }
        }
    }
    w.aligned = found;
    Some(h)
}

/// A homography fitted to `pairs` weighted by nearness (in modules) to
/// `(x, y)`: `1 / (1 + (d / sigma)²)²`.
fn local_fit(pairs: &Pairs, x: f32, y: f32, sigma: f32) -> Option<Homography> {
    let weighted: Pairs = pairs
        .iter()
        .map(|&(src, dst, w)| {
            let d = src.dist(Pt::new(x, y)) / sigma;
            let k = 1.0 / (1.0 + d * d);
            (src, dst, w * k * k)
        })
        .collect();
    Homography::fit(&weighted)
}

/// Module coordinates to pixels: one homography for the whole symbol, or,
/// for a symbol of version 7 and up with alignment patterns found, one per
/// cell between alignment pattern rows and columns, each fitted to the
/// points around it. A symbol on a curved or wrinkled surface is then
/// sampled piece by piece (zxing-cpp samples large symbols by pieces too).
pub struct Mapper {
    global: Homography,
    cuts: Vec<usize>,
    cells: Vec<Homography>,
}

impl Mapper {
    fn new(h: Homography) -> Mapper {
        Mapper {
            global: h,
            cuts: Vec::new(),
            cells: Vec::new(),
        }
    }

    fn pieces(&mut self, pairs: &Pairs, align: &[usize], n: usize) {
        self.cuts.clear();
        self.cells.clear();
        if align.len() < 3 {
            return;
        }
        self.cuts.extend_from_slice(&align[1..align.len() - 1]);
        let k = self.cuts.len() + 1;
        let spacing = (align[1] - align[0]) as f32;
        let edge = |i: usize| -> (f32, f32) {
            let lo = if i == 0 { 0 } else { self.cuts[i - 1] };
            let hi = if i == k - 1 { n } else { self.cuts[i] };
            (lo as f32, hi as f32)
        };
        for j in 0..k {
            for i in 0..k {
                let (x0, x1) = edge(i);
                let (y0, y1) = edge(j);
                let h = local_fit(pairs, 0.5 * (x0 + x1), 0.5 * (y0 + y1), spacing)
                    .unwrap_or(self.global);
                self.cells.push(h);
            }
        }
    }

    #[inline]
    pub fn map(&self, x: f32, y: f32) -> Pt {
        if self.cells.is_empty() {
            return self.global.map(x, y);
        }
        let k = self.cuts.len() + 1;
        let i = self.cuts.partition_point(|&c| (c as f32) <= x);
        let j = self.cuts.partition_point(|&c| (c as f32) <= y);
        self.cells[j * k + i].map(x, y)
    }
}

/// What each step made of a triple, for debugging.
#[cfg(any(test, feature = "testkit"))]
pub fn diagnose(
    g: &Gray,
    bin: &Binary,
    a: &Finder,
    b: &Finder,
    c: &Finder,
    n: usize,
) -> alloc::string::String {
    let mut w = Work::default();
    let (ex, ey) = (b.c.sub(a.c), c.c.sub(a.c));
    let m = (a.module + b.module + c.module) / 3.0;
    let timing = match (
        local_frame(a, ex, ey, (false, false)),
        local_frame(b, ex, ey, (true, false)),
        local_frame(c, ex, ey, (false, true)),
    ) {
        (Some(ha), Some(hb), Some(hc)) => alloc::format!(
            "timing row {} col {}",
            count_dark_runs(g, bin, ha.map(7.5, 6.5), hb.map(-0.5, 6.5), m, a.inverted),
            count_dark_runs(g, bin, ha.map(6.5, 7.5), hc.map(6.5, -0.5), m, a.inverted)
        ),
        _ => alloc::string::String::from("no frames"),
    };
    let Some(h) = fit(g, bin, a, b, c, n, &mut w) else {
        let nf = n as f32;
        let mut pairs = Pairs::new();
        corner_pairs(a, ex, ey, 0.0, 0.0, nf, &mut pairs);
        corner_pairs(b, ex, ey, nf - 7.0, 0.0, nf, &mut pairs);
        corner_pairs(c, ex, ey, 0.0, nf - 7.0, nf, &mut pairs);
        let h0 = Homography::fit(&pairs);
        return alloc::format!(
            "{timing}; no fit: {} pairs, timing {:?}, residuals {:?}",
            pairs.len(),
            h0.map(|h| timing_score(g, bin, &h, n, a.inverted)),
            h0.map(|h| pairs
                .iter()
                .map(|&(s, d, _)| (h.map(s.x, s.y).dist(d) * 10.0) as i32)
                .collect::<Vec<_>>())
        );
    };
    let mut h = Mapper::new(h);
    if n >= 45 && w.aligned >= 4 {
        h.pieces(&w.pairs, &w.align, n);
    }
    sample(g, bin, &h, n, a.inverted, &mut w.grid, &mut w.vals);
    let fmt = read::format(&w.grid);
    let ver = read::version(&w.grid);
    let mut t = w.grid.clone();
    t.transpose();
    alloc::format!(
        "{timing}; pairs {} aligned {}; format {:?} version {:?}; transposed format {:?} version {:?}",
        w.pairs.len(),
        w.aligned,
        fmt,
        ver,
        read::format(&t),
        read::version(&t)
    ) + &{
        let mut s = alloc::string::String::new();
        if n <= 33 {
            for r in 0..n {
                s.push_str("\n    ");
                for c in 0..n {
                    s.push(if w.grid.at(r, c) { '#' } else { '.' });
                }
            }
        }
        s
    }
}

/// Whether most of the timing pattern modules (row 6 and column 6 between
/// the finders) read as they must under `h`.
fn timing_ok(g: &Gray, bin: &Binary, h: &Homography, n: usize, inv: bool) -> bool {
    let (right, total) = timing_score(g, bin, h, n, inv);
    // Two in three: blur and a slightly misplaced corner cost a few; a map
    // that is not a symbol's gets about half by chance.
    right * 3 >= total * 2
}

fn timing_score(g: &Gray, bin: &Binary, h: &Homography, n: usize, inv: bool) -> (usize, usize) {
    let (mut right, mut total) = (0, 0);
    // Within 14 modules of a finder only: a curved symbol bends away from
    // a map fitted to the finders further out.
    for i in (8..n - 8).filter(|&i| i < 22 || i + 22 >= n) {
        let want = i % 2 == 0;
        for (x, y) in [(i, 6), (6, i)] {
            let p = h.map(x as f32 + 0.5, y as f32 + 0.5);
            right += usize::from((level(g, bin, p, inv) > 0.0) == want);
            total += 1;
        }
    }
    (right, total)
}

/// Looks for the alignment pattern centred on module `(x, y)` near where
/// `h` puts it: the 5x5 pattern's 25 module centres are compared with the
/// local threshold at offsets up to 2.5 modules, then finer around the
/// best; its centre in pixels, if it matches.
fn find_alignment(g: &Gray, bin: &Binary, h: &Homography, x: f32, y: f32, inv: bool) -> Option<Pt> {
    let score = |du: f32, dv: f32| -> (f32, u32) {
        let mut s = 0.0;
        let mut right = 0;
        for j in -2i32..=2 {
            for i in -2i32..=2 {
                let ring = i.abs().max(j.abs());
                let want_dark = ring != 1;
                let p = h.map(x + du + i as f32, y + dv + j as f32);
                let v = level(g, bin, p, inv);
                let signed = if want_dark { v } else { -v };
                // The inner nine count double: the outer ring touches data.
                s += if ring <= 1 { 2.0 * signed } else { signed };
                right += u32::from(signed > 0.0);
            }
        }
        (s, right)
    };
    let mut best = (f32::MIN, 0.0, 0.0, 0u32);
    let mut dv = -2.5;
    while dv <= 2.51 {
        let mut du = -2.5;
        while du <= 2.51 {
            let (s, r) = score(du, dv);
            if s > best.0 {
                best = (s, du, dv, r);
            }
            du += 0.5;
        }
        dv += 0.5;
    }
    let (_, cu, cv, _) = best;
    // Finer, and the centre of the positions near the best (the score is
    // flat while every sample stays inside its module).
    let mut fine = [(0f32, 0f32, 0f32); 81];
    let mut top = (f32::MIN, 0u32);
    for (k, slot) in fine.iter_mut().enumerate() {
        let du = cu + ((k % 9) as f32 - 4.0) * 0.125;
        let dv = cv + ((k / 9) as f32 - 4.0) * 0.125;
        let (s, r) = score(du, dv);
        *slot = (s, du, dv);
        if s > top.0 {
            top = (s, r);
        }
    }
    if top.1 < 21 || top.0 <= 0.0 {
        return None;
    }
    let (mut su, mut sv, mut sw) = (0.0, 0.0, 0.0);
    for &(s, du, dv) in &fine {
        if s >= 0.9 * top.0 {
            let wgt = s - 0.85 * top.0;
            su += du * wgt;
            sv += dv * wgt;
            sw += wgt;
        }
    }
    if sw <= 0.0 {
        return None;
    }
    Some(h.map(x + su / sw, y + sv / sw))
}

/// Samples every module centre and decides dark or light against a
/// threshold of the symbol's own: the midpoint of the dark and light
/// samples within two modules (two-means, one round), which scales with
/// the symbol however large its modules are, and follows shadows across
/// it. Where that window is all one shade, the image's local threshold
/// decides.
pub fn sample(
    g: &Gray,
    bin: &Binary,
    h: &Mapper,
    n: usize,
    inverted: bool,
    grid: &mut Grid,
    vals: &mut Vec<(f32, f32)>,
) {
    grid.n = n;
    grid.dark.clear();
    grid.conf.clear();
    vals.clear();
    let (mut lo, mut hi) = (f32::MAX, f32::MIN);
    for r in 0..n {
        for c in 0..n {
            let p = h.map(c as f32 + 0.5, r as f32 + 0.5);
            let v = g.sample(p.x, p.y);
            lo = lo.min(v);
            hi = hi.max(v);
            vals.push((v, bin.threshold(p.x, p.y)));
        }
    }
    let flat = 0.25 * (hi - lo);
    const R: usize = 2;
    for r in 0..n {
        let (r0, r1) = (r.saturating_sub(R), (r + R + 1).min(n));
        for c in 0..n {
            let (c0, c1) = (c.saturating_sub(R), (c + R + 1).min(n));
            let (mut a, mut b) = (f32::MAX, f32::MIN);
            for rr in r0..r1 {
                for &(v, _) in &vals[rr * n + c0..rr * n + c1] {
                    a = a.min(v);
                    b = b.max(v);
                }
            }
            let (v, local) = vals[r * n + c];
            let t = if b - a < flat {
                local
            } else {
                let mid = 0.5 * (a + b);
                let (mut sd, mut nd, mut sl, mut nl) = (0.0, 0u32, 0.0, 0u32);
                for rr in r0..r1 {
                    for &(x, _) in &vals[rr * n + c0..rr * n + c1] {
                        if x < mid {
                            sd += x;
                            nd += 1;
                        } else {
                            sl += x;
                            nl += 1;
                        }
                    }
                }
                0.5 * (sd / nd.max(1) as f32 + sl / nl.max(1) as f32)
            };
            let d = if inverted { v - t } else { t - v };
            grid.dark.push(d > 0.0);
            grid.conf.push((d.abs() * 4.0).min(255.0) as u8);
        }
    }
}
