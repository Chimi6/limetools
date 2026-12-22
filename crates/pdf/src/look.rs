//! What a form field looks like: the appearance streams (§12.7.3.3) of
//! text fields, dropdowns, lists, and of check boxes and radio buttons
//! that came without one.
//!
//! The field's own words are followed: its default appearance (font, size,
//! colour; size 0 fits the text to the box), alignment, comb cells,
//! background, border and style, and the turn of its text. The text is set
//! in the form's font where that font has every character (checked in the
//! font itself: an embedded subset has only some), else in the standard
//! font nearest to it, else in the fonts the caller gave
//! (`set_form_fonts`), else character by character from any of them. What
//! none has is left out and reported. Right-to-left and Indic scripts need
//! shaping this module does not do, and count as such.

use std::rc::Rc;
use std::sync::Arc;

use sublime::io::font::Font;
use sublime::io::pdf::lexer::{Lexer, Token};

use crate::cos::write::{write_name, write_real};
use crate::cos::{Dictionary, Object, dict, dict_set, name};
use crate::doc::{Document, Stream};
use crate::font::{FontId, StandardFont};
use crate::fonts::{TextFont, glyph_text};
use crate::forms::{COMB, Filled, FontCodes, MULTILINE, PASSWORD};

/// A default appearance, read.
#[derive(Debug, Clone, Default)]
pub(crate) struct DefaultAppearance {
    font: Vec<u8>,
    pub size: f64,
    /// The operators that set its colour.
    color: Vec<u8>,
}

/// One font text may be set in.
struct Face {
    /// Its name in the appearance's resources.
    key: Vec<u8>,
    object: Object,
    kind: FaceKind,
    ascent: f64,
    descent: f64,
}

enum FaceKind {
    /// One of the form's own fonts: the bytes and width of each character.
    Form(Rc<FontCodes>),
    Ours(FontId),
}

/// A piece of text in one face, or a character no face has.
#[derive(Clone, Copy)]
struct Placed {
    char: char,
    face: usize,
    /// Thousandths of an em.
    width: f64,
}

struct Style {
    width: f64,
    kind: u8,
    dash: Vec<f64>,
}

/// The box a value is set in, after its text is turned upright.
struct Frame {
    w: f64,
    h: f64,
    matrix: [f64; 6],
}

struct Out(Vec<u8>);

impl Out {
    fn n(&mut self, v: f64) -> &mut Out {
        write_real(&mut self.0, v);
        self.0.push(b' ');
        self
    }
    fn ns(&mut self, values: &[f64]) -> &mut Out {
        for &v in values {
            self.n(v);
        }
        self
    }
    fn op(&mut self, op: &str) -> &mut Out {
        self.0.extend_from_slice(op.as_bytes());
        self.0.push(b'\n');
        self
    }
}

/// Scripts whose letters join, reorder or run right to left.
fn needs_shaping(c: char) -> bool {
    matches!(c as u32,
        0x0590..=0x08FF | 0x0900..=0x0DFF | 0x0F00..=0x109F | 0x1780..=0x17FF
        | 0x1A00..=0x1AAF | 0xA840..=0xABFF | 0xFB1D..=0xFDFF | 0xFE70..=0xFEFE
        | 0x10800..=0x10FFF | 0x11000..=0x11FFF | 0x1E800..=0x1EFFF)
}

/// Characters that a line may break before or after.
fn is_ideograph(c: char) -> bool {
    matches!(c as u32, 0x2E80..=0x9FFF | 0xAC00..=0xD7AF | 0xF900..=0xFAFF | 0xFF00..=0xFFEF | 0x20000..=0x3FFFF)
}

fn color_ops(out: &mut Out, color: &[f64], stroke: bool) {
    let op = match (color.len(), stroke) {
        (1, false) => "g",
        (1, true) => "G",
        (3, false) => "rg",
        (3, true) => "RG",
        (4, false) => "k",
        (4, true) => "K",
        _ => return,
    };
    out.ns(color).op(op);
}

/// A closed circle.
fn circle(out: &mut Out, x: f64, y: f64, r: f64) {
    let k = r * 0.552_284_75;
    out.ns(&[x + r, y]).op("m");
    out.ns(&[x + r, y + k, x + k, y + r, x, y + r]).op("c");
    out.ns(&[x - k, y + r, x - r, y + k, x - r, y]).op("c");
    out.ns(&[x - r, y - k, x - k, y - r, x, y - r]).op("c");
    out.ns(&[x + k, y - r, x + r, y - k, x + r, y]).op("c");
    out.op("h");
}

impl Document {
    /// The default appearance that holds for a widget.
    pub(crate) fn default_appearance(&mut self, chain: &[u32]) -> DefaultAppearance {
        let mut out = DefaultAppearance::default();
        let da = match self.inherited(chain, b"DA") {
            Some(Object::String(s)) => Some(s),
            _ => self
                .acro_form(false)
                .and_then(|f| self.inherited(&[f], b"DA"))
                .and_then(|v| match v {
                    Object::String(s) => Some(s),
                    _ => None,
                }),
        };
        let Some(da) = da else { return out };
        let mut lexer = Lexer::new(&da);
        let mut operands: Vec<Object> = Vec::new();
        while let Some(token) = lexer.next_token() {
            match token {
                Token::Operand(o) => {
                    if operands.len() < 64 {
                        operands.push(o);
                    }
                }
                Token::Operator(op) => {
                    if op == b"Tf"
                        && let [.., Object::Name(font), size] = operands.as_slice()
                    {
                        out.font = font.clone();
                        out.size = size.as_number().unwrap_or(0.0).abs();
                        if !out.size.is_finite() || out.size > 1000.0 {
                            out.size = 0.0;
                        }
                    }
                    let parts = match op {
                        b"g" => 1,
                        b"rg" => 3,
                        b"k" => 4,
                        _ => 0,
                    };
                    let values: Vec<f64> = operands.iter().filter_map(Object::as_number).collect();
                    if parts > 0 && values.len() == parts {
                        let mut ops = Out(Vec::new());
                        color_ops(&mut ops, &values, false);
                        out.color = ops.0;
                    }
                    operands.clear();
                }
            }
        }
        out
    }

    pub(crate) fn alignment(&mut self, chain: &[u32]) -> u8 {
        let q = match self.inherited(chain, b"Q") {
            Some(v) => v.as_integer(),
            None => self
                .acro_form(false)
                .and_then(|f| self.inherited(&[f], b"Q"))
                .and_then(|v| v.as_integer()),
        };
        q.filter(|q| (0..=2).contains(q)).unwrap_or(0) as u8
    }

    /// The font object a default appearance names: the form's, or the
    /// widget's old appearance's; one of the usual names stands for its
    /// standard font when neither has it (and is added to the form).
    fn named_font(&mut self, widget: u32, font: &[u8]) -> Option<Object> {
        if font.is_empty() {
            return None;
        }
        if let Some(found) = self.form_font(font)
            && matches!(self.resolve(&found), Object::Dictionary(_))
        {
            return Some(found);
        }
        let ap = self.widget_entry(widget, b"AP");
        if let Some(Object::Dictionary(look)) = ap.and_then(|ap| Some(self.resolve(ap.get(b"N")?)))
            && let Some(Object::Dictionary(r)) = look.get(b"Resources").map(|r| self.resolve(r))
            && let Some(Object::Dictionary(f)) = r.get(b"Font").map(|f| self.resolve(f))
            && let Some(found) = f.get(font)
        {
            return Some(found.clone());
        }
        let standard = match font {
            b"Helv" | b"Helvetica" | b"Arial" | b"ArialMT" => StandardFont::Helvetica,
            b"HeBo" | b"HelveticaBold" | b"Arial,Bold" => StandardFont::HelveticaBold,
            b"HeOb" => StandardFont::HelveticaOblique,
            b"HeBO" => StandardFont::HelveticaBoldOblique,
            b"TiRo" | b"TimesNewRoman" | b"Times" => StandardFont::TimesRoman,
            b"TiBo" => StandardFont::TimesBold,
            b"TiIt" => StandardFont::TimesItalic,
            b"TiBI" => StandardFont::TimesBoldItalic,
            b"Cour" | b"CourierNew" | b"Courier" => StandardFont::Courier,
            b"CoBo" => StandardFont::CourierBold,
            b"CoOb" => StandardFont::CourierOblique,
            b"CoBO" => StandardFont::CourierBoldOblique,
            b"ZaDb" => StandardFont::ZapfDingbats,
            b"Symb" => StandardFont::Symbol,
            _ => return None,
        };
        let id = self.standard_font(standard);
        let object = Object::Reference(self.font_number(id).ok()?, 0);
        self.add_form_font(font, object.clone());
        Some(object)
    }

    /// The fonts to set a widget's text in, best first.
    fn faces(&mut self, widget: u32, font: &[u8]) -> Vec<Face> {
        let mut out = Vec::new();
        let mut near = StandardFont::Helvetica;
        if let Some(object) = self.named_font(widget, font)
            && let Object::Dictionary(d) = self.resolve(&object)
        {
            let key = match &object {
                Object::Reference(n, _) => Some(*n),
                _ => None,
            };
            near = self.nearest_standard(&d);
            let codes = match self.forms.codes.iter().find(|c| Some(c.0) == key) {
                Some(known) => Rc::clone(&known.1),
                None => {
                    let read = Rc::new(self.font_codes(&d));
                    if let Some(k) = key {
                        self.forms.codes.push((k, Rc::clone(&read)));
                    }
                    read
                }
            };
            if !codes.chars.is_empty() {
                out.push(Face {
                    key: font.to_vec(),
                    object,
                    kind: FaceKind::Form(Rc::clone(&codes)),
                    ascent: codes.ascent,
                    descent: codes.descent,
                });
            }
        }
        let near = self.standard_font(near);
        let mut ours = vec![near];
        ours.extend(self.forms.fonts.iter().copied());
        for (k, id) in ours.into_iter().enumerate() {
            let Ok(number) = self.font_number(id) else {
                continue;
            };
            let ascent = self.font_height(id, 1.0, false).unwrap_or(0.75);
            let full = self.font_height(id, 1.0, true).unwrap_or(0.95);
            let mut key = format!("LtF{k}").into_bytes();
            while key == font {
                key.push(b'x');
            }
            out.push(Face {
                key,
                object: Object::Reference(number, 0),
                kind: FaceKind::Ours(id),
                ascent: ascent.clamp(0.6, 1.0),
                descent: (ascent - full).clamp(-0.35, -0.1),
            });
        }
        out
    }

    /// The standard font closest in kind to a font.
    fn nearest_standard(&mut self, font: &Dictionary) -> StandardFont {
        let base = font
            .get(b"BaseFont")
            .and_then(Object::as_name)
            .map(|n| String::from_utf8_lossy(n).to_ascii_lowercase())
            .unwrap_or_default();
        let mut holder = font.clone();
        if let Some(Object::Array(kids)) = font.get(b"DescendantFonts").map(|k| self.resolve(k))
            && let Some(Object::Dictionary(kid)) = kids.first().map(|k| self.resolve(k))
        {
            holder = kid;
        }
        let flags = match holder.get(b"FontDescriptor").map(|d| self.resolve(d)) {
            Some(Object::Dictionary(d)) => {
                d.get(b"Flags").and_then(Object::as_integer).unwrap_or(0)
            }
            _ => 0,
        };
        let has = |words: &[&str]| words.iter().any(|w| base.contains(w));
        let bold = has(&["bold", "black", "heavy", "demi"]) || flags & (1 << 18) != 0;
        let italic = has(&["italic", "oblique"]) || flags & (1 << 6) != 0;
        let mono = has(&["cour", "mono", "consol", "typewriter"]) || flags & 1 != 0;
        let sans = has(&["helv", "arial", "sans", "verdana", "calibri", "tahoma"]);
        let serif = !sans
            && (has(&[
                "times", "serif", "roman", "georgia", "garamond", "minion", "cambria",
            ]) || flags & 2 != 0);
        let family = if mono {
            8
        } else if serif {
            4
        } else {
            0
        };
        StandardFont::ALL[family + usize::from(bold) + 2 * usize::from(italic)]
    }

    /// Every character a form's font can surely draw, with its bytes and
    /// width, and the font's ascent and descent in ems.
    fn font_codes(&mut self, font: &Dictionary) -> FontCodes {
        let read: TextFont = self.text_font(font);
        let ascent = read.ascent.clamp(0.6, 1.1);
        let descent = read.descent.clamp(-0.4, -0.1);
        let mut chars: Vec<(char, Vec<u8>, f64)> = Vec::new();
        let done = |mut chars: Vec<(char, Vec<u8>, f64)>| {
            // The first code of a character stands.
            chars.sort_by_key(|e| e.0);
            chars.dedup_by_key(|e| e.0);
            FontCodes {
                chars,
                ascent,
                descent,
            }
        };
        if read.vertical || read.type3 {
            return done(chars);
        }
        let composite = font.get(b"Subtype").and_then(Object::as_name) == Some(b"Type0");
        let subset = font
            .get(b"BaseFont")
            .and_then(Object::as_name)
            .is_some_and(|b| {
                b.len() > 7 && b[6] == b'+' && b[..6].iter().all(u8::is_ascii_uppercase)
            });
        let descriptor = match font.get(b"FontDescriptor").map(|d| self.resolve(d)) {
            Some(Object::Dictionary(d)) => d,
            _ => Dictionary::default(),
        };
        if composite {
            // Only what its ToUnicode map says it has.
            for (c, code, length) in read.mapped() {
                let bytes = code.to_be_bytes()[4 - length..].to_vec();
                chars.push((c, bytes, read.advance(code) * 1000.0));
            }
            return done(chars);
        }
        // What an embedded program really has: its own character map, or
        // the names a Type 1 subset lists.
        let program = descriptor.get(b"FontFile2").cloned();
        let embedded = [&b"FontFile"[..], b"FontFile2", b"FontFile3"]
            .iter()
            .any(|k| descriptor.get(k).is_some());
        let parsed = self
            .stream_data(program.as_ref())
            .and_then(|data| Font::parse(Arc::new(data), 0).ok());
        let listed: Option<Vec<String>> = match descriptor.get(b"CharSet") {
            Some(Object::String(s)) if s.contains(&b'/') => Some(
                s.split(|&b| b == b'/')
                    .filter_map(|n| glyph_text(n.trim_ascii()))
                    .collect(),
            ),
            _ => None,
        };
        for code in 0x20..=0xFFu32 {
            let mut text = String::new();
            read.text(code, &mut text);
            let mut two = text.chars();
            let (Some(c), None) = (two.next(), two.next()) else {
                continue;
            };
            let width = read.advance(code) * 1000.0;
            let sure = if !read.defines(code as u8) {
                false
            } else if !embedded {
                true
            } else if let Some(f) = &parsed {
                f.glyph(c).is_some_and(|g| g != 0) && width > 0.0
            } else if let Some(names) = &listed {
                names.contains(&text) || c == ' ' && width > 0.0
            } else {
                !subset && width > 0.0
            };
            if sure && !c.is_control() {
                chars.push((c, vec![code as u8], width));
            }
        }
        done(chars)
    }

    fn face_width(&mut self, face: &Face, c: char) -> Option<f64> {
        match &face.kind {
            FaceKind::Form(codes) => codes.get(c).map(|(_, w)| w),
            FaceKind::Ours(id) => {
                if !self.font_has(*id, c) {
                    return None;
                }
                let mut buffer = [0u8; 4];
                self.text_width(*id, c.encode_utf8(&mut buffer), 1000.0)
                    .ok()
            }
        }
    }

    /// Gives each character a face: one for all of them when one has them
    /// all.
    fn set_text(&mut self, faces: &[Face], text: &str, missing: &mut String) -> Vec<Placed> {
        let mut chars: Vec<char> = Vec::new();
        for c in text.chars() {
            let c = match c {
                '\t' | '\u{A0}' | '\u{2007}' | '\u{202F}' => ' ',
                '\u{2010}' | '\u{2011}' => '-',
                c if c.is_control() && c != '\r' => continue,
                '\u{200B}'..='\u{200F}' | '\u{FEFF}' => continue,
                c => c,
            };
            if needs_shaping(c) {
                if !missing.contains(c) {
                    missing.push(c);
                }
                continue;
            }
            chars.push(c);
        }
        let mut one = None;
        'faces: for (k, face) in faces.iter().enumerate() {
            for &c in &chars {
                if c != '\r' && self.face_width(face, c).is_none() {
                    continue 'faces;
                }
            }
            one = Some(k);
            break;
        }
        let mut out = Vec::with_capacity(chars.len());
        for c in chars {
            if c == '\r' {
                out.push(Placed {
                    char: c,
                    face: 0,
                    width: 0.0,
                });
                continue;
            }
            let candidates = match one {
                Some(k) => k..k + 1,
                None => 0..faces.len(),
            };
            let mut found = None;
            for k in candidates {
                if let Some(width) = self.face_width(&faces[k], c) {
                    found = Some(Placed {
                        char: c,
                        face: k,
                        width,
                    });
                    break;
                }
            }
            match found {
                Some(p) => out.push(p),
                None => {
                    if !missing.contains(c) {
                        missing.push(c);
                    }
                }
            }
        }
        out
    }

    /// Text-showing operators for a run that starts at (x, y).
    fn show(&mut self, out: &mut Out, faces: &[Face], line: &[Placed], size: f64, x: f64, y: f64) {
        let mut at = x;
        let mut from = 0;
        while from < line.len() {
            let face = line[from].face;
            let to = line[from..]
                .iter()
                .position(|p| p.face != face)
                .map_or(line.len(), |n| from + n);
            write_name(&mut out.0, &faces[face].key);
            out.0.push(b' ');
            out.n(size).op("Tf");
            out.ns(&[1.0, 0.0, 0.0, 1.0, at, y]).op("Tm");
            let mut bytes = Vec::new();
            match &faces[face].kind {
                FaceKind::Form(codes) => {
                    for p in &line[from..to] {
                        if let Some((code, _)) = codes.get(p.char) {
                            bytes.extend_from_slice(code);
                        }
                    }
                }
                FaceKind::Ours(id) => {
                    let text: String = line[from..to].iter().map(|p| p.char).collect();
                    bytes = self.encode_for(*id, &text).unwrap_or_default();
                }
            }
            out.0.push(b'<');
            for b in bytes {
                out.0.extend_from_slice(format!("{b:02X}").as_bytes());
            }
            out.op("> Tj");
            at += width_of(&line[from..to]) * size / 1000.0;
            from = to;
        }
    }

    fn mk_color(&mut self, mk: &Dictionary, key: &[u8]) -> Vec<f64> {
        match mk.get(key).map(|v| self.resolve(v)) {
            Some(Object::Array(v)) => v
                .iter()
                .filter_map(|o| self.resolve(o).as_number())
                .collect(),
            _ => Vec::new(),
        }
    }

    fn frame(&mut self, widget: u32, mk: &Dictionary) -> Option<Frame> {
        let r = self.rect_of(widget)?;
        let (w, h) = (r.x1 - r.x0, r.y1 - r.y0);
        if !(w > 0.0 && h > 0.0) {
            return None;
        }
        let turn = mk
            .get(b"R")
            .map(|v| self.resolve(v).as_integer().unwrap_or(0))
            .unwrap_or(0);
        Some(match crate::doc::normalize_rotation(turn) {
            90 => Frame {
                w: h,
                h: w,
                matrix: [0.0, 1.0, -1.0, 0.0, w, 0.0],
            },
            180 => Frame {
                w,
                h,
                matrix: [-1.0, 0.0, 0.0, -1.0, w, h],
            },
            270 => Frame {
                w: h,
                h: w,
                matrix: [0.0, -1.0, 1.0, 0.0, 0.0, h],
            },
            _ => Frame {
                w,
                h,
                matrix: crate::geom::IDENTITY,
            },
        })
    }

    fn border_style(&mut self, widget: u32) -> Style {
        let mut out = Style {
            width: 1.0,
            kind: b'S',
            dash: vec![3.0],
        };
        if let Some(bs) = self.widget_entry(widget, b"BS") {
            if let Some(w) = bs.get(b"W").and_then(|w| self.resolve(w).as_number()) {
                out.width = w;
            }
            if let Some(Object::Name(s)) = bs.get(b"S") {
                out.kind = s.first().copied().unwrap_or(b'S');
            }
            if let Some(Object::Array(d)) = bs.get(b"D").map(|d| self.resolve(d)) {
                out.dash = d.iter().filter_map(Object::as_number).collect();
            }
        } else if let Some(border) = self.entry(widget, b"Border")
            && let Object::Array(border) = self.resolve(&border)
        {
            if let Some(w) = border.get(2).and_then(Object::as_number) {
                out.width = w;
            }
            if let Some(Object::Array(d)) = border.get(3) {
                out.kind = b'D';
                out.dash = d.iter().filter_map(Object::as_number).collect();
            }
        }
        out.width = out.width.clamp(0.0, 20.0);
        if out.dash.iter().sum::<f64>() <= 0.0 || out.dash.iter().any(|d| *d < 0.0) {
            out.dash = vec![3.0];
        }
        out
    }

    /// The background and border of a box.
    fn draw_box(
        &mut self,
        out: &mut Out,
        frame: &Frame,
        mk: &Dictionary,
        style: &Style,
        round: bool,
        cells: usize,
    ) {
        let (w, h, b) = (frame.w, frame.h, style.width);
        let fill = self.mk_color(mk, b"BG");
        let line = self.mk_color(mk, b"BC");
        if !fill.is_empty() {
            color_ops(out, &fill, false);
            if round {
                circle(out, w / 2.0, h / 2.0, (w.min(h) / 2.0 - b / 2.0).max(0.0));
            } else {
                out.ns(&[0.0, 0.0, w, h]).op("re");
            }
            out.op("f");
        }
        if b <= 0.0 {
            return;
        }
        if matches!(style.kind, b'B' | b'I') && !round && w > 4.0 * b && h > 4.0 * b {
            // A raised or sunken edge inside the border.
            let (top, bottom) = if style.kind == b'B' {
                let dark: Vec<f64> = if fill.len() == 1 || fill.len() == 3 {
                    fill.iter().map(|v| v * 0.75).collect()
                } else {
                    vec![0.75]
                };
                (vec![1.0], dark)
            } else {
                (vec![0.5], vec![0.75])
            };
            let (i, o) = (2.0 * b, b);
            color_ops(out, &top, false);
            out.ns(&[o, o]).op("m");
            for p in [
                [o, h - o],
                [w - o, h - o],
                [w - i, h - i],
                [i, h - i],
                [i, i],
            ] {
                out.ns(&p).op("l");
            }
            out.op("h").op("f");
            color_ops(out, &bottom, false);
            out.ns(&[w - o, h - o]).op("m");
            for p in [[w - o, o], [o, o], [i, i], [w - i, i], [w - i, h - i]] {
                out.ns(&p).op("l");
            }
            out.op("h").op("f");
        }
        if line.is_empty() {
            return;
        }
        color_ops(out, &line, true);
        out.n(b).op("w");
        if style.kind == b'D' {
            out.0.push(b'[');
            let dash = style.dash.clone();
            out.ns(&dash);
            out.op("] 0 d");
        }
        if round {
            circle(out, w / 2.0, h / 2.0, (w.min(h) - b).max(0.0) / 2.0);
        } else if style.kind == b'U' {
            out.ns(&[0.0, b / 2.0]).op("m").ns(&[w, b / 2.0]).op("l");
        } else {
            out.ns(&[b / 2.0, b / 2.0, (w - b).max(0.0), (h - b).max(0.0)])
                .op("re");
        }
        out.op("S");
        if cells > 1 && cells <= 1000 && style.kind != b'U' {
            for k in 1..cells {
                let x = w * k as f64 / cells as f64;
                out.ns(&[x, 0.0]).op("m").ns(&[x, h]).op("l");
            }
            out.op("S");
        }
    }

    /// Stores an appearance stream; its number.
    fn look_stream(&mut self, frame: &Frame, content: Vec<u8>, faces: &[Face]) -> u32 {
        let mut fonts = Dictionary::default();
        for f in faces {
            dict_set(&mut fonts, &f.key, f.object.clone());
        }
        let mut resources = Dictionary::default();
        if !fonts.0.is_empty() {
            dict_set(&mut resources, b"Font", Object::Dictionary(fonts));
        }
        let mut d = dict(vec![
            (b"Type", name(b"XObject")),
            (b"Subtype", name(b"Form")),
            (b"BBox", crate::doc::rect([0.0, 0.0, frame.w, frame.h])),
            (b"Resources", Object::Dictionary(resources)),
        ]);
        if frame.matrix != crate::geom::IDENTITY {
            let m = frame.matrix.iter().map(|&v| Object::Real(v)).collect();
            dict_set(&mut d, b"Matrix", Object::Array(m));
        }
        self.add_stream(Stream::owned(d, content))
    }

    /// Draws a text field's, dropdown's or list's value into a widget's
    /// appearance.
    pub(crate) fn draw_value(&mut self, widget: u32) -> Filled {
        let mut filled = Filled::default();
        let chain = self.field_chain(widget);
        let mk = self.widget_entry(widget, b"MK").unwrap_or_default();
        let Some(frame) = self.frame(widget, &mk) else {
            return filled;
        };
        let flags = self.field_flags(&chain);
        let choice = matches!(self.inherited(&chain, b"FT"), Some(Object::Name(n)) if n == b"Ch");
        let list = choice && flags & (1 << 17) == 0;
        let da = self.default_appearance(&chain);
        let align = self.alignment(&chain);
        let style = self.border_style(widget);
        let faces = self.faces(widget, &da.font);
        let edge = if matches!(style.kind, b'B' | b'I') {
            2.0 * style.width
        } else {
            style.width
        };
        let max = self
            .inherited(&chain, b"MaxLen")
            .and_then(|v| usize::try_from(v.as_integer()?).ok())
            .unwrap_or(0);
        let comb = !choice
            && flags & COMB != 0
            && flags & (MULTILINE | PASSWORD) == 0
            && (1..=1000).contains(&max);
        let mut out = Out(Vec::new());
        self.draw_box(
            &mut out,
            &frame,
            &mk,
            &style,
            false,
            if comb { max } else { 0 },
        );
        out.op("/Tx BMC").op("q");
        let (w, h) = (frame.w, frame.h);
        let inner = (w - 2.0 * edge, h - 2.0 * edge);
        if inner.0 > 0.0 && inner.1 > 0.0 {
            out.ns(&[edge, edge, inner.0, inner.1])
                .op("re")
                .op("W")
                .op("n");
            let color = if da.color.is_empty() {
                b"0 g\n".to_vec()
            } else {
                da.color.clone()
            };
            if list {
                self.draw_list(
                    &mut out,
                    widget,
                    &chain,
                    &frame,
                    &faces,
                    &da,
                    &color,
                    edge,
                    align,
                    &mut filled,
                );
            } else {
                let mut text = self.shown_text(&chain, choice);
                if flags & PASSWORD != 0 && !choice {
                    text = "*".repeat(text.chars().count());
                }
                let multiline = !choice && flags & MULTILINE != 0;
                if !multiline {
                    text = text.replace(['\r', '\n'], " ");
                }
                let text = text.replace("\r\n", "\r").replace('\n', "\r");
                let placed = self.set_text(&faces, &text, &mut filled.missing);
                if !placed.is_empty() {
                    out.op("BT");
                    out.0.extend_from_slice(&color);
                    let main = &faces[placed[0].face];
                    let (up, down) = (main.ascent, main.descent);
                    let pad = (2.0 * edge).max(1.0);
                    if comb {
                        self.draw_comb(
                            &mut out, &faces, &placed, &frame, da.size, max, align, edge, up, down,
                        );
                    } else if multiline {
                        filled.clipped |= self.draw_lines(
                            &mut out, &faces, &placed, &frame, da.size, align, edge, pad, up, down,
                        );
                    } else {
                        let wide = width_of(&placed);
                        let room = (w - 2.0 * pad).max(1.0);
                        let size = if da.size > 0.0 {
                            da.size
                        } else {
                            let tall = ((h - 2.0 * edge - 2.0) / 1.2).max(4.0);
                            tall.min(room * 1000.0 / wide.max(1.0)).max(4.0)
                        };
                        let length = wide * size / 1000.0;
                        filled.clipped |= length > w - 2.0 * edge + 0.5;
                        let x = match align {
                            _ if length > room => pad,
                            1 => (w - length) / 2.0,
                            2 => w - pad - length,
                            _ => pad,
                        };
                        let y = (h - (up - down) * size) / 2.0 - down * size;
                        self.show(&mut out, &faces, &placed, size, x, y);
                    }
                    out.op("ET");
                }
            }
        }
        out.op("Q").op("EMC");
        let used: Vec<Face> = faces
            .into_iter()
            .filter(|f| {
                let mut needle = Vec::new();
                write_name(&mut needle, &f.key);
                needle.push(b' ');
                out.0.windows(needle.len()).any(|w| w == needle)
            })
            .collect();
        let look = self.look_stream(&frame, out.0, &used);
        if let Some(d) = self.dict_mut(widget) {
            dict_set(
                d,
                b"AP",
                Object::Dictionary(dict(vec![(b"N", Object::Reference(look, 0))])),
            );
        }
        filled
    }

    /// The text a text field or dropdown shows.
    fn shown_text(&mut self, chain: &[u32], choice: bool) -> String {
        let value = self.text_value(chain, b"V");
        if choice {
            let options = self.field_options(chain);
            if let Some(i) = self.field_selection(chain, &options).first() {
                return options[*i].1.clone();
            }
        }
        value
    }

    /// One character to a cell.
    #[allow(clippy::too_many_arguments)]
    fn draw_comb(
        &mut self,
        out: &mut Out,
        faces: &[Face],
        placed: &[Placed],
        frame: &Frame,
        size: f64,
        cells: usize,
        align: u8,
        edge: f64,
        up: f64,
        down: f64,
    ) {
        let cell = frame.w / cells as f64;
        let widest = placed.iter().map(|p| p.width).fold(1.0, f64::max);
        let size = if size > 0.0 {
            size
        } else {
            ((frame.h - 2.0 * edge - 2.0) / 1.2)
                .min(cell * 1000.0 / widest)
                .max(4.0)
        };
        let y = (frame.h - (up - down) * size) / 2.0 - down * size;
        let spare = cells.saturating_sub(placed.len());
        let first = match align {
            1 => spare / 2,
            2 => spare,
            _ => 0,
        };
        for (k, p) in placed.iter().take(cells).enumerate() {
            let x = (first + k) as f64 * cell + (cell - p.width * size / 1000.0) / 2.0;
            self.show(out, faces, std::slice::from_ref(p), size, x, y);
        }
    }

    /// Several lines, wrapped at the box's width; whether some fall out of
    /// the box.
    #[allow(clippy::too_many_arguments)]
    fn draw_lines(
        &mut self,
        out: &mut Out,
        faces: &[Face],
        placed: &[Placed],
        frame: &Frame,
        size: f64,
        align: u8,
        edge: f64,
        pad: f64,
        up: f64,
        down: f64,
    ) -> bool {
        let room = (frame.w - 2.0 * pad).max(1.0);
        let tall = (frame.h - 2.0 * pad).max(1.0);
        let leading = (up - down).max(1.15);
        let height =
            |lines: usize, size: f64| ((lines.max(1) - 1) as f64 * leading + (up - down)) * size;
        let mut chosen = if size > 0.0 { size } else { 12.0 };
        let mut lines = wrap(placed, room * 1000.0 / chosen);
        if size <= 0.0 {
            while chosen > 4.0 && height(lines.len(), chosen) > tall {
                chosen -= 0.5;
                lines = wrap(placed, room * 1000.0 / chosen);
            }
        }
        let mut y = frame.h - pad - up * chosen;
        for line in &lines {
            let line = &placed[line.clone()];
            let length = width_of(line) * chosen / 1000.0;
            let x = match align {
                1 => (frame.w - length) / 2.0,
                2 => frame.w - pad - length,
                _ => pad,
            };
            if !line.is_empty() {
                self.show(out, faces, line, chosen, x, y);
            }
            y -= leading * chosen;
        }
        height(lines.len(), chosen) > frame.h - 2.0 * edge + 0.5
    }

    /// A list's options from its first visible one, the chosen ones on a
    /// coloured band.
    #[allow(clippy::too_many_arguments)]
    fn draw_list(
        &mut self,
        out: &mut Out,
        widget: u32,
        chain: &[u32],
        frame: &Frame,
        faces: &[Face],
        da: &DefaultAppearance,
        color: &[u8],
        edge: f64,
        align: u8,
        filled: &mut Filled,
    ) {
        let options = self.field_options(chain);
        let selected = self.field_selection(chain, &options);
        let Some(main) = faces.first() else { return };
        let (up, down) = (main.ascent, main.descent);
        let size = if da.size > 0.0 { da.size } else { 12.0 };
        let leading = (up - down).max(1.15) * size;
        let rows = (((frame.h - 2.0 * edge) / leading).floor() as usize).max(1);
        let mut top = self
            .inherited(chain, b"TI")
            .and_then(|v| usize::try_from(v.as_integer()?).ok())
            .unwrap_or(0)
            .min(options.len().saturating_sub(1));
        // A choice below or above the part that shows moves it into view.
        if let Some(&first) = selected.first()
            && !selected.iter().any(|&s| (top..top + rows).contains(&s))
        {
            top = if first < rows { 0 } else { first };
            let field = if self.dict(widget).is_some_and(|d| d.get(b"T").is_some()) {
                widget
            } else {
                chain.get(1).copied().unwrap_or(widget)
            };
            self.set_entry(field, b"TI", Object::Integer(top as i64));
        }
        let pad = (2.0 * edge).max(1.0);
        for (row, (_, shown)) in options.iter().skip(top).take(rows + 1).enumerate() {
            let bottom = frame.h - edge - (row + 1) as f64 * leading;
            if selected.contains(&(top + row)) {
                out.ns(&[0.6, 0.757, 0.855]).op("rg");
                out.ns(&[edge, bottom, frame.w - 2.0 * edge, leading])
                    .op("re")
                    .op("f");
            }
            let mut missing = String::new();
            let placed = self.set_text(faces, shown, &mut missing);
            if selected.contains(&(top + row)) {
                filled.add(Filled {
                    missing,
                    clipped: false,
                });
            }
            let length = width_of(&placed) * size / 1000.0;
            let x = match align {
                1 => (frame.w - length) / 2.0,
                2 => frame.w - pad - length,
                _ => pad,
            };
            out.op("BT");
            out.0.extend_from_slice(color);
            let y = bottom + (leading - (up - down) * size) / 2.0 - down * size;
            self.show(out, faces, &placed, size, x, y);
            out.op("ET");
        }
    }

    /// Draws a push button that came without a look: its caption, centred.
    pub(crate) fn draw_caption(&mut self, widget: u32) {
        let mk = self.widget_entry(widget, b"MK").unwrap_or_default();
        let Some(frame) = self.frame(widget, &mk) else {
            return;
        };
        let chain = self.field_chain(widget);
        let da = self.default_appearance(&chain);
        let style = self.border_style(widget);
        let faces = self.faces(widget, &da.font);
        let mut out = Out(Vec::new());
        self.draw_box(&mut out, &frame, &mk, &style, false, 0);
        let caption = match mk.get(b"CA").map(|v| self.resolve(v)) {
            Some(Object::String(s)) => crate::doc::decode_text(&s),
            _ => String::new(),
        };
        let placed = self.set_text(
            &faces,
            &caption.replace(['\r', '\n'], " "),
            &mut String::new(),
        );
        if let Some(first) = placed.first() {
            let face = &faces[first.face];
            let (up, down) = (face.ascent, face.descent);
            let wide = width_of(&placed).max(1.0);
            let size = if da.size > 0.0 {
                da.size
            } else {
                (frame.h / 2.0).min(frame.w * 850.0 / wide).clamp(4.0, 12.0)
            };
            out.op("BT");
            out.0.extend_from_slice(if da.color.is_empty() {
                b"0 g\n"
            } else {
                &da.color
            });
            let x = (frame.w - wide * size / 1000.0) / 2.0;
            let y = (frame.h - (up - down) * size) / 2.0 - down * size;
            self.show(&mut out, &faces, &placed, size, x, y);
            out.op("ET");
        }
        let look = self.look_stream(&frame, out.0, &faces);
        self.set_entry(
            widget,
            b"AP",
            Object::Dictionary(dict(vec![(b"N", Object::Reference(look, 0))])),
        );
    }

    /// Gives a check box or radio button the looks it lacks: its border
    /// and background, and its mark when on.
    pub(crate) fn draw_button(&mut self, widget: u32, place: usize) {
        let states = self
            .widget_entry(widget, b"AP")
            .and_then(|ap| match ap.get(b"N") {
                Some(Object::Reference(n, _)) if self.stream(*n).is_some() => None,
                Some(n) => match self.resolve(n) {
                    Object::Dictionary(d) => Some(d),
                    _ => None,
                },
                None => None,
            })
            .unwrap_or_default();
        if states.0.iter().any(|(k, _)| k != b"Off") {
            return;
        }
        let chain = self.field_chain(widget);
        let radio = self.field_flags(&chain) & (1 << 15) != 0;
        let mk = self.widget_entry(widget, b"MK").unwrap_or_default();
        let Some(frame) = self.frame(widget, &mk) else {
            return;
        };
        let state = self.on_state(widget).unwrap_or_else(|| {
            if radio || chain.len() > 1 {
                format!("{place}").into_bytes()
            } else {
                b"Yes".to_vec()
            }
        });
        let style = self.border_style(widget);
        let mark = match mk.get(b"CA").map(|v| self.resolve(v)) {
            Some(Object::String(s)) if s.len() == 1 && s[0] > b' ' => s[0],
            _ if radio => b'l',
            _ => b'4',
        };
        let round = radio && mark == b'l';
        let mut off = Out(Vec::new());
        self.draw_box(&mut off, &frame, &mk, &style, round, 0);
        let mut on = Out(off.0.clone());
        let da = self.default_appearance(&chain);
        let font = self.standard_font(StandardFont::ZapfDingbats);
        let glyph = StandardFont::ZapfDingbats
            .decode(mark)
            .map_or(800.0, |c| StandardFont::ZapfDingbats.width(c));
        let room = frame.w.min(frame.h) - 2.0 * style.width;
        let size = if da.size > 0.0 && da.size < room {
            da.size
        } else {
            (room * if round { 0.7 } else { 0.95 }).max(1.0)
        };
        on.op("q").op("BT");
        if da.color.is_empty() {
            on.op("0 g");
        } else {
            on.0.extend_from_slice(&da.color);
        }
        on.0.extend_from_slice(b"/ZaDb ");
        on.n(size).op("Tf");
        // The marks stand about 0.7 em high on the baseline.
        on.ns(&[
            1.0,
            0.0,
            0.0,
            1.0,
            (frame.w - glyph * size / 1000.0) / 2.0,
            frame.h / 2.0 - 0.345 * size,
        ])
        .op("Tm");
        on.0.extend_from_slice(format!("<{mark:02X}> Tj\nET\nQ\n").as_bytes());
        let object = match self.font_number(font) {
            Ok(n) => Object::Reference(n, 0),
            Err(_) => return,
        };
        let face = Face {
            key: b"ZaDb".to_vec(),
            object,
            kind: FaceKind::Ours(font),
            ascent: 0.0,
            descent: 0.0,
        };
        let on = self.look_stream(&frame, on.0, &[face]);
        let off = self.look_stream(&frame, off.0, &[]);
        let looks = dict(vec![
            (&state, Object::Reference(on, 0)),
            (b"Off", Object::Reference(off, 0)),
        ]);
        let value = self.inherited(&chain, b"V");
        if let Some(d) = self.dict_mut(widget) {
            dict_set(
                d,
                b"AP",
                Object::Dictionary(dict(vec![(b"N", Object::Dictionary(looks))])),
            );
            if d.get(b"AS").is_none() {
                let on = matches!(value, Some(Object::Name(v)) if v == state);
                dict_set(d, b"AS", name(if on { &state } else { b"Off" }));
            }
        }
    }
}

/// Thousandths of an em.
fn width_of(line: &[Placed]) -> f64 {
    line.iter().map(|p| p.width).sum()
}

/// Breaks text into lines no wider than `room` (thousandths of an em):
/// after spaces and hyphens, around ideographs, inside a word only when it
/// is longer than a line. Spaces at a break belong to no line.
fn wrap(text: &[Placed], room: f64) -> Vec<std::ops::Range<usize>> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut width = 0.0;
    // The last place to break: (end of the line, start of the next).
    let mut last: Option<(usize, usize)> = None;
    let mut i = 0;
    while i < text.len() {
        let p = &text[i];
        if p.char == '\r' {
            out.push(start..i);
            i += 1;
            start = i;
            width = 0.0;
            last = None;
            continue;
        }
        if p.char == ' ' {
            let end = match last {
                // A run of spaces breaks at its start.
                Some((end, next)) if next == i && i > start && text[i - 1].char == ' ' => end,
                _ => i,
            };
            last = Some((end, i + 1));
            width += p.width;
            i += 1;
            continue;
        }
        if i > start
            && (is_ideograph(p.char) || is_ideograph(text[i - 1].char) || text[i - 1].char == '-')
            && text[i - 1].char != ' '
            && !"、。，．！？）」』】".contains(p.char)
        {
            last = Some((i, i));
        }
        if width + p.width > room && i > start {
            let (end, next) = last.filter(|(_, next)| *next > start).unwrap_or((i, i));
            out.push(start..end);
            start = next;
            last = None;
            width = width_of(&text[start..i]);
            // The rest of a long word may still not fit: looked at again.
            if width + p.width > room && i > start {
                continue;
            }
        }
        width += p.width;
        i += 1;
    }
    out.push(start..text.len());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(text: &str, room: usize) -> Vec<String> {
        let placed: Vec<Placed> = text
            .chars()
            .map(|char| Placed {
                char,
                face: 0,
                width: 1.0,
            })
            .collect();
        wrap(&placed, room as f64)
            .into_iter()
            .map(|r| placed[r].iter().map(|p| p.char).collect())
            .collect()
    }

    #[test]
    fn wrapping() {
        assert_eq!(lines("one two three", 7), ["one two", "three"]);
        assert_eq!(lines("one  two", 4), ["one", "two"]);
        assert_eq!(lines("a\r\rb", 4), ["a", "", "b"]);
        assert_eq!(lines("abcdefghij", 4), ["abcd", "efgh", "ij"]);
        assert_eq!(lines("ab abcdefghij", 4), ["ab", "abcd", "efgh", "ij"]);
        assert_eq!(lines("semi-detached", 6), ["semi-", "detach", "ed"]);
        assert_eq!(lines("日本語日本語", 4), ["日本語日", "本語"]);
        assert_eq!(lines("", 4), [""]);
    }
}
