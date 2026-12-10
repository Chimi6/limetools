//! The photo-like fixtures in `tests/fixtures` (written by the `fixtures`
//! example), each with the codes `expected.tsv` lists and nothing else.

use barcode::testkit::read_pgm;
use barcode::{Format, Options, decode_luma};
use std::collections::BTreeMap;

#[test]
fn fixtures_read_exactly_what_they_hold() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures");
    let manifest = std::fs::read_to_string(format!("{dir}/expected.tsv")).unwrap();
    let mut expected: BTreeMap<String, Vec<(Format, String)>> = BTreeMap::new();
    for line in manifest
        .lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
    {
        let mut parts = line.split('\t');
        let file = parts.next().unwrap().to_string();
        let entry = expected.entry(file).or_default();
        // QR lines carry the payload's bytes in hex fourth: the text
        // column is what a browser shows (Shift JIS decoded), and the Rust
        // side compares bytes.
        if let (Some(f), Some(t)) = (parts.next(), parts.next()) {
            let t = parts.next().unwrap_or(t);
            entry.push((Format::from_name(f).unwrap(), t.to_string()));
        }
    }
    assert!(expected.len() >= 10);
    for (file, want) in &expected {
        let (w, h, gray) = read_pgm(&std::fs::read(format!("{dir}/{file}")).unwrap()).unwrap();
        for try_harder in [false, true] {
            let found = decode_luma(
                &gray,
                w,
                h,
                &Options {
                    try_harder,
                    ..Options::default()
                },
            );
            let mut got: Vec<(Format, String)> = found
                .iter()
                .map(|b| {
                    if b.qr.is_some() {
                        (
                            b.format,
                            b.bytes.iter().map(|x| format!("{x:02x}")).collect(),
                        )
                    } else {
                        (b.format, b.text.clone())
                    }
                })
                .collect();
            got.sort();
            let mut want = want.clone();
            want.sort();
            assert_eq!(got, want, "{file} (try_harder {try_harder})");
        }
    }
}
