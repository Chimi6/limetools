//! The spectral gate: SNR on noise plus tones, stereo linking and
//! streaming, onsets kept, and silence stays silent.

mod common;
use audio::{Denoiser, denoise};
use common::*;

fn snr(clean: &[f32], got: &[f32], skip: usize) -> f64 {
    let (mut p, mut e) = (0.0f64, 0.0f64);
    for i in skip..clean.len() - skip {
        p += (clean[i] as f64).powi(2);
        e += ((got[i] - clean[i]) as f64).powi(2);
    }
    10.0 * (p / e).log10()
}

fn rms(a: &[f32]) -> f64 {
    (a.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / a.len() as f64).sqrt()
}

fn scaled(x: Vec<f32>, k: f32) -> Vec<f32> {
    x.into_iter().map(|v| v * k).collect()
}

#[test]
fn snr_improves_on_tones_in_noise() {
    for rate in [22050.0, 44100.0, 48000.0] {
        let secs = 3.0;
        let n = (rate * secs) as usize;
        let tone: Vec<f32> = sine(rate, 440.0, 0.2, 0.0, secs)
            .iter()
            .zip(sine(rate, 1320.0, 0.1, 0.3, secs))
            .map(|(a, b)| a + b)
            .collect();
        let nz = scaled(noise(n, 5), 0.12);
        let mix: Vec<f32> = tone.iter().zip(&nz).map(|(a, b)| a + b).collect();
        let profile = scaled(noise(n / 3, 99), 0.12);
        let before = snr(&tone, &mix, 4096);
        for (reduction, min_gain) in [(12.0, 8.0), (24.0, 12.0)] {
            let y = denoise(&[&mix], &[&profile], rate, reduction, 1.5);
            assert_eq!(y[0].len(), n);
            let after = snr(&tone, &y[0], 4096);
            eprintln!("{rate} Hz, {reduction} dB: SNR {before:.1} -> {after:.1}");
            assert!(
                after > before + min_gain,
                "{rate} {reduction}: {before:.1} -> {after:.1}"
            );
        }
    }
}

#[test]
fn noise_alone_is_turned_down_by_the_reduction() {
    let rate = 44100.0;
    let nz = scaled(noise(88200, 1), 0.1);
    let profile = scaled(noise(44100, 2), 0.1);
    let y = denoise(&[&nz], &[&profile], rate, 20.0, 1.5);
    let drop = 20.0 * (rms(&nz[4096..84000]) / rms(&y[0][4096..84000])).log10();
    eprintln!("noise only: down {drop:.1} dB");
    assert!(drop > 14.0 && drop < 21.0, "{drop:.1} dB");
}

#[test]
fn stereo_streams_like_one_call() {
    let rate = 44100.0;
    let secs = 2.0;
    let n = (rate * secs) as usize;
    let l: Vec<f32> = sine(rate, 500.0, 0.3, 0.0, secs)
        .iter()
        .zip(noise(n, 3))
        .map(|(a, b)| a + b * 0.1)
        .collect();
    let r = scaled(noise(n, 4), 0.1);
    let pl = scaled(noise(20000, 5), 0.1);
    let pr = scaled(noise(20000, 6), 0.1);
    let whole = denoise(&[&l, &r], &[&pl, &pr], rate, 20.0, 1.5);
    let mut d = Denoiser::new(2, rate, 20.0, 1.5);
    for (a, b) in pl.chunks(3001).zip(pr.chunks(3001)) {
        d.profile(&[a, b]);
    }
    let mut out = vec![Vec::new(), Vec::new()];
    let mut i = 0;
    let mut step = 500;
    while i < n {
        let e = (i + step).min(n);
        d.push(&[&l[i..e], &r[i..e]], &mut out);
        i = e;
        step = step * 7 % 20011 + 13;
    }
    d.finish(&mut out);
    assert_eq!(out[0], whole[0]);
    assert_eq!(out[1], whole[1]);
    assert_eq!(whole[1].len(), n);
}

#[test]
fn a_burst_keeps_its_onset() {
    // Noise, then a 1 kHz burst from 1.0 s: its first 10 ms survive.
    let rate = 44100.0;
    let n = 88200;
    let mut x = scaled(noise(n, 8), 0.05);
    let on = 44100;
    for (i, v) in x.iter_mut().enumerate().skip(on) {
        *v += 0.4 * (2.0 * std::f32::consts::PI * 1000.0 * (i - on) as f32 / rate as f32).sin();
    }
    let profile = scaled(noise(22050, 9), 0.05);
    let y = denoise(&[&x], &[&profile], rate, 30.0, 1.5);
    let onset = rms(&y[0][on..on + 441]);
    assert!(onset > 0.2, "onset rms {onset:.3}");
    let before = rms(&y[0][on - 8000..on - 4000]);
    assert!(before < 0.01, "noise before {before:.4}");
}

#[test]
fn digital_silence_stays_silent() {
    let x = vec![0.0f32; 30000];
    let p = scaled(noise(10000, 1), 0.01);
    let y = denoise(&[&x], &[&p], 48000.0, 30.0, 1.5);
    assert!(y[0].iter().all(|v| v.abs() < 1e-9));
}

#[test]
fn a_profile_shorter_than_a_frame_still_works() {
    let rate = 44100.0;
    let nz = scaled(noise(44100, 1), 0.1);
    let profile = scaled(noise(1000, 2), 0.1);
    let y = denoise(&[&nz], &[&profile], rate, 20.0, 1.5);
    assert!(rms(&y[0][4096..40000]) < rms(&nz[4096..40000]) * 0.5);
}
