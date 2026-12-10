//! Finding objects: cross-reference tables and streams through every
//! revision (`/Prev`, hybrid `/XRefStm`), and a rebuild by scanning when
//! they are broken.
//!
//! TEMPORARY(sublime): `sublime::io::pdf::document::Document` does this
//! too, with the trailer and entries private and encrypted files refused;
//! this is the same method with both exposed, for an editor.

use super::{Dictionary, Object, Parser, dict_get};

/// Where an object lives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Entry {
    /// Not in the file (never written, or deleted by an update).
    Free,
    /// `n g obj` at this byte offset.
    Offset(usize),
    /// The `index`-th object of object stream `stream`.
    InStream { stream: u32, index: u32 },
}

pub struct Xref {
    /// By object number; numbers past the end are free.
    pub entries: Vec<Entry>,
    pub trailer: Dictionary,
    /// The table was rebuilt by scanning the file.
    pub rebuilt: bool,
    /// Object streams the scan found (their objects still to be indexed).
    pub object_streams: Vec<u32>,
}

/// The highest object number accepted (ISO 32000's implementation limit
/// is 8,388,607).
const MAX_NUMBER: u64 = 8_388_607;

impl Xref {
    fn set(&mut self, number: u64, entry: Entry, replace: bool) {
        if number > MAX_NUMBER {
            return;
        }
        let n = number as usize;
        if n >= self.entries.len() {
            self.entries.resize(n + 1, Entry::Free);
            self.entries[n] = entry;
            return;
        }
        if replace || self.entries[n] == Entry::Free {
            self.entries[n] = entry;
        }
    }
}

struct Cursor<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Cursor<'_> {
    fn skip(&mut self) {
        while let Some(&b) = self.bytes.get(self.at) {
            match b {
                0 | 9 | 10 | 12 | 13 | 32 => self.at += 1,
                b'%' => {
                    while let Some(&b) = self.bytes.get(self.at) {
                        if b == b'\n' || b == b'\r' {
                            break;
                        }
                        self.at += 1;
                    }
                }
                _ => break,
            }
        }
    }

    fn uint(&mut self) -> Option<u64> {
        self.skip();
        let start = self.at;
        let mut value: u64 = 0;
        while let Some(&b) = self.bytes.get(self.at) {
            if !b.is_ascii_digit() {
                break;
            }
            value = value.checked_mul(10)?.checked_add(u64::from(b - b'0'))?;
            self.at += 1;
        }
        (self.at > start).then_some(value)
    }

    fn keyword(&mut self, word: &[u8]) -> bool {
        self.skip();
        if self.bytes[self.at.min(self.bytes.len())..].starts_with(word) {
            self.at += word.len();
            true
        } else {
            false
        }
    }
}

pub fn find(haystack: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if needle.is_empty() || from >= haystack.len() {
        return None;
    }
    let first = needle[0];
    let mut at = from;
    while at + needle.len() <= haystack.len() {
        let next = haystack[at..haystack.len() - needle.len() + 1]
            .iter()
            .position(|&b| b == first)?;
        at += next;
        if &haystack[at..at + needle.len()] == needle {
            return Some(at);
        }
        at += 1;
    }
    None
}

fn rfind(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).rposition(|w| w == needle)
}

/// Reads the cross-reference data from the last revision back through
/// every earlier one; newer entries win.
pub fn read(bytes: &[u8]) -> Result<Xref, String> {
    let mut xref = Xref {
        entries: Vec::new(),
        trailer: Dictionary::default(),
        rebuilt: false,
        object_streams: Vec::new(),
    };
    let tail = bytes.len().saturating_sub(4096);
    let at = rfind(&bytes[tail..], b"startxref")
        .map(|at| at + tail)
        .ok_or("no startxref")?;
    let mut cursor = Cursor { bytes, at: at + 9 };
    let mut offset = cursor.uint().ok_or("bad startxref")? as usize;
    let mut seen = Vec::new();
    let mut trailers: Vec<Dictionary> = Vec::new();
    while !seen.contains(&offset) && seen.len() < 256 {
        seen.push(offset);
        let trailer = read_section(bytes, offset, &mut xref)?;
        if let Some(stream_at) = dict_get(&trailer, b"XRefStm").and_then(Object::as_integer) {
            let _ = read_section(bytes, stream_at as usize, &mut xref);
        }
        let previous = dict_get(&trailer, b"Prev").and_then(Object::as_integer);
        trailers.push(trailer);
        match previous {
            Some(previous) if previous >= 0 => offset = previous as usize,
            _ => break,
        }
    }
    let mut trailers = trailers.into_iter();
    let mut trailer = trailers.next().ok_or("no trailer")?;
    for older in trailers {
        for (key, value) in older.0 {
            if trailer.get(&key).is_none() && is_trailer_key(&key) {
                trailer.0.push((key, value));
            }
        }
    }
    xref.trailer = trailer;
    Ok(xref)
}

fn is_trailer_key(key: &[u8]) -> bool {
    matches!(key, b"Root" | b"Info" | b"ID" | b"Encrypt" | b"Size")
}

/// One section: a table and its trailer, or a cross-reference stream.
fn read_section(bytes: &[u8], offset: usize, xref: &mut Xref) -> Result<Dictionary, String> {
    let mut cursor = Cursor { bytes, at: offset };
    if cursor.keyword(b"xref") {
        loop {
            cursor.skip();
            if cursor.keyword(b"trailer") {
                let trailer = Parser::new(bytes, cursor.at).object().map_err(|e| e.0)?;
                return trailer
                    .as_dictionary()
                    .cloned()
                    .ok_or_else(|| "bad trailer".to_string());
            }
            let start = cursor.uint().ok_or("bad xref subsection")?;
            let count = cursor.uint().ok_or("bad xref subsection")?;
            // Each entry takes at least 18 bytes, whatever the count says.
            if count > (bytes.len() / 18) as u64 + 1 {
                return Err("xref subsection longer than the file".into());
            }
            for index in 0..count {
                let place = cursor.uint().ok_or("bad xref entry")?;
                let _generation = cursor.uint().ok_or("bad xref entry")?;
                cursor.skip();
                let kind = bytes.get(cursor.at).copied();
                cursor.at += 1;
                let number = start + index;
                match kind {
                    Some(b'n') if place > 0 => {
                        xref.set(number, Entry::Offset(place as usize), false)
                    }
                    Some(b'n' | b'f') => xref.set(number, Entry::Free, false),
                    _ => return Err("bad xref entry".into()),
                }
            }
        }
    }
    // A cross-reference stream (never encrypted; its /Length is direct).
    let (_, _, object) = Parser::new(bytes, offset)
        .indirect(&mut |length| length.as_integer().map(|n| n as usize))
        .map_err(|e| e.0)?;
    let Object::Stream(dictionary, range) = object else {
        return Err("cross-reference is neither a table nor a stream".into());
    };
    let data = super::decode(&dictionary, &bytes[range])?;
    let widths: Vec<usize> = dictionary
        .get(b"W")
        .and_then(Object::as_array)
        .map(|items| {
            items
                .iter()
                .map(|w| {
                    w.as_integer()
                        .and_then(|w| usize::try_from(w).ok())
                        .filter(|w| *w <= 8)
                        .unwrap_or(usize::MAX)
                })
                .collect()
        })
        .unwrap_or_default();
    if widths.len() != 3 || widths.contains(&usize::MAX) {
        return Err("bad cross-reference stream widths".into());
    }
    let size = dictionary
        .get(b"Size")
        .and_then(Object::as_integer)
        .unwrap_or(0);
    let index: Vec<i64> = dictionary
        .get(b"Index")
        .and_then(Object::as_array)
        .map(|items| items.iter().filter_map(Object::as_integer).collect())
        .unwrap_or_else(|| vec![0, size]);
    let row = widths.iter().sum::<usize>();
    if row == 0 {
        return Err("empty cross-reference rows".into());
    }
    let field = |bytes: &[u8]| bytes.iter().fold(0u64, |v, &b| v << 8 | u64::from(b));
    let mut rows = data.chunks_exact(row);
    for pair in index.chunks_exact(2) {
        let (first, count) = (pair[0].max(0) as u64, pair[1].max(0) as u64);
        for number in first..first.saturating_add(count) {
            let Some(entry) = rows.next() else { break };
            let kind = if widths[0] == 0 {
                1
            } else {
                field(&entry[..widths[0]])
            };
            let second = field(&entry[widths[0]..widths[0] + widths[1]]);
            let third = field(&entry[widths[0] + widths[1]..]);
            match kind {
                0 => xref.set(number, Entry::Free, false),
                1 => xref.set(number, Entry::Offset(second as usize), false),
                2 => xref.set(
                    number,
                    Entry::InStream {
                        stream: second.min(MAX_NUMBER) as u32,
                        index: third.min(u64::from(u32::MAX)) as u32,
                    },
                    false,
                ),
                _ => {}
            }
        }
    }
    Ok(dictionary)
}

/// Rebuilds the cross references by scanning for `n g obj` (a later
/// definition wins, as in an incremental update), and the trailer from
/// the last `trailer` or cross-reference stream naming a /Root.
pub fn rebuild(bytes: &[u8]) -> Result<Xref, String> {
    let mut xref = Xref {
        entries: Vec::new(),
        trailer: Dictionary::default(),
        rebuilt: true,
        object_streams: Vec::new(),
    };
    let mut trailer: Option<Dictionary> = None;
    let mut catalog: Option<u32> = None;
    let mut at = 0;
    while let Some(found) = find(bytes, b"obj", at) {
        at = found + 3;
        // `obj` must end a word, and `number generation` come before it.
        if bytes
            .get(found + 3)
            .is_some_and(|&b| b.is_ascii_alphanumeric())
        {
            continue;
        }
        let Some(start) = object_start(bytes, found) else {
            continue;
        };
        let mut parser = Parser::new(bytes, start);
        let Ok((number, _, object)) = parser.indirect(&mut |_| None) else {
            continue;
        };
        xref.set(u64::from(number), Entry::Offset(start), true);
        if let Some(dictionary) = object.as_dictionary() {
            match dictionary.get(b"Type").and_then(Object::as_name) {
                Some(b"ObjStm") => xref.object_streams.push(number),
                Some(b"XRef") if dictionary.get(b"Root").is_some() => {
                    trailer = Some(dictionary.clone())
                }
                Some(b"Catalog") => catalog = Some(number),
                _ => {}
            }
        }
        at = at.max(parser.at);
    }
    let mut search = 0;
    while let Some(found) = find(bytes, b"trailer", search) {
        search = found + 7;
        if let Ok(Object::Dictionary(dictionary)) = Parser::new(bytes, found + 7).object() {
            if dictionary.get(b"Root").is_some() {
                trailer = Some(dictionary);
            }
        }
    }
    let mut trailer = match (trailer, catalog) {
        (Some(trailer), _) => trailer,
        (None, Some(number)) => Dictionary(vec![(b"Root".to_vec(), Object::Reference(number, 0))]),
        (None, None) => Dictionary::default(),
    };
    // A trailer whose /Root is gone but a catalog survives: use it.
    if let (Some(Object::Reference(root, _)), Some(number)) = (trailer.get(b"Root"), catalog) {
        if xref
            .entries
            .get(*root as usize)
            .is_none_or(|e| *e == Entry::Free)
        {
            super::dict_set(&mut trailer, b"Root", Object::Reference(number, 0));
        }
    }
    xref.trailer = trailer;
    Ok(xref)
}

/// The start of `n g obj` given where `obj` is, when the two numbers are
/// there.
fn object_start(bytes: &[u8], obj: usize) -> Option<usize> {
    let mut at = obj;
    let mut back_over = |digits_needed: bool| -> Option<()> {
        let end = at;
        while at > 0 && matches!(bytes[at - 1], b' ' | b'\t' | b'\r' | b'\n' | 0 | 12) {
            at -= 1;
        }
        if digits_needed && at == end && end != obj {
            return None;
        }
        let digits_end = at;
        while at > 0 && bytes[at - 1].is_ascii_digit() {
            at -= 1;
        }
        (at < digits_end).then_some(())
    };
    back_over(false)?;
    back_over(true)?;
    // The object number must start a token.
    if at > 0 && bytes[at - 1].is_ascii_alphanumeric() {
        return None;
    }
    Some(at)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn object_start_backs_over_two_numbers() {
        let text = b"xx\n12 0 obj<<>>endobj";
        let obj = find(text, b"obj", 0).unwrap();
        assert_eq!(object_start(text, obj), Some(3));
        assert_eq!(object_start(b"a0 obj", 3), None);
    }
}
