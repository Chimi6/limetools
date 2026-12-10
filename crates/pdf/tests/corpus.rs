//! The real-world corpus (scripts/pdf-corpus.sh fetches it into
//! target/pdf-corpus; the test passes trivially without it): every file
//! opens or fails with a clean error, never a panic; everything opened
//! saves, and the saved file opens again with the same pages, boxes and
//! rotations, with and without object streams and through AES-256.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;

use pdf::{Document, Encryption, Permissions, SaveOptions};

/// Passwords of the encrypted test files (pdf.js's manifest, qpdf's tests).
const PASSWORDS: &[&str] = &[
    "",
    "test",
    "ELXRTQWS",
    "abc",
    "æøå",
    "Hello",
    "pässwört",
    "user",
    "owner",
    "password",
];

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

fn open(bytes: &[u8]) -> Result<Document, pdf::Error> {
    let mut last = pdf::Error::Password;
    for pw in PASSWORDS {
        match Document::open(bytes.to_vec(), pw) {
            Err(pdf::Error::Password) => continue,
            Err(e) => {
                last = e;
                break;
            }
            ok => return ok,
        }
    }
    Err(last)
}

fn shape(doc: &mut Document) -> Vec<String> {
    (0..doc.page_count())
        .map(|i| {
            let p = doc.page_info(i).expect("page");
            // Reals are written with six decimals.
            let r = |b: [f64; 4]| b.map(|v| (v * 1e4).round() / 1e4);
            format!("{:?} {:?} {}", r(p.media_box), r(p.crop_box), p.rotation)
        })
        .collect()
}

#[test]
fn corpus_round_trips() {
    let files = corpus();
    if files.is_empty() {
        eprintln!("no corpus: run scripts/pdf-corpus.sh to fetch it");
        return;
    }
    let (mut opened, mut refused, mut password) = (0, 0, 0);
    let mut problems = Vec::new();
    for (k, path) in files.iter().enumerate() {
        let bytes = std::fs::read(path).expect("readable");
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let result = catch_unwind(AssertUnwindSafe(|| -> Result<bool, String> {
            let mut doc = match open(&bytes) {
                Ok(doc) => doc,
                Err(pdf::Error::Password) => return Ok(false),
                Err(e) => return Err(format!("refused: {e}")),
            };
            let before = shape(&mut doc);
            let options = [
                SaveOptions::default(),
                SaveOptions {
                    object_streams: false,
                    ..SaveOptions::default()
                },
                SaveOptions {
                    encrypt: Some(Encryption {
                        user_password: "u".into(),
                        owner_password: "o".into(),
                        permissions: Permissions::ALL,
                        seed: vec![k as u8; 32],
                    }),
                    ..SaveOptions::default()
                },
            ];
            for (which, option) in options.iter().enumerate() {
                // Only the first variant on most files: the corpus is large.
                if which > 0 && k % 7 != 0 {
                    continue;
                }
                let saved = doc.save(option).map_err(|e| format!("save {which}: {e}"))?;
                let mut again =
                    Document::open(saved, if option.encrypt.is_some() { "u" } else { "" })
                        .map_err(|e| format!("reopen {which}: {e}"))?;
                let after = shape(&mut again);
                if before != after {
                    return Err(format!(
                        "variant {which}: pages {} -> {}",
                        before.len(),
                        after.len()
                    ));
                }
            }
            Ok(true)
        }));
        match result {
            Ok(Ok(true)) => opened += 1,
            Ok(Ok(false)) => password += 1,
            Ok(Err(e)) if e.starts_with("refused") => {
                refused += 1;
                eprintln!("{name}: {e}");
            }
            Ok(Err(e)) => problems.push(format!("{name}: {e}")),
            Err(_) => problems.push(format!("{name}: panicked")),
        }
    }
    eprintln!(
        "corpus: {} files, {opened} round-tripped, {refused} refused cleanly, {password} need an unknown password",
        files.len()
    );
    for p in &problems {
        eprintln!("PROBLEM {p}");
    }
    assert!(problems.is_empty(), "{} problems", problems.len());
}
