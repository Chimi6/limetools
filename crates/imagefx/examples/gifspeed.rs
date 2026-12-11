//! Times the indexed GIF writer on a pixel-art animation (128x96, 24
//! frames, 32 colours, a dithered ground and a moving sprite), split into
//! LZW alone and the whole writer, to find where the time goes.
//!
//! cargo run --release -p limetools-imagefx --example gifspeed
use imagefx::gif::{GifEncoder, GifOptions};
use imagefx::lzw::LzwEncoder;
use std::time::Instant;

fn main() {
    let (w, h, n) = (128usize, 96usize, 24usize);
    let palette: Vec<[u8; 3]> = (0..32u32)
        .map(|i| [(i * 37) as u8, (i * 91) as u8, (i * 53) as u8])
        .collect();
    let frames: Vec<Vec<u16>> = (0..n)
        .map(|t| {
            (0..w * h)
                .map(|i| {
                    let (x, y) = (i % w, i / w);
                    let mut v = 31u16; // transparent: the palette's free slot
                    if y > h * 3 / 4 {
                        v = (1 + ((x / 2 + t) % 4 + (y & 1)) % 6) as u16;
                    }
                    if y < h * 3 / 10 && (x * 7 + y * 3) % 23 < 9 {
                        v = (1 + (x + y) % 30) as u16;
                    }
                    let cx = (w / 5 + t * w * 6 / 10 / n) as i32;
                    let (dx, dy) = (x as i32 - cx, y as i32 - (h / 2) as i32);
                    if dx * dx + dy * dy * 2 < 200 {
                        v = (1 + (dx + 3 * dy + 64).rem_euclid(30)) as u16;
                    }
                    if v == 31 && (x + y) % 2 == 0 && y > h * 6 / 10 {
                        v = 2;
                    }
                    if v == 31 { imagefx::CLEAR } else { v }
                })
                .collect()
        })
        .collect();
    let runs = 200;
    let t = Instant::now();
    let mut size = 0;
    for _ in 0..runs {
        let mut g = GifEncoder::new(GifOptions {
            width: w as u16,
            height: h as u16,
            repeat: 0,
            global_palette: Some(palette[..31].to_vec()),
            optimize: true,
        });
        for f in &frames {
            g.push(f, None, 80);
        }
        size = g.finish().len();
    }
    println!(
        "writer: {:.3} ms a GIF, {size} bytes",
        t.elapsed().as_secs_f64() * 1000.0 / runs as f64
    );
    let bytes: Vec<Vec<u8>> = frames
        .iter()
        .map(|f| f.iter().map(|&c| c.min(31) as u8).collect())
        .collect();
    let mut e = LzwEncoder::new();
    let t = Instant::now();
    for _ in 0..runs {
        let mut out = Vec::new();
        for f in &bytes {
            e.encode(f, 5, &mut out);
        }
    }
    println!(
        "LZW of whole frames: {:.3} ms",
        t.elapsed().as_secs_f64() * 1000.0 / runs as f64
    );
}
