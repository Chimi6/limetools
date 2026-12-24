//! Printed text on a page: where its lines are, what they say, and where
//! each word stands. Runs PP-OCRv6 tiny (PaddlePaddle, Apache-2.0), one
//! network that finds and one that reads, cut to Latin letters by
//! `wasm/vision/convert-text.mjs`.
//!
//! [`Text::start`] finds the pieces of text, [`Text::step`] reads one,
//! [`Text::finish`] puts them in order, so a page can show how far it is.
//!
//! The reader gives a letter for whatever it is shown. How sure it was is
//! all that tells a page it can read from a blurred one, or one in another
//! script: about 0.98 on the first, 0.85 and less on the others.

use crate::format::{Net, Op, Shape};
use crate::image::Scaler;
use crate::{Error, Runner, check};

/// What the reader can write, in the order of its outputs, between "nothing"
/// (0) and the space (the last). `convert-text.mjs` has the same.
pub const LETTERS: &str = "!\"#$%&'()*+,-./:;<=>?@[\\]^_`{|}~0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz¢£¤¥¦§¨©ª«¬®¯°±²³´µ¶·¸¹º»¼½¾¿ÀÁÂÃÄÅÆÇÈÉÊËÌÍÎÏÐÑÒÓÔÕÖ×ØÙÚÛÜÝÞßàáâãäåæçèéêëìíîïðñòóôõö÷øùúûüýþÿĀāĂăĄąĆćĈĉĊċČčĎďĐđĒēĔĕĖėĘęĚěĜĝĞğĠġĢģĤĥĦħĨĩĪīĬĭĮįİıĲĳĴĵĶķĸĹĺĻļĽľĿŀŁłŃńŅņŇňŉŊŋŌōŎŏŐőŒœŔŕŖŗŘřŚśŜŝŞşŠšŢţŤťŦŧŨũŪūŬŭŮůŰűŲųŴŵŶŷŸŹźŻżŽžſƒẠồ–—―‖‘’“”†‡•‥…‰′″₠₡₤₧₩₪₫€₭₮₱₹₺₽₿℃℉ℎℏℑ℘ℜ™−≠≤≥";

/// The page is looked at with this long side, in steps of 32.
const LONG: usize = 1280;
/// A line is read at this height, and no wider than this.
const HIGH: usize = 48;
const WIDE: usize = 3200;
/// From PP-OCRv6 tiny's own settings: what counts as text, how sure a piece
/// must be, and how much of the shrunken shapes it learnt is given back.
const INK: f32 = 0.2;
const SURE: f32 = 0.4;
const GROW: f32 = 1.4;
/// No page has more pieces than this; noise might.
const MAX_PIECES: usize = 3000;

/// A rectangle on the page, in its pixels: the middle, the sides, and the
/// turn (radians, clockwise as seen, within an eighth of a circle).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Slab {
    pub cx: f32,
    pub cy: f32,
    pub w: f32,
    pub h: f32,
    pub turn: f32,
}

impl Slab {
    /// The part of it from `a` to `b`, both 0..1 of its width.
    fn part(&self, a: f32, b: f32) -> Slab {
        let (s, c) = self.turn.sin_cos();
        let along = ((a + b) / 2.0 - 0.5) * self.w;
        Slab {
            cx: self.cx + along * c,
            cy: self.cy + along * s,
            w: (b - a) * self.w,
            ..*self
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Word {
    pub text: String,
    pub place: Slab,
    /// 0..1, the mean over the piece it was read in.
    pub sure: f32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Line {
    pub words: Vec<Word>,
    /// More room above it than between lines, or the start of a column.
    pub apart: bool,
}

/// A piece as it was read: its words, and where they begin and end (0..1).
#[derive(Clone, Default)]
struct Read {
    words: Vec<(String, f32, f32)>,
    sure: f32,
    letters: usize,
}

pub struct Text {
    find_file: Vec<u8>,
    read_file: Vec<u8>,
    find: Runner,
    read: Runner,
    letters: Vec<char>,
    small: Option<((usize, usize), Scaler)>,
    out: Vec<f32>,
    strip: Vec<f32>,
    pieces: Vec<Slab>,
    reads: Vec<Read>,
    tilt: f32,
    sideways: bool,
}

fn copy(file: &[u8]) -> Result<Vec<u8>, Error> {
    let mut v = Vec::new();
    v.try_reserve_exact(file.len())
        .map_err(|_| Error::OutOfMemory)?;
    v.extend_from_slice(file);
    Ok(v)
}

impl Text {
    /// Takes the two `.ltnet` files, the finder's and the reader's.
    pub fn new(find: &[u8], read: &[u8]) -> Result<Text, Error> {
        let letters: Vec<char> = LETTERS.chars().collect();
        let net = Net::parse(find)?;
        let (i, o) = (net.shapes[0], net.output(0));
        let ends = matches!(net.ops[net.outputs[0] - 1], Op::Sigmoid { .. });
        if i.c != 3 || net.outputs.len() != 1 || o != (Shape { c: 1, ..i }) || !ends {
            return Err(Error::BadModel("not a network that finds text"));
        }
        // Made small; `start` makes the room a page needs.
        let first = Net::sized(find, Some((32, 32)))?;
        let finder = Runner::new(&first)?;
        let net = Net::parse(read)?;
        let (i, o) = (net.shapes[0], net.output(0));
        if (i.h, i.c) != (HIGH, 3) || o.h != 1 || o.c != letters.len() + 2 || net.outputs.len() != 1
        {
            return Err(Error::BadModel("not a network that reads these letters"));
        }
        Ok(Text {
            find: finder,
            read: Runner::new(&net)?,
            find_file: copy(find)?,
            read_file: copy(read)?,
            letters,
            small: None,
            out: Vec::new(),
            strip: Vec::new(),
            pieces: Vec::new(),
            reads: Vec::new(),
            tilt: 0.0,
            sideways: false,
        })
    }

    /// Bytes held between pages.
    pub fn bytes(&self) -> usize {
        self.find.bytes()
            + self.read.bytes()
            + self.find_file.len()
            + self.read_file.len()
            + self.small.as_ref().map_or(0, |(_, s)| s.bytes())
            + 4 * (self.out.capacity() + self.strip.capacity())
    }

    /// Finds the text on a page of RGBA pixels: how many pieces to read.
    pub fn start(&mut self, rgba: &[u8], w: usize, h: usize) -> Result<usize, Error> {
        check(rgba, w, h)?;
        self.pieces.clear();
        self.reads.clear();
        let k = (LONG as f32 / w.max(h) as f32).min(1.0);
        let side = |n: usize| ((n as f32 * k / 32.0).round() as usize).max(1) * 32;
        let (tw, th) = (side(w), side(h));
        if (self.find.input.w, self.find.input.h) != (tw, th) {
            let net = Net::sized(&self.find_file, Some((th, tw)))?;
            self.find.resize(&net)?;
        }
        if self.small.as_ref().is_none_or(|(s, _)| *s != (tw, th)) {
            self.small = Some(((tw, th), Scaler::new(tw, th)));
        }
        let Some((_, small)) = &mut self.small else {
            return Err(Error::OutOfMemory);
        };
        small.scale(rgba, w, h);
        let rgb = &small.rgb;
        // The network was taught with blue first, and these numbers as they
        // stand, first to last.
        const MEAN: [f32; 3] = [0.485, 0.456, 0.406];
        const STD: [f32; 3] = [0.229, 0.224, 0.225];
        self.find.run(&mut |y, to| {
            let row = &rgb[y * tw * 3..(y + 1) * tw * 3];
            for (o, p) in to.chunks_exact_mut(3).zip(row.chunks_exact(3)) {
                for c in 0..3 {
                    o[c] = (p[2 - c] - MEAN[c]) / STD[c];
                }
            }
        });
        self.find.read(0, &mut self.out);
        let (sx, sy) = (w as f32 / tw as f32, h as f32 / th as f32);
        let found = pieces(&self.out, tw, th);
        self.tilt = found.tilt;
        self.sideways = found.sideways;
        self.pieces.extend(found.slabs.iter().map(|s| Slab {
            cx: s.cx * sx,
            cy: s.cy * sy,
            w: s.w * sx,
            h: s.h * sy,
            turn: s.turn,
        }));
        Ok(self.pieces.len())
    }

    /// Most of the text runs up or down: the page lies on its side.
    pub fn sideways(&self) -> bool {
        self.sideways
    }

    /// Reads the next piece of the same page. `false` when there is none left.
    pub fn step(&mut self, rgba: &[u8], w: usize, h: usize) -> Result<bool, Error> {
        check(rgba, w, h)?;
        let Some(&slab) = self.pieces.get(self.reads.len()) else {
            return Ok(false);
        };
        let wide = (HIGH as f32 * slab.w / slab.h.max(1.0)).round() as usize;
        let wide = wide.clamp(16, WIDE);
        cut(rgba, w, h, &slab, wide, &mut self.strip);
        if self.read.input.w != wide {
            let net = Net::sized(&self.read_file, Some((HIGH, wide)))?;
            self.read.resize(&net)?;
        }
        let strip = &self.strip;
        self.read.run(&mut |y, to| {
            let row = &strip[y * wide * 3..(y + 1) * wide * 3];
            for (o, p) in to.chunks_exact_mut(3).zip(row.chunks_exact(3)) {
                for c in 0..3 {
                    o[c] = p[2 - c] * 2.0 - 1.0;
                }
            }
        });
        self.read.read(0, &mut self.out);
        self.reads
            .push(spell(&self.out, &self.letters, &self.strip, wide));
        Ok(true)
    }

    /// The lines read so far, in reading order. Pieces read with less than
    /// `least` (0..1) are left out: [`Text::sure`] still counts them.
    pub fn finish(&self, least: f32) -> Vec<Line> {
        let n = self.reads.len();
        let (s, c) = self.tilt.sin_cos();
        // As if the page were straight.
        let level: Vec<[f32; 4]> = self.pieces[..n]
            .iter()
            .map(|p| {
                let (x, y) = (p.cx * c + p.cy * s, p.cy * c - p.cx * s);
                let (w, h) = (p.w / 2.0, p.h / 2.0);
                [x - w, y - h, x + w, y + h]
            })
            .collect();
        let mut lines = Vec::new();
        let mut above: Option<[f32; 4]> = None;
        for row in order(&level) {
            let mut line = Line::default();
            let mut seen: Option<[f32; 4]> = None;
            for i in row {
                let (read, slab) = (&self.reads[i], &self.pieces[i]);
                if read.sure < least || read.words.is_empty() {
                    continue;
                }
                line.words.extend(read.words.iter().map(|(t, a, b)| Word {
                    text: t.clone(),
                    place: slab.part(*a, *b),
                    sure: read.sure,
                }));
                let b = level[i];
                seen = Some(seen.map_or(b, |s: [f32; 4]| {
                    [
                        s[0].min(b[0]),
                        s[1].min(b[1]),
                        s[2].max(b[2]),
                        s[3].max(b[3]),
                    ]
                }));
            }
            let Some(now) = seen else { continue };
            line.apart = above.is_some_and(|a| {
                let gap = now[1] - a[3];
                gap > 0.6 * (now[3] - now[1]).min(a[3] - a[1]) || now[3] < a[1]
            });
            above = Some(now);
            lines.push(line);
        }
        lines
    }

    /// How sure the reader was of the page, 0..1: the mean over the letters
    /// it gave, where a long piece that gave next to none counts as so many
    /// not read. 0 when there is no text.
    pub fn sure(&self) -> f32 {
        let (mut sum, mut n) = (0f32, 0f32);
        for (r, p) in self.reads.iter().zip(&self.pieces) {
            // Latin print has two letters or more to a line's height.
            let least = 0.8 * p.w / p.h.max(1.0);
            sum += r.sure * r.letters as f32;
            n += (r.letters as f32).max(least);
        }
        if n == 0.0 { 0.0 } else { sum / n }
    }
}

struct Found {
    slabs: Vec<Slab>,
    tilt: f32,
    sideways: bool,
}

/// The pieces of text in the finder's picture, in its pixels.
fn pieces(p: &[f32], w: usize, h: usize) -> Found {
    let mut taken = vec![false; w * h];
    let mut stack: Vec<usize> = Vec::new();
    // Per row of a blob, its first and last pixel: enough for its hull.
    let mut ends: Vec<(usize, usize)> = Vec::new();
    let mut hulls: Vec<(Vec<[f32; 2]>, Slab)> = Vec::new();
    for from in 0..w * h {
        if taken[from] || p[from].is_nan() || p[from] <= INK {
            continue;
        }
        taken[from] = true;
        stack.push(from);
        ends.clear();
        let top = from / w;
        let (mut sum, mut n) = (0f64, 0usize);
        while let Some(at) = stack.pop() {
            let (y, x) = (at / w, at % w);
            sum += p[at] as f64;
            n += 1;
            // The blob was met at its top row, so no row is above it.
            if ends.len() <= y - top {
                ends.resize(y - top + 1, (usize::MAX, 0));
            }
            let e = &mut ends[y - top];
            *e = (e.0.min(x), e.1.max(x));
            for ny in y.saturating_sub(1)..(y + 2).min(h) {
                for nx in x.saturating_sub(1)..(x + 2).min(w) {
                    let to = ny * w + nx;
                    if !taken[to] && p[to] > INK {
                        taken[to] = true;
                        stack.push(to);
                    }
                }
            }
        }
        if n < 8 || sum / (n as f64) < SURE as f64 {
            continue;
        }
        let points = hull(&ends, top);
        let slab = smallest(&points);
        if slab.w.min(slab.h) < 3.0 {
            continue;
        }
        hulls.push((points, slab));
        if hulls.len() >= MAX_PIECES {
            break;
        }
    }
    // Long pieces say how the page is turned; short ones follow them, for the
    // smallest rectangle round two letters stands anyhow.
    let turns: Vec<(f32, f32)> = hulls
        .iter()
        .filter(|(_, s)| s.w > 4.0 * s.h)
        .map(|(_, s)| (s.turn, s.w))
        .collect();
    let tilt = middle(&turns);
    let (mut down, mut across) = (0f32, 0f32);
    for (points, s) in &mut hulls {
        if s.h > 2.0 * s.w {
            down += s.h;
        } else {
            across += s.w;
        }
        if s.w <= 4.0 * s.h && s.h <= 4.0 * s.w {
            *s = around(points, tilt);
        }
    }
    let highs: Vec<(f32, f32)> = hulls
        .iter()
        .map(|(_, s)| (s.h.min(s.w), s.w.max(s.h)))
        .collect();
    let usual = middle(&highs);
    let slabs = hulls
        .iter()
        .map(|(_, s)| *s)
        // Writing that runs up the side of a page is not read.
        .filter(|s| s.h <= 1.5 * s.w || s.h <= 2.2 * usual)
        .map(|s| {
            // What the network was taught to shrink by, given back.
            let d = s.w * s.h * GROW / (s.w + s.h);
            Slab {
                cx: s.cx + 0.5,
                cy: s.cy + 0.5,
                w: s.w + d,
                h: s.h + d,
                turn: s.turn,
            }
        })
        .collect();
    Found {
        slabs,
        tilt,
        sideways: down > across,
    }
}

/// Sorts places by what stands there; equals keep their order. One sort for
/// every use, since each more is some kilobytes of module.
fn sort(ix: &mut [usize], by: &dyn Fn(usize) -> f32) {
    ix.sort_unstable_by(|&i, &j| by(i).total_cmp(&by(j)).then(i.cmp(&j)));
}

/// The value in the middle by weight; 0 of none.
fn middle(v: &[(f32, f32)]) -> f32 {
    let mut ix: Vec<usize> = (0..v.len()).collect();
    sort(&mut ix, &|i| v[i].0);
    let half = v.iter().map(|x| x.1).sum::<f32>() / 2.0;
    let mut sum = 0.0;
    for (x, weight) in ix.iter().map(|&i| &v[i]) {
        sum += weight;
        if sum >= half {
            return *x;
        }
    }
    0.0
}

/// The corners of the smallest shape without dents round a blob, in turn.
fn hull(ends: &[(usize, usize)], top: usize) -> Vec<[f32; 2]> {
    let mut all: Vec<[f32; 2]> = Vec::with_capacity(2 * ends.len());
    for (i, &(a, b)) in ends.iter().enumerate() {
        let y = (top + i) as f32;
        all.push([a as f32, y]);
        if b != a {
            all.push([b as f32, y]);
        }
    }
    // Rows go down and each has its left end first, so the points are sorted.
    let bend = |a: [f32; 2], b: [f32; 2], c: [f32; 2]| {
        (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
    };
    let mut out: Vec<[f32; 2]> = Vec::new();
    let mut side = |points: &mut dyn Iterator<Item = [f32; 2]>| {
        let base = out.len();
        for q in points {
            while out.len() >= base + 2 && bend(out[out.len() - 2], out[out.len() - 1], q) <= 0.0 {
                out.pop();
            }
            out.push(q);
        }
        out.pop();
    };
    side(&mut all.iter().copied());
    side(&mut all.iter().rev().copied());
    if out.is_empty() { all } else { out }
}

/// The rectangle at this turn round the points, a pixel being one wide.
fn around(points: &[[f32; 2]], turn: f32) -> Slab {
    let (s, c) = turn.sin_cos();
    let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
    for q in points {
        let at = [q[0] * c + q[1] * s, q[1] * c - q[0] * s];
        for k in 0..2 {
            lo[k] = lo[k].min(at[k]);
            hi[k] = hi[k].max(at[k]);
        }
    }
    let (x, y) = ((lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0);
    Slab {
        cx: x * c - y * s,
        cy: x * s + y * c,
        w: hi[0] - lo[0] + 1.0,
        h: hi[1] - lo[1] + 1.0,
        turn,
    }
}

/// The rectangle of least area: one of its sides lies on a side of the hull.
fn smallest(points: &[[f32; 2]]) -> Slab {
    let mut best = around(points, 0.0);
    for (i, a) in points.iter().enumerate() {
        let b = points[(i + 1) % points.len()];
        if *a == b {
            continue;
        }
        // Every quarter turn is the same rectangle; the one nearest to level.
        let quarter = core::f32::consts::FRAC_PI_2;
        let mut turn = (b[1] - a[1]).atan2(b[0] - a[0]);
        turn -= (turn / quarter).round() * quarter;
        let s = around(points, turn);
        if s.w * s.h < best.w * best.h {
            best = s;
        }
    }
    best
}

/// Cuts a slab out as `wide` x `HIGH` pixels of RGB in 0..1. Read between
/// pixels, several samples each where the page is larger; past the page's
/// edge its edge goes on.
fn cut(rgba: &[u8], w: usize, h: usize, slab: &Slab, wide: usize, out: &mut Vec<f32>) {
    out.clear();
    out.resize(wide * HIGH * 3, 0.0);
    let (s, c) = slab.turn.sin_cos();
    let (px, py) = (slab.w / wide as f32, slab.h / HIGH as f32);
    let n = (py.ceil() as usize).clamp(1, 4);
    let part = 1.0 / (n * n) as f32;
    let edge = |v: f32, n: usize| -> (usize, usize, f32) {
        let v = v.clamp(0.0, (n - 1) as f32);
        let i = v as usize;
        (i, (i + 1).min(n - 1), v - i as f32)
    };
    for (i, o) in out.chunks_exact_mut(3).enumerate() {
        for k in 0..n * n {
            let u = (i % wide) as f32 + ((k % n) as f32 + 0.5) / n as f32;
            let v = (i / wide) as f32 + ((k / n) as f32 + 0.5) / n as f32;
            let (x, y) = (u * px - slab.w / 2.0, v * py - slab.h / 2.0);
            let (x0, x1, fx) = edge(slab.cx + x * c - y * s - 0.5, w);
            let (y0, y1, fy) = edge(slab.cy + x * s + y * c - 0.5, h);
            for (at, share) in [
                ((y0, x0), (1.0 - fy) * (1.0 - fx)),
                ((y0, x1), (1.0 - fy) * fx),
                ((y1, x0), fy * (1.0 - fx)),
                ((y1, x1), fy * fx),
            ] {
                let p = &rgba[(at.0 * w + at.1) * 4..][..4];
                // See-through is paper.
                let a = p[3] as f32 / 255.0;
                for ch in 0..3 {
                    o[ch] += part * share * (p[ch] as f32 / 255.0 * a + 1.0 - a);
                }
            }
        }
    }
}

/// From the reader's columns to words. Each column names a letter or nothing;
/// the same letter in columns side by side is one letter.
fn spell(out: &[f32], letters: &[char], strip: &[f32], wide: usize) -> Read {
    let classes = letters.len() + 2;
    let space = classes - 1;
    let columns = out.len() / classes;
    let mut read = Read::default();
    let mut sum = 0f32;
    let mut last = 0;
    // Letters of the word under way, and the columns of its first and last.
    let mut word = String::new();
    let mut span = (0, 0);
    for (t, column) in out.chunks_exact(classes).enumerate() {
        let best = (1..classes).fold(0, |b, k| if column[k] > column[b] { k } else { b });
        if best == last {
            if best != 0 && best != space {
                span.1 = t;
            }
            continue;
        }
        last = best;
        if best == 0 {
            continue;
        }
        let total: f32 = column.iter().map(|v| (v - column[best]).exp()).sum();
        if total.is_finite() {
            sum += 1.0 / total;
        }
        read.letters += 1;
        if best == space {
            if !word.is_empty() {
                read.words
                    .push((core::mem::take(&mut word), span.0 as f32, span.1 as f32));
            }
            continue;
        }
        if word.is_empty() {
            span.0 = t;
        }
        span.1 = t;
        word.push(letters[best - 1]);
    }
    if !word.is_empty() {
        read.words.push((word, span.0 as f32, span.1 as f32));
    }
    read.sure = if read.letters == 0 {
        0.0
    } else {
        sum / read.letters as f32
    };
    let blank = blanks(strip, wide);
    // A column's middle, in pixels of the strip.
    let at = |t: f32| (t + 0.5) * wide as f32 / columns as f32;
    let n = read.words.len();
    let mut from = first_ink(&blank);
    for i in 0..n {
        let end = at(read.words[i].2);
        let (to, next) = if i + 1 < n {
            gap(&blank, end, at(read.words[i + 1].1))
        } else {
            let last = wide - first_ink(&blank.iter().rev().copied().collect::<Vec<_>>());
            (last, last)
        };
        // Whatever the ink says, a word holds the columns of its letters.
        let a = (from as f32).min(at(read.words[i].1));
        let b = (to as f32).max(end).max(a + 1.0);
        read.words[i].1 = a / wide as f32;
        read.words[i].2 = (b / wide as f32).min(1.0);
        from = next;
    }
    read
}

fn first_ink(blank: &[bool]) -> usize {
    blank.iter().position(|b| !b).unwrap_or(0)
}

/// Which columns of a strip are paper from top to bottom: light and dark
/// differ little in them.
fn blanks(strip: &[f32], wide: usize) -> Vec<bool> {
    let mut lo = vec![f32::MAX; wide];
    let mut hi = vec![f32::MIN; wide];
    // Not the outermost rows, where the lines above and below reach in.
    for row in strip.chunks_exact(wide * 3).take(HIGH - 6).skip(6) {
        for (x, p) in row.chunks_exact(3).enumerate() {
            let v = (p[0] + 2.0 * p[1] + p[2]) / 4.0;
            lo[x] = lo[x].min(v);
            hi[x] = hi[x].max(v);
        }
    }
    let differ: Vec<f32> = lo.iter().zip(&hi).map(|(a, b)| b - a).collect();
    let mut sorted: Vec<usize> = (0..wide).collect();
    sort(&mut sorted, &|i| differ[i]);
    let ink = differ[sorted[wide * 9 / 10]];
    differ.iter().map(|&d| d < 0.25 * ink).collect()
}

/// The widest paper between two letters: where it begins and ends. Their
/// middle, when there is none.
fn gap(blank: &[bool], a: f32, b: f32) -> (usize, usize) {
    let (from, to) = (a as usize, (b.ceil() as usize).min(blank.len()));
    let mut best = (0, 0);
    let mut start = None;
    for x in from..=to {
        if x < to && blank.get(x) == Some(&true) {
            start.get_or_insert(x);
        } else if let Some(s) = start.take() {
            if x - s > best.1 - best.0 {
                best = (s, x);
            }
        }
    }
    if best.1 == 0 {
        let m = ((a + b) / 2.0) as usize;
        return (m, m);
    }
    best
}

type Rows = Vec<Vec<usize>>;

/// Boxes `[left, top, right, bottom]` in reading order: rows from the top,
/// each from the left; where long lines stand side by side, one column after
/// the other.
pub fn order(b: &[[f32; 4]]) -> Rows {
    let highs: Vec<(f32, f32)> = b.iter().map(|b| (b[3] - b[1], 1.0)).collect();
    let usual = middle(&highs);
    columns(b, (0..b.len()).collect(), usual, 0)
}

fn rows(b: &[[f32; 4]], mut ix: Vec<usize>) -> Rows {
    sort(&mut ix, &|i| b[i][1] + b[i][3]);
    let mut out: Rows = Vec::new();
    for i in ix {
        let near = |j: usize| (b[j][0] - b[i][2]).max(b[i][0] - b[j][2]);
        let recent = out.len().saturating_sub(6);
        let home = out[recent..].iter_mut().rev().find(|row| {
            // Beside its nearest neighbour in the row.
            let Some(&j) = row.iter().min_by(|&&p, &&q| near(p).total_cmp(&near(q))) else {
                return false;
            };
            let both = b[i][3].min(b[j][3]) - b[i][1].max(b[j][1]);
            both > 0.5 * (b[i][3] - b[i][1]).min(b[j][3] - b[j][1])
        });
        match home {
            Some(row) => row.push(i),
            None => out.push(vec![i]),
        }
    }
    for row in &mut out {
        sort(row, &|i| b[i][0]);
    }
    out
}

/// Two columns, if a gap runs down between them and both hold long lines.
fn split(b: &[[f32; 4]], ix: &[usize], usual: f32) -> Option<(Vec<usize>, Vec<usize>)> {
    let mut t = ix.to_vec();
    sort(&mut t, &|i| b[i][0]);
    let mut far = f32::MIN;
    let mut best = (0.4 * usual, 0);
    for (k, &i) in t.iter().enumerate() {
        if k > 0 && b[i][0] - far > best.0 {
            best = (b[i][0] - far, k);
        }
        far = far.max(b[i][2]);
    }
    if best.1 == 0 {
        return None;
    }
    let right = t.split_off(best.1);
    // Names and prices on a receipt are no columns to read one by one.
    let long = |side: &[usize]| {
        let wide: Vec<(f32, f32)> = side.iter().map(|&i| (b[i][2] - b[i][0], 1.0)).collect();
        middle(&wide) > 9.0 * usual && rows(b, side.to_vec()).len() >= 3
    };
    (long(&t) && long(&right)).then_some((t, right))
}

fn columns(b: &[[f32; 4]], ix: Vec<usize>, usual: f32, deep: usize) -> Rows {
    let all = rows(b, ix);
    if deep > 8 {
        return all;
    }
    // Below a heading, or above a foot, that runs across both.
    let n = all.len();
    let join = |r: &[Vec<usize>]| -> Vec<usize> { r.iter().flatten().copied().collect() };
    for skip in 0..n.saturating_sub(2).min(40) {
        let (top, foot) = (0..=skip.min(12))
            .map(|f| (skip - f, f))
            .find(|&(t, f)| t + f + 3 <= n && split(b, &join(&all[t..n - f]), usual).is_some())
            .unwrap_or((n, 0));
        if top == n {
            continue;
        }
        if let Some((l, r)) = split(b, &join(&all[top..n - foot]), usual) {
            let mut out = all[..top].to_vec();
            out.extend(columns(b, l, usual, deep + 1));
            out.extend(columns(b, r, usual, deep + 1));
            out.extend(all[n - foot..].iter().cloned());
            return out;
        }
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_turned_blob_gets_its_rectangle() {
        // A bar of 200 x 12, turned by 5 degrees, drawn as the finder would.
        let (w, h) = (320, 96);
        let turn = 5f32.to_radians();
        let mut p = vec![0f32; w * h];
        for y in 0..h {
            for x in 0..w {
                let (dx, dy) = (x as f32 - 160.0, y as f32 - 48.0);
                let (u, v) = (
                    dx * turn.cos() + dy * turn.sin(),
                    dy * turn.cos() - dx * turn.sin(),
                );
                if u.abs() <= 100.0 && v.abs() <= 6.0 {
                    p[y * w + x] = 0.9;
                }
            }
        }
        let f = pieces(&p, w, h);
        assert_eq!(f.slabs.len(), 1);
        let s = f.slabs[0];
        assert!(
            (s.turn - turn).abs() < 0.01 && (f.tilt - turn).abs() < 0.01,
            "{s:?}"
        );
        assert!(
            (s.cx - 160.5).abs() < 1.0 && (s.cy - 48.5).abs() < 1.0,
            "{s:?}"
        );
        // 1.4 times area over the two sides is given back.
        assert!(
            (s.w - 217.0).abs() < 3.0 && (s.h - 29.0).abs() < 3.0,
            "{s:?}"
        );
        assert!(!f.sideways);
    }

    #[test]
    fn letters_side_by_side_are_one_and_words_end_at_the_paper() {
        let letters = ['a', 'b', 'c'];
        // 0 nothing, 1 to 3 the letters, 4 the space; eight columns.
        let says = [1, 1, 0, 1, 4, 4, 3, 2];
        let mut out = vec![0f32; 8 * 5];
        for (t, k) in says.iter().enumerate() {
            out[t * 5 + k] = 20.0;
        }
        // Ink from 2 to 27 and from 45 to 62 of 64.
        let wide = 64;
        let mut strip = vec![1f32; wide * HIGH * 3];
        for y in 10..38 {
            for x in (2..27).chain(45..62) {
                if y % 3 > 0 {
                    strip[(y * wide + x) * 3..][..3].fill(0.1);
                }
            }
        }
        let r = spell(&out, &letters, &strip, wide);
        let words: Vec<&str> = r.words.iter().map(|w| w.0.as_str()).collect();
        assert_eq!(words, ["aa", "cb"]);
        assert!(r.sure > 0.99 && r.letters == 5);
        let px = |v: f32| (v * 64.0).round() as i32;
        assert_eq!(
            (px(r.words[0].1), px(r.words[0].2)),
            (2, 28),
            "its last column reaches 28"
        );
        assert_eq!((px(r.words[1].1), px(r.words[1].2)), (45, 62));
    }

    #[test]
    fn columns_are_read_one_by_one_and_receipts_across() {
        let line = |x: f32, y: f32, w: f32| [x, y, x + w, y + 10.0];
        let mut page = vec![line(0.0, 0.0, 420.0)];
        for i in 1..6 {
            page.push(line(0.0, 20.0 * i as f32, 200.0));
            page.push(line(220.0, 20.0 * i as f32, 200.0));
        }
        page.push(line(0.0, 200.0, 420.0));
        let got: Vec<usize> = order(&page).concat();
        assert_eq!(got, [0, 1, 3, 5, 7, 9, 2, 4, 6, 8, 10, 11]);
        let bill: Vec<[f32; 4]> = (0..6)
            .flat_map(|i| {
                [
                    line(0.0, 20.0 * i as f32, 90.0),
                    line(300.0, 20.0 * i as f32, 40.0),
                ]
            })
            .collect();
        let got = order(&bill);
        assert_eq!(got.len(), 6);
        assert_eq!(got[2], [4, 5]);
        assert!(order(&[]).is_empty());
    }
}
