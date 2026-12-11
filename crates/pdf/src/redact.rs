//! True redaction: what lies under a box is taken out of the file, not
//! covered.
//!
//! For each page with boxes (rectangles in default user space):
//!
//! - **Text.** Every glyph whose box (shrunk by 15% on each side, so a
//!   box drawn around a word does not catch its neighbours' edges) meets a
//!   box is removed from its `Tj`/`TJ`/`'`/`"` operator, and an adjustment
//!   of exactly its advance (font size, character and word spacing and
//!   horizontal scaling counted) takes its place, so the rest of the line
//!   stays where it was and stays selectable text. Marked content around
//!   removed glyphs loses its `/ActualText`, `/Alt` and `/E`.
//! - **Paths** inside a box are removed (with their construction), or with
//!   `paths: Touched` every path that meets one; clipping paths are kept
//!   as clips.
//! - **Images** under a box have those pixels set to black (decoded, then
//!   stored again: Flate with predictors, or JPEG at quality 92 for a JPEG)
//!   in a new copy used by this placement only; an image inside a box is
//!   removed. Soft masks are blanked under the box too. Inline images
//!   likewise.
//! - **Form XObjects** that meet a box are redacted recursively into a
//!   copy for this placement.
//! - **Annotations** (links, widgets, comments) that meet a box are
//!   removed, and their form fields with them; the page's thumbnail,
//!   piece info and metadata stream are dropped.
//! - The page is clipped to everything outside the boxes (so a shading or
//!   a partly covered path cannot paint inside them) and the boxes are
//!   painted.
//!
//! A page the interpreter cannot vouch for (an image it cannot decode
//! under a box, text in a font whose codes or widths it had to guess near
//! a box, a tiling pattern holding text under a box, a font size of zero,
//! forms nested too deep) is left untouched and reported, so the caller
//! can flatten that page to an image instead.
//!
//! Studied: MuPDF's `pdf-redact.c` (glyph removal by `TJ` adjustment,
//! image pixel blanking, line art options), iText pdfSweep (cleaning by
//! region, path clipping), PDFBox (content stream rewriting), qpdf (the
//! object model it all rewrites). Unlike MuPDF, partly covered paths and
//! shadings are clipped rather than left whole, and the boxes' union is
//! clipped exactly (overlapping boxes included).

use std::collections::HashSet;

use crate::Error;
use crate::content::{self, Op, expand_inline};
use crate::cos::{Dictionary, Object, dict_get, dict_remove, dict_set, name};
use crate::doc::{Document, Stream};
use crate::draw::Color;
use crate::geom::{
    Matrix, Rect, apply, disjoint_union, inset, invert, quad_bounds, quad_meets_rect, quad_of,
};
use crate::interp::{self, Event, Fonts};
use crate::jpeg;
use crate::raster;
use crate::text::FORM_DEPTH;

/// What to do with paths that meet a box.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathMode {
    /// Remove paths entirely inside a box; clip the rest (default).
    Covered,
    /// Remove every path that meets a box.
    Touched,
}

/// What to do with images that meet a box.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageMode {
    /// Black out the pixels under the box (default).
    Pixels,
    /// Remove the whole image.
    Remove,
}

#[derive(Debug, Clone)]
pub struct RedactOptions {
    /// The boxes' colour; None leaves them unpainted (the content is
    /// still removed).
    pub fill: Option<Color>,
    pub paths: PathMode,
    pub images: ImageMode,
    /// Remove annotations that meet a box (default true).
    pub annotations: bool,
}

impl Default for RedactOptions {
    fn default() -> Self {
        RedactOptions {
            fill: Some(Color::BLACK),
            paths: PathMode::Covered,
            images: ImageMode::Pixels,
            annotations: true,
        }
    }
}

/// What redacting a page did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RedactReport {
    pub glyphs: usize,
    pub images: usize,
    pub paths: usize,
    pub annotations: usize,
    pub forms: usize,
    /// Why the page was left alone and should be flattened instead.
    pub flatten: Option<String>,
}

/// The share of a glyph box's width (advance) and height left out on
/// each side when testing it against a box: a box must reach well into a
/// glyph to take it, so one drawn snugly around a word (with a point of
/// padding) leaves the narrow comma or space next to it.
pub const GLYPH_INSET: (f64, f64) = (0.3, 0.15);

struct Ctx<'a> {
    regions: &'a [Rect],
    options: &'a RedactOptions,
    report: RedactReport,
    fonts: Fonts,
    visiting: HashSet<u32>,
}

type Unsafe = String;

impl Document {
    /// Redacts page `index` under `regions` (default user space). A page
    /// that cannot be redacted safely is left as it was, with the reason
    /// in the report's `flatten`.
    pub fn redact_page(
        &mut self,
        index: usize,
        regions: &[Rect],
        options: &RedactOptions,
    ) -> Result<RedactReport, Error> {
        let page = self.page_number(index)?;
        let regions: Vec<Rect> = regions.iter().filter(|r| !r.is_empty()).copied().collect();
        if regions.is_empty() {
            return Ok(RedactReport::default());
        }
        self.finish_fonts()?;
        let page_dict = self.dict(page).cloned().unwrap_or_default();
        let mut resources = interp::resources_of(self, &page_dict);
        let data = interp::page_content(self, page).unwrap_or_default();
        let ops = content::parse(&data);
        let mut ctx = Ctx {
            regions: &regions,
            options,
            report: RedactReport::default(),
            fonts: Fonts::default(),
            visiting: HashSet::new(),
        };
        let rewritten = match self.rewrite(&mut ctx, &ops, &mut resources, crate::geom::IDENTITY, 0)
        {
            Ok(r) => r,
            Err(reason) => {
                return Ok(RedactReport {
                    flatten: Some(reason),
                    ..RedactReport::default()
                });
            }
        };
        let ops = rewritten.unwrap_or(ops);
        prune_xobjects(self, &mut resources, &ops);

        // The new content: clipped outside the boxes, then the boxes.
        let union = disjoint_union(&regions);
        let mut out = Vec::with_capacity(data.len() + 256);
        out.extend_from_slice(b"q\n-100000 -100000 200000 200000 re\n");
        for r in &union {
            push_rect(&mut out, r);
        }
        out.extend_from_slice(b"W* n\n");
        out.extend_from_slice(&content::write(&balance(ops)));
        out.extend_from_slice(b"Q\n");
        if let Some(c) = options.fill {
            out.extend_from_slice(b"q\n");
            for v in [c.r, c.g, c.b] {
                crate::cos::write::write_real(&mut out, v);
                out.push(b' ');
            }
            out.extend_from_slice(b"rg\n");
            for r in &union {
                push_rect(&mut out, r);
            }
            out.extend_from_slice(b"f\nQ\n");
        }
        let stream = self.add_stream(Stream::owned(Dictionary::default(), out));

        // Annotations under a box, with their fields.
        let mut removed = HashSet::new();
        let mut kept = Vec::new();
        if let Some(annots) = page_dict.get(b"Annots") {
            let items = match self.resolve(annots) {
                Object::Array(a) => a,
                _ => Vec::new(),
            };
            for item in items {
                let d = match self.resolve(&item) {
                    Object::Dictionary(d) => d,
                    _ => continue,
                };
                let rect = match d.get(b"Rect").map(|r| self.resolve(r)) {
                    Some(Object::Array(v)) if v.len() == 4 => {
                        let v: Vec<f64> = v
                            .iter()
                            .map(|o| self.resolve(o).as_number().unwrap_or(0.0))
                            .collect();
                        Some(Rect::new(v[0], v[1], v[2], v[3]))
                    }
                    _ => None,
                };
                let hit = options.annotations
                    && rect.is_some_and(|r| regions.iter().any(|g| g.intersects(&r.grow(0.01))));
                if hit {
                    ctx.report.annotations += 1;
                    if let Object::Reference(n, _) = item {
                        removed.insert(n);
                    }
                } else {
                    kept.push(item);
                }
            }
        }
        if !removed.is_empty() {
            self.remove_fields(&removed);
        }

        let page_mut = self.dict_mut(page).ok_or(Error::NoPage(index))?;
        dict_set(page_mut, b"Contents", Object::Reference(stream, 0));
        dict_set(page_mut, b"Resources", Object::Dictionary(resources));
        if page_dict.get(b"Annots").is_some() {
            if kept.is_empty() {
                dict_remove(page_mut, b"Annots");
            } else {
                dict_set(page_mut, b"Annots", Object::Array(kept));
            }
        }
        for key in [&b"Thumb"[..], b"PieceInfo", b"Metadata"] {
            dict_remove(page_mut, key);
        }
        self.overlays.remove(&page);
        self.own_resources.insert(page);
        Ok(ctx.report)
    }

    /// Drops removed widgets from the form's field tree.
    fn remove_fields(&mut self, removed: &HashSet<u32>) {
        let Some(catalog) = self.catalog_number() else {
            return;
        };
        let Some(acro) = self.dict(catalog).and_then(|c| c.get(b"AcroForm")).cloned() else {
            return;
        };
        let mut acro_dict = match self.resolve(&acro) {
            Object::Dictionary(d) => d,
            _ => return,
        };
        let fields = match acro_dict.get(b"Fields").map(|f| self.resolve(f)) {
            Some(Object::Array(f)) => f,
            _ => return,
        };
        let kept = self.prune_fields(fields, removed, 0);
        dict_set(&mut acro_dict, b"Fields", Object::Array(kept));
        match acro {
            Object::Reference(n, _) => {
                if let Some(d) = self.dict_mut(n) {
                    *d = acro_dict;
                }
            }
            _ => {
                if let Some(c) = self.dict_mut(catalog) {
                    dict_set(c, b"AcroForm", Object::Dictionary(acro_dict));
                }
            }
        }
    }

    fn prune_fields(
        &mut self,
        items: Vec<Object>,
        removed: &HashSet<u32>,
        depth: u32,
    ) -> Vec<Object> {
        let mut out = Vec::new();
        for item in items {
            let Object::Reference(n, _) = item else {
                out.push(item);
                continue;
            };
            if removed.contains(&n) {
                continue;
            }
            if depth < 32
                && let Some(kids) = self.dict(n).and_then(|d| d.get(b"Kids")).cloned()
            {
                let kids = match self.resolve(&kids) {
                    Object::Array(k) => k,
                    _ => Vec::new(),
                };
                let before = kids.len();
                let kept = self.prune_fields(kids, removed, depth + 1);
                if before > 0 && kept.is_empty() {
                    continue;
                }
                if kept.len() != before
                    && let Some(d) = self.dict_mut(n)
                {
                    dict_set(d, b"Kids", Object::Array(kept));
                }
            }
            out.push(item);
        }
        out
    }

    /// Rewrites one content stream; None when nothing in it changes.
    fn rewrite(
        &mut self,
        ctx: &mut Ctx<'_>,
        ops: &[Op],
        resources: &mut Dictionary,
        ctm: Matrix,
        depth: usize,
    ) -> Result<Option<Vec<Op>>, Unsafe> {
        let events = interp::run(self, &mut ctx.fonts, ops, resources, ctm);
        let regions = ctx.regions;
        let mut replace: Vec<Option<Vec<Op>>> = vec![None; ops.len()];
        let mut dirty_marks: HashSet<usize> = HashSet::new();
        for event in events {
            match event {
                Event::Text {
                    op,
                    glyphs,
                    exact,
                    font,
                    marks,
                    ..
                } => {
                    if !font {
                        return Err("text in a font that is missing".into());
                    }
                    if !exact {
                        // Positions are estimates: refuse if any glyph is
                        // anywhere near a box.
                        let near = glyphs.iter().any(|g| {
                            let b = quad_bounds(&g.quad).grow(g.size * 2.0 + 2.0);
                            regions.iter().any(|r| r.intersects(&b))
                        });
                        if near {
                            return Err("text in a font whose metrics are not known".into());
                        }
                        continue;
                    }
                    let remove: Vec<bool> = glyphs
                        .iter()
                        .map(|g| {
                            let q = inset(&g.quad, GLYPH_INSET.0, GLYPH_INSET.1);
                            regions.iter().any(|r| quad_meets_rect(&q, r))
                        })
                        .collect();
                    let count = remove.iter().filter(|&&r| r).count();
                    if count == 0 {
                        continue;
                    }
                    if glyphs
                        .iter()
                        .zip(&remove)
                        .any(|(g, &r)| r && !g.shift.is_finite())
                    {
                        return Err("text at font size zero".into());
                    }
                    ctx.report.glyphs += count;
                    dirty_marks.extend(marks);
                    replace[op] = Some(rewrite_text(&ops[op], &glyphs, &remove));
                }
                Event::Paint {
                    op,
                    start,
                    bounds,
                    clip,
                    pattern,
                    none,
                } => {
                    if bounds.is_empty() && !(bounds.x0 == bounds.x1 || bounds.y0 == bounds.y1) {
                        continue;
                    }
                    let touches = regions.iter().any(|r| r.intersects(&bounds.grow(1e-6)));
                    if !touches {
                        continue;
                    }
                    if let Some(p) = &pattern
                        && self.pattern_has_content(resources, p)
                    {
                        return Err("a pattern holding text or images".into());
                    }
                    let covered = regions.iter().any(|r| r.contains(&bounds));
                    let remove = !none && (covered || ctx.options.paths == PathMode::Touched);
                    if !remove {
                        continue;
                    }
                    ctx.report.paths += 1;
                    if clip {
                        replace[op] = Some(vec![Op::new(b"n", Vec::new())]);
                    } else {
                        for (i, o) in ops.iter().enumerate().take(op + 1).skip(start) {
                            if matches!(
                                o.operator.as_slice(),
                                b"m" | b"l" | b"c" | b"v" | b"y" | b"re" | b"h"
                            ) || i == op
                            {
                                replace[i] = Some(Vec::new());
                            }
                        }
                    }
                }
                Event::Image {
                    op,
                    name: image_name,
                    number,
                    matrix,
                } => {
                    let quad = quad_of(&matrix, 0.0, 0.0, 1.0, 1.0);
                    if !regions.iter().any(|r| quad_meets_rect(&quad, r)) {
                        continue;
                    }
                    let bounds = quad_bounds(&quad);
                    ctx.report.images += 1;
                    if ctx.options.images == ImageMode::Remove
                        || regions.iter().any(|r| r.contains(&bounds))
                    {
                        replace[op] = Some(Vec::new());
                        continue;
                    }
                    let Some(inverse) = invert(&matrix) else {
                        replace[op] = Some(Vec::new());
                        continue;
                    };
                    match (image_name, number) {
                        (Some(_), Some(number)) => {
                            let new = self.blank_image(number, &inverse, regions)?;
                            let key = add_xobject(self, resources, new);
                            replace[op] = Some(vec![Op::new(b"Do", vec![Object::Name(key)])]);
                        }
                        _ => {
                            let mut new_op = ops[op].clone();
                            self.blank_inline(&mut new_op, resources, &inverse, regions)?;
                            replace[op] = Some(vec![new_op]);
                        }
                    }
                }
                Event::Form {
                    op, number, matrix, ..
                } => {
                    let Some(stream) = self.stream(number).cloned() else {
                        continue;
                    };
                    let bbox = match stream.dict.get(b"BBox").map(|b| self.resolve(b)) {
                        Some(Object::Array(v)) if v.len() == 4 => {
                            let v: Vec<f64> =
                                v.iter().map(|o| o.as_number().unwrap_or(0.0)).collect();
                            Some(Rect::new(v[0], v[1], v[2], v[3]).transform(&matrix))
                        }
                        _ => None,
                    };
                    if bbox.is_some_and(|b| !regions.iter().any(|r| r.intersects(&b))) {
                        continue;
                    }
                    if depth >= FORM_DEPTH {
                        return Err("forms nested too deeply".into());
                    }
                    if !ctx.visiting.insert(number) {
                        return Err("a form that contains itself".into());
                    }
                    let data = stream
                        .decoded()
                        .map_err(|_| "a form whose content cannot be read".to_string())?;
                    let mut form_resources = match stream.dict.get(b"Resources") {
                        Some(_) => interp::resources_of(self, &stream.dict),
                        None => resources.clone(),
                    };
                    let form_ops = content::parse(&data);
                    let result =
                        self.rewrite(ctx, &form_ops, &mut form_resources, matrix, depth + 1);
                    ctx.visiting.remove(&number);
                    let Some(new_ops) = result? else {
                        continue;
                    };
                    prune_xobjects(self, &mut form_resources, &new_ops);
                    let mut d = stream.dict.clone();
                    for key in [&b"Filter"[..], b"DecodeParms", b"Length"] {
                        dict_remove(&mut d, key);
                    }
                    dict_set(&mut d, b"Resources", Object::Dictionary(form_resources));
                    let new = self.add_stream(Stream::owned(d, content::write(&balance(new_ops))));
                    ctx.report.forms += 1;
                    let key = add_xobject(self, resources, new);
                    replace[op] = Some(vec![Op::new(b"Do", vec![Object::Name(key)])]);
                }
                Event::Shade => {}
            }
        }
        for m in dirty_marks {
            if replace[m].is_some() {
                continue;
            }
            let mut op = ops[m].clone();
            let mut changed = false;
            for operand in op.operands.iter_mut() {
                if let Object::Dictionary(d) = operand {
                    for key in [&b"ActualText"[..], b"Alt", b"E"] {
                        changed |= dict_remove(d, key).is_some();
                    }
                }
            }
            if changed {
                replace[m] = Some(vec![op]);
            }
        }
        if replace.iter().all(Option::is_none) {
            return Ok(None);
        }
        let mut out = Vec::with_capacity(ops.len());
        for (op, r) in ops.iter().zip(replace) {
            match r {
                Some(list) => out.extend(list),
                None => out.push(op.clone()),
            }
        }
        Ok(Some(out))
    }

    /// Whether a tiling pattern's cell draws text or images.
    fn pattern_has_content(&mut self, resources: &Dictionary, pattern: &[u8]) -> bool {
        let patterns = match resources.get(b"Pattern").map(|p| self.resolve(p)) {
            Some(Object::Dictionary(d)) => d,
            _ => return false,
        };
        let Some(Object::Reference(n, _)) = patterns.get(pattern).cloned() else {
            return false;
        };
        let Some(data) = self.stream(n).and_then(|s| s.decoded().ok()) else {
            return true;
        };
        content::parse(&data).iter().any(|o| {
            matches!(
                o.operator.as_slice(),
                b"Tj" | b"TJ" | b"'" | b"\"" | b"Do" | b"BI"
            )
        })
    }

    /// A copy of image `number` with the pixels under `regions` blacked
    /// out (`inverse` maps the page to its unit square).
    fn blank_image(
        &mut self,
        number: u32,
        inverse: &Matrix,
        regions: &[Rect],
    ) -> Result<u32, Unsafe> {
        let stream = self
            .stream(number)
            .cloned()
            .ok_or_else(|| "an image that is missing".to_string())?;
        let mut d = stream.dict.clone();
        let raw = stream.raw().into_owned();
        // A JPEG has its blocks under the boxes blanked and every other
        // block kept exactly; anything else is decoded and stored again.
        let data = match blank_jpeg(&d, &raw, inverse, regions) {
            Some(jpeg) => {
                dict_set(&mut d, b"Filter", name(b"DCTDecode"));
                dict_remove(&mut d, b"DecodeParms");
                jpeg
            }
            None => {
                let mut image = raster::decode(self, &d, &raw)
                    .map_err(|why| format!("an image under a box ({why})"))?;
                let decode = decode_array(&d);
                let value = raster::black(&image, decode.as_deref());
                for (x0, y0, x1, y1) in pixel_boxes(inverse, regions, image.width, image.height) {
                    image.fill(x0, y0, x1, y1, &value);
                }
                if image.from_jpeg {
                    raster::encode_jpeg(&image, &mut d, 92)
                        .ok_or_else(|| "a JPEG that cannot be written again".to_string())?
                } else {
                    raster::encode_flate(&image, &mut d, sublime::io::deflate::Level::Default)
                }
            }
        };
        // Its soft mask, blanked to opaque under the boxes.
        if let Some(Object::Reference(m, _)) = d.get(b"SMask").cloned()
            && let Some(mask_stream) = self.stream(m).cloned()
        {
            let mut md = mask_stream.dict.clone();
            let mraw = mask_stream.raw().into_owned();
            let mut mask = raster::decode(self, &md, &mraw)
                .map_err(|why| format!("an image's soft mask ({why})"))?;
            let full = ((1u32 << mask.bpc) - 1) as u8;
            for (x0, y0, x1, y1) in pixel_boxes(inverse, regions, mask.width, mask.height) {
                mask.fill(x0, y0, x1, y1, &[full]);
            }
            let data = raster::encode_flate(&mask, &mut md, sublime::io::deflate::Level::Default);
            let new_mask = self.add_stream(Stream::owned(md, data));
            dict_set(&mut d, b"SMask", Object::Reference(new_mask, 0));
        }
        dict_remove(&mut d, b"Length");
        Ok(self.add_stream(Stream::owned(d, data)))
    }

    fn blank_inline(
        &mut self,
        op: &mut Op,
        resources: &Dictionary,
        inverse: &Matrix,
        regions: &[Rect],
    ) -> Result<(), Unsafe> {
        let Some(inline) = op.inline.as_mut() else {
            return Ok(());
        };
        let mut full = expand_inline(&inline.dict);
        // A colour space named in the resources.
        if let Some(Object::Name(n)) = full.get(b"ColorSpace").cloned()
            && !matches!(n.as_slice(), b"DeviceGray" | b"DeviceRGB" | b"DeviceCMYK")
        {
            let spaces = match resources.get(b"ColorSpace").map(|c| self.resolve(c)) {
                Some(Object::Dictionary(d)) => d,
                _ => Dictionary::default(),
            };
            if let Some(cs) = spaces.get(&n) {
                let cs = self.resolve(cs);
                dict_set(&mut full, b"ColorSpace", cs);
            }
        }
        if let Some(jpeg) = blank_jpeg(&full, &inline.data, inverse, regions) {
            let mut out = Dictionary::default();
            for (k, v) in &inline.dict.0 {
                if !matches!(
                    k.as_slice(),
                    b"F" | b"Filter" | b"DP" | b"DecodeParms" | b"L" | b"Length"
                ) {
                    out.0.push((k.clone(), v.clone()));
                }
            }
            out.0.push((b"F".to_vec(), name(b"DCT")));
            inline.dict = out;
            inline.data = jpeg;
            return Ok(());
        }
        let mut image = raster::decode(self, &full, &inline.data)
            .map_err(|why| format!("an inline image under a box ({why})"))?;
        let value = raster::black(&image, decode_array(&full).as_deref());
        for (x0, y0, x1, y1) in pixel_boxes(inverse, regions, image.width, image.height) {
            image.fill(x0, y0, x1, y1, &value);
        }
        let mut d = Dictionary::default();
        let data = raster::encode_flate(&image, &mut d, sublime::io::deflate::Level::Default);
        let mut out = Dictionary::default();
        for (k, v) in &inline.dict.0 {
            if !matches!(
                k.as_slice(),
                b"F" | b"Filter"
                    | b"DP"
                    | b"DecodeParms"
                    | b"BPC"
                    | b"BitsPerComponent"
                    | b"L"
                    | b"Length"
                    | b"W"
                    | b"Width"
                    | b"H"
                    | b"Height"
            ) {
                out.0.push((k.clone(), v.clone()));
            }
        }
        for (k, v) in d.0 {
            let short: &[u8] = match k.as_slice() {
                b"Filter" => b"F",
                b"DecodeParms" => b"DP",
                b"BitsPerComponent" => b"BPC",
                b"Width" => b"W",
                b"Height" => b"H",
                b"ColorSpace" => b"CS",
                _ => continue,
            };
            let v = match (&v, short) {
                (Object::Name(n), b"F") if n == b"FlateDecode" => name(b"Fl"),
                (Object::Name(n), b"CS") if n == b"DeviceRGB" => name(b"RGB"),
                (Object::Name(n), b"CS") if n == b"DeviceGray" => name(b"G"),
                _ => v.clone(),
            };
            out.0.push((short.to_vec(), v));
        }
        inline.dict = out;
        inline.data = data;
        Ok(())
    }
}

/// A JPEG image with the 8x8 blocks under the regions blanked in the
/// DCT domain (nothing else changes); None when the image is not a JPEG
/// or its coding is not one the transcoder reads.
fn blank_jpeg(d: &Dictionary, raw: &[u8], inverse: &Matrix, regions: &[Rect]) -> Option<Vec<u8>> {
    if !raster::is_jpeg(d) {
        return None;
    }
    let data = if d
        .get(b"Filter")
        .is_some_and(|f| matches!(f, Object::Array(a) if a.len() > 1))
    {
        crate::cos::decode(d, raw).ok()?
    } else {
        raw.to_vec()
    };
    let mut c = jpeg::read(&data).ok()?;
    let int = |k: &[u8]| d.get(k).and_then(Object::as_integer).unwrap_or(0);
    if c.width as i64 != int(b"Width") || c.height as i64 != int(b"Height") {
        return None;
    }
    for (x0, y0, x1, y1) in pixel_boxes(inverse, regions, c.width, c.height) {
        c.blank(x0, y0, x1, y1);
    }
    Some(c.write())
}

fn decode_array(d: &Dictionary) -> Option<Vec<f64>> {
    match d.get(b"Decode") {
        Some(Object::Array(v)) => Some(v.iter().map(|o| o.as_number().unwrap_or(0.0)).collect()),
        _ => None,
    }
}

/// The pixel rectangles (columns x0..x1, rows y0..y1, row 0 at the top)
/// that the regions cover in an image placed by `inverse`'s inverse.
fn pixel_boxes(
    inverse: &Matrix,
    regions: &[Rect],
    width: usize,
    height: usize,
) -> Vec<(usize, usize, usize, usize)> {
    let mut out = Vec::new();
    for r in regions {
        let mut b = Rect::empty();
        for p in r.corners() {
            b.add(apply(inverse, p[0], p[1]));
        }
        let (u0, u1) = (b.x0.clamp(0.0, 1.0), b.x1.clamp(0.0, 1.0));
        let (v0, v1) = (b.y0.clamp(0.0, 1.0), b.y1.clamp(0.0, 1.0));
        if u1 <= u0 || v1 <= v0 {
            continue;
        }
        let x0 = (u0 * width as f64).floor() as usize;
        let x1 = (u1 * width as f64).ceil() as usize;
        let y0 = ((1.0 - v1) * height as f64).floor() as usize;
        let y1 = ((1.0 - v0) * height as f64).ceil() as usize;
        out.push((x0, y0, x1.min(width), y1.min(height)));
    }
    out
}

/// Rewrites a text-showing operator without the glyphs marked, each
/// replaced by the adjustment that moves the pen as far.
fn rewrite_text(op: &Op, glyphs: &[interp::Glyph], remove: &[bool]) -> Vec<Op> {
    let parts: Vec<Object> = match (op.operator.as_slice(), op.operands.last()) {
        (b"TJ", Some(Object::Array(items))) => items.clone(),
        (_, Some(s @ Object::String(_))) => vec![s.clone()],
        _ => Vec::new(),
    };
    let mut array: Vec<Object> = Vec::new();
    let mut pending = 0.0f64;
    let push_number = |array: &mut Vec<Object>, pending: &mut f64| {
        if pending.abs() > 1e-9 {
            array.push(crate::cos::number(round3(*pending)));
        }
        *pending = 0.0;
    };
    let mut gi = 0;
    for (element, part) in parts.iter().enumerate() {
        match part {
            Object::String(bytes) => {
                let mut kept: Vec<u8> = Vec::new();
                while gi < glyphs.len() && glyphs[gi].element == element {
                    let g = &glyphs[gi];
                    if remove[gi] {
                        if !kept.is_empty() {
                            push_number(&mut array, &mut pending);
                            array.push(Object::String(std::mem::take(&mut kept)));
                        }
                        pending += g.shift;
                    } else {
                        kept.extend_from_slice(&bytes[g.bytes.clone()]);
                    }
                    gi += 1;
                }
                if !kept.is_empty() {
                    push_number(&mut array, &mut pending);
                    array.push(Object::String(kept));
                }
            }
            other => pending += other.as_number().unwrap_or(0.0),
        }
    }
    push_number(&mut array, &mut pending);
    let tj = Op::new(b"TJ", vec![Object::Array(array)]);
    match op.operator.as_slice() {
        b"'" => vec![Op::new(b"T*", Vec::new()), tj],
        b"\"" => {
            let n = op.operands.len();
            let (aw, ac) = if n >= 3 {
                (op.operands[n - 3].clone(), op.operands[n - 2].clone())
            } else {
                (Object::Integer(0), Object::Integer(0))
            };
            vec![
                Op::new(b"Tw", vec![aw]),
                Op::new(b"Tc", vec![ac]),
                Op::new(b"T*", Vec::new()),
                tj,
            ]
        }
        _ => vec![tj],
    }
}

fn round3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

fn push_rect(out: &mut Vec<u8>, r: &Rect) {
    for v in [r.x0, r.y0, r.x1 - r.x0, r.y1 - r.y0] {
        crate::cos::write::write_real(out, v);
        out.push(b' ');
    }
    out.extend_from_slice(b"re\n");
}

/// Drops `Q`s with no `q` to match (viewers ignore them; here they would
/// end the clip early) and closes what is left open.
fn balance(ops: Vec<Op>) -> Vec<Op> {
    let mut depth = 0usize;
    let mut out = Vec::with_capacity(ops.len() + 2);
    for op in ops {
        match op.operator.as_slice() {
            b"q" => depth += 1,
            b"Q" => {
                if depth == 0 {
                    continue;
                }
                depth -= 1;
            }
            _ => {}
        }
        out.push(op);
    }
    for _ in 0..depth {
        out.push(Op::new(b"Q", Vec::new()));
    }
    out
}

/// A name for XObject `number` in `resources` (copied into it).
fn add_xobject(doc: &mut Document, resources: &mut Dictionary, number: u32) -> Vec<u8> {
    let mut xobjects = match resources.get(b"XObject").map(|x| doc.resolve(x)) {
        Some(Object::Dictionary(d)) => d,
        _ => Dictionary::default(),
    };
    let mut key = b"Rd".to_vec();
    crate::cos::write::write_integer(&mut key, i64::from(number));
    while dict_get(&xobjects, &key).is_some() {
        key.push(b'x');
    }
    xobjects.0.push((key.clone(), Object::Reference(number, 0)));
    dict_set(resources, b"XObject", Object::Dictionary(xobjects));
    key
}

/// Removes XObjects the content no longer draws, so the originals of
/// redacted images and forms are not written.
fn prune_xobjects(doc: &mut Document, resources: &mut Dictionary, ops: &[Op]) {
    let used: HashSet<Vec<u8>> = ops
        .iter()
        .filter(|o| o.is(b"Do"))
        .filter_map(|o| o.name().map(<[u8]>::to_vec))
        .collect();
    let Some(x) = resources.get(b"XObject").cloned() else {
        return;
    };
    let mut xobjects = match doc.resolve(&x) {
        Object::Dictionary(d) => d,
        _ => return,
    };
    let before = xobjects.0.len();
    xobjects.0.retain(|(k, _)| used.contains(k));
    if xobjects.0.len() != before || matches!(x, Object::Reference(..)) {
        dict_set(resources, b"XObject", Object::Dictionary(xobjects));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{SaveOptions, StandardFont};

    fn sample() -> Document {
        let mut doc = Document::new();
        let page = doc.insert_page(0, 400.0, 200.0);
        let font = doc.standard_font(StandardFont::Helvetica);
        doc.draw_text(
            page,
            "Name: John Smith, born 1970",
            font,
            12.0,
            20.0,
            100.0,
            0.0,
            Color::BLACK,
            1.0,
        )
        .unwrap();
        let bytes = doc.save(&SaveOptions::default()).unwrap();
        Document::open(bytes, "").unwrap()
    }

    #[test]
    fn removes_only_the_boxed_word_and_keeps_the_line() {
        let mut doc = sample();
        let before = doc.page_text(0).unwrap();
        let start = before.text.find("John").unwrap();
        let g0 = &before.glyphs[start];
        let g1 = &before.glyphs[start + "John Smith".len() - 1];
        let r = Rect::new(g0.quad[0][0], g0.quad[0][1], g1.quad[2][0], g1.quad[2][1]).grow(0.5);
        let report = doc.redact_page(0, &[r], &RedactOptions::default()).unwrap();
        assert_eq!(report.flatten, None);
        assert_eq!(report.glyphs, 10);
        let bytes = doc.save(&SaveOptions::default()).unwrap();
        let mut again = Document::open(bytes, "").unwrap();
        let after = again.page_text(0).unwrap();
        assert!(
            !after.text.contains("John") && !after.text.contains("Smith"),
            "{}",
            after.text
        );
        assert!(after.text.starts_with("Name:"), "{}", after.text);
        // "born" did not move.
        let b0 = before.text.find("born").unwrap();
        let b1 = after.text.find("born").unwrap();
        let (q0, q1) = (
            before.glyphs[b0].quad,
            after
                .glyphs
                .iter()
                .find(|g| g.start as usize == b1)
                .unwrap()
                .quad,
        );
        assert!((q0[0][0] - q1[0][0]).abs() < 0.01, "{q0:?} {q1:?}");
    }
}
