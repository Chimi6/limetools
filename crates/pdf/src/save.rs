//! Writing a document: a full rewrite of what is reachable from the
//! catalog and the information dictionary (everything else, such as
//! replaced metadata or removed pages, is dropped), renumbered in the
//! order it is reached, so the same edits give the same bytes.
//!
//! Streams are copied without decoding (decrypted when the source was
//! encrypted); streams stored without a filter are compressed. Other
//! objects go into Flate-compressed object streams, indexed by a
//! cross-reference stream (PDF 1.5), unless a classic table is asked for.

use std::borrow::Cow;
use std::collections::HashSet;

use crate::Error;
use crate::cos::write::{write_dictionary, write_integer, write_object};
use crate::cos::{Dictionary, Object, dict, dict_set, flate, name};
use crate::crypt::{Encryptor, Permissions, md5};
use crate::doc::{Document, Slot};

/// Encrypting the output with AES-256 (revision 6).
#[derive(Debug, Clone)]
pub struct Encryption {
    pub user_password: String,
    pub owner_password: String,
    pub permissions: Permissions,
    /// Random bytes (32 or more) for the key, salts and IVs.
    pub seed: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct SaveOptions {
    /// Object streams and a cross-reference stream (smaller); otherwise a
    /// classic cross-reference table, readable by anything.
    pub object_streams: bool,
    /// Compress streams stored without a filter.
    pub compress: bool,
    pub encrypt: Option<Encryption>,
}

impl Default for SaveOptions {
    fn default() -> Self {
        SaveOptions {
            object_streams: true,
            compress: true,
            encrypt: None,
        }
    }
}

/// Objects per object stream.
const PER_OBJECT_STREAM: usize = 200;

impl Document {
    /// Rebuilds the page tree: one /Pages node over up to 64 pages, more
    /// levels above that, each page's /Parent set.
    fn build_page_tree(&mut self) -> Result<Vec<u32>, Error> {
        let catalog = self
            .catalog_number()
            .ok_or_else(|| Error::Damaged("no catalog".into()))?;
        // Pages listed twice become distinct objects (a page has one parent).
        let mut seen = HashSet::new();
        for i in 0..self.pages.len() {
            let page = self.pages[i];
            if !seen.insert(page) {
                let dictionary = self.dict(page).cloned().unwrap_or_default();
                self.pages[i] = self.add(Object::Dictionary(dictionary));
            }
        }
        let mut level: Vec<(u32, usize)> = self.pages.iter().map(|&p| (p, 1)).collect();
        let mut nodes = Vec::new();
        loop {
            let chunk = if level.len() <= 64 {
                level.len().max(1)
            } else {
                64
            };
            let mut next = Vec::new();
            for group in level.chunks(chunk).chain(if level.is_empty() {
                Some(&[][..])
            } else {
                None
            }) {
                let node = self.add(Object::Null);
                let count: usize = group.iter().map(|(_, c)| c).sum();
                for (kid, _) in group {
                    if let Some(d) = self.dict_mut(*kid) {
                        dict_set(d, b"Parent", Object::Reference(node, 0));
                    }
                }
                self.set(
                    node,
                    Object::Dictionary(dict(vec![
                        (b"Type", name(b"Pages")),
                        (
                            b"Kids",
                            Object::Array(
                                group
                                    .iter()
                                    .map(|(k, _)| Object::Reference(*k, 0))
                                    .collect(),
                            ),
                        ),
                        (b"Count", Object::Integer(count as i64)),
                    ])),
                );
                next.push((node, count));
                nodes.push(node);
            }
            if next.len() == 1 {
                let root = next[0].0;
                let catalog = self.dict_mut(catalog).expect("a catalog");
                dict_set(catalog, b"Pages", Object::Reference(root, 0));
                return Ok(nodes);
            }
            level = next;
        }
    }

    /// Writes the document.
    pub fn save(&mut self, options: &SaveOptions) -> Result<Vec<u8>, Error> {
        self.finish_fonts()?;
        self.settle_removed_pages();
        let tree = self.build_page_tree()?;
        let catalog = self
            .catalog_number()
            .ok_or_else(|| Error::Damaged("no catalog".into()))?;
        let info = match self.trailer.get(b"Info").cloned() {
            Some(Object::Reference(n, _)) if self.exists(n) => Some(n),
            Some(Object::Dictionary(d)) => Some(self.add(Object::Dictionary(d))),
            _ => None,
        };
        let page_set: HashSet<u32> = self.pages.iter().chain(&tree).copied().collect();

        // Reachability and the new numbering, breadth first.
        let mut renumber: Vec<u32> = vec![0; self.slots.len()];
        let mut order: Vec<u32> = Vec::new();
        let visit = |n: u32, renumber: &mut Vec<u32>, order: &mut Vec<u32>| {
            if renumber[n as usize] == 0 {
                order.push(n);
                renumber[n as usize] = order.len() as u32;
            }
        };
        visit(catalog, &mut renumber, &mut order);
        if let Some(info) = info {
            visit(info, &mut renumber, &mut order);
        }
        let mut cursor = 0;
        let mut refs = Vec::new();
        while cursor < order.len() {
            let n = order[cursor];
            cursor += 1;
            refs.clear();
            match self.slots.get(n as usize) {
                Some(Slot::Object(o)) => collect_refs(o, &mut refs),
                Some(Slot::Stream(s)) => collect_dict_refs(&s.dict, &mut refs),
                _ => {}
            }
            for &r in refs.iter() {
                if r as usize >= renumber.len() || renumber[r as usize] != 0 {
                    continue;
                }
                if !self.exists(r) {
                    continue;
                }
                // A number kept for something that never came.
                if matches!(self.slots.get(r as usize), Some(Slot::Object(Object::Null))) {
                    continue;
                }
                // A page that is no longer in the document (removed, or
                // reached through an outline or a link): not written.
                if !page_set.contains(&r) {
                    let kind = self
                        .dict(r)
                        .and_then(|d| d.get(b"Type"))
                        .and_then(Object::as_name);
                    if matches!(kind, Some(b"Page" | b"Pages")) {
                        continue;
                    }
                }
                visit(r, &mut renumber, &mut order);
            }
        }
        let renumbered = |n: u32, _: u16| -> Option<u32> {
            renumber.get(n as usize).copied().filter(|&m| m != 0)
        };

        // The identifier: the source's first part kept, a second derived
        // from what is written.
        let id0 = self.source_id().unwrap_or_else(|| {
            let mut seed = Vec::new();
            write_integer(&mut seed, order.len() as i64);
            write_integer(&mut seed, self.pages.len() as i64);
            if let Some(Slot::Object(o)) = self.slots.get(catalog as usize) {
                write_object(&mut seed, o, &mut |n, _| renumber.get(n as usize).copied());
            }
            md5::md5(&seed).to_vec()
        });

        let mut encryptor = options
            .encrypt
            .as_ref()
            .map(|e| Encryptor::new(&e.user_password, &e.owner_password, e.permissions, &e.seed));
        let estimate: usize = self.source.len() + order.len() * 64 + 1024;
        let mut out = Vec::with_capacity(estimate);
        let version = if encryptor.is_some() || self.version < 17 {
            17
        } else {
            self.version
        };
        out.extend_from_slice(b"%PDF-");
        out.push(b'0' + version / 10);
        out.push(b'.');
        out.push(b'0' + version % 10);
        out.extend_from_slice(b"\n%\xE2\xE3\xCF\xD3\n");

        let total = order.len() as u32;
        // Where each object went: (offset) or (object stream number, index).
        let mut places: Vec<(u8, u64, u32)> = vec![(0, 0, 0); total as usize + 1];
        let mut pending: Vec<(u32, Vec<u8>)> = Vec::new();
        let mut object_stream_count = 0u32;
        let flush_objects = |pending: &mut Vec<(u32, Vec<u8>)>,
                             out: &mut Vec<u8>,
                             places: &mut Vec<(u8, u64, u32)>,
                             encryptor: &mut Option<Encryptor>,
                             object_stream_count: &mut u32| {
            if pending.is_empty() {
                return;
            }
            *object_stream_count += 1;
            let number = total + *object_stream_count;
            let mut header = Vec::new();
            let mut body = Vec::new();
            for (index, (n, bytes)) in pending.iter().enumerate() {
                write_integer(&mut header, i64::from(*n));
                header.push(b' ');
                write_integer(&mut header, body.len() as i64);
                header.push(b' ');
                body.extend_from_slice(bytes);
                body.push(b'\n');
                if places.len() <= *n as usize {
                    places.resize(*n as usize + 1, (0, 0, 0));
                }
                places[*n as usize] = (2, u64::from(number), index as u32);
            }
            let first = header.len();
            header.extend_from_slice(&body);
            let mut data = flate(&header);
            if let Some(e) = encryptor.as_mut() {
                data = e.encrypt(&data);
            }
            let d = dict(vec![
                (b"Type", name(b"ObjStm")),
                (b"N", Object::Integer(pending.len() as i64)),
                (b"First", Object::Integer(first as i64)),
                (b"Filter", name(b"FlateDecode")),
                (b"Length", Object::Integer(data.len() as i64)),
            ]);
            if places.len() <= number as usize {
                places.resize(number as usize + 1, (0, 0, 0));
            }
            places[number as usize] = (1, out.len() as u64, 0);
            begin_object(out, number);
            write_dictionary(out, &d, &mut |n, _| Some(n));
            out.extend_from_slice(b"stream\n");
            out.extend_from_slice(&data);
            out.extend_from_slice(b"\nendstream\nendobj\n");
            pending.clear();
        };

        let mut renumber_fn = renumbered;
        for (k, &old) in order.iter().enumerate() {
            let new = k as u32 + 1;
            match &self.slots[old as usize] {
                Slot::Stream(stream) => {
                    let mut d = stream.dict.clone();
                    let mut data: Cow<[u8]> = stream.raw();
                    let filtered = d.get(b"Filter").is_some() || d.get(b"DecodeParms").is_some();
                    let metadata = d.get(b"Type").and_then(Object::as_name) == Some(b"Metadata");
                    if options.compress && !filtered && !metadata && data.len() >= 64 {
                        data = Cow::Owned(flate(&data));
                        dict_set(&mut d, b"Filter", name(b"FlateDecode"));
                    }
                    if let Some(e) = encryptor.as_mut() {
                        data = Cow::Owned(e.encrypt(&data));
                        let mut o = Object::Dictionary(d);
                        e.encrypt_object(&mut o);
                        d = match o {
                            Object::Dictionary(d) => d,
                            _ => unreachable!(),
                        };
                    }
                    dict_set(&mut d, b"Length", Object::Integer(data.len() as i64));
                    places[new as usize] = (1, out.len() as u64, 0);
                    begin_object(&mut out, new);
                    write_dictionary(&mut out, &d, &mut renumber_fn);
                    out.extend_from_slice(b"stream\n");
                    out.extend_from_slice(&data);
                    out.extend_from_slice(b"\nendstream\nendobj\n");
                }
                Slot::Object(object) => {
                    let mut object = Cow::Borrowed(object);
                    if old == catalog && encryptor.is_some() {
                        let mut c = object.into_owned();
                        if let Object::Dictionary(d) = &mut c {
                            dict_set(
                                d,
                                b"Extensions",
                                Object::Dictionary(dict(vec![(
                                    b"ADBE",
                                    Object::Dictionary(dict(vec![
                                        (b"BaseVersion", name(b"1.7")),
                                        (b"ExtensionLevel", Object::Integer(8)),
                                    ])),
                                )])),
                            );
                        }
                        object = Cow::Owned(c);
                    }
                    if options.object_streams {
                        let mut bytes = Vec::new();
                        write_object(&mut bytes, &object, &mut renumber_fn);
                        pending.push((new, bytes));
                        if pending.len() == PER_OBJECT_STREAM {
                            flush_objects(
                                &mut pending,
                                &mut out,
                                &mut places,
                                &mut encryptor,
                                &mut object_stream_count,
                            );
                        }
                    } else {
                        if let Some(e) = encryptor.as_mut() {
                            let mut o = object.into_owned();
                            e.encrypt_object(&mut o);
                            object = Cow::Owned(o);
                        }
                        places[new as usize] = (1, out.len() as u64, 0);
                        begin_object(&mut out, new);
                        write_object(&mut out, &object, &mut renumber_fn);
                        out.extend_from_slice(b"\nendobj\n");
                    }
                }
                _ => {
                    places[new as usize] = (1, out.len() as u64, 0);
                    begin_object(&mut out, new);
                    out.extend_from_slice(b"null\nendobj\n");
                }
            }
        }
        flush_objects(
            &mut pending,
            &mut out,
            &mut places,
            &mut encryptor,
            &mut object_stream_count,
        );

        let mut next = total + object_stream_count + 1;
        let encrypt_number = encryptor.as_ref().map(|e| {
            let n = next;
            next += 1;
            if places.len() <= n as usize {
                places.resize(n as usize + 1, (0, 0, 0));
            }
            places[n as usize] = (1, out.len() as u64, 0);
            begin_object(&mut out, n);
            write_dictionary(&mut out, &e.dictionary, &mut |n, _| Some(n));
            out.extend_from_slice(b"\nendobj\n");
            n
        });

        let mut id_seed = id0.clone();
        write_integer(&mut id_seed, out.len() as i64);
        write_integer(&mut id_seed, i64::from(next));
        let id1 = md5::md5(&id_seed).to_vec();
        let mut trailer = dict(vec![
            (b"Size", Object::Integer(i64::from(next))),
            (b"Root", Object::Reference(renumber[catalog as usize], 0)),
        ]);
        if let Some(info) = info {
            dict_set(
                &mut trailer,
                b"Info",
                Object::Reference(renumber[info as usize], 0),
            );
        }
        if let Some(n) = encrypt_number {
            dict_set(&mut trailer, b"Encrypt", Object::Reference(n, 0));
        }
        dict_set(
            &mut trailer,
            b"ID",
            Object::Array(vec![Object::String(id0), Object::String(id1)]),
        );
        let xref_at = out.len() as u64;
        if options.object_streams {
            let xref_number = next;
            places.resize(xref_number as usize + 1, (0, 0, 0));
            places[xref_number as usize] = (1, xref_at, 0);
            let max_offset = places
                .iter()
                .filter(|p| p.0 == 1)
                .map(|p| p.1)
                .max()
                .unwrap_or(0);
            let width = bytes_for(max_offset.max(u64::from(next)));
            let mut rows = Vec::with_capacity(places.len() * (width + 3));
            for (i, &(kind, second, third)) in places.iter().enumerate() {
                let (kind, second, third) = if i == 0 {
                    (0, 0, 65535)
                } else {
                    (kind, second, third)
                };
                rows.push(kind);
                rows.extend_from_slice(&second.to_be_bytes()[8 - width..]);
                rows.extend_from_slice(&(third as u16).to_be_bytes());
            }
            let data = flate(&rows);
            let mut d = trailer;
            dict_set(&mut d, b"Size", Object::Integer(places.len() as i64));
            let mut x = dict(vec![
                (b"Type", name(b"XRef")),
                (
                    b"W",
                    Object::Array(vec![
                        Object::Integer(1),
                        Object::Integer(width as i64),
                        Object::Integer(2),
                    ]),
                ),
                (b"Filter", name(b"FlateDecode")),
                (b"Length", Object::Integer(data.len() as i64)),
            ]);
            x.0.extend(d.0);
            begin_object(&mut out, xref_number);
            write_dictionary(&mut out, &x, &mut |n, _| Some(n));
            out.extend_from_slice(b"stream\n");
            out.extend_from_slice(&data);
            out.extend_from_slice(b"\nendstream\nendobj\n");
        } else {
            out.extend_from_slice(b"xref\n0 ");
            write_integer(&mut out, places.len() as i64);
            out.extend_from_slice(b"\n0000000000 65535 f\r\n");
            for &(kind, offset, _) in places.iter().skip(1) {
                if kind == 1 {
                    let text = offset.to_string();
                    out.resize(out.len() + 10usize.saturating_sub(text.len()), b'0');
                    out.extend_from_slice(text.as_bytes());
                    out.extend_from_slice(b" 00000 n\r\n");
                } else {
                    out.extend_from_slice(b"0000000000 65535 f\r\n");
                }
            }
            dict_set(&mut trailer, b"Size", Object::Integer(places.len() as i64));
            out.extend_from_slice(b"trailer\n");
            write_dictionary(&mut out, &trailer, &mut |n, _| Some(n));
            out.push(b'\n');
        }
        out.extend_from_slice(b"startxref\n");
        write_integer(&mut out, xref_at as i64);
        out.extend_from_slice(b"\n%%EOF\n");
        Ok(out)
    }
}

fn begin_object(out: &mut Vec<u8>, number: u32) {
    write_integer(out, i64::from(number));
    out.extend_from_slice(b" 0 obj\n");
}

fn bytes_for(value: u64) -> usize {
    let mut n = 1;
    while n < 8 && value >> (8 * n) != 0 {
        n += 1;
    }
    n
}

fn collect_refs(object: &Object, refs: &mut Vec<u32>) {
    match object {
        Object::Reference(n, _) => refs.push(*n),
        Object::Array(items) => items.iter().for_each(|i| collect_refs(i, refs)),
        Object::Dictionary(d) | Object::Stream(d, _) => collect_dict_refs(d, refs),
        _ => {}
    }
}

fn collect_dict_refs(d: &Dictionary, refs: &mut Vec<u32>) {
    for (_, v) in &d.0 {
        collect_refs(v, refs);
    }
}
