//! Round trips: encode, draw, decode, for every format.

use barcode::testkit::{Placement, Rng, Scene, encode, expected_text};
use barcode::{Format, Options, decode_luma};

fn scene(format: Format, text: &str, p: Placement, w: usize, h: usize) -> Scene {
    let widths = encode(format, text, 2.5).expect("encodable");
    let mut s = Scene::plain(w, h, 128.0);
    s.draw(
        &widths,
        &Placement {
            cx: w as f32 / 2.0,
            cy: h as f32 / 2.0,
            ..p
        },
    );
    s
}

fn reads(s: &Scene, format: Format, text: &str, options: &Options) -> bool {
    let want = expected_text(format, text);
    let found = decode_luma(&s.to_gray(), s.width, s.height, options);
    found.iter().any(|b| b.format == format && b.text == want)
}

const SAMPLES: [(Format, &str); 9] = [
    (Format::Ean13, "400638133393"),
    (Format::UpcA, "03600029145"),
    (Format::Ean8, "9638507"),
    (Format::UpcE, "0425261"),
    (Format::Code128, "Hello, World! 12345678"),
    (Format::Code39, "CODE-39 TEST"),
    (Format::Itf, "00012345678905"),
    (Format::Codabar, "A40156B"),
    (Format::Code128, "1234567890"),
];

#[test]
fn every_format_reads_clean() {
    for (format, text) in SAMPLES {
        let s = scene(format, text, Placement::default(), 900, 240);
        assert!(
            reads(&s, format, text, &Options::default()),
            "{format:?} {text}"
        );
    }
}

#[test]
fn every_format_reads_rotated_and_upside_down() {
    for (format, text) in SAMPLES {
        for deg in [0.0f32, 30.0, 90.0, 135.0, 180.0, 250.0] {
            let p = Placement {
                angle: deg.to_radians(),
                module: 2.5,
                ..Placement::default()
            };
            let s = scene(format, text, p, 700, 700);
            assert!(
                reads(&s, format, text, &Options::default()),
                "{format:?} {text} at {deg}"
            );
        }
    }
}

#[test]
fn blur_noise_and_light() {
    let mut rng = Rng::new(7);
    for (format, text) in SAMPLES {
        let mut s = scene(
            format,
            text,
            Placement {
                module: 2.5,
                angle: 0.2,
                ..Placement::default()
            },
            900,
            420,
        );
        s.blur(1.2);
        s.uneven_light(0.6, 0.5);
        s.noise(6.0, &mut rng);
        assert!(
            reads(&s, format, text, &Options::default()),
            "{format:?} {text}"
        );
    }
}

#[test]
fn several_codes_in_one_image() {
    let mut s = Scene::plain(900, 700, 140.0);
    let items = [
        (Format::Ean13, "590123412345", 200.0, 150.0, 0.0),
        (Format::Code128, "LIMETOOLS", 650.0, 150.0, 0.5),
        (Format::Code39, "ABC123", 220.0, 500.0, 1.4),
        (Format::Itf, "123456", 650.0, 520.0, -0.3),
    ];
    for (f, t, x, y, a) in items {
        let widths = encode(f, t, 2.5).unwrap();
        s.draw(
            &widths,
            &Placement {
                cx: x,
                cy: y,
                angle: a,
                module: 2.0,
                height: 60.0,
                ..Placement::default()
            },
        );
    }
    let found = decode_luma(&s.to_gray(), s.width, s.height, &Options::default());
    for (f, t, ..) in items {
        let want = expected_text(f, t);
        assert!(
            found.iter().any(|b| b.format == f && b.text == want),
            "{f:?} {t}: {found:?}"
        );
    }
    assert_eq!(found.len(), items.len(), "{found:?}");
}

#[test]
fn nothing_in_noise_or_clutter() {
    let mut rng = Rng::new(99);
    for _ in 0..20 {
        let mut s = Scene::cluttered(640, 480, &mut rng);
        s.noise(8.0, &mut rng);
        let found = decode_luma(
            &s.to_gray(),
            s.width,
            s.height,
            &Options {
                try_harder: true,
                ..Options::default()
            },
        );
        assert!(found.is_empty(), "{found:?}");
    }
}

#[test]
fn corners_cover_the_code() {
    let s = scene(
        Format::Ean13,
        "400638133393",
        Placement {
            module: 3.0,
            ..Placement::default()
        },
        640,
        240,
    );
    let found = decode_luma(&s.to_gray(), s.width, s.height, &Options::default());
    let (x, y, w, h) = found[0].bbox();
    // 95 modules of 3 px centred at 320: bars from 177.5 to 462.5.
    assert!(
        (x - 177.5).abs() < 4.0 && (x + w - 462.5).abs() < 4.0,
        "{x} {w}"
    );
    assert!(y > 80.0 && y + h < 160.0 && h > 10.0, "{y} {h}");
}
