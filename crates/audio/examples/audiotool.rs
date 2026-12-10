//! A command-line front end over WAV files, for tests and comparisons
//! (`bench/audio_compare.py`). Not part of the module.
//!
//!   audiotool stretch IN OUT SPEED [--pitch P] [--method vocoder|wsola]
//!   audiotool resample IN OUT RATE [--fast]
//!   audiotool loudness IN
//!   audiotool normalize IN OUT TARGET_LUFS [--ceiling DBTP]
//!   audiotool limit IN OUT GAIN_DB CEILING_DBTP
//!
//! Reads 16/24/32-bit PCM and 32-bit float WAV; writes 32-bit float WAV.
//! Prints the processing time (excluding file I/O) on stderr.

use audio::{Limiter, Method, Quality, Stretcher, measure, normalisation_gain, resample};
use std::time::Instant;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let flag = |name: &str| {
        args.iter()
            .position(|a| a == name)
            .map(|i| args[i + 1].clone())
    };
    let cmd = args.first().map(String::as_str).unwrap_or("");
    match cmd {
        "stretch" => {
            let (ch, rate) = read_wav(&args[1]);
            let speed: f64 = args[3].parse().expect("speed");
            let pitch: f64 = flag("--pitch").map_or(1.0, |p| p.parse().expect("pitch"));
            let method = match flag("--method").as_deref() {
                Some("wsola") => Method::Wsola,
                _ => Method::Vocoder,
            };
            let t = Instant::now();
            let views: Vec<&[f32]> = ch.iter().map(|c| &c[..]).collect();
            // Stream in 64k chunks, as the module does.
            let mut s = Stretcher::new(ch.len(), rate as f64, speed, pitch, method);
            let mut out = vec![Vec::new(); ch.len()];
            let n = ch[0].len();
            let mut i = 0;
            while i < n {
                let e = (i + 65536).min(n);
                let part: Vec<&[f32]> = views.iter().map(|c| &c[i..e]).collect();
                s.push(&part, &mut out);
                i = e;
            }
            s.finish(&mut out);
            eprintln!("ms {:.1}", t.elapsed().as_secs_f64() * 1000.0);
            write_wav(&args[2], &out, rate);
        }
        "resample" => {
            let (ch, rate) = read_wav(&args[1]);
            let to: u32 = args[3].parse().expect("rate");
            let q = if args.iter().any(|a| a == "--fast") {
                Quality::Fast
            } else {
                Quality::High
            };
            let t = Instant::now();
            let views: Vec<&[f32]> = ch.iter().map(|c| &c[..]).collect();
            let out = resample(&views, rate as f64, to as f64, q);
            eprintln!("ms {:.1}", t.elapsed().as_secs_f64() * 1000.0);
            write_wav(&args[2], &out, to);
        }
        "loudness" => {
            let (ch, rate) = read_wav(&args[1]);
            let t = Instant::now();
            let views: Vec<&[f32]> = ch.iter().map(|c| &c[..]).collect();
            let l = measure(&views, rate as f64);
            eprintln!("ms {:.1}", t.elapsed().as_secs_f64() * 1000.0);
            println!(
                "{{\"integrated\":{:.3},\"range\":{:.3},\"truePeak\":{:.3},\"samplePeak\":{:.3},\"momentaryMax\":{:.3},\"shortTermMax\":{:.3}}}",
                l.integrated,
                l.range,
                l.true_peak,
                l.sample_peak,
                l.momentary_max,
                l.short_term_max
            );
        }
        "normalize" | "limit" => {
            let (ch, rate) = read_wav(&args[1]);
            let t = Instant::now();
            let views: Vec<&[f32]> = ch.iter().map(|c| &c[..]).collect();
            let (gain, ceiling) = if cmd == "normalize" {
                let target: f64 = args[3].parse().expect("target");
                let ceiling: f64 = flag("--ceiling").map_or(-1.0, |c| c.parse().expect("ceiling"));
                (
                    normalisation_gain(measure(&views, rate as f64).integrated, target),
                    ceiling,
                )
            } else {
                (
                    args[3].parse().expect("gain"),
                    args[4].parse().expect("ceiling"),
                )
            };
            let mut lim = Limiter::new(ch.len(), rate as f64, gain, ceiling, 100.0, 5.0);
            let mut out = vec![Vec::new(); ch.len()];
            lim.push(&views, &mut out);
            lim.finish(&mut out);
            eprintln!(
                "ms {:.1} gain {gain:.2} min_gain {:.4}",
                t.elapsed().as_secs_f64() * 1000.0,
                lim.min_gain
            );
            write_wav(&args[2], &out, rate);
        }
        _ => {
            eprintln!("usage: audiotool stretch|resample|loudness|normalize|limit …");
            std::process::exit(2);
        }
    }
}

fn read_wav(path: &str) -> (Vec<Vec<f32>>, u32) {
    let b = std::fs::read(path).expect("read");
    assert!(
        &b[0..4] == b"RIFF" && &b[8..12] == b"WAVE",
        "not a WAV file"
    );
    let u16le = |o: usize| u16::from_le_bytes([b[o], b[o + 1]]);
    let u32le = |o: usize| u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]);
    let mut o = 12;
    let (mut fmt, mut ch, mut rate, mut bits) = (0, 0, 0, 0);
    while o + 8 <= b.len() {
        let id = &b[o..o + 4];
        let len = u32le(o + 4) as usize;
        if id == b"fmt " {
            fmt = u16le(o + 8);
            ch = u16le(o + 10) as usize;
            rate = u32le(o + 12);
            bits = u16le(o + 22);
            if fmt == 0xfffe {
                fmt = u16le(o + 8 + 24);
            }
        } else if id == b"data" {
            let data = &b[o + 8..(o + 8 + len).min(b.len())];
            let bps = bits as usize / 8;
            let frames = data.len() / (bps * ch);
            let mut out = vec![Vec::with_capacity(frames); ch];
            for f in 0..frames {
                for (c, chan) in out.iter_mut().enumerate() {
                    let p = (f * ch + c) * bps;
                    let v = match (fmt, bits) {
                        (3, 32) => {
                            f32::from_le_bytes([data[p], data[p + 1], data[p + 2], data[p + 3]])
                        }
                        (1, 16) => i16::from_le_bytes([data[p], data[p + 1]]) as f32 / 32768.0,
                        (1, 24) => {
                            (i32::from_le_bytes([0, data[p], data[p + 1], data[p + 2]]) >> 8) as f32
                                / 8_388_608.0
                        }
                        (1, 32) => {
                            i32::from_le_bytes([data[p], data[p + 1], data[p + 2], data[p + 3]])
                                as f32
                                / 2_147_483_648.0
                        }
                        _ => panic!("unsupported WAV format {fmt}/{bits}"),
                    };
                    chan.push(v);
                }
            }
            return (out, rate);
        }
        o += 8 + len + (len & 1);
    }
    panic!("no data chunk");
}

fn write_wav(path: &str, ch: &[Vec<f32>], rate: u32) {
    let n = ch[0].len();
    let c = ch.len();
    let data = n * c * 4;
    let mut b = Vec::with_capacity(44 + data);
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + data as u32).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&3u16.to_le_bytes());
    b.extend_from_slice(&(c as u16).to_le_bytes());
    b.extend_from_slice(&rate.to_le_bytes());
    b.extend_from_slice(&(rate * c as u32 * 4).to_le_bytes());
    b.extend_from_slice(&(c as u16 * 4).to_le_bytes());
    b.extend_from_slice(&32u16.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&(data as u32).to_le_bytes());
    for i in 0..n {
        for chan in ch {
            b.extend_from_slice(&chan[i].to_le_bytes());
        }
    }
    std::fs::write(path, b).expect("write");
}
