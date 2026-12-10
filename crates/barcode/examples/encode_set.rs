//! Writes the encoder's symbols as clean PGM images with a manifest, for
//! `bench/encode.py` to read back with zxing-cpp (the independent check of
//! the encoder; this crate's own decoder reads them in `tests/encode.rs`).
//!
//! Every QR version at every level with a spread of masks and segment
//! mixes (numeric, alphanumeric, byte, Kanji, ECI), and every 1D format
//! with random valid content and options.
//!
//! cargo run --release -p limetools-barcode --example encode_set -- OUT_DIR
//!
//! `OUT_DIR/manifest.tsv`: `file<TAB>format<TAB>hex of the expected text
//! (UTF-8)<TAB>details`.

use barcode::Ec;
use barcode::Format;
use barcode::encode::{LinearOptions, QrCode, QrOptions, encode_linear, encode_qr};
use std::fmt::Write as _;
use std::fs;
use std::path::Path;

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

fn write_pgm(path: &Path, w: usize, h: usize, px: &[u8]) {
    let mut out = format!("P5\n{w} {h}\n255\n").into_bytes();
    out.extend_from_slice(px);
    fs::write(path, out).expect("write");
}

fn qr_image(q: &QrCode, scale: usize) -> (usize, Vec<u8>) {
    let side = (q.size + 8) * scale;
    let mut px = vec![255u8; side * side];
    for r in 0..q.size {
        for c in 0..q.size {
            if q.is_dark(r, c) {
                for y in 0..scale {
                    let row = ((r + 4) * scale + y) * side;
                    px[row + (c + 4) * scale..row + (c + 5) * scale].fill(0);
                }
            }
        }
    }
    (side, px)
}

fn hex(s: &str) -> String {
    s.bytes().fold(String::new(), |mut o, b| {
        let _ = write!(o, "{b:02x}");
        o
    })
}

/// Text that fills about `bytes` bytes, from pieces that exercise every
/// mode: digit runs, uppercase runs, lowercase, accents, Japanese.
fn mixed_text(rng: &mut Rng, bytes: usize) -> String {
    const PIECES: [&str; 10] = [
        "0123456789",
        "4006381333931",
        "HELLO WORLD ",
        "HTTPS://LIMEKIT.NET/",
        "lime kit ",
        "café ",
        "Grüße ",
        "日本語",
        "テスト",
        "&?=/%",
    ];
    let mut s = String::new();
    while s.len() < bytes {
        s.push_str(PIECES[rng.below(PIECES.len())]);
    }
    while s.len() > bytes {
        s.pop();
    }
    if s.is_empty() {
        s.push('7');
    }
    s
}

fn main() {
    let dir = std::env::args().nth(1).expect("usage: encode_set OUT_DIR");
    let dir = Path::new(&dir);
    fs::create_dir_all(dir).expect("mkdir");
    let mut manifest = String::new();
    let mut rng = Rng(0x2545_f491_4f6c_dd1d);
    let sjis = |c: char| match c {
        '日' => Some(0x93fa),
        '本' => Some(0x967b),
        '語' => Some(0x8cea),
        'テ' => Some(0x8365),
        'ス' => Some(0x8358),
        'ト' => Some(0x8367),
        _ => None,
    };
    let mut count = 0;
    for version in 1..=40u8 {
        for ec in Ec::ALL {
            // Two symbols each: one auto mask, one fixed; Kanji and ECI on
            // some.
            for k in 0..2 {
                let cap = barcode::encode::qr::capacity_bytes(version, ec);
                let text = mixed_text(&mut rng, cap.saturating_sub(6).max(1));
                let kanji = (version as usize + k) % 3 == 0;
                let eci = (version as usize + k) % 5 == 0;
                let options = QrOptions {
                    ec,
                    min_version: version,
                    mask: (k == 1).then_some(rng.below(8) as u8),
                    eci: eci.then_some(26),
                    kanji: if kanji { Some(&sjis) } else { None },
                    ..QrOptions::default()
                };
                let q = encode_qr(&text, &options).expect("fits");
                let (side, px) = qr_image(&q, if q.size > 100 { 3 } else { 4 });
                let name = format!("qr-v{version:02}-{}-{k}.pgm", ec.letter());
                write_pgm(&dir.join(&name), side, side, &px);
                let _ = writeln!(
                    manifest,
                    "{name}\tqr_code\t{}\tv{} {} mask {} kanji {kanji} eci {eci}",
                    hex(&text),
                    q.version,
                    ec.letter(),
                    q.mask
                );
                count += 1;
            }
        }
    }
    // One dimensional.
    let digits = |rng: &mut Rng, n: usize| -> String {
        (0..n)
            .map(|_| (b'0' + rng.below(10) as u8) as char)
            .collect()
    };
    for i in 0..40 {
        let mut cases: Vec<(Format, Vec<u8>, LinearOptions)> = Vec::new();
        let o = LinearOptions::default();
        cases.push((Format::Ean13, digits(&mut rng, 12).into_bytes(), o));
        cases.push((Format::Ean8, digits(&mut rng, 7).into_bytes(), o));
        cases.push((Format::UpcA, digits(&mut rng, 11).into_bytes(), o));
        let system = if i % 2 == 0 { "0" } else { "1" };
        cases.push((
            Format::UpcE,
            format!("{system}{}", digits(&mut rng, 6)).into_bytes(),
            o,
        ));
        // Code 128: digits, text, controls and Latin-1 mixed; GS1 some.
        let mut t = Vec::new();
        for _ in 0..4 + rng.below(16) {
            match rng.below(5) {
                0 | 1 => {
                    let n = 1 + rng.below(8);
                    t.extend(digits(&mut rng, n).bytes())
                }
                2 => t.push(b' ' + rng.below(95) as u8),
                3 => t.push(b'a' + rng.below(26) as u8),
                _ => t.push(if rng.below(2) == 0 { 0xe9 } else { b'\t' }),
            }
        }
        cases.push((Format::Code128, t, o));
        let mut g = format!("01{}", digits(&mut rng, 14)).into_bytes();
        g.extend(b"\x1d10");
        let n = 1 + rng.below(6);
        g.extend(digits(&mut rng, n).bytes());
        cases.push((Format::Code128, g, LinearOptions { gs1: true, ..o }));
        let alpha = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ-. $/+%";
        let c39: Vec<u8> = (0..3 + rng.below(10))
            .map(|_| alpha[rng.below(alpha.len())])
            .collect();
        let wide = [2.0, 2.5, 3.0][i % 3];
        cases.push((
            Format::Code39,
            c39,
            LinearOptions {
                check: i % 2 == 0,
                wide,
                ..o
            },
        ));
        let n = 6 + 2 * rng.below(6);
        cases.push((
            Format::Itf,
            digits(&mut rng, n).into_bytes(),
            LinearOptions { wide, ..o },
        ));
        let cb = b"0123456789-$:/.+";
        let mut c: Vec<u8> = vec![b"ABCD"[rng.below(4)]];
        c.extend((0..3 + rng.below(10)).map(|_| cb[rng.below(cb.len())]));
        c.push(b"ABCD"[rng.below(4)]);
        cases.push((Format::Codabar, c, LinearOptions { wide, ..o }));
        for (j, (format, text, options)) in cases.into_iter().enumerate() {
            let l = encode_linear(format, &text, &options).expect("valid");
            let scale = 3.0f32;
            let total = l.modules() + (l.quiet[0] + l.quiet[1]) as f32;
            let w = (total * scale).ceil() as usize + 2;
            let h = 80;
            let mut row = vec![255u8; w];
            let mut x = l.quiet[0] as f32 * scale;
            for (k, &e) in l.widths.iter().enumerate() {
                let end = x + e * scale;
                if k % 2 == 0 {
                    row[x.round() as usize..end.round() as usize].fill(0);
                }
                x = end;
            }
            let px: Vec<u8> = (0..h).flat_map(|_| row.iter().copied()).collect();
            let name = format!("{}-{i:02}-{j}.pgm", format.name());
            write_pgm(&dir.join(&name), w, h, &px);
            let _ = writeln!(
                manifest,
                "{name}\t{}\t{}\twide {} check {} gs1 {}",
                format.name(),
                hex(&l.text),
                options.wide,
                options.check,
                options.gs1
            );
            count += 1;
        }
    }
    fs::write(dir.join("manifest.tsv"), manifest).expect("manifest");
    println!("{count} symbols in {}", dir.display());
}
