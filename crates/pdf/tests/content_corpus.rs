//! The content tools over the real-world corpus (scripts/pdf-corpus.sh;
//! passes trivially without it): on every file that opens, every page's
//! text is extracted, a box over the middle of the first pages is
//! redacted, the file is compressed (lossless, then the strongest
//! preset), and each result saves and opens again with the same pages.
//! Nothing may panic; pages the redactor leaves for flattening are
//! counted by reason.
//!
//! The redacted text must be gone: every glyph the extractor saw inside
//! the box (shrunk a little, as the redactor tests it) must be missing
//! from the redacted page's extraction at that place.

use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;

use pdf::geom::{Rect, inset, quad_meets_rect};
use pdf::{CompressOptions, Document, GLYPH_INSET, RedactOptions, SaveOptions};

fn corpus() -> Vec<PathBuf> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/pdf-corpus");
    let mut files = Vec::new();
    for dir in std::fs::read_dir(&root).into_iter().flatten().flatten() {
        for file in std::fs::read_dir(dir.path())
            .into_iter()
            .flatten()
            .flatten()
        {
            if file.path().extension().is_some_and(|e| e == "pdf") {
                files.push(file.path());
            }
        }
    }
    files.sort();
    files
}

/// A box over the middle third of the page as shown.
fn middle(doc: &mut Document, page: usize) -> Rect {
    let c = doc.page_info(page).expect("page").crop_box;
    let (w, h) = (c[2] - c[0], c[3] - c[1]);
    Rect::new(
        c[0] + w / 3.0,
        c[1] + h / 3.0,
        c[0] + 2.0 * w / 3.0,
        c[1] + 2.0 * h / 3.0,
    )
}

struct Done {
    texts: usize,
    redacted: usize,
    removed: usize,
    lossless: usize,
    strong: usize,
}

#[test]
fn content_tools_on_the_corpus() {
    let files = corpus();
    if files.is_empty() {
        eprintln!("no corpus: run scripts/pdf-corpus.sh to fetch it");
        return;
    }
    let mut problems = Vec::new();
    let mut flattened: BTreeMap<String, usize> = BTreeMap::new();
    let (mut files_done, mut pages_text, mut pages_redacted, mut glyphs_removed) = (0, 0, 0, 0);
    let (mut before_total, mut lossless_total, mut strong_total) = (0u64, 0u64, 0u64);
    for path in &files {
        let bytes = std::fs::read(path).expect("readable");
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let result = catch_unwind(AssertUnwindSafe(|| -> Result<Option<Done>, String> {
            let Ok(mut doc) = Document::open(bytes.clone(), "") else {
                return Ok(None);
            };
            let pages = doc.page_count();
            let mut texts = 0;
            for p in 0..pages.min(40) {
                doc.page_text(p).map_err(|e| format!("text {p}: {e}"))?;
                texts += 1;
            }
            // Redact the middle of the first three pages.
            let mut redacted = 0;
            let mut removed = 0;
            let mut checks = Vec::new();
            for p in 0..pages.min(3) {
                let r = middle(&mut doc, p);
                let before = doc.page_text(p).map_err(|e| e.to_string())?;
                let report = doc
                    .redact_page(p, &[r], &RedactOptions::default())
                    .map_err(|e| format!("redact {p}: {e}"))?;
                match report.flatten {
                    Some(reason) => {
                        let key = reason.clone();
                        *flattened.entry(key).or_default() += 1;
                    }
                    None => {
                        redacted += 1;
                        removed += report.glyphs;
                        let inside: Vec<_> = before
                            .glyphs
                            .iter()
                            .filter(|g| {
                                quad_meets_rect(&inset(&g.quad, GLYPH_INSET.0, GLYPH_INSET.1), &r)
                            })
                            .map(|g| g.quad)
                            .collect();
                        checks.push((p, r, inside.len()));
                    }
                }
            }
            let saved = doc
                .save(&SaveOptions::default())
                .map_err(|e| format!("save: {e}"))?;
            let mut again = Document::open(saved, "").map_err(|e| format!("reopen: {e}"))?;
            if again.page_count() != pages {
                return Err(format!("pages {} -> {}", pages, again.page_count()));
            }
            for (p, r, _) in checks {
                let after = again.page_text(p).map_err(|e| e.to_string())?;
                let left = after
                    .glyphs
                    .iter()
                    .filter(|g| {
                        quad_meets_rect(
                            &inset(&g.quad, GLYPH_INSET.0, GLYPH_INSET.1),
                            &r.grow(-0.5),
                        )
                    })
                    .count();
                if left > 0 {
                    return Err(format!("page {p}: {left} glyphs left under the box"));
                }
            }
            // Compression, lossless and strong, from the original.
            let mut sizes = [0usize; 2];
            for (which, options) in [
                CompressOptions::lossless(),
                CompressOptions::images(96.0, 50),
            ]
            .iter()
            .enumerate()
            {
                let mut doc = Document::open(bytes.clone(), "").map_err(|e| e.to_string())?;
                doc.compress(options);
                let out = doc
                    .save(&SaveOptions::default())
                    .map_err(|e| format!("save compressed: {e}"))?;
                sizes[which] = out.len();
                let mut again = Document::open(out, "")
                    .map_err(|e| format!("reopen compressed {which}: {e}"))?;
                if again.page_count() != pages {
                    return Err(format!(
                        "compressed {which}: pages {} -> {}",
                        pages,
                        again.page_count()
                    ));
                }
                for p in 0..pages.min(3) {
                    again.page_text(p).map_err(|e| e.to_string())?;
                }
            }
            Ok(Some(Done {
                texts,
                redacted,
                removed,
                lossless: sizes[0],
                strong: sizes[1],
            }))
        }));
        match result {
            Ok(Ok(Some(d))) => {
                files_done += 1;
                pages_text += d.texts;
                pages_redacted += d.redacted;
                glyphs_removed += d.removed;
                before_total += bytes.len() as u64;
                lossless_total += d.lossless as u64;
                strong_total += d.strong as u64;
            }
            Ok(Ok(None)) => {}
            Ok(Err(e)) => problems.push(format!("{name}: {e}")),
            Err(_) => problems.push(format!("{name}: panicked")),
        }
    }
    eprintln!(
        "content corpus: {files_done} files, text on {pages_text} pages, {pages_redacted} pages redacted ({glyphs_removed} glyphs); {before_total} bytes, lossless {lossless_total}, strong {strong_total}"
    );
    for (reason, n) in &flattened {
        eprintln!("left for flattening: {n} pages: {reason}");
    }
    for p in &problems {
        eprintln!("PROBLEM {p}");
    }
    assert!(problems.is_empty(), "{} problems", problems.len());
}
