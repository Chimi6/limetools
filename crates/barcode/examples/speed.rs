//! Time per 1280x720 camera-like frame, native.
//!
//! cargo run --release -p limetools-barcode --features testkit --example speed [-- --write DIR]
//!
//! Five kinds of frame, 20 of each: one 1D code at a random angle and
//! distance in a cluttered scene; the same with no code; four 1D codes;
//! one QR code (versions 1 to 10); a QR code and a 1D code together.
//! Prints the mean and worst time of `Decoder::decode_rgba` (RGBA to luma
//! included) by default and with try_harder. `--write DIR` saves the frames
//! as PGM for `wasm/barcode/bench.mjs`, which times the module on them.

use barcode::testkit::qr::{self, Level, QrPlacement};
use barcode::testkit::{Placement, Rng, Scene, encode};
use barcode::{Decoder, Format, Options};
use std::time::Instant;

const W: usize = 1280;
const H: usize = 720;

fn frame(rng: &mut Rng, codes: usize, qr_codes: usize) -> Scene {
    let mut s = Scene::cluttered(W, H, rng);
    for k in 0..qr_codes {
        let v = 1 + rng.below(10);
        let text = format!("https://limekit.example/{v}/{}", rng.below(100000));
        let sym = qr::encode_text(text.as_bytes(), Level::M, v, None).unwrap();
        let module = rng.range(3.0, 6.0).min(500.0 / sym.n as f32);
        qr::draw(
            &mut s,
            &sym,
            &QrPlacement {
                cx: W as f32 * if codes > 0 { 0.3 } else { rng.range(0.4, 0.6) },
                cy: H as f32 * rng.range(0.4, 0.6),
                module,
                angle: rng.range(0.0, std::f32::consts::TAU),
                yaw: rng.range(0.0, 0.2),
                ..QrPlacement::default()
            },
        );
        let _ = k;
    }
    let samples = [
        (Format::Ean13, "590123412345"),
        (Format::Code128, "LIMEKIT-0042"),
        (Format::UpcA, "03600029145"),
        (Format::Code39, "A1B2C3"),
    ];
    for k in 0..codes {
        let (f, t) = if codes == 1 {
            samples[rng.below(4)]
        } else {
            samples[k]
        };
        let widths = encode(f, t, 2.5).unwrap();
        let (cx, cy) = if codes == 1 && qr_codes > 0 {
            (W as f32 * 0.72, H as f32 * rng.range(0.35, 0.65))
        } else if codes == 1 {
            (
                W as f32 * rng.range(0.35, 0.65),
                H as f32 * rng.range(0.35, 0.65),
            )
        } else {
            (
                W as f32 * (0.25 + 0.5 * (k % 2) as f32),
                H as f32 * (0.27 + 0.46 * (k / 2) as f32),
            )
        };
        let module = if codes == 1 {
            rng.range(2.0, 4.0)
        } else {
            rng.range(2.0, 2.6)
        };
        s.draw(
            &widths,
            &Placement {
                cx,
                cy,
                module,
                height: 60.0 * module / 2.0,
                angle: rng.range(0.0, std::f32::consts::TAU),
                perspective: rng.range(0.0, 0.2),
                ..Placement::default()
            },
        );
    }
    s.blur(1.0);
    s.uneven_light(0.4, rng.range(0.0, 6.0));
    s.noise(4.0, rng);
    s
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let write = args
        .iter()
        .position(|a| a == "--write")
        .and_then(|i| args.get(i + 1).cloned());
    if let Some(dir) = &write {
        std::fs::create_dir_all(dir).unwrap();
    }
    let mut decoder = Decoder::new();
    println!("| frame (1280x720) | options | mean ms | worst ms | codes read |");
    println!("|---|---|--:|--:|--:|");
    for (name, codes, qr_codes) in [
        ("one code", 1usize, 0usize),
        ("no code", 0, 0),
        ("four codes", 4, 0),
        ("one QR code", 0, 1),
        ("QR and 1D code", 1, 1),
    ] {
        let frames: Vec<Vec<u8>> = (0..20)
            .map(|k| {
                let mut rng =
                    Rng::new(7000 + k as u64 + 100 * codes as u64 + 1000 * qr_codes as u64);
                let s = frame(&mut rng, codes, qr_codes);
                if let Some(dir) = &write {
                    std::fs::write(
                        format!("{dir}/{}-{k:02}.pgm", name.replace(' ', "-")),
                        s.to_pgm(),
                    )
                    .unwrap();
                }
                s.to_rgba()
            })
            .collect();
        for harder in [false, true] {
            let options = Options {
                try_harder: harder,
                ..Options::default()
            };
            let (mut total, mut worst, mut read) = (0.0f64, 0.0f64, 0);
            for f in &frames {
                // Best of three, to keep the machine's noise out.
                let mut best = f64::MAX;
                for _ in 0..3 {
                    let t = Instant::now();
                    let found = decoder.decode_rgba(f, W, H, &options);
                    best = best.min(t.elapsed().as_secs_f64() * 1000.0);
                    std::hint::black_box(&found);
                }
                let found = decoder.decode_rgba(f, W, H, &options);
                read += found.len();
                total += best;
                worst = worst.max(best);
            }
            println!(
                "| {name} | {} | {:.2} | {:.2} | {}/{} |",
                if harder { "try_harder" } else { "default" },
                total / frames.len() as f64,
                worst,
                read,
                (codes + qr_codes) * frames.len()
            );
        }
    }
}
