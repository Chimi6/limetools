//! Resampler accuracy: sines across the passband come out as the same sine
//! at the new rate (SNR against the analytic signal), sines above the new
//! Nyquist come out as silence (aliasing), exact output lengths, and
//! streaming in odd chunks gives the same samples as one call.

mod common;
use audio::{Quality, Resampler, resample};
use common::*;
use std::f64::consts::PI;

/// SNR (dB) of resampling a sine of `freq` from `from` to `to`, against the
/// ideal sine at the new rate, away from the edges.
fn snr(from: f64, to: f64, freq: f64, q: Quality) -> f64 {
    let x = sine(from, freq, 0.5, 0.3, 1.0);
    let y = resample(&[&x[..]], from, to, q).remove(0);
    let skip = (0.05 * to) as usize;
    let (mut sig, mut err) = (0.0, 0.0);
    for (i, &v) in y.iter().enumerate().take(y.len() - skip).skip(skip) {
        let ideal = 0.5 * (2.0 * PI * freq * i as f64 / to + 0.3).sin();
        sig += ideal * ideal;
        err += (v as f64 - ideal).powi(2);
    }
    10.0 * (sig / err).log10()
}

#[test]
fn passband_snr() {
    // f32 output limits SNR to about 140 dB; the filters to their
    // stopband. Test up to 90% of the lower Nyquist (high) and 85% (fast).
    for (from, to) in [
        (44100.0f64, 48000.0),
        (48000.0, 44100.0),
        (44100.0, 22050.0),
        (22050.0, 44100.0),
        (44100.0, 44100.0 * 1.059_463_094_359_295_3),
    ] {
        let nyq = from.min(to) / 2.0;
        for frac in [0.01, 0.1, 0.3, 0.6, 0.8, 0.9] {
            let f = frac * nyq;
            let s = snr(from, to, f, Quality::High);
            assert!(s > 100.0, "high {from}->{to} at {f:.0} Hz: {s:.1} dB");
            if frac <= 0.85 {
                let s = snr(from, to, f, Quality::Fast);
                assert!(s > 70.0, "fast {from}->{to} at {f:.0} Hz: {s:.1} dB");
            }
        }
    }
}

#[test]
fn no_aliasing_when_going_down() {
    // Sines between the new Nyquist and the old must vanish.
    for (from, to) in [
        (48000.0f64, 44100.0),
        (44100.0, 22050.0),
        (96000.0, 44100.0),
    ] {
        for f in [to / 2.0 * 1.02, (to + from) / 4.0, from / 2.0 * 0.95] {
            let x = sine(from, f, 0.5, 0.0, 1.0);
            let y = resample(&[&x[..]], from, to, Quality::High).remove(0);
            let level =
                20.0 * (rms(&y[y.len() / 4..3 * y.len() / 4]) / (0.5 / 2f64.sqrt())).log10();
            assert!(
                level < -110.0,
                "{from}->{to}: {f:.0} Hz leaks at {level:.1} dB"
            );
        }
    }
}

#[test]
fn exact_lengths() {
    for (n, from, to) in [
        (44100usize, 44100.0, 48000.0),
        (12345, 48000.0, 44100.0),
        (1, 44100.0, 8000.0),
        (0, 8000.0, 44100.0),
        (99991, 44100.0, 46722.0),
    ] {
        let x = vec![0.1f32; n];
        let y = resample(&[&x[..]], from, to, Quality::High);
        assert_eq!(
            y[0].len(),
            (n as f64 * to / from).round() as usize,
            "{n} {from}->{to}"
        );
    }
}

#[test]
fn streaming_is_sample_exact() {
    let x = noise(30011, 4);
    let z = noise(30011, 5);
    for (from, to) in [(44100.0, 48000.0), (44100.0, 39000.5)] {
        let one = resample(&[&x[..], &z[..]], from, to, Quality::High);
        let mut r = Resampler::new(2, from, to, Quality::High);
        let mut out = vec![Vec::new(), Vec::new()];
        let mut i = 0;
        let mut step = 7;
        while i < x.len() {
            let e = (i + step).min(x.len());
            r.push(&[&x[i..e], &z[i..e]], &mut out);
            i = e;
            step = step * 5 % 4099 + 1;
        }
        r.finish(&mut out);
        assert_eq!(out, one);
    }
}

#[test]
fn dc_and_silence() {
    let x = vec![0.25f32; 20000];
    let y = resample(&[&x[..]], 44100.0, 48000.0, Quality::High).remove(0);
    for v in &y[200..y.len() - 200] {
        assert!((v - 0.25).abs() < 1e-6);
    }
    let z = vec![0.0f32; 1000];
    assert!(
        resample(&[&z[..]], 48000.0, 44100.0, Quality::Fast)[0]
            .iter()
            .all(|&v| v == 0.0)
    );
}
