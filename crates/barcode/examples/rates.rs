//! Decode rates on synthetic camera-like images, per format and condition.
//!
//! cargo run --release -p limetools-barcode --features testkit --example rates [-- --n 40] [--write DIR] [--harder]
//!   [--only CONDITION-PREFIX] [--format NAME] [--min PERCENT] [--max-wrong N] [-v]
//!
//! Prints a Markdown table: for each condition and format, the share of
//! images whose code was read with the right text; and the count of wrong
//! texts reported (misreads) over all of them. `--write DIR` also saves
//! every image as PGM with a `manifest.tsv` (file, format, text), which
//! `bench/compare.py` feeds to zxing-cpp for the same table.

use barcode::testkit::{Placement, Rng, Scene, encode, expected_text};
use barcode::{Format, Options, decode_luma};
use std::fmt::Write as _;
use std::time::Instant;

struct Condition {
    name: &'static str,
    build: fn(&mut Rng, Format, &str) -> Scene,
}

fn random_text(rng: &mut Rng, format: Format) -> String {
    let digits = |rng: &mut Rng, n: usize| {
        (0..n)
            .map(|_| (b'0' + rng.below(10) as u8) as char)
            .collect::<String>()
    };
    match format {
        Format::Ean13 => format!("{}{}", 1 + rng.below(9), digits(rng, 11)),
        Format::UpcA => digits(rng, 11),
        Format::Ean8 => digits(rng, 7),
        Format::UpcE => format!("0{}", digits(rng, 6)),
        Format::Code128 => {
            let n = 4 + rng.below(10);
            (0..n)
                .map(|_| {
                    if rng.below(3) == 0 {
                        (b'0' + rng.below(10) as u8) as char
                    } else {
                        (33 + rng.below(94) as u8) as char
                    }
                })
                .collect()
        }
        Format::Code39 => {
            let a = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ-. $/+%";
            let n = 3 + rng.below(8);
            (0..n).map(|_| a[rng.below(a.len())] as char).collect()
        }
        Format::Itf => {
            let n = 6 + 2 * rng.below(5);
            digits(rng, n)
        }
        Format::QrCode => unreachable!("the QR table is the qr_rates example"),
        Format::Codabar => {
            let a = b"0123456789-$:/.+";
            let n = 4 + rng.below(8);
            (0..n).map(|_| a[rng.below(a.len())] as char).collect()
        }
    }
}

/// A scene big enough for the code at `module` px, drawn by `p`.
fn place(
    rng: &mut Rng,
    format: Format,
    text: &str,
    module: f32,
    p: Placement,
    bg_clutter: bool,
    rotated: bool,
) -> Scene {
    let widths = encode(format, text, rng.range(2.2, 3.0)).expect("encodable");
    let total: f32 = widths.iter().sum::<f32>() + 20.0;
    let len = total * module;
    let height = (len * rng.range(0.25, 0.5)).max(40.0);
    let (w, h) = if rotated {
        let side = (len * 1.15).max(480.0) as usize;
        (side, side)
    } else {
        (
            ((len * 1.25) as usize).max(640),
            ((height * 2.5) as usize).max(360),
        )
    };
    let mut s = if bg_clutter {
        Scene::cluttered(w, h, rng)
    } else {
        Scene::plain(w, h, rng.range(90.0, 170.0))
    };
    s.draw(
        &widths,
        &Placement {
            cx: w as f32 * 0.5,
            cy: h as f32 * 0.5,
            module,
            height,
            ..p
        },
    );
    s
}

const CONDITIONS: &[Condition] = &[
    Condition {
        name: "clean, 2-4 px modules",
        build: |rng, f, t| {
            let m = rng.range(2.0, 4.0);
            place(rng, f, t, m, Placement::default(), false, false)
        },
    },
    Condition {
        name: "any rotation",
        build: |rng, f, t| {
            let m = rng.range(2.0, 3.5);
            let angle = rng.range(0.0, std::f32::consts::TAU);
            place(
                rng,
                f,
                t,
                m,
                Placement {
                    angle,
                    ..Placement::default()
                },
                false,
                true,
            )
        },
    },
    Condition {
        name: "small: 1.5 px modules",
        build: |rng, f, t| {
            let angle = rng.range(-0.15, 0.15);
            place(
                rng,
                f,
                t,
                1.5,
                Placement {
                    angle,
                    ..Placement::default()
                },
                false,
                false,
            )
        },
    },
    Condition {
        name: "blur σ = 0.5 module",
        build: |rng, f, t| {
            let m = rng.range(2.5, 4.0);
            let angle = rng.range(-0.3, 0.3);
            let mut s = place(
                rng,
                f,
                t,
                m,
                Placement {
                    angle,
                    ..Placement::default()
                },
                false,
                false,
            );
            s.blur(0.5 * m);
            s
        },
    },
    Condition {
        name: "blur σ = 0.6 module",
        build: |rng, f, t| {
            let m = rng.range(2.5, 4.0);
            let angle = rng.range(-0.3, 0.3);
            let mut s = place(
                rng,
                f,
                t,
                m,
                Placement {
                    angle,
                    ..Placement::default()
                },
                false,
                false,
            );
            s.blur(0.6 * m);
            s
        },
    },
    Condition {
        name: "noise σ = 20",
        build: |rng, f, t| {
            let m = rng.range(2.5, 4.0);
            let angle = rng.range(-0.3, 0.3);
            let mut s = place(
                rng,
                f,
                t,
                m,
                Placement {
                    angle,
                    ..Placement::default()
                },
                false,
                false,
            );
            s.blur(0.3 * m);
            s.noise(20.0, rng);
            s
        },
    },
    Condition {
        name: "low contrast (40 levels) + noise 3",
        build: |rng, f, t| {
            let m = rng.range(2.5, 4.0);
            let p = Placement {
                angle: rng.range(-0.3, 0.3),
                dark: 110.0,
                light: 150.0,
                ..Placement::default()
            };
            let mut s = place(rng, f, t, m, p, false, false);
            s.blur(0.3 * m);
            s.noise(3.0, rng);
            s
        },
    },
    Condition {
        name: "uneven light (80% falloff)",
        build: |rng, f, t| {
            let m = rng.range(2.5, 4.0);
            let angle = rng.range(-0.3, 0.3);
            let mut s = place(
                rng,
                f,
                t,
                m,
                Placement {
                    angle,
                    ..Placement::default()
                },
                false,
                false,
            );
            s.blur(0.3 * m);
            s.uneven_light(0.8, rng.range(0.0, std::f32::consts::TAU));
            s.noise(2.0, rng);
            s
        },
    },
    Condition {
        name: "perspective (35%)",
        build: |rng, f, t| {
            let m = rng.range(2.5, 4.0);
            let p = Placement {
                angle: rng.range(-0.3, 0.3),
                perspective: 0.35,
                ..Placement::default()
            };
            let mut s = place(rng, f, t, m, p, false, false);
            s.blur(0.3 * m);
            s
        },
    },
    Condition {
        name: "print gain (+0.35 module)",
        build: |rng, f, t| {
            let m = rng.range(2.5, 4.0);
            let p = Placement {
                angle: rng.range(-0.3, 0.3),
                spread: 0.35,
                ..Placement::default()
            };
            let mut s = place(rng, f, t, m, p, false, false);
            s.blur(0.3 * m);
            s
        },
    },
    Condition {
        name: "inverted (light on dark)",
        build: |rng, f, t| {
            let m = rng.range(2.5, 4.0);
            let p = Placement {
                angle: rng.range(-0.3, 0.3),
                dark: 230.0,
                light: 30.0,
                ..Placement::default()
            };
            let mut s = place(rng, f, t, m, p, false, false);
            s.blur(0.3 * m);
            s.noise(3.0, rng);
            s
        },
    },
    Condition {
        name: "photo-like (all of the above, milder)",
        build: |rng, f, t| {
            let m = rng.range(2.0, 3.5);
            let p = Placement {
                angle: rng.range(0.0, std::f32::consts::TAU),
                perspective: rng.range(0.0, 0.25),
                dark: rng.range(20.0, 70.0),
                light: rng.range(170.0, 240.0),
                spread: rng.range(0.0, 0.2),
                ..Placement::default()
            };
            let mut s = place(rng, f, t, m, p, true, true);
            s.blur(rng.range(0.2, 0.45) * m);
            s.uneven_light(rng.range(0.0, 0.6), rng.range(0.0, std::f32::consts::TAU));
            s.noise(rng.range(2.0, 8.0), rng);
            s
        },
    },
];

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let n: usize = args
        .iter()
        .position(|a| a == "--n")
        .and_then(|i| args.get(i + 1)?.parse().ok())
        .unwrap_or(40);
    let write = args
        .iter()
        .position(|a| a == "--write")
        .and_then(|i| args.get(i + 1).cloned());
    let harder = args.iter().any(|a| a == "--harder");
    let only = args
        .iter()
        .position(|a| a == "--only")
        .and_then(|i| args.get(i + 1).cloned());
    let only_format = args
        .iter()
        .position(|a| a == "--format")
        .and_then(|i| Format::from_name(args.get(i + 1)?));
    let verbose = args.iter().any(|a| a == "-v");
    let min: Option<f64> = args
        .iter()
        .position(|a| a == "--min")
        .and_then(|i| args.get(i + 1)?.parse().ok());
    let max_wrong: Option<usize> = args
        .iter()
        .position(|a| a == "--max-wrong")
        .and_then(|i| args.get(i + 1)?.parse().ok());
    if let Some(dir) = &write {
        std::fs::create_dir_all(dir).expect("output directory");
    }
    let mut manifest = String::new();
    let options = Options {
        try_harder: harder,
        ..Options::default()
    };
    let formats: Vec<Format> = Format::ALL
        .into_iter()
        .filter(|f| *f != Format::QrCode && only_format.is_none_or(|o| o == *f))
        .collect();
    let mut table = String::from("| condition |");
    for f in &formats {
        let _ = write!(table, " {} |", f.name());
    }
    table.push_str(" all |\n|---|");
    for _ in 0..=formats.len() {
        table.push_str("--:|");
    }
    table.push('\n');
    let (mut misreads, mut total_ok, mut total) = (0, 0, 0);
    let mut time = 0.0f64;
    for (ci, c) in CONDITIONS.iter().enumerate() {
        if only
            .as_ref()
            .is_some_and(|o| !c.name.starts_with(o.as_str()))
        {
            continue;
        }
        let _ = write!(table, "| {} |", c.name);
        let mut row_ok = 0;
        for &f in &formats {
            let fi = Format::ALL.iter().position(|&x| x == f).unwrap_or(0);
            let mut ok = 0;
            for k in 0..n {
                let seed = (ci * 1000 + fi * 100_000 + k) as u64 + 1;
                let mut rng = Rng::new(seed);
                let text = random_text(&mut rng, f);
                let s = (c.build)(&mut rng, f, &text);
                let want = expected_text(f, &text);
                let gray = s.to_gray();
                let t0 = Instant::now();
                let found = decode_luma(&gray, s.width, s.height, &options);
                time += t0.elapsed().as_secs_f64();
                if found.iter().any(|b| b.format == f && b.text == want) {
                    ok += 1;
                } else if verbose {
                    eprintln!(
                        "miss [{}] {:?} {:?} seed {} -> {:?}",
                        c.name,
                        f,
                        want,
                        seed,
                        found
                            .iter()
                            .map(|b| (b.format, &b.text))
                            .collect::<Vec<_>>()
                    );
                }
                let wrong = found.iter().filter(|b| b.text != want).count();
                if wrong > 0 && verbose {
                    eprintln!(
                        "WRONG [{}] {:?} {:?} seed {} -> {:?}",
                        c.name,
                        f,
                        want,
                        seed,
                        found
                            .iter()
                            .map(|b| (b.format, &b.text, b.lines))
                            .collect::<Vec<_>>()
                    );
                }
                misreads += wrong;
                if let Some(dir) = &write {
                    let name = format!("c{ci:02}-{}-{k:03}.pgm", f.name());
                    std::fs::write(format!("{dir}/{name}"), s.to_pgm()).expect("write image");
                    let _ = writeln!(manifest, "{name}\t{}\t{}\t{}", f.name(), want, c.name);
                }
            }
            row_ok += ok;
            let _ = write!(table, " {:.0}% |", 100.0 * ok as f64 / n as f64);
        }
        total_ok += row_ok;
        total += n * formats.len();
        let _ = writeln!(
            table,
            " {:.0}% |",
            100.0 * row_ok as f64 / (n * formats.len()) as f64
        );
    }
    print!("{table}");
    println!(
        "\n{} images, {} read ({:.1}%), {} wrong results reported, {:.2} ms per image on average{}",
        total,
        total_ok,
        100.0 * total_ok as f64 / total.max(1) as f64,
        misreads,
        1000.0 * time / total.max(1) as f64,
        if harder { " (try_harder)" } else { "" }
    );
    if let Some(dir) = &write {
        std::fs::write(format!("{dir}/manifest.tsv"), manifest).expect("write manifest");
    }
    let rate = 100.0 * total_ok as f64 / total.max(1) as f64;
    if min.is_some_and(|m| rate < m) || max_wrong.is_some_and(|m| misreads > m) {
        eprintln!(
            "below the floor: {rate:.1}% read (at least {min:?}), {misreads} wrong (at most {max_wrong:?})"
        );
        std::process::exit(1);
    }
}
