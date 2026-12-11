//! Every symbol the encoder writes, drawn to pixels and read back by the
//! decoder (the whole image path: locate, sample, decode).

use barcode::encode::{
    Kind, LinearOptions, QrCode, QrOptions, Segment, encode_linear, encode_qr, encode_qr_bytes,
    encode_qr_segments,
};
use barcode::{Ec, Format, Formats, Options, decode_luma};

/// The symbol at `scale` pixels a module with a 4-module quiet zone.
fn qr_pixels(q: &QrCode, scale: usize) -> (Vec<u8>, usize) {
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
    (px, side)
}

fn read_qr(q: &QrCode) -> Vec<barcode::Barcode> {
    let scale = if q.size > 100 { 2 } else { 3 };
    let (px, side) = qr_pixels(q, scale);
    let o = Options {
        formats: Formats::NONE.with(Format::QrCode),
        try_harder: false,
    };
    decode_luma(&px, side, side, &o)
}

fn text_for(version: u8, ec: Ec, seed: usize) -> String {
    // Fill the version: mixed text, mostly bytes, sized from its capacity.
    let cap = barcode::encode::qr::capacity_bytes(version, ec);
    let len = cap.saturating_sub(4).max(1);
    let pieces = ["lime", "KIT-42 ", "2026", "é", "/?q=", "日本"];
    let mut s = String::new();
    let mut k = seed;
    while s.len() < len {
        s.push_str(pieces[k % pieces.len()]);
        k = k.wrapping_mul(7).wrapping_add(3);
    }
    while s.len() > len {
        s.pop();
    }
    s
}

#[test]
fn every_version_and_level_reads_back() {
    for version in 1..=40u8 {
        for ec in Ec::ALL {
            let text = text_for(version, ec, version as usize);
            let o = QrOptions {
                ec,
                min_version: version,
                ..Default::default()
            };
            let q = encode_qr(&text, &o).unwrap();
            assert_eq!(q.version, version, "{text}");
            let found = read_qr(&q);
            assert_eq!(found.len(), 1, "v{version} {ec:?} not read");
            assert_eq!(found[0].text, text, "v{version} {ec:?}");
            let info = found[0].qr.as_ref().unwrap();
            assert_eq!(
                (info.version, info.ec, info.mask),
                (version, ec.letter(), q.mask)
            );
        }
    }
}

#[test]
fn every_mask_reads_back() {
    for mask in 0..8 {
        for version in [1, 7, 23] {
            let o = QrOptions {
                ec: Ec::Q,
                min_version: version,
                mask: Some(mask),
                ..Default::default()
            };
            let q = encode_qr("https://limekit.net/tools/qr/qr-generator", &o).unwrap();
            let found = read_qr(&q);
            assert_eq!(found.len(), 1);
            assert_eq!(found[0].qr.as_ref().unwrap().mask, mask);
            assert_eq!(found[0].text, "https://limekit.net/tools/qr/qr-generator");
        }
    }
}

#[test]
fn mixed_modes_eci_and_kanji() {
    // A tiny Shift JIS map for the test (the browser loader builds the
    // full one from TextDecoder).
    let sjis = |c: char| match c {
        '日' => Some(0x93fa),
        '本' => Some(0x967b),
        '語' => Some(0x8cea),
        _ => None,
    };
    let text = "ORDER 0012345678901234 for café: 日本語 x3";
    for (eci, kanji) in [
        (None, false),
        (Some(26), false),
        (None, true),
        (Some(26), true),
    ] {
        let o = QrOptions {
            ec: Ec::M,
            eci,
            kanji: if kanji { Some(&sjis) } else { None },
            ..Default::default()
        };
        let q = encode_qr(text, &o).unwrap();
        let found = read_qr(&q);
        assert_eq!(found.len(), 1, "eci {eci:?} kanji {kanji}");
        let got = &found[0];
        if kanji && eci.is_none() {
            // The decoder reports Kanji runs as Shift JIS bytes, labelled.
            let chunks = &got.qr.as_ref().unwrap().chunks;
            assert!(chunks.iter().any(|c| c.0 == "shift_jis"), "{chunks:?}");
            let sj = chunks.iter().find(|c| c.0 == "shift_jis").unwrap();
            assert_eq!(
                &got.bytes[sj.1..sj.2],
                &[0x93, 0xfa, 0x96, 0x7b, 0x8c, 0xea]
            );
        } else {
            assert_eq!(got.text, text);
        }
    }
    // Kanji mode saves bits: 13 a character against 24.
    let plain = encode_qr("日本語日本語日本語", &QrOptions::default()).unwrap();
    let with = encode_qr(
        "日本語日本語日本語",
        &QrOptions {
            kanji: Some(&sjis),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(plain.data_bits, 4 + 8 + 9 * 24);
    assert_eq!(with.data_bits, 4 + 8 + 9 * 13);
}

#[test]
fn binary_and_explicit_segments() {
    let bytes: Vec<u8> = (0..=255).collect();
    let q = encode_qr_bytes(&bytes, &QrOptions::default()).unwrap();
    let found = read_qr(&q);
    assert_eq!(found[0].bytes, bytes);

    let segs = [
        Segment::StructuredAppend {
            index: 1,
            total: 3,
            parity: 0x5a,
        },
        Segment::Numeric(b"31415926"),
        Segment::Alnum(b"PI/2 $"),
        Segment::Bytes(b"done"),
    ];
    let q = encode_qr_segments(&segs, &QrOptions::default()).unwrap();
    let found = read_qr(&q);
    assert_eq!(found[0].text, "31415926PI/2 $done");
    assert_eq!(found[0].qr.as_ref().unwrap().sequence, Some((1, 3, 0x5a)));

    let gs1 = [Segment::Fnc1First, Segment::Numeric(b"0109501101020917")];
    let q = encode_qr_segments(&gs1, &QrOptions::default()).unwrap();
    let found = read_qr(&q);
    assert!(found[0].gs1);
    assert_eq!(found[0].text, "0109501101020917");
}

#[test]
fn function_patterns_are_labelled() {
    let q = encode_qr("label", &QrOptions::default()).unwrap();
    let n = q.size;
    for (r0, c0) in [(0, 0), (0, n - 7), (n - 7, 0)] {
        for r in r0..r0 + 7 {
            for c in c0..c0 + 7 {
                assert_eq!(q.kind(r, c), Kind::Finder);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// One-dimensional

/// Widths drawn at `scale` pixels a module (wide elements rounded to whole
/// pixels), 60 pixels tall, with quiet zones.
fn linear_pixels(widths: &[f32], quiet: [u8; 2], scale: f32) -> (Vec<u8>, usize, usize) {
    let total: f32 = widths.iter().sum::<f32>() + (quiet[0] + quiet[1]) as f32;
    let w = (total * scale).ceil() as usize + 2;
    let h = 60;
    let mut row = vec![255u8; w];
    let mut x = quiet[0] as f32 * scale;
    for (i, &e) in widths.iter().enumerate() {
        let end = x + e * scale;
        if i % 2 == 0 {
            row[x.round() as usize..end.round() as usize].fill(0);
        }
        x = end;
    }
    let mut px = Vec::with_capacity(w * h);
    for _ in 0..h {
        px.extend_from_slice(&row);
    }
    (px, w, h)
}

fn read_linear(format: Format, text: &[u8], o: &LinearOptions) -> Vec<(Format, String)> {
    let l = encode_linear(format, text, o).unwrap_or_else(|e| panic!("{format:?} {text:?}: {e:?}"));
    let (px, w, h) = linear_pixels(&l.widths, l.quiet, 3.0);
    let opts = Options {
        formats: Formats::NONE.with(format),
        try_harder: true,
    };
    decode_luma(&px, w, h, &opts)
        .into_iter()
        .map(|b| (b.format, b.text))
        .collect()
}

#[test]
fn linear_formats_read_back() {
    let o = LinearOptions::default();
    let cases: &[(Format, &str, &str)] = &[
        (Format::Ean13, "400638133393", "4006381333931"),
        (Format::Ean13, "9780201379624", "9780201379624"),
        (Format::Ean8, "9638507", "96385074"),
        (Format::UpcA, "03600029145", "036000291452"),
        (Format::UpcE, "0425261", "04252614"),
        (Format::UpcE, "1123456", "11234562"),
        (Format::UpcE, "042100005264", "04252614"),
        (Format::Code128, "LimeKit 2026", "LimeKit 2026"),
        (
            Format::Code128,
            "00123456789012345675",
            "00123456789012345675",
        ),
        (
            Format::Code128,
            "a1b22c333d4444e55555",
            "a1b22c333d4444e55555",
        ),
        (Format::Code128, "TAB\there\nNL", "TAB\there\nNL"),
        (Format::Code39, "LIMEKIT-2026", "LIMEKIT-2026"),
        (Format::Itf, "12345678901231", "12345678901231"),
        (Format::Codabar, "A40156B", "40156"),
        (Format::Codabar, "31117013206375", "31117013206375"),
    ];
    for &(f, text, want) in cases {
        let got = read_linear(f, text.as_bytes(), &o);
        assert_eq!(got, vec![(f, want.to_string())], "{f:?} {text}");
    }
    // Extended Latin-1 in Code 128 (FNC4).
    let got = read_linear(Format::Code128, b"caf\xe9", &o);
    assert_eq!(got[0].1, "café");
    // GS1-128.
    let gs1 = LinearOptions { gs1: true, ..o };
    let l = encode_linear(Format::Code128, b"0109501101020917\x1d10ABC123", &gs1).unwrap();
    let (px, w, h) = linear_pixels(&l.widths, l.quiet, 3.0);
    let found = decode_luma(&px, w, h, &Options::default());
    assert!(found[0].gs1);
    assert_eq!(found[0].text, "0109501101020917\u{1d}10ABC123");
    // Code 39 with its check character, and the wide ratios.
    for wide in [2.0, 2.5, 3.0] {
        let c = LinearOptions {
            check: true,
            wide,
            ..o
        };
        assert_eq!(read_linear(Format::Code39, b"CODE39", &c)[0].1, "CODE39W");
        assert_eq!(
            read_linear(Format::Itf, b"1234567890123", &c)[0].1,
            "12345678901231"
        );
    }
}

#[test]
fn code128_random_round_trips() {
    let mut rng = 7u32;
    let mut next = || {
        rng = rng.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        rng >> 8
    };
    for _ in 0..300 {
        let len = 1 + next() as usize % 30;
        let text: Vec<u8> = (0..len)
            .map(|_| match next() % 4 {
                0 | 1 => b'0' + (next() % 10) as u8,
                2 => 32 + (next() % 95) as u8,
                _ => (next() % 32) as u8 | if next() % 3 == 0 { 0 } else { 64 },
            })
            .collect();
        let got = read_linear(Format::Code128, &text, &LinearOptions::default());
        let want: String = text.iter().map(|&b| b as char).collect();
        assert_eq!(got.len(), 1, "{text:?}");
        assert_eq!(got[0].1, want, "{text:?}");
    }
}
