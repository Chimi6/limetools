//! PDFs written by hand for the form and copying tests.
#![allow(dead_code)]

use pdf::{Document, SaveOptions};

/// A PDF from object bodies: object n is `objects[n - 1]`, object 1 the
/// catalog.
pub fn build(objects: &[String]) -> Vec<u8> {
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (i, body) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", i + 1).as_bytes());
    }
    let xref = out.len();
    let n = objects.len() + 1;
    out.extend_from_slice(format!("xref\n0 {n}\n0000000000 65535 f \n").as_bytes());
    for o in offsets {
        out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!("trailer\n<</Size {n}/Root 1 0 R>>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
    );
    out
}

pub fn stream(dict: &str, data: &str) -> String {
    format!("<<{dict}/Length {}>>stream\n{data}\nendstream", data.len())
}

pub const HELV: &str = "<</Type/Font/Subtype/Type1/BaseFont/Helvetica/Encoding/WinAnsiEncoding>>";

/// A document of `pages` 200 by 200 pages whose objects from number
/// `10 + pages` on are `more`, with a form of `fields` and the annotation
/// lists given, one a page. Object 3 is Helvetica, 4 ZapfDingbats; page k
/// (from 0) is object 10 + k.
pub fn form_file(form: &str, annots: &[&str], catalog: &str, more: &[&str]) -> Vec<u8> {
    let kids: String = (0..annots.len())
        .map(|k| format!("{} 0 R ", 10 + k))
        .collect();
    let mut objects = vec![
        format!("<</Type/Catalog/Pages 2 0 R/AcroForm 5 0 R{catalog}>>"),
        format!("<</Type/Pages/Kids[{kids}]/Count {}>>", annots.len()),
        HELV.to_string(),
        "<</Type/Font/Subtype/Type1/BaseFont/ZapfDingbats>>".to_string(),
        format!("<</DA(/Helv 0 Tf 0 g)/DR<</Font<</Helv 3 0 R/ZaDb 4 0 R>>>>{form}>>"),
    ];
    while objects.len() < 9 {
        objects.push("null".into());
    }
    for (k, a) in annots.iter().enumerate() {
        objects.push(format!(
            "<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 200]/Resources<<>>/Tabs/R/Annots[{a}]/PieceInfo<</Page {k}>>>>"
        ));
    }
    objects.extend(more.iter().map(|s| s.to_string()));
    build(&objects)
}

pub fn open(bytes: Vec<u8>) -> Document {
    Document::open(bytes, "").expect("the fixture opens")
}

pub fn saved(doc: &mut Document) -> Vec<u8> {
    doc.save(&SaveOptions::default()).expect("saves")
}

pub fn again(doc: &mut Document) -> Document {
    open(saved(doc))
}

/// The file with nothing compressed, as text.
pub fn plain(doc: &mut Document) -> String {
    let bytes = doc
        .save(&SaveOptions {
            object_streams: false,
            compress: false,
            encrypt: None,
        })
        .expect("saves");
    bytes.iter().map(|&b| b as char).collect()
}
