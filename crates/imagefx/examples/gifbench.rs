//! Test-time GIF tool for `bench/gif/compare.mjs` and tuning.
//!
//! ```text
//! gifbench encode  <frames.rgba> <w> <h> <out.gif> [--fps 15] [--colors 256] [--speed 4]
//!                  [--quality 90] [--dither fs|atkinson|bayer|blue|none] [--strength 1]
//!                  [--lossy 0] [--per-frame] [--no-optimize]
//! gifbench metrics <frames.rgba> <w> <h> <fps> <file.gif>
//! gifbench synth   <out.rgba> <w> <h> <frames>
//! ```
//!
//! `frames.rgba` is raw RGBA frames back to back. `metrics` decodes the GIF
//! (compositing frames as browsers do), lays its frames on the source's
//! timeline by their delays, and prints PSNR and mean CIEDE2000 against the
//! source, as JSON.

use imagefx::testkit::{decode_gif, mean_delta_e, psnr, synthetic_clip};
use imagefx::{AnimEncoder, AnimOptions, Dither, PaletteMode};
use std::time::Instant;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let flag = |name: &str| {
        args.iter()
            .position(|a| a == name)
            .map(|i| args[i + 1].clone())
    };
    let has = |name: &str| args.iter().any(|a| a == name);
    match args.first().map(String::as_str) {
        Some("encode") => {
            let raw = std::fs::read(&args[1]).expect("read frames");
            let w: usize = args[2].parse().unwrap();
            let h: usize = args[3].parse().unwrap();
            let fps: f64 = flag("--fps").map_or(15.0, |v| v.parse().unwrap());
            let dither = match flag("--dither").as_deref().unwrap_or("fs") {
                "none" => Dither::None,
                "atkinson" => Dither::Atkinson,
                "bayer" => Dither::Bayer,
                "blue" => Dither::BlueNoise,
                _ => Dither::FloydSteinberg,
            };
            let options = AnimOptions {
                width: w as u16,
                height: h as u16,
                colors: flag("--colors").map_or(256, |v| v.parse().unwrap()),
                speed: flag("--speed").map_or(4, |v| v.parse().unwrap()),
                quality: flag("--quality").map_or(90, |v| v.parse().unwrap()),
                dither,
                dither_strength: flag("--strength").map_or(1.0, |v| v.parse().unwrap()),
                palette: if has("--per-frame") {
                    PaletteMode::PerFrame
                } else {
                    PaletteMode::Global
                },
                repeat: 0,
                optimize: !has("--no-optimize"),
                lossy: flag("--lossy").map_or(0, |v| v.parse().unwrap()),
            };
            let frames: Vec<&[u8]> = raw.chunks_exact(w * h * 4).collect();
            let t = Instant::now();
            let mut enc = AnimEncoder::new(options);
            for f in &frames {
                enc.observe(f);
            }
            let mut out = Vec::new();
            let mut time = 0.0f64;
            for f in &frames {
                let next = time + 1000.0 / fps;
                enc.push(f, (next.round() - time.round()) as u32);
                time = next;
                out.extend(enc.take());
            }
            out.extend(enc.finish());
            let ms = t.elapsed().as_secs_f64() * 1000.0;
            std::fs::write(&args[4], &out).expect("write gif");
            println!(
                "{{\"bytes\":{},\"ms\":{:.1},\"frames\":{}}}",
                out.len(),
                ms,
                frames.len()
            );
        }
        Some("metrics") => {
            let raw = std::fs::read(&args[1]).expect("read frames");
            let w: usize = args[2].parse().unwrap();
            let h: usize = args[3].parse().unwrap();
            let fps: f64 = args[4].parse().unwrap();
            let gif = std::fs::read(&args[5]).expect("read gif");
            let d = decode_gif(&gif).expect("decodes");
            assert_eq!((d.width, d.height), (w, h), "size");
            let frames: Vec<&[u8]> = raw.chunks_exact(w * h * 4).collect();
            // Frame start times in ms.
            let mut starts = Vec::new();
            let mut t = 0.0;
            for f in &d.frames {
                starts.push(t);
                t += f.delay_cs.max(2) as f64 * 10.0;
            }
            let (mut p, mut de, mut dp) = (0.0, 0.0, 0.0);
            for (k, src) in frames.iter().enumerate() {
                let at = (k as f64 + 0.5) * 1000.0 / fps;
                // One GIF frame a source frame: by index; else by the timeline.
                let j = if d.frames.len() == frames.len() {
                    k
                } else {
                    starts.iter().rposition(|&s| s <= at).unwrap_or(0)
                };
                let shown = &d.frames[j].rgba;
                p += psnr(src, shown);
                let (blurred, plain) = mean_delta_e(src, shown, w, h);
                de += blurred;
                dp += plain;
            }
            let n = frames.len() as f64;
            println!(
                "{{\"psnr\":{:.2},\"de2000\":{:.3},\"de2000_pixel\":{:.3},\"gif_frames\":{},\"duration_ms\":{:.0},\"repeat\":{}}}",
                p / n,
                de / n,
                dp / n,
                d.frames.len(),
                t,
                d.repeat.map_or(-1, |r| r as i32)
            );
        }
        Some("synth") => {
            let w: usize = args[2].parse().unwrap();
            let h: usize = args[3].parse().unwrap();
            let n: usize = args[4].parse().unwrap();
            let frames = synthetic_clip(w, h, n);
            std::fs::write(&args[1], frames.concat()).expect("write");
        }
        _ => {
            eprintln!("usage: gifbench encode|metrics|synth ... (see the source)");
            std::process::exit(2);
        }
    }
}
