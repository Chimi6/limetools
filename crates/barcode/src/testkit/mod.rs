//! Test support, never in the shipped module (feature `testkit`): an
//! encoder for every format and a renderer of camera-like scenes.

pub mod encode;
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
