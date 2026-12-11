//! A GIF (87a and 89a) decoder that shows what a browser shows.
//!
//! TEMPORARY(sublime): a codec; Sublime will own it (see `codec`).
//!
//! The file is walked once when opened (block by block, no decompression)
//! to find the frames, the loop count and the comments; frames are then
//! decoded one at a time onto a canvas: global and local colour tables,
//! interlaced rows, transparency, and the four disposal methods (0 and 1
//! leave the frame, 2 clears its rectangle to transparent as browsers do
//! rather than to the background colour, 3 restores what was there).
//! Frames can also be had raw: the frame's own indices, palette and
//! rectangle, for an editor that keeps the file's palette.
//!
//! Broken files decode as far as they make sense, as browsers do: a
//! truncated file keeps the frames it has and a frame cut short keeps the
//! pixels it has; an LZW code that cannot be stops that frame's data;
//! indices past the colour table draw nothing; a frame reaching past the
//! logical screen is clipped (a screen of size 0 takes the frames'
//! extent); unknown extensions are skipped, and a stray byte where a block
//! should start ends the file.

use alloc::vec;
use alloc::vec::Vec;

/// One frame as found in the file.
#[derive(Clone, Debug)]
pub struct GifFrameInfo {
    pub left: u16,
    pub top: u16,
    pub width: u16,
    pub height: u16,
    /// The delay in hundredths of a second, as written.
    pub delay_cs: u16,
    /// 0 to 3 (4 to 7 read as 1).
    pub disposal: u8,
    pub transparent: Option<u8>,
    pub interlaced: bool,
    /// Where the local colour table is (offset, entries).
    local: Option<(usize, usize)>,
    /// Offset of the LZW minimum code size byte.
    data: usize,
}

impl GifFrameInfo {
    pub fn has_local_palette(&self) -> bool {
        self.local.is_some()
    }
}

/// A raw frame: its number, its indices and its palette.
pub type RawFrame<'a> = (usize, &'a [u8], &'a [[u8; 3]]);

/// A parsed GIF.
pub struct GifDecoder {
    data: Vec<u8>,
    pub width: usize,
    pub height: usize,
    /// The NETSCAPE2.0 loop count (0 = forever), if the file has one.
    pub repeat: Option<u16>,
    /// The comment extensions' text, in order.
    pub comments: Vec<Vec<u8>>,
    pub frames: Vec<GifFrameInfo>,
    global: Option<(usize, usize)>,
    next: usize,
    canvas: Vec<u8>,
    saved: Vec<u8>,
    /// The previous frame's disposal and rectangle, applied before the next.
    pending_dispose: Option<(u8, [usize; 4])>,
    indices: Vec<u8>,
    /// Per row of the last decoded frame: whether its pixels came from the
    /// data (`row_valid[y]` pixels of row `y`).
    row_valid: Vec<u32>,
    stream: Vec<u8>,
    palette: Vec<[u8; 3]>,
}

/// Why a file could not be read at all.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GifError {
    NotGif,
    /// No image in the file.
    NoFrames,
    /// The picture is larger than the limit given.
    TooLarge,
}

fn u16_at(d: &[u8], i: usize) -> Option<u16> {
    Some(u16::from_le_bytes([*d.get(i)?, *d.get(i + 1)?]))
}

/// Skips sub-blocks from `pos` (at a length byte); returns the position
/// after the terminator, or the end of the data.
fn skip_blocks(d: &[u8], mut pos: usize) -> usize {
    while let Some(&len) = d.get(pos) {
        pos += 1;
        if len == 0 {
            return pos;
        }
        pos += len as usize;
    }
    d.len()
}

impl GifDecoder {
    /// Parses the file's structure. `max_pixels` bounds the canvas.
    pub fn open(data: &[u8], max_pixels: usize) -> Result<Self, GifError> {
        let d = data;
        if d.len() < 6 || &d[..3] != b"GIF" {
            return Err(GifError::NotGif);
        }
        let mut width = u16_at(d, 6).unwrap_or(0) as usize;
        let mut height = u16_at(d, 8).unwrap_or(0) as usize;
        let flags = d.get(10).copied().unwrap_or(0);
        let mut pos = 13;
        let mut global = None;
        if flags & 0x80 != 0 {
            let n = 2usize << (flags & 7);
            global = Some((pos, n));
            pos += 3 * n;
        }
        let mut frames = Vec::new();
        let mut repeat = None;
        let mut comments = Vec::new();
        let (mut delay, mut disposal, mut transparent) = (0u16, 0u8, None);
        while let Some(&b) = d.get(pos) {
            match b {
                0x3b => break,
                0x21 => {
                    let label = d.get(pos + 1).copied().unwrap_or(0);
                    let body = pos + 2;
                    match label {
                        0xf9 => {
                            if d.get(body).copied().unwrap_or(0) >= 4 {
                                let packed = d.get(body + 1).copied().unwrap_or(0);
                                disposal = (packed >> 2) & 7;
                                if disposal > 3 {
                                    disposal = 1;
                                }
                                delay = u16_at(d, body + 2).unwrap_or(0);
                                transparent = if packed & 1 != 0 {
                                    d.get(body + 4).copied()
                                } else {
                                    None
                                };
                            }
                        }
                        0xff => {
                            let id = d.get(body + 1..body + 12);
                            if id == Some(b"NETSCAPE2.0") || id == Some(b"ANIMEXTS1.0") {
                                let sub = body + 12;
                                if d.get(sub).copied().unwrap_or(0) >= 3
                                    && d.get(sub + 1) == Some(&1)
                                {
                                    repeat = u16_at(d, sub + 2);
                                }
                            }
                        }
                        0xfe => {
                            let mut text = Vec::new();
                            let mut p = body;
                            while let Some(&len) = d.get(p) {
                                p += 1;
                                if len == 0 {
                                    break;
                                }
                                let end = (p + len as usize).min(d.len());
                                text.extend_from_slice(&d[p..end]);
                                p += len as usize;
                            }
                            comments.push(text);
                        }
                        _ => {}
                    }
                    pos = skip_blocks(d, body);
                }
                0x2c => {
                    let (Some(left), Some(top), Some(fw), Some(fh), Some(&f)) = (
                        u16_at(d, pos + 1),
                        u16_at(d, pos + 3),
                        u16_at(d, pos + 5),
                        u16_at(d, pos + 7),
                        d.get(pos + 9),
                    ) else {
                        break;
                    };
                    pos += 10;
                    let local = if f & 0x80 != 0 {
                        let n = 2usize << (f & 7);
                        let at = pos;
                        pos += 3 * n;
                        Some((at, n))
                    } else {
                        None
                    };
                    if pos >= d.len() {
                        break;
                    }
                    let data = pos;
                    pos = skip_blocks(d, pos + 1);
                    if fw > 0 && fh > 0 {
                        frames.push(GifFrameInfo {
                            left,
                            top,
                            width: fw,
                            height: fh,
                            delay_cs: delay,
                            disposal,
                            transparent,
                            interlaced: f & 0x40 != 0,
                            local,
                            data,
                        });
                    }
                    delay = 0;
                    disposal = 0;
                    transparent = None;
                }
                // Some writers pad with zeros between blocks.
                0x00 => pos += 1,
                _ => break,
            }
        }
        if frames.is_empty() {
            return Err(GifError::NoFrames);
        }
        if width == 0 || height == 0 {
            for f in &frames {
                width = width.max(f.left as usize + f.width as usize);
                height = height.max(f.top as usize + f.height as usize);
            }
        }
        let max_frame = frames
            .iter()
            .map(|f| f.width as usize * f.height as usize)
            .max()
            .unwrap_or(0);
        if width.saturating_mul(height) > max_pixels || max_frame > max_pixels {
            return Err(GifError::TooLarge);
        }
        Ok(GifDecoder {
            data: data.to_vec(),
            width,
            height,
            repeat,
            comments,
            frames,
            global,
            next: 0,
            canvas: vec![0; width * height * 4],
            saved: Vec::new(),
            pending_dispose: None,
            indices: Vec::new(),
            row_valid: Vec::new(),
            stream: Vec::new(),
            palette: Vec::new(),
        })
    }

    /// Restarts at the first frame.
    pub fn rewind(&mut self) {
        self.next = 0;
        self.canvas.iter_mut().for_each(|b| *b = 0);
        self.pending_dispose = None;
    }

    fn table(&self, t: Option<(usize, usize)>) -> Vec<[u8; 3]> {
        let Some((at, n)) = t else { return Vec::new() };
        let d = &self.data;
        (0..n)
            .map_while(|i| {
                d.get(at + 3 * i..at + 3 * i + 3)
                    .map(|c| [c[0], c[1], c[2]])
            })
            .collect()
    }

    /// Decodes the next frame's indices into `self.indices` (de-interlaced,
    /// `width * height` of the frame; pixels past the data keep `fill`).
    fn decode_indices(&mut self, k: usize, fill: u8) {
        let f = self.frames[k].clone();
        let (fw, fh) = (f.width as usize, f.height as usize);
        let n = fw * fh;
        self.palette = self.table(f.local.or(self.global));
        let mut linear = core::mem::take(&mut self.indices);
        linear.clear();
        linear.resize(n, fill);
        // Gather the sub-blocks.
        let d = &self.data;
        let mcs = d.get(f.data).copied().unwrap_or(0);
        let mut stream = core::mem::take(&mut self.stream);
        stream.clear();
        let mut p = f.data + 1;
        while let Some(&len) = d.get(p) {
            p += 1;
            if len == 0 {
                break;
            }
            let end = (p + len as usize).min(d.len());
            stream.extend_from_slice(&d[p..end]);
            p += len as usize;
        }
        let got = lzw_decode(&stream, mcs, &mut linear);
        self.stream = stream;
        // Pixels of linear row r that came from the data.
        let valid = |r: usize| got.saturating_sub(r * fw).min(fw) as u32;
        self.row_valid.clear();
        self.row_valid.resize(fh, 0);
        if f.interlaced {
            let mut out = vec![fill; n];
            let mut row = 0;
            for (start, step) in [(0, 8), (4, 8), (2, 4), (1, 2)] {
                let mut y = start;
                while y < fh {
                    out[y * fw..y * fw + fw].copy_from_slice(&linear[row * fw..row * fw + fw]);
                    self.row_valid[y] = valid(row);
                    row += 1;
                    y += step;
                }
            }
            self.indices = out;
        } else {
            for (y, v) in self.row_valid.iter_mut().enumerate() {
                *v = valid(y);
            }
            self.indices = linear;
        }
    }

    fn apply_pending_dispose(&mut self) {
        if let Some((disposal, [x0, y0, x1, y1])) = self.pending_dispose.take() {
            match disposal {
                2 => {
                    for y in y0..y1 {
                        self.canvas[(y * self.width + x0) * 4..(y * self.width + x1) * 4]
                            .iter_mut()
                            .for_each(|b| *b = 0);
                    }
                }
                3 if self.saved.len() == self.canvas.len() => {
                    self.canvas.copy_from_slice(&self.saved);
                }
                _ => {}
            }
        }
    }

    /// Decodes the next frame onto the canvas; returns its index, or
    /// `None` after the last. The canvas (`canvas()`) then holds the
    /// picture as shown while this frame is up.
    pub fn next_frame(&mut self) -> Option<usize> {
        let k = self.next;
        if k >= self.frames.len() {
            return None;
        }
        self.next += 1;
        self.apply_pending_dispose();
        let f = self.frames[k].clone();
        if f.disposal == 3 {
            self.saved.clear();
            self.saved.extend_from_slice(&self.canvas);
        }
        let t = f.transparent;
        self.decode_indices(k, t.unwrap_or(0));
        let (fw, fh) = (f.width as usize, f.height as usize);
        let (x0, y0) = (f.left as usize, f.top as usize);
        let x1 = (x0 + fw).min(self.width);
        let y1 = (y0 + fh).min(self.height);
        // Pixels past the decoded data are not drawn.
        for y in y0..y1 {
            let valid = x0 + self.row_valid[y - y0] as usize;
            for x in x0..x1.min(valid) {
                let v = self.indices[(y - y0) * fw + (x - x0)];
                if Some(v) == t {
                    continue;
                }
                if let Some(c) = self.palette.get(v as usize) {
                    let o = (y * self.width + x) * 4;
                    self.canvas[o..o + 4].copy_from_slice(&[c[0], c[1], c[2], 255]);
                }
            }
        }
        self.pending_dispose = Some((
            f.disposal,
            [
                x0.min(self.width),
                y0.min(self.height),
                x1.max(x0.min(self.width)),
                y1.max(y0.min(self.height)),
            ],
        ));
        Some(k)
    }

    /// The picture (RGBA) after the last `next_frame`.
    pub fn canvas(&self) -> &[u8] {
        &self.canvas
    }

    /// The next frame raw: its index, its indices (the frame's own
    /// rectangle, `width * height` of `frames[k]`, de-interlaced; pixels
    /// past the data are the transparent index, or 0) and its palette
    /// (local, else global). The canvas is not touched.
    pub fn next_raw(&mut self) -> Option<RawFrame<'_>> {
        let k = self.next;
        if k >= self.frames.len() {
            return None;
        }
        self.next += 1;
        let fill = self.frames[k].transparent.unwrap_or(0);
        self.decode_indices(k, fill);
        Some((k, &self.indices, &self.palette))
    }
}

/// Decodes GIF LZW data (`stream`: the sub-blocks joined) into `out`,
/// at most `out.len()` values. Returns how many were written. Stops at the
/// end-of-information code, at an impossible code, or at the end of data.
pub fn lzw_decode(stream: &[u8], min_code_size: u8, out: &mut [u8]) -> usize {
    let mcs = min_code_size as u32;
    if !(1..=11).contains(&mcs) {
        return 0;
    }
    let clear = 1u32 << mcs;
    let eoi = clear + 1;
    // prefix[c], suffix[c], first[c], len[c] for codes up to 4095.
    let mut prefix = [0u16; 4096];
    let mut suffix = [0u8; 4096];
    let mut first = [0u8; 4096];
    let mut length = [0u16; 4096];
    for c in 0..clear.min(256) as usize {
        suffix[c] = c as u8;
        first[c] = c as u8;
        length[c] = 1;
    }
    let mut size = mcs + 1;
    let mut next = clear + 2;
    let mut old: Option<u32> = None;
    let (mut acc, mut n, mut i) = (0u32, 0u32, 0usize);
    let mut o = 0usize;
    let limit = out.len();
    loop {
        while n < size {
            let Some(&b) = stream.get(i) else {
                return o;
            };
            acc |= (b as u32) << n;
            i += 1;
            n += 8;
        }
        let code = acc & ((1 << size) - 1);
        acc >>= size;
        n -= size;
        if code == clear {
            size = mcs + 1;
            next = clear + 2;
            old = None;
            continue;
        }
        if code == eoi {
            return o;
        }
        let emit = match old {
            None => {
                if code >= clear || length[code as usize] == 0 {
                    return o;
                }
                code
            }
            Some(p) => {
                if code < next {
                    if length[code as usize] == 0 {
                        return o;
                    }
                    if next < 4096 {
                        prefix[next as usize] = p as u16;
                        suffix[next as usize] = first[code as usize];
                        first[next as usize] = first[p as usize];
                        length[next as usize] = length[p as usize] + 1;
                        next += 1;
                        if next == 1 << size && size < 12 {
                            size += 1;
                        }
                    }
                    code
                } else if code == next && next < 4096 {
                    prefix[next as usize] = p as u16;
                    suffix[next as usize] = first[p as usize];
                    first[next as usize] = first[p as usize];
                    length[next as usize] = length[p as usize] + 1;
                    next += 1;
                    if next == 1 << size && size < 12 {
                        size += 1;
                    }
                    code
                } else {
                    return o;
                }
            }
        };
        // Write the string backwards into place.
        let len = length[emit as usize] as usize;
        let end = (o + len).min(limit);
        let mut c = emit;
        let mut pos = o + len;
        while pos > o {
            pos -= 1;
            if pos < end {
                out[pos] = suffix[c as usize];
            }
            c = prefix[c as usize] as u32;
        }
        o = end;
        old = Some(emit);
        if o >= limit {
            return o;
        }
    }
}
