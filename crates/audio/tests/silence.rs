//! Silence detection on synthetic programme: tones, gaps of known lengths,
//! a noise floor.

mod common;
use audio::{LevelMeter, find_silences, levels};
use common::*;

/// Half a second of tone, then for each gap that much floor noise and
/// another half second of tone. Returns the signal and the gaps (seconds).
fn gappy(rate: f64, gaps: &[f64], floor_db: f64) -> (Vec<f32>, Vec<(f64, f64)>) {
    let floor = amp(floor_db) as f32;
    let tone = sine(rate, 300.0, 0.5, 0.0, 0.5);
    let mut out: Vec<f32> = tone.clone();
    let mut truth = Vec::new();
    for (k, &g) in gaps.iter().enumerate() {
        let start = out.len() as f64 / rate;
        let n = (g * rate) as usize;
        out.extend(noise(n, k as u32 + 1).iter().map(|v| v * floor * 2.0));
        truth.push((start, start + n as f64 / rate));
        out.extend_from_slice(&tone);
    }
    (out, truth)
}

#[test]
fn finds_the_long_gaps_only() {
    let rate = 44100.0;
    let (x, truth) = gappy(rate, &[0.2, 1.0, 0.6, 2.0], -60.0);
    let hop = 441;
    let l = levels(&[&x], hop);
    let min = (0.5 * rate) as u64;
    let spans = find_silences(&l, hop, x.len() as u64, -40.0, min, 0);
    assert_eq!(spans.len(), 3, "{spans:?}");
    for (s, t) in spans.iter().zip(truth.iter().skip(1)) {
        let a = s.0 as f64 / rate;
        let b = s.1 as f64 / rate;
        assert!(
            (a - t.0).abs() < 0.02 && (b - t.1).abs() < 0.02,
            "{a:.3}-{b:.3} vs {:.3}-{:.3}",
            t.0,
            t.1
        );
    }
    // Padding shrinks each span by that much on both sides.
    let pad = (0.1 * rate) as u64;
    let padded = find_silences(&l, hop, x.len() as u64, -40.0, min, pad);
    assert_eq!(padded.len(), spans.len());
    for (p, s) in padded.iter().zip(&spans) {
        assert_eq!(p.0, s.0 + pad);
        assert_eq!(p.1, s.1 - pad);
    }
}

#[test]
fn a_higher_threshold_than_the_floor_is_needed() {
    let rate = 44100.0;
    let (x, _) = gappy(rate, &[1.0], -30.0);
    let l = levels(&[&x], 441);
    // Floor around -34 dBFS RMS: a -40 dB threshold finds nothing, -20 finds the gap.
    assert!(find_silences(&l, 441, x.len() as u64, -40.0, 22050, 0).is_empty());
    assert_eq!(
        find_silences(&l, 441, x.len() as u64, -20.0, 22050, 0).len(),
        1
    );
}

#[test]
fn streaming_levels_match() {
    let (x, _) = gappy(48000.0, &[0.3, 0.7], -70.0);
    let whole = levels(&[&x, &x], 480);
    let mut m = LevelMeter::new(2, 480);
    for part in x.chunks(1234) {
        m.push(&[part, part]);
    }
    assert_eq!(m.finish(), whole);
}
