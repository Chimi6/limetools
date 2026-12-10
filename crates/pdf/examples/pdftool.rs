//! Development aid for the content tools: page text, search-and-redact
//! and compression from the command line, with timings.
//!
//! cargo run --release -p limetools-pdf --example pdftool -- text FILE [PAGE]
//! cargo run --release -p limetools-pdf --example pdftool -- redact IN OUT TERM...
//! cargo run --release -p limetools-pdf --example pdftool -- compress IN OUT lossless|light|balanced|strong

use std::time::Instant;

use pdf::{CompressOptions, Document, RedactOptions, SaveOptions};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let bytes = std::fs::read(&args[1]).expect("readable");
    let started = Instant::now();
    let mut doc = Document::open(bytes, "").expect("opens");
    match args[0].as_str() {
        "text" => {
            let pages: Vec<usize> = match args.get(2) {
                Some(p) => vec![p.parse::<usize>().expect("a page number") - 1],
                None => (0..doc.page_count()).collect(),
            };
            for p in pages {
                let t = doc.page_text(p).expect("a page");
                println!("{}", t.text);
                println!("\x0c");
            }
            eprintln!("{:.1} ms", started.elapsed().as_secs_f64() * 1000.0);
        }
        "redact" => {
            let terms = &args[3..];
            let mut total = 0;
            for p in 0..doc.page_count() {
                let text = doc.page_text(p).expect("a page");
                let mut boxes = Vec::new();
                for term in terms {
                    for hit in text.find(term) {
                        boxes.extend(text.boxes(&hit, 1.0));
                    }
                }
                if boxes.is_empty() {
                    continue;
                }
                let report = doc
                    .redact_page(p, &boxes, &RedactOptions::default())
                    .expect("redacts");
                total += report.glyphs;
                eprintln!("page {}: {:?}", p + 1, report);
            }
            let scrubbed = doc.scrub_text(terms, "");
            let out = doc.save(&SaveOptions::default()).expect("saves");
            std::fs::write(&args[2], &out).expect("writable");
            eprintln!(
                "{} glyphs removed, {} strings scrubbed, {:.1} ms",
                total,
                scrubbed,
                started.elapsed().as_secs_f64() * 1000.0
            );
        }
        "compress" => {
            let options = match args[3].as_str() {
                "lossless" => CompressOptions::lossless(),
                "light" => CompressOptions::images(150.0, 82),
                "balanced" => CompressOptions::images(120.0, 68),
                "strong" => CompressOptions::images(96.0, 50),
                other => panic!("unknown preset {other}"),
            };
            let before = std::fs::metadata(&args[1]).expect("a file").len();
            let report = doc.compress(&options);
            let out = doc.save(&SaveOptions::default()).expect("saves");
            std::fs::write(&args[2], &out).expect("writable");
            eprintln!("{report:?}");
            println!(
                "{} -> {} bytes ({:.1}%), {:.0} ms",
                before,
                out.len(),
                100.0 * out.len() as f64 / before as f64,
                started.elapsed().as_secs_f64() * 1000.0
            );
        }
        other => panic!("unknown command {other}"),
    }
}
