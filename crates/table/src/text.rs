//! Small pieces for text held as UTF-8 bytes. Bytes that are not UTF-8 pass
//! through untouched.

/// The space characters that surround or group digits, as UTF-8.
const SPACES: [&[u8]; 8] = [
    "\u{a0}".as_bytes(),
    "\u{202f}".as_bytes(),
    "\u{2009}".as_bytes(),
    "\u{2007}".as_bytes(),
    "\u{200b}".as_bytes(),
    "\u{feff}".as_bytes(),
    "\u{3000}".as_bytes(),
    "\u{2003}".as_bytes(),
];

/// Bytes of white space at the start of `s` (0 when there is none).
#[inline]
pub fn space_at(s: &[u8]) -> usize {
    match s.first() {
        Some(b' ' | b'\t' | b'\r' | b'\n' | 0x0b | 0x0c) => 1,
        Some(0xc2 | 0xe2 | 0xe3 | 0xef) => SPACES
            .iter()
            .find(|w| s.starts_with(w))
            .map_or(0, |w| w.len()),
        _ => 0,
    }
}

fn space_before(s: &[u8]) -> usize {
    match s.last() {
        Some(b' ' | b'\t' | b'\r' | b'\n' | 0x0b | 0x0c) => 1,
        Some(0x80..=0xbf) => SPACES
            .iter()
            .find(|w| s.ends_with(w))
            .map_or(0, |w| w.len()),
        _ => 0,
    }
}

/// Without white space at either end, no-break and zero-width included.
pub fn trim(mut s: &[u8]) -> &[u8] {
    loop {
        match space_at(s) {
            0 => break,
            n => s = &s[n..],
        }
    }
    loop {
        match space_before(s) {
            0 => return s,
            n => s = &s[..s.len() - n],
        }
    }
}

/// Lower case, for comparing without regard to case. Not a display form.
pub fn fold(s: &[u8], out: &mut Vec<u8>) {
    out.clear();
    if s.is_ascii() {
        out.extend(s.iter().map(u8::to_ascii_lowercase));
        return;
    }
    let mut buf = [0u8; 4];
    for part in s.utf8_chunks() {
        for c in part.valid().chars() {
            // Final sigma and capital sharp s compare as their usual forms.
            match c {
                'ς' => out.extend_from_slice("σ".as_bytes()),
                _ => {
                    for l in c.to_lowercase() {
                        out.extend_from_slice(l.encode_utf8(&mut buf).as_bytes());
                    }
                }
            }
        }
        out.extend_from_slice(part.invalid());
    }
}

/// Where `needle` first is in `hay` at or after `from`. An empty needle is
/// never found.
pub fn find(hay: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    let (&first, rest) = needle.split_first()?;
    let last = hay.len().checked_sub(needle.len())?;
    let mut i = from;
    while i <= last {
        i += hay[i..=last].iter().position(|&b| b == first)?;
        if &hay[i + 1..i + needle.len()] == rest {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// Bytes of the character at the start of `s`, 1 for a stray byte.
pub fn char_len(s: &[u8]) -> usize {
    let want = match s.first() {
        None => return 0,
        Some(0xc2..=0xdf) => 2,
        Some(0xe0..=0xef) => 3,
        Some(0xf0..=0xf4) => 4,
        _ => 1,
    };
    let tail = s.iter().skip(1).take(want - 1);
    if s.len() >= want && tail.clone().all(|b| b & 0xc0 == 0x80) {
        want
    } else {
        1
    }
}

/// `s` cut to at most `max` bytes, on a character's border.
pub fn cut(s: &[u8], max: usize) -> &[u8] {
    if s.len() <= max {
        return s;
    }
    let mut n = max;
    while n > 0 && max - n < 4 && s[n] & 0xc0 == 0x80 {
        n -= 1;
    }
    &s[..n]
}

/// A JSON string of `s`; bytes that are not UTF-8 become U+FFFD.
pub fn json(s: &[u8], out: &mut Vec<u8>) {
    out.push(b'"');
    let text = String::from_utf8_lossy(s);
    for &b in text.as_bytes() {
        match b {
            b'"' => out.extend_from_slice(b"\\\""),
            b'\\' => out.extend_from_slice(b"\\\\"),
            b'\n' => out.extend_from_slice(b"\\n"),
            b'\r' => out.extend_from_slice(b"\\r"),
            b'\t' => out.extend_from_slice(b"\\t"),
            0..=0x1f => {
                const HEX: &[u8; 16] = b"0123456789abcdef";
                out.extend_from_slice(b"\\u00");
                out.push(HEX[(b >> 4) as usize]);
                out.push(HEX[(b & 15) as usize]);
            }
            _ => out.push(b),
        }
    }
    out.push(b'"');
}
