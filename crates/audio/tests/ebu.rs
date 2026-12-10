//! EBU Tech 3341 (loudness metering, "EBU Mode") and Tech 3342 (loudness
//! range) minimum-requirement test signals, synthesised from their
//! descriptions in the specifications, at 48 kHz and 44.1 kHz. Tech 3341
//! allows ±0.1 LU and true peak +0.2/-0.4 dB; Tech 3342 allows ±1 LU for
//! the range. The tests hold the meter to ±0.1 LU and ±0.1 dB where the
//! specification is ±0.1 or looser in only one direction, and to ±0.2 LU
//! for the range.
//!
//! (Cases 7 and 8 of 3341 and 5 and 6 of 3342 are authentic programme
//! material distributed as files, so they are not synthesised here; FFmpeg
//! comparisons on real files are in bench/audio_compare.py.)

mod common;
use audio::{Meter, measure};
use common::*;

fn stereo(x: &[f32]) -> [&[f32]; 2] {
    [x, x]
}

fn close(got: f64, want: f64, tol: f64, what: &str) {
    assert!(
        (got - want).abs() <= tol,
        "{what}: got {got:.3}, want {want} ± {tol}"
    );
}

const RATES: [f64; 2] = [48000.0, 44100.0];

#[test]
fn tech3341_case1_and_2_steady_sines() {
    for rate in RATES {
        for db in [-23.0, -33.0] {
            let x = stepped_sine(rate, &[(db, 20.0)]);
            let l = measure(&stereo(&x), rate);
            close(l.integrated, db, 0.1, "integrated");
            close(l.momentary_max, db, 0.1, "momentary");
            close(l.short_term_max, db, 0.1, "short-term");
        }
    }
}

#[test]
fn tech3341_case3_to_5_gating() {
    for rate in RATES {
        let cases: [&[(f64, f64)]; 3] = [
            &[(-36.0, 10.0), (-23.0, 60.0), (-36.0, 10.0)],
            &[
                (-72.0, 10.0),
                (-36.0, 10.0),
                (-23.0, 60.0),
                (-36.0, 10.0),
                (-72.0, 10.0),
            ],
            &[(-26.0, 20.0), (-20.0, 20.1), (-26.0, 20.0)],
        ];
        for (i, steps) in cases.iter().enumerate() {
            let x = stepped_sine(rate, steps);
            let l = measure(&stereo(&x), rate);
            close(
                l.integrated,
                -23.0,
                0.1,
                &format!("case {} at {rate}", i + 3),
            );
        }
    }
}

#[test]
fn tech3341_case6_five_channels() {
    // L, R -28 dBFS; C -24 dBFS; Ls, Rs -30 dBFS (weighted 1.41): -23 LUFS.
    for rate in RATES {
        let levels = [-28.0, -28.0, -24.0, -30.0, -30.0];
        let chans: Vec<Vec<f32>> = levels
            .iter()
            .map(|&db| stepped_sine(rate, &[(db, 20.0)]))
            .collect();
        let views: Vec<&[f32]> = chans.iter().map(|c| &c[..]).collect();
        let l = measure(&views, rate);
        close(l.integrated, -23.0, 0.1, "5.0 integrated");
        // 5.1 in Web Audio order (L R C LFE SL SR): the LFE does not count.
        let lfe = stepped_sine(rate, &[(-10.0, 20.0)]);
        let views6: [&[f32]; 6] = [&chans[0], &chans[1], &chans[2], &lfe, &chans[3], &chans[4]];
        close(
            measure(&views6, rate).integrated,
            -23.0,
            0.1,
            "5.1 integrated",
        );
    }
}

/// Short-term loudness of a periodic signal whose 3 s windows always hold
/// the same mix: 1.34 s at -20 dBFS and 1.66 s at -30 dBFS make -23 LUFS
/// in every 3 s window (Tech 3341 case 9's construction).
#[test]
fn tech3341_case9_short_term_constant() {
    for rate in RATES {
        let mut steps = Vec::new();
        for _ in 0..5 {
            steps.push((-20.0, 1.34));
            steps.push((-30.0, 1.66));
        }
        let x = stepped_sine(rate, &steps);
        let mut m = Meter::new(2, rate);
        m.push(&stereo(&x));
        let series = m.short_term_series();
        // Every short-term value after the first 3 s (10 Hz).
        for (i, &v) in series.iter().enumerate().skip(30) {
            close(
                v as f64,
                -23.0,
                0.1,
                &format!("short-term at {:.1} s", (i + 1) as f64 / 10.0),
            );
        }
        close(m.finish().short_term_max, -23.0, 0.1, "max short-term");
    }
}

/// Max short-term and momentary loudness of a burst at a random offset
/// (Tech 3341 cases 10 and 12): a 3 s (resp. 0.4 s) sine at -23 dBFS in
/// silence must read -23 at its maximum whatever its alignment.
#[test]
fn tech3341_case10_and_12_bursts_at_any_offset() {
    for rate in RATES {
        for (k, lead) in [0.0, 0.0137, 0.2961, 1.05, 2.5003].into_iter().enumerate() {
            let x = stepped_sine(rate, &[(-200.0, lead + 0.5), (-23.0, 3.0), (-200.0, 1.0)]);
            close(
                measure(&stereo(&x), rate).short_term_max,
                -23.0,
                0.1,
                &format!("3 s burst {k}"),
            );
            let y = stepped_sine(rate, &[(-200.0, lead + 0.5), (-23.0, 0.4), (-200.0, 1.0)]);
            close(
                measure(&stereo(&y), rate).momentary_max,
                -23.0,
                0.1,
                &format!("0.4 s burst {k}"),
            );
        }
    }
}

/// Momentary loudness of a 0.4 s-periodic signal: 0.18 s at -20 dBFS and
/// 0.22 s at -30 dBFS make -23 LUFS in every 400 ms window (case 13's
/// construction).
#[test]
fn tech3341_case13_momentary_constant() {
    for rate in RATES {
        let mut steps = Vec::new();
        for _ in 0..25 {
            steps.push((-20.0, 0.18));
            steps.push((-30.0, 0.22));
        }
        let x = stepped_sine(rate, &steps);
        let mut m = Meter::new(2, rate);
        m.push(&stereo(&x));
        for &v in m.momentary_series().iter().skip(4) {
            close(v as f64, -23.0, 0.1, "momentary");
        }
    }
}

/// True peak (Tech 3341 cases 15 to 19): a sine at a quarter of the
/// sample rate whose samples miss its peaks by a phase offset, and one
/// whose samples sit at 0 dBFS while it peaks at +3 dBTP.
#[test]
fn tech3341_true_peak() {
    let rate = 48000.0;
    for deg in [0.0f64, 45.0, 60.0, 67.5] {
        let x = sine(rate, 12000.0, 0.5, deg.to_radians(), 2.0);
        let l = measure(&stereo(&x), rate);
        close(l.true_peak, -6.02, 0.1, &format!("fs/4 at {deg}°"));
        assert!(l.sample_peak <= l.true_peak + 1e-9);
    }
    let x = sine(
        rate,
        12000.0,
        std::f64::consts::SQRT_2,
        45f64.to_radians(),
        2.0,
    );
    let l = measure(&stereo(&x), rate);
    close(l.sample_peak, 0.0, 0.01, "samples at 0 dBFS");
    close(l.true_peak, 3.01, 0.1, "+3 dBTP");
}

/// True peak of ordinary and high sines at 44.1 kHz, at random phases.
#[test]
fn true_peak_of_sines_at_44k1() {
    let rate = 44100.0;
    for (f, a) in [
        (997.0, 0.9),
        (5000.0, 0.7),
        (11025.0, 0.5),
        (15000.0, 0.5),
        (18000.0, 0.5),
    ] {
        for phase in [0.1, 1.3, 2.9] {
            let x = sine(rate, f, a, phase, 1.0);
            let l = measure(&[&x[..]], rate);
            close(l.true_peak, 20.0 * a.log10(), 0.1, &format!("{f} Hz"));
        }
    }
}

#[test]
fn tech3342_loudness_range() {
    for rate in RATES {
        let cases: [(&[(f64, f64)], f64); 4] = [
            (&[(-20.0, 20.0), (-30.0, 20.0)], 10.0),
            (&[(-20.0, 20.0), (-15.0, 20.0)], 5.0),
            (&[(-40.0, 20.0), (-20.0, 20.0)], 20.0),
            (
                &[
                    (-50.0, 20.0),
                    (-35.0, 20.0),
                    (-20.0, 20.0),
                    (-35.0, 20.0),
                    (-50.0, 20.0),
                ],
                15.0,
            ),
        ];
        for (i, (steps, want)) in cases.iter().enumerate() {
            let x = stepped_sine(rate, steps);
            let l = measure(&stereo(&x), rate);
            close(
                l.range,
                *want,
                0.2,
                &format!("3342 case {} at {rate}", i + 1),
            );
        }
    }
}

#[test]
fn silence_and_edge_cases() {
    let rate = 48000.0;
    let z = vec![0.0f32; 48000 * 5];
    let l = measure(&[&z[..]], rate);
    assert_eq!(l.integrated, f64::NEG_INFINITY);
    assert_eq!(l.true_peak, f64::NEG_INFINITY);
    assert_eq!(l.range, 0.0);
    // Shorter than one block.
    let s = sine(rate, 1000.0, 0.5, 0.0, 0.2);
    let l = measure(&[&s[..]], rate);
    assert_eq!(l.integrated, f64::NEG_INFINITY);
    close(l.true_peak, -6.02, 0.05, "short true peak");
    // DC passes the true-peak meter but not the K-weighting (only the
    // step at its start is heard, briefly).
    let dc = vec![0.5f32; 48000 * 3];
    let l = measure(&[&dc[..]], rate);
    assert!(l.integrated < -25.0, "{}", l.integrated);
    close(l.true_peak, -6.02, 0.01, "DC peak");
}

#[test]
fn streaming_equals_one_shot() {
    let rate = 44100.0;
    let n = noise(44100 * 7, 9);
    let x = stepped_sine(rate, &[(-18.0, 3.0), (-30.0, 4.0)]);
    let a: Vec<f32> = x.iter().zip(&n).map(|(a, b)| a + 0.1 * b).collect();
    let one = measure(&[&a[..], &x[..]], rate);
    let mut m = Meter::new(2, rate);
    let mut i = 0;
    let mut step = 1;
    while i < a.len() {
        let e = (i + step).min(a.len());
        m.push(&[&a[i..e], &x[i..e]]);
        i = e;
        step = step * 3 % 9973 + 1;
    }
    let chunked = m.finish();
    close(chunked.integrated, one.integrated, 1e-9, "integrated");
    close(chunked.true_peak, one.true_peak, 1e-9, "true peak");
    close(chunked.range, one.range, 1e-9, "range");
}
