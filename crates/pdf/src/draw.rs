//! Drawing on pages: text, images, rectangles, ellipses, lines and SVG
//! paths, with fill and stroke opacity and blend modes through ExtGState
//! resources. Positions, sizes and rotations follow pdf-lib's drawing
//! model (an anchor at the bottom left, or the baseline start, turned
//! counter-clockwise about it), so code written against pdf-lib places
//! things identically.
//!
//! A page's existing content is wrapped in `q`/`Q` the first time
//! something is drawn on it, so a state it leaves behind (a transform, a
//! clip) cannot move what is added; everything drawn on a page goes into
//! one appended content stream.

use crate::Error;
use crate::cos::write::{write_name, write_real, write_string};
use crate::cos::{Dictionary, Object, dict, dict_get, dict_get_mut, dict_set, name};
use crate::doc::{Data, Document, Stream};
use crate::font::FontId;
use crate::image::ImageId;

/// A color, each component 0 to 1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Color {
    pub r: f64,
    pub g: f64,
    pub b: f64,
}

impl Color {
    pub const BLACK: Color = Color {
        r: 0.0,
        g: 0.0,
        b: 0.0,
    };

    pub fn rgb(r: f64, g: f64, b: f64) -> Color {
        Color { r, g, b }
    }
}

/// PDF's separable blend modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Blend {
    Normal,
    Multiply,
    Screen,
    Overlay,
    Darken,
    Lighten,
    ColorDodge,
    ColorBurn,
    HardLight,
    SoftLight,
    Difference,
    Exclusion,
}

impl Blend {
    pub const ALL: [Blend; 12] = [
        Blend::Normal,
        Blend::Multiply,
        Blend::Screen,
        Blend::Overlay,
        Blend::Darken,
        Blend::Lighten,
        Blend::ColorDodge,
        Blend::ColorBurn,
        Blend::HardLight,
        Blend::SoftLight,
        Blend::Difference,
        Blend::Exclusion,
    ];

    fn name(self) -> &'static [u8] {
        match self {
            Blend::Normal => b"Normal",
            Blend::Multiply => b"Multiply",
            Blend::Screen => b"Screen",
            Blend::Overlay => b"Overlay",
            Blend::Darken => b"Darken",
            Blend::Lighten => b"Lighten",
            Blend::ColorDodge => b"ColorDodge",
            Blend::ColorBurn => b"ColorBurn",
            Blend::HardLight => b"HardLight",
            Blend::SoftLight => b"SoftLight",
            Blend::Difference => b"Difference",
            Blend::Exclusion => b"Exclusion",
        }
    }
}

/// How a shape is painted.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Paint {
    pub fill: Option<Color>,
    pub stroke: Option<Color>,
    pub line_width: f64,
    /// 0 butt, 1 round, 2 projecting square.
    pub line_cap: Option<u8>,
    pub fill_opacity: f64,
    pub stroke_opacity: f64,
    pub blend: Blend,
}

impl Default for Paint {
    fn default() -> Self {
        Paint {
            fill: None,
            stroke: None,
            line_width: 0.0,
            line_cap: None,
            fill_opacity: 1.0,
            stroke_opacity: 1.0,
            blend: Blend::Normal,
        }
    }
}

/// Content-stream text being built.
struct Ops(Vec<u8>);

impl Ops {
    fn num(&mut self, v: f64) -> &mut Ops {
        write_real(&mut self.0, v);
        self.0.push(b' ');
        self
    }

    fn op(&mut self, op: &[u8]) -> &mut Ops {
        self.0.extend_from_slice(op);
        self.0.push(b'\n');
        self
    }

    fn name(&mut self, n: &[u8]) -> &mut Ops {
        write_name(&mut self.0, n);
        self.0.push(b' ');
        self
    }

    fn matrix(&mut self, m: [f64; 6]) -> &mut Ops {
        for v in m {
            self.num(v);
        }
        self
    }

    fn color(&mut self, c: Color, op: &[u8]) -> &mut Ops {
        self.num(c.r).num(c.g).num(c.b).op(op)
    }
}

/// cos and sin of `degrees`, exact at the quarter turns.
fn turn(degrees: f64) -> (f64, f64) {
    let r = degrees.rem_euclid(360.0);
    for (at, cs) in [
        (0.0, (1.0, 0.0)),
        (90.0, (0.0, 1.0)),
        (180.0, (-1.0, 0.0)),
        (270.0, (0.0, -1.0)),
    ] {
        if r == at {
            return cs;
        }
    }
    let t = degrees.to_radians();
    (t.cos(), t.sin())
}

impl Document {
    /// The page's overlay stream (made on first use, wrapping the
    /// existing content in q/Q) and the page's object number.
    fn overlay(&mut self, index: usize) -> Result<(u32, u32), Error> {
        let page = self.page_number(index)?;
        if let Some(&stream) = self.overlays.get(&page) {
            return Ok((page, stream));
        }
        let contents = self.dict(page).and_then(|d| d.get(b"Contents").cloned());
        let mut parts: Vec<Object> = contents
            .map(|c| match c {
                // An array of streams can sit behind a reference.
                Object::Reference(..) => match self.resolve(&c) {
                    Object::Array(items) => items,
                    _ => vec![c],
                },
                Object::Array(items) => items,
                _ => Vec::new(),
            })
            .unwrap_or_default();
        parts.retain(|p| matches!(p, Object::Reference(..)));
        let wrap = !parts.is_empty();
        let stream = self.add_stream(Stream::owned(
            Dictionary::default(),
            if wrap { b"\nQ\n".to_vec() } else { Vec::new() },
        ));
        if wrap {
            let open = self.add_stream(Stream::owned(Dictionary::default(), b"q\n".to_vec()));
            parts.insert(0, Object::Reference(open, 0));
        }
        parts.push(Object::Reference(stream, 0));
        let page_dict = self.dict_mut(page).ok_or(Error::NoPage(index))?;
        dict_set(page_dict, b"Contents", Object::Array(parts));
        self.overlays.insert(page, stream);
        Ok((page, stream))
    }

    fn append(&mut self, stream: u32, ops: &[u8]) {
        if let Some(s) = self.stream_mut(stream) {
            if let Data::Owned(bytes) = &mut s.data {
                std::rc::Rc::make_mut(bytes).extend_from_slice(ops);
            }
        }
    }

    /// The page's name for resource `target` in `category` (Font,
    /// XObject, ExtGState), adding it. The page's resource dictionaries
    /// are copied before the first change, as other pages may share them.
    fn resource(&mut self, page: u32, category: &[u8], target: u32, prefix: &[u8]) -> Vec<u8> {
        if !self.own_resources.contains(&page) {
            let resources = self.dict(page).and_then(|d| d.get(b"Resources").cloned());
            let mut resources = match resources.map(|r| self.resolve(&r)) {
                Some(Object::Dictionary(d)) => d,
                _ => Dictionary::default(),
            };
            for key in [&b"Font"[..], b"XObject", b"ExtGState"] {
                if let Some(Object::Reference(..)) = dict_get(&resources, key) {
                    let value = dict_get(&resources, key).cloned().expect("present");
                    let resolved = self.resolve(&value);
                    dict_set(&mut resources, key, resolved);
                }
            }
            if let Some(d) = self.dict_mut(page) {
                dict_set(d, b"Resources", Object::Dictionary(resources));
            }
            self.own_resources.insert(page);
        }
        let page_dict = self.dict_mut(page).expect("a page");
        let resources = match dict_get_mut(page_dict, b"Resources") {
            Some(Object::Dictionary(d)) => d,
            _ => unreachable!("set above"),
        };
        if !matches!(dict_get(resources, category), Some(Object::Dictionary(_))) {
            dict_set(
                resources,
                category,
                Object::Dictionary(Dictionary::default()),
            );
        }
        let Some(Object::Dictionary(names)) = dict_get_mut(resources, category) else {
            unreachable!("set above")
        };
        if let Some((key, _)) = names
            .0
            .iter()
            .find(|(_, v)| matches!(v, Object::Reference(n, _) if *n == target))
        {
            return key.clone();
        }
        let mut key = prefix.to_vec();
        crate::cos::write::write_integer(&mut key, i64::from(target));
        while dict_get(names, &key).is_some() {
            key.push(b'x');
        }
        names.0.push((key.clone(), Object::Reference(target, 0)));
        key
    }

    /// The page's name for a form XObject, added to its resources.
    #[cfg(feature = "full")]
    pub(crate) fn page_object(&mut self, index: usize, object: u32) -> Result<Vec<u8>, Error> {
        let page = self.page_number(index)?;
        Ok(self.resource(page, b"XObject", object, b"LtX"))
    }

    /// The page's name for a graphics state with these opacities and
    /// blend mode, or None when they are the defaults.
    fn graphics_state(
        &mut self,
        page: u32,
        fill: f64,
        stroke: f64,
        blend: Blend,
    ) -> Option<Vec<u8>> {
        let fill = fill.clamp(0.0, 1.0);
        let stroke = stroke.clamp(0.0, 1.0);
        if fill == 1.0 && stroke == 1.0 && blend == Blend::Normal {
            return None;
        }
        let key = (
            (fill * 1e4).round() as u32,
            (stroke * 1e4).round() as u32,
            blend as u8,
        );
        let number = match self.graphics_states.get(&key) {
            Some(&n) => n,
            None => {
                let mut entries = vec![
                    (&b"Type"[..], name(b"ExtGState")),
                    (b"ca", Object::Real(fill)),
                    (b"CA", Object::Real(stroke)),
                ];
                if blend != Blend::Normal {
                    entries.push((b"BM", name(blend.name())));
                }
                let n = self.add(Object::Dictionary(dict(entries)));
                self.graphics_states.insert(key, n);
                n
            }
        };
        Some(self.resource(page, b"ExtGState", number, b"LtG"))
    }

    fn begin(&mut self, page: u32, fill: f64, stroke: f64, blend: Blend) -> Ops {
        let mut ops = Ops(b"q\n".to_vec());
        if let Some(gs) = self.graphics_state(page, fill, stroke, blend) {
            ops.name(&gs).op(b"gs");
        }
        ops
    }

    /// Draws one line of text with its baseline starting at (x, y), turned
    /// `rotate` degrees counter-clockwise about that point.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_text(
        &mut self,
        index: usize,
        text: &str,
        font: FontId,
        size: f64,
        x: f64,
        y: f64,
        rotate: f64,
        color: Color,
        opacity: f64,
    ) -> Result<(), Error> {
        let (page, stream) = self.overlay(index)?;
        let encoded = self.encode_for(font, text)?;
        let font_number = self.font_number(font)?;
        let font_name = self.resource(page, b"Font", font_number, b"LtF");
        let (cos, sin) = turn(rotate);
        let mut ops = self.begin(page, opacity, opacity, Blend::Normal);
        ops.op(b"BT")
            .color(color, b"rg")
            .name(&font_name)
            .num(size)
            .op(b"Tf");
        ops.matrix([cos, sin, -sin, cos, x, y]).op(b"Tm");
        ops.0.push(b'<');
        for b in encoded {
            ops.0
                .extend_from_slice(&[HEX[(b >> 4) as usize], HEX[(b & 15) as usize]]);
        }
        ops.0.extend_from_slice(b"> Tj\nET\nQ\n");
        self.append(stream, &ops.0);
        Ok(())
    }

    /// Draws an image into the `width` by `height` box whose bottom-left
    /// corner is (x, y), turned `rotate` degrees about that corner.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_image(
        &mut self,
        index: usize,
        image: ImageId,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        rotate: f64,
        opacity: f64,
    ) -> Result<(), Error> {
        let (page, stream) = self.overlay(index)?;
        let number = self.image_number(image)?;
        let image_name = self.resource(page, b"XObject", number, b"LtI");
        let (cos, sin) = turn(rotate);
        let mut ops = self.begin(page, opacity, opacity, Blend::Normal);
        ops.matrix([width * cos, width * sin, -height * sin, height * cos, x, y])
            .op(b"cm");
        ops.name(&image_name).op(b"Do").op(b"Q");
        self.append(stream, &ops.0);
        Ok(())
    }

    fn paint_shape(
        &mut self,
        index: usize,
        transform: [f64; 6],
        paint: &Paint,
        path: &dyn Fn(&mut Ops),
    ) -> Result<(), Error> {
        let (page, stream) = self.overlay(index)?;
        let mut ops = self.begin(page, paint.fill_opacity, paint.stroke_opacity, paint.blend);
        if let Some(c) = paint.fill {
            ops.color(c, b"rg");
        }
        if let Some(c) = paint.stroke {
            ops.color(c, b"RG");
        }
        if paint.stroke.is_some() {
            ops.num(paint.line_width).op(b"w");
            if let Some(cap) = paint.line_cap {
                ops.num(f64::from(cap.min(2))).op(b"J");
            }
        }
        ops.matrix(transform).op(b"cm");
        path(&mut ops);
        let painted: &[u8] = match (paint.fill, paint.stroke) {
            (Some(_), Some(_)) if paint.line_width > 0.0 => b"B",
            (Some(_), _) => b"f",
            (None, Some(_)) => b"S",
            (None, None) => b"n",
        };
        ops.op(painted).op(b"Q");
        self.append(stream, &ops.0);
        Ok(())
    }

    /// A rectangle with its bottom-left corner at (x, y), turned `rotate`
    /// degrees about that corner.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_rectangle(
        &mut self,
        index: usize,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        rotate: f64,
        paint: &Paint,
    ) -> Result<(), Error> {
        let (cos, sin) = turn(rotate);
        self.paint_shape(index, [cos, sin, -sin, cos, x, y], paint, &|ops| {
            ops.num(0.0).num(0.0).num(width).num(height).op(b"re");
        })
    }

    /// An ellipse centred on (x, y) with radii `rx` and `ry`, turned
    /// `rotate` degrees about its centre.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_ellipse(
        &mut self,
        index: usize,
        x: f64,
        y: f64,
        rx: f64,
        ry: f64,
        rotate: f64,
        paint: &Paint,
    ) -> Result<(), Error> {
        // Four cubic arcs, each a quarter, with the usual kappa.
        const KAPPA: f64 = 0.552_284_749_830_793_4;
        let (cos, sin) = turn(rotate);
        self.paint_shape(index, [cos, sin, -sin, cos, x, y], paint, &|ops| {
            let (ox, oy) = (rx * KAPPA, ry * KAPPA);
            ops.num(-rx).num(0.0).op(b"m");
            ops.num(-rx)
                .num(-oy)
                .num(-ox)
                .num(-ry)
                .num(0.0)
                .num(-ry)
                .op(b"c");
            ops.num(ox)
                .num(-ry)
                .num(rx)
                .num(-oy)
                .num(rx)
                .num(0.0)
                .op(b"c");
            ops.num(rx)
                .num(oy)
                .num(ox)
                .num(ry)
                .num(0.0)
                .num(ry)
                .op(b"c");
            ops.num(-ox)
                .num(ry)
                .num(-rx)
                .num(oy)
                .num(-rx)
                .num(0.0)
                .op(b"c");
            ops.op(b"h");
        })
    }

    /// A straight line.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_line(
        &mut self,
        index: usize,
        from: (f64, f64),
        to: (f64, f64),
        paint: &Paint,
    ) -> Result<(), Error> {
        let paint = Paint {
            fill: None,
            stroke: Some(paint.stroke.unwrap_or(Color::BLACK)),
            ..*paint
        };
        self.paint_shape(index, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0], &paint, &|ops| {
            ops.num(from.0)
                .num(from.1)
                .op(b"m")
                .num(to.0)
                .num(to.1)
                .op(b"l");
        })
    }

    /// An SVG path (`d`), its origin at (x, y), scaled by `scale` with
    /// SVG's y axis (down) flipped to PDF's, turned `rotate` degrees.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_svg_path(
        &mut self,
        index: usize,
        d: &str,
        x: f64,
        y: f64,
        scale: f64,
        rotate: f64,
        paint: &Paint,
    ) -> Result<(), Error> {
        let segments = crate::svg::parse(d);
        let (cos, sin) = turn(rotate);
        let transform = [scale * cos, scale * sin, scale * sin, -scale * cos, x, y];
        self.paint_shape(index, transform, paint, &|ops| {
            for segment in &segments {
                match *segment {
                    crate::svg::Segment::Move(x, y) => {
                        ops.num(x).num(y).op(b"m");
                    }
                    crate::svg::Segment::Line(x, y) => {
                        ops.num(x).num(y).op(b"l");
                    }
                    crate::svg::Segment::Cubic(a, b, c, d, e, f) => {
                        ops.num(a).num(b).num(c).num(d).num(e).num(f).op(b"c");
                    }
                    crate::svg::Segment::Close => {
                        ops.op(b"h");
                    }
                }
            }
        })
    }

    /// Appends raw content-stream operators to a page (inside q/Q), with
    /// the caller responsible for any resources they name.
    pub fn append_content(&mut self, index: usize, operators: &[u8]) -> Result<(), Error> {
        let (_, stream) = self.overlay(index)?;
        let mut ops = b"q\n".to_vec();
        ops.extend_from_slice(operators);
        ops.extend_from_slice(b"\nQ\n");
        self.append(stream, &ops);
        Ok(())
    }

    /// Adds a text string operand to raw content (escaped).
    pub fn string_operand(out: &mut Vec<u8>, bytes: &[u8]) {
        write_string(out, bytes);
    }
}

const HEX: &[u8; 16] = b"0123456789ABCDEF";
