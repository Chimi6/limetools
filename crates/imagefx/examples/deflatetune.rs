//! Tunes the DEFLATE effort levels: compresses a raw RGBA sprite sheet as
//! the PNG encoder would (palette indices, filter none) with a grid of
//! settings, and prints size and time.
//!
//! cargo run --release -p limetools-imagefx --example deflatetune -- sheet.rgba 2560 1920
use std::time::Instant;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let rgba = std::fs::read(&a[1]).expect("read");
    let (w, h): (usize, usize) = (a[2].parse().expect("width"), a[3].parse().expect("height"));
    let mut colors: Vec<u32> = Vec::new();
    let mut raw = Vec::with_capacity(w * h + h);
    for y in 0..h {
        raw.push(0);
        for x in 0..w {
            let o = (y * w + x) * 4;
            let k = u32::from_le_bytes(rgba[o..o + 4].try_into().expect("4"));
            let i = colors.iter().position(|&c| c == k).unwrap_or_else(|| {
                colors.push(k);
                colors.len() - 1
            });
            raw.push(i as u8);
        }
    }
    let mut d = imagefx::deflate::Deflater::new();
    let grid: &[(usize, usize, bool, usize)] = &[
        (128, 258, true, 0),
        (64, 32, true, 1),
        (128, 64, true, 2),
        (256, 64, true, 3),
        (256, 128, true, 3),
        (512, 128, true, 4),
        (1024, 128, true, 4),
        (1024, 258, true, 4),
        (2048, 258, true, 6),
        (4096, 258, true, 8),
    ];
    for &(chain, nice, lazy, it) in grid {
        let t = Instant::now();
        let mut out = Vec::new();
        d.deflate_tuned(&raw, chain, nice, lazy, it, &mut out);
        println!(
            "chain {chain:5} nice {nice:3} iter {it}: {:7} bytes {:7.1} ms",
            out.len(),
            t.elapsed().as_secs_f64() * 1000.0
        );
    }
}
