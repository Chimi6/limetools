//! Signal generators and measurements shared by the integration tests.
#![allow(dead_code)]

use std::f64::consts::PI;

/// A sine of `amp` peak amplitude.
pub fn sine(rate: f64, freq: f64, amp: f64, phase: f64, secs: f64) -> Vec<f32> {
    let n = (rate * secs).round() as usize;
    (0..n)
        .map(|i| (amp * (2.0 * PI * freq * i as f64 / rate + phase).sin()) as f32)
        .collect()
}

/// dBFS (peak) to amplitude.
pub fn amp(dbfs: f64) -> f64 {
    10f64.powf(dbfs / 20.0)
}

/// Concatenates segments of a 1 kHz stereo sine at the given levels (dBFS)
/// and durations, phase-continuous, as Tech 3341/3342 describe them.
pub fn stepped_sine(rate: f64, steps: &[(f64, f64)]) -> Vec<f32> {
    let mut out = Vec::new();
    let mut i = 0usize;
    for &(db, secs) in steps {
        let n = (rate * secs).round() as usize;
        let a = amp(db);
        for _ in 0..n {
            out.push((a * (2.0 * PI * 1000.0 * i as f64 / rate).sin()) as f32);
            i += 1;
        }
    }
    out
}

/// Deterministic white noise in [-0.5, 0.5).
pub fn noise(n: usize, seed: u32) -> Vec<f32> {
    let mut s = seed.wrapping_mul(2654435761).wrapping_add(1);
    (0..n)
        .map(|_| {
            s ^= s << 13;
            s ^= s >> 17;
            s ^= s << 5;
            (s >> 8) as f32 / (1u32 << 24) as f32 - 0.5
        })
        .collect()
}

/// The frequency of the strongest component of `x` between `lo` and `hi`
/// Hz: a zero-padded, Hann-windowed DFT evaluated on a fine grid around
/// the coarse maximum (no FFT library: a direct sum is fast enough for
/// tests).
pub fn peak_frequency(x: &[f32], rate: f64, lo: f64, hi: f64) -> f64 {
    let n = x.len();
    let w: Vec<f64> = (0..n)
        .map(|i| x[i] as f64 * (0.5 - 0.5 * (2.0 * PI * i as f64 / n as f64).cos()))
        .collect();
    let mag = |f: f64| {
        let (mut re, mut im) = (0.0, 0.0);
        let step = 2.0 * PI * f / rate;
        // Rotate a phasor instead of calling sin/cos per sample.
        let (c, s) = (step.cos(), step.sin());
        let (mut pr, mut pi) = (1.0f64, 0.0f64);
        for v in &w {
            re += v * pr;
            im -= v * pi;
            let t = pr * c - pi * s;
            pi = pr * s + pi * c;
            pr = t;
        }
        re * re + im * im
    };
    let mut best = (lo, 0.0);
    let coarse = (rate / n as f64).max(0.5);
    let mut f = lo;
    while f <= hi {
        let m = mag(f);
        if m > best.1 {
            best = (f, m);
        }
        f += coarse / 2.0;
    }
    let mut step = coarse / 4.0;
    while step > 0.001 {
        let (a, b) = (mag(best.0 - step), mag(best.0 + step));
        if a > best.1 {
            best = (best.0 - step, a);
        } else if b > best.1 {
            best = (best.0 + step, b);
        } else {
            step /= 2.0;
        }
    }
    best.0
}

/// RMS of a slice.
pub fn rms(x: &[f32]) -> f64 {
    (x.iter().map(|&v| (v as f64) * (v as f64)).sum::<f64>() / x.len().max(1) as f64).sqrt()
}
