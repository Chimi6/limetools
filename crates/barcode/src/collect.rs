//! The plan of scan lines, and merging what they read into results.

use crate::decode::{self, Hit};
use crate::image::Gray;
use crate::locate::{self, Region};
use crate::scan::{Line, Workspace as LineWork};
use crate::{Barcode, Format, Options, Point};
use alloc::string::String;
use alloc::vec::Vec;

/// Buffers kept between frames.
#[derive(Default)]
pub struct Workspace {
    line: LineWork,
    hits: Vec<Hit>,
    regions: Vec<Region>,
}

/// One distinct symbol and the lines that read it.
struct Entry {
    format: Format,
    bytes: Vec<u8>,
    gs1: bool,
    /// Each line's read, start to end in reading direction.
    segments: Vec<(Point, Point)>,
}

#[derive(Default)]
struct Results {
    entries: Vec<Entry>,
}

impl Results {
    fn add(
        &mut self,
        hit: &Hit,
        a: Point,
        b: Point,
        line_id: u32,
        last_line: &mut Vec<(usize, u32)>,
    ) {
        // The same code read again where it was read before; two copies of
        // one code in different places stay two results.
        let m = mid(a, b);
        let index = match self
            .entries
            .iter()
            .position(|e| e.format == hit.format && e.bytes == hit.bytes && place(e).near(m))
        {
            Some(i) => i,
            None => {
                self.entries.push(Entry {
                    format: hit.format,
                    bytes: hit.bytes.clone(),
                    gs1: hit.gs1,
                    segments: Vec::new(),
                });
                self.entries.len() - 1
            }
        };
        // One line counts once, whichever directions read it.
        if last_line.iter().any(|&(i, l)| i == index && l == line_id) {
            return;
        }
        last_line.push((index, line_id));
        self.entries[index].segments.push((a, b));
    }

    fn reportable(&self, e: &Entry) -> bool {
        e.format.self_checking() || e.segments.len() >= 2
    }

    fn any_reportable(&self) -> bool {
        self.entries.iter().any(|e| self.reportable(e))
    }
}

/// Scans `img` as `options` asks and returns what it read.
pub fn run(img: &Gray, options: &Options, ws: &mut Workspace) -> Vec<Barcode> {
    let mut results = Results::default();
    let mut counted = Vec::new();
    let mut line_id = 0u32;
    let max_regions = if options.try_harder { 24 } else { 10 };
    let mut regions = core::mem::take(&mut ws.regions);
    locate::locate(img, max_regions, &mut regions);

    let mut scan = |line: Line, ws: &mut Workspace, results: &mut Results| -> bool {
        line_id += 1;
        if !ws.line.read_line(img, &line) {
            return false;
        }
        ws.hits.clear();
        decode::decode(&ws.line.forward, options.formats, &mut ws.hits);
        let mut forward = ws.hits.len();
        decode::decode(&ws.line.backward, options.formats, &mut ws.hits);
        if ws.hits.is_empty() && ws.line.invert(&line) {
            decode::decode(&ws.line.forward, options.formats, &mut ws.hits);
            forward = ws.hits.len();
            decode::decode(&ws.line.backward, options.formats, &mut ws.hits);
        }
        if ws.hits.is_empty() && ws.line.reread(&line, 0.3) {
            decode::decode(&ws.line.forward, options.formats, &mut ws.hits);
            forward = ws.hits.len();
            decode::decode(&ws.line.backward, options.formats, &mut ws.hits);
            if ws.hits.is_empty() && ws.line.invert(&line) {
                decode::decode(&ws.line.forward, options.formats, &mut ws.hits);
                forward = ws.hits.len();
                decode::decode(&ws.line.backward, options.formats, &mut ws.hits);
            }
        }
        for (k, hit) in ws.hits.iter().enumerate() {
            let runs = if k < forward {
                &ws.line.forward
            } else {
                &ws.line.backward
            };
            let a = line.point(runs.pos[hit.start]);
            let b = line.point(runs.pos[hit.end]);
            results.add(hit, a, b, line_id, &mut counted);
        }
        !ws.hits.is_empty()
    };

    for r in regions.iter() {
        let before = results.entries.len();
        scan_region(r, 1.0, 0.0, img, ws, &mut results, &mut scan);
        // Slightly turned lines, for a region read nowhere (a code in
        // strong perspective, or one whose tiles disagree a little).
        if options.try_harder && results.entries.len() == before {
            let (c, s) = (0.996_194_7f32, 0.087_155_74f32); // 5 degrees
            scan_region(r, c, s, img, ws, &mut results, &mut scan);
            scan_region(r, c, -s, img, ws, &mut results, &mut scan);
        }
    }

    // Lines over the whole image at fixed angles, when the regions gave
    // nothing (or always, trying harder).
    if options.try_harder || !results.any_reportable() {
        let short = img.width.min(img.height) as f32;
        let angles: &[(f32, f32)] = if options.try_harder {
            &ANGLES_8
        } else {
            &ANGLES_2
        };
        let spacing = if options.try_harder {
            short / 24.0
        } else {
            short / 12.0
        };
        for &(c, s) in angles {
            grid(img, c, s, spacing.max(4.0), ws, &mut results, &mut scan);
        }
    }
    ws.regions = regions;
    finish(results)
}

const ACROSS: f32 = 2.0;

const ANGLES_2: [(f32, f32); 2] = [(1.0, 0.0), (0.0, 1.0)];
const ANGLES_8: [(f32, f32); 8] = [
    (1.0, 0.0),
    (0.923_879_5, 0.382_683_43),
    (0.707_106_77, 0.707_106_77),
    (0.382_683_43, 0.923_879_5),
    (0.0, 1.0),
    (-0.382_683_43, 0.923_879_5),
    (-0.707_106_77, 0.707_106_77),
    (-0.923_879_5, 0.382_683_43),
];

type ScanFn<'a> = dyn FnMut(Line, &mut Workspace, &mut Results) -> bool + 'a;

/// Lines along the region's direction turned by `(c, s)` (cosine, sine),
/// spread across its height and reaching well past its ends for the quiet
/// zones.
fn scan_region(
    r: &Region,
    c: f32,
    s: f32,
    img: &Gray,
    ws: &mut Workspace,
    results: &mut Results,
    scan: &mut ScanFn,
) {
    let ux = r.ux * c - r.uy * s;
    let uy = r.ux * s + r.uy * c;
    let (vx, vy) = (-r.uy, r.ux);
    let reach = r.half_len * 1.3 + 3.0 * r.tile;
    let across = 2.0 * r.half_width;
    let count = ((across / 4.0) as usize).clamp(2, 24);
    for k in 0..count {
        // Spread over the middle 80% of the height, centre lines first.
        let f = (k as f32 + 0.5) / count as f32 - 0.5;
        let off = 0.8 * across * f;
        let (cx, cy) = (r.cx + vx * off, r.cy + vy * off);
        if let Some(mut line) = Line::clipped(cx, cy, ux, uy, -reach, reach, img.width, img.height)
        {
            // The direction is known here, so the samples across the line
            // can reach further along the bars: specks and print defects
            // are averaged away.
            line.across = ACROSS;
            scan(line, ws, results);
        }
    }
}

/// Parallel lines `spacing` apart along `(c, s)` covering the image.
fn grid(
    img: &Gray,
    c: f32,
    s: f32,
    spacing: f32,
    ws: &mut Workspace,
    results: &mut Results,
    scan: &mut ScanFn,
) {
    let (w, h) = (img.width as f32, img.height as f32);
    let (cx, cy) = (0.5 * w, 0.5 * h);
    let (vx, vy) = (-s, c);
    let half_extent = 0.5 * (w * vx.abs() + h * vy.abs());
    let reach = w + h;
    // Centred, so a strip of an image gets its middle line.
    let count = ((2.0 * half_extent / spacing) as usize).max(1);
    for k in 0..count {
        let off = (k as f32 + 0.5 - 0.5 * count as f32) * spacing;
        if let Some(line) = Line::clipped(
            cx + vx * off,
            cy + vy * off,
            c,
            s,
            -reach,
            reach,
            img.width,
            img.height,
        ) {
            scan(line, ws, results);
        }
    }
}

fn mid(a: Point, b: Point) -> Point {
    Point {
        x: 0.5 * (a.x + b.x),
        y: 0.5 * (a.y + b.y),
    }
}

/// Where an entry is: centre, unit reading direction, and half extents
/// along and across it.
struct Place {
    c: Point,
    d: Point,
    along: f32,
    across: f32,
}

fn place(e: &Entry) -> Place {
    let (a0, b0) = e.segments[0];
    let (dx, dy) = (b0.x - a0.x, b0.y - a0.y);
    let len = crate::math::sqrt(dx * dx + dy * dy).max(1e-3);
    let d = Point {
        x: dx / len,
        y: dy / len,
    };
    let (mut cx, mut cy) = (0.0, 0.0);
    for &(a, b) in &e.segments {
        let m = mid(a, b);
        cx += m.x;
        cy += m.y;
    }
    let n = e.segments.len() as f32;
    let c = Point {
        x: cx / n,
        y: cy / n,
    };
    let (mut along, mut across) = (0.0f32, 0.0f32);
    for &(a, b) in &e.segments {
        for p in [a, b] {
            along = along.max(((p.x - c.x) * d.x + (p.y - c.y) * d.y).abs());
        }
        let m = mid(a, b);
        across = across.max(((m.x - c.x) * -d.y + (m.y - c.y) * d.x).abs());
    }
    Place {
        c,
        d,
        along,
        across,
    }
}

impl Place {
    /// Whether `p` is within the code's length of its centre along it and
    /// half its length across it: a read of the same printed code.
    fn near(&self, p: Point) -> bool {
        let (ex, ey) = (p.x - self.c.x, p.y - self.c.y);
        let along = (ex * self.d.x + ey * self.d.y).abs();
        let across = (ex * -self.d.y + ey * self.d.x).abs();
        let len = self.along.max(8.0);
        along <= len && across <= self.across + len
    }

    /// Whether `p` lies in this place, widened across by a tenth of its
    /// length (a single line's read has no height of its own).
    fn holds(&self, p: Point) -> bool {
        let (ex, ey) = (p.x - self.c.x, p.y - self.c.y);
        let along = (ex * self.d.x + ey * self.d.y).abs();
        let across = (ex * -self.d.y + ey * self.d.x).abs();
        along <= self.along && across <= self.across + (0.1 * self.along).max(4.0)
    }
}

fn finish(results: Results) -> Vec<Barcode> {
    let entries: Vec<&Entry> = results
        .entries
        .iter()
        .filter(|e| results.reportable(e))
        .collect();
    // Two reads in one place are one code read right and wrong (a misread
    // that passed the check, or a short symbol found inside a longer one):
    // the one fewer lines agree on goes.
    let places: Vec<Place> = entries.iter().map(|e| place(e)).collect();
    let mut keep = alloc::vec![true; entries.len()];
    for i in 0..entries.len() {
        for j in 0..entries.len() {
            if i == j || !keep[i] {
                continue;
            }
            let same_place = places[i].holds(places[j].c) || places[j].holds(places[i].c);
            if same_place && entries[i].segments.len() > entries[j].segments.len() {
                keep[j] = false;
            }
        }
    }
    let mut out = Vec::new();
    for (e, k) in entries.iter().zip(keep) {
        if !k {
            continue;
        }
        out.push(Barcode {
            format: e.format,
            text: e.bytes.iter().map(|&b| b as char).collect::<String>(),
            bytes: e.bytes.clone(),
            gs1: e.gs1,
            corners: corners(e),
            lines: e.segments.len() as u32,
            qr: None,
        });
    }
    out.sort_by_key(|b| core::cmp::Reverse(b.lines));
    out
}

/// The outermost two reads, across the reading direction, as a quadrilateral.
fn corners(e: &Entry) -> [Point; 4] {
    let d = place(e).d;
    let (nx, ny) = (-d.y, d.x);
    let mut lo = (f32::MAX, e.segments[0]);
    let mut hi = (f32::MIN, e.segments[0]);
    for &(a, b) in &e.segments {
        // Same direction as the first.
        let (a, b) = if (b.x - a.x) * d.x + (b.y - a.y) * d.y < 0.0 {
            (b, a)
        } else {
            (a, b)
        };
        let m = mid(a, b);
        let off = m.x * nx + m.y * ny;
        if off < lo.0 {
            lo = (off, (a, b));
        }
        if off > hi.0 {
            hi = (off, (a, b));
        }
    }
    [lo.1.0, lo.1.1, hi.1.1, hi.1.0]
}
