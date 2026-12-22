//! Fields, bookmarks and links of copied, duplicated and removed pages.

mod common;

use common::*;
use pdf::Document;

/// Three pages: a name on 1 and 3 (one field), a radio group over 1 and 2,
/// a total on 3; bookmarks to each page, one of them nested, by name and by
/// action; a link from 1 to 3 by name.
fn sample(value: &str, font: &str) -> Vec<u8> {
    let font = if font.is_empty() {
        String::new()
    } else {
        format!("/DR<</Font<</Helv {font}/ZaDb 4 0 R>>>>")
    };
    let form = "/Fields[13 0 R 16 0 R 19 0 R]/CO[19 0 R]/Q 1";
    let more = [
        format!("<</FT/Tx/T(name)/V({value})/Kids[14 0 R 15 0 R]>>"),
        "<</Subtype/Widget/Parent 13 0 R/P 10 0 R/Rect[10 10 90 30]>>".into(),
        "<</Subtype/Widget/Parent 13 0 R/P 12 0 R/Rect[10 10 90 30]>>".into(),
        "<</FT/Btn/Ff 32768/T(pick)/V/1/Opt[(first)(second)]/Kids[17 0 R 18 0 R]>>".into(),
        "<</Subtype/Widget/Parent 16 0 R/Rect[10 40 20 50]/AS/Off/AP<</N<</0 3 0 R>>>>>>".into(),
        "<</Subtype/Widget/Parent 16 0 R/Rect[10 40 20 50]/AS/1/AP<</N<</1 3 0 R>>>>>>".into(),
        "<</Subtype/Widget/FT/Tx/T(total)/Rect[10 40 90 60]/AA<</C<</S/JavaScript/JS(sum\\(\\))>>>>>>".into(),
        "<</Subtype/Link/Rect[0 0 9 9]/A<</S/GoTo/D(third)>>>>".into(),
        "<</First 22 0 R/Last 24 0 R/Count 3>>".into(),
        "<</Title(One)/Parent 21 0 R/Next 23 0 R/Dest[10 0 R/Fit]>>".into(),
        "<</Title(Two)/Parent 21 0 R/Prev 22 0 R/Next 24 0 R/First 25 0 R/Last 25 0 R/Count -1/A<</S/GoTo/D[11 0 R/XYZ 0 9 0]>>>>".into(),
        "<</Title(Web)/Parent 21 0 R/Prev 23 0 R/A<</S/URI/URI(https://example.org)>>>>".into(),
        "<</Title(Three)/Parent 23 0 R/Dest(third)>>".into(),
        "<</Names[(third)<</D[12 0 R/Fit]>>]>>".into(),
    ];
    let more: Vec<&str> = more.iter().map(String::as_str).collect();
    let bytes = form_file(
        &format!("{form}{font}"),
        &["14 0 R 17 0 R 20 0 R", "18 0 R", "15 0 R 19 0 R"],
        "/Outlines 21 0 R/Names<</Dests 26 0 R/JavaScript<</Names[(a)<</S/JavaScript/JS(function sum\\(\\){})>>]>>>>",
        &more,
    );
    if font.is_empty() {
        return bytes;
    }
    // The second DR is the one meant: drop the first.
    let text: String = bytes.iter().map(|&b| b as char).collect();
    let text = text.replacen("/DR<</Font<</Helv 3 0 R/ZaDb 4 0 R>>>>", "", 1);
    text.chars().map(|c| c as u8).collect()
}

fn count(text: &str, what: &str) -> usize {
    text.matches(what).count()
}

#[test]
fn what_is_outside_the_pages() {
    let mut doc = open(sample("Ann", ""));
    let e = doc.extras();
    assert_eq!((e.bookmarks, e.fields, e.attachments), (4, 3, 0));
    assert!(e.scripts && !e.xfa && e.signatures == 0);
    assert_eq!(
        open(saved(&mut Document::new())).extras(),
        Default::default()
    );
}

#[test]
fn a_whole_copy_keeps_everything() {
    let mut from = open(sample("Ann", ""));
    let mut out = Document::new();
    out.copy_pages(&mut from, &[0, 1, 2], 0).unwrap();
    assert_eq!(out.copy_outline(&mut from, None), 4);
    let c = out.carried().clone();
    assert_eq!((c.fields, c.bookmarks, c.calculations), (3, 4, 0));
    assert!(c.renamed.is_empty() && c.scripts);
    let mut back = again(&mut out);
    let e = back.extras();
    assert_eq!((e.bookmarks, e.fields), (4, 3));
    let text = plain(&mut back);
    assert!(text.contains("(Ann)") && text.contains("/CO["));
    // The form's alignment came down to the fields.
    assert_eq!(count(&text, "/Q 1"), 3);
    assert!(text.contains("(first)(second)"));
    // Names became places.
    assert!(!text.contains("(third)"));
}

#[test]
fn a_part_keeps_what_is_on_it() {
    let mut from = open(sample("Ann", ""));
    let mut out = Document::new();
    out.copy_pages(&mut from, &[1], 0).unwrap();
    // "Two" stays for itself, without its kid; the web address goes.
    assert_eq!(out.copy_outline(&mut from, None), 1);
    let mut back = again(&mut out);
    assert_eq!(back.extras().fields, 1);
    let text = plain(&mut back);
    assert!(!text.contains("(Ann)") && !text.contains("(first)"));
    assert!(text.contains("(second)") && text.contains("(Two)"));
    // Page 1 alone: the link's page is not there, and nothing of it is.
    let mut out = Document::new();
    out.copy_pages(&mut from, &[0], 0).unwrap();
    let text = plain(&mut out);
    assert_eq!(
        count(&text, "/Type/Page/") + count(&text, "/Type/Page\n"),
        1
    );
    assert!(text.contains("(Ann)") && !text.contains("(second)"));
}

#[test]
fn pages_copied_one_by_one_make_one_form() {
    let mut from = open(sample("Ann", ""));
    let mut out = Document::new();
    for page in [2, 0, 1] {
        let at = out.page_count();
        out.copy_pages(&mut from, &[page], at).unwrap();
    }
    assert_eq!(out.carried().fields, 3);
    let mut back = again(&mut out);
    assert_eq!(back.extras().fields, 3);
    let text = plain(&mut back);
    assert_eq!(count(&text, "(name)"), 1);
    assert!(text.contains("(first)(second)"));
    // The link from the first page to the third, copied before it.
    assert!(!text.contains("[null"), "a link lost its page");
}

#[test]
fn merging_two_forms_of_the_same_names() {
    let mut a = open(sample("Ann", ""));
    let mut b = open(sample(
        "Bob",
        "<</Type/Font/Subtype/Type1/BaseFont/Courier>>",
    ));
    let mut out = Document::new();
    out.copy_pages(&mut a, &[0, 1, 2], 0).unwrap();
    out.copy_pages(&mut b, &[0, 1, 2], 3).unwrap();
    out.copy_outline(&mut a, Some("a.pdf"));
    out.copy_outline(&mut b, Some("b.pdf"));
    let c = out.carried().clone();
    assert_eq!((c.fields, c.bookmarks, c.calculations), (6, 10, 1));
    let renamed: Vec<&str> = c.renamed.iter().map(|(_, new)| new.as_str()).collect();
    assert_eq!(renamed, ["name (2)", "pick (2)", "total (2)"]);
    let mut back = again(&mut out);
    let e = back.extras();
    assert_eq!((e.bookmarks, e.fields), (10, 6));
    let text = plain(&mut back);
    // Each keeps its value and its font; the first form still adds up.
    assert!(text.contains("(Ann)") && text.contains("(Bob)"));
    assert!(text.contains("/Helv_2") && text.contains("/Courier"));
    assert_eq!(count(&text, "sum"), 1);
}

#[test]
fn a_page_twice_shows_one_field_twice() {
    let check = |doc: &mut Document, widgets: usize| {
        let mut back = again(doc);
        assert_eq!(back.extras().fields, 3);
        let text = plain(&mut back);
        assert_eq!(count(&text, "/Widget"), widgets);
        assert_eq!(count(&text, "(total)"), 1);
        // The calculation order leads to the field, not to a widget.
        assert!(text.contains("/CO["));
    };
    let mut doc = open(sample("Ann", ""));
    doc.duplicate_page(2, 3).unwrap();
    check(&mut doc, 7);
    let mut doc = open(sample("Ann", ""));
    doc.reorder(&[2, 1, 0, 2, 0]).unwrap();
    check(&mut doc, 9);
    let mut from = open(sample("Ann", ""));
    let mut out = Document::new();
    out.copy_pages(&mut from, &[0, 1, 2, 2], 0).unwrap();
    out.copy_pages(&mut from, &[1], 0).unwrap();
    check(&mut out, 8);
}

#[test]
fn removed_pages_take_their_fields_and_bookmarks() {
    let mut doc = open(sample("Ann", ""));
    doc.remove_page(2).unwrap();
    let mut back = again(&mut doc);
    let e = back.extras();
    assert_eq!((e.fields, e.bookmarks), (2, 3));
    let text = plain(&mut back);
    assert!(!text.contains("(total)") && !text.contains("(Three)"));
    let mut doc = open(sample("Ann", ""));
    doc.reorder(&[1]).unwrap();
    let text = plain(&mut doc);
    assert!(!text.contains("(Ann)") && !text.contains("(first)"));
    assert!(text.contains("(second)") && text.contains("(Two)") && text.contains("(Web)"));
}
