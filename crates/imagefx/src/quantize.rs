//! Palette selection: up to 256 colours that represent a histogram best.
//!
//! Two stages, both in Oklab and both weighted by how often each colour
//! occurs:
//!
//! 1. **Variance splitting.** Start with one box holding every colour; split
//!    the box with the largest squared error, at the cut that leaves the
//!    smallest total error of the two halves (found exactly from prefix
//!    sums over the colours sorted along an axis), until there are as many
//!    boxes as colours wanted. This is Wu's criterion (X. Wu, 1991) applied
//!    to the actual colours rather than to a coarse 33-level grid, and
//!    trying all three axes at the slower speeds; it is what median cut
//!    (Heckbert 1982, as in pngquant and FFmpeg's `palettegen`) becomes when
//!    the cut minimises error instead of halving the population.
//! 2. **k-means refinement** (Lloyd's algorithm, as libimagequant's Voronoi
//!    iterations): every colour moves to its nearest palette entry, every
//!    entry to the mean of its colours, repeated while the error falls.
//!    Nearest-entry search is Orchard's (see `palette`), starting from the
//!    previous assignment, so an iteration costs a few distance tests a
//!    colour. A palette entry left with no colours is moved to the colour
//!    that is worst served.
//!
//! When the histogram holds no more distinct colours than wanted (and
//! still has full precision), the palette is exactly those colours: a
//! lossless palette for pixel art, screenshots and GIF frames.

use crate::color::{Lab, Srgb, lab_to_srgb};
use crate::histogram::Histogram;
use crate::palette::Palette;
use crate::sort::{f32_key, sort_by_key};
use alloc::vec;
use alloc::vec::Vec;

/// How to build a palette.
#[derive(Clone, Copy, Debug)]
pub struct QuantizeOptions {
    /// At most this many colours, 1 to 256.
    pub max_colors: usize,
    /// 1 (slowest, best) to 10 (fastest). 4 is a good default.
    pub speed: u8,
}

impl Default for QuantizeOptions {
    fn default() -> Self {
        QuantizeOptions {
            max_colors: 256,
            speed: 4,
        }
    }
}

impl QuantizeOptions {
    fn kmeans_iterations(&self) -> usize {
        [24, 16, 10, 7, 5, 4, 3, 2, 1, 0][(self.speed.clamp(1, 10) - 1) as usize]
    }

    fn all_axes(&self) -> bool {
        self.speed <= 4
    }

    /// The histogram size limit that suits this speed.
    pub fn histogram_limit(&self) -> usize {
        [
            1 << 18,
            1 << 17,
            1 << 17,
            1 << 16,
            1 << 16,
            1 << 15,
            1 << 15,
            1 << 14,
            1 << 14,
            1 << 13,
        ][(self.speed.clamp(1, 10) - 1) as usize]
    }
}

#[derive(Clone, Copy)]
struct Point {
    lab: Lab,
    w: f32,
}

/// Chooses a palette for the colours in `hist`. Returns an empty palette
/// for an empty histogram. `exact` in the result says whether every colour
/// of the histogram is in the palette.
pub fn quantize(hist: &Histogram, options: &QuantizeOptions, srgb: &Srgb) -> (Palette, bool) {
    let k = options.max_colors.clamp(1, 256);
    let entries = hist.entries();
    if entries.is_empty() {
        return (Palette::new(&[], srgb), true);
    }
    if hist.shift() == 0 && entries.len() <= k {
        let mut colors: Vec<[u8; 3]> = entries
            .iter()
            .map(|e| [(e.key >> 16) as u8, (e.key >> 8) as u8, e.key as u8])
            .collect();
        sort_by_key(&mut colors, rgb_key);
        return (Palette::new(&colors, srgb), true);
    }
    let mut points: Vec<Point> = entries
        .iter()
        .map(|e| Point {
            lab: srgb.lab_f(e.mean()),
            w: e.count as f32,
        })
        .collect();
    let centroids = if points.len() <= k {
        points.iter().map(|p| p.lab).collect()
    } else {
        let initial = split_boxes(&mut points, k, options.all_axes());
        kmeans(&points, initial, options.kmeans_iterations())
    };
    (finish(&centroids, srgb), false)
}

/// Centroids to an 8-bit palette, merging entries that round to the same
/// colour.
fn finish(centroids: &[Lab], srgb: &Srgb) -> Palette {
    let mut colors: Vec<[u8; 3]> = centroids.iter().map(|&c| lab_to_srgb(c)).collect();
    sort_by_key(&mut colors, rgb_key);
    colors.dedup();
    Palette::new(&colors, srgb)
}

#[derive(Clone, Copy)]
struct Moments {
    w: f64,
    s: [f64; 3],
    q: f64,
}

impl Moments {
    const ZERO: Moments = Moments {
        w: 0.0,
        s: [0.0; 3],
        q: 0.0,
    };

    #[inline(always)]
    fn add(&mut self, p: &Point) {
        let w = p.w as f64;
        let l = [p.lab[0] as f64, p.lab[1] as f64, p.lab[2] as f64];
        self.w += w;
        for c in 0..3 {
            self.s[c] += w * l[c];
        }
        self.q += w * (l[0] * l[0] + l[1] * l[1] + l[2] * l[2]);
    }

    fn sub(&self, o: &Moments) -> Moments {
        Moments {
            w: self.w - o.w,
            s: [self.s[0] - o.s[0], self.s[1] - o.s[1], self.s[2] - o.s[2]],
            q: self.q - o.q,
        }
    }

    /// Weighted squared error around the mean.
    fn sse(&self) -> f64 {
        if self.w <= 0.0 {
            return 0.0;
        }
        let s2 = self.s[0] * self.s[0] + self.s[1] * self.s[1] + self.s[2] * self.s[2];
        (self.q - s2 / self.w).max(0.0)
    }

    fn mean(&self) -> Lab {
        let w = self.w.max(1e-12);
        [
            (self.s[0] / w) as f32,
            (self.s[1] / w) as f32,
            (self.s[2] / w) as f32,
        ]
    }
}

fn moments(points: &[Point]) -> Moments {
    let mut m = Moments::ZERO;
    for p in points {
        m.add(p);
    }
    m
}

struct Cell {
    start: usize,
    end: usize,
    m: Moments,
}

/// The best cut of `points` (already sorted along an axis): the index that
/// minimises the summed error of both sides, and that sum.
fn best_cut(points: &[Point], total: &Moments) -> (usize, f64) {
    let mut left = Moments::ZERO;
    let mut best = (0, f64::INFINITY);
    for i in 0..points.len() - 1 {
        left.add(&points[i]);
        // Equal values cannot be separated: only cut between distinct ones.
        if points[i].lab == points[i + 1].lab {
            continue;
        }
        let e = left.sse() + total.sub(&left).sse();
        if e < best.1 {
            best = (i + 1, e);
        }
    }
    best
}

fn sort_axis(points: &mut [Point], axis: usize) {
    sort_by_key(points, |p| f32_key(p.lab[axis]));
}

fn rgb_key(c: &[u8; 3]) -> u32 {
    (c[0] as u32) << 16 | (c[1] as u32) << 8 | c[2] as u32
}

fn split_boxes(points: &mut [Point], k: usize, all_axes: bool) -> Vec<Lab> {
    let mut cells = vec![Cell {
        start: 0,
        end: points.len(),
        m: moments(points),
    }];
    // Cells that cannot be split (one colour) are skipped from then on.
    let mut done = vec![false];
    while cells.len() < k {
        let mut pick = None;
        let mut worst = 0.0;
        for (i, c) in cells.iter().enumerate() {
            if !done[i] && c.end - c.start > 1 && c.m.sse() > worst {
                worst = c.m.sse();
                pick = Some(i);
            }
        }
        let Some(i) = pick else { break };
        let (start, end) = (cells[i].start, cells[i].end);
        let m = cells[i].m;
        let slice = &mut points[start..end];
        let axes: &[usize] = if all_axes {
            &[0, 1, 2]
        } else {
            // The axis with the largest variance.
            let mut var = [0.0f64; 3];
            let mean = m.mean();
            for p in slice.iter() {
                for c in 0..3 {
                    let d = (p.lab[c] - mean[c]) as f64;
                    var[c] += p.w as f64 * d * d;
                }
            }
            let a = if var[0] >= var[1] && var[0] >= var[2] {
                0
            } else if var[1] >= var[2] {
                1
            } else {
                2
            };
            &[[0usize], [1], [2]][a]
        };
        let mut best = (usize::MAX, 0usize, f64::INFINITY);
        for &axis in axes {
            sort_axis(slice, axis);
            let (cut, e) = best_cut(slice, &m);
            if cut > 0 && e < best.2 {
                best = (axis, cut, e);
            }
        }
        if best.0 == usize::MAX {
            done[i] = true;
            continue;
        }
        if axes.len() > 1 && best.0 != axes[axes.len() - 1] {
            sort_axis(slice, best.0);
        }
        let cut = start + best.1;
        let left = moments(&points[start..cut]);
        let right = m.sub(&left);
        cells[i] = Cell {
            start,
            end: cut,
            m: left,
        };
        cells.push(Cell {
            start: cut,
            end,
            m: right,
        });
        done.push(false);
    }
    cells.iter().map(|c| c.m.mean()).collect()
}

fn kmeans(points: &[Point], mut centroids: Vec<Lab>, iterations: usize) -> Vec<Lab> {
    if iterations == 0 {
        return centroids;
    }
    let k = centroids.len();
    let mut assign = vec![0u16; points.len()];
    // Start each point from its nearest initial centroid (exact).
    let mut prev_error = f64::INFINITY;
    let zero_rgb = vec![[0u8; 3]; k];
    for iteration in 0..iterations {
        let search = Palette::from_parts(zero_rgb.clone(), centroids.clone());
        let mut sums = vec![Moments::ZERO; k];
        let mut error = 0.0f64;
        let mut errors: Vec<f32> = Vec::with_capacity(points.len());
        for (i, p) in points.iter().enumerate() {
            let guess = if iteration == 0 {
                0
            } else {
                assign[i] as usize
            };
            let (j, d) = search.nearest(p.lab, guess);
            assign[i] = j as u16;
            sums[j].add(p);
            let e = p.w * d;
            error += e as f64;
            errors.push(e);
        }
        // Empty entries move to the colours served worst.
        let empty: Vec<usize> = (0..k).filter(|&j| sums[j].w <= 0.0).collect();
        for &slot in &empty {
            // The point served worst so far takes the empty entry.
            let mut worst = (0, -1.0f32);
            for (i, &e) in errors.iter().enumerate() {
                if e > worst.1 {
                    worst = (i, e);
                }
            }
            centroids[slot] = points[worst.0].lab;
            errors[worst.0] = -1.0;
        }
        for j in 0..k {
            if sums[j].w > 0.0 {
                centroids[j] = sums[j].mean();
            }
        }
        if empty.is_empty() && prev_error - error <= prev_error * 1e-4 {
            break;
        }
        prev_error = error;
    }
    centroids
}

/// The weighted mean squared Oklab error of a palette over a histogram
/// (for tests and tuning).
pub fn histogram_error(hist: &Histogram, palette: &Palette, srgb: &Srgb) -> f64 {
    let mut sum = 0.0;
    let mut n = 0.0;
    let mut guess = 0;
    for e in hist.entries() {
        let q = srgb.lab_f(e.mean());
        let (j, d) = palette.nearest(q, guess);
        guess = j;
        sum += d as f64 * e.count as f64;
        n += e.count as f64;
    }
    if n > 0.0 { sum / n } else { 0.0 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::dist2;

    fn nearest_lab(c: &[Lab], q: Lab) -> usize {
        let mut best = (0, f32::INFINITY);
        for (i, &x) in c.iter().enumerate() {
            let d = dist2(q, x);
            if d < best.1 {
                best = (i, d);
            }
        }
        best.0
    }

    fn gradient_hist() -> Histogram {
        let mut h = Histogram::default();
        let mut px = Vec::new();
        for y in 0..64u32 {
            for x in 0..256u32 {
                px.extend_from_slice(&[x as u8, (y * 4) as u8, ((x + y) / 2) as u8, 255]);
            }
        }
        h.add_rgba(&px, 1);
        h
    }

    #[test]
    fn few_colours_are_exact() {
        let srgb = Srgb::new();
        let mut h = Histogram::default();
        h.add_rgba(&[1, 2, 3, 255, 4, 5, 6, 255, 1, 2, 3, 255], 1);
        let (p, exact) = quantize(&h, &QuantizeOptions::default(), &srgb);
        assert!(exact);
        assert_eq!(p.colors(), &[[1, 2, 3], [4, 5, 6]]);
    }

    #[test]
    fn respects_the_colour_count_and_refining_helps() {
        let srgb = Srgb::new();
        let h = gradient_hist();
        let mut last = f64::INFINITY;
        for speed in [10u8, 4, 1] {
            for k in [2usize, 16, 255] {
                let (p, exact) = quantize(
                    &h,
                    &QuantizeOptions {
                        max_colors: k,
                        speed,
                    },
                    &srgb,
                );
                assert!(
                    !exact && p.len() <= k && p.len() >= k.min(2),
                    "k {k} got {}",
                    p.len()
                );
            }
            let (p, _) = quantize(
                &h,
                &QuantizeOptions {
                    max_colors: 64,
                    speed,
                },
                &srgb,
            );
            let e = histogram_error(&h, &p, &srgb);
            assert!(e <= last * 1.0001, "speed {speed}: error {e} after {last}");
            last = e;
        }
    }

    #[test]
    fn single_colour() {
        let srgb = Srgb::new();
        let mut h = Histogram::default();
        h.add_rgba(&[9, 9, 9, 255].repeat(100), 1);
        let (p, _) = quantize(
            &h,
            &QuantizeOptions {
                max_colors: 256,
                speed: 1,
            },
            &srgb,
        );
        assert_eq!(p.colors(), &[[9, 9, 9]]);
        assert!(nearest_lab(p.labs(), p.labs()[0]) == 0);
    }
}
