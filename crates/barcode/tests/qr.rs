//! QR codes end to end: encoded by the test kit, drawn into scenes,
//! decoded from the pixels.

use barcode::testkit::qr::{self, Level, QrPlacement, Segment};
use barcode::testkit::{Rng, Scene};
use barcode::{Format, Options, decode_luma};

fn scene_with(sym: &qr::Symbol, p: QrPlacement, w: usize, h: usize) -> Scene {
    let mut s = Scene::plain(w, h, 150.0);
    qr::draw(
        &mut s,
        sym,
        &QrPlacement {
            cx: w as f32 / 2.0,
            cy: h as f32 / 2.0,
            ..p
        },
    );
    s
}

fn texts(s: &Scene) -> Vec<String> {
    decode_luma(&s.to_gray(), s.width, s.height, &Options::default())
        .into_iter()
        .filter(|b| b.format == Format::QrCode)
        .map(|b| b.text)
        .collect()
}

#[test]
fn clean_symbols_of_several_versions() {
    for (v, ec) in [
        (1, Level::M),
        (2, Level::L),
        (5, Level::Q),
        (7, Level::H),
        (10, Level::M),
        (25, Level::L),
        (40, Level::H),
    ] {
        let text = format!("QR v{v}");
        let sym = qr::encode_text(text.as_bytes(), ec, v, None).unwrap();
        assert_eq!(sym.version, v);
        let side = (sym.n as f32 * 3.0 + 60.0) as usize;
        let s = scene_with(
            &sym,
            QrPlacement {
                module: 3.0,
                ..Default::default()
            },
            side,
            side,
        );
        assert_eq!(texts(&s), [text], "version {v}");
    }
}

#[test]
fn rotated_inverted_mirrored() {
    let sym = qr::encode_text(b"HELLO 123", Level::Q, 2, None).unwrap();
    for (angle, inverted, mirrored) in [
        (0.5, false, false),
        (2.2, true, false),
        (4.0, false, true),
        (1.0, true, true),
    ] {
        let p = QrPlacement {
            module: 4.0,
            angle,
            inverted,
            mirrored,
            ..Default::default()
        };
        let s = scene_with(&sym, p, 260, 260);
        assert_eq!(
            texts(&s),
            ["HELLO 123"],
            "angle {angle} inverted {inverted} mirrored {mirrored}"
        );
    }
}

#[test]
fn perspective_and_blur() {
    let sym = qr::encode_text(b"https://example.org/a/b/c?d=e", Level::M, 1, None).unwrap();
    let p = QrPlacement {
        module: 5.0,
        angle: 0.3,
        yaw: 0.3,
        pitch: 0.2,
        ..Default::default()
    };
    let mut s = scene_with(&sym, p, 400, 400);
    s.blur(1.5);
    let mut rng = Rng::new(3);
    s.noise(6.0, &mut rng);
    assert_eq!(texts(&s), ["https://example.org/a/b/c?d=e"]);
}

#[test]
fn two_symbols_and_segments() {
    let a = qr::encode_segments(
        &[
            Segment::Eci(26),
            Segment::Bytes("Grüße".as_bytes().to_vec()),
        ],
        Level::M,
        1,
        None,
    )
    .unwrap();
    let b = qr::encode_text(b"0123456789", Level::H, 1, None).unwrap();
    let mut s = Scene::plain(500, 260, 200.0);
    qr::draw(
        &mut s,
        &a,
        &QrPlacement {
            cx: 130.0,
            cy: 130.0,
            module: 4.0,
            ..Default::default()
        },
    );
    qr::draw(
        &mut s,
        &b,
        &QrPlacement {
            cx: 370.0,
            cy: 130.0,
            module: 4.0,
            angle: 0.7,
            ..Default::default()
        },
    );
    let mut got = texts(&s);
    got.sort();
    assert_eq!(got, ["0123456789", "Grüße"]);
}

#[test]
fn damage_to_the_limit() {
    let mut rng = Rng::new(11);
    for ec in [Level::L, Level::M, Level::Q, Level::H] {
        let mut sym = qr::encode_text(b"damaged but readable", ec, 4, None).unwrap();
        let k = qr::correctable(&sym);
        qr::damage(&mut sym, k, &mut rng);
        let s = scene_with(
            &sym,
            QrPlacement {
                module: 3.0,
                ..Default::default()
            },
            220,
            220,
        );
        assert_eq!(texts(&s), ["damaged but readable"], "{ec:?}");
    }
}

/// Hostile input never panics (a panic is a trap in the WebAssembly
/// module) and never reads a symbol that is not there: noise, symbols cut
/// by the picture's edge, tiny and huge modules, damage far past the
/// correction limit, random module grids.
#[test]
fn hostile_input() {
    for seed in 0..60u64 {
        let mut rng = Rng::new(seed + 500);
        let (w, h) = (24 + rng.below(300), 24 + rng.below(300));
        let mut s = Scene::plain(w, h, rng.range(0.0, 255.0));
        let v = 1 + rng.below(12);
        let mut sym = qr::encode_text(b"cut, crushed or crumpled", Level::L, v, None).unwrap();
        let expect_none = seed % 3 == 0;
        if expect_none {
            // Far past the limit: every module flipped at random.
            for m in sym.modules.iter_mut() {
                *m = rng.below(2) == 0;
            }
        }
        let p = QrPlacement {
            cx: rng.range(-50.0, w as f32 + 50.0),
            cy: rng.range(-50.0, h as f32 + 50.0),
            module: rng.range(0.6, 9.0),
            angle: rng.range(0.0, 6.3),
            yaw: rng.range(0.0, 0.5),
            pitch: rng.range(0.0, 0.5),
            inverted: rng.below(2) == 0,
            ..QrPlacement::default()
        };
        qr::draw(&mut s, &sym, &p);
        s.noise(rng.range(0.0, 40.0), &mut rng);
        for try_harder in [false, true] {
            let found = decode_luma(
                &s.to_gray(),
                w,
                h,
                &Options {
                    try_harder,
                    ..Options::default()
                },
            );
            for b in found.iter().filter(|b| b.format == Format::QrCode) {
                assert_eq!(b.text, "cut, crushed or crumpled", "seed {seed}");
                assert!(!expect_none, "seed {seed}: read a random grid");
            }
        }
    }
}

/// Writes the perspective test's scene to `$QR_SCENE` (for `qr_debug`).
#[test]
#[ignore]
fn write_perspective_scene() {
    let sym = qr::encode_text(b"https://example.org/a/b/c?d=e", Level::M, 1, None).unwrap();
    let p = QrPlacement {
        module: 5.0,
        angle: 0.3,
        yaw: 0.3,
        pitch: 0.2,
        ..Default::default()
    };
    let mut s = scene_with(&sym, p, 400, 400);
    s.blur(1.5);
    let mut rng = Rng::new(3);
    s.noise(6.0, &mut rng);
    std::fs::write(std::env::var("QR_SCENE").unwrap(), s.to_pgm()).unwrap();
}
