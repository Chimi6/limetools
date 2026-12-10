//! Test support, never in the shipped module (feature `testkit`): an
//! encoder for every format and a renderer of camera-like scenes.

pub mod encode;
pub mod qr;
pub mod render;

pub use encode::{encode, expected_text};
pub use render::{Placement, Rng, Scene, read_pgm};

/// The forward runs of one scan line from `(x0, y0)` to `(x1, y1)`, and the
/// candidate regions' centres and directions, for debugging.
pub fn debug_line(
    gray: &[u8],
    width: usize,
    height: usize,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
) -> std::vec::Vec<f32> {
    let img = crate::image::Gray {
        data: gray,
        width,
        height,
    };
    let (dx, dy) = (x1 - x0, y1 - y0);
    let len = (dx * dx + dy * dy).sqrt();
    let line = crate::scan::Line {
        x: x0,
        y: y0,
        dx: dx / len,
        dy: dy / len,
        len: len as usize,
        open_start: true,
        open_end: true,
        across: 1.0,
    };
    let mut ws = crate::scan::Workspace::default();
    if !ws.read_line(&img, &line) {
        return std::vec::Vec::new();
    }
    ws.forward.w.clone()
}

/// The regions the locator finds: `(cx, cy, ux, uy, half_len, half_width)`.
pub fn debug_regions(gray: &[u8], width: usize, height: usize) -> std::vec::Vec<[f32; 6]> {
    let img = crate::image::Gray {
        data: gray,
        width,
        height,
    };
    let mut out = std::vec::Vec::new();
    crate::locate::locate(&img, 24, &mut out);
    out.iter()
        .map(|r| [r.cx, r.cy, r.ux, r.uy, r.half_len, r.half_width])
        .collect()
}

/// What the symbologies read from `widths` (light first, bars at odd
/// indices), forward only, for debugging.
pub fn debug_decode(widths: &[f32]) -> std::vec::Vec<(crate::Format, std::string::String)> {
    let runs = crate::scan::Runs {
        w: widths.to_vec(),
        pos: (0..=widths.len()).map(|i| i as f32).collect(),
    };
    let mut hits = std::vec::Vec::new();
    crate::decode::decode(&runs, crate::Formats::ALL, &mut hits);
    hits.iter()
        .map(|h| (h.format, h.bytes.iter().map(|&b| b as char).collect()))
        .collect()
}

/// Milliseconds the QR stages take on an image (binarize, find finders,
/// outlines, the whole QR pass), each the best of `reps`; and finders found.
pub fn profile_qr(gray: &[u8], width: usize, height: usize, reps: usize) -> [f64; 5] {
    use crate::qr::{binarize, finder};
    use std::time::Instant;
    let img = crate::image::Gray {
        data: gray,
        width,
        height,
    };
    let mut best = [f64::MAX; 5];
    let mut bin = binarize::Binary::default();
    let mut fs = std::vec::Vec::new();
    let mut ws = crate::qr::Workspace::default();
    let step = (width.min(height) / 360).clamp(1, 3);
    for _ in 0..reps {
        let t = Instant::now();
        binarize::binarize(&img, &mut bin);
        best[0] = best[0].min(t.elapsed().as_secs_f64() * 1e3);
        let t = Instant::now();
        finder::find(&bin, step, &mut fs);
        best[1] = best[1].min(t.elapsed().as_secs_f64() * 1e3);
        best[4] = fs.len() as f64;
        fs.sort_unstable_by_key(|f| core::cmp::Reverse(f.count));
        fs.truncate(30);
        let t = Instant::now();
        for f in fs.iter_mut() {
            finder::outline(&img, &bin, f);
        }
        best[2] = best[2].min(t.elapsed().as_secs_f64() * 1e3);
        let t = Instant::now();
        let _ = crate::qr::run(&img, &crate::Options::default(), &mut ws);
        best[3] = best[3].min(t.elapsed().as_secs_f64() * 1e3);
    }
    best
}

/// The QR detector's cut of an image (0 dark, 255 light), for debugging.
pub fn debug_binary(gray: &[u8], width: usize, height: usize) -> std::vec::Vec<u8> {
    let img = crate::image::Gray {
        data: gray,
        width,
        height,
    };
    let mut bin = crate::qr::binarize::Binary::default();
    crate::qr::binarize::binarize(&img, &mut bin);
    bin.bits
        .iter()
        .map(|&b| if b != 0 { 0 } else { 255 })
        .collect()
}

/// The QR detector's view of an image, for debugging: each finder found
/// (centre, module, rows, polarity, outline) and each triple tried.
pub fn debug_qr(
    gray: &[u8],
    width: usize,
    height: usize,
    step: usize,
) -> std::vec::Vec<std::string::String> {
    use crate::qr::{binarize, detect, finder};
    let img = crate::image::Gray {
        data: gray,
        width,
        height,
    };
    let mut bin = binarize::Binary::default();
    binarize::binarize(&img, &mut bin);
    let mut fs = std::vec::Vec::new();
    finder::find(&bin, step, &mut fs);
    let mut out = std::vec::Vec::new();
    for f in fs.iter_mut() {
        finder::outline(&img, &bin, f);
        out.push(std::format!(
            "finder ({:.1},{:.1}) m {:.2} rows {} inv {} quad {:?}",
            f.c.x,
            f.c.y,
            f.module,
            f.count,
            f.inverted,
            f.quad.map(|q| q.map(|p| (p.x as i32, p.y as i32)))
        ));
    }
    let mut w = detect::Work::default();
    for i in 0..fs.len() {
        for j in i + 1..fs.len() {
            for k in j + 1..fs.len() {
                if let Some((score, a, b, c)) = detect::triple(&fs[i], &fs[j], &fs[k]) {
                    let n = detect::estimate_sizes(&img, &bin, &a, &b, &c)[0];
                    let r = detect::read_triple(&img, &bin, &a, &b, &c, n, &mut w);
                    out.push(std::format!(
                        "triple {i} {j} {k} score {score:.2} n {n} -> {:?}\n    {}",
                        r.map(|f| crate::qr::data::text(&f.symbol.payload)),
                        detect::diagnose(&img, &bin, &a, &b, &c, n)
                    ));
                }
            }
        }
    }
    out
}
