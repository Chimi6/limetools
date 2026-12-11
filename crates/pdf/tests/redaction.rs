//! Redaction fixtures written by hand: several fonts, kerned `TJ`
//! arrays, `'` and `"` with word spacing, rotated pages and turned text,
//! a form XObject placed twice, inline and XObject images, a Type3 font,
//! annotations with text. Each checks that the redacted text is gone
//! from the extractor's view and from the file's bytes, and that what was
//! not under the box stayed where it was.

use pdf::geom::{Rect, quad_bounds};
use pdf::{Document, PageText, RedactOptions, SaveOptions};

/// A PDF from object bodies (object n is `objects[n - 1]`); a stream body
/// is written as `<<dict>>` + `stream` + data, its /Length filled in.
fn build(objects: &[Vec<u8>]) -> Vec<u8> {
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (i, body) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend_from_slice(
        format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes(),
    );
    for o in offsets {
        out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<</Size {}/Root 1 0 R>>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .as_bytes(),
    );
    out
}

fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
    let mut v = format!("<<{dict}/Length {}>>stream\n", data.len()).into_bytes();
    v.extend_from_slice(data);
    v.extend_from_slice(b"\nendstream");
    v
}

fn obj(s: &str) -> Vec<u8> {
    s.as_bytes().to_vec()
}

/// A one-page document: catalog, pages, page (with `page_extra`), its
/// content, then `more` objects from number 5 on.
fn page(content: &[u8], resources: &str, page_extra: &str, more: Vec<Vec<u8>>) -> Document {
    let mut objects = vec![
        obj("<</Type/Catalog/Pages 2 0 R>>"),
        obj("<</Type/Pages/Kids[3 0 R]/Count 1>>"),
        obj(&format!(
            "<</Type/Page/Parent 2 0 R/MediaBox[0 0 612 792]/Resources<<{resources}>>/Contents 4 0 R{page_extra}>>"
        )),
        stream("", content),
    ];
    objects.extend(more);
    Document::open(build(&objects), "").expect("fixture opens")
}

const HELVETICA: &str = "<</Type/Font/Subtype/Type1/BaseFont/Helvetica/Encoding/WinAnsiEncoding>>";
const TIMES_WIDTHS: &str = "<</Type/Font/Subtype/Type1/BaseFont/Times-Roman/Encoding/WinAnsiEncoding/FirstChar 32/LastChar 122/Widths[250 333 408 500 500 833 778 180 333 333 500 564 250 333 250 278 500 500 500 500 500 500 500 500 500 500 278 278 564 564 564 444 921 722 667 667 722 611 556 722 722 333 389 722 611 889 722 722 556 722 667 556 611 722 722 944 722 722 611 333 278 333 469 500 333 444 500 444 500 444 333 500 500 278 278 500 278 778 500 500 500 500 333 389 278 500 500 722 500 500 444]>>";

/// Redacts every occurrence of `term` (boxes from the extractor, one
/// point of padding) and returns the report and the saved bytes,
/// uncompressed for grepping.
fn redact_term(doc: &mut Document, term: &str) -> (Vec<pdf::RedactReport>, Vec<u8>) {
    let mut reports = Vec::new();
    for p in 0..doc.page_count() {
        let text = doc.page_text(p).unwrap();
        let boxes: Vec<Rect> = text
            .find(term)
            .iter()
            .flat_map(|hit| text.boxes(hit, 0.5))
            .collect();
        assert!(
            !boxes.is_empty() || p > 0,
            "{term} not found: {}",
            text.text
        );
        if boxes.is_empty() {
            continue;
        }
        reports.push(
            doc.redact_page(p, &boxes, &RedactOptions::default())
                .unwrap(),
        );
    }
    let bytes = doc
        .save(&SaveOptions {
            object_streams: false,
            compress: false,
            encrypt: None,
        })
        .unwrap();
    (reports, bytes)
}

fn contains(hay: &[u8], needle: &str) -> bool {
    let needle = needle.as_bytes();
    hay.windows(needle.len())
        .any(|w| w.eq_ignore_ascii_case(needle))
}

/// The page-space position of the glyph starting `word` in the text.
fn position(text: &PageText, word: &str) -> [f64; 2] {
    let at = text
        .text
        .find(word)
        .unwrap_or_else(|| panic!("{word} in {}", text.text));
    let units = text.text[..at].encode_utf16().count() as u32;
    let g = text
        .glyphs
        .iter()
        .find(|g| g.start == units)
        .expect("a glyph there");
    g.quad[0]
}

fn close(a: [f64; 2], b: [f64; 2]) -> bool {
    (a[0] - b[0]).abs() < 0.01 && (a[1] - b[1]).abs() < 0.01
}

#[test]
fn kerned_tj_in_two_fonts() {
    let content = b"BT /F1 12 Tf 72 700 Td [(Hel) -20 (lo Wo) 35.5 (rld and) -250 (more)] TJ /F2 14 Tf ( secret code ) Tj (tail) Tj ET";
    let mut doc = page(
        content,
        "/Font<</F1 5 0 R/F2 6 0 R>>",
        "",
        vec![obj(HELVETICA), obj(TIMES_WIDTHS)],
    );
    let before = doc.page_text(0).unwrap();
    assert_eq!(before.text, "Hello World and more secret code tail");
    let (reports, bytes) = redact_term(&mut doc, "World");
    assert_eq!(reports[0].glyphs, 5);
    let (reports2, bytes2) = {
        let mut again = Document::open(bytes.clone(), "").unwrap();
        redact_term(&mut again, "secret")
    };
    assert_eq!(reports2[0].glyphs, 6);
    let mut done = Document::open(bytes2.clone(), "").unwrap();
    let after = done.page_text(0).unwrap();
    assert!(
        !after.text.contains("World") && !after.text.contains("secret"),
        "{}",
        after.text
    );
    for word in ["Hello", "and", "more", "code", "tail"] {
        assert!(
            close(position(&before, word), position(&after, word)),
            "{word} moved"
        );
    }
    assert!(!contains(&bytes, "Wo)") && !contains(&bytes2, "secret"));
}

#[test]
fn quote_operators_with_word_spacing() {
    let content = b"BT /F1 10 Tf 14 TL 72 700 Td (first line) Tj (second private line) ' 5 1 (third private line) \" ET";
    let mut doc = page(content, "/Font<</F1 5 0 R>>", "", vec![obj(HELVETICA)]);
    let before = doc.page_text(0).unwrap();
    let (reports, bytes) = redact_term(&mut doc, "private");
    let dbg = Document::open(bytes.clone(), "")
        .unwrap()
        .page_text(0)
        .unwrap()
        .text;
    assert_eq!(reports[0].glyphs, 14, "{dbg}");
    let mut done = Document::open(bytes.clone(), "").unwrap();
    let after = done.page_text(0).unwrap();
    assert!(!after.text.contains("private"), "{}", after.text);
    // The word spacing of `"` still applies to the rest of its line.
    let lines: Vec<&str> = after.text.lines().collect();
    assert_eq!(lines.len(), 3, "{}", after.text);
    assert!(close(
        position(&before, "line\nthird"),
        position(&after, "line\nthird")
    ));
    let third_before = before.text.rfind("line").unwrap();
    let pos = |t: &PageText, at: usize| {
        let units = t.text[..at].encode_utf16().count() as u32;
        t.glyphs.iter().find(|g| g.start == units).unwrap().quad[0]
    };
    assert!(close(
        pos(&before, third_before),
        pos(&after, after.text.rfind("line").unwrap())
    ));
    assert!(!contains(&bytes, "private"));
}

#[test]
fn rotated_page_and_turned_text() {
    let content = b"BT /F1 12 Tf 0 1 -1 0 300 100 Tm (Turned confidential words) Tj ET BT /F1 12 Tf 1 0 0 1 72 72 Tm (Flat confidential) Tj ET";
    let mut doc = page(
        content,
        "/Font<</F1 5 0 R>>",
        "/Rotate 90",
        vec![obj(HELVETICA)],
    );
    let before = doc.page_text(0).unwrap();
    let (reports, bytes) = redact_term(&mut doc, "confidential");
    assert_eq!(reports[0].glyphs, 24);
    let mut done = Document::open(bytes.clone(), "").unwrap();
    let after = done.page_text(0).unwrap();
    assert!(!after.text.contains("confidential"), "{}", after.text);
    assert!(close(position(&before, "words"), position(&after, "words")));
    assert_eq!(done.page_info(0).unwrap().rotation, 90);
    assert!(!contains(&bytes, "confidential"));
}

#[test]
fn form_placed_twice_is_redacted_at_one_placement() {
    let form = stream(
        "/Type/XObject/Subtype/Form/BBox[0 0 200 50]/Resources<</Font<</F1 6 0 R>>>>",
        b"BT /F1 12 Tf 5 20 Td (Account 12345678) Tj ET",
    );
    let content = b"q 1 0 0 1 72 600 cm /Fm1 Do Q q 1 0 0 1 72 300 cm /Fm1 Do Q";
    let mut doc = page(
        content,
        "/XObject<</Fm1 5 0 R>>",
        "",
        vec![form, obj(HELVETICA)],
    );
    let before = doc.page_text(0).unwrap();
    assert_eq!(before.find("12345678").len(), 2);
    // Only the upper placement.
    let hit = &before.find("12345678")[0];
    let boxes = before.boxes(hit, 0.5);
    assert!(boxes[0].y0 > 500.0);
    let report = doc
        .redact_page(0, &boxes, &RedactOptions::default())
        .unwrap();
    assert_eq!(
        (report.glyphs, report.forms, report.flatten.clone()),
        (8, 1, None)
    );
    let bytes = doc.save(&SaveOptions::default()).unwrap();
    let mut done = Document::open(bytes, "").unwrap();
    let after = done.page_text(0).unwrap();
    assert_eq!(after.find("12345678").len(), 1, "{}", after.text);
    assert_eq!(after.find("Account").len(), 2);
    let lower = quad_bounds(&after.glyphs[after.find("12345678")[0][0]].quad);
    assert!(lower.y0 < 400.0);
}

#[test]
fn inline_image_pixels_under_the_box() {
    // An 8x8 RGB inline image of mid grey over 72..136, 600..664.
    let mut content = b"q 64 0 0 64 72 600 cm BI /W 8 /H 8 /CS /RGB /BPC 8 ID ".to_vec();
    content.extend(std::iter::repeat_n(128u8, 8 * 8 * 3));
    content.extend_from_slice(b"\nEI Q");
    let mut doc = page(&content, "", "", vec![]);
    // The left half.
    let r = Rect::new(60.0, 590.0, 104.0, 680.0);
    let report = doc.redact_page(0, &[r], &RedactOptions::default()).unwrap();
    assert_eq!((report.images, report.flatten.clone()), (1, None));
    let ops = redacted_ops(&mut doc);
    let image = ops
        .iter()
        .find_map(|o| o.inline.clone())
        .expect("the image is kept");
    let full = pdf::content::expand_inline(&image.dict);
    let data = pdf::cos::decode(&full, &image.data).unwrap();
    assert_eq!(data.len(), 8 * 8 * 3);
    for y in 0..8 {
        for x in 0..8 {
            let v = data[(y * 8 + x) * 3];
            assert_eq!(v, if x < 4 { 0 } else { 128 }, "pixel {x},{y}");
        }
    }
}

/// The page's content after redaction, as operators.
fn redacted_ops(doc: &mut Document) -> Vec<pdf::content::Op> {
    let bytes = doc
        .save(&SaveOptions {
            object_streams: false,
            compress: false,
            encrypt: None,
        })
        .unwrap();
    let text = String::from_utf8_lossy(&bytes).into_owned();
    // The page's content is the stream that clips: find it.
    let at = text.find("re\nW* n").expect("a redacted page");
    let start = text[..at].rfind("stream\n").unwrap() + 7;
    let end = start + text[start..].find("\nendstream").unwrap();
    pdf::content::parse(&bytes[start..end])
}

#[test]
fn image_xobject_blanked_and_original_dropped() {
    // A 4x2 grey image, Flate, values 200; drawn over 100..300, 100..200.
    let raw: Vec<u8> = vec![200; 8];
    let mut data = vec![0x78, 0x01];
    // Stored deflate block.
    data.extend_from_slice(&[1, 8, 0, 0xF7, 0xFF]);
    data.extend_from_slice(&raw);
    let adler = {
        let (mut a, mut b) = (1u32, 0u32);
        for &x in &raw {
            a = (a + u32::from(x)) % 65521;
            b = (b + a) % 65521;
        }
        (b << 16) | a
    };
    data.extend_from_slice(&adler.to_be_bytes());
    let image = stream(
        "/Type/XObject/Subtype/Image/Width 4/Height 2/ColorSpace/DeviceGray/BitsPerComponent 8/Filter/FlateDecode",
        &data,
    );
    let content = b"q 200 0 0 100 100 100 cm /Im1 Do Q";
    let mut doc = page(content, "/XObject<</Im1 5 0 R>>", "", vec![image]);
    // The right half of the top row: x 200..300, y 150..200.
    let r = Rect::new(200.0, 150.0, 310.0, 210.0);
    let report = doc.redact_page(0, &[r], &RedactOptions::default()).unwrap();
    assert_eq!((report.images, report.flatten.clone()), (1, None));
    let bytes = doc
        .save(&SaveOptions {
            object_streams: false,
            compress: false,
            encrypt: None,
        })
        .unwrap();
    let mut done = Document::open(bytes, "").unwrap();
    // Exactly one image remains, with the top-right pixels black.
    let mut images = Vec::new();
    for n in 1..done.object_count() as u32 {
        if let Some(s) = done.stream(n)
            && s.dict.get(b"Subtype").and_then(|o| o.as_name()) == Some(b"Image")
        {
            images.push(s.decoded().unwrap());
        }
    }
    assert_eq!(images.len(), 1);
    // Rows are stored top first; samples after the PNG predictor.
    assert_eq!(images[0], vec![200, 200, 0, 0, 200, 200, 200, 200]);
}

#[test]
fn type3_font_text() {
    let charprocs = stream("", b"500 0 0 0 500 700 d1 0 0 500 700 re f");
    let font = obj(
        "<</Type/Font/Subtype/Type3/FontBBox[0 0 500 700]/FontMatrix[0.001 0 0 0.001 0 0]/CharProcs<</a 7 0 R>>/Encoding<</Type/Encoding/Differences[65/a 66/a 67/a 68/a 69/a 70/a 71/a 72/a]>>/FirstChar 65/LastChar 72/Widths[500 500 500 500 500 500 500 500]/Resources<<>>>>",
    );
    let content = b"BT /T3 20 Tf 72 500 Td (ABCDEFGH) Tj ET";
    let mut doc = page(
        content,
        "/Font<</T3 5 0 R>>",
        "",
        vec![font, obj("null"), charprocs],
    );
    let before = doc.page_text(0).unwrap();
    assert_eq!(before.glyphs.len(), 8);
    // Each glyph is 10 points wide: box the third and fourth.
    let g = |i: usize| quad_bounds(&before.glyphs[i].quad);
    assert!((g(1).x0 - 82.0).abs() < 0.01);
    let r = Rect::new(g(2).x0 - 0.5, g(2).y0, g(3).x1 + 0.5, g(3).y1);
    let report = doc.redact_page(0, &[r], &RedactOptions::default()).unwrap();
    assert_eq!(report.glyphs, 2);
    let bytes = doc.save(&SaveOptions::default()).unwrap();
    let mut done = Document::open(bytes, "").unwrap();
    let after = done.page_text(0).unwrap();
    assert_eq!(after.glyphs.len(), 6);
    assert!((quad_bounds(&after.glyphs[2].quad).x0 - 112.0).abs() < 0.01);
}

#[test]
fn annotations_with_text_are_removed_and_scrubbed() {
    let content = b"BT /F1 12 Tf 72 700 Td (Patient: Jane Roe) Tj ET";
    let ap = stream(
        "/Type/XObject/Subtype/Form/BBox[0 0 100 20]/Resources<</Font<</F1 5 0 R>>>>",
        b"BT /F1 10 Tf 2 5 Td (Jane Roe note) Tj ET",
    );
    let mut doc = page(
        content,
        "/Font<</F1 5 0 R>>",
        "/Annots[6 0 R 8 0 R]",
        vec![
            obj(HELVETICA),
            obj(
                "<</Type/Annot/Subtype/FreeText/Rect[150 690 250 710]/Contents(Jane Roe note)/AP<</N 7 0 R>>>>",
            ),
            ap,
            obj("<</Type/Annot/Subtype/Text/Rect[500 100 520 120]/Contents(Call Jane Roe back)>>"),
        ],
    );
    let (reports, bytes) = redact_term(&mut doc, "Jane Roe");
    assert_eq!(reports[0].annotations, 1);
    // The other note is outside the box: its text is scrubbed instead.
    assert!(contains(&bytes, "Call Jane Roe"));
    let mut again = Document::open(bytes, "").unwrap();
    assert_eq!(again.scrub_text(&["Jane Roe".into()], "[redacted]"), 1);
    let bytes = again
        .save(&SaveOptions {
            object_streams: false,
            compress: false,
            encrypt: None,
        })
        .unwrap();
    assert!(
        !contains(&bytes, "Jane"),
        "{}",
        String::from_utf8_lossy(&bytes)
    );
}

#[test]
fn undecodable_image_under_a_box_asks_for_flattening() {
    let image = stream(
        "/Type/XObject/Subtype/Image/Width 8/Height 8/ColorSpace/DeviceGray/BitsPerComponent 1/Filter/JBIG2Decode",
        b"\x00\x01\x02",
    );
    let content =
        b"BT /F1 12 Tf 72 700 Td (Visible secret) Tj ET q 100 0 0 100 72 500 cm /Im1 Do Q";
    let mut doc = page(
        content,
        "/Font<</F1 6 0 R>>/XObject<</Im1 5 0 R>>",
        "",
        vec![image, obj(HELVETICA)],
    );
    let before = doc.save(&SaveOptions::default()).unwrap();
    let mut doc = Document::open(before.clone(), "").unwrap();
    let report = doc
        .redact_page(
            0,
            &[Rect::new(80.0, 520.0, 120.0, 560.0)],
            &RedactOptions::default(),
        )
        .unwrap();
    assert!(
        report
            .flatten
            .as_deref()
            .is_some_and(|r| r.contains("JBIG2")),
        "{report:?}"
    );
    // Untouched.
    assert_eq!(doc.page_text(0).unwrap().text, "Visible secret");
}
