//! Prints the QR detector's view of a PGM: finders, outlines, triples.
//!
//! cargo run --release -p limetools-barcode --features testkit --example qr_debug -- FILE.pgm [STEP]

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let bytes = std::fs::read(&args[1]).expect("read file");
    let (w, h, gray) = barcode::testkit::read_pgm(&bytes).expect("a binary PGM");
    let step = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(1);
    if args.get(2).map(String::as_str) == Some("--profile") {
        let p = barcode::testkit::profile_qr(&gray, w, h, 5);
        println!(
            "binarize {:.2} ms, finders {:.2} ms, outlines {:.2} ms, QR pass {:.2} ms, {} finders",
            p[0], p[1], p[2], p[3], p[4]
        );
        return;
    }
    if let Some(out) = args.get(3) {
        // The cut image, as PGM.
        let bits = barcode::testkit::debug_binary(&gray, w, h);
        let mut pgm = format!("P5\n{w} {h}\n255\n").into_bytes();
        pgm.extend(bits);
        std::fs::write(out, pgm).expect("write");
    }
    for line in barcode::testkit::debug_qr(&gray, w, h, step) {
        println!("{line}");
    }
}
