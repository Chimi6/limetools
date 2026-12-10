//! Prints what the module sees in a PDF: pages with their boxes and
//! rotation, the information dictionary, encryption, and optionally an
//! object. Development aid.
//!
//! cargo run -p limetools-pdf --example inspect -- FILE [PASSWORD] [OBJECT]

use pdf::Document;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let bytes = std::fs::read(&args[0]).expect("readable");
    let password = args.get(1).map(String::as_str).unwrap_or("");
    let mut doc = match Document::open(bytes, password) {
        Ok(doc) => doc,
        Err(e) => {
            println!("open failed: {e}");
            return;
        }
    };
    println!("{} pages, security {:?}", doc.page_count(), doc.security());
    for i in 0..doc.page_count() {
        println!("page {}: {:?}", i + 1, doc.page_info(i));
    }
    for (k, v) in doc.info() {
        println!("info {k}: {v}");
    }
    if let Some(n) = args.get(2).and_then(|n| n.parse::<u32>().ok()) {
        let object = doc.get(n).cloned();
        let text = object
            .map(|o| String::from_utf8_lossy(&pdf::cos::write::to_bytes(&o)).into_owned())
            .unwrap_or_else(|| {
                doc.dict(n)
                    .map(|d| {
                        let mut out = Vec::new();
                        pdf::cos::write::write_dictionary(&mut out, d, &mut |n, _| Some(n));
                        format!("stream {}", String::from_utf8_lossy(&out))
                    })
                    .unwrap_or_default()
            });
        println!("object {n}: {text}");
    }
}
