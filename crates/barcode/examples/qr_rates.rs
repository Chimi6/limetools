//! QR decode rates on synthetic camera-like images, per condition.
//!
//! cargo run --release -p limetools-barcode --features testkit --example qr_rates [-- --n 40] [--write DIR]
//!   [--harder] [--only CONDITION-PREFIX] [--min PERCENT] [--max-wrong N] [-v]
//!
//! Each image holds a symbol from the test encoder: a random version in
//! the condition's range, a random level and a random kind of content
//! (URL, digits, alphanumerics, UTF-8 with and without ECI, Kanji,
//! structured append). An image counts as read when every symbol in it
//! is read with the right bytes. `--write DIR` saves the images as PGM
//! with a `manifest.tsv` (file, `qr_code`, expected bytes in hex,
//! condition, charset of the bytes) for `bench/compare.py`.

use barcode::testkit::qr::{self, Level, QrPlacement, Segment};
use barcode::testkit::{Rng, Scene};
use barcode::{Format, Options, decode_luma};
use std::fmt::Write as _;
use std::time::Instant;

struct Content {
    segments: Vec<Segment>,
    bytes: Vec<u8>,
    /// How the bytes read as text (for zxing-cpp's output).
    charset: &'static str,
}

/// Content for about `fill` of a version-`v` symbol at level `ec`.
fn content(rng: &mut Rng, v: usize, ec: Level, fill: f32) -> Content {
    let cap = qr::data_codewords(v, ec);
    let target = ((cap as f32 * fill) as usize).max(1);
    let kind = rng.below(7);
    let ascii = |rng: &mut Rng, n: usize, alphabet: &[u8]| -> Vec<u8> {
        (0..n)
            .map(|_| alphabet[rng.below(alphabet.len())])
            .collect()
    };
    match kind {
        0 => {
            let n = target.saturating_sub(4).clamp(1, 2000);
            let mut b = b"https://".to_vec();
            b.extend(ascii(
                rng,
                n.saturating_sub(8).max(1),
                b"abcdefghijklmnopqrstuvwxyz0123456789/-._?=&",
            ));
            Content {
                segments: vec![Segment::Bytes(b.clone())],
                bytes: b,
                charset: "utf-8",
            }
        }
        1 => {
            let n = (target * 8 * 3 / 10).saturating_sub(6).clamp(1, 7000);
            let b = ascii(rng, n, b"0123456789");
            Content {
                segments: vec![Segment::Numeric(b.clone())],
                bytes: b,
                charset: "utf-8",
            }
        }
        2 => {
            let n = (target * 8 * 2 / 11).saturating_sub(4).clamp(1, 4000);
            let b = ascii(rng, n, b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ $%*+-./:");
            Content {
                segments: vec![Segment::Alnum(b.clone())],
                bytes: b,
                charset: "utf-8",
            }
        }
        3 | 4 => {
            // UTF-8, with ECI 26 or (as most encoders write it) without.
            let words = ["Grüße", "日本語", "naïve", "Ελλάδα", "ok", " ", "€5", "🍋"];
            let mut b = Vec::new();
            while b.len() + 6 < target.saturating_sub(2).max(7) {
                b.extend(words[rng.below(words.len())].as_bytes());
            }
            if b.is_empty() {
                b.extend("é".as_bytes());
            }
            let mut segments = Vec::new();
            if kind == 3 {
                segments.push(Segment::Eci(26));
            }
            segments.push(Segment::Bytes(b.clone()));
            Content {
                segments,
                bytes: b,
                charset: "utf-8",
            }
        }
        5 => {
            // Kanji mode: Shift JIS level-1 kanji (leads 0x89-0x97, all assigned).
            let n = (target * 8 / 13).saturating_sub(2).clamp(1, 1800);
            let mut chars = Vec::new();
            let mut b = Vec::new();
            for _ in 0..n {
                let lead = 0x89 + rng.below(0x98 - 0x89) as u16;
                let mut trail = 0x40 + rng.below(0xfc - 0x40) as u16;
                if trail == 0x7f {
                    trail = 0x80;
                }
                let c = (lead << 8) | trail;
                chars.push(c);
                b.push((c >> 8) as u8);
                b.push(c as u8);
            }
            Content {
                segments: vec![Segment::Kanji(chars)],
                bytes: b,
                charset: "shift_jis",
            }
        }
        _ => {
            // Structured append, then digits and letters.
            let n = target.saturating_sub(6).clamp(2, 3000);
            let digits = ascii(rng, n / 2, b"0123456789");
            let letters = ascii(rng, n - n / 2, b"ABCDEFGHIJKLMNOPQRSTUVWXYZ");
            let mut b = digits.clone();
            b.extend(&letters);
            Content {
                segments: vec![
                    Segment::StructuredAppend(rng.below(3) as u8, 3, rng.below(256) as u8),
                    Segment::Numeric(digits),
                    Segment::Alnum(letters),
                ],
                bytes: b,
                charset: "utf-8",
            }
        }
    }
}

struct Sample {
    scene: Scene,
    want: Vec<(Vec<u8>, &'static str)>,
}

struct Condition {
    name: &'static str,
    build: fn(&mut Rng) -> Sample,
}

fn level(rng: &mut Rng) -> Level {
    [Level::L, Level::M, Level::Q, Level::H][rng.below(4)]
}

/// One random symbol with versions in `lo..=hi`.
fn symbol(rng: &mut Rng, lo: usize, hi: usize) -> (qr::Symbol, Content) {
    loop {
        let v = lo + rng.below(hi - lo + 1);
        let ec = level(rng);
        let fill = rng.range(0.55, 0.9);
        let c = content(rng, v, ec, fill);
        if let Some(s) = qr::encode_segments(&c.segments, ec, v, None) {
            if s.version <= hi + 2 {
                return (s, c);
            }
        }
    }
}

/// A scene sized for one symbol, drawn with `p` (centre filled in).
fn single(
    rng: &mut Rng,
    lo: usize,
    hi: usize,
    module: f32,
    p: QrPlacement,
    clutter: bool,
) -> (Sample, f32) {
    let (s, c) = symbol(rng, lo, hi);
    let side = ((s.n as f32 + 8.0) * module * 1.5).max(200.0) as usize;
    let mut scene = if clutter {
        Scene::cluttered(side, side, rng)
    } else {
        Scene::plain(side, side, rng.range(90.0, 170.0))
    };
    qr::draw(
        &mut scene,
        &s,
        &QrPlacement {
            cx: side as f32 / 2.0,
            cy: side as f32 / 2.0,
            module,
            ..p
        },
    );
    (
        Sample {
            scene,
            want: vec![(c.bytes, c.charset)],
        },
        module,
    )
}

fn angle(rng: &mut Rng) -> f32 {
    rng.range(-0.3, 0.3)
}

const CONDITIONS: &[Condition] = &[
    Condition {
        name: "clean, versions 1-10",
        build: |rng| {
            let m = rng.range(2.5, 5.0);
            single(rng, 1, 10, m, QrPlacement::default(), false).0
        },
    },
    Condition {
        name: "large, versions 11-40",
        build: |rng| {
            let m = rng.range(2.5, 3.5);
            let a = angle(rng);
            let mut s = single(
                rng,
                11,
                40,
                m,
                QrPlacement {
                    angle: a,
                    ..Default::default()
                },
                false,
            )
            .0;
            s.scene.blur(0.25 * m);
            s
        },
    },
    Condition {
        name: "any rotation",
        build: |rng| {
            let m = rng.range(2.5, 4.0);
            let p = QrPlacement {
                angle: rng.range(0.0, std::f32::consts::TAU),
                ..Default::default()
            };
            let mut s = single(rng, 1, 15, m, p, false).0;
            s.scene.blur(0.25 * m);
            s
        },
    },
    Condition {
        name: "small: 1.6-2 px modules",
        build: |rng| {
            let m = rng.range(1.6, 2.0);
            let a = angle(rng);
            let mut s = single(
                rng,
                1,
                6,
                m,
                QrPlacement {
                    angle: a,
                    ..Default::default()
                },
                false,
            )
            .0;
            s.scene.blur(0.3 * m);
            s
        },
    },
    Condition {
        name: "blur σ = 0.4 module",
        build: |rng| {
            let m = rng.range(3.0, 5.0);
            let a = angle(rng);
            let mut s = single(
                rng,
                1,
                10,
                m,
                QrPlacement {
                    angle: a,
                    ..Default::default()
                },
                false,
            )
            .0;
            s.scene.blur(0.4 * m);
            s
        },
    },
    Condition {
        name: "blur σ = 0.6 module",
        build: |rng| {
            let m = rng.range(3.0, 5.0);
            let a = angle(rng);
            let mut s = single(
                rng,
                1,
                10,
                m,
                QrPlacement {
                    angle: a,
                    ..Default::default()
                },
                false,
            )
            .0;
            s.scene.blur(0.6 * m);
            s
        },
    },
    Condition {
        name: "noise σ = 20",
        build: |rng| {
            let m = rng.range(3.0, 5.0);
            let a = angle(rng);
            let mut s = single(
                rng,
                1,
                10,
                m,
                QrPlacement {
                    angle: a,
                    ..Default::default()
                },
                false,
            )
            .0;
            s.scene.blur(0.3 * m);
            s.scene.noise(20.0, rng);
            s
        },
    },
    Condition {
        name: "low contrast (40 levels) + noise 3",
        build: |rng| {
            let m = rng.range(3.0, 5.0);
            let p = QrPlacement {
                angle: angle(rng),
                dark: 110.0,
                light: 150.0,
                ..Default::default()
            };
            let mut s = single(rng, 1, 10, m, p, false).0;
            s.scene.blur(0.3 * m);
            s.scene.noise(3.0, rng);
            s
        },
    },
    Condition {
        name: "uneven light + glare",
        build: |rng| {
            let m = rng.range(3.0, 5.0);
            let a = angle(rng);
            let mut s = single(
                rng,
                1,
                10,
                m,
                QrPlacement {
                    angle: a,
                    ..Default::default()
                },
                false,
            )
            .0;
            s.scene.blur(0.3 * m);
            s.scene
                .uneven_light(0.7, rng.range(0.0, std::f32::consts::TAU));
            let (w, h) = (s.scene.width as f32, s.scene.height as f32);
            let (cx, cy) = (w * rng.range(0.3, 0.7), h * rng.range(0.3, 0.7));
            qr::glare(
                &mut s.scene,
                cx,
                cy,
                w * rng.range(0.1, 0.2),
                rng.range(0.5, 0.8),
            );
            s.scene.noise(2.0, rng);
            s
        },
    },
    Condition {
        name: "perspective (25-40% tilt)",
        build: |rng| {
            let m = rng.range(3.0, 5.0);
            let p = QrPlacement {
                angle: rng.range(0.0, std::f32::consts::TAU),
                yaw: rng.range(0.25, 0.4),
                pitch: rng.range(0.0, 0.3),
                ..Default::default()
            };
            let mut s = single(rng, 1, 15, m, p, false).0;
            s.scene.blur(0.3 * m);
            s
        },
    },
    Condition {
        name: "damage to the correction limit",
        build: |rng| {
            let m = rng.range(3.0, 4.5);
            let (mut sym, c) = symbol(rng, 1, 15);
            let k = qr::correctable(&sym);
            qr::damage(&mut sym, k, rng);
            let side = ((sym.n as f32 + 8.0) * m * 1.5) as usize;
            let mut scene = Scene::plain(side, side, 150.0);
            let a = angle(rng);
            let p = QrPlacement {
                cx: side as f32 / 2.0,
                cy: side as f32 / 2.0,
                module: m,
                angle: a,
                ..Default::default()
            };
            qr::draw(&mut scene, &sym, &p);
            scene.blur(0.3 * m);
            Sample {
                scene,
                want: vec![(c.bytes, c.charset)],
            }
        },
    },
    Condition {
        name: "inverted (light on dark)",
        build: |rng| {
            let m = rng.range(2.5, 4.5);
            let p = QrPlacement {
                angle: rng.range(0.0, std::f32::consts::TAU),
                inverted: true,
                ..Default::default()
            };
            let mut s = single(rng, 1, 10, m, p, false).0;
            s.scene.blur(0.3 * m);
            s
        },
    },
    Condition {
        name: "mirrored",
        build: |rng| {
            let m = rng.range(2.5, 4.5);
            let p = QrPlacement {
                angle: rng.range(0.0, std::f32::consts::TAU),
                mirrored: true,
                ..Default::default()
            };
            let mut s = single(rng, 1, 10, m, p, false).0;
            s.scene.blur(0.3 * m);
            s
        },
    },
    Condition {
        name: "two symbols",
        build: |rng| {
            let m = rng.range(2.5, 3.5);
            let (a, ca) = symbol(rng, 1, 6);
            let (b, cb) = symbol(rng, 1, 6);
            let side = ((a.n.max(b.n) as f32 + 8.0) * m * 1.5) as usize;
            let mut scene = Scene::plain(side * 2, side, rng.range(120.0, 200.0));
            for (k, s) in [&a, &b].iter().enumerate() {
                let p = QrPlacement {
                    cx: side as f32 * (0.5 + k as f32),
                    cy: side as f32 / 2.0,
                    module: m,
                    angle: rng.range(0.0, std::f32::consts::TAU),
                    ..Default::default()
                };
                qr::draw(&mut scene, s, &p);
            }
            scene.blur(0.3 * m);
            Sample {
                scene,
                want: vec![(ca.bytes, ca.charset), (cb.bytes, cb.charset)],
            }
        },
    },
    Condition {
        name: "photo-like (all of the above, milder)",
        build: |rng| {
            let m = rng.range(2.5, 4.0);
            let p = QrPlacement {
                angle: rng.range(0.0, std::f32::consts::TAU),
                yaw: rng.range(0.0, 0.25),
                pitch: rng.range(0.0, 0.2),
                dark: rng.range(20.0, 70.0),
                light: rng.range(170.0, 240.0),
                ..Default::default()
            };
            let mut s = single(rng, 1, 12, m, p, true).0;
            s.scene.blur(rng.range(0.2, 0.4) * m);
            s.scene
                .uneven_light(rng.range(0.0, 0.6), rng.range(0.0, std::f32::consts::TAU));
            s.scene.noise(rng.range(2.0, 8.0), rng);
            s
        },
    },
];

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let arg = |name: &str| {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1).cloned())
    };
    let n: usize = arg("--n").and_then(|v| v.parse().ok()).unwrap_or(40);
    let write = arg("--write");
    let only = arg("--only");
    let min: Option<f64> = arg("--min").and_then(|v| v.parse().ok());
    let max_wrong: Option<usize> = arg("--max-wrong").and_then(|v| v.parse().ok());
    let harder = args.iter().any(|a| a == "--harder");
    let verbose = args.iter().any(|a| a == "-v");
    if let Some(dir) = &write {
        std::fs::create_dir_all(dir).expect("output directory");
    }
    let options = Options {
        try_harder: harder,
        ..Options::default()
    };
    let mut manifest = String::new();
    let mut table =
        String::from("| condition | read | wrong | ms per image |\n|---|--:|--:|--:|\n");
    let (mut total_ok, mut total, mut misreads) = (0, 0, 0);
    let mut all_time = 0.0f64;
    for (ci, c) in CONDITIONS.iter().enumerate() {
        if only
            .as_ref()
            .is_some_and(|o| !c.name.starts_with(o.as_str()))
        {
            continue;
        }
        let (mut ok, mut wrong, mut time) = (0, 0, 0.0f64);
        for k in 0..n {
            let seed = (ci * 1000 + k) as u64 + 9_000_000;
            let mut rng = Rng::new(seed);
            let sample = (c.build)(&mut rng);
            let s = &sample.scene;
            let gray = s.to_gray();
            let t0 = Instant::now();
            let found = decode_luma(&gray, s.width, s.height, &options);
            time += t0.elapsed().as_secs_f64();
            let qr: Vec<&barcode::Barcode> = found
                .iter()
                .filter(|b| b.format == Format::QrCode)
                .collect();
            let all = sample
                .want
                .iter()
                .all(|(w, _)| qr.iter().any(|b| &b.bytes == w));
            let bad = qr
                .iter()
                .filter(|b| !sample.want.iter().any(|(w, _)| &b.bytes == w))
                .count();
            wrong += bad;
            if all {
                ok += 1;
            } else if verbose {
                eprintln!("miss [{}] seed {seed} k {k}: got {}", c.name, qr.len());
            }
            if bad > 0 && verbose {
                eprintln!("WRONG [{}] seed {seed} k {k}", c.name);
            }
            if let Some(dir) = &write {
                let name = format!("q{ci:02}-{k:03}.pgm");
                std::fs::write(format!("{dir}/{name}"), s.to_pgm()).expect("write image");
                let want: Vec<String> = sample.want.iter().map(|(w, _)| hex(w)).collect();
                let cs: Vec<&str> = sample.want.iter().map(|(_, c)| *c).collect();
                let _ = writeln!(
                    manifest,
                    "{name}\tqr_code\t{}\t{}\t{}",
                    want.join(","),
                    c.name,
                    cs.join(",")
                );
            }
        }
        total_ok += ok;
        total += n;
        misreads += wrong;
        all_time += time;
        let _ = writeln!(
            table,
            "| {} | {:.0}% | {} | {:.2} |",
            c.name,
            100.0 * ok as f64 / n as f64,
            wrong,
            1000.0 * time / n as f64
        );
    }
    print!("{table}");
    let rate = 100.0 * total_ok as f64 / total.max(1) as f64;
    println!(
        "\n{total} images, {total_ok} read ({rate:.1}%), {misreads} wrong results, {:.2} ms per image on average{}",
        1000.0 * all_time / total.max(1) as f64,
        if harder { " (try_harder)" } else { "" }
    );
    if let Some(dir) = &write {
        std::fs::write(format!("{dir}/manifest.tsv"), manifest).expect("write manifest");
    }
    if min.is_some_and(|m| rate < m) || max_wrong.is_some_and(|m| misreads > m) {
        eprintln!(
            "below the floor: {rate:.1}% read (at least {min:?}), {misreads} wrong (at most {max_wrong:?})"
        );
        std::process::exit(1);
    }
}
