//! Writes the photo-like fixtures in `tests/fixtures` (deterministic):
//! cluttered backgrounds, perspective, blur, uneven light, noise.
//!
//! cargo run --release -p limetools-barcode --features testkit --example fixtures

use barcode::Format;
use barcode::testkit::{Placement, Rng, Scene, encode, expected_text};
use std::fmt::Write as _;

struct Code {
    format: Format,
    text: &'static str,
    cx: f32,
    cy: f32,
    module: f32,
    angle_deg: f32,
    perspective: f32,
}

#[allow(clippy::too_many_arguments)]
fn code(
    format: Format,
    text: &'static str,
    cx: f32,
    cy: f32,
    module: f32,
    angle_deg: f32,
    perspective: f32,
) -> Code {
    Code {
        format,
        text,
        cx,
        cy,
        module,
        angle_deg,
        perspective,
    }
}

struct Fixture {
    name: &'static str,
    w: usize,
    h: usize,
    codes: Vec<Code>,
    blur: f32,
    light: f32,
    noise: f32,
    dark: f32,
    bright: f32,
}

fn main() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures");
    std::fs::create_dir_all(dir).unwrap();
    let f = |name, w, h, codes, blur, light, noise, dark, bright| Fixture {
        name,
        w,
        h,
        codes,
        blur,
        light,
        noise,
        dark,
        bright,
    };
    let fixtures = vec![
        f(
            "ean13-tilted",
            420,
            300,
            vec![code(
                Format::Ean13,
                "400638133393",
                210.0,
                150.0,
                2.6,
                18.0,
                0.15,
            )],
            0.9,
            0.3,
            4.0,
            30.0,
            225.0,
        ),
        f(
            "upca-upside-down",
            400,
            300,
            vec![code(
                Format::UpcA,
                "03600029145",
                200.0,
                150.0,
                2.5,
                184.0,
                0.1,
            )],
            0.8,
            0.2,
            3.0,
            25.0,
            230.0,
        ),
        f(
            "ean8-small",
            320,
            240,
            vec![code(Format::Ean8, "9638507", 160.0, 120.0, 1.8, -7.0, 0.0)],
            0.6,
            0.1,
            3.0,
            30.0,
            220.0,
        ),
        f(
            "upce-dim",
            320,
            240,
            vec![code(Format::UpcE, "0425261", 160.0, 120.0, 2.4, 3.0, 0.05)],
            0.8,
            0.0,
            3.0,
            95.0,
            150.0,
        ),
        f(
            "code128-perspective",
            480,
            300,
            vec![code(
                Format::Code128,
                "LIMEKIT 2026",
                240.0,
                150.0,
                2.2,
                -12.0,
                0.35,
            )],
            0.7,
            0.3,
            4.0,
            25.0,
            230.0,
        ),
        f(
            "code39-shadow",
            480,
            300,
            vec![code(
                Format::Code39,
                "LIME-42",
                240.0,
                150.0,
                1.7,
                95.0,
                0.1,
            )],
            0.7,
            0.8,
            3.0,
            30.0,
            235.0,
        ),
        f(
            "itf14-carton",
            520,
            300,
            vec![code(
                Format::Itf,
                "15400141288763",
                260.0,
                150.0,
                2.0,
                -4.0,
                0.1,
            )],
            0.9,
            0.4,
            5.0,
            45.0,
            200.0,
        ),
        f(
            "codabar-library",
            420,
            300,
            vec![code(
                Format::Codabar,
                "A31117013206375B",
                210.0,
                150.0,
                1.7,
                33.0,
                0.1,
            )],
            0.6,
            0.2,
            4.0,
            30.0,
            225.0,
        ),
        f(
            "multi-three",
            560,
            420,
            vec![
                code(Format::Ean13, "590123412345", 150.0, 110.0, 1.8, 10.0, 0.0),
                code(Format::Code128, "BOX-0042", 430.0, 190.0, 1.8, -70.0, 0.1),
                code(Format::Itf, "00123456", 290.0, 320.0, 2.2, 170.0, 0.1),
            ],
            0.7,
            0.3,
            3.0,
            30.0,
            225.0,
        ),
        f("none-clutter", 400, 300, vec![], 0.8, 0.3, 4.0, 30.0, 225.0),
    ];
    let mut manifest = String::from(
        "# file\tformat\ttext (one line per code; a file with none expects nothing)\n",
    );
    for (k, fx) in fixtures.iter().enumerate() {
        let mut rng = Rng::new(4242 + k as u64);
        let mut s = Scene::cluttered(fx.w, fx.h, &mut rng);
        for c in &fx.codes {
            let widths = encode(c.format, c.text, 2.6).expect("encodable");
            let total: f32 = widths.iter().sum();
            s.draw(
                &widths,
                &Placement {
                    cx: c.cx,
                    cy: c.cy,
                    module: c.module,
                    height: (total * c.module * 0.35).max(36.0),
                    angle: c.angle_deg.to_radians(),
                    perspective: c.perspective,
                    dark: fx.dark,
                    light: fx.bright,
                    spread: 0.1,
                    ..Placement::default()
                },
            );
            let _ = writeln!(
                manifest,
                "{}.pgm\t{}\t{}",
                fx.name,
                c.format.name(),
                expected_text(c.format, c.text)
            );
        }
        if fx.codes.is_empty() {
            let _ = writeln!(manifest, "{}.pgm", fx.name);
        }
        s.blur(fx.blur);
        s.uneven_light(fx.light, rng.range(0.0, 6.0));
        s.noise(fx.noise, &mut rng);
        std::fs::write(format!("{dir}/{}.pgm", fx.name), s.to_pgm()).unwrap();
    }
    std::fs::write(format!("{dir}/expected.tsv"), manifest).unwrap();
}
