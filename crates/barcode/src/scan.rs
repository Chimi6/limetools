//! Scan lines: sampling a line of the image and turning it into bar and
//! space widths.
//!
//! The line is sampled every pixel along its length, each sample the mean
//! of three taken one pixel apart across the line (along the bars, where
//! the signal does not change), which lowers noise by √3 and, from the
//! three samples' second difference, measures that noise.
//!
//! Edges are found by a zigzag with a varying threshold, which is 1D
//! persistence: a light-dark-light swing becomes a bar only if it rises
//! and falls by more than the threshold at that point, which is the larger
//! of four times the line's noise and a tenth of the contrast within about
//! 40 samples (three tenths in a second reading of a line that read
//! nothing, which drops faint marks across wide elements). So a faint bar beside a strong one survives where the light is
//! poor, noise does not split a wide bar, and no global binarisation is
//! needed. Each edge is put where the profile crosses the level halfway
//! between the light and dark envelopes around it (kept within the middle
//! half of its own step), to a fraction of a pixel: a local threshold per
//! edge, which follows uneven lighting and keeps blurred narrow elements
//! (whose extremes never reach full black or white) close to their true
//! widths.

use crate::image::Gray;
use alloc::vec::Vec;

/// A straight line across the image, sampled at `start + k * dir` for
/// `k` in `0..len`.
#[derive(Clone, Copy, Debug)]
pub struct Line {
    pub x: f32,
    pub y: f32,
    pub dx: f32,
    pub dy: f32,
    pub len: usize,
    /// The line starts (ends) on the image's border: what lies beyond is
    /// unknown and taken as quiet zone, so a code cropped tight to the
    /// edge of a picture still reads.
    pub open_start: bool,
    pub open_end: bool,
    /// How far either side of the line, in pixels, the two outer samples
    /// of each point are taken.
    pub across: f32,
}

impl Line {
    /// The line through `(x, y)` along the unit vector `(dx, dy)`, clipped to
    /// the image's pixel centres, or `None` if it misses or is too short.
    #[allow(clippy::too_many_arguments)]
    pub fn clipped(
        cx: f32,
        cy: f32,
        dx: f32,
        dy: f32,
        from: f32,
        to: f32,
        width: usize,
        height: usize,
    ) -> Option<Line> {
        // Liang-Barsky against [0.5, w - 0.5] x [0.5, h - 0.5].
        let (mut t0, mut t1) = (from, to);
        let lo_x = 0.5;
        let hi_x = width as f32 - 0.5;
        let lo_y = 0.5;
        let hi_y = height as f32 - 0.5;
        for (p, q) in [
            (-dx, cx - lo_x),
            (dx, hi_x - cx),
            (-dy, cy - lo_y),
            (dy, hi_y - cy),
        ] {
            if p.abs() < 1e-9 {
                if q < 0.0 {
                    return None;
                }
            } else {
                let r = q / p;
                if p < 0.0 {
                    t0 = t0.max(r);
                } else {
                    t1 = t1.min(r);
                }
            }
        }
        if t1 - t0 < 16.0 || t0 > t1 {
            return None;
        }
        Some(Line {
            x: cx + dx * t0,
            y: cy + dy * t0,
            dx,
            dy,
            len: (t1 - t0) as usize + 1,
            open_start: t0 > from,
            open_end: t1 < to,
            across: 1.0,
        })
    }

    pub fn point(&self, at: f32) -> crate::Point {
        crate::Point {
            x: self.x + self.dx * at,
            y: self.y + self.dy * at,
        }
    }
}

/// Bar and space widths along a line, in one reading direction.
///
/// `w[0]` is always light (a zero width if the line began on a bar), so
/// bars are at odd indices. Run `i` lies between `pos[i]` and `pos[i + 1]`,
/// distances along the line from its start; in the reverse direction these
/// decrease.
#[derive(Default)]
pub struct Runs {
    pub w: Vec<f32>,
    pub pos: Vec<f32>,
}

impl Runs {
    fn clear(&mut self) {
        self.w.clear();
        self.pos.clear();
    }
}

/// Buffers reused from line to line and frame to frame.
#[derive(Default)]
pub struct Workspace {
    profile: Vec<f32>,
    noise: Vec<f32>,
    threshold: Vec<f32>,
    extrema: Vec<(usize, bool)>,
    edges: Vec<f32>,
    reversed: Vec<f32>,
    pub forward: Runs,
    pub backward: Runs,
}

impl Workspace {
    /// Samples `line` and fills `forward` and `backward` with its runs.
    /// Returns false when the line has too few edges to hold a barcode.
    pub fn read_line(&mut self, img: &Gray, line: &Line) -> bool {
        self.sample(img, line);
        self.find_edges(0.1);
        if self.edges.len() < 12 {
            return false;
        }
        self.build_runs(line);
        true
    }

    /// The same line again with only the swings of at least `relative` of
    /// the local contrast kept: the second reading for a line whose first
    /// read nothing, which drops faint specks and scratches across wide
    /// elements (and with them, blurred narrow ones, which the first
    /// reading kept).
    pub fn reread(&mut self, line: &Line, relative: f32) -> bool {
        self.find_edges(relative);
        if self.edges.len() < 12 {
            return false;
        }
        self.build_runs(line);
        true
    }

    fn sample(&mut self, img: &Gray, line: &Line) {
        let n = line.len;
        self.profile.clear();
        self.noise.clear();
        // Across the line, `across` pixels either side.
        let (nx, ny) = (-line.dy * line.across, line.dx * line.across);
        for k in 0..n {
            let px = line.x + line.dx * k as f32;
            let py = line.y + line.dy * k as f32;
            let a = img.sample(px - nx, py - ny);
            let b = img.sample(px, py);
            let c = img.sample(px + nx, py + ny);
            self.profile.push((a + b + c) * (1.0 / 3.0));
            self.noise.push((a - 2.0 * b + c).abs());
        }
    }

    fn find_edges(&mut self, relative: f32) {
        let p = &self.profile;
        let n = p.len();
        self.extrema.clear();
        self.edges.clear();
        if n < 16 {
            return;
        }
        // The noise of one sample is the median absolute second difference
        // across the line over 0.6745 * √6; the profile averages three.
        let mid = n / 2;
        let (_, median, _) = self.noise.select_nth_unstable_by(mid, |a, b| {
            a.partial_cmp(b).unwrap_or(core::cmp::Ordering::Equal)
        });
        let sigma = *median / 1.652 / 1.732;
        let floor = (4.0 * sigma).max(2.5);

        // Contrast in blocks of 16 samples, over five blocks around each.
        const BLOCK: usize = 16;
        let blocks = n.div_ceil(BLOCK);
        self.threshold.clear();
        let mut lo = Vec::with_capacity(blocks);
        let mut hi = Vec::with_capacity(blocks);
        for chunk in p.chunks(BLOCK) {
            let (mut a, mut b) = (f32::MAX, f32::MIN);
            for &v in chunk {
                a = a.min(v);
                b = b.max(v);
            }
            lo.push(a);
            hi.push(b);
        }
        for i in 0..blocks {
            let from = i.saturating_sub(2);
            let to = (i + 3).min(blocks);
            let a = lo[from..to].iter().copied().fold(f32::MAX, f32::min);
            let b = hi[from..to].iter().copied().fold(f32::MIN, f32::max);
            self.threshold.push(floor.max(relative * (b - a)));
        }

        // The zigzag: an extreme is confirmed once the profile has moved
        // away from it by the threshold.
        let t = &self.threshold;
        let mut dir = 0i8;
        let (mut hi_v, mut hi_at, mut lo_v, mut lo_at) = (p[0], 0, p[0], 0);
        for (k, &v) in p.iter().enumerate().skip(1) {
            let th = t[k / BLOCK];
            match dir {
                0 => {
                    if v > hi_v {
                        hi_v = v;
                        hi_at = k;
                    }
                    if v < lo_v {
                        lo_v = v;
                        lo_at = k;
                    }
                    if hi_v - v >= th && hi_at < k {
                        self.extrema.push((hi_at, true));
                        dir = -1;
                        lo_v = v;
                        lo_at = k;
                    } else if v - lo_v >= th && lo_at < k {
                        self.extrema.push((lo_at, false));
                        dir = 1;
                        hi_v = v;
                        hi_at = k;
                    }
                }
                1 => {
                    if v > hi_v {
                        hi_v = v;
                        hi_at = k;
                    } else if hi_v - v >= th {
                        self.extrema.push((hi_at, true));
                        dir = -1;
                        lo_v = v;
                        lo_at = k;
                    }
                }
                _ => {
                    if v < lo_v {
                        lo_v = v;
                        lo_at = k;
                    } else if v - lo_v >= th {
                        self.extrema.push((lo_at, false));
                        dir = 1;
                        hi_v = v;
                        hi_at = k;
                    }
                }
            }
        }
        // The extreme being followed when the line ended counts if it
        // differs enough from the last confirmed one (a bar ending into a
        // quiet zone that runs to the end of the line).
        if let Some(&(last, _)) = self.extrema.last() {
            let th = t[(n - 1) / BLOCK];
            if dir == 1 && hi_v - p[last] >= th && hi_at > last {
                self.extrema.push((hi_at, true));
            } else if dir == -1 && p[last] - lo_v >= th && lo_at > last {
                self.extrema.push((lo_at, false));
            }
        }

        // Each edge where the profile crosses halfway between its two
        // extremes; where noise makes it cross more than once, the steepest
        // crossing.
        let ext = &self.extrema;
        for k in 0..ext.len().saturating_sub(1) {
            let (a, _) = ext[k];
            let (b, _) = ext[k + 1];
            // The level halfway between the light and dark envelopes (the
            // lightest and darkest extremes within three either side), kept
            // inside the middle half of the step: so a blurred narrow
            // element, whose extreme falls short of the envelope, is cut
            // near its true width rather than at half its own depth.
            let from = k.saturating_sub(3);
            let to = (k + 5).min(ext.len());
            let (mut env_hi, mut env_lo) = (f32::MIN, f32::MAX);
            for &(i, is_max) in &ext[from..to] {
                if is_max {
                    env_hi = env_hi.max(p[i]);
                } else {
                    env_lo = env_lo.min(p[i]);
                }
            }
            let (lo, hi) = (p[a].min(p[b]), p[a].max(p[b]));
            let step = hi - lo;
            let level =
                crate::math::clamp(0.5 * (env_hi + env_lo), lo + 0.25 * step, hi - 0.25 * step);
            let mut best = a as f32 + 0.5 * (b - a) as f32;
            let mut steepest = -1.0f32;
            for j in a..b {
                let (u, v) = (p[j], p[j + 1]);
                if (u - level) * (v - level) <= 0.0 && u != v {
                    let step = (v - u).abs();
                    if step > steepest {
                        steepest = step;
                        best = j as f32 + (level - u) / (v - u);
                    }
                }
            }
            self.edges.push(best);
        }
    }

    /// The runs of the last reading with light and dark swapped: a code
    /// printed light on dark (on a dark package, a phone screen in dark
    /// mode) reads as an ordinary one.
    pub fn invert(&mut self, line: &Line) -> bool {
        if self.edges.len() < 12 {
            return false;
        }
        self.build_runs_as(line, true);
        true
    }

    fn build_runs(&mut self, line: &Line) {
        self.build_runs_as(line, false);
    }

    fn build_runs_as(&mut self, line: &Line, inverted: bool) {
        let end = (line.len - 1) as f32;
        let first_light = self.extrema[0].1 != inverted;
        let last_light = (self.edges.len() % 2 == 0) == first_light;
        fill(
            &mut self.forward,
            &self.edges,
            0.0,
            end,
            first_light,
            last_light,
            line.open_start,
            line.open_end,
        );
        self.reversed.clear();
        self.reversed.extend(self.edges.iter().rev());
        fill(
            &mut self.backward,
            &self.reversed,
            end,
            0.0,
            last_light,
            first_light,
            line.open_end,
            line.open_start,
        );
    }
}

/// Width given to a quiet zone that runs off the image.
const OPEN: f32 = 1.0e6;

/// Runs between `start`, the `edges` and `end` (in reading order; `pos`
/// may decrease), beginning with a light run (empty if the line began on a
/// bar) and ending with one (likewise), so every bar has a run on each
/// side. A light run at an open end is as wide as [`OPEN`].
#[allow(clippy::too_many_arguments)]
fn fill(
    runs: &mut Runs,
    edges: &[f32],
    start: f32,
    end: f32,
    first_light: bool,
    last_light: bool,
    open_start: bool,
    open_end: bool,
) {
    runs.clear();
    runs.pos.push(start);
    if !first_light {
        runs.pos.push(start);
    }
    runs.pos.extend_from_slice(edges);
    if !last_light {
        runs.pos.push(end);
    }
    runs.pos.push(end);
    for i in 0..runs.pos.len() - 1 {
        runs.w.push((runs.pos[i + 1] - runs.pos[i]).abs());
    }
    if open_start {
        runs.w[0] = OPEN;
    }
    if open_end {
        let last = runs.w.len() - 1;
        runs.w[last] = OPEN;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn runs_of(profile: &[u8]) -> (Vec<f32>, Vec<f32>) {
        // A 3-pixel-tall image whose middle row is the profile.
        let w = profile.len();
        let mut data = Vec::new();
        for _ in 0..3 {
            data.extend_from_slice(profile);
        }
        let img = Gray {
            data: &data,
            width: w,
            height: 3,
        };
        let line = Line {
            x: 0.5,
            y: 1.5,
            dx: 1.0,
            dy: 0.0,
            len: w,
            open_start: false,
            open_end: false,
            across: 1.0,
        };
        let mut ws = Workspace::default();
        assert!(ws.read_line(&img, &line));
        (ws.forward.w.clone(), ws.backward.w.clone())
    }

    #[test]
    fn widths_of_a_clean_pattern() {
        // 10 light, then bars and spaces of 2, 4, 2, 6, ... pixels.
        let widths = [10usize, 2, 4, 2, 6, 4, 2, 2, 2, 6, 4, 2, 2, 2, 10];
        let mut profile = Vec::new();
        for (i, &w) in widths.iter().enumerate() {
            let v = if i % 2 == 0 { 220 } else { 30 };
            profile.extend(core::iter::repeat_n(v, w));
        }
        let (fw, bw) = runs_of(&profile);
        assert_eq!(fw.len(), widths.len());
        for (got, &want) in fw[1..fw.len() - 1].iter().zip(&widths[1..widths.len() - 1]) {
            assert!((got - want as f32).abs() < 0.01, "{fw:?}");
        }
        let mut rev = bw.clone();
        rev.reverse();
        for (a, b) in rev.iter().zip(&fw) {
            assert!((a - b).abs() < 0.01);
        }
    }

    #[test]
    fn line_starting_on_a_bar_begins_with_an_empty_space() {
        let mut profile = Vec::new();
        for (i, &w) in [3usize, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3]
            .iter()
            .enumerate()
        {
            profile.extend(core::iter::repeat_n(if i % 2 == 0 { 10 } else { 200 }, w));
        }
        let (fw, _) = runs_of(&profile);
        assert_eq!(fw[0], 0.0);
        assert!((fw[2] - 3.0).abs() < 0.01, "{fw:?}");
    }

    #[test]
    fn clipping() {
        let l = Line::clipped(50.0, 50.0, 1.0, 0.0, -1000.0, 1000.0, 100, 100).unwrap();
        assert_eq!((l.x, l.y), (0.5, 50.0));
        assert_eq!(l.len, 100);
        assert!(Line::clipped(50.0, 150.0, 1.0, 0.0, -1000.0, 1000.0, 100, 100).is_none());
    }
}
