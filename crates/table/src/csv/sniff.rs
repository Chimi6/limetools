//! Finding out how a CSV file is written, from its first bytes.

use crate::text::{json, trim};

/// Between equals the first wins: in `1;2,5` the comma is a decimal mark.
const SEPARATORS: [u8; 4] = *b";\t|,";
/// Records looked at.
const LOOK: usize = 200;
/// Rows among which the header is looked for.
const HEAD: usize = 20;

#[derive(Clone, Debug)]
pub struct Sniff {
    pub separator: u8,
    /// Some separator split the rows; false for a one-column file.
    pub split: bool,
    pub cr: bool,
    pub crlf: bool,
    /// Records before the header: titles, and a `sep=` line.
    pub skip: usize,
    pub sep_line: bool,
    pub header: bool,
    pub columns: usize,
    /// The first records, as read.
    pub rows: Vec<Vec<Vec<u8>>>,
}

/// Splits into records the simple way, with the reader's rule for quotes.
/// `cut` drops the last, perhaps unfinished, record.
fn records(b: &[u8], sep: u8, cr: bool, most: usize, cut: bool) -> Vec<Vec<Vec<u8>>> {
    let mut out = Vec::new();
    let mut row: Vec<Vec<u8>> = Vec::new();
    let mut i = 0;
    let eol = |i: usize| match b.get(i) {
        None => Some(0),
        Some(b'\n') => Some(1),
        Some(b'\r') if b.get(i + 1) == Some(&b'\n') => Some(2),
        Some(b'\r') if cr => Some(1),
        _ => None,
    };
    while out.len() < most && i < b.len() {
        let mut cell = Vec::new();
        let mut closed = false;
        if b[i] == b'"' {
            let mut j = i + 1;
            while let Some(&c) = b.get(j) {
                if c != b'"' {
                    cell.push(c);
                    j += 1;
                } else if b.get(j + 1) == Some(&b'"') {
                    cell.push(c);
                    j += 2;
                } else {
                    closed = eol(j + 1).is_some() || b.get(j + 1) == Some(&sep);
                    j += 1;
                    break;
                }
            }
            if closed {
                i = j;
            } else {
                cell.clear();
            }
        }
        if !closed {
            let from = i;
            while eol(i).is_none() && b[i] != sep {
                i += 1;
            }
            cell.extend_from_slice(&b[from..i]);
        }
        row.push(cell);
        match eol(i) {
            Some(n) => {
                let ended = n > 0;
                i += n;
                let r = std::mem::take(&mut row);
                if !(r.len() == 1 && r[0].is_empty()) && (ended || !cut) {
                    out.push(r);
                }
            }
            None => i += 1,
        }
    }
    if !row.is_empty() && !cut && out.len() < most {
        row.push(Vec::new());
        out.push(row);
    }
    out
}

/// The commonest width and how many rows have it.
fn width(rows: &[Vec<Vec<u8>>]) -> (usize, usize) {
    let mut best = (0, 0);
    for r in rows {
        let n = rows.iter().filter(|x| x.len() == r.len()).count();
        if n > best.1 || (n == best.1 && r.len() > best.0) {
            best = (r.len(), n);
        }
    }
    best
}

fn value_like(c: &[u8]) -> bool {
    let c = trim(c);
    c.first()
        .is_some_and(|b| b.is_ascii_digit() || b"+-(.$".contains(b))
        && c.iter().filter(|b| b.is_ascii_digit()).count() * 2 >= c.len()
}

/// `head`: the first bytes, 64 KB or so; `whole`: that is all of the file.
pub fn sniff(head: &[u8], whole: bool) -> Sniff {
    let b = head.strip_prefix(b"\xef\xbb\xbf").unwrap_or(head);
    let lf = b.contains(&b'\n');
    let crs = b.iter().filter(|&&c| c == b'\r').count();
    // One CR at the end of a cut piece may be half a CRLF.
    let cr = !lf && crs > usize::from(!whole && b.last() == Some(&b'\r'));
    let crlf = b.windows(2).any(|w| w == b"\r\n");
    let line = b.split(|&c| c == b'\n' || c == b'\r').next().unwrap_or(b"");
    let named = match line {
        [b's' | b'S', b'e' | b'E', b'p' | b'P', b'=', s] if *s < 0x80 && *s != b'"' => Some(*s),
        _ => None,
    };
    let mut best: Option<(usize, usize, u8, Vec<_>)> = None;
    if named.is_none() {
        for sep in SEPARATORS {
            let rows = records(b, sep, cr, LOOK, !whole);
            let (w, n) = width(&rows);
            if w < 2 {
                continue;
            }
            // Agreement first; between equals, more columns.
            let score = n * 100 / rows.len();
            if best
                .as_ref()
                .is_none_or(|x| (score / 10, w) > (x.0 / 10, x.1))
            {
                best = Some((score, w, sep, rows));
            }
        }
    }
    let (separator, split, rows) = match (named, best) {
        (Some(s), _) => (s, true, records(b, s, cr, LOOK, !whole)),
        (None, Some((_, _, s, rows))) => (s, true, rows),
        (None, None) => (b',', false, records(b, b',', cr, LOOK, !whole)),
    };
    let first = usize::from(named.is_some());
    let body = rows.get(first..).unwrap_or_default();
    let (columns, _) = width(body);
    let found = body.iter().take(HEAD).position(|r| r.len() == columns);
    let mut skip = first;
    let mut header = false;
    if let Some(at) = found {
        let r = &body[at];
        let filled = r.iter().filter(|c| !trim(c).is_empty()).count();
        let values = r.iter().filter(|c| value_like(c)).count();
        // A header row names things: no values in most of it, and mostly
        // filled (an unnamed index column is common).
        header = filled * 5 >= r.len() * 4 && values * 2 < r.len().max(1);
        if header && columns == 1 {
            // One column of words has a header only if the rest differs.
            header = body.len() == at + 1
                || body[at + 1..].iter().filter(|r| value_like(&r[0])).count() * 2
                    > body.len() - at - 1;
        }
        skip = first + at;
    }
    Sniff {
        separator,
        split,
        cr,
        crlf,
        skip,
        sep_line: named.is_some(),
        header,
        columns,
        rows: rows.into_iter().take(HEAD + 5).collect(),
    }
}

impl Sniff {
    pub fn to_json(&self) -> String {
        let mut o = format!(
            "{{\"separator\":{},\"split\":{},\"cr\":{},\"crlf\":{},\"skip\":{},\"sepLine\":{},\"header\":{},\"columns\":{},\"rows\":[",
            self.separator,
            self.split,
            self.cr,
            self.crlf,
            self.skip,
            self.sep_line,
            self.header,
            self.columns
        )
        .into_bytes();
        for (i, r) in self.rows.iter().enumerate() {
            o.extend_from_slice(if i > 0 { b",[" } else { b"[" });
            for (k, c) in r.iter().take(200).enumerate() {
                if k > 0 {
                    o.push(b',');
                }
                json(crate::text::cut(c, 300), &mut o);
            }
            o.push(b']');
        }
        o.extend_from_slice(b"]}");
        String::from_utf8(o).unwrap_or_default()
    }
}
