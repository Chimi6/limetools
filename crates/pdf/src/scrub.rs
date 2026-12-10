//! Scrubbing redacted words out of everything that is not page content:
//! the information dictionary, XMP metadata, bookmarks, form field values,
//! annotation contents, the structure tree's alternate texts, named
//! destinations: every text string of every object, and every XMP
//! stream. Matching ignores case; each match is replaced.

use crate::cos::{Dictionary, Object, dict_get};
use crate::doc::{Document, Slot, Stream, decode_text, encode_text};

impl Document {
    /// Replaces every case-insensitive occurrence of each term in text
    /// strings and XMP packets with `replacement`. Returns how many
    /// strings or packets changed.
    pub fn scrub_text(&mut self, terms: &[String], replacement: &str) -> usize {
        let terms: Vec<String> = terms
            .iter()
            .map(|t| t.trim().to_lowercase())
            .filter(|t| !t.is_empty())
            .collect();
        if terms.is_empty() {
            return 0;
        }
        let mut changed = 0;
        for n in 1..self.slots.len() as u32 {
            self.load(n);
            match &mut self.slots[n as usize] {
                Slot::Object(o) => changed += scrub_object(o, &terms, replacement),
                Slot::Stream(s) => {
                    let mut dict = std::mem::take(&mut s.dict);
                    for (_, v) in dict.0.iter_mut() {
                        changed += scrub_object(v, &terms, replacement);
                    }
                    s.dict = dict;
                    let xml =
                        dict_get(&s.dict, b"Type").and_then(Object::as_name) == Some(b"Metadata");
                    if xml && let Ok(data) = s.decoded() {
                        let text = String::from_utf8_lossy(&data);
                        if let Some(new) = replace_all(&text, &terms, replacement) {
                            let mut d = s.dict.clone();
                            for key in [&b"Filter"[..], b"DecodeParms", b"Length"] {
                                crate::cos::dict_remove(&mut d, key);
                            }
                            *s = Stream::owned(d, new.into_bytes());
                            changed += 1;
                        }
                    }
                }
                _ => {}
            }
        }
        let mut trailer: Dictionary = std::mem::take(&mut self.trailer);
        for (key, v) in trailer.0.iter_mut() {
            if key.as_slice() != b"ID" {
                changed += scrub_object(v, &terms, replacement);
            }
        }
        self.trailer = trailer;
        changed
    }
}

fn scrub_object(o: &mut Object, terms: &[String], replacement: &str) -> usize {
    match o {
        Object::String(bytes) => {
            let text = decode_text(bytes);
            match replace_all(&text, terms, replacement) {
                Some(new) => {
                    *bytes = encode_text(&new);
                    1
                }
                None => 0,
            }
        }
        Object::Array(items) => items
            .iter_mut()
            .map(|i| scrub_object(i, terms, replacement))
            .sum(),
        Object::Dictionary(d) => {
            let mut n = 0;
            for (_, v) in d.0.iter_mut() {
                n += scrub_object(v, terms, replacement);
            }
            n
        }
        _ => 0,
    }
}

/// `text` with each term replaced (case ignored), or None if none occurs.
fn replace_all(text: &str, terms: &[String], replacement: &str) -> Option<String> {
    let lower = text.to_lowercase();
    // Lowercasing can change lengths outside ASCII; match on characters.
    let chars: Vec<char> = text.chars().collect();
    let lower_chars: Vec<char> = text
        .chars()
        .flat_map(|c| {
            let l: Vec<char> = c.to_lowercase().collect();
            if l.len() == 1 { l } else { vec![c] }
        })
        .collect();
    if !terms.iter().any(|t| lower.contains(t.as_str())) {
        return None;
    }
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    let mut hit = false;
    'outer: while i < chars.len() {
        for t in terms {
            let tc: Vec<char> = t.chars().collect();
            if !tc.is_empty()
                && lower_chars.len() >= i + tc.len()
                && lower_chars[i..i + tc.len()] == tc[..]
            {
                out.push_str(replacement);
                i += tc.len();
                hit = true;
                continue 'outer;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    hit.then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replaces_ignoring_case() {
        let terms = vec!["john smith".to_string()];
        assert_eq!(
            replace_all("Dear JOHN Smith,", &terms, "").as_deref(),
            Some("Dear ,")
        );
        assert_eq!(replace_all("Nobody", &terms, ""), None);
    }

    #[test]
    fn scrubs_info_and_bookmark_strings() {
        let mut doc = Document::new();
        doc.insert_page(0, 100.0, 100.0);
        doc.set_info("Author", Some("John Smith"));
        doc.set_info("Title", Some("Report"));
        let n = doc.scrub_text(&["smith".into()], "[redacted]");
        assert_eq!(n, 1);
        let info = doc.info();
        assert!(info.contains(&("Author".to_string(), "John [redacted]".to_string())));
    }
}
