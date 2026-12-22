//! Fonts as the content interpreter reads them: how a string splits into
//! codes, how far each code advances, how tall its glyph is, and what
//! text it stands for.
//!
//! - Codes: one byte for simple fonts (Type1, TrueType, Type3); for
//!   composite (Type0) fonts the encoding CMap's code space: `Identity`,
//!   the predefined Unicode, Shift_JIS and EUC CMaps, or an embedded CMap
//!   (with `usecmap`), else the ToUnicode map's code space.
//! - Advances: `/Widths` (simple), `/W` and `/DW` (composite, through the
//!   CMap's CIDs), `/W2` and `/DW2` vertically, the core fonts' AFM widths
//!   (Sublime's tables) for the standard 14 without widths, and a Type3
//!   font's matrix.
//! - Heights: the descriptor's ascent and descent, else the font box.
//! - Text: ToUnicode first, then the encoding (base encoding,
//!   `/Differences` glyph names through the Adobe Glyph List, `uniXXXX`,
//!   a Type1 program's built-in encoding) and the Unicode CMaps.
//!
//! A font whose codes or widths had to be guessed is marked not `exact`:
//! redaction will not trust its positions near a box.

use std::collections::HashMap;

use sublime::io::pdf::lexer::{Lexer, Token};
use sublime::io::pdf::tables;

use crate::cos::{Dictionary, Object};
use crate::doc::Document;

#[derive(Debug, Clone)]
enum CodeMap {
    /// Simple fonts: one byte.
    Byte,
    /// `Identity-H`/`-V`: two bytes, the code is the CID.
    Identity,
    Ucs2,
    Utf16,
    ShiftJis,
    EucJp,
    Embedded(Box<EmbeddedCMap>),
    /// Unknown: two bytes, guessed.
    Guess,
}

#[derive(Debug, Clone, Default)]
struct EmbeddedCMap {
    spaces: Vec<(usize, u32, u32)>,
    singles: HashMap<u32, u32>,
    ranges: Vec<(u32, u32, u32)>,
    parent: Option<CodeMap>,
}

#[derive(Clone)]
enum Widths {
    Simple {
        first: u32,
        widths: Vec<f64>,
        missing: f64,
    },
    Core(&'static tables::Widths),
    Fixed(f64),
    Cid {
        ranges: Vec<(u32, u32, f64)>,
        singles: HashMap<u32, f64>,
        default: f64,
    },
}

#[derive(Debug, Clone, Default)]
struct ToUnicode {
    spaces: Vec<(usize, u32, u32)>,
    singles: HashMap<u32, String>,
    ranges: Vec<(u32, u32, Vec<u16>)>,
}

/// One code of a shown string.
#[derive(Debug, Clone)]
pub struct Code {
    pub code: u32,
    /// Bytes of the string it takes.
    pub bytes: std::ops::Range<usize>,
}

#[derive(Clone)]
pub struct TextFont {
    map: CodeMap,
    pub vertical: bool,
    to_unicode: Option<ToUnicode>,
    /// A simple font's code to text.
    encoding: Vec<String>,
    widths: Widths,
    /// Vertical metrics: default (vy, w1y) and per-CID overrides, glyph
    /// units.
    vertical_default: (f64, f64),
    vertical_widths: HashMap<u32, (f64, f64, f64)>,
    /// Glyph space to text space (1/1000 except Type3).
    pub matrix: [f64; 6],
    /// Text-space extent above and below the baseline (descent negative).
    pub ascent: f64,
    pub descent: f64,
    /// Codes and widths known, not guessed.
    pub exact: bool,
    pub type3: bool,
    /// Codes a simple font's encoding does not define; read as Latin-1,
    /// but nothing says there is a glyph.
    undefined: Vec<u8>,
}

impl TextFont {
    pub(crate) fn defines(&self, code: u8) -> bool {
        !self.undefined.contains(&code)
    }

    /// Splits a string into codes.
    pub fn codes(&self, bytes: &[u8]) -> Vec<Code> {
        let mut out = Vec::with_capacity(bytes.len());
        let mut at = 0;
        while at < bytes.len() {
            let rest = &bytes[at..];
            let length = match &self.map {
                CodeMap::Byte => 1,
                map => match (&self.to_unicode, map) {
                    (Some(tu), CodeMap::Guess) if !tu.spaces.is_empty() => {
                        space_length(&tu.spaces, rest)
                    }
                    _ => map_length(map, rest),
                },
            }
            .clamp(1, rest.len());
            out.push(Code {
                code: be(&rest[..length]),
                bytes: at..at + length,
            });
            at += length;
        }
        out
    }

    /// A code's horizontal advance in text space units (before the font
    /// size), and for a vertical font its vertical advance (negative is
    /// down) and the position vector from the vertical origin.
    pub fn advance(&self, code: u32) -> f64 {
        let w = self.glyph_width(code);
        w * self.matrix[0]
    }

    /// (w1y, vx, vy) in text space for a vertical font.
    pub fn vertical_metrics(&self, code: u32) -> (f64, f64, f64) {
        let cid = self.cid(code).unwrap_or(code);
        let (w1, vx, vy) = self.vertical_widths.get(&cid).copied().unwrap_or_else(|| {
            let w0 = self.glyph_width(code);
            (self.vertical_default.1, w0 / 2.0, self.vertical_default.0)
        });
        (w1 * 0.001, vx * 0.001, vy * 0.001)
    }

    fn cid(&self, code: u32) -> Option<u32> {
        map_cid(&self.map, code)
    }

    fn glyph_width(&self, code: u32) -> f64 {
        match &self.widths {
            Widths::Simple {
                first,
                widths,
                missing,
            } => code
                .checked_sub(*first)
                .and_then(|i| widths.get(i as usize))
                .copied()
                .unwrap_or(*missing),
            Widths::Core(table) => {
                let text = self
                    .encoding
                    .get(code as usize)
                    .map(String::as_str)
                    .unwrap_or("");
                let unicode = text.chars().next().map_or(0, |c| c as u32);
                if unicode > 0xFFFF {
                    return f64::from(table.default);
                }
                f64::from(core_width(table, unicode as u16))
            }
            Widths::Fixed(w) => *w,
            Widths::Cid {
                ranges,
                singles,
                default,
            } => {
                let Some(cid) = self.cid(code) else {
                    return *default;
                };
                singles.get(&cid).copied().unwrap_or_else(|| {
                    ranges
                        .iter()
                        .find(|(lo, hi, _)| (*lo..=*hi).contains(&cid))
                        .map_or(*default, |r| r.2)
                })
            }
        }
    }

    /// A composite font's characters by its ToUnicode map: each with its
    /// code and how many bytes that takes.
    pub(crate) fn mapped(&self) -> Vec<(char, u32, usize)> {
        let Some(tu) = &self.to_unicode else {
            return Vec::new();
        };
        let one = |text: &str| {
            let mut chars = text.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) => Some(c),
                _ => None,
            }
        };
        // Bytes a code takes: checked against how the font reads it back.
        let length = |code: u32| {
            (1..=4).find(|&n| {
                let bytes = code.to_be_bytes();
                (n == 4 || code >> (8 * n) == 0)
                    && self.codes(&bytes[4 - n..]).len() == 1
                    && map_length(&self.map, &bytes[4 - n..]) == n
            })
        };
        let mut out = Vec::new();
        for (&code, text) in &tu.singles {
            if let (Some(c), Some(n)) = (one(text), length(code)) {
                out.push((c, code, n));
            }
        }
        for (lo, hi, _) in &tu.ranges {
            for code in *lo..=(*hi).min(lo.saturating_add(0xFFFF)) {
                let mut text = String::new();
                tu.text(code, &mut text);
                if let (Some(c), Some(n)) = (one(&text), length(code)) {
                    out.push((c, code, n));
                }
            }
        }
        // The same choice every time when two codes show one character.
        out.sort_unstable();
        out
    }

    /// Appends the text a code stands for (nothing when unknown).
    pub fn text(&self, code: u32, out: &mut String) {
        if let Some(tu) = &self.to_unicode
            && tu.text(code, out)
        {
            return;
        }
        match &self.map {
            CodeMap::Byte => {
                if let Some(t) = self.encoding.get(code as usize) {
                    out.push_str(t);
                }
            }
            CodeMap::Ucs2 | CodeMap::Utf16 => {
                let units = if code > 0xFFFF {
                    vec![(code >> 16) as u16, code as u16]
                } else {
                    vec![code as u16]
                };
                out.extend(char::decode_utf16(units).map(|c| c.unwrap_or('\u{fffd}')));
            }
            // Japanese encodings and CIDs without a ToUnicode map read as
            // nothing: their tables (Sublime's, 230 KB of source) would
            // double the module for files that are rare and old.
            _ => {}
        }
    }
}

fn be(bytes: &[u8]) -> u32 {
    bytes
        .iter()
        .take(4)
        .fold(0u32, |v, &b| v << 8 | u32::from(b))
}

fn space_length(spaces: &[(usize, u32, u32)], bytes: &[u8]) -> usize {
    for length in 1..=4 {
        if bytes.len() < length {
            break;
        }
        let value = be(&bytes[..length]);
        if spaces
            .iter()
            .any(|(size, lo, hi)| *size == length && (*lo..=*hi).contains(&value))
        {
            return length;
        }
    }
    spaces.iter().map(|s| s.0).min().unwrap_or(1)
}

fn map_length(map: &CodeMap, bytes: &[u8]) -> usize {
    let lead = bytes.first().copied().unwrap_or(0);
    match map {
        CodeMap::Byte => 1,
        CodeMap::Identity | CodeMap::Ucs2 | CodeMap::Guess => 2,
        CodeMap::Utf16 => {
            if (0xD8..=0xDB).contains(&lead) {
                4
            } else {
                2
            }
        }
        CodeMap::ShiftJis => sublime::io::cjk::shift_jis_length(lead),
        CodeMap::EucJp => sublime::io::cjk::euc_jp_length(lead),
        CodeMap::Embedded(e) => {
            if e.spaces.is_empty() {
                e.parent.as_ref().map_or(2, |p| map_length(p, bytes))
            } else {
                space_length(&e.spaces, bytes)
            }
        }
    }
}

fn map_cid(map: &CodeMap, code: u32) -> Option<u32> {
    match map {
        CodeMap::Identity | CodeMap::Guess => Some(code),
        CodeMap::Embedded(e) => e
            .singles
            .get(&code)
            .copied()
            .or_else(|| {
                e.ranges
                    .iter()
                    .find(|(lo, hi, _)| (*lo..=*hi).contains(&code))
                    .map(|(lo, _, first)| first + (code - lo))
            })
            .or_else(|| e.parent.as_ref().and_then(|p| map_cid(p, code))),
        _ => None,
    }
}

fn named_map(name: &[u8]) -> (CodeMap, bool, bool) {
    let name = String::from_utf8_lossy(name);
    let vertical = name.ends_with("-V") || name == "V";
    let (map, known) = if name.starts_with("Identity-") {
        (CodeMap::Identity, true)
    } else if name.starts_with("Uni") && name.contains("UCS2") {
        (CodeMap::Ucs2, true)
    } else if name.starts_with("Uni") && name.contains("UTF16") {
        (CodeMap::Utf16, true)
    } else if name.contains("RKSJ") {
        (CodeMap::ShiftJis, true)
    } else if name.starts_with("EUC-") {
        (CodeMap::EucJp, true)
    } else {
        (CodeMap::Guess, false)
    };
    (map, vertical, known)
}

fn core_width(table: &tables::Widths, unicode: u16) -> u16 {
    table
        .pairs
        .binary_search_by_key(&unicode, |p| p.0)
        .map(|i| table.pairs[i].1)
        .unwrap_or(table.default)
}

/// The standard 14's metrics by name, for fonts without /Widths.
fn core_widths(base: &str) -> Option<Widths> {
    let lower = base.to_ascii_lowercase();
    let bold = lower.contains("bold");
    let italic = lower.contains("italic") || lower.contains("oblique");
    if lower.contains("courier") {
        return Some(Widths::Fixed(600.0));
    }
    let table = if lower.contains("times") {
        match (bold, italic) {
            (true, true) => &tables::TIMES_BOLD_ITALIC,
            (true, false) => &tables::TIMES_BOLD,
            (false, true) => &tables::TIMES_ITALIC,
            (false, false) => &tables::TIMES_ROMAN,
        }
    } else if lower.contains("helvetica") || lower.contains("arial") {
        if bold {
            &tables::HELVETICA_BOLD
        } else {
            &tables::HELVETICA
        }
    } else if lower.contains("symbol") {
        &tables::SYMBOL_WIDTHS
    } else if lower.contains("dingbats") {
        return Some(Widths::Simple {
            first: 32,
            widths: crate::font::DINGBATS
                .iter()
                .map(|&w| f64::from(w))
                .collect(),
            missing: 0.0,
        });
    } else {
        return None;
    };
    Some(Widths::Core(table))
}

/// A glyph name's text: the glyph list, ligatures, `uniXXXX`, `uXXXX`.
pub fn glyph_text(name: &[u8]) -> Option<String> {
    let name = std::str::from_utf8(name).ok()?;
    let name = name.split('.').next().unwrap_or(name);
    if let Some((_, text)) = tables::LIGATURES.iter().find(|(g, _)| *g == name) {
        return Some((*text).to_string());
    }
    if let Some(code) = lookup_glyph(name) {
        return char::from_u32(u32::from(code)).map(String::from);
    }
    if let Some(hex) = name.strip_prefix("uni") {
        let units: Vec<u16> = hex
            .as_bytes()
            .chunks(4)
            .filter(|c| c.len() == 4)
            .filter_map(|c| u16::from_str_radix(std::str::from_utf8(c).ok()?, 16).ok())
            .collect();
        if !units.is_empty() && hex.len() % 4 == 0 {
            return Some(
                char::decode_utf16(units)
                    .map(|c| c.unwrap_or('\u{fffd}'))
                    .collect(),
            );
        }
    }
    if let Some(hex) = name.strip_prefix('u')
        && (4..=6).contains(&hex.len())
        && let Ok(v) = u32::from_str_radix(hex, 16)
    {
        return char::from_u32(v).map(String::from);
    }
    None
}

fn lookup_glyph(name: &str) -> Option<u16> {
    let ends = &tables::GLYPH_ENDS;
    let names = tables::GLYPH_NAMES;
    let (mut lo, mut hi) = (0usize, ends.len());
    while lo < hi {
        let mid = (lo + hi) / 2;
        let start = if mid == 0 {
            0
        } else {
            usize::from(ends[mid - 1])
        };
        match names[start..usize::from(ends[mid])].cmp(name) {
            std::cmp::Ordering::Equal => return Some(tables::GLYPH_CODES[mid]),
            std::cmp::Ordering::Less => lo = mid + 1,
            std::cmp::Ordering::Greater => hi = mid,
        }
    }
    None
}

fn utf16(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes
        .chunks(2)
        .map(|p| u16::from_be_bytes([p[0], *p.get(1).unwrap_or(&0)]))
        .collect();
    char::decode_utf16(units)
        .map(|c| c.unwrap_or('\u{fffd}'))
        .collect()
}

impl ToUnicode {
    fn parse(data: &[u8]) -> ToUnicode {
        let mut map = ToUnicode::default();
        let mut lexer = Lexer::new(data);
        let mut operands: Vec<Object> = Vec::new();
        while let Some(token) = lexer.next_token() {
            match token {
                Token::Operand(o) => {
                    if operands.len() < 1 << 16 {
                        operands.push(o);
                    }
                }
                Token::Operator(b"endcodespacerange") => {
                    for p in operands.chunks_exact(2) {
                        if let (Object::String(lo), Object::String(hi)) = (&p[0], &p[1]) {
                            map.spaces.push((lo.len().clamp(1, 4), be(lo), be(hi)));
                        }
                    }
                    operands.clear();
                }
                Token::Operator(b"endbfchar") => {
                    for p in operands.chunks_exact(2) {
                        if let Object::String(code) = &p[0] {
                            let text = match &p[1] {
                                Object::String(t) => utf16(t),
                                Object::Name(n) => glyph_text(n).unwrap_or_default(),
                                _ => continue,
                            };
                            map.singles.insert(be(code), text);
                        }
                    }
                    operands.clear();
                }
                Token::Operator(b"endbfrange") => {
                    for t in operands.chunks_exact(3) {
                        let (Object::String(lo), Object::String(hi)) = (&t[0], &t[1]) else {
                            continue;
                        };
                        let (lo, hi) = (be(lo), be(hi));
                        if hi < lo || hi - lo > 0xFFFF {
                            continue;
                        }
                        match &t[2] {
                            Object::String(first) => {
                                let units: Vec<u16> = first
                                    .chunks(2)
                                    .map(|p| u16::from_be_bytes([p[0], *p.get(1).unwrap_or(&0)]))
                                    .collect();
                                map.ranges.push((lo, hi, units));
                            }
                            Object::Array(texts) => {
                                for (k, text) in texts.iter().enumerate() {
                                    if let Object::String(text) = text {
                                        map.singles.insert(lo + k as u32, utf16(text));
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                    operands.clear();
                }
                Token::Operator(_) => operands.clear(),
            }
        }
        map
    }

    fn text(&self, code: u32, out: &mut String) -> bool {
        if let Some(t) = self.singles.get(&code) {
            out.push_str(t);
            return true;
        }
        let Some((lo, _, first)) = self
            .ranges
            .iter()
            .find(|(lo, hi, _)| (*lo..=*hi).contains(&code))
        else {
            return false;
        };
        let mut units = first.clone();
        if let Some(last) = units.last_mut() {
            *last = last.wrapping_add((code - lo) as u16);
        }
        out.extend(char::decode_utf16(units).map(|c| c.unwrap_or('\u{fffd}')));
        true
    }
}

fn embedded_cmap(doc: &mut Document, data: &[u8], depth: u32) -> EmbeddedCMap {
    let mut map = EmbeddedCMap::default();
    let mut lexer = Lexer::new(data);
    let mut operands: Vec<Object> = Vec::new();
    while let Some(token) = lexer.next_token() {
        match token {
            Token::Operand(o) => {
                if operands.len() < 1 << 16 {
                    operands.push(o);
                }
            }
            Token::Operator(b"usecmap") => {
                if let Some(Object::Name(name)) = operands.last() {
                    map.parent = Some(named_map(name).0);
                }
                operands.clear();
            }
            Token::Operator(b"endcodespacerange") => {
                for p in operands.chunks_exact(2) {
                    if let (Object::String(lo), Object::String(hi)) = (&p[0], &p[1]) {
                        map.spaces.push((lo.len().clamp(1, 4), be(lo), be(hi)));
                    }
                }
                operands.clear();
            }
            Token::Operator(b"endcidchar") => {
                for p in operands.chunks_exact(2) {
                    if let (Object::String(code), Some(cid)) = (&p[0], p[1].as_integer()) {
                        map.singles.insert(be(code), cid.max(0) as u32);
                    }
                }
                operands.clear();
            }
            Token::Operator(b"endcidrange") => {
                for t in operands.chunks_exact(3) {
                    if let (Object::String(lo), Object::String(hi), Some(cid)) =
                        (&t[0], &t[1], t[2].as_integer())
                    {
                        map.ranges.push((be(lo), be(hi), cid.max(0) as u32));
                    }
                }
                operands.clear();
            }
            Token::Operator(_) => operands.clear(),
        }
    }
    let _ = (doc, depth);
    map
}

/// Base encodings by name.
fn base_encoding(name: &[u8]) -> Option<&'static [u16; 256]> {
    Some(match name {
        b"WinAnsiEncoding" => &tables::WIN_ANSI,
        b"MacRomanEncoding" => &tables::MAC_ROMAN,
        b"StandardEncoding" => &tables::STANDARD,
        _ => return None,
    })
}

fn type1_builtin(program: &[u8]) -> Option<Vec<(u8, Vec<u8>)>> {
    let start = program.windows(9).position(|w| w == b"/Encoding")? + 9;
    let end = program[start..]
        .windows(5)
        .position(|w| w == b"eexec")
        .map_or(program.len(), |at| start + at);
    let delimiter = |b: u8| b"()<>[]{}/%".contains(&b) || b.is_ascii_whitespace();
    let mut tokens: Vec<&[u8]> = Vec::new();
    let mut at = start;
    while at < end && tokens.len() < 4096 {
        let b = program[at];
        if b.is_ascii_whitespace() {
            at += 1;
            continue;
        }
        let from = at;
        at += 1;
        if b == b'/' || !delimiter(b) {
            while at < end && !delimiter(program[at]) {
                at += 1;
            }
        }
        let token = &program[from..at];
        if token == b"readonly" || token == b"def" && tokens.len() > 4 {
            break;
        }
        tokens.push(token);
    }
    if tokens.first() == Some(&&b"StandardEncoding"[..]) {
        return None;
    }
    let mut out = Vec::new();
    for w in tokens.windows(4) {
        if let [b"dup", code, name, b"put"] = w
            && let Some(name) = name.strip_prefix(b"/")
            && let Some(code) = std::str::from_utf8(code)
                .ok()
                .and_then(|c| c.parse::<u8>().ok())
        {
            out.push((code, name.to_vec()));
        }
    }
    (!out.is_empty()).then_some(out)
}

impl Document {
    fn resolved(&mut self, o: Option<&Object>) -> Object {
        match o {
            Some(o) => self.resolve(o),
            None => Object::Null,
        }
    }

    fn resolved_dict(&mut self, o: Option<&Object>) -> Option<Dictionary> {
        match self.resolved(o) {
            Object::Dictionary(d) => Some(d),
            _ => None,
        }
    }

    /// A stream's decoded data, from a reference.
    pub(crate) fn stream_data(&mut self, o: Option<&Object>) -> Option<Vec<u8>> {
        let Some(Object::Reference(n, _)) = o else {
            return None;
        };
        self.stream(*n)?.decoded().ok()
    }

    /// Loads a font dictionary for the interpreter.
    pub(crate) fn text_font(&mut self, font: &Dictionary) -> TextFont {
        let name = |d: &Dictionary, key: &[u8]| -> Vec<u8> {
            d.get(key)
                .and_then(Object::as_name)
                .map(<[u8]>::to_vec)
                .unwrap_or_default()
        };
        let subtype = name(font, b"Subtype");
        let base = String::from_utf8_lossy(&name(font, b"BaseFont")).into_owned();
        let base = match base.split_once('+') {
            Some((prefix, rest)) if prefix.len() == 6 => rest.to_string(),
            _ => base,
        };
        let to_unicode = self
            .stream_data(font.get(b"ToUnicode"))
            .map(|d| ToUnicode::parse(&d));
        let mut out = TextFont {
            map: CodeMap::Byte,
            vertical: false,
            to_unicode,
            encoding: vec![String::new(); 256],
            widths: Widths::Fixed(500.0),
            vertical_default: (880.0, -1000.0),
            vertical_widths: HashMap::new(),
            matrix: [0.001, 0.0, 0.0, 0.001, 0.0, 0.0],
            ascent: 0.8,
            descent: -0.2,
            exact: true,
            type3: subtype == b"Type3",
            undefined: Vec::new(),
        };
        let descriptor;
        if subtype == b"Type0" {
            let encoding = font.get(b"Encoding").cloned();
            match encoding.as_ref() {
                Some(Object::Name(n)) => {
                    let (map, vertical, known) = named_map(n);
                    out.map = map;
                    out.vertical = vertical;
                    out.exact = known;
                }
                Some(Object::Reference(..)) => {
                    let dict = self.resolved_dict(encoding.as_ref()).unwrap_or_default();
                    let data = self.stream_data(encoding.as_ref()).unwrap_or_default();
                    let mut e = embedded_cmap(self, &data, 0);
                    if e.parent.is_none()
                        && let Some(Object::Name(n)) = dict.get(b"UseCMap")
                    {
                        e.parent = Some(named_map(n).0);
                    }
                    out.vertical = dict.get(b"WMode").and_then(Object::as_integer) == Some(1);
                    if e.spaces.is_empty() && e.parent.is_none() {
                        out.exact = false;
                    }
                    out.map = CodeMap::Embedded(Box::new(e));
                }
                _ => {
                    out.map = CodeMap::Guess;
                    out.exact = false;
                }
            }
            let descendant = match self.resolved(font.get(b"DescendantFonts")) {
                Object::Array(items) => items.first().cloned(),
                _ => None,
            };
            let cid_font = self.resolved_dict(descendant.as_ref()).unwrap_or_default();
            let default = self
                .resolved(cid_font.get(b"DW"))
                .as_number()
                .unwrap_or(1000.0);
            let (mut ranges, mut singles) = (Vec::new(), HashMap::new());
            if let Object::Array(w) = self.resolved(cid_font.get(b"W")) {
                let w: Vec<Object> = w.iter().map(|o| self.resolve(o)).collect();
                let mut i = 0;
                while i + 1 < w.len() {
                    let Some(first) = w[i].as_integer() else {
                        break;
                    };
                    if let Object::Array(list) = &w[i + 1] {
                        for (k, v) in list.iter().enumerate() {
                            if let Some(v) = self.resolve(v).as_number() {
                                singles.insert(first.max(0) as u32 + k as u32, v);
                            }
                        }
                        i += 2;
                    } else if i + 2 < w.len() {
                        if let (Some(last), Some(v)) = (w[i + 1].as_integer(), w[i + 2].as_number())
                        {
                            ranges.push((first.max(0) as u32, last.max(0) as u32, v));
                        }
                        i += 3;
                    } else {
                        break;
                    }
                }
            }
            out.widths = Widths::Cid {
                ranges,
                singles,
                default,
            };
            if let Object::Array(dw2) = self.resolved(cid_font.get(b"DW2"))
                && let (Some(vy), Some(w1)) = (
                    dw2.first().and_then(Object::as_number),
                    dw2.get(1).and_then(Object::as_number),
                )
            {
                out.vertical_default = (vy, w1);
            }
            if out.vertical
                && let Object::Array(w2) = self.resolved(cid_font.get(b"W2"))
            {
                let mut i = 0;
                while i + 1 < w2.len() {
                    let Some(first) = w2[i].as_integer() else {
                        break;
                    };
                    if let Object::Array(list) = &w2[i + 1] {
                        for (k, t) in list.chunks_exact(3).enumerate() {
                            if let (Some(a), Some(b), Some(c)) =
                                (t[0].as_number(), t[1].as_number(), t[2].as_number())
                            {
                                out.vertical_widths
                                    .insert(first.max(0) as u32 + k as u32, (a, b, c));
                            }
                        }
                        i += 2;
                    } else if i + 4 < w2.len() {
                        if let (Some(last), Some(a), Some(b), Some(c)) = (
                            w2[i + 1].as_integer(),
                            w2[i + 2].as_number(),
                            w2[i + 3].as_number(),
                            w2[i + 4].as_number(),
                        ) {
                            for cid in first.max(0)..=last.max(0).min(first.max(0) + 65535) {
                                out.vertical_widths.insert(cid as u32, (a, b, c));
                            }
                        }
                        i += 5;
                    } else {
                        break;
                    }
                }
            }
            descriptor = self.resolved_dict(cid_font.get(b"FontDescriptor"));
        } else {
            descriptor = self.resolved_dict(font.get(b"FontDescriptor"));
            // The encoding: a base, Differences, else the program's own.
            let mut codes: [u16; 256] = if base.to_ascii_lowercase().contains("symbol") {
                tables::SYMBOL
            } else if base.to_ascii_lowercase().contains("dingbats") {
                tables::ZAPF_DINGBATS
            } else if subtype == b"TrueType" {
                tables::WIN_ANSI
            } else {
                tables::STANDARD
            };
            let mut differences: Vec<(u8, Vec<u8>)> = Vec::new();
            let encoding = self.resolved(font.get(b"Encoding"));
            let mut has_base = false;
            match &encoding {
                Object::Name(n) => {
                    if let Some(table) = base_encoding(n) {
                        codes = *table;
                        has_base = true;
                    }
                }
                Object::Dictionary(d) => {
                    if let Some(table) = d
                        .get(b"BaseEncoding")
                        .and_then(Object::as_name)
                        .and_then(base_encoding)
                    {
                        codes = *table;
                        has_base = true;
                    }
                    if let Object::Array(items) = self.resolved(d.get(b"Differences")) {
                        let mut code: i64 = 0;
                        for item in items {
                            match self.resolve(&item) {
                                Object::Integer(c) => code = c,
                                Object::Name(n) => {
                                    if (0..256).contains(&code) {
                                        differences.push((code as u8, n));
                                    }
                                    code += 1;
                                }
                                _ => {}
                            }
                        }
                    }
                }
                _ => {}
            }
            if !has_base && subtype != b"Type3" {
                let program = descriptor
                    .as_ref()
                    .and_then(|d| d.get(b"FontFile").cloned());
                if let Some(names) = self
                    .stream_data(program.as_ref())
                    .and_then(|p| type1_builtin(&p))
                {
                    let mut merged = names;
                    merged.append(&mut differences);
                    differences = merged;
                }
            }
            for (i, slot) in out.encoding.iter_mut().enumerate() {
                if let Some(c) = char::from_u32(u32::from(codes[i])).filter(|&c| c as u32 >= 0x20) {
                    slot.push(c);
                }
            }
            // The tables fill the gaps of these encodings with the codes.
            if codes[0xDC] == 0xDC && codes[0xA4] != 0xA4 {
                const DEFINED: [u8; 9] = [0xA1, 0xA2, 0xA3, 0xA5, 0xA7, 0xAB, 0xB6, 0xBB, 0xBF];
                out.undefined = (0x7F..=0xFF)
                    .filter(|&c| {
                        codes[usize::from(c)] == u16::from(c)
                            && !DEFINED.contains(&c)
                            && !differences.iter().any(|d| d.0 == c)
                    })
                    .collect();
            }
            for (code, glyph) in differences {
                out.encoding[code as usize] = glyph_text(&glyph).unwrap_or_default();
            }
            // Widths.
            let missing = descriptor
                .as_ref()
                .and_then(|d| d.get(b"MissingWidth"))
                .and_then(Object::as_number)
                .unwrap_or(0.0);
            if let Object::Array(items) = self.resolved(font.get(b"Widths")) {
                let first = self
                    .resolved(font.get(b"FirstChar"))
                    .as_integer()
                    .unwrap_or(0)
                    .max(0) as u32;
                let widths = items
                    .iter()
                    .map(|i| self.resolve(i).as_number().unwrap_or(missing))
                    .collect();
                out.widths = Widths::Simple {
                    first,
                    widths,
                    missing,
                };
            } else if let Some(core) = core_widths(&base) {
                out.widths = core;
            } else {
                out.widths = Widths::Fixed(if missing > 0.0 { missing } else { 500.0 });
                out.exact = false;
            }
            if subtype == b"Type3" {
                if let Object::Array(m) = self.resolved(font.get(b"FontMatrix")) {
                    let v: Vec<f64> = m
                        .iter()
                        .filter_map(|o| self.resolve(o).as_number())
                        .collect();
                    if v.len() == 6 {
                        out.matrix = [v[0], v[1], v[2], v[3], v[4], v[5]];
                    }
                }
                if out.matrix[0].abs() < 1e-9 || !out.matrix.iter().all(|v| v.is_finite()) {
                    out.exact = false;
                }
            }
        }
        // Heights: the descriptor, else the font box, else typical.
        let bbox = match self.resolved(
            descriptor
                .as_ref()
                .and_then(|d| d.get(b"FontBBox"))
                .or_else(|| font.get(b"FontBBox")),
        ) {
            Object::Array(v) if v.len() == 4 => {
                let v: Vec<f64> = v.iter().map(|o| o.as_number().unwrap_or(0.0)).collect();
                Some([v[0], v[1], v[2], v[3]])
            }
            _ => None,
        };
        let number = |key: &[u8]| {
            descriptor
                .as_ref()
                .and_then(|d| d.get(key))
                .and_then(Object::as_number)
                .filter(|v| *v != 0.0)
        };
        let (mut ascent, mut descent) = (number(b"Ascent"), number(b"Descent"));
        if let Some(b) = bbox {
            let (lo, hi) = (b[1].min(b[3]), b[1].max(b[3]));
            if hi > lo {
                ascent = ascent.filter(|a| *a > 0.0).or(Some(hi));
                descent = descent.filter(|d| *d < 0.0).or(Some(lo.min(0.0)));
            }
        }
        let ys = out.matrix[3];
        let scale = if out.type3 { ys } else { 0.001 };
        out.ascent = ascent.map_or(0.8, |a| a * scale);
        out.descent = descent.map_or(-0.2, |d| d * scale);
        if out.type3 && out.ascent < out.descent {
            std::mem::swap(&mut out.ascent, &mut out.descent);
        }
        // A font whose stated height is tiny or huge: typical values.
        if !(out.ascent > 0.05 && out.ascent < 3.0) {
            out.ascent = 0.8;
        }
        if !(out.descent < 0.0 && out.descent > -2.0) {
            out.descent = -0.2;
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glyph_names() {
        assert_eq!(glyph_text(b"A").as_deref(), Some("A"));
        assert_eq!(glyph_text(b"fi").as_deref(), Some("fi"));
        assert_eq!(glyph_text(b"uni0041").as_deref(), Some("A"));
        assert_eq!(glyph_text(b"u1F600").as_deref(), Some("\u{1F600}"));
        assert_eq!(glyph_text(b"a.sc").as_deref(), Some("a"));
        assert_eq!(glyph_text(b"g123"), None);
    }

    #[test]
    fn tounicode_ranges() {
        let tu = ToUnicode::parse(
            b"1 begincodespacerange <0000> <FFFF> endcodespacerange 1 beginbfchar <0003> <0020> endbfchar 1 beginbfrange <0010> <0012> <0041> endbfrange",
        );
        let mut s = String::new();
        tu.text(3, &mut s);
        tu.text(0x11, &mut s);
        assert_eq!(s, " B");
        assert_eq!(space_length(&tu.spaces, &[0, 0x11]), 2);
    }
}
