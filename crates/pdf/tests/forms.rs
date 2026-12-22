//! Filling in forms: each kind of field read, set, drawn, saved and read
//! back, and flattened; the odd shapes forms come in; and, when it is
//! there, every form of the corpus filled in and flattened.

mod common;

use common::*;
use pdf::{Document, Field, FieldKind, Form};

fn field<'a>(form: &'a Form, name: &str) -> &'a Field {
    form.fields
        .iter()
        .find(|f| f.name == name)
        .unwrap_or_else(|| panic!("no field {name}: {:?}", form.fields))
}

fn text_of(doc: &mut Document, page: usize) -> String {
    doc.page_text(page).expect("a page").text
}

/// Flattens a copy and reads its page text back.
fn flat_text(doc: &mut Document, page: usize) -> String {
    let mut copy = again(doc);
    copy.flatten_form().expect("flattens");
    let mut copy = again(&mut copy);
    assert!(copy.form().fields.is_empty());
    assert_eq!(copy.extras().fields, 0);
    text_of(&mut copy, page)
}

/// One field that is its own widget, with these entries.
fn one(entries: &str) -> Document {
    open(form_file(
        "/Fields[11 0 R]",
        &["11 0 R"],
        "",
        &[&format!(
            "<</Type/Annot/Subtype/Widget/P 10 0 R/F 4/T(f)/Rect[10 100 110 120]{entries}>>"
        )],
    ))
}

#[test]
fn text_reads_back_and_shows() {
    let mut doc = one("/FT/Tx/TU(Full name)/V(old)");
    let form = doc.form();
    let f = field(&form, "f");
    assert_eq!((f.kind, f.value.as_str()), (FieldKind::Text, "old"));
    assert_eq!(f.label, "Full name");
    assert_eq!(f.widgets[0].rect, [10.0, 100.0, 110.0, 120.0]);
    let filled = doc.set_field_text(f.id, "Zoë Smith").unwrap();
    assert_eq!((filled.missing.as_str(), filled.clipped), ("", false));
    let mut back = again(&mut doc);
    assert_eq!(field(&back.form(), "f").value, "Zoë Smith");
    assert_eq!(flat_text(&mut back, 0), "Zoë Smith");
    // Inside the box, at its left, and as tall as the box allows.
    back.flatten_form().unwrap();
    let mut back = again(&mut back);
    let t = back.page_text(0).unwrap();
    let q = t.glyphs[0].quad;
    assert!((q[0][0] - 12.0).abs() < 0.1, "{q:?}");
    let size = q[3][1] - q[0][1];
    assert!(size > 8.0 && size < 18.0 && q[0][1] > 100.0, "{q:?}");
    assert!(!plain(&mut back).contains("Widget"));
}

#[test]
fn long_text_shrinks_or_is_said_to_be_cut() {
    let long = "A sentence that is a good deal longer than its box";
    let mut doc = one("/FT/Tx");
    let id = doc.form().fields[0].id;
    let filled = doc.set_field_text(id, long).unwrap();
    assert!(!filled.clipped);
    let mut doc = one("/FT/Tx/DA(/Helv 12 Tf 0 g)");
    let id = doc.form().fields[0].id;
    assert!(doc.set_field_text(id, long).unwrap().clipped);
    assert!(!doc.set_field_text(id, "short").unwrap().clipped);
}

#[test]
fn maximum_length_and_comb() {
    let mut doc = one("/FT/Tx/Ff 16777216/MaxLen 5/DA(/Helv 10 Tf 0 g)/MK<</BC[0]>>");
    let id = doc.form().fields[0].id;
    assert!(doc.form().fields[0].comb);
    doc.set_field_text(id, "1234567").unwrap();
    assert_eq!(doc.form().fields[0].value, "12345");
    doc.flatten_form().unwrap();
    let mut doc = again(&mut doc);
    let t = doc.page_text(0).unwrap();
    // Each digit in the middle of its 20 point cell.
    for (k, g) in t
        .glyphs
        .iter()
        .filter(|g| g.quad[1][0] > g.quad[0][0])
        .enumerate()
    {
        let middle = (g.quad[0][0] + g.quad[1][0]) / 2.0;
        assert!(
            (middle - (20.0 + 20.0 * k as f64)).abs() < 0.1,
            "{k} {middle}"
        );
    }
}

#[test]
fn several_lines_wrap() {
    let mut doc = one("/FT/Tx/Ff 4096/DA(/Helv 6 Tf 0 0 1 rg)/Q 2");
    let id = doc.form().fields[0].id;
    let filled = doc.set_field_text(id, "one two three\r\nfour").unwrap();
    assert!(!filled.clipped);
    assert_eq!(flat_text(&mut doc, 0), "one two three\nfour");
    let filled = doc
        .set_field_text(id, &"many words here ".repeat(20))
        .unwrap();
    assert!(filled.clipped);
    // Ends at the right edge.
    let mut doc = again(&mut doc);
    let id = id_of(&mut doc);
    doc.set_field_text(id, "end").unwrap();
    doc.flatten_form().unwrap();
    let mut doc = again(&mut doc);
    let last = doc.page_text(0).unwrap().glyphs.last().unwrap().quad;
    assert!((last[1][0] - 108.0).abs() < 0.1, "{last:?}");
}

fn id_of(doc: &mut Document) -> u32 {
    doc.form().fields[0].id
}

#[test]
fn passwords_show_as_stars() {
    let mut doc = one("/FT/Tx/Ff 8192");
    let id = id_of(&mut doc);
    doc.set_field_text(id, "abc").unwrap();
    assert_eq!(flat_text(&mut doc, 0), "***");
}

#[test]
fn an_encoding_with_gaps() {
    // A standard font without an encoding has no Ü where Latin-1 has it.
    let mut doc = open(form_file(
        "/Fields[11 0 R]/DR<</Font<</Plain<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>>>>>",
        &["11 0 R"],
        "",
        &["<</Subtype/Widget/FT/Tx/T(f)/DA(/Plain 9 Tf)/Rect[10 100 110 120]>>"],
    ));
    let mut again = plain(&mut doc).replacen("/DR<</Font<</Helv", "/DX<</Font<</Helv", 1);
    let mut doc = open(again.drain(..).map(|c| c as u8).collect());
    let id = id_of(&mut doc);
    assert_eq!(doc.set_field_text(id, "Übung").unwrap().missing, "");
    let text = plain(&mut doc);
    assert!(
        text.contains("/LtF0") && text.contains("<DC62756E67>"),
        "{text}"
    );
}

#[test]
fn characters_the_font_lacks() {
    let mut doc = one("/FT/Tx");
    let id = id_of(&mut doc);
    let filled = doc.set_field_text(id, "Łódź א").unwrap();
    assert_eq!(filled.missing, "אŁź");
    let mut back = again(&mut doc);
    assert_eq!(field(&back.form(), "f").value, "Łódź א");
    let path =
        std::path::Path::new("/usr/share/fonts/liberation-sans-fonts/LiberationSans-Regular.ttf");
    if let Ok(font) = std::fs::read(path) {
        let font = doc.embed_font(font, 0).unwrap();
        doc.set_form_fonts(vec![font]);
        let filled = doc.set_field_text(id, "Łódź").unwrap();
        assert_eq!(filled.missing, "");
        assert_eq!(flat_text(&mut doc, 0), "Łódź");
        // Still a form after saving, and changed again with the form's font.
        let mut back = again(&mut doc);
        let id = id_of(&mut back);
        back.set_field_text(id, "Lodz").unwrap();
        assert_eq!(flat_text(&mut back, 0), "Lodz");
    }
}

/// An appearance with an on state named `on`, drawing `text`.
fn ticks(on: &str) -> String {
    format!("/AP<</N<</{on} 20 0 R/Off 21 0 R>>>>")
}

fn buttons(form: &str, objects: &[&str]) -> Document {
    let mut more: Vec<String> = objects.iter().map(|s| s.to_string()).collect();
    while more.len() < 9 {
        more.push("null".into());
    }
    more.push(stream(
        "/Type/XObject/Subtype/Form/BBox[0 0 10 10]/Resources<</Font<</Helv 3 0 R>>>>",
        "BT /Helv 8 Tf 1 1 Td (X) Tj ET",
    ));
    more.push(stream("/Type/XObject/Subtype/Form/BBox[0 0 10 10]", ""));
    let more: Vec<&str> = more.iter().map(String::as_str).collect();
    let annots: String = objects
        .iter()
        .enumerate()
        .filter(|(_, o)| o.contains("Widget"))
        .map(|(k, _)| format!("{} 0 R ", 11 + k))
        .collect();
    open(form_file(form, &[&annots], "", &more))
}

#[test]
fn check_boxes() {
    let mut doc = buttons(
        "/Fields[11 0 R]",
        &[&format!(
            "<</Subtype/Widget/FT/Btn/T(ok)/Rect[10 10 20 20]/AS/Off{}>>",
            ticks("Agreed")
        )],
    );
    let form = doc.form();
    let f = field(&form, "ok").clone();
    assert_eq!(f.kind, FieldKind::Checkbox);
    assert_eq!(
        (f.widgets[0].state.as_str(), f.widgets[0].on),
        ("Agreed", false)
    );
    assert_eq!(flat_text(&mut doc, 0), "");
    doc.set_field_button(f.id, Some(f.widgets[0].id)).unwrap();
    let mut back = again(&mut doc);
    let form = back.form();
    assert_eq!(field(&form, "ok").value, "Agreed");
    assert!(field(&form, "ok").widgets[0].on);
    assert_eq!(flat_text(&mut back, 0), "X");
    let id = id_of(&mut back);
    back.set_field_button(id, None).unwrap();
    assert_eq!(flat_text(&mut back, 0), "");
    assert_eq!(back.form().fields[0].value, "Off");
}

#[test]
fn radio_buttons_with_options() {
    let kid = |k: usize, on: &str| {
        format!(
            "<</Subtype/Widget/Parent 11 0 R/Rect[{x} 10 {} 20]/AS/Off{}>>",
            10 * k + 9,
            ticks(on),
            x = 10 * k
        )
    };
    let mut doc = buttons(
        "/Fields[11 0 R]",
        &[
            "<</FT/Btn/Ff 49152/T(size)/Opt[(small)(large)(large)]/Kids[12 0 R 13 0 R 14 0 R]>>",
            &kid(1, "0"),
            &kid(2, "1"),
            &kid(3, "1"),
        ],
    );
    let form = doc.form();
    let f = field(&form, "size").clone();
    assert_eq!(f.kind, FieldKind::Radio);
    assert!(f.always_one);
    let exports: Vec<&str> = f.widgets.iter().map(|w| w.export.as_str()).collect();
    assert_eq!(exports, ["small", "large", "large"]);
    // Two buttons of one value: only the one that was clicked goes on.
    doc.set_field_button(f.id, Some(f.widgets[1].id)).unwrap();
    let mut doc = again(&mut doc);
    let form = doc.form();
    let on: Vec<bool> = field(&form, "size").widgets.iter().map(|w| w.on).collect();
    assert_eq!(on, [false, true, false]);
    assert_eq!(field(&form, "size").value, "1");
}

#[test]
fn buttons_without_a_look_get_one() {
    let mut doc = buttons(
        "/Fields[11 0 R]",
        &["<</Subtype/Widget/FT/Btn/T(ok)/Rect[10 10 20 20]/MK<</CA(8)/BC[0]>>>>"],
    );
    doc.draw_fields();
    let f = doc.form().fields[0].clone();
    assert_eq!(f.widgets[0].state, "Yes");
    doc.set_field_button(f.id, Some(f.widgets[0].id)).unwrap();
    // ZapfDingbats 8 is a cross.
    assert_eq!(flat_text(&mut doc, 0), "✘");
}

#[test]
fn dropdowns_and_lists() {
    let options = "/Opt[[(nl)(Netherlands)][(be)(Belgium)][(lu)(Luxembourg)]]";
    let mut doc = one(&format!("/FT/Ch/Ff 131072{options}/V(be)"));
    let f = doc.form().fields[0].clone();
    assert_eq!((f.kind, f.value.as_str()), (FieldKind::Dropdown, "Belgium"));
    assert_eq!(f.selected, [1]);
    assert!(doc.set_field_text(f.id, "France").is_err());
    doc.set_field_choice(f.id, &[2]).unwrap();
    assert!(plain(&mut doc).contains("/V(lu)"), "the exported value");
    assert_eq!(flat_text(&mut doc, 0), "Luxembourg");
    // One that takes typed text.
    let mut doc = one(&format!("/FT/Ch/Ff 393216{options}"));
    let id = id_of(&mut doc);
    assert!(doc.form().fields[0].editable);
    doc.set_field_text(id, "France").unwrap();
    assert_eq!(doc.form().fields[0].value, "France");
    assert_eq!(flat_text(&mut doc, 0), "France");
    // A list of several choices, too low to show all.
    let mut doc = one(&format!("/FT/Ch/Ff 2097152{options}/DA(/Helv 12 Tf 0 g)"));
    let id = id_of(&mut doc);
    doc.set_field_choice(id, &[2, 1, 1]).unwrap();
    let mut doc = again(&mut doc);
    assert_eq!(doc.form().fields[0].selected, [1, 2]);
    assert!(plain(&mut doc).contains("/V[(be)(lu)]"));
    assert!(
        flat_text(&mut doc, 0).starts_with("Belgium"),
        "the choice is in view"
    );
}

#[test]
fn names_nest_and_repeat() {
    let mut doc = open(form_file(
        "/Fields[12 0 R 15 0 R]",
        &["13 0 R 14 0 R", "15 0 R"],
        "",
        &[
            "<</FT/Tx/T(person)/Kids[13 0 R 14 0 R]/DA(/Helv 10 Tf 1 0 0 rg)>>",
            "<</Subtype/Widget/Parent 12 0 R/T(first)/Rect[10 10 90 30]>>",
            "<</Subtype/Widget/Parent 12 0 R/T(last)/Rect[10 40 90 60]>>",
            "<</Subtype/Widget/FT/Tx/T(person.first)/Rect[10 10 90 30]>>",
        ],
    ));
    let form = doc.form();
    let names: Vec<&str> = form.fields.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["person.first", "person.last"]);
    // The same name twice is one field on two pages.
    let f = field(&form, "person.first").clone();
    assert_eq!(f.widgets.len(), 2);
    doc.set_field_text(f.id, "Ada").unwrap();
    assert_eq!(flat_text(&mut doc, 0), "Ada");
    assert_eq!(flat_text(&mut doc, 1), "Ada");
    // By rows: the top one first.
    assert_eq!(
        form.order[..2],
        [field(&form, "person.last").widgets[0].id, f.widgets[0].id]
    );
}

#[test]
fn widgets_no_field_lists_are_found() {
    // No Fields at all; a kid its parent does not list; a loop of parents.
    let mut doc = open(form_file(
        "/Fields 9 0 R",
        &["11 0 R 13 0 R 14 0 R <</Subtype/Widget/FT/Tx/T(direct)/Rect[0 0 50 20]>>"],
        "",
        &[
            "<</Subtype/Widget/FT/Tx/T(alone)/Rect[10 10 90 30]>>",
            "<</FT/Tx/T(up)/Kids[]>>",
            "<</Subtype/Widget/Parent 12 0 R/Rect[10 40 90 60]>>",
            "<</Subtype/Widget/FT/Tx/T(loop)/Parent 15 0 R/Rect[10 70 90 90]>>",
            "<</T(x)/Parent 14 0 R/Kids[14 0 R]>>",
        ],
    ));
    let form = doc.form();
    let mut names: Vec<&str> = form.fields.iter().map(|f| f.name.as_str()).collect();
    names.sort_unstable();
    assert_eq!(names, ["alone", "direct", "up", "x.loop"]);
    for f in &form.fields {
        doc.set_field_text(f.id, "v").unwrap();
    }
    let mut back = again(&mut doc);
    assert!(back.form().fields.iter().all(|f| f.value == "v"));
    assert_eq!(back.form().fields.len(), 4);
}

#[test]
fn a_form_that_leaves_drawing_to_the_viewer() {
    let mut doc = open(form_file(
        "/Fields[11 0 R 12 0 R]/NeedAppearances true/XFA(old)",
        &["11 0 R 12 0 R"],
        "",
        &[
            "<</Subtype/Widget/FT/Tx/T(a)/V(kept)/Rect[10 10 90 30]>>",
            "<</Subtype/Widget/FT/Tx/T(b)/Rect[10 40 90 60]>>",
        ],
    ));
    assert_eq!(doc.form().xfa, "beside");
    let id = field(&doc.form(), "b").id;
    doc.set_field_text(id, "new").unwrap();
    let text = plain(&mut doc);
    assert!(!text.contains("NeedAppearances") && !text.contains("XFA"));
    assert_eq!(flat_text(&mut doc, 0), "kept\nnew");
}

#[test]
fn turned_pages_and_turned_text() {
    let mut doc = one("/FT/Tx/MK<</R 90>>/Rect[10 100 30 190]");
    // The second Rect is ignored: rotate a tall box instead.
    let id = id_of(&mut doc);
    doc.set_rotation(0, 90).unwrap();
    doc.set_field_text(id, "Up").unwrap();
    doc.flatten_form().unwrap();
    let mut doc = again(&mut doc);
    let g = doc.page_text(0).unwrap().glyphs[0].quad;
    // Reads upwards: the baseline runs along y.
    assert!(
        (g[0][0] - g[1][0]).abs() < 0.01 && g[1][1] > g[0][1],
        "{g:?}"
    );
}

#[test]
fn signatures_become_pictures() {
    let mut doc = open(form_file(
        "/SigFlags 3/Fields[11 0 R 12 0 R]",
        &["11 0 R 12 0 R"],
        "/Perms<</DocMDP 14 0 R>>",
        &[
            "<</Subtype/Widget/FT/Tx/T(a)/Rect[10 10 90 30]>>",
            "<</Subtype/Widget/FT/Sig/T(sig)/V 14 0 R/Rect[10 40 90 60]/AP<</N 13 0 R>>>>",
            &stream(
                "/Subtype/Form/BBox[0 0 80 20]/Resources<</Font<</Helv 3 0 R>>>>",
                "BT /Helv 8 Tf 1 1 Td (Signed) Tj ET",
            ),
            "<</Type/Sig/Filter/Adobe.PPKLite/ByteRange[0 1 2 3]/Contents<00>>>",
        ],
    ));
    let form = doc.form();
    assert_eq!(form.signatures, 1);
    assert_eq!(doc.extras().signatures, 1);
    doc.set_field_text(field(&form, "a").id, "x").unwrap();
    let text = plain(&mut doc);
    assert!(!text.contains("ByteRange") && !text.contains("SigFlags") && !text.contains("Perms"));
    assert!(text.contains("/Stamp") && text.contains("(Signed)"));
    assert_eq!(doc.form().fields.len(), 1);
}

#[test]
fn scripts_are_named_not_run() {
    let mut doc = one(
        "/FT/Tx/AA<</F<</S/JavaScript/JS(AFDate_FormatEx\\(\"dd-mm-yyyy\"\\);)>>/C<</S/JavaScript/JS(AFSimple_Calculate\\(\"SUM\", [\"a\"]\\);)>>>>",
    );
    let f = doc.form().fields[0].clone();
    let format = f.format.unwrap();
    assert_eq!(
        (format.kind, format.detail.as_str()),
        ("date", "\"dd-mm-yyyy\"")
    );
    assert!(f.calculated && !f.checked);
    assert!(doc.extras().scripts);
}

// ---- the corpus, and broken files ------------------------------------------------

fn corpus() -> Vec<std::path::PathBuf> {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/pdf-corpus");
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

/// Fills in everything there is to fill in; what was set, by field name.
fn fill_all(doc: &mut Document) -> Vec<(String, FieldKind, String)> {
    let form = doc.form();
    let mut out = Vec::new();
    for f in &form.fields {
        let value = match f.kind {
            FieldKind::Text => {
                let max = f.max_length.unwrap_or(9) as usize;
                let text: String = "Test 1234".chars().take(max).collect();
                doc.set_field_text(f.id, &text).expect("a text field");
                text
            }
            FieldKind::Dropdown | FieldKind::List => {
                let Some(last) = f.options.len().checked_sub(1) else {
                    continue;
                };
                doc.set_field_choice(f.id, &[last]).expect("a choice");
                match f.kind {
                    FieldKind::List => f.options[last].0.clone(),
                    _ => f.options[last].1.clone(),
                }
            }
            FieldKind::Checkbox | FieldKind::Radio => {
                let w = f.widgets.last().expect("a widget").id;
                if doc.set_field_button(f.id, Some(w)).is_err() {
                    continue;
                }
                let now = doc.form();
                let f = now
                    .fields
                    .iter()
                    .find(|g| g.id == f.id)
                    .expect("still there");
                f.value.clone()
            }
            _ => continue,
        };
        out.push((f.name.clone(), f.kind, value));
        // Large forms: a sample is enough.
        if out.len() >= 60 {
            break;
        }
    }
    out
}

fn check(bytes: Vec<u8>) -> Result<usize, String> {
    let Ok(mut doc) = Document::open(bytes, "") else {
        return Ok(0);
    };
    let before = doc.form().fields.len();
    if before == 0 {
        return Ok(0);
    }
    let set = fill_all(&mut doc);
    let saved = doc.save(&Default::default()).map_err(|e| e.to_string())?;
    let mut back = Document::open(saved, "").map_err(|e| format!("reopen: {e}"))?;
    let form = back.form();
    for (name, kind, value) in &set {
        let same = form
            .fields
            .iter()
            .any(|f| f.name == *name && f.kind == *kind && f.value.trim_end() == value.trim_end());
        if !same {
            return Err(format!("{name:?} {kind:?} is not {value:?}"));
        }
    }
    // Copied to a new document: the same fields.
    let mut copy = Document::new();
    let all: Vec<usize> = (0..back.page_count()).collect();
    copy.copy_pages(&mut back, &all, 0)
        .map_err(|e| e.to_string())?;
    // Signed signatures become pictures.
    let copied = copy.form().fields.len();
    if copied != form.fields.len() - form.signatures {
        return Err(format!("{} fields copied as {copied}", form.fields.len()));
    }
    let mut flat = back;
    flat.flatten_form().map_err(|e| format!("flatten: {e}"))?;
    let saved = flat.save(&Default::default()).map_err(|e| e.to_string())?;
    let mut flat = Document::open(saved, "").map_err(|e| format!("reopen flat: {e}"))?;
    if flat.extras().fields != 0 {
        return Err("fields left after flattening".into());
    }
    Ok(before)
}

#[test]
fn corpus_forms() {
    let mut problems = Vec::new();
    let (mut files, mut fields) = (0, 0);
    for path in corpus() {
        let bytes = std::fs::read(&path).expect("readable");
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        match std::panic::catch_unwind(|| check(bytes)) {
            Ok(Ok(0)) => {}
            Ok(Ok(n)) => {
                files += 1;
                fields += n;
            }
            Ok(Err(e)) => problems.push(format!("{name}: {e}")),
            Err(_) => problems.push(format!("{name}: panicked")),
        }
    }
    eprintln!("corpus: {files} forms with {fields} fields filled in, copied and flattened");
    for p in &problems {
        eprintln!("PROBLEM {p}");
    }
    assert!(problems.is_empty(), "{} problems", problems.len());
}

/// Forms with bytes changed at random: nothing panics, loops or grows
/// without end. `PDF_FUZZ` sets how many tries (2,000 by default).
#[test]
fn broken_field_trees() {
    let mut seeds: Vec<Vec<u8>> = vec![form_file(
        "/Fields[12 0 R 15 0 R 16 0 R]/CO[15 0 R]/NeedAppearances true",
        &["13 0 R 14 0 R 16 0 R", "15 0 R 13 0 R"],
        "/Outlines 17 0 R/Dests<</d[10 0 R/Fit]>>",
        &[
            "<</FT/Btn/Ff 49152/T(person)/Kids[13 0 R 14 0 R]/Opt[(a)(b)]>>",
            "<</Subtype/Widget/Parent 12 0 R/Rect[10 10 90 30]/AS/Off/AP<</N<</a 20 0 R>>>>>>",
            "<</Subtype/Widget/Parent 12 0 R/Rect[10 40 90 60]/MK<</R 90/BC[1 0 0]/BG[1]>>>>",
            "<</Subtype/Widget/FT/Tx/Ff 16777216/MaxLen 9/T(person.first)/V(x y)/Rect[10 10 90 30]>>",
            "<</Subtype/Widget/FT/Ch/T(c)/Opt[[(1)(One)](Two)]/V[(1)(Two)]/I[0 1]/Rect[10 10 90 99]/BS<</W 2/S/B>>>>",
            "<</First 18 0 R/Last 18 0 R/Count 1>>",
            "<</Title(t)/Dest/d/First 19 0 R/Next 18 0 R/Parent 17 0 R>>",
            "<</Title(u)/A<</S/GoTo/D[1/XYZ 0 0 0]>>/First 18 0 R>>",
        ],
    )];
    for path in corpus() {
        let name = path.to_string_lossy().to_lowercase();
        if (name.contains("form") || name.contains("annotation") || name.contains("field"))
            && let Ok(bytes) = std::fs::read(&path)
            && bytes.len() < 60_000
        {
            // Uncompressed, so that the changes reach the objects.
            if let Ok(mut doc) = Document::open(bytes, "")
                && doc.extras().fields > 0
                && doc.extras().fields < 60
            {
                seeds.push(plain(&mut doc).chars().map(|c| c as u8).collect());
            }
        }
    }
    let tries: usize = std::env::var("PDF_FUZZ")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(2000);
    let mut state = 0x2545_F491_4F6C_DD1Du64;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let mut worst = std::time::Duration::ZERO;
    for k in 0..tries {
        let seed = &seeds[next() as usize % seeds.len()];
        let mut bytes = seed.clone();
        for _ in 0..1 + next() % 8 {
            let at = next() as usize % bytes.len();
            match next() % 5 {
                0 => bytes[at] = next() as u8,
                1 => bytes[at] = b"0123456789/[]<>()"[next() as usize % 17],
                2 => {
                    // One number for another: a reference gone astray.
                    if let Some(d) = (at..bytes.len()).find(|&i| bytes[i].is_ascii_digit()) {
                        bytes[d] = b'0' + (next() % 10) as u8;
                    }
                }
                3 => {
                    let from = next() as usize % seed.len();
                    let n = (next() as usize % 24)
                        .min(bytes.len() - at)
                        .min(seed.len() - from);
                    bytes[at..at + n].copy_from_slice(&seed[from..from + n]);
                }
                _ => {
                    let n = (next() as usize % 40).min(bytes.len() - at);
                    bytes.drain(at..at + n);
                }
            }
            if bytes.is_empty() {
                bytes = seed.clone();
            }
        }
        let keep = bytes.clone();
        let started = std::time::Instant::now();
        let result = std::panic::catch_unwind(|| {
            let Ok(mut doc) = Document::open(bytes, "") else {
                return;
            };
            doc.extras();
            fill_all_any(&mut doc);
            let mut copy = Document::new();
            let pages: Vec<usize> = (0..doc.page_count()).step_by(2).collect();
            let _ = copy.copy_pages(&mut doc, &pages, 0);
            let _ = copy.copy_pages(&mut doc, &pages, 0);
            copy.copy_outline(&mut doc, Some("x"));
            copy.form();
            let _ = copy.save(&Default::default());
            if doc.page_count() > 1 {
                let _ = doc.remove_page(0);
            }
            let _ = doc.save(&Default::default());
            let _ = doc.flatten_form();
            let _ = doc.save(&Default::default());
        });
        worst = worst.max(started.elapsed());
        if result.is_err() {
            let at = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
                .join(format!("pdf-forms-crash-{k}.pdf"));
            let _ = std::fs::write(&at, keep);
            panic!("try {k} panicked: {}", at.display());
        }
    }
    eprintln!(
        "{tries} broken forms from {} files; the slowest took {worst:?}",
        seeds.len()
    );
}

fn fill_all_any(doc: &mut Document) {
    for f in doc.form().fields.iter().take(30) {
        let _ = doc.set_field_text(f.id, "Text with words");
        let _ = doc.set_field_choice(f.id, &[0, 1]);
        let _ = doc.set_field_button(f.id, f.widgets.first().map(|w| w.id));
    }
}
