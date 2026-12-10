//! The limiter keeps the true peak under its ceiling; normalisation lands
//! on the target loudness; fades, gain and peaks do what they say.

mod common;
use audio::{
    FadeShape, Limiter, Peaks, apply_fades, apply_gain, measure, normalisation_gain, peaks_fixed,
};
use common::*;

fn limit(input: &[&[f32]], rate: f64, gain: f64, ceiling: f64) -> Vec<Vec<f32>> {
    let mut l = Limiter::new(input.len(), rate, gain, ceiling, 100.0, 5.0);
    let mut out = vec![Vec::new(); input.len()];
    // In uneven chunks, as a stream.
    let n = input[0].len();
    let mut i = 0;
    let mut step = 1000;
    while i < n {
        let e = (i + step).min(n);
        let part: Vec<&[f32]> = input.iter().map(|c| &c[i..e]).collect();
        l.push(&part, &mut out);
        i = e;
        step = step * 7 % 30011 + 17;
    }
    l.finish(&mut out);
    out
}

/// Something loud and busy: noise bursts, a bass and high sines, with
/// inter-sample peaks.
fn programme(rate: f64, secs: f64, seed: u32) -> Vec<f32> {
    let n = (rate * secs) as usize;
    let nz = noise(n, seed);
    let a = sine(rate, 60.0, 0.4, 0.0, secs);
    let b = sine(rate, rate / 4.0 * 0.97, 0.3, 0.7, secs);
    (0..n)
        .map(|i| {
            let t = i as f64 / rate;
            let burst = if (t * 3.0).fract() < 0.1 { 1.2 } else { 0.2 };
            a[i] + b[i] + burst * nz[i]
        })
        .collect()
}

#[test]
fn limiter_holds_the_ceiling_and_the_length() {
    for rate in [44100.0, 48000.0] {
        let l = programme(rate, 6.0, 1);
        let r = programme(rate, 6.0, 2);
        for (gain, ceiling) in [(0.0, -1.0), (6.0, -1.0), (12.0, -2.0), (-3.0, -0.1)] {
            let y = limit(&[&l, &r], rate, gain, ceiling);
            assert_eq!(y[0].len(), l.len());
            let m = measure(&[&y[0][..], &y[1][..]], rate);
            assert!(
                m.true_peak <= ceiling + 0.05,
                "{rate} gain {gain} ceiling {ceiling}: {:.3} dBTP",
                m.true_peak
            );
        }
    }
}

#[test]
fn limiter_is_transparent_below_the_ceiling() {
    let rate = 48000.0;
    let x = sine(rate, 1000.0, 0.25, 0.0, 2.0); // -12 dBFS
    let y = limit(&[&x], rate, 6.0, -1.0); // -6 dBTP after gain: untouched
    for (a, b) in x.iter().zip(&y[0]) {
        assert!((a * 2f32.powf(6.0 / 6.0206) - b).abs() < 1e-5);
    }
}

#[test]
fn limiter_is_aligned_with_its_input() {
    // A single loud click among quiet samples comes out where it went in.
    let rate = 44100.0;
    let mut x = vec![0.0f32; 20000];
    x[10000] = 1.0;
    x[5000] = 0.1;
    let y = limit(&[&x], rate, 0.0, -6.0);
    let at = y[0]
        .iter()
        .enumerate()
        .fold(
            (0, 0.0f32),
            |a, (i, v)| if v.abs() > a.1 { (i, v.abs()) } else { a },
        )
        .0;
    assert_eq!(at, 10000);
    assert!(
        (y[0][5000] - 0.1).abs() < 1e-6,
        "far from the peak, no gain change"
    );
}

#[test]
fn normalisation_reaches_the_target() {
    let rate = 44100.0;
    // Low crest factor: the limiter barely acts, so the target is met
    // within the meter's precision.
    let x = stepped_sine(rate, &[(-30.0, 5.0), (-24.0, 5.0)]);
    let before = measure(&[&x[..], &x[..]], rate);
    for target in [-23.0, -16.0, -14.0] {
        let g = normalisation_gain(before.integrated, target);
        let y = limit(&[&x, &x], rate, g, -1.0);
        let after = measure(&[&y[0][..], &y[1][..]], rate);
        assert!(
            (after.integrated - target).abs() < 0.1,
            "{target}: {:.3}",
            after.integrated
        );
        assert!(after.true_peak <= -0.95);
    }
    assert_eq!(normalisation_gain(f64::NEG_INFINITY, -14.0), 0.0);
}

#[test]
fn gain_and_fades() {
    let mut a = vec![0.5f32; 1000];
    apply_gain(&mut [&mut a[..]], 0.5);
    assert!(a.iter().all(|&v| v == 0.25));
    for shape in [
        FadeShape::Linear,
        FadeShape::EqualPower,
        FadeShape::SCurve,
        FadeShape::Exponential,
        FadeShape::Logarithmic,
    ] {
        assert!(
            shape.gain(0.0).abs() < 1e-9 && (shape.gain(1.0) - 1.0).abs() < 1e-9,
            "{shape:?} ends"
        );
        let mut prev = -1.0;
        for i in 0..=100 {
            let g = shape.gain(i as f64 / 100.0);
            assert!(g >= prev, "{shape:?} is monotone");
            prev = g;
        }
        // Chunked fades equal one-shot fades.
        let mut one = vec![1.0f32; 5000];
        apply_fades(&mut [&mut one[..]], 0, 5000, 1000, 2000, shape);
        let mut parts = vec![1.0f32; 5000];
        for (k, chunk) in parts.chunks_mut(777).enumerate() {
            apply_fades(&mut [chunk], (k * 777) as u64, 5000, 1000, 2000, shape);
        }
        assert_eq!(one, parts);
        assert!(one[0] < 0.01 && one[4999] < 0.01 && one[2500] == 1.0);
    }
    assert!((FadeShape::EqualPower.gain(0.5) - std::f64::consts::FRAC_1_SQRT_2).abs() < 1e-12);
}

#[test]
fn peaks_pyramid_matches_brute_force() {
    let x = noise(100_003, 8);
    let y: Vec<f32> = x.iter().map(|v| v * 0.5).collect();
    let mut p = Peaks::new(2, 256);
    for (a, b) in x.chunks(1234).zip(y.chunks(1234)) {
        p.push(&[a, b]);
    }
    let levels = p.finish();
    for (l, level) in levels.iter().enumerate() {
        let bin = 256usize << l;
        for (c, src) in [&x, &y].iter().enumerate() {
            let want: Vec<f32> = src
                .chunks(bin)
                .flat_map(|q| {
                    [
                        q.iter().cloned().fold(f32::INFINITY, f32::min),
                        q.iter().cloned().fold(f32::NEG_INFINITY, f32::max),
                    ]
                })
                .collect();
            assert_eq!(level[c], want, "level {l} channel {c}");
        }
    }
    assert_eq!(levels.last().unwrap()[0].len(), 2);
    let fixed = peaks_fixed(&[&x[..]], 1000);
    assert_eq!(fixed[0].len(), 2000);
    assert_eq!(
        fixed[0][0],
        x[..100].iter().cloned().fold(f32::INFINITY, f32::min)
    );
}
