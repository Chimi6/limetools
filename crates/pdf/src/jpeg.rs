//! JPEG at the coefficient level: entropy decoding of baseline, extended
//! and progressive Huffman JPEGs (any number of components, restart
//! intervals) into quantised DCT coefficients, and writing them back as a
//! baseline JPEG with Huffman tables optimised for them. Nothing is
//! decoded to pixels, so nothing is lost.
//!
//! Two uses: redaction blanks the 8x8 blocks under a box (every other
//! block keeps its exact coefficients, so the picture outside the box is
//! bit-for-bit what it was, in any colour space, CMYK included), and the
//! compressor rewrites JPEGs with optimal Huffman tables (as `jpegtran
//! -optimize` does), losslessly.
//!
//! Written from ITU-T T.81 (Annex F for sequential and G for progressive
//! decoding, K.2 for optimal table generation) after reading libjpeg's
//! `jdhuff.c`/`jdphuff.c` and `jcphuff.c` and jpegtran.

/// Quantised coefficients in zigzag order, block by block.
pub struct Coefficients {
    pub width: usize,
    pub height: usize,
    pub components: Vec<Component>,
    /// Segments kept as they were (APPn, COM), in order, with markers.
    pub segments: Vec<Vec<u8>>,
    /// DQT segments, with markers.
    pub quant_segments: Vec<Vec<u8>>,
    pub quant: [[u16; 64]; 4],
    /// The Adobe APP14 transform flag, if there is one.
    pub adobe_transform: Option<u8>,
    pub jfif: bool,
}

pub struct Component {
    pub id: u8,
    pub h: usize,
    pub v: usize,
    pub tq: usize,
    /// Blocks across and down, padded to whole MCUs.
    pub bw: usize,
    pub bh: usize,
    pub blocks: Vec<[i16; 64]>,
}

type Fail = String;

#[derive(Clone, Default)]
struct Table {
    /// (length, value) for every 9-bit prefix that completes a code.
    fast: Vec<(u8, u8)>,
    maxcode: [i32; 18],
    valptr: [i32; 17],
    mincode: [i32; 17],
    values: Vec<u8>,
}

impl Table {
    fn new(counts: &[u8; 16], values: &[u8]) -> Result<Table, Fail> {
        let mut t = Table {
            fast: vec![(0, 0); 512],
            values: values.to_vec(),
            ..Table::default()
        };
        let mut code = 0i32;
        let mut k = 0i32;
        for l in 1..=16usize {
            let n = i32::from(counts[l - 1]);
            t.valptr[l] = k;
            t.mincode[l] = code;
            if n > 0 {
                for i in 0..n {
                    if l <= 9 {
                        let c = (code + i) << (9 - l);
                        for j in 0..(1 << (9 - l)) {
                            let idx = (c + j) as usize;
                            if idx < 512 {
                                t.fast[idx] =
                                    (l as u8, *values.get((k + i) as usize).unwrap_or(&0));
                            }
                        }
                    }
                }
                code += n;
                k += n;
                t.maxcode[l] = code - 1;
            } else {
                t.maxcode[l] = -1;
            }
            code <<= 1;
        }
        t.maxcode[17] = i32::MAX;
        if k as usize > values.len() {
            return Err("Huffman table".into());
        }
        Ok(t)
    }
}

struct Bits<'a> {
    data: &'a [u8],
    at: usize,
    acc: u64,
    count: u32,
    /// A marker was met: zeros from here.
    marker: bool,
}

impl<'a> Bits<'a> {
    fn new(data: &'a [u8], at: usize) -> Bits<'a> {
        Bits {
            data,
            at,
            acc: 0,
            count: 0,
            marker: false,
        }
    }

    fn fill(&mut self) {
        while self.count <= 56 {
            let mut byte = 0u8;
            if !self.marker && self.at < self.data.len() {
                byte = self.data[self.at];
                if byte == 0xFF {
                    let next = self.data.get(self.at + 1).copied().unwrap_or(0xD9);
                    if next == 0x00 {
                        self.at += 2;
                    } else {
                        self.marker = true;
                        byte = 0;
                    }
                } else {
                    self.at += 1;
                }
            }
            self.acc |= u64::from(byte) << (56 - self.count);
            self.count += 8;
        }
    }

    fn peek(&mut self, n: u32) -> u32 {
        if self.count < n {
            self.fill();
        }
        (self.acc >> (64 - n)) as u32
    }

    fn skip(&mut self, n: u32) {
        self.acc <<= n;
        self.count -= n;
    }

    fn bits(&mut self, n: u32) -> u32 {
        if n == 0 {
            return 0;
        }
        let v = self.peek(n);
        self.skip(n);
        v
    }

    fn bit(&mut self) -> bool {
        self.bits(1) == 1
    }

    fn decode(&mut self, t: &Table) -> Result<u8, Fail> {
        let p = self.peek(9) as usize;
        let (len, value) = t.fast[p];
        if len > 0 {
            self.skip(u32::from(len));
            return Ok(value);
        }
        let mut code = self.bits(9) as i32;
        for l in 10..=16usize {
            code = (code << 1) | self.bits(1) as i32;
            if code <= t.maxcode[l] {
                let i = (t.valptr[l] + code - t.mincode[l]) as usize;
                return t
                    .values
                    .get(i)
                    .copied()
                    .ok_or_else(|| "bad Huffman code".to_string());
            }
        }
        Err("bad Huffman code".into())
    }

    fn extend(&mut self, s: u8) -> i32 {
        if s == 0 {
            return 0;
        }
        let v = self.bits(u32::from(s)) as i32;
        if v < 1 << (s - 1) {
            v - (1 << s) + 1
        } else {
            v
        }
    }

    /// At a restart marker: drop the partial byte, step over RSTn.
    fn restart(&mut self) {
        self.acc = 0;
        self.count = 0;
        self.marker = false;
        // Find the marker.
        while self.at + 1 < self.data.len() {
            if self.data[self.at] == 0xFF && (0xD0..=0xD7).contains(&self.data[self.at + 1]) {
                self.at += 2;
                return;
            }
            if self.data[self.at] == 0xFF
                && self.data[self.at + 1] != 0
                && self.data[self.at + 1] != 0xFF
            {
                return;
            }
            self.at += 1;
        }
    }

    /// The position of the next marker after the entropy-coded data.
    fn end(&self) -> usize {
        let mut at = self.at;
        while at + 1 < self.data.len() {
            if self.data[at] == 0xFF
                && self.data[at + 1] != 0
                && !(0xD0..=0xD7).contains(&self.data[at + 1])
            {
                return at;
            }
            at += 1;
        }
        self.data.len()
    }
}

fn be16(d: &[u8], at: usize) -> usize {
    usize::from(u16::from_be_bytes([d[at], d[at + 1]]))
}

/// Reads a JPEG's coefficients.
pub fn read(data: &[u8]) -> Result<Coefficients, Fail> {
    if data.len() < 4 || data[0] != 0xFF || data[1] != 0xD8 {
        return Err("not a JPEG".into());
    }
    let mut c = Coefficients {
        width: 0,
        height: 0,
        components: Vec::new(),
        segments: Vec::new(),
        quant_segments: Vec::new(),
        quant: [[1; 64]; 4],
        adobe_transform: None,
        jfif: false,
    };
    let mut dc: [Option<Table>; 4] = Default::default();
    let mut ac: [Option<Table>; 4] = Default::default();
    let mut restart_interval = 0usize;
    let mut progressive = false;
    let mut eobrun = 0u32;
    let mut at = 2;
    let mut frame = false;
    loop {
        // Next marker.
        while at < data.len() && data[at] != 0xFF {
            at += 1;
        }
        while at < data.len() && data[at] == 0xFF {
            at += 1;
        }
        if at >= data.len() {
            break;
        }
        let marker = data[at];
        at += 1;
        if marker == 0xD9 {
            break;
        }
        if (0xD0..=0xD7).contains(&marker) || marker == 0x01 {
            continue;
        }
        if at + 2 > data.len() {
            return Err("truncated".into());
        }
        let len = be16(data, at);
        if len < 2 || at + len > data.len() {
            return Err("truncated segment".into());
        }
        let seg = &data[at + 2..at + len];
        match marker {
            0xC0..=0xC2 => {
                if seg.len() < 6 || seg[0] != 8 {
                    return Err("12-bit JPEG".into());
                }
                progressive = marker == 0xC2;
                c.height = be16(seg, 1);
                c.width = be16(seg, 3);
                let n = usize::from(seg[5]);
                if c.width == 0 || c.height == 0 || n == 0 || n > 4 || seg.len() < 6 + 3 * n {
                    return Err("frame".into());
                }
                for i in 0..n {
                    let s = &seg[6 + 3 * i..9 + 3 * i];
                    c.components.push(Component {
                        id: s[0],
                        h: usize::from(s[1] >> 4).clamp(1, 4),
                        v: usize::from(s[1] & 15).clamp(1, 4),
                        tq: usize::from(s[2] & 3),
                        bw: 0,
                        bh: 0,
                        blocks: Vec::new(),
                    });
                }
                let hmax = c.components.iter().map(|k| k.h).max().unwrap_or(1);
                let vmax = c.components.iter().map(|k| k.v).max().unwrap_or(1);
                let mcux = c.width.div_ceil(8 * hmax);
                let mcuy = c.height.div_ceil(8 * vmax);
                if mcux * mcuy * c.components.iter().map(|k| k.h * k.v).sum::<usize>() > 4_000_000 {
                    return Err("image too large".into());
                }
                for k in c.components.iter_mut() {
                    k.bw = mcux * k.h;
                    k.bh = mcuy * k.v;
                    k.blocks = vec![[0i16; 64]; k.bw * k.bh];
                }
                frame = true;
            }
            0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF => {
                return Err("lossless, hierarchical or arithmetic JPEG".into());
            }
            0xC4 => {
                let mut p = 0;
                while p + 17 <= seg.len() {
                    let class = seg[p] >> 4;
                    let id = usize::from(seg[p] & 3);
                    let mut counts = [0u8; 16];
                    counts.copy_from_slice(&seg[p + 1..p + 17]);
                    let total: usize = counts.iter().map(|&n| usize::from(n)).sum();
                    let values = seg.get(p + 17..p + 17 + total).ok_or("Huffman table")?;
                    let t = Table::new(&counts, values)?;
                    if class == 0 {
                        dc[id] = Some(t);
                    } else {
                        ac[id] = Some(t);
                    }
                    p += 17 + total;
                }
            }
            0xDB => {
                let mut p = 0;
                while p < seg.len() {
                    let precision = seg[p] >> 4;
                    let id = usize::from(seg[p] & 3);
                    let n = if precision == 0 { 64 } else { 128 };
                    let body = seg.get(p + 1..p + 1 + n).ok_or("quantisation table")?;
                    for k in 0..64 {
                        c.quant[id][k] = if precision == 0 {
                            u16::from(body[k])
                        } else {
                            u16::from_be_bytes([body[2 * k], body[2 * k + 1]])
                        };
                    }
                    p += 1 + n;
                }
                c.quant_segments.push(data[at - 2..at + len].to_vec());
            }
            0xDD => restart_interval = if seg.len() >= 2 { be16(seg, 0) } else { 0 },
            0xDA => {
                if !frame {
                    return Err("scan before frame".into());
                }
                let n = usize::from(*seg.first().ok_or("scan")?);
                if seg.len() < 1 + 2 * n + 3 {
                    return Err("scan".into());
                }
                let mut scan = Vec::new();
                for i in 0..n {
                    let id = seg[1 + 2 * i];
                    let tables = seg[2 + 2 * i];
                    let ci = c
                        .components
                        .iter()
                        .position(|k| k.id == id)
                        .ok_or("scan component")?;
                    scan.push((
                        ci,
                        usize::from(tables >> 4) & 3,
                        usize::from(tables & 15) & 3,
                    ));
                }
                let ss = usize::from(seg[1 + 2 * n]);
                let se = usize::from(seg[2 + 2 * n]).min(63);
                let ah = seg[3 + 2 * n] >> 4;
                let al = seg[3 + 2 * n] & 15;
                let start = at + len;
                let end = decode_scan(
                    &mut c,
                    data,
                    start,
                    &scan,
                    (ss, se, ah, al),
                    progressive,
                    &dc,
                    &ac,
                    restart_interval,
                    &mut eobrun,
                )?;
                at = end;
                continue;
            }
            0xE0..=0xEF | 0xFE => {
                if marker == 0xEE && seg.starts_with(b"Adobe") && seg.len() >= 12 {
                    c.adobe_transform = Some(seg[11]);
                }
                if marker == 0xE0 && seg.starts_with(b"JFIF") {
                    c.jfif = true;
                }
                c.segments.push(data[at - 2..at + len].to_vec());
            }
            _ => {}
        }
        at += len;
    }
    if !frame {
        return Err("no frame".into());
    }
    Ok(c)
}

#[allow(clippy::too_many_arguments)]
fn decode_scan(
    c: &mut Coefficients,
    data: &[u8],
    start: usize,
    scan: &[(usize, usize, usize)],
    (ss, se, ah, al): (usize, usize, u8, u8),
    progressive: bool,
    dc: &[Option<Table>; 4],
    ac: &[Option<Table>; 4],
    restart_interval: usize,
    eobrun: &mut u32,
) -> Result<usize, Fail> {
    let mut bits = Bits::new(data, start);
    let hmax = c.components.iter().map(|k| k.h).max().unwrap_or(1);
    let vmax = c.components.iter().map(|k| k.v).max().unwrap_or(1);
    let mut preds = [0i32; 4];
    *eobrun = 0;
    let single = scan.len() == 1;
    // The blocks of the scan in order: (component, block index).
    let (units_x, units_y) = if single {
        let k = &c.components[scan[0].0];
        let w = (c.width * k.h).div_ceil(hmax);
        let h = (c.height * k.v).div_ceil(vmax);
        (w.div_ceil(8), h.div_ceil(8))
    } else {
        (c.width.div_ceil(8 * hmax), c.height.div_ceil(8 * vmax))
    };
    let dc_tables: Vec<Option<&Table>> = scan.iter().map(|s| dc[s.1].as_ref()).collect();
    let ac_tables: Vec<Option<&Table>> = scan.iter().map(|s| ac[s.2].as_ref()).collect();
    let mut unit = 0usize;
    let total = units_x * units_y;
    while unit < total {
        if restart_interval > 0 && unit > 0 && unit % restart_interval == 0 {
            bits.restart();
            preds = [0; 4];
            *eobrun = 0;
        }
        let (ux, uy) = (unit % units_x, unit / units_x);
        for (si, &(ci, _, _)) in scan.iter().enumerate() {
            let (h, v, bw) = {
                let k = &c.components[ci];
                (k.h, k.v, k.bw)
            };
            let (nh, nv) = if single { (1, 1) } else { (h, v) };
            for by in 0..nv {
                for bx in 0..nh {
                    let (x, y) = if single {
                        (ux, uy)
                    } else {
                        (ux * h + bx, uy * v + by)
                    };
                    let index = y * bw + x;
                    let Some(block) = c.components[ci].blocks.get_mut(index) else {
                        continue;
                    };
                    if !progressive {
                        let dct = dc_tables[si].ok_or("missing DC table")?;
                        let act = ac_tables[si].ok_or("missing AC table")?;
                        let t = bits.decode(dct)?;
                        preds[si] += bits.extend(t);
                        block[0] = preds[si] as i16;
                        let mut k = 1;
                        while k < 64 {
                            let rs = bits.decode(act)?;
                            let (r, s) = (usize::from(rs >> 4), rs & 15);
                            if s == 0 {
                                if r == 15 {
                                    k += 16;
                                    continue;
                                }
                                break;
                            }
                            k += r;
                            if k > 63 {
                                break;
                            }
                            block[k] = bits.extend(s) as i16;
                            k += 1;
                        }
                    } else if ss == 0 {
                        if ah == 0 {
                            let dct = dc_tables[si].ok_or("missing DC table")?;
                            let t = bits.decode(dct)?;
                            preds[si] += bits.extend(t);
                            block[0] = (preds[si] << al) as i16;
                        } else if bits.bit() {
                            block[0] |= 1 << al;
                        }
                    } else if ah == 0 {
                        let act = ac_tables[si].ok_or("missing AC table")?;
                        if *eobrun > 0 {
                            *eobrun -= 1;
                            continue;
                        }
                        let mut k = ss;
                        while k <= se {
                            let rs = bits.decode(act)?;
                            let (r, s) = (u32::from(rs >> 4), rs & 15);
                            if s == 0 {
                                if r < 15 {
                                    *eobrun = (1 << r) - 1;
                                    if r > 0 {
                                        *eobrun += bits.bits(r);
                                    }
                                    break;
                                }
                                k += 16;
                                continue;
                            }
                            k += r as usize;
                            if k > 63 {
                                break;
                            }
                            block[k] = (bits.extend(s) * (1 << al)) as i16;
                            k += 1;
                        }
                    } else {
                        let act = ac_tables[si].ok_or("missing AC table")?;
                        refine_ac(&mut bits, act, block, ss, se, al, eobrun)?;
                    }
                }
            }
        }
        unit += 1;
    }
    Ok(bits.end())
}

fn refine_ac(
    bits: &mut Bits<'_>,
    t: &Table,
    block: &mut [i16; 64],
    ss: usize,
    se: usize,
    al: u8,
    eobrun: &mut u32,
) -> Result<(), Fail> {
    let p1 = 1i16 << al;
    let m1 = -1i16 << al;
    let mut k = ss;
    if *eobrun == 0 {
        while k <= se {
            let rs = bits.decode(t)?;
            let mut r = i32::from(rs >> 4);
            let s = rs & 15;
            let mut value = 0i16;
            if s != 0 {
                value = if bits.bit() { p1 } else { m1 };
            } else if r != 15 {
                *eobrun = 1 << r;
                if r > 0 {
                    *eobrun += bits.bits(r as u32);
                }
                break;
            }
            while k <= se {
                let coef = &mut block[k];
                if *coef != 0 {
                    if bits.bit() && (*coef & p1) == 0 {
                        *coef += if *coef >= 0 { p1 } else { m1 };
                    }
                } else {
                    r -= 1;
                    if r < 0 {
                        break;
                    }
                }
                k += 1;
            }
            if value != 0 && k <= 63 {
                block[k] = value;
            }
            k += 1;
        }
    }
    if *eobrun > 0 {
        while k <= se {
            let coef = &mut block[k];
            if *coef != 0 && bits.bit() && (*coef & p1) == 0 {
                *coef += if *coef >= 0 { p1 } else { m1 };
            }
            k += 1;
        }
        *eobrun -= 1;
    }
    Ok(())
}

impl Coefficients {
    /// Blanks every block that meets the pixel rectangle (columns x0..x1,
    /// rows y0..y1): AC zero, DC at black for grey, YCbCr and RGB, mid
    /// grey for four components.
    pub fn blank(&mut self, x0: usize, y0: usize, x1: usize, y1: usize) {
        let hmax = self.components.iter().map(|k| k.h).max().unwrap_or(1);
        let vmax = self.components.iter().map(|k| k.v).max().unwrap_or(1);
        let n = self.components.len();
        let ycc = match n {
            3 => self.adobe_transform.is_none_or(|t| t != 0),
            _ => false,
        };
        for (i, k) in self.components.iter_mut().enumerate() {
            let q0 = i32::from(self.quant[k.tq][0].max(1));
            let black = -((1024 + q0 / 2) / q0) as i16;
            let dc = match (n, ycc, i) {
                (1, _, _) => black,
                (3, true, 0) => black,
                (3, true, _) => 0,
                (3, false, _) => black,
                _ => 0,
            };
            let bx0 = (x0 * k.h / hmax) / 8;
            let by0 = (y0 * k.v / vmax) / 8;
            let bx1 = ((x1 * k.h).div_ceil(hmax)).div_ceil(8).min(k.bw);
            let by1 = ((y1 * k.v).div_ceil(vmax)).div_ceil(8).min(k.bh);
            for by in by0..by1 {
                for bx in bx0..bx1 {
                    let b = &mut k.blocks[by * k.bw + bx];
                    *b = [0; 64];
                    b[0] = dc;
                }
            }
        }
    }

    /// Writes a baseline JPEG with optimal Huffman tables.
    pub fn write(&self) -> Vec<u8> {
        let mut out = vec![0xFF, 0xD8];
        for s in &self.segments {
            out.extend_from_slice(s);
        }
        for q in &self.quant_segments {
            out.extend_from_slice(q);
        }
        // SOF0.
        let n = self.components.len();
        out.extend_from_slice(&[0xFF, 0xC0]);
        out.extend_from_slice(&((8 + 3 * n) as u16).to_be_bytes());
        out.push(8);
        out.extend_from_slice(&(self.height as u16).to_be_bytes());
        out.extend_from_slice(&(self.width as u16).to_be_bytes());
        out.push(n as u8);
        for k in &self.components {
            out.extend_from_slice(&[k.id, (k.h << 4 | k.v) as u8, k.tq as u8]);
        }
        let hmax = self.components.iter().map(|k| k.h).max().unwrap_or(1);
        let vmax = self.components.iter().map(|k| k.v).max().unwrap_or(1);
        // Baseline allows two tables of each kind: the first component
        // uses table 0, the others table 1.
        let class = |i: usize| usize::from(i > 0);
        let blocks_per_mcu: usize = self.components.iter().map(|k| k.h * k.v).sum();
        let scans: Vec<Vec<usize>> = if n > 1 && blocks_per_mcu <= 10 {
            vec![(0..n).collect()]
        } else {
            (0..n).map(|i| vec![i]).collect()
        };
        // Statistics.
        let mut dc_freq = [[0u32; 257]; 2];
        let mut ac_freq = [[0u32; 257]; 2];
        for scan in &scans {
            self.walk(scan, hmax, vmax, &mut |ci, block, pred| {
                let t = class(ci);
                let diff = i32::from(block[0]) - pred;
                dc_freq[t][category(diff) as usize] += 1;
                let mut run = 0;
                for &v in &block[1..] {
                    if v == 0 {
                        run += 1;
                        continue;
                    }
                    while run > 15 {
                        ac_freq[t][0xF0] += 1;
                        run -= 16;
                    }
                    ac_freq[t][(run << 4 | category(i32::from(v))) as usize] += 1;
                    run = 0;
                }
                if run > 0 {
                    ac_freq[t][0] += 1;
                }
            });
        }
        let tables_used = if n > 1 { 2 } else { 1 };
        let mut dc_codes = Vec::new();
        let mut ac_codes = Vec::new();
        for t in 0..tables_used {
            for (freq, class_id, codes) in [
                (&mut dc_freq[t], 0u8, &mut dc_codes),
                (&mut ac_freq[t], 1u8, &mut ac_codes),
            ] {
                let (counts, values) = optimal_table(freq);
                out.extend_from_slice(&[0xFF, 0xC4]);
                out.extend_from_slice(&((2 + 17 + values.len()) as u16).to_be_bytes());
                out.push(class_id << 4 | t as u8);
                out.extend_from_slice(&counts);
                out.extend_from_slice(&values);
                codes.push(code_table(&counts, &values));
            }
        }
        for scan in &scans {
            out.extend_from_slice(&[0xFF, 0xDA]);
            out.extend_from_slice(&((6 + 2 * scan.len()) as u16).to_be_bytes());
            out.push(scan.len() as u8);
            for &ci in scan {
                let t = class(ci) as u8;
                out.extend_from_slice(&[self.components[ci].id, t << 4 | t]);
            }
            out.extend_from_slice(&[0, 63, 0]);
            let mut w = BitWriter::default();
            self.walk(scan, hmax, vmax, &mut |ci, block, pred| {
                let t = class(ci);
                let (dcc, acc) = (&dc_codes[t], &ac_codes[t]);
                let diff = i32::from(block[0]) - pred;
                let s = category(diff);
                let (code, len) = dcc[s as usize];
                w.put(u32::from(code), u32::from(len));
                w.put(magnitude(diff, s), s);
                let mut run = 0;
                for &v in &block[1..] {
                    if v == 0 {
                        run += 1;
                        continue;
                    }
                    while run > 15 {
                        let (code, len) = acc[0xF0];
                        w.put(u32::from(code), u32::from(len));
                        run -= 16;
                    }
                    let s = category(i32::from(v));
                    let (code, len) = acc[(run << 4 | s) as usize];
                    w.put(u32::from(code), u32::from(len));
                    w.put(magnitude(i32::from(v), s), s);
                    run = 0;
                }
                if run > 0 {
                    let (code, len) = acc[0];
                    w.put(u32::from(code), u32::from(len));
                }
            });
            out.extend_from_slice(&w.finish());
        }
        out.extend_from_slice(&[0xFF, 0xD9]);
        out
    }

    /// Visits the blocks of a scan in order with each one's DC predictor.
    fn walk(
        &self,
        scan: &[usize],
        hmax: usize,
        vmax: usize,
        f: &mut dyn FnMut(usize, &[i16; 64], i32),
    ) {
        let mut preds = [0i32; 4];
        if scan.len() == 1 {
            let ci = scan[0];
            let k = &self.components[ci];
            let w = (self.width * k.h).div_ceil(hmax).div_ceil(8);
            let h = (self.height * k.v).div_ceil(vmax).div_ceil(8);
            for y in 0..h {
                for x in 0..w {
                    let b = &k.blocks[y * k.bw + x];
                    f(ci, b, preds[0]);
                    preds[0] = i32::from(b[0]);
                }
            }
            return;
        }
        let mcux = self.width.div_ceil(8 * hmax);
        let mcuy = self.height.div_ceil(8 * vmax);
        for my in 0..mcuy {
            for mx in 0..mcux {
                for (si, &ci) in scan.iter().enumerate() {
                    let k = &self.components[ci];
                    for by in 0..k.v {
                        for bx in 0..k.h {
                            let b = &k.blocks[(my * k.v + by) * k.bw + mx * k.h + bx];
                            f(ci, b, preds[si]);
                            preds[si] = i32::from(b[0]);
                        }
                    }
                }
            }
        }
    }
}

fn category(v: i32) -> u32 {
    32 - v.unsigned_abs().leading_zeros()
}

fn magnitude(v: i32, s: u32) -> u32 {
    if s == 0 {
        return 0;
    }
    let v = if v < 0 { v - 1 } else { v };
    (v as u32) & ((1 << s) - 1)
}

/// Code lengths limited to 16 bits from frequencies (T.81 K.2), as BITS
/// and HUFFVAL.
fn optimal_table(freq: &mut [u32; 257]) -> ([u8; 16], Vec<u8>) {
    freq[256] = 1;
    let mut codesize = [0usize; 257];
    let mut others = [-1i32; 257];
    loop {
        let mut c1 = -1i32;
        let mut v = u32::MAX;
        for (i, &f) in freq.iter().enumerate() {
            if f != 0 && f <= v {
                v = f;
                c1 = i as i32;
            }
        }
        let mut c2 = -1i32;
        v = u32::MAX;
        for (i, &f) in freq.iter().enumerate() {
            if f != 0 && f <= v && i as i32 != c1 {
                v = f;
                c2 = i as i32;
            }
        }
        if c2 < 0 {
            break;
        }
        let (c1u, c2u) = (c1 as usize, c2 as usize);
        freq[c1u] += freq[c2u];
        freq[c2u] = 0;
        let mut c = c1u;
        codesize[c] += 1;
        while others[c] >= 0 {
            c = others[c] as usize;
            codesize[c] += 1;
        }
        others[c] = c2;
        let mut c = c2u;
        codesize[c] += 1;
        while others[c] >= 0 {
            c = others[c] as usize;
            codesize[c] += 1;
        }
    }
    let mut bits = [0usize; 33];
    for &size in codesize.iter() {
        if size > 0 {
            bits[size.min(32)] += 1;
        }
    }
    let mut i = 32;
    while i > 16 {
        while bits[i] > 0 {
            let mut j = i - 2;
            while bits[j] == 0 {
                j -= 1;
            }
            bits[i] -= 2;
            bits[i - 1] += 1;
            bits[j + 1] += 2;
            bits[j] -= 1;
        }
        i -= 1;
    }
    // Remove the reserved code point.
    let mut i = 16;
    while bits[i] == 0 {
        i -= 1;
    }
    bits[i] -= 1;
    let mut counts = [0u8; 16];
    for l in 1..=16 {
        counts[l - 1] = bits[l] as u8;
    }
    let mut values = Vec::new();
    for size in 1..=32 {
        for (sym, &cs) in codesize.iter().enumerate().take(256) {
            if cs == size {
                values.push(sym as u8);
            }
        }
    }
    let total: usize = counts.iter().map(|&n| usize::from(n)).sum();
    values.truncate(total);
    (counts, values)
}

/// Code and length for each symbol.
fn code_table(counts: &[u8; 16], values: &[u8]) -> Vec<(u16, u8)> {
    let mut out = vec![(0u16, 0u8); 256];
    let mut code = 0u16;
    let mut k = 0;
    for l in 1..=16u8 {
        for _ in 0..counts[l as usize - 1] {
            if let Some(&v) = values.get(k) {
                out[usize::from(v)] = (code, l);
            }
            code = code.wrapping_add(1);
            k += 1;
        }
        code <<= 1;
    }
    out
}

#[derive(Default)]
struct BitWriter {
    out: Vec<u8>,
    acc: u64,
    count: u32,
}

impl BitWriter {
    fn put(&mut self, value: u32, len: u32) {
        if len == 0 {
            return;
        }
        self.acc = (self.acc << len) | u64::from(value & ((1u32 << len) - 1));
        self.count += len;
        while self.count >= 8 {
            let byte = (self.acc >> (self.count - 8)) as u8;
            self.out.push(byte);
            if byte == 0xFF {
                self.out.push(0);
            }
            self.count -= 8;
        }
    }

    fn finish(mut self) -> Vec<u8> {
        if self.count > 0 {
            let pad = 8 - self.count;
            self.put((1 << pad) - 1, pad);
        }
        self.out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(quality: u8, color: bool) -> Vec<u8> {
        let (w, h) = (45, 37);
        let mut pixels = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let v = ((x * 7 + y * 3) % 256) as u8;
                if color {
                    pixels.extend_from_slice(&[v, 255 - v, (x * y % 256) as u8]);
                } else {
                    pixels.push(v);
                }
            }
        }
        let image = sublime::image::Image {
            width: w as u32,
            height: h as u32,
            color: if color {
                sublime::image::ColorType::Rgb
            } else {
                sublime::image::ColorType::Gray
            },
            pixels,
        };
        let mut out = Vec::new();
        sublime::io::jpeg::writer::write_jpeg(&image, &mut out, quality).unwrap();
        out
    }

    #[test]
    fn transcoding_is_lossless() {
        for color in [false, true] {
            let jpeg = sample(80, color);
            let c = read(&jpeg).unwrap();
            let again = c.write();
            let (a, _) = sublime::io::jpeg::reader::read_jpeg(&jpeg).unwrap();
            let (b, _) = sublime::io::jpeg::reader::read_jpeg(&again).unwrap();
            assert_eq!(a.pixels, b.pixels);
            // And the coefficients themselves.
            let c2 = read(&again).unwrap();
            for (x, y) in c.components.iter().zip(&c2.components) {
                assert!(x.blocks == y.blocks);
            }
        }
    }

    #[test]
    fn blanking_touches_only_the_blocks_under_the_box() {
        let jpeg = sample(90, false);
        let mut c = read(&jpeg).unwrap();
        c.blank(8, 8, 16, 16);
        let out = c.write();
        let (a, _) = sublime::io::jpeg::reader::read_jpeg(&jpeg).unwrap();
        let (b, _) = sublime::io::jpeg::reader::read_jpeg(&out).unwrap();
        for y in 0..37 {
            for x in 0..45 {
                let (pa, pb) = (a.pixels[y * 45 + x], b.pixels[y * 45 + x]);
                if (8..16).contains(&x) && (8..16).contains(&y) {
                    assert!(pb < 8, "{x},{y}: {pb}");
                } else if !(0..24).contains(&x) || !(0..24).contains(&y) {
                    assert_eq!(pa, pb, "{x},{y}");
                }
            }
        }
    }

    /// Every JPEG in the corpus (when fetched) transcodes to the same
    /// pixels: baseline, progressive, restart intervals, subsampling.
    #[test]
    fn corpus_jpegs_transcode_losslessly() {
        let root =
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/pdf-corpus");
        let (mut same, mut refused, mut skipped) = (0, 0, 0);
        let mut differ = Vec::new();
        for dir in std::fs::read_dir(&root).into_iter().flatten().flatten() {
            for file in std::fs::read_dir(dir.path())
                .into_iter()
                .flatten()
                .flatten()
            {
                let Ok(bytes) = std::fs::read(file.path()) else {
                    continue;
                };
                let Ok(mut doc) = crate::Document::open(bytes, "") else {
                    continue;
                };
                for n in 1..doc.object_count() as u32 {
                    let Some(s) = doc.stream(n).cloned() else {
                        continue;
                    };
                    if !crate::raster::is_jpeg(&s.dict) {
                        continue;
                    }
                    let Ok(data) = s.decoded() else { continue };
                    let Ok(c) = read(&data) else {
                        refused += 1;
                        continue;
                    };
                    let again = c.write();
                    match (
                        sublime::io::jpeg::reader::read_jpeg(&data),
                        sublime::io::jpeg::reader::read_jpeg(&again),
                    ) {
                        (Ok((a, _)), Ok((b, _))) => {
                            if a.pixels == b.pixels {
                                same += 1;
                            } else {
                                differ.push(format!("{} {n}", file.path().display()));
                            }
                        }
                        (Ok(_), Err(e)) => {
                            differ.push(format!("{} {n}: {e}", file.path().display()))
                        }
                        _ => skipped += 1,
                    }
                }
            }
        }
        eprintln!(
            "corpus JPEGs: {same} identical, {refused} refused, {skipped} not readable by Sublime"
        );
        assert!(differ.is_empty(), "{differ:#?}");
    }

    /// A progressive 4:2:0 JPEG with a restart marker after every MCU
    /// (cjpeg -progressive -restart 1 -sample 2x2), 40 x 24.
    const PROGRESSIVE: &[&str] = &[
        "ffd8ffe000104a46494600010100000100010000ffdb0043000503040404030504040405050506070c08070707070f0b",
        "0b090c110f1212110f111113161c1713141a1511111821181a1d1d1f1f1f13172224221e241c1e1f1effdb0043010505",
        "050706070e08080e1e1411141e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e",
        "1e1e1e1e1e1e1e1e1e1e1e1e1e1effc20011080018002803012200021101031101ffc400190000020301000000000000",
        "000000000000000604050703ffc4001801000301010000000000000000000000000304050006ffdd00040003ffda000c",
        "03010002100310000001cd75143d381492e7c2620cd8872118bfffd0a0770ebcf44c40b2e9c05ddfffc4001e10000105",
        "000203000000000000000000000201030405211223002224ffdd00040005ffda0008010100010502861b4a1adfbb1183",
        "6275b3ffd0861b528809542a50e306f24e7fffd1861ad60d407c2c0a0f89d917ffc40023110001030303050100000000",
        "0000000000010203110004120541b20621315171b1ffdd00040003ffda0008010301013f012909664d36e1b9bc71d3b9",
        "3c4d7553eebd798b330991dbdc99afffd0d7965bd3178fcab43815a86d3c4d690734a947c927f4d7ffc4002211000103",
        "03030500000000000000000000010002040305121131f0415161b1c1ffda0008010201013f01bcdbf562936cc096f362",
        "a459c920e3dfd95fffd09f1d85ca5d061aa479f8546a0c1973a95fffc400241000010302050501000000000000000000",
        "010002030431111241b1c12242738291a1ffdd00040005ffda0008010100063f02414ad166c4efb82a2f6e1521d7a80f",
        "c5ffd059dd60a771b98ddb2a2f6e150b49c1accc5c7e2fffd14c8c775d4de276ca8dc6c337098f3ac72ec17fffc40020",
        "100002020103050000000000000000000000011121416171f03191a1c1f1ffda0008010100013f21a7461c64dd29bb93",
        "e8c70d569958872f967fffd0a7460e32cb0d66deb231c292baabc7096bd96753ffd1a743d4ad3b173c186fa0e8050ed9",
        "4680ee5b98c07fffdd00040003ffda000c0301000200030000001065c3ff00ffd00c2f7fffc4001e1101000201040300",
        "0000000000000000000100112141718191315161ffda0008010301013f106cf405afa09abfed8a03828839a9f91aab56",
        "a38e27ffd06b54a1c141ecc6cca099b7a688b6d05fadd3ffc4001b110100020301010000000000000000000001002111",
        "3151b1d1ffda0008010201013f10740201c69657c4b96b3cbecfffd0bb1df2308da924028587ffc4001d100100020203",
        "010100000000000000000001112100813141615110ffdd00040005ffda0008010100013f10dfb37e3261cfc4449a09a5",
        "f08e6d995fd49788247e974f99ffd0dbb3899d405f09ede0f5c5429982532d66d995fc025a1cca8e4b76e2f3ffd1dfb1",
        "edc039246208f5eeb97bf9ae3514ccb0025ac188616818a5e106b3ffd9",
    ];

    #[test]
    fn progressive_with_restarts() {
        let hex: String = PROGRESSIVE.concat();
        let jpeg: Vec<u8> = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect();
        let c = read(&jpeg).unwrap();
        let again = c.write();
        let (a, notes) = sublime::io::jpeg::reader::read_jpeg(&jpeg).unwrap();
        assert!(notes.progressive);
        let (b, _) = sublime::io::jpeg::reader::read_jpeg(&again).unwrap();
        assert_eq!(a.pixels, b.pixels);
    }
}
