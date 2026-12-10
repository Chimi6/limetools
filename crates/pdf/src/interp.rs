//! The content interpreter: runs one content stream's operators through
//! the graphics and text state (ISO 32000-1 §8 and §9: `q Q cm`, the text
//! matrices, `Tc Tw Tz TL Ts Tr Tf`, `Td TD Tm T*`, `Tj TJ ' "`, paths,
//! clipping, XObjects, inline images, shadings, marked content) and
//! reports what each operator puts where on the page. Form XObjects are
//! reported, not entered, so callers (text extraction, redaction, the
//! compressor's image survey) recurse as they need.

use std::collections::HashMap;
use std::rc::Rc;

use crate::content::Op;
use crate::cos::{Dictionary, Object};
use crate::doc::Document;
use crate::fonts::TextFont;
use crate::geom::{IDENTITY, Matrix, Quad, Rect, apply, multiply, quad_of, scale_of};

/// One shown glyph.
#[derive(Debug, Clone)]
pub struct Glyph {
    /// The element of the operator's string array (0 for `Tj`, `'`, `"`).
    pub element: usize,
    /// The bytes of that string the code takes.
    pub bytes: std::ops::Range<usize>,
    pub text: String,
    /// The glyph's box on the page: baseline start, baseline end, top
    /// end, top start (descent to ascent, across its advance).
    pub quad: Quad,
    /// The `TJ` adjustment (thousandths of text space) that moves the
    /// pen as far as this glyph does: what replaces it when removed.
    /// Not finite when the font size is zero.
    pub shift: f64,
    /// The font size on the page (points), for spacing heuristics.
    pub size: f64,
}

#[derive(Debug, Clone)]
pub enum Event {
    /// A text-showing operator. `exact` is false when the font's codes or
    /// widths were guessed; `font` false when no font was set or found.
    Text {
        op: usize,
        glyphs: Vec<Glyph>,
        exact: bool,
        font: bool,
        /// Marked-content operators (`BDC`) open around it.
        marks: Vec<usize>,
        /// Invisible (render mode 3) or clip-only (7) text.
        invisible: bool,
    },
    /// A path-painting operator, its path built from operator `start` on.
    Paint {
        op: usize,
        start: usize,
        bounds: Rect,
        /// A clipping operator (`W`, `W*`) is in the path.
        clip: bool,
        /// Painted with a pattern (fill or stroke).
        pattern: Option<Vec<u8>>,
        /// It paints nothing (`n`).
        none: bool,
    },
    /// An image: `Do` of an image XObject, or an inline image. `matrix`
    /// maps its unit square onto the page.
    Image {
        op: usize,
        name: Option<Vec<u8>>,
        number: Option<u32>,
        matrix: Matrix,
    },
    /// A form XObject; `matrix` maps form space onto the page.
    Form {
        op: usize,
        name: Vec<u8>,
        number: u32,
        matrix: Matrix,
    },
    /// `sh`: a shading painted over the clip.
    Shade { op: usize },
}

#[derive(Clone)]
struct State {
    ctm: Matrix,
    font: Option<Rc<TextFont>>,
    font_set: bool,
    size: f64,
    char_spacing: f64,
    word_spacing: f64,
    scale: f64,
    leading: f64,
    rise: f64,
    render: i64,
    line_width: f64,
    fill_pattern: Option<Vec<u8>>,
    stroke_pattern: Option<Vec<u8>>,
}

/// Fonts already loaded, by object number (or by resource name for a
/// font written into its resource dictionary).
#[derive(Default)]
pub struct Fonts {
    by_number: HashMap<u32, Rc<TextFont>>,
}

/// Runs `ops` with `resources` from `ctm`.
pub fn run(
    doc: &mut Document,
    fonts: &mut Fonts,
    ops: &[Op],
    resources: &Dictionary,
    ctm: Matrix,
) -> Vec<Event> {
    let mut events = Vec::new();
    let mut state = State {
        ctm,
        font: None,
        font_set: false,
        size: 0.0,
        char_spacing: 0.0,
        word_spacing: 0.0,
        scale: 1.0,
        leading: 0.0,
        rise: 0.0,
        render: 0,
        line_width: 1.0,
        fill_pattern: None,
        stroke_pattern: None,
    };
    let mut stack: Vec<State> = Vec::new();
    let mut tm = IDENTITY;
    let mut tlm = IDENTITY;
    let mut path_start: Option<usize> = None;
    let mut path_bounds = Rect::empty();
    let mut clip = false;
    let mut marks: Vec<Option<usize>> = Vec::new();
    let mut font_cache: HashMap<Vec<u8>, Option<Rc<TextFont>>> = HashMap::new();
    let mut xobjects: HashMap<Vec<u8>, Option<(u32, bool)>> = HashMap::new();
    let category = |doc: &mut Document, key: &[u8]| -> Dictionary {
        match resources.get(key).map(|o| doc.resolve(o)) {
            Some(Object::Dictionary(d)) => d,
            _ => Dictionary::default(),
        }
    };
    let font_resources = category(doc, b"Font");
    let xobject_resources = category(doc, b"XObject");
    let pattern_resources = category(doc, b"Pattern");

    for (index, op) in ops.iter().enumerate() {
        let o = op.operator.as_slice();
        match o {
            b"q" => {
                if stack.len() < 256 {
                    stack.push(state.clone());
                }
            }
            b"Q" => {
                if let Some(s) = stack.pop() {
                    state = s;
                }
            }
            b"cm" => {
                if let Some(m) = op.numbers::<6>() {
                    state.ctm = multiply(&m, &state.ctm);
                }
            }
            b"w" => {
                if let Some([w]) = op.numbers::<1>() {
                    state.line_width = w.abs();
                }
            }
            b"gs" => {
                // A graphics state can set the font and the line width.
                if let Some(name) = op.name() {
                    let states = category(doc, b"ExtGState");
                    if let Some(Object::Dictionary(gs)) = states.get(name).map(|o| doc.resolve(o)) {
                        if let Some(w) = gs.get(b"LW").and_then(Object::as_number) {
                            state.line_width = w.abs();
                        }
                        if let Some(Object::Array(f)) = gs.get(b"Font").map(|o| doc.resolve(o))
                            && f.len() == 2
                        {
                            if let Some(n) = match &f[0] {
                                Object::Reference(n, _) => Some(*n),
                                _ => None,
                            } {
                                state.font = Some(font_by_number(doc, fonts, n));
                                state.font_set = true;
                            }
                            state.size = f[1].as_number().unwrap_or(state.size);
                        }
                    }
                }
            }
            b"cs" | b"CS" => {}
            b"scn" | b"SCN" => {
                let name = op.operands.last().and_then(Object::as_name).map(<[u8]>::to_vec);
                // Only a tiling pattern can hold text or images.
                let name = name.filter(|n| {
                    matches!(pattern_resources.get(n).map(|o| doc.resolve(o)),
                        Some(Object::Dictionary(d)) if d.get(b"PatternType").and_then(Object::as_integer) == Some(1))
                });
                if o == b"scn" {
                    state.fill_pattern = name;
                } else {
                    state.stroke_pattern = name;
                }
            }
            b"g" | b"rg" | b"k" | b"sc" => state.fill_pattern = None,
            b"G" | b"RG" | b"K" | b"SC" => state.stroke_pattern = None,
            // Text objects and state.
            b"BT" => {
                tm = IDENTITY;
                tlm = IDENTITY;
            }
            b"ET" => {}
            b"Tf" => {
                state.size = op.number(op.operands.len().saturating_sub(1));
                state.font_set = true;
                state.font = match op.operands.iter().rev().find_map(Object::as_name) {
                    Some(name) => font_cache
                        .entry(name.to_vec())
                        .or_insert_with(|| match font_resources.get(name) {
                            Some(Object::Reference(n, _)) => Some(font_by_number(doc, fonts, *n)),
                            Some(Object::Dictionary(d)) => Some(Rc::new(doc.text_font(d))),
                            _ => None,
                        })
                        .clone(),
                    None => None,
                };
            }
            b"Tc" => state.char_spacing = op.number(0),
            b"Tw" => state.word_spacing = op.number(0),
            b"Tz" => state.scale = op.number(0) / 100.0,
            b"TL" => state.leading = op.number(0),
            b"Ts" => state.rise = op.number(0),
            b"Tr" => state.render = op.number(0) as i64,
            b"Td" | b"TD" => {
                if let Some([x, y]) = op.numbers::<2>() {
                    if o == b"TD" {
                        state.leading = -y;
                    }
                    tlm = multiply(&[1.0, 0.0, 0.0, 1.0, x, y], &tlm);
                    tm = tlm;
                }
            }
            b"Tm" => {
                if let Some(m) = op.numbers::<6>() {
                    tlm = m;
                    tm = m;
                }
            }
            b"T*" => {
                tlm = multiply(&[1.0, 0.0, 0.0, 1.0, 0.0, -state.leading], &tlm);
                tm = tlm;
            }
            b"Tj" | b"TJ" | b"'" | b"\"" => {
                if o == b"'" || o == b"\"" {
                    if o == b"\"" && op.operands.len() >= 3 {
                        let n = op.operands.len();
                        state.word_spacing = op.operands[n - 3].as_number().unwrap_or(0.0);
                        state.char_spacing = op.operands[n - 2].as_number().unwrap_or(0.0);
                    }
                    tlm = multiply(&[1.0, 0.0, 0.0, 1.0, 0.0, -state.leading], &tlm);
                    tm = tlm;
                }
                let parts: Vec<Object> = match (o, op.operands.last()) {
                    (b"TJ", Some(Object::Array(items))) => items.clone(),
                    (_, Some(s @ Object::String(_))) => vec![s.clone()],
                    _ => Vec::new(),
                };
                let open_marks: Vec<usize> = marks.iter().flatten().copied().collect();
                let invisible = state.render == 3 || state.render == 7;
                let Some(font) = state.font.clone() else {
                    events.push(Event::Text {
                        op: index,
                        glyphs: Vec::new(),
                        exact: false,
                        font: false,
                        marks: open_marks,
                        invisible,
                    });
                    continue;
                };
                let glyphs = show(&font, &state, &mut tm, &parts);
                events.push(Event::Text {
                    op: index,
                    glyphs,
                    exact: font.exact,
                    font: true,
                    marks: open_marks,
                    invisible,
                });
            }
            // Paths.
            b"m" | b"l" | b"c" | b"v" | b"y" | b"re" | b"h" => {
                if path_start.is_none() {
                    path_start = Some(index);
                    path_bounds = Rect::empty();
                }
                let n = &op.operands;
                let mut point = |x: f64, y: f64| path_bounds.add(apply(&state.ctm, x, y));
                match o {
                    b"re" => {
                        if let Some([x, y, w, h]) = op.numbers::<4>() {
                            point(x, y);
                            point(x + w, y + h);
                            point(x + w, y);
                            point(x, y + h);
                        }
                    }
                    _ => {
                        for pair in n.chunks_exact(2) {
                            if let (Some(x), Some(y)) = (pair[0].as_number(), pair[1].as_number()) {
                                point(x, y);
                            }
                        }
                    }
                }
            }
            b"W" | b"W*" => clip = true,
            b"S" | b"s" | b"f" | b"F" | b"f*" | b"B" | b"B*" | b"b" | b"b*" | b"n" => {
                let stroke = matches!(o, b"S" | b"s" | b"B" | b"B*" | b"b" | b"b*");
                let fill = !matches!(o, b"S" | b"s" | b"n");
                let mut bounds = path_bounds;
                if stroke && !bounds.is_empty() || stroke {
                    bounds = bounds.grow(state.line_width.max(1.0) * scale_of(&state.ctm));
                }
                let pattern = match (fill, stroke) {
                    _ if fill && state.fill_pattern.is_some() => state.fill_pattern.clone(),
                    _ if stroke => state.stroke_pattern.clone(),
                    _ => None,
                };
                events.push(Event::Paint {
                    op: index,
                    start: path_start.unwrap_or(index),
                    bounds,
                    clip,
                    pattern,
                    none: o == b"n",
                });
                path_start = None;
                path_bounds = Rect::empty();
                clip = false;
            }
            b"Do" => {
                let Some(name) = op.name() else { continue };
                let found = xobjects
                    .entry(name.to_vec())
                    .or_insert_with(|| match xobject_resources.get(name) {
                        Some(Object::Reference(n, _)) => {
                            let n = *n;
                            let subtype = doc
                                .dict(n)
                                .and_then(|d| d.get(b"Subtype"))
                                .and_then(Object::as_name)
                                .map(<[u8]>::to_vec);
                            match subtype.as_deref() {
                                Some(b"Image") => Some((n, true)),
                                Some(b"Form") => Some((n, false)),
                                _ => None,
                            }
                        }
                        _ => None,
                    })
                    .clone();
                match found {
                    Some((n, true)) => events.push(Event::Image {
                        op: index,
                        name: Some(name.to_vec()),
                        number: Some(n),
                        matrix: state.ctm,
                    }),
                    Some((n, false)) => {
                        let form_matrix = match doc.dict(n).and_then(|d| d.get(b"Matrix")).cloned() {
                            Some(Object::Array(m)) if m.len() == 6 => {
                                let v: Vec<f64> = m.iter().map(|x| x.as_number().unwrap_or(0.0)).collect();
                                [v[0], v[1], v[2], v[3], v[4], v[5]]
                            }
                            _ => IDENTITY,
                        };
                        events.push(Event::Form {
                            op: index,
                            name: name.to_vec(),
                            number: n,
                            matrix: multiply(&form_matrix, &state.ctm),
                        });
                    }
                    None => {}
                }
            }
            b"BI" => events.push(Event::Image {
                op: index,
                name: None,
                number: None,
                matrix: state.ctm,
            }),
            b"sh" => events.push(Event::Shade { op: index }),
            b"BDC" | b"BMC" => {
                if marks.len() < 256 {
                    marks.push((o == b"BDC").then_some(index));
                }
            }
            b"EMC" => {
                marks.pop();
            }
            _ => {}
        }
    }
    events
}

fn font_by_number(doc: &mut Document, fonts: &mut Fonts, n: u32) -> Rc<TextFont> {
    if let Some(f) = fonts.by_number.get(&n) {
        return Rc::clone(f);
    }
    let dict = doc.dict(n).cloned().unwrap_or_default();
    let font = Rc::new(doc.text_font(&dict));
    fonts.by_number.insert(n, Rc::clone(&font));
    font
}

/// Shows strings (and `TJ` adjustments), advancing `tm`.
fn show(font: &TextFont, state: &State, tm: &mut Matrix, parts: &[Object]) -> Vec<Glyph> {
    let size = state.size;
    let h = state.scale;
    let mut glyphs = Vec::new();
    let mut text = String::new();
    for (element, part) in parts.iter().enumerate() {
        match part {
            Object::String(bytes) => {
                for code in font.codes(bytes) {
                    let word = if code.bytes.len() == 1 && code.code == 32 {
                        state.word_spacing
                    } else {
                        0.0
                    };
                    // Text space to the page for this glyph.
                    let trm = multiply(
                        &[size * h, 0.0, 0.0, size, 0.0, state.rise],
                        &multiply(tm, &state.ctm),
                    );
                    text.clear();
                    font.text(code.code, &mut text);
                    let w0 = font.advance(code.code);
                    let (quad, advance, shift) = if font.vertical {
                        let (w1, vx, vy) = font.vertical_metrics(code.code);
                        let quad = quad_of(&trm, -vx, -vy + font.descent, -vx + w0, -vy + font.ascent);
                        let ty = w1 * size + state.char_spacing + word;
                        let shift = -(w1 * 1000.0 + (state.char_spacing + word) * 1000.0 / size);
                        (quad, [0.0, ty], shift)
                    } else {
                        let quad = quad_of(&trm, 0.0, font.descent, w0, font.ascent);
                        let tx = (w0 * size + state.char_spacing + word) * h;
                        let shift = -(w0 * 1000.0 + (state.char_spacing + word) * 1000.0 / size);
                        (quad, [tx, 0.0], shift)
                    };
                    glyphs.push(Glyph {
                        element,
                        bytes: code.bytes,
                        text: text.clone(),
                        quad,
                        shift,
                        size: (size * scale_of(&multiply(tm, &state.ctm))).abs(),
                    });
                    *tm = multiply(&[1.0, 0.0, 0.0, 1.0, advance[0], advance[1]], tm);
                }
            }
            other => {
                let n = other.as_number().unwrap_or(0.0);
                let d = -n / 1000.0 * size;
                let advance = if font.vertical { [0.0, d] } else { [d * h, 0.0] };
                *tm = multiply(&[1.0, 0.0, 0.0, 1.0, advance[0], advance[1]], tm);
            }
        }
    }
    glyphs
}

/// A page's or form's resources, resolved.
pub fn resources_of(doc: &mut Document, owner: &Dictionary) -> Dictionary {
    match owner.get(b"Resources").map(|o| doc.resolve(o)) {
        Some(Object::Dictionary(d)) => d,
        _ => Dictionary::default(),
    }
}

/// A page's content: its streams, decoded and joined.
pub fn page_content(doc: &mut Document, page: u32) -> Option<Vec<u8>> {
    let contents = doc.dict(page)?.get(b"Contents").cloned()?;
    let parts = match &contents {
        Object::Reference(n, _) => match doc.get(*n) {
            Some(Object::Array(items)) => items.clone(),
            _ => vec![contents.clone()],
        },
        Object::Array(items) => items.clone(),
        _ => Vec::new(),
    };
    let mut out = Vec::new();
    for part in parts {
        if let Object::Reference(n, _) = part {
            let data = doc.stream(n)?.decoded().ok()?;
            out.extend_from_slice(&data);
            out.push(b'\n');
        }
    }
    Some(out)
}

/// The page's transform from default user space to the page as shown
/// (crop box origin at the top left, y down, rotation applied), in
/// points, and the shown width and height.
pub fn view_matrix(crop: [f64; 4], rotation: i32) -> (Matrix, f64, f64) {
    let (x0, y0, x1, y1) = (crop[0], crop[1], crop[2], crop[3]);
    let (w, h) = (x1 - x0, y1 - y0);
    match rotation {
        90 => ([0.0, 1.0, 1.0, 0.0, -y0, -x0], h, w),
        180 => ([-1.0, 0.0, 0.0, 1.0, x1, -y0], w, h),
        270 => ([0.0, -1.0, -1.0, 0.0, y1, x1], h, w),
        _ => ([1.0, 0.0, 0.0, -1.0, -x0, y1], w, h),
    }
}
