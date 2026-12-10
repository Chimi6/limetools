//! Time-stretch and pitch shift: exact durations, pitch kept (or moved by
//! exactly the ratio asked), transients neither lost nor doubled, stereo
//! kept, streaming chunk-invariant, edge cases.

mod common;
use audio::{Method, Stretcher, stretch::stretch};
use common::*;

const METHODS: [Method; 2] = [Method::Wsola, Method::Vocoder];
const SPEEDS: [f64; 7] = [0.25, 0.5, 0.75, 1.0, 1.5, 2.0, 4.0];

#[test]
fn durations_are_exact() {
    for m in METHODS {
        for &speed in &SPEEDS {
            for n in [0usize, 1, 100, 4410, 44101] {
                let x = sine(44100.0, 440.0, 0.5, 0.0, n as f64 / 44100.0);
                let y = stretch(&[&x[..]], 44100.0, speed, 1.0, m);
                assert_eq!(
                    y[0].len(),
                    (n as f64 / speed).round() as usize,
                    "{m:?} {speed} n={n}"
                );
            }
        }
    }
}

#[test]
fn pitch_is_preserved() {
    let rate = 44100.0;
    let x = sine(rate, 440.0, 0.5, 0.0, 4.0);
    for m in METHODS {
        for &speed in &SPEEDS {
            let y = stretch(&[&x[..]], rate, speed, 1.0, m).remove(0);
            let mid = &y[y.len() / 4..3 * y.len() / 4];
            let f = peak_frequency(mid, rate, 400.0, 480.0);
            assert!((f - 440.0).abs() < 0.5, "{m:?} at {speed}x: {f:.3} Hz");
            // And the level: a steady tone stays a steady tone.
            let level = rms(mid) / (0.5 / 2f64.sqrt());
            assert!(
                (0.85..1.15).contains(&level),
                "{m:?} at {speed}x: level {level:.3}"
            );
        }
    }
}

#[test]
fn pitch_shift_moves_pitch_not_duration() {
    let rate = 48000.0;
    let x = sine(rate, 440.0, 0.5, 0.0, 3.0);
    for m in METHODS {
        for semis in [-12.0f64, -3.0, 4.0, 12.0] {
            let ratio = 2f64.powf(semis / 12.0);
            for speed in [1.0, 1.25] {
                let y = stretch(&[&x[..]], rate, speed, ratio, m).remove(0);
                assert_eq!(y.len(), (x.len() as f64 / speed).round() as usize);
                let want = 440.0 * ratio;
                let f = peak_frequency(
                    &y[y.len() / 4..3 * y.len() / 4],
                    rate,
                    want * 0.9,
                    want * 1.1,
                );
                assert!(
                    (f - want).abs() < 0.5,
                    "{m:?} {semis} st at {speed}x: {f:.2} vs {want:.2}"
                );
            }
        }
    }
}

/// A click every 250 ms over a quiet tone: each click must come out once,
/// near input time / speed, and as a click (not smeared over 50 ms).
#[test]
fn transients_survive() {
    let rate = 44100.0;
    let mut x = sine(rate, 220.0, 0.05, 0.0, 4.0);
    let clicks: Vec<usize> = (1..15).map(|k| k * 11025).collect();
    for &c in &clicks {
        for (i, v) in x[c..c + 64].iter_mut().enumerate() {
            *v += 0.8 * (-(i as f32) / 8.0).exp() * if i % 2 == 0 { 1.0 } else { -1.0 };
        }
    }
    for m in METHODS {
        for speed in [0.5, 0.75, 1.5, 2.0] {
            let y = stretch(&[&x[..]], rate, speed, 1.0, m).remove(0);
            for &c in &clicks {
                let at = (c as f64 / speed) as usize;
                let win = (0.03 * rate) as usize;
                if at + win >= y.len() {
                    continue;
                }
                let peak_near = y[at.saturating_sub(win)..at + win]
                    .iter()
                    .fold(0.0f32, |a, v| a.max(v.abs()));
                // WSOLA plays every click whole (its attack rules); the
                // vocoder softens them (a 93 ms frame) but keeps them.
                let floor = if m == Method::Wsola { 0.7 } else { 0.15 };
                assert!(
                    peak_near > floor,
                    "{m:?} {speed}x: click at {at} lost ({peak_near:.3})"
                );
            }
        }
    }
}

#[test]
fn identical_channels_stay_identical() {
    let rate = 44100.0;
    let x: Vec<f32> = sine(rate, 300.0, 0.3, 0.0, 2.0)
        .iter()
        .zip(noise(88200, 3))
        .map(|(a, b)| a + 0.2 * b)
        .collect();
    for m in METHODS {
        for speed in [0.6, 1.7] {
            let y = stretch(&[&x[..], &x[..]], rate, speed, 1.0, m);
            let diff: Vec<f32> = y[0].iter().zip(&y[1]).map(|(a, b)| a - b).collect();
            let rel = rms(&diff) / rms(&y[0]);
            assert!(rel < 1e-4, "{m:?} {speed}x: channels differ by {rel:e}");
        }
    }
}

#[test]
fn panning_is_kept() {
    // Left at full level, right at a quarter: the ratio survives.
    let rate = 44100.0;
    let l: Vec<f32> = noise(88200, 7)
        .iter()
        .zip(sine(rate, 500.0, 0.3, 0.0, 2.0))
        .map(|(a, b)| 0.3 * a + b)
        .collect();
    let r: Vec<f32> = l.iter().map(|v| 0.25 * v).collect();
    for m in METHODS {
        let y = stretch(&[&l[..], &r[..]], rate, 1.3, 1.0, m);
        let ratio = rms(&y[1]) / rms(&y[0]);
        assert!((ratio - 0.25).abs() < 0.005, "{m:?}: {ratio}");
    }
}

#[test]
fn streaming_is_chunk_invariant() {
    let rate = 22050.0;
    let x: Vec<f32> = noise(50000, 1)
        .iter()
        .zip(sine(rate, 330.0, 0.4, 0.0, 50000.0 / rate))
        .map(|(a, b)| 0.1 * a + b)
        .collect();
    let z: Vec<f32> = x.iter().rev().cloned().collect();
    for m in METHODS {
        for pitch in [1.0, 1.2] {
            let one = stretch(&[&x[..], &z[..]], rate, 1.37, pitch, m);
            let mut s = Stretcher::new(2, rate, 1.37, pitch, m);
            let mut out = vec![Vec::new(), Vec::new()];
            let mut i = 0;
            let mut step = 3;
            while i < x.len() {
                let e = (i + step).min(x.len());
                s.push(&[&x[i..e], &z[i..e]], &mut out);
                i = e;
                step = step * 7 % 5003 + 1;
            }
            s.finish(&mut out);
            assert_eq!(out, one, "{m:?} pitch {pitch}");
        }
    }
}

#[test]
fn silence_dc_and_full_scale() {
    let rate = 44100.0;
    for m in METHODS {
        let z = vec![0.0f32; 30000];
        assert!(
            stretch(&[&z[..]], rate, 1.5, 1.0, m)[0]
                .iter()
                .all(|&v| v == 0.0),
            "{m:?} silence"
        );
        // Full-scale square-ish noise: finite, and at the same level (a
        // vocoder may raise the crest factor of noise, not its power).
        let loud: Vec<f32> = noise(30000, 2)
            .iter()
            .map(|v| if *v > 0.0 { 1.0 } else { -1.0 })
            .collect();
        for speed in [0.25, 4.0] {
            let y = stretch(&[&loud[..]], rate, speed, 1.0, m);
            assert!(
                y[0].iter().all(|v| v.is_finite()),
                "{m:?} full scale at {speed}"
            );
            let level = rms(&y[0][2000..y[0].len() - 2000]);
            assert!(
                (0.8..1.2).contains(&level),
                "{m:?} full scale at {speed}: rms {level}"
            );
        }
    }
}
