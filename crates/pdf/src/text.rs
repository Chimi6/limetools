//! Text extraction with positions: every glyph a page shows (through its
//! form XObjects too), in content order, with its text and its box on the
//! page, and the page's text with spaces and line breaks put where the
//! gaps between glyphs say.

use std::collections::HashSet;

use crate::Error;
use crate::content;
use crate::cos::Dictionary;
use crate::doc::Document;
use crate::geom::{Matrix, Quad};
use crate::interp::{self, Event, Fonts};

/// A glyph of a page's text.
#[derive(Debug, Clone, PartialEq)]
pub struct TextGlyph {
    /// Where its text is in `PageText::text`, in UTF-16 units (as
    /// JavaScript strings count) and in bytes.
    pub start: u32,
    pub len: u32,
    /// Its box in default user space (points, y up): baseline start,
    /// baseline end, top end, top start.
    pub quad: Quad,
    /// Invisible text (render mode 3, as OCR layers are).
    pub invisible: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct PageText {
    pub text: String,
    pub glyphs: Vec<TextGlyph>,
}

/// Forms are entered this deep at most.
pub(crate) const FORM_DEPTH: usize = 12;

impl Document {
    /// The text of page `index` with each glyph's position.
    pub fn page_text(&mut self, index: usize) -> Result<PageText, Error> {
        let page = self.page_number(index)?;
        let dict = self.dict(page).cloned().unwrap_or_default();
        let resources = interp::resources_of(self, &dict);
        let data = interp::page_content(self, page).unwrap_or_default();
        let mut fonts = Fonts::default();
        let mut raw: Vec<(String, Quad, bool, f64)> = Vec::new();
        let mut visiting = HashSet::new();
        self.collect_text(
            &data,
            &resources,
            crate::geom::IDENTITY,
            &mut fonts,
            &mut raw,
            &mut visiting,
            0,
        );
        Ok(assemble(raw))
    }

    #[allow(clippy::too_many_arguments)]
    fn collect_text(
        &mut self,
        data: &[u8],
        resources: &Dictionary,
        ctm: Matrix,
        fonts: &mut Fonts,
        out: &mut Vec<(String, Quad, bool, f64)>,
        visiting: &mut HashSet<u32>,
        depth: usize,
    ) {
        let ops = content::parse(data);
        let events = interp::run(self, fonts, &ops, resources, ctm);
        for event in events {
            match event {
                Event::Text {
                    glyphs, invisible, ..
                } => {
                    for g in glyphs {
                        out.push((g.text, g.quad, invisible, g.size));
                    }
                }
                Event::Form { number, matrix, .. } => {
                    if depth >= FORM_DEPTH || !visiting.insert(number) {
                        continue;
                    }
                    let Some(stream) = self.stream(number).cloned() else {
                        visiting.remove(&number);
                        continue;
                    };
                    let form_resources = match stream.dict.get(b"Resources") {
                        Some(_) => interp::resources_of(self, &stream.dict),
                        None => resources.clone(),
                    };
                    if let Ok(data) = stream.decoded() {
                        self.collect_text(
                            &data,
                            &form_resources,
                            matrix,
                            fonts,
                            out,
                            visiting,
                            depth + 1,
                        );
                    }
                    visiting.remove(&number);
                }
                _ => {}
            }
        }
    }
}

impl PageText {
    /// Every occurrence of `term`, case and white space ignored (so a
    /// name broken across lines or spaced out is found), as the indexes
    /// of the glyphs each takes.
    pub fn find(&self, term: &str) -> Vec<Vec<usize>> {
        let wanted: Vec<char> = term
            .chars()
            .filter(|c| !c.is_whitespace())
            .flat_map(char::to_lowercase)
            .collect();
        if wanted.is_empty() {
            return Vec::new();
        }
        // The text's characters (white space dropped) and their glyphs.
        let units: Vec<u16> = self.text.encode_utf16().collect();
        let mut chars: Vec<char> = Vec::new();
        let mut owner: Vec<usize> = Vec::new();
        for (i, g) in self.glyphs.iter().enumerate() {
            let s = (g.start as usize).min(units.len());
            let e = (s + g.len as usize).min(units.len());
            for c in
                char::decode_utf16(units[s..e].iter().copied()).map(|c| c.unwrap_or('\u{fffd}'))
            {
                if c.is_whitespace() {
                    continue;
                }
                for l in c.to_lowercase() {
                    chars.push(l);
                    owner.push(i);
                }
            }
        }
        let mut out = Vec::new();
        let mut at = 0;
        while at + wanted.len() <= chars.len() {
            if chars[at..at + wanted.len()] == wanted[..] {
                let mut hit: Vec<usize> = owner[at..at + wanted.len()].to_vec();
                hit.dedup();
                out.push(hit);
                at += wanted.len();
            } else {
                at += 1;
            }
        }
        out
    }

    /// Boxes (default user space) covering glyphs, grown by `pad`: one
    /// per run of glyphs on the same upright line, one per glyph
    /// otherwise.
    pub fn boxes(&self, glyphs: &[usize], pad: f64) -> Vec<crate::geom::Rect> {
        let mut out: Vec<crate::geom::Rect> = Vec::new();
        let mut last: Option<f64> = None;
        for &i in glyphs {
            let q = self.glyphs[i].quad;
            let b = crate::geom::quad_bounds(&q).grow(pad);
            let upright = (q[0][1] - q[1][1]).abs() < 1e-3;
            match (out.last_mut(), last) {
                (Some(prev), Some(y))
                    if upright && (q[0][1] - y).abs() < 1e-3 && b.x0 <= prev.x1 + (b.y1 - b.y0) =>
                {
                    prev.x0 = prev.x0.min(b.x0);
                    prev.x1 = prev.x1.max(b.x1);
                    prev.y0 = prev.y0.min(b.y0);
                    prev.y1 = prev.y1.max(b.y1);
                }
                _ => out.push(b),
            }
            last = upright.then_some(q[0][1]);
        }
        out
    }
}

/// Joins glyphs into text: a line break where the next glyph is off the
/// line, a space where it is further along than a fifth of the font
/// size and neither side is a space already.
fn assemble(raw: Vec<(String, Quad, bool, f64)>) -> PageText {
    let mut out = PageText::default();
    let mut units = 0u32;
    let mut previous: Option<(Quad, f64, bool)> = None;
    for (text, quad, invisible, size) in raw {
        if let Some((p, psize, ends_space)) = previous {
            let along = [p[1][0] - p[0][0], p[1][1] - p[0][1]];
            let up = [p[3][0] - p[0][0], p[3][1] - p[0][1]];
            let la = (along[0] * along[0] + along[1] * along[1]).sqrt();
            let lu = (up[0] * up[0] + up[1] * up[1]).sqrt();
            let em = psize.max(size).max(1e-6);
            let d = [quad[0][0] - p[1][0], quad[0][1] - p[1][1]];
            let (dx, dy) = if la > 1e-9 && lu > 1e-9 {
                (
                    (d[0] * along[0] + d[1] * along[1]) / la,
                    (d[0] * up[0] + d[1] * up[1]) / lu,
                )
            } else {
                (d[0], d[1])
            };
            let starts_space = text.starts_with(char::is_whitespace);
            let separator = if dy.abs() > em * 0.6 || dx < -em * 2.0 {
                Some('\n')
            } else if dx > em * 0.13 && !ends_space && !starts_space {
                Some(' ')
            } else {
                None
            };
            if let Some(c) = separator {
                out.text.push(c);
                units += 1;
            }
        }
        let len: u32 = text.encode_utf16().count() as u32;
        out.glyphs.push(TextGlyph {
            start: units,
            len,
            quad,
            invisible,
        });
        units += len;
        let ends_space = text.ends_with(char::is_whitespace)
            || (text.is_empty() && previous.is_some_and(|p| p.2));
        out.text.push_str(&text);
        previous = Some((quad, size, ends_space));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{SaveOptions, StandardFont};

    #[test]
    fn drawn_text_comes_back_in_place() {
        let mut doc = Document::new();
        let page = doc.insert_page(0, 300.0, 200.0);
        let font = doc.standard_font(StandardFont::Helvetica);
        doc.draw_text(
            page,
            "Hello world",
            font,
            20.0,
            10.0,
            100.0,
            0.0,
            crate::Color::BLACK,
            1.0,
        )
        .unwrap();
        doc.draw_text(
            page,
            "Second",
            font,
            10.0,
            10.0,
            50.0,
            0.0,
            crate::Color::BLACK,
            1.0,
        )
        .unwrap();
        let bytes = doc.save(&SaveOptions::default()).unwrap();
        let mut doc = Document::open(bytes, "").unwrap();
        let t = doc.page_text(0).unwrap();
        assert_eq!(t.text, "Hello world\nSecond");
        let h = &t.glyphs[0];
        assert!((h.quad[0][0] - 10.0).abs() < 0.01, "{:?}", h.quad);
        // Helvetica H is 722/1000 wide.
        assert!((h.quad[1][0] - 10.0 - 14.44).abs() < 0.01, "{:?}", h.quad);
        assert!(h.quad[0][1] < 100.0 && h.quad[3][1] > 110.0);
    }
}
