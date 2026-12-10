//! Timings of the building blocks and the processors on synthetic audio
//! (3 minutes of stereo at 44.1 kHz), natively. `cargo run --release
//! --example speed`.

use audio::fft::Fft;
use audio::{Limiter, Method, Quality, measure, resample, stretch::stretch};
use std::time::Instant;

fn signal(n: usize, rate: f64, seed: f64) -> Vec<f32> {
    let mut s = 12345u32;
    (0..n)
        .map(|i| {
            let t = i as f64 / rate;
            s = s.wrapping_mul(1664525).wrapping_add(1013904223);
            let noise = (s >> 8) as f64 / (1u32 << 24) as f64 - 0.5;
            let beat = if (t * 2.0).fract() < 0.05 {
                noise * (1.0 - (t * 2.0).fract() * 20.0)
            } else {
                0.0
            };
            (0.2 * (2.0 * std::f64::consts::PI * (220.0 + seed) * t).sin()
                + 0.1 * (2.0 * std::f64::consts::PI * 330.0 * t).sin()
                + 0.05 * (2.0 * std::f64::consts::PI * 1250.0 * t).sin()
                + 0.4 * beat) as f32
        })
        .collect()
}

fn time<T>(label: &str, f: impl FnOnce() -> T) -> T {
    let t = Instant::now();
    let r = f();
    println!("{label:32} {:8.1} ms", t.elapsed().as_secs_f64() * 1000.0);
    r
}

fn main() {
    let rate = 44100.0;
    let n = (rate * 180.0) as usize;
    let l = signal(n, rate, 0.0);
    let r = signal(n, rate, 1.0);
    let ch: [&[f32]; 2] = [&l, &r];

    let mut fft = Fft::new(2048);
    let mut re = vec![0.1f32; 2048];
    let mut im = vec![0.0f32; 2048];
    time("fft 2048 x 10000", || {
        for _ in 0..10000 {
            fft.forward(&mut re, &mut im);
            re[0] = 0.1;
        }
    });
    for speed in [1.5, 0.75] {
        time(&format!("vocoder {speed}x"), || {
            stretch(&ch, rate, speed, 1.0, Method::Vocoder)
        });
        time(&format!("wsola {speed}x"), || {
            stretch(&ch, rate, speed, 1.0, Method::Wsola)
        });
    }
    time("pitch +3 st (vocoder)", || {
        stretch(&ch, rate, 1.0, 2f64.powf(3.0 / 12.0), Method::Vocoder)
    });
    time("resample 44.1k->48k high", || {
        resample(&ch, rate, 48000.0, Quality::High)
    });
    time("resample 44.1k->48k fast", || {
        resample(&ch, rate, 48000.0, Quality::Fast)
    });
    time("loudness", || measure(&ch, rate));
    time("limiter (+6 dB, -1 dBTP)", || {
        let mut lim = Limiter::new(2, rate, 6.0, -1.0, 100.0, 5.0);
        let mut out = vec![Vec::new(), Vec::new()];
        lim.push(&ch, &mut out);
        lim.finish(&mut out);
        out
    });
}
