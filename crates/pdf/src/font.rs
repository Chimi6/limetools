//! Fonts for drawing text: the 14 standard fonts (nothing embedded; widths
//! from Sublime's copies of Adobe's AFM tables, text in WinAnsi), and
//! TrueType or CID-keyed OpenType fonts embedded as subsets of the glyphs
//! drawn (Sublime's parser and subsetter), as Type0 fonts with Identity-H
//! encoding and a ToUnicode map, so any Unicode text can be set and
//! extracted again.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use sublime::io::font::Font;
use sublime::io::pdf::tables::{self, Widths};

use crate::Error;
use crate::cos::write::write_integer;
use crate::cos::{Object, dict, flate, name};
use crate::doc::{Document, Stream};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StandardFont {
    Helvetica,
    HelveticaBold,
    HelveticaOblique,
    HelveticaBoldOblique,
    TimesRoman,
    TimesBold,
    TimesItalic,
    TimesBoldItalic,
    Courier,
    CourierBold,
    CourierOblique,
    CourierBoldOblique,
    Symbol,
    ZapfDingbats,
}

impl StandardFont {
    pub const ALL: [StandardFont; 14] = [
        StandardFont::Helvetica,
        StandardFont::HelveticaBold,
        StandardFont::HelveticaOblique,
        StandardFont::HelveticaBoldOblique,
        StandardFont::TimesRoman,
        StandardFont::TimesBold,
        StandardFont::TimesItalic,
        StandardFont::TimesBoldItalic,
        StandardFont::Courier,
        StandardFont::CourierBold,
        StandardFont::CourierOblique,
        StandardFont::CourierBoldOblique,
        StandardFont::Symbol,
        StandardFont::ZapfDingbats,
    ];

    pub fn base_name(self) -> &'static str {
        match self {
            StandardFont::Helvetica => "Helvetica",
            StandardFont::HelveticaBold => "Helvetica-Bold",
            StandardFont::HelveticaOblique => "Helvetica-Oblique",
            StandardFont::HelveticaBoldOblique => "Helvetica-BoldOblique",
            StandardFont::TimesRoman => "Times-Roman",
            StandardFont::TimesBold => "Times-Bold",
            StandardFont::TimesItalic => "Times-Italic",
            StandardFont::TimesBoldItalic => "Times-BoldItalic",
            StandardFont::Courier => "Courier",
            StandardFont::CourierBold => "Courier-Bold",
            StandardFont::CourierOblique => "Courier-Oblique",
            StandardFont::CourierBoldOblique => "Courier-BoldOblique",
            StandardFont::Symbol => "Symbol",
            StandardFont::ZapfDingbats => "ZapfDingbats",
        }
    }

    pub fn from_name(text: &str) -> Option<StandardFont> {
        StandardFont::ALL
            .into_iter()
            .find(|f| f.base_name() == text)
    }

    /// Advance widths by Unicode; None for Courier (600 throughout).
    fn widths(self) -> Option<&'static Widths> {
        Some(match self {
            StandardFont::Helvetica | StandardFont::HelveticaOblique => &tables::HELVETICA,
            StandardFont::HelveticaBold | StandardFont::HelveticaBoldOblique => {
                &tables::HELVETICA_BOLD
            }
            StandardFont::TimesRoman => &tables::TIMES_ROMAN,
            StandardFont::TimesBold => &tables::TIMES_BOLD,
            StandardFont::TimesItalic => &tables::TIMES_ITALIC,
            StandardFont::TimesBoldItalic => &tables::TIMES_BOLD_ITALIC,
            StandardFont::Symbol => &tables::SYMBOL_WIDTHS,
            _ => return None,
        })
    }

    /// The AFM ascender and descender (the font box's top and bottom for
    /// Symbol and ZapfDingbats, which have neither), in thousandths.
    pub fn ascent_descent(self) -> (f64, f64) {
        match self {
            StandardFont::Helvetica
            | StandardFont::HelveticaBold
            | StandardFont::HelveticaOblique
            | StandardFont::HelveticaBoldOblique => (718.0, -207.0),
            StandardFont::TimesRoman
            | StandardFont::TimesBold
            | StandardFont::TimesItalic
            | StandardFont::TimesBoldItalic => (683.0, -217.0),
            StandardFont::Symbol => (1010.0, -293.0),
            StandardFont::ZapfDingbats => (820.0, -143.0),
            _ => (629.0, -157.0),
        }
    }

    /// Code to Unicode: WinAnsi, or the font's built-in encoding.
    fn encoding(self) -> &'static [u16; 256] {
        match self {
            StandardFont::Symbol => &tables::SYMBOL,
            StandardFont::ZapfDingbats => &tables::ZAPF_DINGBATS,
            _ => &tables::WIN_ANSI,
        }
    }

    /// The one-byte code for a character, if the encoding has it.
    pub fn code(self, c: char) -> Option<u8> {
        let u = c as u32;
        if !(0x20..=0xFFFF).contains(&u) {
            return None;
        }
        let table = self.encoding();
        // Most text is ASCII, where WinAnsi is the identity.
        if u < 0x7f && table[u as usize] == u as u16 {
            return Some(u as u8);
        }
        table
            .iter()
            .position(|&v| v == u as u16 && v != 0)
            .map(|i| i as u8)
    }

    /// The character a code stands for.
    #[cfg(feature = "full")]
    pub(crate) fn decode(self, code: u8) -> Option<char> {
        char::from_u32(u32::from(self.encoding()[usize::from(code)])).filter(|&c| c != '\0')
    }

    /// The advance of `c` in thousandths of an em.
    pub fn width(self, c: char) -> f64 {
        if self == StandardFont::ZapfDingbats {
            let code = self.code(c).unwrap_or(b' ');
            let at = usize::from(code).saturating_sub(32);
            return f64::from(DINGBATS.get(at).copied().unwrap_or(0));
        }
        let Some(widths) = self.widths() else {
            return 600.0;
        };
        let u = c as u32;
        let found = widths
            .pairs
            .binary_search_by_key(&u, |&(code, _)| u32::from(code))
            .map(|i| widths.pairs[i].1)
            .unwrap_or(widths.default);
        f64::from(found)
    }
}

/// ZapfDingbats' advances by code from 32 on (its AFM; the shared tables
/// list them by the glyphs' own numbers, which no text has). 0: no glyph.
pub(crate) const DINGBATS: [u16; 223] = [
    278, 974, 961, 974, 980, 719, 789, 790, 791, 690, 960, 939, 549, 855, 911, 933, 911, 945, 974,
    755, 846, 762, 761, 571, 677, 763, 760, 759, 754, 494, 552, 537, 577, 692, 786, 788, 788, 790,
    793, 794, 816, 823, 789, 841, 823, 833, 816, 831, 923, 744, 723, 749, 790, 792, 695, 776, 768,
    792, 759, 707, 708, 682, 701, 826, 815, 789, 789, 707, 687, 696, 689, 786, 787, 713, 791, 785,
    791, 873, 761, 762, 762, 759, 759, 892, 892, 788, 784, 438, 138, 277, 415, 392, 392, 668, 668,
    0, 390, 390, 317, 317, 276, 276, 509, 509, 410, 410, 234, 234, 334, 334, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 732, 544, 544, 910, 667, 760, 760, 776, 595, 694, 626, 788,
    788, 788, 788, 788, 788, 788, 788, 788, 788, 788, 788, 788, 788, 788, 788, 788, 788, 788, 788,
    788, 788, 788, 788, 788, 788, 788, 788, 788, 788, 788, 788, 788, 788, 788, 788, 788, 788, 788,
    788, 894, 838, 1016, 458, 748, 924, 748, 918, 927, 928, 928, 834, 873, 828, 924, 924, 917, 930,
    931, 463, 883, 836, 836, 867, 867, 696, 696, 874, 0, 874, 760, 946, 771, 865, 771, 888, 967,
    888, 831, 873, 927, 970, 918,
];

/// A font of a document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FontId(pub usize);

pub(crate) enum Kind {
    Standard(StandardFont),
    Embedded(Box<Embedded>),
}

pub(crate) struct Embedded {
    font: Font,
    /// Glyphs drawn and the text each stands for.
    used: BTreeMap<u16, char>,
    /// Glyphs drawn since the font's objects were last written.
    dirty: bool,
}

pub(crate) struct FontEntry {
    /// The font dictionary's object number (reserved for an embedded font
    /// until its glyphs are known).
    pub number: u32,
    pub kind: Kind,
}

impl Document {
    /// One of the 14 standard fonts (the same id for the same font).
    pub fn standard_font(&mut self, font: StandardFont) -> FontId {
        if let Some(i) = self
            .fonts
            .iter()
            .position(|f| matches!(f.kind, Kind::Standard(s) if s == font))
        {
            return FontId(i);
        }
        let mut entries = vec![
            (&b"Type"[..], name(b"Font")),
            (b"Subtype", name(b"Type1")),
            (b"BaseFont", name(font.base_name().as_bytes())),
        ];
        if !matches!(font, StandardFont::Symbol | StandardFont::ZapfDingbats) {
            entries.push((b"Encoding", name(b"WinAnsiEncoding")));
        }
        let number = self.add(Object::Dictionary(dict(entries)));
        self.fonts.push(FontEntry {
            number,
            kind: Kind::Standard(font),
        });
        FontId(self.fonts.len() - 1)
    }

    /// Embeds a TrueType or CID-keyed OpenType font (a .ttf, .otf, or a
    /// face of a .ttc), subset on save to the glyphs drawn.
    pub fn embed_font(&mut self, bytes: Vec<u8>, face: u32) -> Result<FontId, Error> {
        let font = Font::parse(Arc::new(bytes), face).map_err(|e| Error::Font(e.0))?;
        font.check_embeddable().map_err(|e| Error::Font(e.0))?;
        let number = self.add(Object::Null);
        self.fonts.push(FontEntry {
            number,
            kind: Kind::Embedded(Box::new(Embedded {
                font,
                used: BTreeMap::new(),
                dirty: true,
            })),
        });
        Ok(FontId(self.fonts.len() - 1))
    }

    fn font(&self, id: FontId) -> Result<&FontEntry, Error> {
        self.fonts.get(id.0).ok_or(Error::NoFont)
    }

    /// How wide `text` is at `size` points (no kerning: what is drawn).
    pub fn text_width(&self, id: FontId, text: &str, size: f64) -> Result<f64, Error> {
        let total: f64 = match &self.font(id)?.kind {
            Kind::Standard(f) => text
                .chars()
                .map(|c| f.width(if f.code(c).is_some() { c } else { '?' }))
                .sum(),
            Kind::Embedded(e) => {
                let units: f64 = text
                    .chars()
                    .map(|c| f64::from(e.font.advance(e.font.glyph(c).unwrap_or(0))))
                    .sum();
                e.font.to_thousandths(units)
            }
        };
        Ok(total * size / 1000.0)
    }

    /// The font's height at `size`: ascender to descender, or ascender
    /// alone when `descender` is false (pdf-lib's `heightAtSize`).
    pub fn font_height(&self, id: FontId, size: f64, descender: bool) -> Result<f64, Error> {
        let (ascent, descent) = match &self.font(id)?.kind {
            Kind::Standard(f) => f.ascent_descent(),
            Kind::Embedded(e) => (
                e.font.to_thousandths(f64::from(e.font.ascent)),
                e.font.to_thousandths(f64::from(e.font.descent)),
            ),
        };
        Ok((ascent - if descender { descent } else { 0.0 }) * size / 1000.0)
    }

    /// Whether the font has a glyph for `c`.
    #[cfg(feature = "full")]
    pub(crate) fn font_has(&self, id: FontId, c: char) -> bool {
        match self.fonts.get(id.0).map(|f| &f.kind) {
            Some(Kind::Standard(f)) => f.code(c).is_some(),
            Some(Kind::Embedded(e)) => e.font.glyph(c).is_some_and(|g| g != 0),
            None => false,
        }
    }

    pub(crate) fn font_number(&self, id: FontId) -> Result<u32, Error> {
        Ok(self.font(id)?.number)
    }

    /// The bytes of a text-showing operand for `text`: WinAnsi (or the
    /// font's own encoding) for a standard font, characters it lacks as
    /// `?`; two-byte glyph ids for an embedded font, recording the glyphs.
    pub(crate) fn encode_for(&mut self, id: FontId, text: &str) -> Result<Vec<u8>, Error> {
        let entry = self.fonts.get_mut(id.0).ok_or(Error::NoFont)?;
        Ok(match &mut entry.kind {
            Kind::Standard(f) => text.chars().map(|c| f.code(c).unwrap_or(b'?')).collect(),
            Kind::Embedded(e) => {
                let mut out = Vec::with_capacity(text.len() * 2);
                for c in text.chars() {
                    let glyph = e.font.glyph(c).unwrap_or(0);
                    if glyph != 0 && !e.used.contains_key(&glyph) {
                        e.used.insert(glyph, c);
                        e.dirty = true;
                    }
                    out.extend_from_slice(&glyph.to_be_bytes());
                }
                out
            }
        })
    }

    /// Writes (or rewrites) each embedded font's objects for the glyphs
    /// drawn so far.
    pub(crate) fn finish_fonts(&mut self) -> Result<(), Error> {
        for index in 0..self.fonts.len() {
            let (number, program, descriptor_fields, widths, cmap, truetype, font_name) = {
                let entry = &mut self.fonts[index];
                let Kind::Embedded(e) = &mut entry.kind else {
                    continue;
                };
                if !e.dirty {
                    continue;
                }
                e.dirty = false;
                let glyphs: BTreeSet<u16> = e.used.keys().copied().collect();
                let truetype = e.font.has_glyf();
                let program = if truetype {
                    e.font.subset(&glyphs)
                } else {
                    e.font.cff_subset(&glyphs)
                }
                .map_err(|err| Error::Font(err.0))?;
                let font = &e.font;
                let scale = |units: i16| font.to_thousandths(f64::from(units));
                let mut flags = 32i64;
                if font.fixed_pitch {
                    flags |= 1;
                }
                if font.italic_angle != 0.0 {
                    flags |= 64;
                }
                let descriptor_fields = vec![
                    (&b"Flags"[..], Object::Integer(flags)),
                    (
                        b"FontBBox",
                        Object::Array(font.bbox.iter().map(|&v| Object::Real(scale(v))).collect()),
                    ),
                    (b"ItalicAngle", Object::Real(font.italic_angle)),
                    (b"Ascent", Object::Real(scale(font.ascent))),
                    (b"Descent", Object::Real(scale(font.descent))),
                    (b"CapHeight", Object::Real(scale(font.cap_height))),
                    (
                        b"StemV",
                        Object::Integer(if font.weight >= 600 { 140 } else { 80 }),
                    ),
                ];
                let mut widths = Vec::new();
                for &glyph in &glyphs {
                    widths.push(Object::Integer(i64::from(glyph)));
                    widths.push(Object::Array(vec![Object::Real(
                        font.to_thousandths(f64::from(font.advance(glyph))),
                    )]));
                }
                let cmap = to_unicode(&e.used);
                let font_name = subset_name(&font.family, &glyphs);
                (
                    entry.number,
                    program,
                    descriptor_fields,
                    widths,
                    cmap,
                    truetype,
                    font_name,
                )
            };
            let mut file_dict = vec![(&b"Filter"[..], name(b"FlateDecode"))];
            if truetype {
                file_dict.push((b"Length1", Object::Integer(program.len() as i64)));
            } else {
                file_dict.push((b"Subtype", name(b"CIDFontType0C")));
            }
            let file = self.add_stream(Stream::owned(dict(file_dict), flate(&program)));
            let mut descriptor = vec![
                (&b"Type"[..], name(b"FontDescriptor")),
                (b"FontName", name(font_name.as_bytes())),
            ];
            descriptor.extend(descriptor_fields);
            descriptor.push((
                if truetype { b"FontFile2" } else { b"FontFile3" },
                Object::Reference(file, 0),
            ));
            let descriptor = self.add(Object::Dictionary(dict(descriptor)));
            let mut cid = vec![
                (&b"Type"[..], name(b"Font")),
                (
                    b"Subtype",
                    name(if truetype {
                        b"CIDFontType2"
                    } else {
                        b"CIDFontType0"
                    }),
                ),
                (b"BaseFont", name(font_name.as_bytes())),
                (
                    b"CIDSystemInfo",
                    Object::Dictionary(dict(vec![
                        (b"Registry", Object::String(b"Adobe".to_vec())),
                        (b"Ordering", Object::String(b"Identity".to_vec())),
                        (b"Supplement", Object::Integer(0)),
                    ])),
                ),
                (b"FontDescriptor", Object::Reference(descriptor, 0)),
                (b"DW", Object::Integer(1000)),
                (b"W", Object::Array(widths)),
            ];
            if truetype {
                cid.push((b"CIDToGIDMap", name(b"Identity")));
            }
            let cid = self.add(Object::Dictionary(dict(cid)));
            let to_unicode = self.add_stream(Stream::owned(
                dict(vec![(b"Filter", name(b"FlateDecode"))]),
                flate(&cmap),
            ));
            self.set(
                number,
                Object::Dictionary(dict(vec![
                    (b"Type", name(b"Font")),
                    (b"Subtype", name(b"Type0")),
                    (b"BaseFont", name(font_name.as_bytes())),
                    (b"Encoding", name(b"Identity-H")),
                    (
                        b"DescendantFonts",
                        Object::Array(vec![Object::Reference(cid, 0)]),
                    ),
                    (b"ToUnicode", Object::Reference(to_unicode, 0)),
                ])),
            );
        }
        Ok(())
    }
}

fn hex4(out: &mut Vec<u8>, value: u16) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    for shift in [12, 8, 4, 0] {
        out.push(HEX[((value >> shift) & 15) as usize]);
    }
}

/// A ToUnicode CMap from glyph ids (the codes, with Identity-H) to text.
fn to_unicode(used: &BTreeMap<u16, char>) -> Vec<u8> {
    let mut out = b"/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n/CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n/CMapName /Adobe-Identity-UCS def\n/CMapType 2 def\n1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n".to_vec();
    let entries: Vec<(&u16, &char)> = used.iter().collect();
    for chunk in entries.chunks(100) {
        write_integer(&mut out, chunk.len() as i64);
        out.extend_from_slice(b" beginbfchar\n");
        for (glyph, text) in chunk {
            out.push(b'<');
            hex4(&mut out, **glyph);
            out.extend_from_slice(b"> <");
            let mut units = [0u16; 2];
            for unit in text.encode_utf16(&mut units) {
                hex4(&mut out, *unit);
            }
            out.extend_from_slice(b">\n");
        }
        out.extend_from_slice(b"endbfchar\n");
    }
    out.extend_from_slice(b"endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n");
    out
}

/// A subset's name: six capitals derived from its glyphs, a plus, the
/// family without spaces (the convention Sublime's writer follows too).
fn subset_name(family: &str, glyphs: &BTreeSet<u16>) -> String {
    let mut hash: u32 = 2_166_136_261;
    for glyph in glyphs {
        for byte in glyph.to_be_bytes() {
            hash = (hash ^ u32::from(byte)).wrapping_mul(16_777_619);
        }
    }
    let mut tag = String::new();
    for _ in 0..6 {
        tag.push((b'A' + (hash % 26) as u8) as char);
        hash /= 26;
    }
    let family: String = family.chars().filter(char::is_ascii_alphanumeric).collect();
    let family = if family.is_empty() {
        "Font".to_string()
    } else {
        family
    };
    tag + "+" + &family
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standard_metrics_match_the_afm_tables() {
        // Helvetica "Hello": H 722 e 556 l 222 l 222 o 556.
        let f = StandardFont::Helvetica;
        let width: f64 = "Hello".chars().map(|c| f.width(c)).sum();
        assert_eq!(width, 2278.0);
        assert_eq!(StandardFont::Courier.width('W'), 600.0);
        assert_eq!(StandardFont::ZapfDingbats.width('✔'), 846.0);
        assert_eq!(f.code('€'), Some(0x80));
        assert_eq!(f.code('é'), Some(0xE9));
        assert_eq!(f.code('日'), None);
    }
}
