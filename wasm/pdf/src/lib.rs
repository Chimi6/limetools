//! The pdf module as WebAssembly: C-ABI exports over the module's linear
//! memory, used by `pdf.js`. Documents live in the module and are named
//! by handles (small positive integers).
//!
//! Conventions:
//! - `input(len) -> ptr`: the module's input buffer, at least `len`
//!   bytes. A call's variable-size argument (PDF bytes, text, a font, an
//!   image, an SVG path, a list of page indexes as little-endian u32) is
//!   written there first and its length passed. `open` takes the buffer's
//!   bytes over as the document's source without a copy.
//! - Results that are bytes or JSON go to the output buffer: the call
//!   returns their length and `output_ptr()` says where they are, valid
//!   until the next call.
//! - A negative return is an error: -1 not a PDF, -2 wrong password, -3
//!   unsupported, -4 damaged, -5 no such page, -6 bad handle, -7 font,
//!   -8 image; `error_ptr()`/`error_len()` hold the message.
//! - Colors are three components 0 to 1; a negative red means none.
//!
//! The only `unsafe` is none: the host reads and writes memory through
//! the pointers these return, and Rust only sees its own `Vec`s.

use pdf::{
    Blend, Color, Document, Encryption, Error, FontId, ImageId, Paint, Permissions, SaveOptions,
    StandardFont,
};
#[cfg(feature = "full")]
use pdf::{
    CompressOptions, Field, FieldKind, Filled, Form, ImageMode, PathMode, RedactOptions, Widget,
};
use std::cell::RefCell;

struct State {
    documents: Vec<Option<Document>>,
    input: Vec<u8>,
    output: Vec<u8>,
    error: String,
}

thread_local! {
    static STATE: RefCell<State> = const { RefCell::new(State {
        documents: Vec::new(),
        input: Vec::new(),
        output: Vec::new(),
        error: String::new(),
    }) };
}

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn code(error: &Error) -> i32 {
    match error {
        Error::NotPdf => -1,
        Error::Password => -2,
        Error::Unsupported(_) => -3,
        Error::Damaged(_) => -4,
        Error::NoPage(_) => -5,
        Error::NoFont | Error::NoImage | Error::NoField => -6,
        Error::Font(_) => -7,
        Error::Image(_) => -8,
    }
}

fn fail(s: &mut State, error: Error) -> i32 {
    s.error = error.to_string();
    code(&error)
}

/// Runs `f` on document `handle`, turning errors into codes.
fn with_doc(
    handle: u32,
    f: impl FnOnce(&mut Document, &[u8], &mut Vec<u8>) -> Result<i32, Error>,
) -> i32 {
    STATE.with_borrow_mut(|s| {
        let State {
            documents,
            input,
            output,
            error,
        } = s;
        let Some(Some(doc)) = documents.get_mut(handle as usize) else {
            *error = "no such document".into();
            return -6;
        };
        match f(doc, input, output) {
            Ok(v) => v,
            Err(e) => {
                *error = e.to_string();
                code(&e)
            }
        }
    })
}

fn text(input: &[u8], len: usize) -> String {
    String::from_utf8_lossy(&input[..len.min(input.len())]).into_owned()
}

fn store(s: &mut State, doc: Document) -> i32 {
    if let Some(i) = s.documents.iter().skip(1).position(Option::is_none) {
        s.documents[i + 1] = Some(doc);
        return (i + 1) as i32;
    }
    if s.documents.is_empty() {
        s.documents.push(None);
    }
    s.documents.push(Some(doc));
    (s.documents.len() - 1) as i32
}

#[unsafe(no_mangle)]
pub extern "C" fn input(len: usize) -> *mut u8 {
    STATE.with_borrow_mut(|s| {
        if s.input.len() < len {
            s.input.resize(len, 0);
        }
        s.input.as_mut_ptr()
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn output_ptr() -> *const u8 {
    STATE.with_borrow(|s| s.output.as_ptr())
}

#[unsafe(no_mangle)]
pub extern "C" fn error_ptr() -> *const u8 {
    STATE.with_borrow(|s| s.error.as_ptr())
}

#[unsafe(no_mangle)]
pub extern "C" fn error_len() -> usize {
    STATE.with_borrow(|s| s.error.len())
}

#[unsafe(no_mangle)]
pub extern "C" fn version_ptr() -> *const u8 {
    VERSION.as_ptr()
}

#[unsafe(no_mangle)]
pub extern "C" fn version_len() -> usize {
    VERSION.len()
}

/// Opens the `len` bytes of the input buffer (taken over, not copied) with
/// the password that follows them (`password_len` bytes of UTF-8).
#[unsafe(no_mangle)]
pub extern "C" fn open_document(len: usize, password_len: usize) -> i32 {
    STATE.with_borrow_mut(|s| {
        let mut bytes = std::mem::take(&mut s.input);
        let end = (len + password_len).min(bytes.len());
        let password = String::from_utf8_lossy(&bytes[len.min(end)..end]).into_owned();
        bytes.truncate(len);
        match Document::open(bytes, &password) {
            Ok(doc) => store(s, doc),
            Err(e) => fail(s, e),
        }
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn create_document() -> i32 {
    STATE.with_borrow_mut(|s| store(s, Document::new()))
}

#[unsafe(no_mangle)]
pub extern "C" fn close_document(handle: u32) {
    STATE.with_borrow_mut(|s| {
        if let Some(slot) = s.documents.get_mut(handle as usize) {
            *slot = None;
        }
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn page_count(handle: u32) -> i32 {
    with_doc(handle, |d, _, _| Ok(d.page_count() as i32))
}

/// The document as JSON: `{"pages":[[mx0,my0,mx1,my1,cx0,cy0,cx1,cy1,rot],…],
/// "info":{key:text},"security":null|{…},"xmp":bool,"version":"1.7"}`.
#[unsafe(no_mangle)]
pub extern "C" fn describe(handle: u32) -> i32 {
    with_doc(handle, |d, _, out| {
        out.clear();
        out.extend_from_slice(b"{\"pages\":[");
        for i in 0..d.page_count() {
            let p = d.page_info(i)?;
            if i > 0 {
                out.push(b',');
            }
            out.push(b'[');
            for v in p.media_box.iter().chain(&p.crop_box) {
                pdf::cos::write::write_real(out, *v);
                out.push(b',');
            }
            pdf::cos::write::write_integer(out, i64::from(p.rotation));
            out.push(b']');
        }
        out.extend_from_slice(b"],\"info\":{");
        for (k, (key, value)) in d.info().iter().enumerate() {
            if k > 0 {
                out.push(b',');
            }
            json_string(out, key);
            out.push(b':');
            json_string(out, value);
        }
        out.extend_from_slice(b"},\"security\":");
        match d.security() {
            None => out.extend_from_slice(b"null"),
            Some(sec) => {
                out.extend_from_slice(b"{\"method\":");
                json_string(out, sec.method);
                out.extend_from_slice(b",\"revision\":");
                pdf::cos::write::write_integer(out, i64::from(sec.revision));
                out.extend_from_slice(b",\"bits\":");
                pdf::cos::write::write_integer(out, i64::from(sec.bits));
                out.extend_from_slice(b",\"owner\":");
                out.extend_from_slice(if sec.owner { b"true" } else { b"false" });
                out.extend_from_slice(b",\"permissions\":");
                permissions_json(out, Permissions::from_bits(sec.permissions));
                out.push(b'}');
            }
        }
        out.extend_from_slice(b",\"xmp\":");
        out.extend_from_slice(if d.xmp().is_some() { b"true" } else { b"false" });
        out.push(b'}');
        Ok(out.len() as i32)
    })
}

fn permissions_json(out: &mut Vec<u8>, p: Permissions) {
    let fields = [
        ("print", p.print),
        ("modify", p.modify),
        ("copy", p.copy),
        ("annotate", p.annotate),
        ("fillForms", p.fill_forms),
        ("accessibility", p.accessibility),
        ("assemble", p.assemble),
        ("printHighQuality", p.print_high),
    ];
    out.push(b'{');
    for (k, (name, on)) in fields.iter().enumerate() {
        if k > 0 {
            out.push(b',');
        }
        json_string(out, name);
        out.push(b':');
        out.extend_from_slice(if *on { b"true" } else { b"false" });
    }
    out.push(b'}');
}

fn json_string(out: &mut Vec<u8>, text: &str) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    out.push(b'"');
    for c in text.chars() {
        match c {
            '"' => out.extend_from_slice(b"\\\""),
            '\\' => out.extend_from_slice(b"\\\\"),
            c if (c as u32) < 0x20 => {
                let v = c as u32;
                out.extend_from_slice(b"\\u00");
                out.push(HEX[(v >> 4) as usize]);
                out.push(HEX[(v & 15) as usize]);
            }
            c => {
                let mut buf = [0u8; 4];
                out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            }
        }
    }
    out.push(b'"');
}

#[unsafe(no_mangle)]
pub extern "C" fn set_rotation(handle: u32, page: u32, degrees: i32) -> i32 {
    with_doc(handle, |d, _, _| {
        d.set_rotation(page as usize, i64::from(degrees)).map(|_| 0)
    })
}

/// `which`: 0 MediaBox, 1 CropBox, 2 BleedBox, 3 TrimBox, 4 ArtBox.
#[unsafe(no_mangle)]
pub extern "C" fn set_box(
    handle: u32,
    page: u32,
    which: u32,
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
) -> i32 {
    let key: &[u8] = match which {
        0 => b"MediaBox",
        1 => b"CropBox",
        2 => b"BleedBox",
        3 => b"TrimBox",
        _ => b"ArtBox",
    };
    with_doc(handle, |d, _, _| {
        d.set_box(page as usize, key, [x0, y0, x1, y1]).map(|_| 0)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn remove_page(handle: u32, page: u32) -> i32 {
    with_doc(handle, |d, _, _| d.remove_page(page as usize).map(|_| 0))
}

#[unsafe(no_mangle)]
pub extern "C" fn move_page(handle: u32, from: u32, to: u32) -> i32 {
    with_doc(handle, |d, _, _| {
        d.move_page(from as usize, to as usize).map(|_| 0)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn insert_page(handle: u32, at: u32, width: f64, height: f64) -> i32 {
    with_doc(handle, |d, _, _| {
        Ok(d.insert_page(at as usize, width, height) as i32)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn duplicate_page(handle: u32, page: u32, at: u32) -> i32 {
    with_doc(handle, |d, _, _| {
        d.duplicate_page(page as usize, at as usize)
            .map(|i| i as i32)
    })
}

fn indexes(input: &[u8], count: usize) -> Vec<usize> {
    input
        .chunks_exact(4)
        .take(count)
        .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]) as usize)
        .collect()
}

/// Keeps the `count` pages listed in the input (u32 indexes), in order.
#[unsafe(no_mangle)]
pub extern "C" fn reorder(handle: u32, count: usize) -> i32 {
    with_doc(handle, |d, input, _| {
        d.reorder(&indexes(input, count)).map(|_| 0)
    })
}

/// Copies `count` pages of `source` (u32 indexes in the input) into
/// `target` at `at`; returns the index of the first copy.
#[unsafe(no_mangle)]
pub extern "C" fn copy_pages(target: u32, source: u32, count: usize, at: u32) -> i32 {
    STATE.with_borrow_mut(|s| {
        let list = indexes(&s.input, count);
        if target == source {
            let State {
                documents, error, ..
            } = s;
            let Some(Some(doc)) = documents.get_mut(target as usize) else {
                *error = "no such document".into();
                return -6;
            };
            let mut first = -1;
            for (k, &i) in list.iter().enumerate() {
                match doc.duplicate_page(i, at as usize + k) {
                    Ok(index) if k == 0 => first = index as i32,
                    Ok(_) => {}
                    Err(e) => {
                        *error = e.to_string();
                        return code(&e);
                    }
                }
            }
            return first;
        }
        let Some(mut src) = s.documents.get_mut(source as usize).and_then(Option::take) else {
            s.error = "no such document".into();
            return -6;
        };
        let result = match s.documents.get_mut(target as usize) {
            Some(Some(dst)) => dst.copy_pages(&mut src, &list, at as usize),
            _ => Err(Error::NoFont),
        };
        s.documents[source as usize] = Some(src);
        match result {
            Ok(pages) => pages.first().map_or(0, |&i| i as i32),
            Err(Error::NoFont) => {
                s.error = "no such document".into();
                -6
            }
            Err(e) => fail(s, e),
        }
    })
}

/// One of the standard 14 fonts by index (pdf.js's STANDARD_FONTS order).
#[unsafe(no_mangle)]
pub extern "C" fn standard_font(handle: u32, which: u32) -> i32 {
    with_doc(handle, |d, _, _| {
        let font = *StandardFont::ALL.get(which as usize).ok_or(Error::NoFont)?;
        Ok(d.standard_font(font).0 as i32)
    })
}

/// Embeds the TrueType or OpenType font in the input (`len` bytes).
#[unsafe(no_mangle)]
pub extern "C" fn embed_font(handle: u32, len: usize, face: u32) -> i32 {
    with_doc(handle, |d, input, _| {
        d.embed_font(input[..len.min(input.len())].to_vec(), face)
            .map(|f| f.0 as i32)
    })
}

/// The width of the input's text (`len` bytes of UTF-8) at `size`.
#[unsafe(no_mangle)]
pub extern "C" fn text_width(handle: u32, font: u32, len: usize, size: f64) -> f64 {
    let mut width = f64::NAN;
    with_doc(handle, |d, input, _| {
        width = d.text_width(FontId(font as usize), &text(input, len), size)?;
        Ok(0)
    });
    width
}

#[unsafe(no_mangle)]
pub extern "C" fn font_height(handle: u32, font: u32, size: f64, descender: u32) -> f64 {
    let mut height = f64::NAN;
    with_doc(handle, |d, _, _| {
        height = d.font_height(FontId(font as usize), size, descender != 0)?;
        Ok(0)
    });
    height
}

/// Embeds the JPEG or PNG in the input; its size is then in
/// `image_width`/`image_height`.
#[unsafe(no_mangle)]
pub extern "C" fn embed_image(handle: u32, len: usize) -> i32 {
    with_doc(handle, |d, input, _| {
        d.embed_image(&input[..len.min(input.len())])
            .map(|i| i.0 as i32)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn image_width(handle: u32, image: u32) -> i32 {
    with_doc(handle, |d, _, _| {
        d.image_size(ImageId(image as usize)).map(|s| s.0 as i32)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn image_height(handle: u32, image: u32) -> i32 {
    with_doc(handle, |d, _, _| {
        d.image_size(ImageId(image as usize)).map(|s| s.1 as i32)
    })
}

fn color(r: f64, g: f64, b: f64) -> Option<Color> {
    (r >= 0.0).then(|| Color::rgb(r, g, b))
}

#[allow(clippy::too_many_arguments)]
fn paint(
    fill: (f64, f64, f64),
    stroke: (f64, f64, f64),
    line_width: f64,
    line_cap: i32,
    fill_opacity: f64,
    stroke_opacity: f64,
    blend: u32,
) -> Paint {
    Paint {
        fill: color(fill.0, fill.1, fill.2),
        stroke: color(stroke.0, stroke.1, stroke.2),
        line_width,
        line_cap: (line_cap >= 0).then_some(line_cap as u8),
        fill_opacity,
        stroke_opacity,
        blend: *Blend::ALL.get(blend as usize).unwrap_or(&Blend::Normal),
    }
}

/// Draws the input's text (`len` bytes).
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub extern "C" fn draw_text(
    handle: u32,
    page: u32,
    font: u32,
    len: usize,
    size: f64,
    x: f64,
    y: f64,
    rotate: f64,
    r: f64,
    g: f64,
    b: f64,
    opacity: f64,
) -> i32 {
    with_doc(handle, |d, input, _| {
        let t = text(input, len);
        d.draw_text(
            page as usize,
            &t,
            FontId(font as usize),
            size,
            x,
            y,
            rotate,
            Color::rgb(r, g, b),
            opacity,
        )
        .map(|_| 0)
    })
}

#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub extern "C" fn draw_image(
    handle: u32,
    page: u32,
    image: u32,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    rotate: f64,
    opacity: f64,
) -> i32 {
    with_doc(handle, |d, _, _| {
        d.draw_image(
            page as usize,
            ImageId(image as usize),
            x,
            y,
            width,
            height,
            rotate,
            opacity,
        )
        .map(|_| 0)
    })
}

/// `shape`: 0 rectangle (x, y the bottom-left corner, a, b the width and
/// height), 1 ellipse (x, y the centre, a, b the radii).
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub extern "C" fn draw_shape(
    handle: u32,
    page: u32,
    shape: u32,
    x: f64,
    y: f64,
    a: f64,
    b: f64,
    rotate: f64,
    fill_r: f64,
    fill_g: f64,
    fill_b: f64,
    stroke_r: f64,
    stroke_g: f64,
    stroke_b: f64,
    line_width: f64,
    line_cap: i32,
    fill_opacity: f64,
    stroke_opacity: f64,
    blend: u32,
) -> i32 {
    let p = paint(
        (fill_r, fill_g, fill_b),
        (stroke_r, stroke_g, stroke_b),
        line_width,
        line_cap,
        fill_opacity,
        stroke_opacity,
        blend,
    );
    with_doc(handle, |d, _, _| {
        if shape == 0 {
            d.draw_rectangle(page as usize, x, y, a, b, rotate, &p)
        } else {
            d.draw_ellipse(page as usize, x, y, a, b, rotate, &p)
        }
        .map(|_| 0)
    })
}

/// Draws the SVG path in the input (`len` bytes).
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub extern "C" fn draw_svg_path(
    handle: u32,
    page: u32,
    len: usize,
    x: f64,
    y: f64,
    scale: f64,
    rotate: f64,
    fill_r: f64,
    fill_g: f64,
    fill_b: f64,
    stroke_r: f64,
    stroke_g: f64,
    stroke_b: f64,
    line_width: f64,
    line_cap: i32,
    fill_opacity: f64,
    stroke_opacity: f64,
    blend: u32,
) -> i32 {
    let p = paint(
        (fill_r, fill_g, fill_b),
        (stroke_r, stroke_g, stroke_b),
        line_width,
        line_cap,
        fill_opacity,
        stroke_opacity,
        blend,
    );
    with_doc(handle, |d, input, _| {
        let path = text(input, len);
        d.draw_svg_path(page as usize, &path, x, y, scale, rotate, &p)
            .map(|_| 0)
    })
}

#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub extern "C" fn draw_line(
    handle: u32,
    page: u32,
    x1: f64,
    y1: f64,
    x2: f64,
    y2: f64,
    r: f64,
    g: f64,
    b: f64,
    width: f64,
    line_cap: i32,
    opacity: f64,
) -> i32 {
    let p = paint(
        (-1.0, 0.0, 0.0),
        (r, g, b),
        width,
        line_cap,
        1.0,
        opacity,
        0,
    );
    with_doc(handle, |d, _, _| {
        d.draw_line(page as usize, (x1, y1), (x2, y2), &p)
            .map(|_| 0)
    })
}

/// Sets an information entry: the input holds the key (`key_len` bytes)
/// then the value (`value_len` bytes); a negative `value_len` removes it.
#[unsafe(no_mangle)]
pub extern "C" fn set_info(handle: u32, key_len: usize, value_len: i32) -> i32 {
    with_doc(handle, |d, input, _| {
        let key = text(input, key_len);
        if value_len < 0 {
            d.set_info(&key, None);
        } else {
            let end = (key_len + value_len as usize).min(input.len());
            let value = String::from_utf8_lossy(&input[key_len.min(end)..end]).into_owned();
            d.set_info(&key, Some(&value));
        }
        Ok(0)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn remove_info(handle: u32) -> i32 {
    with_doc(handle, |d, _, _| {
        d.remove_info();
        Ok(0)
    })
}

/// The XMP packet into the output (its length), or -9 when there is none.
#[unsafe(no_mangle)]
pub extern "C" fn xmp(handle: u32) -> i32 {
    with_doc(handle, |d, _, out| {
        out.clear();
        match d.xmp() {
            Some(bytes) => {
                out.extend_from_slice(&bytes);
                Ok(out.len() as i32)
            }
            None => Ok(-9),
        }
    })
}

/// Sets the XMP packet to the input's `len` bytes; negative removes it.
#[unsafe(no_mangle)]
pub extern "C" fn set_xmp(handle: u32, len: i32) -> i32 {
    with_doc(handle, |d, input, _| {
        if len < 0 {
            d.set_xmp(None);
        } else {
            d.set_xmp(Some(&input[..(len as usize).min(input.len())]));
        }
        Ok(0)
    })
}

/// Saves into the output buffer. `flags`: bit 0 object streams, bit 1
/// compress unfiltered streams, bit 2 encrypt (AES-256). To encrypt, the
/// input holds the user password (`user_len` bytes), the owner password
/// (`owner_len`), then 32 random bytes; `permissions` is the /P value.
#[unsafe(no_mangle)]
pub extern "C" fn save(
    handle: u32,
    flags: u32,
    user_len: usize,
    owner_len: usize,
    permissions: i32,
) -> i32 {
    with_doc(handle, |d, input, out| {
        let encrypt = (flags & 4 != 0).then(|| {
            let user = text(input, user_len);
            let owner_end = (user_len + owner_len).min(input.len());
            let owner =
                String::from_utf8_lossy(&input[user_len.min(owner_end)..owner_end]).into_owned();
            let seed_end = (owner_end + 32).min(input.len());
            Encryption {
                user_password: user,
                owner_password: owner,
                permissions: Permissions::from_bits(permissions),
                seed: input[owner_end..seed_end].to_vec(),
            }
        });
        let options = SaveOptions {
            object_streams: flags & 1 != 0,
            compress: flags & 2 != 0,
            encrypt,
        };
        *out = d.save(&options)?;
        Ok(out.len() as i32)
    })
}

// ---- content: text, redaction, scrubbing, compression ---------------------
// The full build only (feature `full`, pdf.wasm); pdf-core.wasm has none
// of these exports, and pdf.js loads the full build for them.

/// Page `page`'s text with positions, binary in the output buffer:
/// u32 glyph count, u32 text length (bytes), then per glyph eight f32
/// (the quad: baseline start, baseline end, top end, top start, x then y,
/// default user space), u32 start and u32 length in the text (UTF-16
/// units), u32 flags (bit 0: invisible), then the text as UTF-8. All
/// little-endian.
#[cfg(feature = "full")]
#[unsafe(no_mangle)]
pub extern "C" fn page_text(handle: u32, page: u32) -> i32 {
    with_doc(handle, |d, _, out| {
        let t = d.page_text(page as usize)?;
        out.clear();
        out.extend_from_slice(&(t.glyphs.len() as u32).to_le_bytes());
        out.extend_from_slice(&(t.text.len() as u32).to_le_bytes());
        for g in &t.glyphs {
            for p in &g.quad {
                out.extend_from_slice(&(p[0] as f32).to_le_bytes());
                out.extend_from_slice(&(p[1] as f32).to_le_bytes());
            }
            out.extend_from_slice(&g.start.to_le_bytes());
            out.extend_from_slice(&g.len.to_le_bytes());
            out.extend_from_slice(&u32::from(g.invisible).to_le_bytes());
        }
        out.extend_from_slice(t.text.as_bytes());
        Ok(out.len() as i32)
    })
}

/// Redacts page `page` under `count` boxes read from the input buffer
/// (x0, y0, x1, y1 as little-endian f64, default user space). `flags`:
/// bit 0 leave the boxes unpainted, bit 1 remove every path a box
/// touches, bit 2 remove whole images, bit 3 keep annotations. The fill
/// is (r, g, b). The report goes to the output buffer as JSON:
/// `{"glyphs","images","paths","annotations","forms","flatten":null|text}`.
#[cfg(feature = "full")]
#[unsafe(no_mangle)]
pub extern "C" fn redact_page(
    handle: u32,
    page: u32,
    count: usize,
    flags: u32,
    r: f64,
    g: f64,
    b: f64,
) -> i32 {
    with_doc(handle, |d, input, out| {
        let mut rects = Vec::with_capacity(count);
        for k in 0..count {
            let at = k * 32;
            let Some(chunk) = input.get(at..at + 32) else {
                break;
            };
            let v: Vec<f64> = chunk
                .chunks_exact(8)
                .map(|c| f64::from_le_bytes(c.try_into().expect("eight bytes")))
                .collect();
            rects.push(pdf::geom::Rect::new(v[0], v[1], v[2], v[3]));
        }
        let options = RedactOptions {
            fill: (flags & 1 == 0).then(|| Color::rgb(r, g, b)),
            paths: if flags & 2 != 0 {
                PathMode::Touched
            } else {
                PathMode::Covered
            },
            images: if flags & 4 != 0 {
                ImageMode::Remove
            } else {
                ImageMode::Pixels
            },
            annotations: flags & 8 == 0,
        };
        let report = d.redact_page(page as usize, &rects, &options)?;
        out.clear();
        out.push(b'{');
        for (k, (key, v)) in [
            ("glyphs", report.glyphs),
            ("images", report.images),
            ("paths", report.paths),
            ("annotations", report.annotations),
            ("forms", report.forms),
        ]
        .iter()
        .enumerate()
        {
            if k > 0 {
                out.push(b',');
            }
            json_string(out, key);
            out.push(b':');
            pdf::cos::write::write_integer(out, *v as i64);
        }
        out.extend_from_slice(b",\"flatten\":");
        match &report.flatten {
            Some(reason) => json_string(out, reason),
            None => out.extend_from_slice(b"null"),
        }
        out.push(b'}');
        Ok(out.len() as i32)
    })
}

/// Replaces the terms (the first `len` input bytes, one term a line) in
/// every text string and XMP packet with the `replacement_len` bytes that
/// follow. Returns how many strings changed.
#[cfg(feature = "full")]
#[unsafe(no_mangle)]
pub extern "C" fn scrub_text(handle: u32, len: usize, replacement_len: usize) -> i32 {
    with_doc(handle, |d, input, _| {
        let terms: Vec<String> = text(input, len).lines().map(str::to_string).collect();
        let end = (len + replacement_len).min(input.len());
        let replacement = String::from_utf8_lossy(&input[len.min(end)..end]).into_owned();
        Ok(d.scrub_text(&terms, &replacement) as i32)
    })
}

/// Compresses the document in place. `quality` 1 to 100 stores
/// photographic images as JPEG (0: lossless only); `max_dpi` > 0
/// resamples images above `threshold` times it. `flags`: bit 0 skip
/// stream recompression, bit 1 skip duplicate merging, bit 2 keep unused
/// resources, bit 3 keep thumbnails and private data. The report goes to
/// the output buffer as JSON.
#[cfg(feature = "full")]
#[unsafe(no_mangle)]
pub extern "C" fn compress(
    handle: u32,
    quality: u32,
    max_dpi: f64,
    threshold: f64,
    flags: u32,
) -> i32 {
    with_doc(handle, |d, _, out| {
        let options = CompressOptions {
            jpeg_quality: (quality > 0).then(|| quality.min(100) as u8),
            max_dpi: (max_dpi > 0.0).then_some(max_dpi),
            threshold: if threshold > 0.0 { threshold } else { 1.5 },
            recompress_streams: flags & 1 == 0,
            merge_duplicates: flags & 2 == 0,
            drop_unused: flags & 4 == 0,
            strip: flags & 8 == 0,
        };
        let r = d.compress(&options);
        out.clear();
        out.push(b'{');
        for (k, (key, v)) in [
            ("images", r.images as u64),
            ("imagesResampled", r.images_resampled as u64),
            ("imagesToJpeg", r.images_to_jpeg as u64),
            ("streams", r.streams as u64),
            ("duplicates", r.duplicates as u64),
            ("resourcesDropped", r.resources_dropped as u64),
            ("imageBytesBefore", r.image_bytes_before),
            ("imageBytesAfter", r.image_bytes_after),
            ("streamBytesBefore", r.stream_bytes_before),
            ("streamBytesAfter", r.stream_bytes_after),
        ]
        .iter()
        .enumerate()
        {
            if k > 0 {
                out.push(b',');
            }
            json_string(out, key);
            out.push(b':');
            pdf::cos::write::write_integer(out, *v as i64);
        }
        out.push(b'}');
        Ok(out.len() as i32)
    })
}

// ---- what is outside the pages -------------------------------------------------

/// A JSON object of `"key":value` pairs, the values written as given.
fn json_object(out: &mut Vec<u8>, entries: &[(&str, String)]) {
    out.push(b'{');
    for (k, (key, value)) in entries.iter().enumerate() {
        if k > 0 {
            out.push(b',');
        }
        json_string(out, key);
        out.push(b':');
        out.extend_from_slice(value.as_bytes());
    }
    out.push(b'}');
}

fn quoted(text: &str) -> String {
    let mut out = Vec::with_capacity(text.len() + 2);
    json_string(&mut out, text);
    String::from_utf8_lossy(&out).into_owned()
}

/// `{"bookmarks":n,"fields":n,"attachments":n,"signatures":n,"scripts":bool,"xfa":bool}`.
#[unsafe(no_mangle)]
pub extern "C" fn extras(handle: u32) -> i32 {
    with_doc(handle, |d, _, out| {
        let e = d.extras();
        out.clear();
        json_object(
            out,
            &[
                ("bookmarks", e.bookmarks.to_string()),
                ("fields", e.fields.to_string()),
                ("attachments", e.attachments.to_string()),
                ("signatures", e.signatures.to_string()),
                ("scripts", e.scripts.to_string()),
                ("xfa", e.xfa.to_string()),
            ],
        );
        Ok(out.len() as i32)
    })
}

/// Copies `source`'s bookmarks to the pages copied into `target`, under a
/// bookmark named by the input's `len` bytes unless `len` is negative;
/// how many.
#[unsafe(no_mangle)]
pub extern "C" fn copy_bookmarks(target: u32, source: u32, len: i32) -> i32 {
    STATE.with_borrow_mut(|s| {
        let under = usize::try_from(len).ok().map(|len| text(&s.input, len));
        if target == source {
            return 0;
        }
        let Some(mut src) = s.documents.get_mut(source as usize).and_then(Option::take) else {
            s.error = "no such document".into();
            return -6;
        };
        let added = match s.documents.get_mut(target as usize) {
            Some(Some(dst)) => dst.copy_outline(&mut src, under.as_deref()) as i32,
            _ => {
                s.error = "no such document".into();
                -6
            }
        };
        s.documents[source as usize] = Some(src);
        added
    })
}

/// What came along with copied pages, as JSON.
#[unsafe(no_mangle)]
pub extern "C" fn carried(handle: u32) -> i32 {
    with_doc(handle, |d, _, out| {
        let c = d.carried();
        let renamed: Vec<String> = c
            .renamed
            .iter()
            .map(|(old, new)| format!("[{},{}]", quoted(old), quoted(new)))
            .collect();
        out.clear();
        json_object(
            out,
            &[
                ("fields", c.fields.to_string()),
                ("renamed", format!("[{}]", renamed.join(","))),
                ("bookmarks", c.bookmarks.to_string()),
                ("signatures", c.signatures.to_string()),
                ("calculations", c.calculations.to_string()),
                ("scripts", c.scripts.to_string()),
            ],
        );
        Ok(out.len() as i32)
    })
}

// ---- forms (the full build) -------------------------------------------------------

#[cfg(feature = "full")]
fn widget_json(w: &Widget) -> String {
    let mut out = Vec::new();
    let mut rect = Vec::new();
    rect.push(b'[');
    for (k, v) in w.rect.iter().enumerate() {
        if k > 0 {
            rect.push(b',');
        }
        pdf::cos::write::write_real(&mut rect, *v);
    }
    rect.push(b']');
    json_object(
        &mut out,
        &[
            ("id", w.id.to_string()),
            ("page", w.page.to_string()),
            ("rect", String::from_utf8_lossy(&rect).into_owned()),
            ("rotation", w.rotation.to_string()),
            ("state", quoted(&w.state)),
            ("export", quoted(&w.export)),
            ("on", w.on.to_string()),
            ("hidden", w.hidden.to_string()),
            ("caption", quoted(&w.caption)),
        ],
    );
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(feature = "full")]
fn list_json<T>(items: &[T], item: impl Fn(&T) -> String) -> String {
    let items: Vec<String> = items.iter().map(item).collect();
    format!("[{}]", items.join(","))
}

#[cfg(feature = "full")]
fn field_json(f: &Field) -> String {
    let kind = match f.kind {
        FieldKind::Text => "text",
        FieldKind::Checkbox => "checkbox",
        FieldKind::Radio => "radio",
        FieldKind::Dropdown => "dropdown",
        FieldKind::List => "list",
        FieldKind::Button => "button",
        FieldKind::Signature => "signature",
    };
    let mut size = Vec::new();
    pdf::cos::write::write_real(&mut size, f.size);
    let mut out = Vec::new();
    json_object(
        &mut out,
        &[
            ("id", f.id.to_string()),
            ("name", quoted(&f.name)),
            ("label", quoted(&f.label)),
            ("kind", quoted(kind)),
            ("readOnly", f.read_only.to_string()),
            ("required", f.required.to_string()),
            ("multiline", f.multiline.to_string()),
            ("password", f.password.to_string()),
            ("comb", f.comb.to_string()),
            (
                "maxLength",
                f.max_length.map_or("null".into(), |n| n.to_string()),
            ),
            ("editable", f.editable.to_string()),
            ("multiple", f.multiple.to_string()),
            ("alwaysOne", f.always_one.to_string()),
            ("value", quoted(&f.value)),
            ("default", quoted(&f.default)),
            (
                "options",
                list_json(&f.options, |(value, label)| {
                    format!("[{},{}]", quoted(value), quoted(label))
                }),
            ),
            ("selected", list_json(&f.selected, usize::to_string)),
            ("align", f.align.to_string()),
            ("size", String::from_utf8_lossy(&size).into_owned()),
            (
                "format",
                f.format.as_ref().map_or("null".into(), |t| {
                    format!("[{},{}]", quoted(t.kind), quoted(&t.detail))
                }),
            ),
            ("calculated", f.calculated.to_string()),
            ("checked", f.checked.to_string()),
            ("widgets", list_json(&f.widgets, widget_json)),
        ],
    );
    String::from_utf8_lossy(&out).into_owned()
}

/// The form as JSON (see pdf.js, `form`).
#[cfg(feature = "full")]
#[unsafe(no_mangle)]
pub extern "C" fn form(handle: u32) -> i32 {
    with_doc(handle, |d, _, out| {
        let f: Form = d.form();
        out.clear();
        json_object(
            out,
            &[
                ("fields", list_json(&f.fields, field_json)),
                ("order", list_json(&f.order, u32::to_string)),
                ("unplaced", f.unplaced.to_string()),
                ("xfa", quoted(f.xfa)),
                ("signatures", f.signatures.to_string()),
                ("scripts", f.scripts.to_string()),
            ],
        );
        Ok(out.len() as i32)
    })
}

#[cfg(feature = "full")]
fn filled_json(out: &mut Vec<u8>, f: &Filled) -> i32 {
    out.clear();
    json_object(
        out,
        &[
            ("missing", quoted(&f.missing)),
            ("clipped", f.clipped.to_string()),
        ],
    );
    out.len() as i32
}

/// Types the input's `len` bytes into field `id`; the output says how it
/// came out: `{"missing":"","clipped":false}`.
#[cfg(feature = "full")]
#[unsafe(no_mangle)]
pub extern "C" fn set_field_text(handle: u32, id: u32, len: usize) -> i32 {
    with_doc(handle, |d, input, out| {
        let f = d.set_field_text(id, &text(input, len))?;
        Ok(filled_json(out, &f))
    })
}

/// Chooses the `count` options listed in the input (u32 places).
#[cfg(feature = "full")]
#[unsafe(no_mangle)]
pub extern "C" fn set_field_choice(handle: u32, id: u32, count: usize) -> i32 {
    with_doc(handle, |d, input, out| {
        let f = d.set_field_choice(id, &indexes(input, count))?;
        Ok(filled_json(out, &f))
    })
}

/// Turns on the check box or radio button `widget`, or the field off (0).
#[cfg(feature = "full")]
#[unsafe(no_mangle)]
pub extern "C" fn set_field_button(handle: u32, id: u32, widget: u32) -> i32 {
    with_doc(handle, |d, _, _| {
        d.set_field_button(id, (widget != 0).then_some(widget))
            .map(|_| 0)
    })
}

/// The `count` fonts listed in the input (u32 ids) for what the form's own
/// fonts do not have.
#[cfg(feature = "full")]
#[unsafe(no_mangle)]
pub extern "C" fn set_form_fonts(handle: u32, count: usize) -> i32 {
    with_doc(handle, |d, input, _| {
        d.set_form_fonts(indexes(input, count).into_iter().map(FontId).collect());
        Ok(0)
    })
}

#[cfg(feature = "full")]
#[unsafe(no_mangle)]
pub extern "C" fn draw_fields(handle: u32) -> i32 {
    with_doc(handle, |d, _, out| {
        let f = d.draw_fields();
        Ok(filled_json(out, &f))
    })
}

#[cfg(feature = "full")]
#[unsafe(no_mangle)]
pub extern "C" fn flatten_form(handle: u32) -> i32 {
    with_doc(handle, |d, _, _| d.flatten_form().map(|n| n as i32))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handles_and_errors() {
        let h = create_document() as u32;
        assert!(h >= 1);
        assert_eq!(insert_page(h, 0, 100.0, 200.0), 0);
        assert_eq!(page_count(h), 1);
        assert_eq!(set_rotation(h, 5, 90), -5);
        assert!(describe(h) > 0);
        let json = STATE.with_borrow(|s| String::from_utf8(s.output.clone()).unwrap());
        assert!(
            json.starts_with("{\"pages\":[[0,0,100,200,0,0,100,200,0]]"),
            "{json}"
        );
        let n = save(h, 3, 0, 0, -4);
        assert!(n > 0);
        // Not a PDF.
        let p = input(3);
        assert!(!p.is_null());
        assert_eq!(open_document(3, 0), -1);
        close_document(h);
        assert_eq!(page_count(h), -6);
    }
}
