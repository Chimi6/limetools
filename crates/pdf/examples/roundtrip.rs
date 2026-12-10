//! Opens each PDF given and saves it again, timing both, into a folder.
//!
//! cargo run --release -p limetools-pdf --example roundtrip -- OUT_DIR a.pdf b.pdf
//!     [--password PW] [--encrypt USER] [--classic] [--merge]
//!
//! With --merge, every input's pages are copied into one document
//! (OUT_DIR/merged.pdf) instead.

use std::time::Instant;

use pdf::{Document, Encryption, Permissions, SaveOptions};

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let mut password = String::new();
    let mut options = SaveOptions::default();
    let mut merge = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--password" => {
                password = args.remove(i + 1);
                args.remove(i);
            }
            "--encrypt" => {
                options.encrypt = Some(Encryption {
                    user_password: args.remove(i + 1),
                    owner_password: "owner".into(),
                    permissions: Permissions::ALL,
                    seed: b"roundtrip example seed, not random".to_vec(),
                });
                args.remove(i);
            }
            "--classic" => {
                options.object_streams = false;
                args.remove(i);
            }
            "--merge" => {
                merge = true;
                args.remove(i);
            }
            _ => i += 1,
        }
    }
    let out_dir = std::path::PathBuf::from(args.remove(0));
    std::fs::create_dir_all(&out_dir).expect("output folder");
    let mut merged = merge.then(Document::new);
    let started = Instant::now();
    for path in &args {
        let bytes = std::fs::read(path).expect("readable input");
        let size = bytes.len();
        let t = Instant::now();
        let mut doc = match Document::open(bytes, &password) {
            Ok(doc) => doc,
            Err(e) => {
                println!("{path}: open failed: {e}");
                continue;
            }
        };
        let opened = t.elapsed();
        if let Some(target) = merged.as_mut() {
            let pages: Vec<usize> = (0..doc.page_count()).collect();
            let at = target.page_count();
            target.copy_pages(&mut doc, &pages, at).expect("copy");
            println!(
                "{path}: {} pages, open {:.1} ms",
                doc.page_count(),
                ms(opened)
            );
            continue;
        }
        let t = Instant::now();
        let saved = match doc.save(&options) {
            Ok(saved) => saved,
            Err(e) => {
                println!("{path}: save failed: {e}");
                continue;
            }
        };
        let written = t.elapsed();
        let name = std::path::Path::new(path).file_name().expect("a file name");
        std::fs::write(out_dir.join(name), &saved).expect("writable output");
        println!(
            "{path}: {} pages, {} -> {} bytes, open {:.1} ms, save {:.1} ms",
            doc.page_count(),
            size,
            saved.len(),
            ms(opened),
            ms(written)
        );
    }
    if let Some(mut target) = merged {
        let t = Instant::now();
        let saved = target.save(&options).expect("save");
        std::fs::write(out_dir.join("merged.pdf"), &saved).expect("writable output");
        println!(
            "merged: {} pages, {} bytes, save {:.1} ms, total {:.1} ms",
            target.page_count(),
            saved.len(),
            ms(t.elapsed()),
            ms(started.elapsed())
        );
    }
}

fn ms(d: std::time::Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}
