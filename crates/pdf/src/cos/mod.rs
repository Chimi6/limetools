//! The object layer ("COS"): PDF objects, the cross-reference data that
//! finds them, stream filters, and serialisation.
//!
//! **This is the seam with Sublime.** Objects (`Object`, `Dictionary`)
//! and the object parser (`Parser`) are Sublime's own
//! (`sublime::io::pdf::object`), as are the stream decoders
//! (`sublime::io::pdf::filter::decode`) and DEFLATE. What Sublime does not
//! have yet lives here, kept small, and is marked `TEMPORARY(sublime)`:
//!
//! - `xref`: Sublime's `Document` reads cross-reference tables, streams,
//!   object streams and rebuilds broken files, but keeps its trailer and
//!   entries private and refuses encrypted files, so an editor cannot use
//!   it. This loader does the same work with the entries exposed and
//!   decryption hooked in.
//! - `write`: Sublime's writer streams image and text pages; it has no
//!   general object serialiser, object streams or cross-reference streams.
//! - the dictionary helpers below (`dict_set`, `dict_remove`): Sublime's
//!   `Dictionary` has `get` only.
//!
//! Agreed with Sublime's maintainers (2026-12-10): the object model,
//! parsing, writing, filters, cross references, fonts, DEFLATE and
//! decryption-for-reading belong to Sublime, which will publish a stable
//! `sublime::pdf` facade after its 1.2.0 (with per-family features:
//! `default-features = false, features = ["pdf"]`). When it lands, this
//! module shrinks to re-exports of that facade and the TEMPORARY parts
//! here (and `crate::crypt::Decryptor`) are deleted. Editing (page
//! operations, drawing, saving a rewrite, encryption for writing) stays in
//! limetools.

pub mod write;
pub mod xref;

pub use sublime::io::pdf::object::{Dictionary, Object, Parser};

/// A dictionary's value for `key`.
#[inline]
pub fn dict_get<'a>(dictionary: &'a Dictionary, key: &[u8]) -> Option<&'a Object> {
    dictionary.get(key)
}

/// Sets `key` to `value`, in place when the key exists (order kept).
pub fn dict_set(dictionary: &mut Dictionary, key: &[u8], value: Object) {
    match dictionary.0.iter_mut().find(|(k, _)| k.as_slice() == key) {
        Some((_, slot)) => *slot = value,
        None => dictionary.0.push((key.to_vec(), value)),
    }
}

/// Removes `key`, returning its value.
pub fn dict_remove(dictionary: &mut Dictionary, key: &[u8]) -> Option<Object> {
    let at = dictionary.0.iter().position(|(k, _)| k.as_slice() == key)?;
    Some(dictionary.0.remove(at).1)
}

/// A mutable reference to `key`'s value.
pub fn dict_get_mut<'a>(dictionary: &'a mut Dictionary, key: &[u8]) -> Option<&'a mut Object> {
    dictionary
        .0
        .iter_mut()
        .find(|(k, _)| k.as_slice() == key)
        .map(|(_, v)| v)
}

pub fn name(text: &[u8]) -> Object {
    Object::Name(text.to_vec())
}

/// A dictionary from key and value pairs.
pub fn dict(entries: Vec<(&[u8], Object)>) -> Dictionary {
    Dictionary(entries.into_iter().map(|(k, v)| (k.to_vec(), v)).collect())
}

/// A number: an integer when it is whole and small, else a real.
pub fn number(value: f64) -> Object {
    if value.fract() == 0.0 && value.abs() < 1e15 {
        Object::Integer(value as i64)
    } else {
        Object::Real(value)
    }
}

/// zlib-wrapped DEFLATE, as /FlateDecode expects, from Sublime's
/// compressor.
pub fn flate(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() / 3 + 64);
    out.extend_from_slice(&[0x78, 0x9c]);
    sublime::io::deflate::deflate(data, &mut out);
    out.extend_from_slice(&sublime::io::png::adler32(data).to_be_bytes());
    out
}

/// A stream's data with its filters applied (Sublime's decoders; a final
/// DCT is left as JPEG bytes).
pub fn decode(dictionary: &Dictionary, raw: &[u8]) -> Result<Vec<u8>, String> {
    sublime::io::pdf::filter::decode(dictionary, raw).map_err(|e| e.0)
}
