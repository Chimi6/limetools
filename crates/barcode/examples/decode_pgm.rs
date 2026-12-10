//! Decodes PGM (P5) files and prints one line per result:
//! `file<TAB>format<TAB>text<TAB>milliseconds` (for a QR code, the text
//! field is `q:<charset runs>:<hex bytes>`), or `file<TAB>-<TAB><TAB>ms`
//! when nothing was found. Used by `bench/compare.py`.
//!
//! cargo run --release -p limetools-barcode --example decode_pgm -- [--harder] FILE...

use barcode::{Decoder, Options};
use std::time::Instant;

fn read_pgm(bytes: &[u8]) -> Option<(usize, usize, &[u8])> {
    let mut fields = Vec::new();
    let mut i = 0;
    while fields.len() < 4 {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if bytes.get(i) == Some(&b'#') {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        let start = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if start == i {
            return None;
        }
        fields.push(std::str::from_utf8(&bytes[start..i]).ok()?);
    }
    if fields[0] != "P5" || fields[3] != "255" {
        return None;
    }
    let w: usize = fields[1].parse().ok()?;
    let h: usize = fields[2].parse().ok()?;
    Some((w, h, bytes.get(i + 1..i + 1 + w * h)?))
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let options = Options {
        try_harder: args.iter().any(|a| a == "--harder"),
        ..Options::default()
    };
    let mut decoder = Decoder::new();
    for file in args.iter().filter(|a| !a.starts_with("--")) {
        let bytes = std::fs::read(file).expect("read file");
        let Some((w, h, gray)) = read_pgm(&bytes) else {
            eprintln!("{file}: not an 8-bit binary PGM");
            continue;
        };
        let t = Instant::now();
        let found = decoder.decode_luma(gray, w, h, &options);
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        if found.is_empty() {
            println!("{file}\t-\t\t{ms:.3}");
        }
        for b in found {
            if let Some(q) = &b.qr {
                let chunks: Vec<String> = q
                    .chunks
                    .iter()
                    .map(|(l, a, e)| format!("{l},{a},{e}"))
                    .collect();
                let hex: String = b.bytes.iter().map(|x| format!("{x:02x}")).collect();
                println!(
                    "{file}\t{}\tq:{}:{hex}\t{ms:.3}",
                    b.format.name(),
                    chunks.join(";")
                );
                continue;
            }
            let text: String = b
                .text
                .chars()
                .map(|c| if c == '\t' || c == '\n' { ' ' } else { c })
                .collect();
            println!("{file}\t{}\t{}\t{ms:.3}", b.format.name(), text);
        }
    }
}
