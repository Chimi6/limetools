//! Making a file smaller without turning its pages into pictures.
//!
//! - **Images** are surveyed where the pages draw them (through forms),
//!   so each one's effective resolution is known: the lowest of its
//!   placements. One above `max_dpi` times `threshold` is resampled to
//!   `max_dpi` (a Mitchell–Netravali cubic widened by the scale, which
//!   averages like a box filter without its blur); a photographic one
//!   (8-bit grey or RGB, 256 colours or more, no colour-key mask) is
//!   stored as JPEG at `jpeg_quality`; a flat one (charts, screenshots,
//!   line art) stays lossless, Flate with a PNG predictor chosen per row.
//!   A result is kept only when it is smaller. Soft masks follow their
//!   image's size.
//! - **Streams** with Flate, LZW, RunLength or ASCII filters (and none)
//!   are deflated again with Sublime's slowest search; kept when smaller.
//! - **Duplicates** (streams and objects equal byte for byte, references
//!   included, to a fixed point) are merged: fonts, images and form
//!   XObjects embedded once per page become one.
//! - **Unused resources** (fonts, images, graphics states, colour spaces,
//!   patterns, shadings named by no operator of the page or its forms)
//!   are dropped, so saving does not write them.
//! - **Private data** (page thumbnails, `PieceInfo`) is dropped with
//!   `strip`.
//!
//! Saving then writes object streams and a cross-reference stream.
//!
//! Studied: Ghostscript's pdfwrite (`/screen`, `/ebook`, `/printer`
//! downsampling: average or bicubic over a threshold of 1.5, DCT for
//! colour images), qpdf (`--recompress-flate`, `--optimize-images`,
//! object streams), PDFBox and MuPDF's `pdfclean` (garbage collection
//! with duplicate merging). Unlike Ghostscript it never re-renders
//! anything (fonts, text and vector art are untouched) and keeps flat
//! images lossless; unlike qpdf it downsamples.

use std::collections::{HashMap, HashSet};

use sublime::io::deflate::Level;
use sublime::io::deflate::compress::deflate_with;

use crate::content::{self, Op};
use crate::cos::write::write_object;
use crate::cos::{Dictionary, Object, dict_remove, dict_set, name};
use crate::doc::{Document, Slot, Stream};
use crate::geom::Matrix;
use crate::interp::{self, Event, Fonts};
use crate::raster::{self, Space};
use crate::text::FORM_DEPTH;

#[derive(Debug, Clone)]
pub struct CompressOptions {
    /// Store photographic images as JPEG at this quality (1 to 100);
    /// None keeps every image lossless.
    pub jpeg_quality: Option<u8>,
    /// Resample images above this resolution (pixels per inch where the
    /// page shows them) down to it; None keeps their size.
    pub max_dpi: Option<f64>,
    /// Only images above `max_dpi` times this are resampled (Ghostscript
    /// uses 1.5; the presets 1.2, so a 200 dpi scan does come down to
    /// 150).
    pub threshold: f64,
    /// Deflate streams again with the slowest search.
    pub recompress_streams: bool,
    pub merge_duplicates: bool,
    pub drop_unused: bool,
    /// Drop page thumbnails and private application data.
    pub strip: bool,
}

impl CompressOptions {
    /// Every change that loses nothing.
    pub fn lossless() -> CompressOptions {
        CompressOptions {
            jpeg_quality: None,
            max_dpi: None,
            threshold: 1.2,
            recompress_streams: true,
            merge_duplicates: true,
            drop_unused: true,
            strip: true,
        }
    }

    /// Lossless, plus images at `dpi` and JPEG `quality`.
    pub fn images(dpi: f64, quality: u8) -> CompressOptions {
        CompressOptions {
            jpeg_quality: Some(quality),
            max_dpi: Some(dpi),
            ..CompressOptions::lossless()
        }
    }
}

impl Default for CompressOptions {
    fn default() -> Self {
        CompressOptions::images(150.0, 82)
    }
}

/// What compressing did, and the bytes saved in stream data (before
/// saving; object streams save more).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CompressReport {
    pub images: usize,
    pub images_resampled: usize,
    pub images_to_jpeg: usize,
    pub streams: usize,
    pub duplicates: usize,
    pub resources_dropped: usize,
    pub image_bytes_before: u64,
    pub image_bytes_after: u64,
    pub stream_bytes_before: u64,
    pub stream_bytes_after: u64,
}

impl Document {
    /// Compresses the document in place (see the module documentation);
    /// save it afterwards.
    pub fn compress(&mut self, options: &CompressOptions) -> CompressReport {
        let mut report = CompressReport::default();
        // Fonts embedded for drawing are written first, so they take part.
        let _ = self.finish_fonts();
        if options.strip {
            for i in 0..self.page_count() {
                let Ok(page) = self.page_number(i) else {
                    continue;
                };
                if let Some(d) = self.dict_mut(page) {
                    dict_remove(d, b"Thumb");
                    dict_remove(d, b"PieceInfo");
                }
            }
        }
        if options.drop_unused {
            report.resources_dropped = self.drop_unused_resources();
        }
        let placements = self.survey_images();
        self.compress_images(options, &placements, &mut report);
        if options.recompress_streams {
            self.recompress_streams(&mut report);
        }
        if options.merge_duplicates {
            report.duplicates = self.merge_duplicates();
        }
        report
    }

    // ---- unused resources ------------------------------------------------

    fn drop_unused_resources(&mut self) -> usize {
        let mut dropped = 0;
        let mut done_forms: HashSet<u32> = HashSet::new();
        for i in 0..self.page_count() {
            let Ok(page) = self.page_number(i) else {
                continue;
            };
            let Some(page_dict) = self.dict(page).cloned() else {
                continue;
            };
            let Some(data) = interp::page_content(self, page) else {
                continue;
            };
            let resources = interp::resources_of(self, &page_dict);
            let mut used = Used::default();
            self.used_names(&data, &resources, &mut used, &mut done_forms, 0);
            let (pruned, n) = self.prune(&resources, &used);
            if n > 0 {
                dropped += n;
                if let Some(d) = self.dict_mut(page) {
                    dict_set(d, b"Resources", Object::Dictionary(pruned));
                }
                self.own_resources.insert(page);
            }
        }
        dropped
    }

    /// Names the content uses, by category; forms without their own
    /// resources count towards their parent's, forms with them are
    /// pruned on the way.
    fn used_names(
        &mut self,
        data: &[u8],
        resources: &Dictionary,
        used: &mut Used,
        done: &mut HashSet<u32>,
        depth: usize,
    ) {
        let ops = content::parse(data);
        for op in &ops {
            note_names(op, used);
        }
        if depth >= FORM_DEPTH {
            used.keep_all = true;
            return;
        }
        let xobjects = match resources.get(b"XObject").map(|x| self.resolve(x)) {
            Some(Object::Dictionary(d)) => d,
            _ => return,
        };
        let names: Vec<Vec<u8>> = used.xobject.iter().cloned().collect();
        for n in names {
            let Some(Object::Reference(number, _)) = xobjects.get(&n).cloned() else {
                continue;
            };
            let Some(stream) = self.stream(number).cloned() else {
                continue;
            };
            if stream.dict.get(b"Subtype").and_then(Object::as_name) != Some(b"Form") {
                continue;
            }
            let Ok(form_data) = stream.decoded() else {
                used.keep_all = true;
                continue;
            };
            if stream.dict.get(b"Resources").is_some() {
                if !done.insert(number) {
                    continue;
                }
                let form_resources = interp::resources_of(self, &stream.dict);
                let mut form_used = Used::default();
                self.used_names(&form_data, &form_resources, &mut form_used, done, depth + 1);
                let (pruned, k) = self.prune(&form_resources, &form_used);
                if k > 0
                    && let Some(s) = self.stream_mut(number)
                {
                    dict_set(&mut s.dict, b"Resources", Object::Dictionary(pruned));
                }
            } else {
                self.used_names(&form_data, resources, used, done, depth + 1);
            }
        }
    }

    fn prune(&mut self, resources: &Dictionary, used: &Used) -> (Dictionary, usize) {
        let mut out = resources.clone();
        if used.keep_all {
            return (out, 0);
        }
        let mut dropped = 0;
        for (category, names) in [
            (&b"Font"[..], &used.font),
            (b"XObject", &used.xobject),
            (b"ExtGState", &used.gs),
            (b"Pattern", &used.pattern),
            (b"Shading", &used.shading),
            (b"Properties", &used.properties),
        ] {
            let Some(value) = out.get(category).cloned() else {
                continue;
            };
            let mut d = match self.resolve(&value) {
                Object::Dictionary(d) => d,
                _ => continue,
            };
            let before = d.0.len();
            d.0.retain(|(k, _)| names.contains(k));
            if d.0.len() != before {
                dropped += before - d.0.len();
                dict_set(&mut out, category, Object::Dictionary(d));
            }
        }
        (out, dropped)
    }

    // ---- images ------------------------------------------------------------

    /// Each drawn image XObject's lowest resolution where it is drawn
    /// (pixels per inch across, along its two sides).
    fn survey_images(&mut self) -> HashMap<u32, f64> {
        let mut out: HashMap<u32, f64> = HashMap::new();
        let mut fonts = Fonts::default();
        for i in 0..self.page_count() {
            let Ok(page) = self.page_number(i) else {
                continue;
            };
            let Some(page_dict) = self.dict(page).cloned() else {
                continue;
            };
            let Some(data) = interp::page_content(self, page) else {
                continue;
            };
            let resources = interp::resources_of(self, &page_dict);
            let mut visiting = HashSet::new();
            self.survey(
                &data,
                &resources,
                crate::geom::IDENTITY,
                &mut fonts,
                &mut out,
                &mut visiting,
                0,
            );
        }
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn survey(
        &mut self,
        data: &[u8],
        resources: &Dictionary,
        ctm: Matrix,
        fonts: &mut Fonts,
        out: &mut HashMap<u32, f64>,
        visiting: &mut HashSet<u32>,
        depth: usize,
    ) {
        let ops = content::parse(data);
        for event in interp::run(self, fonts, &ops, resources, ctm) {
            match event {
                Event::Image {
                    number: Some(n),
                    matrix,
                    ..
                } => {
                    let Some(d) = self.dict(n) else { continue };
                    let w = d.get(b"Width").and_then(Object::as_number).unwrap_or(0.0);
                    let h = d.get(b"Height").and_then(Object::as_number).unwrap_or(0.0);
                    let across = matrix[0].hypot(matrix[1]) / 72.0;
                    let down = matrix[2].hypot(matrix[3]) / 72.0;
                    if across < 1e-6 || down < 1e-6 {
                        continue;
                    }
                    let dpi = (w / across).min(h / down);
                    let slot = out.entry(n).or_insert(f64::INFINITY);
                    *slot = slot.min(dpi);
                }
                Event::Form { number, matrix, .. } => {
                    if depth >= FORM_DEPTH || !visiting.insert(number) {
                        continue;
                    }
                    if let Some(stream) = self.stream(number).cloned()
                        && let Ok(form_data) = stream.decoded()
                    {
                        let form_resources = match stream.dict.get(b"Resources") {
                            Some(_) => interp::resources_of(self, &stream.dict),
                            None => resources.clone(),
                        };
                        self.survey(
                            &form_data,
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

    fn compress_images(
        &mut self,
        options: &CompressOptions,
        placements: &HashMap<u32, f64>,
        report: &mut CompressReport,
    ) {
        // Every image stream, and which are masks of others.
        let mut images = Vec::new();
        let mut masks: HashMap<u32, u32> = HashMap::new();
        for n in 1..self.slots.len() as u32 {
            self.load(n);
            if let Some(Slot::Stream(s)) = self.slots.get(n as usize)
                && s.dict.get(b"Subtype").and_then(Object::as_name) == Some(b"Image")
            {
                images.push(n);
                for key in [&b"SMask"[..], b"Mask"] {
                    if let Some(Object::Reference(m, _)) = s.dict.get(key) {
                        masks.insert(*m, n);
                    }
                }
            }
        }
        for n in images {
            if masks.contains_key(&n) {
                continue;
            }
            let target = match (options.max_dpi, placements.get(&n)) {
                (Some(max), Some(&dpi)) if dpi.is_finite() && dpi > max * options.threshold => {
                    Some(max / dpi)
                }
                _ => None,
            };
            self.compress_image(n, target, options, report);
        }
    }

    /// Recompresses image `n`, resampled by `scale` when given.
    fn compress_image(
        &mut self,
        n: u32,
        scale: Option<f64>,
        options: &CompressOptions,
        report: &mut CompressReport,
    ) {
        let Some(stream) = self.stream(n).cloned() else {
            return;
        };
        let raw = stream.raw().into_owned();
        let before = raw.len();
        let jpeg = raster::is_jpeg(&stream.dict);
        // A JPEG kept as it is gets optimal Huffman tables (lossless: the
        // coefficients are untouched), when that is smaller.
        if jpeg && (scale.is_none() || options.jpeg_quality.is_none()) {
            self.optimise_jpeg(n, &stream, report);
            if options.jpeg_quality.is_none() || scale.is_none() {
                return;
            }
        }
        let d = stream.dict.clone();
        let Ok(image) = raster::decode(self, &d, &raw) else {
            return;
        };
        let continuous =
            image.bpc == 8 && !matches!(image.space, Space::Indexed { .. } | Space::Mask);
        let resized = match scale {
            Some(s) if continuous => {
                let w = ((image.width as f64 * s).round() as usize).max(1);
                let h = ((image.height as f64 * s).round() as usize).max(1);
                (w < image.width && h < image.height).then(|| image.resample(w, h))
            }
            _ => None,
        };
        let image_out = resized.as_ref().unwrap_or(&image);
        let color_key = matches!(d.get(b"Mask"), Some(Object::Array(_)));
        let photographic = continuous
            && !color_key
            && matches!(image.space, Space::Gray | Space::Rgb)
            && (jpeg || image_out.colours(256) >= 256);
        let mut new_dict = d.clone();
        let (data, to_jpeg) = match options.jpeg_quality {
            Some(q) if photographic => match raster::encode_jpeg(image_out, &mut new_dict, q) {
                Some(j) => (j, true),
                None => return,
            },
            // Flat, or lossless: a JPEG stays as it is.
            _ if jpeg => return,
            _ => (
                raster::encode_flate(image_out, &mut new_dict, Level::Max),
                false,
            ),
        };
        // Kept only when smaller; a JPEG made again at its own size must
        // save a tenth to be worth the generation.
        let worth = if jpeg && resized.is_none() {
            before - before / 10
        } else {
            before
        };
        if data.len() >= worth {
            return;
        }
        // Its soft mask at the same size.
        if let Some(r) = &resized
            && let Some(Object::Reference(m, _)) = d.get(b"SMask").cloned()
        {
            let Some(mask_stream) = self.stream(m).cloned() else {
                return;
            };
            let mut md = mask_stream.dict.clone();
            match raster::decode(self, &md, &mask_stream.raw()) {
                Ok(mask) if mask.bpc == 8 && mask.comps == 1 => {
                    let small = mask.resample(r.width, r.height);
                    let mdata = raster::encode_flate(&small, &mut md, Level::Max);
                    dict_remove(&mut md, b"Matte");
                    self.set_stream(m, Stream::owned(md, mdata));
                }
                // A mask that cannot follow: keep the image's size.
                _ => return,
            }
        }
        report.images += 1;
        report.image_bytes_before += before as u64;
        report.image_bytes_after += data.len() as u64;
        if resized.is_some() {
            report.images_resampled += 1;
        }
        if to_jpeg && !jpeg {
            report.images_to_jpeg += 1;
        }
        self.set_stream(n, Stream::owned(new_dict, data));
    }

    /// Rewrites a JPEG's entropy coding with optimal tables, as baseline.
    fn optimise_jpeg(&mut self, n: u32, stream: &Stream, report: &mut CompressReport) {
        let raw = stream.raw();
        let single = matches!(stream.dict.get(b"Filter"), Some(Object::Name(_)))
            || matches!(stream.dict.get(b"Filter"), Some(Object::Array(a)) if a.len() == 1);
        let Ok(data) = (if single {
            Ok(raw.to_vec())
        } else {
            stream.decoded()
        }) else {
            return;
        };
        let Ok(c) = crate::jpeg::read(&data) else {
            return;
        };
        let out = c.write();
        if out.len() >= raw.len() {
            return;
        }
        report.images += 1;
        report.image_bytes_before += raw.len() as u64;
        report.image_bytes_after += out.len() as u64;
        let mut d = stream.dict.clone();
        dict_set(&mut d, b"Filter", name(b"DCTDecode"));
        dict_remove(&mut d, b"DecodeParms");
        dict_remove(&mut d, b"Length");
        self.set_stream(n, Stream::owned(d, out));
    }

    // ---- other streams -------------------------------------------------------

    fn recompress_streams(&mut self, report: &mut CompressReport) {
        for n in 1..self.slots.len() as u32 {
            self.load(n);
            let Some(Slot::Stream(s)) = self.slots.get(n as usize) else {
                continue;
            };
            let d = &s.dict;
            let kind = d.get(b"Type").and_then(Object::as_name);
            if d.get(b"Subtype").and_then(Object::as_name) == Some(b"Image")
                || matches!(kind, Some(b"Metadata" | b"XRef" | b"ObjStm"))
                || d.get(b"DecodeParms").is_some()
            {
                continue;
            }
            let filters: Vec<Vec<u8>> = match d.get(b"Filter") {
                Some(Object::Name(f)) => vec![f.clone()],
                Some(Object::Array(a)) => a
                    .iter()
                    .filter_map(|f| f.as_name().map(<[u8]>::to_vec))
                    .collect(),
                None => Vec::new(),
                _ => continue,
            };
            if !filters.iter().all(|f| {
                matches!(
                    f.as_slice(),
                    b"FlateDecode"
                        | b"Fl"
                        | b"LZWDecode"
                        | b"LZW"
                        | b"ASCIIHexDecode"
                        | b"AHx"
                        | b"ASCII85Decode"
                        | b"A85"
                        | b"RunLengthDecode"
                        | b"RL"
                )
            }) {
                continue;
            }
            let s = s.clone();
            let raw_len = s.raw().len();
            let Ok(data) = s.decoded() else { continue };
            let mut out = Vec::with_capacity(data.len() / 3 + 64);
            out.extend_from_slice(&[0x78, 0xDA]);
            deflate_with(&data, &mut out, Level::Max);
            out.extend_from_slice(&sublime::io::png::adler32(&data).to_be_bytes());
            // An unfiltered stream would be deflated on save anyway.
            if out.len() < raw_len || filters.is_empty() && data.len() >= 64 {
                report.streams += 1;
                report.stream_bytes_before += raw_len as u64;
                report.stream_bytes_after += out.len() as u64;
                let mut d = s.dict.clone();
                dict_set(&mut d, b"Filter", name(b"FlateDecode"));
                dict_remove(&mut d, b"DecodeParms");
                dict_remove(&mut d, b"Length");
                self.set_stream(n, Stream::owned(d, out));
            }
        }
    }

    // ---- duplicates ------------------------------------------------------------

    /// Merges objects and streams that are the same, references mapped,
    /// until no more merge. Returns how many were merged away.
    fn merge_duplicates(&mut self) -> usize {
        let count = self.slots.len();
        for n in 1..count as u32 {
            self.load(n);
        }
        let mut canon: Vec<u32> = (0..count as u32).collect();
        let mut merged = 0;
        let protected: HashSet<u32> = {
            let mut p: HashSet<u32> = self.pages.iter().copied().collect();
            if let Some(c) = self.catalog_number() {
                p.insert(c);
            }
            p
        };
        for _ in 0..8 {
            let mut seen: HashMap<(u64, usize), Vec<u32>> = HashMap::new();
            let mut changed = false;
            for n in 1..count as u32 {
                if canon[n as usize] != n || protected.contains(&n) {
                    continue;
                }
                let key = match &self.slots[n as usize] {
                    Slot::Object(o) => {
                        if matches!(o, Object::Dictionary(d) if matches!(d.get(b"Type").and_then(Object::as_name), Some(b"Page" | b"Pages" | b"Catalog")))
                        {
                            continue;
                        }
                        let mut bytes = vec![b'o'];
                        write_object(&mut bytes, o, &mut |r, _| {
                            Some(*canon.get(r as usize).unwrap_or(&r))
                        });
                        bytes
                    }
                    Slot::Stream(s) => {
                        let mut bytes = vec![b's'];
                        let mut d = s.dict.clone();
                        dict_remove(&mut d, b"Length");
                        write_object(&mut bytes, &Object::Dictionary(d), &mut |r, _| {
                            Some(*canon.get(r as usize).unwrap_or(&r))
                        });
                        bytes.extend_from_slice(&s.raw());
                        bytes
                    }
                    _ => continue,
                };
                let h = (fnv(&key), key.len());
                let list = seen.entry(h).or_default();
                let mut found = None;
                for &other in list.iter() {
                    if self.same(other, n, &canon) {
                        found = Some(other);
                        break;
                    }
                }
                match found {
                    Some(other) => {
                        canon[n as usize] = other;
                        merged += 1;
                        changed = true;
                    }
                    None => list.push(n),
                }
            }
            if !changed {
                break;
            }
            // Chains point at their final representative.
            for i in 0..count {
                let mut c = canon[i];
                while canon[c as usize] != c {
                    c = canon[c as usize];
                }
                canon[i] = c;
            }
        }
        if merged == 0 {
            return 0;
        }
        let map = |o: &mut Object| remap(o, &canon);
        for slot in self.slots.iter_mut() {
            match slot {
                Slot::Object(o) => map(o),
                Slot::Stream(s) => {
                    for (_, v) in s.dict.0.iter_mut() {
                        map(v);
                    }
                }
                _ => {}
            }
        }
        for (_, v) in self.trailer.0.iter_mut() {
            map(v);
        }
        merged
    }

    fn same(&self, a: u32, b: u32, canon: &[u32]) -> bool {
        let ser = |o: &Object| {
            let mut bytes = Vec::new();
            write_object(&mut bytes, o, &mut |r, _| {
                Some(*canon.get(r as usize).unwrap_or(&r))
            });
            bytes
        };
        match (&self.slots[a as usize], &self.slots[b as usize]) {
            (Slot::Object(x), Slot::Object(y)) => ser(x) == ser(y),
            (Slot::Stream(x), Slot::Stream(y)) => {
                let (mut dx, mut dy) = (x.dict.clone(), y.dict.clone());
                dict_remove(&mut dx, b"Length");
                dict_remove(&mut dy, b"Length");
                ser(&Object::Dictionary(dx)) == ser(&Object::Dictionary(dy)) && x.raw() == y.raw()
            }
            _ => false,
        }
    }
}

fn remap(o: &mut Object, canon: &[u32]) {
    match o {
        Object::Reference(n, _) => {
            if let Some(&c) = canon.get(*n as usize) {
                *n = c;
            }
        }
        Object::Array(items) => items.iter_mut().for_each(|i| remap(i, canon)),
        Object::Dictionary(d) => d.0.iter_mut().for_each(|(_, v)| remap(v, canon)),
        _ => {}
    }
}

fn fnv(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

#[derive(Default)]
struct Used {
    font: HashSet<Vec<u8>>,
    xobject: HashSet<Vec<u8>>,
    gs: HashSet<Vec<u8>>,
    pattern: HashSet<Vec<u8>>,
    shading: HashSet<Vec<u8>>,
    properties: HashSet<Vec<u8>>,
    keep_all: bool,
}

fn note_names(op: &Op, used: &mut Used) {
    let name = || op.name().map(<[u8]>::to_vec);
    match op.operator.as_slice() {
        b"Tf" => used.font.extend(name()),
        b"Do" => used.xobject.extend(name()),
        b"gs" => used.gs.extend(name()),
        b"sh" => used.shading.extend(name()),
        b"scn" | b"SCN" => used.pattern.extend(name()),
        b"BDC" | b"DP" => {
            if let Some(Object::Name(n)) = op.operands.last() {
                used.properties.insert(n.clone());
            }
        }
        // Colour spaces are kept whole (patterns and shadings name them
        // too, outside the content).
        _ => {}
    }
}
