//! The symbologies. Each reads one direction of one scan line's runs
//! ([`crate::scan::Runs`]: light first, bars at odd indices) and reports
//! what it found as [`Hit`]s.

pub(crate) mod codabar;
pub(crate) mod code128;
pub(crate) mod code39;
pub(crate) mod itf;
pub(crate) mod upcean;

#[cfg(any(test, feature = "testkit"))]
pub(crate) use {
    codabar as codabar_tables, code39 as code39_tables, code128 as code128_tables,
    itf as itf_tables, upcean as upcean_tables,
};

use crate::scan::Runs;
use crate::{Format, Formats};
use alloc::vec::Vec;

/// One symbol read on one line: the runs `start..end` (guards included).
#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub format: Format,
    pub bytes: Vec<u8>,
    pub gs1: bool,
    pub start: usize,
    pub end: usize,
}

/// Runs every enabled symbology over `runs`.
pub fn decode(runs: &Runs, formats: Formats, hits: &mut Vec<Hit>) {
    let w = &runs.w[..];
    if formats.any_upc_ean() {
        upcean::decode(w, formats, hits);
    }
    if formats.contains(Format::Code128) {
        code128::decode(w, hits);
    }
    if formats.contains(Format::Code39) {
        code39::decode(w, hits);
    }
    if formats.contains(Format::Itf) {
        itf::decode(w, hits);
    }
    if formats.contains(Format::Codabar) {
        codabar::decode(w, hits);
    }
}

/// How far measured widths are from a pattern of module counts, after
/// scaling them to the pattern's total: half the sum of the element
/// differences plus the sum of the differences of adjacent pairs. The pairs
/// (edge-to-similar-edge distances, a bar and the space beside it) do not
/// change when every bar prints or blurs wider by the same amount, so they
/// carry most of the weight; the elements alone tell apart the few patterns
/// whose pairs are equal (EAN's 1 and 7, 2 and 8).
#[inline]
fn pattern_cost(w: &[f32], pattern: &[u8], total: f32) -> f32 {
    let sum: f32 = w.iter().sum();
    if sum <= 0.0 {
        return f32::MAX;
    }
    let scale = total / sum;
    let mut plain = 0.0;
    let mut pairs = 0.0;
    let mut prev = (0.0f32, 0.0f32);
    for (k, (&x, &p)) in w.iter().zip(pattern).enumerate() {
        let n = x * scale;
        let p = p as f32;
        plain += (n - p).abs();
        if k > 0 {
            pairs += ((n + prev.0) - (p + prev.1)).abs();
        }
        prev = (n, p);
    }
    0.5 * plain + pairs
}

/// The best of `patterns` for `w`, with its cost, if under `max_cost`.
fn best_pattern<const N: usize>(
    w: &[f32],
    patterns: &[[u8; N]],
    total: f32,
    max_cost: f32,
) -> Option<(usize, f32)> {
    let mut best = (usize::MAX, max_cost);
    for (i, p) in patterns.iter().enumerate() {
        let c = pattern_cost(w, p, total);
        if c < best.1 {
            best = (i, c);
        }
    }
    (best.0 != usize::MAX).then_some(best)
}

/// Classifies `w` as narrow and wide elements when exactly `wide` of them
/// are wide: the `wide` largest, if they are clearly larger than the rest
/// (by 1.4 times; nominal ratios are 2 to 3). Returns the mask, first
/// element in the highest bit, and the mean narrow width.
fn wide_narrow(w: &[f32], wide: usize) -> Option<(u16, f32)> {
    let n = w.len();
    debug_assert!(n <= 16 && wide < n);
    let mut order = [0usize; 16];
    for (i, o) in order.iter_mut().enumerate().take(n) {
        *o = i;
    }
    order[..n].sort_unstable_by(|&a, &b| {
        w[b].partial_cmp(&w[a])
            .unwrap_or(core::cmp::Ordering::Equal)
    });
    let smallest_wide = w[order[wide - 1]];
    let largest_narrow = w[order[wide]];
    if smallest_wide < 1.4 * largest_narrow {
        return None;
    }
    let mut mask = 0u16;
    for &i in &order[..wide] {
        mask |= 1 << (n - 1 - i);
    }
    let narrow: f32 = order[wide..n].iter().map(|&i| w[i]).sum::<f32>() / (n - wide) as f32;
    Some((mask, narrow))
}

/// The best of `patterns` (bit set = wide, first element in the highest of
/// `w.len()` bits) for `w`, whose first element is a bar. Bars and spaces
/// each get their own narrow and wide width, so print gain (bars wider and
/// spaces narrower, or the reverse, by any amount) does not move an element
/// from one class to the other. A pattern fits when, within each of bars
/// and spaces, every wide element is at least 1.3 times every narrow one,
/// and each kind's wide is wider than the other kind's narrow; of
/// those that fit, the one whose groups are tightest wins.
fn classify(w: &[f32], patterns: &[u16]) -> Option<usize> {
    let n = w.len();
    let mut best = (f32::MAX, usize::MAX);
    for (index, &p) in patterns.iter().enumerate() {
        // [bars, spaces] x [narrow, wide]: sum, count, min, max.
        let mut sum = [[0.0f32; 2]; 2];
        let mut count = [[0u32; 2]; 2];
        let mut min = [[f32::MAX; 2]; 2];
        let mut max = [[0.0f32; 2]; 2];
        for (k, &x) in w.iter().enumerate() {
            let kind = k % 2;
            let wide = (p >> (n - 1 - k) & 1) as usize;
            sum[kind][wide] += x;
            count[kind][wide] += 1;
            min[kind][wide] = min[kind][wide].min(x);
            max[kind][wide] = max[kind][wide].max(x);
        }
        let mut fits = true;
        let mut mean = [[0.0f32; 2]; 2];
        for kind in 0..2 {
            for wide in 0..2 {
                if count[kind][wide] > 0 {
                    mean[kind][wide] = sum[kind][wide] / count[kind][wide] as f32;
                }
            }
            if count[kind][0] > 0 && count[kind][1] > 0 && min[kind][1] < 1.3 * max[kind][0] {
                fits = false;
            }
        }
        for kind in 0..2 {
            let other = 1 - kind;
            if count[kind][1] > 0 && count[other][0] > 0 && mean[kind][1] < mean[other][0] {
                fits = false;
            }
            // A class with no wide element must not hold one: its largest
            // stays below the other class's wide.
            if count[kind][1] == 0 && count[other][1] > 0 && max[kind][0] > 0.85 * mean[other][1] {
                fits = false;
            }
        }
        if !fits {
            continue;
        }
        let mut spread = 0.0;
        for (k, &x) in w.iter().enumerate() {
            let wide = (p >> (n - 1 - k) & 1) as usize;
            let m = mean[k % 2][wide];
            spread += ((x - m) / m) * ((x - m) / m);
        }
        if spread < best.0 {
            best = (spread, index);
        }
    }
    (best.1 != usize::MAX && best.0 < 0.15 * n as f32).then_some(best.1)
}

/// Whether two widths are within `ratio` of each other.
#[inline]
fn similar(a: f32, b: f32, ratio: f32) -> bool {
    a <= b * ratio && b <= a * ratio
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn all_distinct<T: PartialEq>(items: &[T]) -> bool {
        items
            .iter()
            .enumerate()
            .all(|(i, a)| items[i + 1..].iter().all(|b| a != b))
    }

    #[test]
    fn cost_is_zero_for_an_exact_pattern_at_any_scale() {
        assert!(pattern_cost(&[6.0, 4.0, 2.0, 2.0], &[3, 2, 1, 1], 7.0) < 1e-5);
    }

    #[test]
    fn pairs_forgive_uniform_spread() {
        // Bars 0.4 module wider, spaces 0.4 narrower.
        let spread = pattern_cost(&[2.6, 2.4, 0.6, 1.4], &[3, 2, 1, 1], 7.0);
        let wrong = pattern_cost(&[2.0, 2.0, 2.0, 1.0], &[3, 2, 1, 1], 7.0);
        assert!(spread < wrong, "{spread} {wrong}");
    }

    #[test]
    fn classification_survives_heavy_print_gain() {
        // 2 of 5, bars 0.6 narrower than nominal: narrow 0.4, wide 1.9,
        // spaces 1.6 and 3.1 (ratio 2.5).
        let patterns = [0b00110u16, 0b10001, 0b01001, 0b11000, 0b00101];
        // Pattern 0b01001 as bar, space, bar, space, bar.
        let w = [0.4, 3.1, 0.4, 1.6, 1.9];
        assert_eq!(classify(&w, &patterns), Some(2));
    }

    #[test]
    fn wide_narrow_classification() {
        assert_eq!(
            wide_narrow(&[1.0, 1.1, 2.6, 0.9, 2.4], 2).map(|r| r.0),
            Some(0b00101)
        );
        assert_eq!(wide_narrow(&[1.0, 1.1, 1.2, 0.9, 1.3], 2), None);
    }
}
