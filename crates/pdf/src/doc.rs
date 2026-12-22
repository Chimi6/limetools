//! A document being edited: its objects (loaded from the file when first
//! needed, or made here), its pages in order, and what has been added.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use crate::Error;
use crate::cos::xref::{self, Entry};
use crate::cos::{Dictionary, Object, Parser, dict, dict_get, dict_remove, dict_set, name, number};
use crate::crypt::{Decryptor, Security};

/// A file's bytes, shared by every document that copies from it.
pub type Source = Rc<Vec<u8>>;

/// A stream's data.
#[derive(Clone)]
pub enum Data {
    /// Bytes in a source file, still filtered and, when `crypt` is set,
    /// encrypted under that object's key.
    File {
        source: Source,
        start: usize,
        end: usize,
        crypt: Option<(Rc<Decryptor>, u32, u16)>,
    },
    /// Bytes in memory, filtered as the dictionary says, not encrypted.
    Owned(Rc<Vec<u8>>),
}

#[derive(Clone)]
pub struct Stream {
    pub dict: Dictionary,
    pub data: Data,
}

impl Stream {
    pub fn owned(dict: Dictionary, data: Vec<u8>) -> Stream {
        Stream {
            dict,
            data: Data::Owned(Rc::new(data)),
        }
    }

    /// The data as stored (filtered), decrypted.
    pub fn raw(&self) -> std::borrow::Cow<'_, [u8]> {
        match &self.data {
            Data::Owned(bytes) => std::borrow::Cow::Borrowed(bytes.as_slice()),
            Data::File {
                source,
                start,
                end,
                crypt,
            } => {
                let bytes = &source[*start..*end];
                match crypt {
                    Some((decryptor, number, generation)) => std::borrow::Cow::Owned(
                        decryptor.decrypt_stream(*number, *generation, &self.dict, bytes),
                    ),
                    None => std::borrow::Cow::Borrowed(bytes),
                }
            }
        }
    }

    /// The data with its filters applied.
    pub fn decoded(&self) -> Result<Vec<u8>, Error> {
        let raw = self.raw();
        if dict_get(&self.dict, b"Filter").is_none() {
            return Ok(raw.into_owned());
        }
        crate::cos::decode(&self.dict, &raw).map_err(Error::Damaged)
    }
}

pub(crate) enum Slot {
    Free,
    Pending(Entry),
    Object(Object),
    Stream(Stream),
}

/// A page's geometry, as it will be shown.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PageInfo {
    /// [x0, y0, x1, y1], normalised so x0 <= x1 and y0 <= y1.
    pub media_box: [f64; 4],
    /// The crop box, or the media box when there is none.
    pub crop_box: [f64; 4],
    /// 0, 90, 180 or 270.
    pub rotation: i32,
}

static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

pub struct Document {
    pub(crate) id: u64,
    pub(crate) source: Source,
    pub(crate) slots: Vec<Slot>,
    pub(crate) trailer: Dictionary,
    pub(crate) crypt: Option<Rc<Decryptor>>,
    pub(crate) pages: Vec<u32>,
    /// The header's version, as two digits (17 for 1.7).
    pub(crate) version: u8,
    pub(crate) rebuilt: bool,
    /// Object streams already unpacked.
    unpacked: HashSet<u32>,
    /// What was copied from other documents: (document, number) to ours.
    pub(crate) copied: HashMap<(u64, u32), u32>,
    /// Each drawn-on page's overlay content stream.
    pub(crate) overlays: HashMap<u32, u32>,
    /// Pages whose resource dictionaries are their own (copied on write).
    pub(crate) own_resources: HashSet<u32>,
    pub(crate) fonts: Vec<crate::font::FontEntry>,
    pub(crate) images: Vec<crate::image::ImageEntry>,
    pub(crate) graphics_states: HashMap<(u32, u32, u8), u32>,
    /// Form fields and bookmarks of copied and removed pages (`carry`).
    pub(crate) carry: crate::carry::CarryState,
    /// Named destinations by name, read when first needed.
    pub(crate) destinations: Option<Vec<(Vec<u8>, Object)>>,
    #[cfg(feature = "full")]
    pub(crate) forms: crate::forms::FormState,
    /// Lookups under way (a /Length that leads back to its stream, an
    /// object stream inside itself).
    depth: u32,
}

impl Document {
    /// A new, empty document.
    pub fn new() -> Document {
        let mut document = Document::empty(Rc::new(Vec::new()));
        let pages = document.add(Object::Dictionary(dict(vec![
            (b"Type", name(b"Pages")),
            (b"Kids", Object::Array(Vec::new())),
            (b"Count", Object::Integer(0)),
        ])));
        let catalog = document.add(Object::Dictionary(dict(vec![
            (b"Type", name(b"Catalog")),
            (b"Pages", Object::Reference(pages, 0)),
        ])));
        dict_set(
            &mut document.trailer,
            b"Root",
            Object::Reference(catalog, 0),
        );
        document
    }

    fn empty(source: Source) -> Document {
        Document {
            id: NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            source,
            slots: vec![Slot::Free],
            trailer: Dictionary::default(),
            crypt: None,
            pages: Vec::new(),
            version: 17,
            rebuilt: false,
            unpacked: HashSet::new(),
            copied: HashMap::new(),
            overlays: HashMap::new(),
            own_resources: HashSet::new(),
            fonts: Vec::new(),
            images: Vec::new(),
            graphics_states: HashMap::new(),
            carry: Default::default(),
            destinations: None,
            #[cfg(feature = "full")]
            forms: Default::default(),
            depth: 0,
        }
    }

    /// Opens a PDF. An encrypted one needs its user or owner password
    /// (often empty: a file that only restricts printing or copying).
    pub fn open(bytes: Vec<u8>, password: &str) -> Result<Document, Error> {
        // The header may be late or missing (viewers open such files when
        // objects are there to find).
        let header = match xref::find(&bytes[..bytes.len().min(1024)], b"%PDF-", 0) {
            Some(at) => at,
            None if xref::find(&bytes, b" obj", 0).is_some() => usize::MAX - 8,
            None => return Err(Error::NotPdf),
        };
        let version = match bytes.get(header.saturating_add(5)..header.saturating_add(8)) {
            Some([major @ b'1'..=b'9', b'.', minor @ b'0'..=b'9']) => {
                (major - b'0') * 10 + (minor - b'0')
            }
            _ => 17,
        };
        let source: Source = Rc::new(bytes);
        let mut document = Document::empty(source);
        document.version = version;
        let read = xref::read(&document.source);
        match read {
            Ok(table) => document.install(table),
            Err(_) => document.rebuild()?,
        }
        document.unlock(password)?;
        if document.catalog_number().is_none() && !document.rebuilt {
            document.rebuild()?;
        }
        let catalog = document
            .catalog_number()
            .ok_or_else(|| Error::Damaged("no catalog".into()))?;
        if document.flatten_pages(catalog).is_err()
            || (document.pages.is_empty() && !document.rebuilt)
        {
            if !document.rebuilt {
                document.rebuild()?;
                let catalog = document
                    .catalog_number()
                    .ok_or_else(|| Error::Damaged("no catalog".into()))?;
                document.flatten_pages(catalog)?;
            } else {
                return Err(Error::Damaged("no page tree".into()));
            }
        }
        Ok(document)
    }

    fn install(&mut self, table: xref::Xref) {
        self.slots = table
            .entries
            .iter()
            .map(|entry| match entry {
                Entry::Free => Slot::Free,
                other => Slot::Pending(*other),
            })
            .collect();
        if self.slots.is_empty() {
            self.slots.push(Slot::Free);
        }
        self.slots[0] = Slot::Free;
        self.trailer = table.trailer;
        self.rebuilt = table.rebuilt;
        for stream in table.object_streams {
            self.index_object_stream(stream);
        }
    }

    /// Replaces the cross references with a scan of the file (objects
    /// already loaded or changed are kept).
    fn rebuild(&mut self) -> Result<(), Error> {
        let table = xref::rebuild(&self.source).map_err(Error::Damaged)?;
        let keep_trailer = std::mem::take(&mut self.trailer);
        let old = std::mem::take(&mut self.slots);
        self.install(table);
        for (number, slot) in old.into_iter().enumerate() {
            if matches!(slot, Slot::Object(_) | Slot::Stream(_)) {
                if number >= self.slots.len() {
                    self.slots.resize_with(number + 1, || Slot::Free);
                }
                self.slots[number] = slot;
            }
        }
        if self.trailer.get(b"Root").is_none() {
            self.trailer = keep_trailer;
        }
        self.unpacked.clear();
        if self.trailer.get(b"Root").is_none() {
            return Err(Error::Damaged("no catalog found".into()));
        }
        Ok(())
    }

    fn unlock(&mut self, password: &str) -> Result<(), Error> {
        let Some(encrypt) = self.trailer.get(b"Encrypt").cloned() else {
            return Ok(());
        };
        let encrypt = match self.resolve(&encrypt) {
            Object::Dictionary(d) => d,
            _ => return Err(Error::Damaged("bad /Encrypt".into())),
        };
        let id0 = match self.trailer.get(b"ID").and_then(Object::as_array) {
            Some([Object::String(first), ..]) => first.clone(),
            _ => Vec::new(),
        };
        let decryptor = Decryptor::open(&encrypt, &id0, password).map_err(|e| match e {
            crate::crypt::CryptError::Password => Error::Password,
            crate::crypt::CryptError::Unsupported => {
                Error::Unsupported("this kind of encryption".into())
            }
        })?;
        // The /Encrypt dictionary itself, read above, stays in the clear.
        self.crypt = Some(Rc::new(decryptor));
        Ok(())
    }

    /// The encryption the file was opened through, if any.
    pub fn security(&self) -> Option<Security> {
        self.crypt.as_ref().map(|c| c.security)
    }

    pub(crate) fn catalog_number(&mut self) -> Option<u32> {
        // A catalog written directly into the trailer becomes an object.
        if let Some(Object::Dictionary(d)) = self.trailer.get(b"Root").cloned() {
            let n = self.add(Object::Dictionary(d));
            dict_set(&mut self.trailer, b"Root", Object::Reference(n, 0));
        }
        let Some(Object::Reference(number, _)) = self.trailer.get(b"Root").cloned() else {
            return None;
        };
        matches!(self.get(number), Some(Object::Dictionary(_))).then_some(number)
    }

    // ---- objects ---------------------------------------------------------

    /// Adds an object, returning its number.
    pub fn add(&mut self, object: Object) -> u32 {
        self.slots.push(Slot::Object(object));
        (self.slots.len() - 1) as u32
    }

    pub fn add_stream(&mut self, stream: Stream) -> u32 {
        self.slots.push(Slot::Stream(stream));
        (self.slots.len() - 1) as u32
    }

    fn reserve(&mut self) -> u32 {
        self.add(Object::Null)
    }

    /// Replaces object `number`.
    pub fn set(&mut self, number: u32, object: Object) {
        if let Some(slot) = self.slots.get_mut(number as usize) {
            *slot = Slot::Object(object);
        }
    }

    pub fn set_stream(&mut self, number: u32, stream: Stream) {
        if let Some(slot) = self.slots.get_mut(number as usize) {
            *slot = Slot::Stream(stream);
        }
    }

    /// Makes sure object `number` is read from the file.
    pub(crate) fn load(&mut self, number: u32) {
        let index = number as usize;
        // A reference past the table: the table is truncated or wrong
        // (its /Size too small), so the file is scanned once.
        if index >= self.slots.len() && !self.rebuilt && self.depth == 0 && index <= 8_388_607 {
            if self.rebuild().is_ok() && index < self.slots.len() {
                self.load(number);
            }
            return;
        }
        let Some(Slot::Pending(entry)) = self.slots.get(index) else {
            return;
        };
        let entry = *entry;
        if self.depth > 32 {
            self.slots[index] = Slot::Object(Object::Null);
            return;
        }
        self.depth += 1;
        let loaded = match entry {
            Entry::Offset(offset) => self.read_at(number, offset),
            Entry::InStream { stream, .. } => {
                self.unpack_object_stream(stream);
                if matches!(self.slots[index], Slot::Pending(_)) {
                    Err(())
                } else {
                    Ok(())
                }
            }
            Entry::Free => Ok(()),
        };
        self.depth -= 1;
        if loaded.is_err() {
            if !self.rebuilt && self.depth == 0 && self.rebuild().is_ok() {
                if matches!(self.slots.get(index), Some(Slot::Pending(_))) {
                    self.load(number);
                }
                return;
            }
            if matches!(self.slots.get(index), Some(Slot::Pending(_))) {
                self.slots[index] = Slot::Object(Object::Null);
            }
        }
    }

    fn read_at(&mut self, number: u32, offset: usize) -> Result<(), ()> {
        let source = Rc::clone(&self.source);
        let (found, generation, object) = {
            let mut length = |value: &Object| -> Option<usize> {
                match value {
                    Object::Integer(n) => usize::try_from(*n).ok(),
                    Object::Reference(n, _) => {
                        self.peek_integer(*n).and_then(|n| usize::try_from(n).ok())
                    }
                    _ => None,
                }
            };
            match Parser::new(&source, offset).indirect(&mut length) {
                Ok(found) => found,
                Err(_) => lenient_indirect(&source, offset, &mut length).ok_or(())?,
            }
        };
        if found != number {
            return Err(());
        }
        let crypt = self.crypt.clone();
        let slot = match object {
            Object::Stream(mut dictionary, range) => {
                if let Some(c) = &crypt {
                    for (_, value) in dictionary.0.iter_mut() {
                        c.decrypt_object(number, generation, value);
                    }
                }
                Slot::Stream(Stream {
                    dict: dictionary,
                    data: Data::File {
                        source,
                        start: range.start,
                        end: range.end,
                        crypt: crypt.map(|c| (c, number, generation)),
                    },
                })
            }
            mut other => {
                if let Some(c) = &crypt {
                    c.decrypt_object(number, generation, &mut other);
                }
                Slot::Object(other)
            }
        };
        self.slots[number as usize] = slot;
        Ok(())
    }

    /// An integer object (a stream's /Length) without loading it for keeps.
    fn peek_integer(&self, number: u32) -> Option<i64> {
        match self.slots.get(number as usize)? {
            Slot::Object(Object::Integer(n)) => Some(*n),
            Slot::Pending(Entry::Offset(offset)) => {
                let (found, _, object) = Parser::new(&self.source, *offset)
                    .indirect(&mut |_| None)
                    .ok()?;
                (found == number).then(|| object.as_integer()).flatten()
            }
            _ => None,
        }
    }

    fn object_stream_objects(&mut self, stream: u32) -> Option<Vec<(u32, Object)>> {
        self.load(stream);
        let Some(Slot::Stream(s)) = self.slots.get(stream as usize) else {
            return None;
        };
        let s = s.clone();
        let data = s.decoded().ok()?;
        let int = |key: &[u8]| {
            dict_get(&s.dict, key)
                .and_then(Object::as_integer)
                .unwrap_or(0)
                .max(0) as usize
        };
        let (count, first) = (int(b"N"), int(b"First"));
        let mut header = Parser::new(&data, 0);
        let mut places = Vec::with_capacity(count.min(data.len() / 2));
        for _ in 0..count {
            let (Ok(n), Ok(off)) = (header.object(), header.object()) else {
                break;
            };
            let (Some(n), Some(off)) = (n.as_integer(), off.as_integer()) else {
                break;
            };
            places.push((n.max(0) as u32, off.max(0) as usize));
        }
        let mut objects = Vec::with_capacity(places.len());
        for (n, off) in places {
            let object = Parser::new(&data, first.saturating_add(off))
                .object()
                .unwrap_or(Object::Null);
            objects.push((n, object));
        }
        Some(objects)
    }

    fn unpack_object_stream(&mut self, stream: u32) {
        if !self.unpacked.insert(stream) {
            return;
        }
        let Some(objects) = self.object_stream_objects(stream) else {
            return;
        };
        for (n, object) in objects {
            if let Some(Slot::Pending(Entry::InStream { stream: s, .. })) =
                self.slots.get(n as usize)
            {
                if *s == stream {
                    self.slots[n as usize] = Slot::Object(object);
                }
            }
        }
    }

    /// After a rebuild: the objects of an object stream the scan found,
    /// for numbers it found nowhere else.
    fn index_object_stream(&mut self, stream: u32) {
        let Some(objects) = self.object_stream_objects(stream) else {
            return;
        };
        for (index, (n, _)) in objects.iter().enumerate() {
            let at = *n as usize;
            if at >= self.slots.len() {
                if at > 8_388_607 {
                    continue;
                }
                self.slots.resize_with(at + 1, || Slot::Free);
            }
            if matches!(self.slots[at], Slot::Free) {
                self.slots[at] = Slot::Pending(Entry::InStream {
                    stream,
                    index: index as u32,
                });
            }
        }
    }

    /// Object `number` (a stream's dictionary for a stream); None when it
    /// does not exist.
    pub fn get(&mut self, number: u32) -> Option<&Object> {
        self.load(number);
        match self.slots.get(number as usize)? {
            Slot::Object(object) => Some(object),
            _ => None,
        }
    }

    /// A dictionary object or a stream's dictionary, by number.
    pub fn dict(&mut self, number: u32) -> Option<&Dictionary> {
        self.load(number);
        match self.slots.get(number as usize)? {
            Slot::Object(Object::Dictionary(d)) => Some(d),
            Slot::Stream(s) => Some(&s.dict),
            _ => None,
        }
    }

    pub(crate) fn dict_mut(&mut self, number: u32) -> Option<&mut Dictionary> {
        self.load(number);
        match self.slots.get_mut(number as usize)? {
            Slot::Object(Object::Dictionary(d)) => Some(d),
            Slot::Stream(s) => Some(&mut s.dict),
            _ => None,
        }
    }

    pub fn stream(&mut self, number: u32) -> Option<&Stream> {
        self.load(number);
        match self.slots.get(number as usize)? {
            Slot::Stream(s) => Some(s),
            _ => None,
        }
    }

    pub(crate) fn stream_mut(&mut self, number: u32) -> Option<&mut Stream> {
        self.load(number);
        match self.slots.get_mut(number as usize)? {
            Slot::Stream(s) => Some(s),
            _ => None,
        }
    }

    /// Follows references; a stream resolves to its dictionary.
    pub fn resolve(&mut self, object: &Object) -> Object {
        let mut current = object.clone();
        for _ in 0..32 {
            match current {
                Object::Reference(n, _) => {
                    self.load(n);
                    current = match self.slots.get(n as usize) {
                        Some(Slot::Object(o)) => o.clone(),
                        Some(Slot::Stream(s)) => Object::Dictionary(s.dict.clone()),
                        _ => Object::Null,
                    };
                }
                other => return other,
            }
        }
        Object::Null
    }

    /// The highest object number in use plus one.
    pub fn object_count(&self) -> usize {
        self.slots.len()
    }

    // ---- the page tree ----------------------------------------------------

    /// Reads the page tree into a list, pushing the inheritable
    /// attributes (Resources, MediaBox, CropBox, Rotate) down to each page,
    /// so pages can move freely and the tree is written anew on save.
    fn flatten_pages(&mut self, catalog: u32) -> Result<(), Error> {
        self.pages.clear();
        let root = self
            .dict(catalog)
            .and_then(|c| c.get(b"Pages").cloned())
            .ok_or_else(|| Error::Damaged("no page tree".into()))?;
        let mut visited = HashSet::new();
        self.walk(&root, &Dictionary::default(), &mut visited, 0)
    }

    fn walk(
        &mut self,
        node: &Object,
        inherited: &Dictionary,
        visited: &mut HashSet<u32>,
        depth: u32,
    ) -> Result<(), Error> {
        if depth > 64 {
            return Err(Error::Damaged("page tree too deep".into()));
        }
        let number = match node {
            // A node already on the way down is a loop; a page listed
            // twice is shown twice, as viewers do.
            Object::Reference(n, _) => {
                if visited.contains(n) {
                    return Ok(());
                }
                *n
            }
            Object::Dictionary(d) => self.add(Object::Dictionary(d.clone())),
            _ => return Ok(()),
        };
        let Some(dictionary) = self.dict(number).cloned() else {
            return Ok(());
        };
        let is_tree = dictionary.get(b"Type").and_then(Object::as_name) == Some(b"Pages")
            || (dictionary.get(b"Kids").is_some()
                && dictionary.get(b"Type").and_then(Object::as_name) != Some(b"Page"));
        if is_tree {
            let mut passed = inherited.clone();
            for key in [&b"Resources"[..], b"MediaBox", b"CropBox", b"Rotate"] {
                if let Some(value) = dictionary.get(key) {
                    dict_set(&mut passed, key, value.clone());
                }
            }
            let kids = self.resolve(dictionary.get(b"Kids").unwrap_or(&Object::Null));
            visited.insert(number);
            if let Object::Array(kids) = kids {
                for kid in &kids {
                    self.walk(kid, &passed, visited, depth + 1)?;
                }
            }
            visited.remove(&number);
            return Ok(());
        }
        let page = self.dict_mut(number).expect("loaded above");
        for (key, value) in &inherited.0 {
            if page.get(key).is_none() {
                page.0.push((key.clone(), value.clone()));
            }
        }
        if page.get(b"Type").is_none() {
            dict_set(page, b"Type", name(b"Page"));
        }
        if page.get(b"MediaBox").is_none() {
            dict_set(page, b"MediaBox", rect([0.0, 0.0, 612.0, 792.0]));
        }
        self.pages.push(number);
        Ok(())
    }

    pub fn page_count(&self) -> usize {
        self.pages.len()
    }

    pub(crate) fn page_number(&self, index: usize) -> Result<u32, Error> {
        self.pages.get(index).copied().ok_or(Error::NoPage(index))
    }

    fn page_box(&mut self, page: u32, key: &[u8]) -> Option<[f64; 4]> {
        let value = self.dict(page)?.get(key)?.clone();
        let Object::Array(items) = self.resolve(&value) else {
            return None;
        };
        if items.len() != 4 {
            return None;
        }
        let mut v = [0.0; 4];
        for (slot, item) in v.iter_mut().zip(&items) {
            *slot = self.resolve(item).as_number()?;
        }
        Some([
            v[0].min(v[2]),
            v[1].min(v[3]),
            v[0].max(v[2]),
            v[1].max(v[3]),
        ])
    }

    pub fn page_info(&mut self, index: usize) -> Result<PageInfo, Error> {
        let page = self.page_number(index)?;
        let media_box = self
            .page_box(page, b"MediaBox")
            .unwrap_or([0.0, 0.0, 612.0, 792.0]);
        let crop_box = self.page_box(page, b"CropBox").unwrap_or(media_box);
        let rotate = self
            .dict(page)
            .and_then(|d| d.get(b"Rotate").cloned())
            .map(|r| self.resolve(&r).as_integer().unwrap_or(0))
            .unwrap_or(0);
        Ok(PageInfo {
            media_box,
            crop_box,
            rotation: normalize_rotation(rotate),
        })
    }

    /// Sets a page's /Rotate (any multiple of 90; normalised).
    pub fn set_rotation(&mut self, index: usize, degrees: i64) -> Result<(), Error> {
        let page = self.page_number(index)?;
        let page = self.dict_mut(page).ok_or(Error::NoPage(index))?;
        dict_set(
            page,
            b"Rotate",
            Object::Integer(normalize_rotation(degrees) as i64),
        );
        Ok(())
    }

    /// Sets a page's media box (`key` b"MediaBox") or crop box (b"CropBox"),
    /// or another of its boxes (BleedBox, TrimBox, ArtBox).
    pub fn set_box(&mut self, index: usize, key: &[u8], value: [f64; 4]) -> Result<(), Error> {
        let page = self.page_number(index)?;
        let page = self.dict_mut(page).ok_or(Error::NoPage(index))?;
        dict_set(page, key, rect(value));
        Ok(())
    }

    pub fn remove_page(&mut self, index: usize) -> Result<(), Error> {
        let page = self.page_number(index)?;
        self.pages.remove(index);
        self.carry.removed.push(page);
        Ok(())
    }

    pub fn move_page(&mut self, from: usize, to: usize) -> Result<(), Error> {
        let page = self.page_number(from)?;
        self.pages.remove(from);
        let to = to.min(self.pages.len());
        self.pages.insert(to, page);
        Ok(())
    }

    /// Keeps the pages listed, in that order (a page may be listed twice;
    /// the second is a copy sharing its content and resources).
    pub fn reorder(&mut self, order: &[usize]) -> Result<(), Error> {
        let mut seen = HashSet::new();
        let mut pages = Vec::with_capacity(order.len());
        for &index in order {
            let page = self.page_number(index)?;
            pages.push(if seen.insert(page) {
                page
            } else {
                self.clone_page(page)
            });
        }
        let old = std::mem::replace(&mut self.pages, pages);
        self.carry
            .removed
            .extend(old.into_iter().filter(|p| !seen.contains(p)));
        Ok(())
    }

    /// A new page object with the same dictionary (content and resources
    /// shared by reference) and annotations of its own.
    fn clone_page(&mut self, page: u32) -> u32 {
        let dictionary = self.dict(page).cloned().unwrap_or_default();
        let copy = self.add(Object::Dictionary(dictionary));
        self.own_annotations(copy);
        copy
    }

    /// Duplicates page `index` and inserts the copy at `at`.
    pub fn duplicate_page(&mut self, index: usize, at: usize) -> Result<usize, Error> {
        let page = self.page_number(index)?;
        let copy = self.clone_page(page);
        let at = at.min(self.pages.len());
        self.pages.insert(at, copy);
        Ok(at)
    }

    /// Inserts a blank page of `width` by `height` points at `at` (the end
    /// when past it), returning its index.
    pub fn insert_page(&mut self, at: usize, width: f64, height: f64) -> usize {
        let page = self.add(Object::Dictionary(dict(vec![
            (b"Type", name(b"Page")),
            (b"MediaBox", rect([0.0, 0.0, width, height])),
            (b"Resources", Object::Dictionary(Dictionary::default())),
        ])));
        let at = at.min(self.pages.len());
        self.pages.insert(at, page);
        at
    }

    /// Copies pages of `source` (by index, in the order given) into this
    /// document at `at` (the end when past it). Objects they share, among
    /// themselves or with pages copied earlier from the same document,
    /// are copied once. Links to pages that are not copied are dropped;
    /// /Parent is rebuilt on save. The form fields shown on the pages come
    /// along (`carry`); bookmarks with `copy_outline`. Returns the new
    /// pages' indexes.
    pub fn copy_pages(
        &mut self,
        source: &mut Document,
        indexes: &[usize],
        at: usize,
    ) -> Result<Vec<usize>, Error> {
        if source.id == self.id {
            let mut out = Vec::new();
            for (k, &index) in indexes.iter().enumerate() {
                out.push(self.duplicate_page(index, at.saturating_add(k))?);
            }
            return Ok(out);
        }
        source.finish_fonts()?;
        let mut numbers = Vec::with_capacity(indexes.len());
        for &index in indexes {
            numbers.push(source.page_number(index)?);
        }
        // Every page gets its number first, so links between the copied
        // pages land.
        let mut news = Vec::with_capacity(numbers.len());
        for &n in &numbers {
            let new = match self.carry.awaiting.remove(&(source.id, n)) {
                Some(new) => new,
                None => self.reserve(),
            };
            let again = self.copied.contains_key(&(source.id, n));
            self.copied.entry((source.id, n)).or_insert(new);
            news.push((new, again));
        }
        let mut queue: Vec<(u32, u32)> = Vec::new();
        for (&n, &(new, again)) in numbers.iter().zip(&news) {
            // The fields first, so that whatever refers to them finds them.
            let links = if again {
                Vec::new()
            } else {
                self.register_fields(source, n, &mut queue)
            };
            let mut page = source.dict(n).cloned().unwrap_or_default();
            dict_remove(&mut page, b"Parent");
            let page = self.copy_value(source, &Object::Dictionary(page), &mut queue);
            self.set(new, page);
            self.copy_queue(source, &mut queue);
            if again {
                self.own_annotations(new);
            } else {
                self.link_fields(source, links, new);
            }
        }
        let news: Vec<u32> = news.into_iter().map(|(new, _)| new).collect();
        let at = at.min(self.pages.len());
        for (k, &new) in news.iter().enumerate() {
            self.pages.insert(at + k, new);
        }
        Ok((at..at + news.len()).collect())
    }

    /// Copies the objects of `source` in the queue, and what they refer to.
    pub(crate) fn copy_queue(&mut self, source: &mut Document, queue: &mut Vec<(u32, u32)>) {
        while let Some((from, to)) = queue.pop() {
            source.load(from);
            let slot = match source.slots.get(from as usize) {
                Some(Slot::Object(object)) => {
                    let object = match object.clone() {
                        Object::Dictionary(d) => Object::Dictionary(Self::prepare_copy(source, d)),
                        other => other,
                    };
                    Slot::Object(self.copy_value(source, &object, queue))
                }
                Some(Slot::Stream(stream)) => {
                    let stream = stream.clone();
                    let dictionary =
                        match self.copy_value(source, &Object::Dictionary(stream.dict), queue) {
                            Object::Dictionary(d) => d,
                            _ => Dictionary::default(),
                        };
                    Slot::Stream(Stream {
                        dict: dictionary,
                        data: stream.data,
                    })
                }
                _ => Slot::Object(Object::Null),
            };
            self.slots[to as usize] = slot;
        }
    }

    pub(crate) fn copy_value(
        &mut self,
        source: &mut Document,
        value: &Object,
        queue: &mut Vec<(u32, u32)>,
    ) -> Object {
        match value {
            Object::Reference(n, _) => {
                if let Some(&mapped) = self.copied.get(&(source.id, *n)) {
                    return Object::Reference(mapped, 0);
                }
                // A page not copied (yet): a number it gets if it is, null
                // otherwise. A page tree node or a field of a page left
                // behind: dropped.
                let kind = source
                    .dict(*n)
                    .and_then(|d| d.get(b"Type").and_then(Object::as_name).map(<[u8]>::to_vec));
                if kind.as_deref() == Some(b"Page") {
                    let key = (source.id, *n);
                    let new = match self.carry.awaiting.get(&key) {
                        Some(&new) => new,
                        None => {
                            let new = self.reserve();
                            self.carry.awaiting.insert(key, new);
                            new
                        }
                    };
                    return Object::Reference(new, 0);
                }
                if kind.as_deref() == Some(b"Pages")
                    || !source.exists(*n)
                    || Self::is_left_behind(source, *n)
                {
                    return Object::Null;
                }
                let new = self.reserve();
                self.copied.insert((source.id, *n), new);
                queue.push((*n, new));
                Object::Reference(new, 0)
            }
            Object::Array(items) => Object::Array(
                items
                    .iter()
                    .map(|item| self.copy_value(source, item, queue))
                    .collect(),
            ),
            Object::Dictionary(d) => Object::Dictionary(Dictionary(
                d.0.iter()
                    .map(|(k, v)| (k.clone(), self.copy_value(source, v, queue)))
                    .collect(),
            )),
            other => other.clone(),
        }
    }

    pub(crate) fn exists(&mut self, number: u32) -> bool {
        self.load(number);
        matches!(
            self.slots.get(number as usize),
            Some(Slot::Object(_) | Slot::Stream(_))
        )
    }

    // ---- metadata -----------------------------------------------------------

    fn info_number(&mut self, create: bool) -> Option<u32> {
        match self.trailer.get(b"Info").cloned() {
            Some(Object::Reference(n, _)) if matches!(self.get(n), Some(Object::Dictionary(_))) => {
                Some(n)
            }
            Some(Object::Dictionary(d)) => {
                let n = self.add(Object::Dictionary(d));
                dict_set(&mut self.trailer, b"Info", Object::Reference(n, 0));
                Some(n)
            }
            _ if create => {
                let n = self.add(Object::Dictionary(Dictionary::default()));
                dict_set(&mut self.trailer, b"Info", Object::Reference(n, 0));
                Some(n)
            }
            _ => None,
        }
    }

    /// The document information dictionary: each key with its value as
    /// text (text strings decoded, names without the slash, numbers and
    /// booleans written out); dates stay in PDF form (`D:2024...`).
    pub fn info(&mut self) -> Vec<(String, String)> {
        let Some(n) = self.info_number(false) else {
            return Vec::new();
        };
        let entries = self.dict(n).cloned().unwrap_or_default();
        let mut out = Vec::new();
        for (key, value) in entries.0 {
            let value = self.resolve(&value);
            let text = match &value {
                Object::String(bytes) => decode_text(bytes),
                Object::Name(name) => String::from_utf8_lossy(name).into_owned(),
                Object::Integer(_) | Object::Real(_) | Object::Bool(_) => {
                    String::from_utf8_lossy(&crate::cos::write::to_bytes(&value)).into_owned()
                }
                _ => continue,
            };
            out.push((String::from_utf8_lossy(&key).into_owned(), text));
        }
        out
    }

    /// Sets an information entry to a text string, or removes it (None).
    /// `Trapped` takes a name (True, False, Unknown).
    pub fn set_info(&mut self, key: &str, value: Option<&str>) {
        let Some(n) = self.info_number(value.is_some()) else {
            return;
        };
        let info = self.dict_mut(n).expect("an info dictionary");
        match value {
            None => {
                dict_remove(info, key.as_bytes());
            }
            Some(text) if key == "Trapped" => dict_set(info, b"Trapped", name(text.as_bytes())),
            Some(text) => dict_set(info, key.as_bytes(), Object::String(encode_text(text))),
        }
    }

    /// Removes the information dictionary.
    pub fn remove_info(&mut self) {
        dict_remove(&mut self.trailer, b"Info");
    }

    /// The document's XMP metadata packet, if it has one.
    pub fn xmp(&mut self) -> Option<Vec<u8>> {
        let catalog = self.catalog_number()?;
        let Some(Object::Reference(n, _)) = self.dict(catalog)?.get(b"Metadata").cloned() else {
            return None;
        };
        self.stream(n)?.decoded().ok()
    }

    /// Sets the XMP packet (stored uncompressed, as indexers expect), or
    /// removes it (None); the old stream is dropped on save.
    pub fn set_xmp(&mut self, packet: Option<&[u8]>) {
        let Some(catalog) = self.catalog_number() else {
            return;
        };
        let value = packet.map(|bytes| {
            let n = self.add_stream(Stream::owned(
                dict(vec![
                    (b"Type", name(b"Metadata")),
                    (b"Subtype", name(b"XML")),
                ]),
                bytes.to_vec(),
            ));
            Object::Reference(n, 0)
        });
        let catalog = self.dict_mut(catalog).expect("a catalog");
        match value {
            Some(v) => dict_set(catalog, b"Metadata", v),
            None => {
                dict_remove(catalog, b"Metadata");
            }
        }
    }

    pub(crate) fn source_id(&self) -> Option<Vec<u8>> {
        match self.trailer.get(b"ID").and_then(Object::as_array) {
            Some([Object::String(first), ..]) => Some(first.clone()),
            _ => None,
        }
    }
}

impl Default for Document {
    fn default() -> Self {
        Document::new()
    }
}

pub(crate) fn rect(v: [f64; 4]) -> Object {
    Object::Array(v.iter().map(|&x| number(x)).collect())
}

pub fn normalize_rotation(degrees: i64) -> i32 {
    let quarter = ((degrees as f64) / 90.0).round() as i64;
    (quarter.rem_euclid(4) * 90) as i32
}

/// PDFDocEncoding's characters from 0x18 to 0x1F and 0x80 to 0xA0 (the
/// rest is Latin-1; 0x9F and 0xAD are undefined).
const PDF_DOC_HIGH: [u16; 33] = [
    0x2022, 0x2020, 0x2021, 0x2026, 0x2014, 0x2013, 0x0192, 0x2044, 0x2039, 0x203A, 0x2212, 0x2030,
    0x201E, 0x201C, 0x201D, 0x2018, 0x2019, 0x201A, 0x2122, 0xFB01, 0xFB02, 0x0141, 0x0152, 0x0160,
    0x0178, 0x017D, 0x0131, 0x0142, 0x0153, 0x0161, 0x017E, 0xFFFD, 0x20AC,
];
const PDF_DOC_LOW: [u16; 8] = [
    0x02D8, 0x02C7, 0x02C6, 0x02D9, 0x02DD, 0x02DB, 0x02DA, 0x02DC,
];

/// A text string: UTF-16BE or UTF-8 with a byte order mark, else
/// PDFDocEncoding.
pub fn decode_text(bytes: &[u8]) -> String {
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        let units: Vec<u16> = rest
            .chunks_exact(2)
            .map(|p| u16::from_be_bytes([p[0], p[1]]))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(rest).into_owned();
    }
    bytes
        .iter()
        .map(|&b| {
            let code = match b {
                0x18..=0x1F => PDF_DOC_LOW[(b - 0x18) as usize],
                0x80..=0xA0 => PDF_DOC_HIGH[(b - 0x80) as usize],
                _ => u16::from(b),
            };
            char::from_u32(u32::from(code)).unwrap_or('\u{FFFD}')
        })
        .collect()
}

/// A text string for writing: the bytes themselves when plain ASCII,
/// else UTF-16BE with its mark.
pub fn encode_text(text: &str) -> Vec<u8> {
    if text
        .bytes()
        .all(|b| (0x20..0x7f).contains(&b) || matches!(b, b'\n' | b'\r' | b'\t'))
    {
        return text.as_bytes().to_vec();
    }
    let mut out = vec![0xFE, 0xFF];
    for unit in text.encode_utf16() {
        out.extend_from_slice(&unit.to_be_bytes());
    }
    out
}

/// TEMPORARY(sublime): Sublime's parser refuses an object with a stray
/// token in it (`/Name with space`, `1 0 R 0 R`, a lone `)`), where
/// viewers skip the token. This retries on a copy of the object with each
/// offending token blanked out, up to sixteen times.
fn lenient_indirect(
    source: &[u8],
    offset: usize,
    length: &mut dyn FnMut(&Object) -> Option<usize>,
) -> Option<(u32, u16, Object)> {
    let end = xref::find(source, b"endobj", offset).map_or(source.len(), |e| e + 6);
    let mut copy = source.get(offset..end)?.to_vec();
    let regular = |b: u8| !b.is_ascii_whitespace() && !b"()<>[]{}/%".contains(&b) && b != 0;
    for _ in 0..16 {
        let mut parser = Parser::new(&copy, 0);
        match parser.indirect(length) {
            Ok((n, g, object)) => {
                let object = match object {
                    // Stream data stays where it is in the file.
                    Object::Stream(d, r) => Object::Stream(d, r.start + offset..r.end + offset),
                    other => other,
                };
                return Some((n, g, object));
            }
            Err(_) => {
                let at = parser.at.min(copy.len());
                if at >= copy.len() || xref::find(&copy[..at], b"stream", 0).is_some() {
                    // Past the end, or into stream data: nothing to blank.
                    return None;
                }
                let mut stop = at;
                while stop < copy.len() && regular(copy[stop]) {
                    stop += 1;
                }
                copy[at..stop.max(at + 1)].fill(b' ');
            }
        }
    }
    None
}
