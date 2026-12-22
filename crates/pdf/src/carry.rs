//! What a document keeps outside its pages, and how it comes along when
//! pages are copied, duplicated or removed: form fields (the catalog's
//! `AcroForm` and its field tree), bookmarks (the outline) and named
//! destinations.
//!
//! - **Copying pages** brings the fields of the copied widgets: the tree
//!   above each widget is rebuilt in the target without the widgets of
//!   pages left behind, with the default appearance the source's form
//!   gave it, its fonts merged into the target's (renamed when a name is
//!   taken by another font), and a new name when another document's field
//!   already has its own (two fields of one name are one field: typing in
//!   the first would fill the second). A signed signature field becomes a
//!   picture of the signature, as it no longer verifies. Named
//!   destinations of links become explicit ones, so names cannot clash.
//! - **Bookmarks** come with [`Document::copy_outline`], after the pages:
//!   those that lead to a copied page, and the parents of those.
//! - **Duplicating a page** gives the copy its own annotations; its fields
//!   stay one field shown twice.
//! - **Removing pages** takes their widgets out of the field tree when the
//!   document is saved, and the bookmarks that led to them.
//!
//! Scripts are never run. A document's own scripts (its name tree) are not
//! copied; scripts on fields are, except calculations of a document whose
//! fields had to be renamed, which would add up the wrong fields.

use std::collections::{HashMap, HashSet};

use crate::cos::{Dictionary, Object, dict, dict_get_mut, dict_remove, dict_set, name};
use crate::doc::{Document, decode_text, encode_text};

/// How far up or down a field tree or outline is followed.
const DEPTH: usize = 64;
/// Bookmarks read from one document at most.
const BOOKMARKS: usize = 100_000;

/// What came along with the pages copied into a document so far.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Carried {
    /// Form fields.
    pub fields: usize,
    /// Fields that got a new name: (the old one, the new one).
    pub renamed: Vec<(String, String)>,
    /// Bookmarks (`copy_outline`).
    pub bookmarks: usize,
    /// Signed signature fields, now pictures of the signature.
    pub signatures: usize,
    /// Calculations dropped, as their document's fields were renamed.
    pub calculations: usize,
    /// A source had scripts of its own that its fields may rely on.
    pub scripts: bool,
}

/// What a document has outside its pages.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Extras {
    pub bookmarks: usize,
    /// Form fields shown on a page.
    pub fields: usize,
    /// Embedded files.
    pub attachments: usize,
    /// Signatures with a value.
    pub signatures: usize,
    /// Document scripts, or fields with scripts.
    pub scripts: bool,
    /// An XFA form, beside the fields or instead of them.
    pub xfa: bool,
}

/// One field that can hold a value, and where it is shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FieldNode {
    pub number: u32,
    /// The full name: the partial names above it joined with dots.
    pub name: String,
    pub widgets: Vec<u32>,
}

/// The bookkeeping of a document that pages were copied into.
#[derive(Default)]
pub(crate) struct CarryState {
    pub report: Carried,
    /// Pages a copied link leads to that are not copied (yet): the number
    /// each will have.
    pub awaiting: HashMap<(u64, u32), u32>,
    /// The names of the root fields, sorted, and the document each came
    /// from.
    names: Option<Vec<(String, u64)>>,
    /// New names given: document, old name, new name.
    renames: Vec<(u64, String, String)>,
    /// Form fonts brought in: document, its name, ours.
    fonts: Vec<(u64, Vec<u8>, Vec<u8>)>,
    /// Fields with a calculation, by document.
    calculated: Vec<(u64, u32)>,
    /// Pages taken out since the document was opened.
    pub removed: Vec<u32>,
}

/// A field or widget registered for copying, linked in once it is there.
pub(crate) struct Link {
    from: u32,
    to: u32,
    /// The parent's numbers there and here.
    parent: Option<(u32, u32)>,
    kind: LinkKind,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LinkKind {
    /// A node above the widgets, of a button field or not.
    Node {
        button: bool,
    },
    Widget {
        button: bool,
    },
    /// The widget of a signed signature: a picture from now on.
    Picture,
}

fn name_is(d: &Dictionary, key: &[u8], value: &[u8]) -> bool {
    d.get(key).and_then(Object::as_name) == Some(value)
}

pub(crate) fn is_widget(d: &Dictionary) -> bool {
    name_is(d, b"Subtype", b"Widget")
}

/// A field, a node above fields, or a widget.
fn is_field(d: &Dictionary) -> bool {
    is_widget(d) || d.get(b"FT").is_some() || (d.get(b"T").is_some() && d.get(b"Kids").is_some())
}

fn reference(number: u32) -> Object {
    Object::Reference(number, 0)
}

/// Lists a name as `owner`'s; false when another document has it.
fn take_name(names: &mut Vec<(String, u64)>, name: &str, owner: u64) -> bool {
    match names.binary_search_by(|n| n.0.as_str().cmp(name)) {
        Ok(at) => names[at].1 == owner,
        Err(at) => {
            names.insert(at, (name.to_string(), owner));
            true
        }
    }
}

/// Appends to an array held directly in `d`, made if it is missing.
fn push(d: &mut Dictionary, key: &[u8], value: Object) {
    if !matches!(d.get(key), Some(Object::Array(_))) {
        dict_set(d, key, Object::Array(Vec::new()));
    }
    if let Some(Object::Array(items)) = dict_get_mut(d, key) {
        items.push(value);
    }
}

/// The font a default appearance selects: the name before `Tf`.
pub(crate) fn da_font(da: &[u8]) -> Option<(std::ops::Range<usize>, Vec<u8>)> {
    let regular = |b: u8| !b.is_ascii_whitespace() && b != 0 && !b"()<>[]{}/%".contains(&b);
    let mut found = None;
    let mut at = 0;
    while at < da.len() {
        if da[at] != b'/' {
            at += 1;
            continue;
        }
        let start = at + 1;
        let mut end = start;
        while end < da.len() && regular(da[end]) {
            end += 1;
        }
        found = Some(start..end);
        at = end;
    }
    let range = found?;
    // `#xx` escapes, as in any name.
    let raw = &da[range.clone()];
    let mut out = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        let hex = |b: u8| (b as char).to_digit(16);
        if raw[i] == b'#'
            && let (Some(a), Some(b)) = (
                raw.get(i + 1).copied().and_then(hex),
                raw.get(i + 2).copied().and_then(hex),
            )
        {
            out.push((a * 16 + b) as u8);
            i += 3;
        } else {
            out.push(raw[i]);
            i += 1;
        }
    }
    Some((range, out))
}

/// One bookmark read from a document.
struct Bookmark {
    title: Object,
    /// The page's object number and the rest of the destination.
    target: Option<(u32, Vec<Object>)>,
    /// A web address or another action that needs no page.
    action: Option<Object>,
    look: Vec<(&'static [u8], Object)>,
    open: bool,
    kids: Vec<Bookmark>,
}

impl Document {
    /// An entry of a dictionary object, as it is written.
    #[inline(never)]
    pub(crate) fn entry(&mut self, number: u32, key: &[u8]) -> Option<Object> {
        self.dict(number)?.get(key).cloned()
    }

    #[inline(never)]
    pub(crate) fn set_entry(&mut self, number: u32, key: &[u8], value: Object) {
        if let Some(d) = self.dict_mut(number) {
            dict_set(d, key, value);
        }
    }

    /// Sets an entry to a list of objects.
    #[inline(never)]
    fn set_list(&mut self, number: u32, key: &[u8], list: &[u32]) {
        let list = list.iter().map(|&n| reference(n)).collect();
        self.set_entry(number, key, Object::Array(list));
    }

    /// A page's annotations by number; ones written straight into the
    /// array become objects first.
    pub(crate) fn annotations(&mut self, page: u32) -> Vec<u32> {
        let Some(annots) = self.entry(page, b"Annots") else {
            return Vec::new();
        };
        let Object::Array(items) = self.resolve(&annots) else {
            return Vec::new();
        };
        let mut out = Vec::with_capacity(items.len());
        let mut changed = false;
        for item in &items {
            match item {
                Object::Reference(n, _) => {
                    if self.dict(*n).is_some() {
                        out.push(*n);
                    }
                }
                Object::Dictionary(d) => {
                    out.push(self.add(Object::Dictionary(d.clone())));
                    changed = true;
                }
                _ => {}
            }
        }
        if changed {
            self.set_list(page, b"Annots", &out);
        }
        out
    }

    /// The form dictionary's number: made an object of its own with a
    /// direct `Fields` array, or made new when `create` is set.
    pub(crate) fn acro_form(&mut self, create: bool) -> Option<u32> {
        let catalog = self.catalog_number()?;
        let value = self.dict(catalog)?.get(b"AcroForm").cloned();
        let number = match value {
            Some(Object::Reference(n, _)) if self.dict(n).is_some() => n,
            Some(Object::Dictionary(d)) => {
                let n = self.add(Object::Dictionary(d));
                dict_set(self.dict_mut(catalog)?, b"AcroForm", reference(n));
                n
            }
            _ if create => {
                let n = self.add(Object::Dictionary(dict(vec![(
                    b"Fields",
                    Object::Array(Vec::new()),
                )])));
                dict_set(self.dict_mut(catalog)?, b"AcroForm", reference(n));
                n
            }
            _ => return None,
        };
        let fields = self.dict(number)?.get(b"Fields").cloned();
        if !matches!(fields, Some(Object::Array(_))) {
            let list = match fields.map(|f| self.resolve(&f)) {
                Some(Object::Array(items)) => items,
                _ => Vec::new(),
            };
            dict_set(self.dict_mut(number)?, b"Fields", Object::Array(list));
        }
        Some(number)
    }

    /// A field or widget and the nodes above it, up to the root.
    pub(crate) fn field_chain(&mut self, number: u32) -> Vec<u32> {
        let mut chain = vec![number];
        while chain.len() < DEPTH {
            let last = *chain.last().expect("not empty");
            let Some(Object::Reference(up, _)) = self.entry(last, b"Parent") else {
                break;
            };
            let is_node = self
                .dict(up)
                .is_some_and(|d| !name_is(d, b"Type", b"Page") && !name_is(d, b"Type", b"Pages"));
            if !is_node || chain.contains(&up) {
                break;
            }
            chain.push(up);
        }
        chain
    }

    /// The first value of `key` up a chain, resolved.
    pub(crate) fn inherited(&mut self, chain: &[u32], key: &[u8]) -> Option<Object> {
        for &n in chain {
            if let Some(v) = self.entry(n, key) {
                match self.resolve(&v) {
                    Object::Null => continue,
                    found => return Some(found),
                }
            }
        }
        None
    }

    fn field_type(&mut self, chain: &[u32]) -> Option<Vec<u8>> {
        match self.inherited(chain, b"FT") {
            Some(Object::Name(n)) => Some(n),
            _ => None,
        }
    }

    /// `Kids` as numbers, direct dictionaries made objects.
    fn field_kids(&mut self, number: u32, key: &[u8]) -> Vec<u32> {
        let Some(value) = self.entry(number, key) else {
            return Vec::new();
        };
        let Object::Array(items) = self.resolve(&value) else {
            return Vec::new();
        };
        let mut changed = !matches!(value, Object::Array(_));
        let mut out = Vec::with_capacity(items.len());
        for item in items {
            match item {
                Object::Reference(n, _) if self.dict(n).is_some() => out.push(n),
                Object::Dictionary(d) => {
                    out.push(self.add(Object::Dictionary(d)));
                    changed = true;
                }
                _ => changed = true,
            }
        }
        if changed && let Some(d) = self.dict_mut(number) {
            dict_set(
                d,
                key,
                Object::Array(out.iter().map(|&n| reference(n)).collect()),
            );
        }
        out
    }

    /// Every field that can hold a value, in the form's order, with its
    /// widgets. The tree is put right on the way: widgets on a page that no
    /// field lists are linked in (files made by several programs in turn
    /// have them), `Parent` follows `Kids`, loops are cut.
    pub(crate) fn form_tree(&mut self) -> Vec<FieldNode> {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        if let Some(form) = self.acro_form(false) {
            for root in self.field_kids(form, b"Fields") {
                self.walk_field(root, None, "", &mut seen, &mut out, 0);
            }
        }
        // Widgets the tree does not reach.
        let mut roots = Vec::new();
        for page in self.pages.clone() {
            for a in self.annotations(page) {
                if seen.contains(&a) || !self.dict(a).is_some_and(is_widget) {
                    continue;
                }
                let chain = self.field_chain(a);
                if self.field_type(&chain).is_none() {
                    continue;
                }
                for pair in chain.windows(2) {
                    if !self.field_kids(pair[1], b"Kids").contains(&pair[0])
                        && let Some(d) = self.dict_mut(pair[1])
                    {
                        push(d, b"Kids", reference(pair[0]));
                    }
                }
                let root = *chain.last().expect("not empty");
                if !roots.contains(&root) {
                    roots.push(root);
                }
            }
        }
        if !roots.is_empty()
            && let Some(form) = self.acro_form(true)
        {
            let listed = self.field_kids(form, b"Fields");
            for root in roots {
                if !listed.contains(&root)
                    && let Some(d) = self.dict_mut(form)
                {
                    push(d, b"Fields", reference(root));
                }
            }
            seen.clear();
            out.clear();
            for root in self.field_kids(form, b"Fields") {
                self.walk_field(root, None, "", &mut seen, &mut out, 0);
            }
        }
        out
    }

    fn walk_field(
        &mut self,
        number: u32,
        parent: Option<u32>,
        prefix: &str,
        seen: &mut HashSet<u32>,
        out: &mut Vec<FieldNode>,
        depth: usize,
    ) {
        if depth >= DEPTH || !seen.insert(number) {
            return;
        }
        let Some(d) = self.dict_mut(number) else {
            return;
        };
        match parent {
            Some(p) if d.get(b"Parent") != Some(&reference(p)) => {
                dict_set(d, b"Parent", reference(p));
            }
            None if d.get(b"Parent").is_some() => {
                dict_remove(d, b"Parent");
            }
            _ => {}
        }
        let widget = is_widget(d);
        let partial = d.get(b"T").cloned();
        let full = match partial.map(|t| self.resolve(&t)) {
            Some(Object::String(t)) => {
                let t = decode_text(&t);
                if prefix.is_empty() {
                    t
                } else {
                    format!("{prefix}.{t}")
                }
            }
            _ => prefix.to_string(),
        };
        let kids = self.field_kids(number, b"Kids");
        let mut widgets = Vec::new();
        let mut fields = Vec::new();
        for kid in kids {
            if seen.contains(&kid) {
                continue;
            }
            let Some(k) = self.dict(kid) else { continue };
            // A kid with a name of its own is a field; so is a node with
            // kids that is not a widget.
            if k.get(b"T").is_some() || (!is_widget(k) && k.get(b"Kids").is_some()) {
                fields.push(kid);
            } else {
                widgets.push(kid);
            }
        }
        for &w in &widgets {
            seen.insert(w);
            self.set_entry(w, b"Parent", reference(number));
        }
        if widget && widgets.is_empty() {
            widgets.push(number);
        }
        if fields.is_empty() || !widgets.is_empty() {
            let chain = self.field_chain(number);
            if self.field_type(&chain).is_some() {
                out.push(FieldNode {
                    number,
                    name: full.clone(),
                    widgets,
                });
            }
        }
        for kid in fields {
            self.walk_field(kid, Some(number), &full, seen, out, depth + 1);
        }
    }

    /// What the document has outside its pages.
    pub fn extras(&mut self) -> Extras {
        let mut out = Extras::default();
        let mut shown = HashSet::new();
        for page in self.pages.clone() {
            shown.extend(self.annotations(page));
        }
        for field in self.form_tree() {
            if field.widgets.iter().any(|w| shown.contains(w)) {
                out.fields += 1;
            }
            let chain = self.field_chain(field.number);
            if self.field_type(&chain).as_deref() == Some(b"Sig")
                && matches!(self.inherited(&chain, b"V"), Some(Object::Dictionary(_)))
            {
                out.signatures += 1;
            }
            out.scripts |= self.has_scripts(field.number);
        }
        out.scripts |= self.document_scripts();
        if let Some(form) = self.acro_form(false) {
            out.xfa = self.dict(form).is_some_and(|d| d.get(b"XFA").is_some());
        }
        fn count(list: &[Bookmark]) -> usize {
            list.iter().map(|b| 1 + count(&b.kids)).sum()
        }
        out.bookmarks = count(&self.read_outline());
        let names = self.catalog_entry(b"Names");
        if let Some(Object::Dictionary(names)) = names
            && let Some(files) = names.get(b"EmbeddedFiles")
        {
            let mut found = Vec::new();
            self.name_tree(files, &mut found, 0);
            out.attachments = found.len();
        }
        out
    }

    /// Whether a field has scripts (formatting, checking, calculating).
    fn has_scripts(&mut self, number: u32) -> bool {
        let Some(actions) = self.entry(number, b"AA") else {
            return false;
        };
        matches!(self.resolve(&actions), Object::Dictionary(d)
            if [&b"K"[..], b"F", b"V", b"C"].iter().any(|k| d.get(k).is_some()))
    }

    /// Whether the document has scripts of its own.
    pub(crate) fn document_scripts(&mut self) -> bool {
        matches!(self.catalog_entry(b"Names"), Some(Object::Dictionary(d)) if d.get(b"JavaScript").is_some())
    }

    fn catalog_entry(&mut self, key: &[u8]) -> Option<Object> {
        let catalog = self.catalog_number()?;
        let value = self.dict(catalog)?.get(key)?.clone();
        Some(self.resolve(&value))
    }

    /// The entries of a name tree.
    fn name_tree(&mut self, node: &Object, out: &mut Vec<(Vec<u8>, Object)>, depth: usize) {
        if depth > 16 || out.len() > BOOKMARKS {
            return;
        }
        let Object::Dictionary(d) = self.resolve(node) else {
            return;
        };
        if let Some(Object::Array(names)) = d.get(b"Names").map(|n| self.resolve(n)) {
            for pair in names.chunks_exact(2) {
                if let Object::String(key) = self.resolve(&pair[0]) {
                    out.push((key, pair[1].clone()));
                }
            }
        }
        if let Some(Object::Array(kids)) = d.get(b"Kids").map(|n| self.resolve(n)) {
            for kid in &kids {
                self.name_tree(kid, out, depth + 1);
            }
        }
    }

    /// Where a destination leads: the page's number and how to show it.
    fn destination(&mut self, dest: &Object) -> Option<(u32, Vec<Object>)> {
        let mut value = self.resolve(dest);
        for _ in 0..4 {
            value = match value {
                Object::Array(items) => {
                    let page = match items.first()? {
                        Object::Reference(n, _) => *n,
                        other => *self.pages.get(usize::try_from(other.as_integer()?).ok()?)?,
                    };
                    let rest = items[1..].iter().map(|o| self.resolve(o)).collect();
                    return Some((page, rest));
                }
                Object::Dictionary(d) => {
                    let inner = d.get(b"D")?.clone();
                    self.resolve(&inner)
                }
                Object::Name(key) | Object::String(key) => self.named_destination(&key)?,
                _ => return None,
            };
        }
        None
    }

    fn named_destination(&mut self, key: &[u8]) -> Option<Object> {
        if self.destinations.is_none() {
            let mut all = match self.catalog_entry(b"Dests") {
                Some(Object::Dictionary(d)) => d.0,
                _ => Vec::new(),
            };
            if let Some(Object::Dictionary(names)) = self.catalog_entry(b"Names")
                && let Some(dests) = names.get(b"Dests")
            {
                self.name_tree(dests, &mut all, 0);
            }
            all.sort_by(|a, b| a.0.cmp(&b.0));
            self.destinations = Some(all);
        }
        let all = self.destinations.as_ref()?;
        let at = all.binary_search_by(|e| e.0.as_slice().cmp(key)).ok()?;
        let value = all[at].1.clone();
        Some(self.resolve(&value))
    }

    // ---- copying -------------------------------------------------------

    /// Registers the widgets of page `n` of `source` and the fields above
    /// them, so that whatever refers to them finds the copies.
    pub(crate) fn register_fields(
        &mut self,
        source: &mut Document,
        n: u32,
        queue: &mut Vec<(u32, u32)>,
    ) -> Vec<Link> {
        let mut links = Vec::new();
        for a in source.annotations(n) {
            if !source.dict(a).is_some_and(is_widget) || self.copied.contains_key(&(source.id, a)) {
                continue;
            }
            let chain = source.field_chain(a);
            let ft = source.field_type(&chain);
            if ft.is_none() {
                // Not a field of anything: a widget alone.
                self.register(source.id, a, queue);
                continue;
            }
            let button = ft.as_deref() == Some(b"Btn");
            if ft.as_deref() == Some(b"Sig")
                && matches!(source.inherited(&chain, b"V"), Some(Object::Dictionary(_)))
            {
                let to = self.register(source.id, a, queue);
                links.push(Link {
                    from: a,
                    to,
                    parent: None,
                    kind: LinkKind::Picture,
                });
                self.carry.report.signatures += 1;
                continue;
            }
            // The field itself: the widget when it has a name, else the
            // node above it.
            let own = chain.len() == 1 || source.dict(a).is_some_and(|d| d.get(b"T").is_some());
            let field = if own { a } else { chain[1] };
            if !self.copied.contains_key(&(source.id, field)) {
                self.carry.report.fields += 1;
            }
            let mut parent = None;
            for &node in chain.iter().rev() {
                let to = match self.copied.get(&(source.id, node)) {
                    Some(&to) => to,
                    None => {
                        let to = self.register(source.id, node, queue);
                        links.push(Link {
                            from: node,
                            to,
                            parent,
                            kind: if node == a {
                                LinkKind::Widget { button }
                            } else {
                                LinkKind::Node { button }
                            },
                        });
                        to
                    }
                };
                parent = Some((node, to));
            }
        }
        links
    }

    fn register(&mut self, source: u64, number: u32, queue: &mut Vec<(u32, u32)>) -> u32 {
        let to = self.add(Object::Null);
        self.copied.insert((source, number), to);
        queue.push((number, to));
        to
    }

    /// An object of `source` as it should be copied: fields without their
    /// tree, links with explicit destinations.
    pub(crate) fn prepare_copy(source: &mut Document, mut d: Dictionary) -> Dictionary {
        if is_field(&d) {
            dict_remove(&mut d, b"Parent");
            dict_remove(&mut d, b"Kids");
        }
        if name_is(&d, b"Subtype", b"Link") || is_widget(&d) {
            if let Some(dest) = d.get(b"Dest").cloned() {
                Self::explicit(source, &mut d, b"Dest", &dest);
            }
            if let Some(action) = d.get(b"A").cloned()
                && let Object::Dictionary(mut action) = source.resolve(&action)
                && name_is(&action, b"S", b"GoTo")
                && let Some(dest) = action.get(b"D").cloned()
            {
                Self::explicit(source, &mut action, b"D", &dest);
                dict_set(&mut d, b"A", Object::Dictionary(action));
            }
        }
        d
    }

    fn explicit(source: &mut Document, d: &mut Dictionary, key: &[u8], dest: &Object) {
        match source.destination(dest) {
            Some((page, rest)) => {
                let mut items = vec![reference(page)];
                items.extend(rest);
                dict_set(d, key, Object::Array(items));
            }
            None => {
                dict_remove(d, key);
            }
        }
    }

    /// Whether a reference to object `n` of `source` is to a field that
    /// was not registered: one of a page that is not copied.
    pub(crate) fn is_left_behind(source: &mut Document, n: u32) -> bool {
        source.dict(n).is_some_and(is_field)
    }

    /// Links the copied fields into this document's form.
    pub(crate) fn link_fields(&mut self, source: &mut Document, links: Vec<Link>, page: u32) {
        if links.is_empty() {
            return;
        }
        let source_form = source.acro_form(false);
        let form_value = |doc: &mut Document, key: &[u8]| -> Option<Object> {
            let form = source_form?;
            let v = doc.dict(form)?.get(key)?.clone();
            Some(doc.resolve(&v))
        };
        let default_da = form_value(source, b"DA");
        let default_q = form_value(source, b"Q");
        if form_value(source, b"NeedAppearances") == Some(Object::Bool(true))
            && let Some(form) = self.acro_form(true)
        {
            self.set_entry(form, b"NeedAppearances", Object::Bool(true));
        }
        for link in links {
            if link.kind == LinkKind::Picture {
                self.make_picture(link.to);
                self.set_entry(link.to, b"P", reference(page));
                continue;
            }
            if matches!(link.kind, LinkKind::Widget { .. }) {
                self.set_entry(link.to, b"P", reference(page));
            }
            // Options of a button field with several widgets are listed in
            // the widgets' order: rebuilt as they are linked in.
            if link.kind == (LinkKind::Node { button: true })
                && let Some(d) = self.dict_mut(link.to)
                && d.get(b"Opt").is_some()
            {
                dict_set(d, b"Opt", Object::Array(Vec::new()));
            }
            match link.parent {
                Some((parent_from, parent_to)) => {
                    let option = if link.kind == (LinkKind::Widget { button: true }) {
                        source.option_of(parent_from, link.from)
                    } else {
                        None
                    };
                    self.set_entry(link.to, b"Parent", reference(parent_to));
                    if let Some(d) = self.dict_mut(parent_to) {
                        push(d, b"Kids", reference(link.to));
                        if let Some(option) = option {
                            push(d, b"Opt", option);
                        }
                    }
                }
                None => self.link_root(source.id, link.to, &default_da, &default_q),
            }
            self.carry_da(source, link.to);
            if self.has_scripts(link.to) {
                self.carry.report.scripts |= source.document_scripts();
                if self.calculation(link.to).is_some() {
                    self.carry.calculated.push((source.id, link.to));
                }
            }
        }
        self.settle_calculations(source);
    }

    /// The export value of a widget in its field's list.
    fn option_of(&mut self, field: u32, widget: u32) -> Option<Object> {
        let options = self.dict(field)?.get(b"Opt")?.clone();
        let Object::Array(options) = self.resolve(&options) else {
            return None;
        };
        let at = self
            .field_kids(field, b"Kids")
            .iter()
            .position(|&k| k == widget)?;
        let value = options.get(at)?.clone();
        Some(match self.resolve(&value) {
            text @ Object::String(_) => text,
            _ => Object::String(Vec::new()),
        })
    }

    /// Adds a copied root field to the form, under a name no other
    /// document's field has.
    fn link_root(
        &mut self,
        source: u64,
        number: u32,
        default_da: &Option<Object>,
        default_q: &Option<Object>,
    ) {
        let Some(form) = self.acro_form(true) else {
            return;
        };
        if self.carry.names.is_none() {
            let mut names = Vec::new();
            for root in self.field_kids(form, b"Fields") {
                if let Some(t) = self.partial_name(root) {
                    take_name(&mut names, &t, self.id);
                }
            }
            self.carry.names = Some(names);
        }
        if let Some(old) = self.partial_name(number) {
            let known = self
                .carry
                .renames
                .iter()
                .find(|(s, o, _)| *s == source && *o == old)
                .map(|(_, _, new)| new.clone());
            let new = known.unwrap_or_else(|| {
                let names = self.carry.names.get_or_insert_default();
                if take_name(names, &old, source) {
                    return old.clone();
                }
                let mut k = 2;
                let new = loop {
                    let candidate = format!("{old} ({k})");
                    if names.binary_search_by(|n| n.0.cmp(&candidate)).is_err() {
                        break candidate;
                    }
                    k += 1;
                };
                take_name(names, &new, source);
                let entry = (source, old.clone(), new.clone());
                self.carry.renames.push(entry);
                self.carry.report.renamed.push((old.clone(), new.clone()));
                new
            });
            if new != old {
                self.set_entry(number, b"T", Object::String(encode_text(&new)));
            }
        }
        if let Some(d) = self.dict_mut(number) {
            for (key, value) in [(&b"DA"[..], default_da), (b"Q", default_q)] {
                if let Some(value) = value
                    && d.get(key).is_none()
                {
                    dict_set(d, key, value.clone());
                }
            }
        }
        if let Some(d) = self.dict_mut(form) {
            push(d, b"Fields", reference(number));
        }
    }

    fn partial_name(&mut self, number: u32) -> Option<String> {
        let t = self.dict(number)?.get(b"T")?.clone();
        match self.resolve(&t) {
            Object::String(t) => Some(decode_text(&t)),
            _ => None,
        }
    }

    /// Brings the font a copied field's default appearance names.
    fn carry_da(&mut self, source: &mut Document, number: u32) {
        let Some(da) = self.entry(number, b"DA") else {
            return;
        };
        let Object::String(da) = self.resolve(&da) else {
            return;
        };
        let Some((range, font)) = da_font(&da) else {
            return;
        };
        let Some(new) = self.carry_font(source, &font) else {
            return;
        };
        if new != font {
            let mut out = da[..range.start].to_vec();
            let mut written = Vec::new();
            crate::cos::write::write_name(&mut written, &new);
            out.extend_from_slice(&written[1..]);
            out.extend_from_slice(&da[range.end..]);
            self.set_entry(number, b"DA", Object::String(out));
        }
    }

    /// The form's font resource `font`.
    pub(crate) fn form_font(&mut self, font: &[u8]) -> Option<Object> {
        let form = self.acro_form(false)?;
        let dr = self.dict(form)?.get(b"DR")?.clone();
        let Object::Dictionary(dr) = self.resolve(&dr) else {
            return None;
        };
        let Object::Dictionary(fonts) = self.resolve(dr.get(b"Font")?) else {
            return None;
        };
        fonts.get(font).cloned()
    }

    /// Adds a font to the form's resources.
    pub(crate) fn add_form_font(&mut self, key: &[u8], value: Object) {
        let Some(form) = self.acro_form(true) else {
            return;
        };
        let dr = self.entry(form, b"DR");
        let mut dr = match dr.map(|v| self.resolve(&v)) {
            Some(Object::Dictionary(d)) => d,
            _ => Dictionary::default(),
        };
        let mut fonts = match dr.get(b"Font").cloned().map(|v| self.resolve(&v)) {
            Some(Object::Dictionary(d)) => d,
            _ => Dictionary::default(),
        };
        dict_set(&mut fonts, key, value);
        dict_set(&mut dr, b"Font", Object::Dictionary(fonts));
        self.set_entry(form, b"DR", Object::Dictionary(dr));
    }

    fn carry_font(&mut self, source: &mut Document, font: &[u8]) -> Option<Vec<u8>> {
        if let Some(known) = self
            .carry
            .fonts
            .iter()
            .find(|(s, theirs, _)| *s == source.id && theirs == font)
        {
            return Some(known.2.clone());
        }
        let theirs = source.form_font(font)?;
        let name = match self.form_font(font) {
            None => font.to_vec(),
            Some(ours) => {
                if self.fingerprint(&ours) == source.fingerprint(&theirs) {
                    let same = (source.id, font.to_vec(), font.to_vec());
                    self.carry.fonts.push(same);
                    return Some(font.to_vec());
                }
                let mut k = 2;
                loop {
                    let mut candidate = font.to_vec();
                    candidate.extend_from_slice(format!("_{k}").as_bytes());
                    if self.form_font(&candidate).is_none() {
                        break candidate;
                    }
                    k += 1;
                }
            }
        };
        let mut queue = Vec::new();
        let copy = self.copy_value(source, &theirs, &mut queue);
        self.copy_queue(source, &mut queue);
        self.add_form_font(&name, copy);
        let entry = (source.id, font.to_vec(), name.clone());
        self.carry.fonts.push(entry);
        Some(name)
    }

    /// An object written out with what it refers to, for telling whether
    /// two fonts are the same (a large one is given up on: not equal).
    fn fingerprint(&mut self, value: &Object) -> Vec<u8> {
        fn put(doc: &mut Document, value: &Object, out: &mut Vec<u8>, depth: usize) {
            if out.len() > 1 << 16 || depth > 8 {
                out.extend_from_slice(&doc.id.to_le_bytes());
                return;
            }
            match value {
                Object::Reference(n, _) => {
                    if let Some(s) = doc.stream(*n) {
                        let raw = s.raw();
                        let sum = raw.iter().fold(raw.len() as u32, |h, &b| {
                            (h ^ u32::from(b)).wrapping_mul(16_777_619)
                        });
                        out.extend_from_slice(&sum.to_le_bytes());
                        return;
                    }
                    let v = doc.resolve(value);
                    put(doc, &v, out, depth + 1);
                }
                Object::Array(items) => {
                    out.push(b'[');
                    for i in items {
                        put(doc, i, out, depth + 1);
                        out.push(b' ');
                    }
                    out.push(b']');
                }
                Object::Dictionary(d) => {
                    out.push(b'<');
                    for (k, v) in &d.0 {
                        // A font's own name for itself says nothing.
                        if k != b"Name" {
                            out.extend_from_slice(k);
                            out.push(b' ');
                            put(doc, v, out, depth + 1);
                        }
                    }
                    out.push(b'>');
                }
                other => out.extend_from_slice(&crate::cos::write::to_bytes(other)),
            }
        }
        let mut out = Vec::new();
        put(self, value, &mut out, 0);
        out
    }

    fn calculation(&mut self, number: u32) -> Option<Object> {
        let actions = self.dict(number)?.get(b"AA")?.clone();
        match self.resolve(&actions) {
            Object::Dictionary(d) => d.get(b"C").cloned(),
            _ => None,
        }
    }

    /// Lists the copied calculated fields in the order their document
    /// calculates them, or drops their calculations when its fields were
    /// renamed (they name fields that are now another document's).
    fn settle_calculations(&mut self, source: &mut Document) {
        let id = source.id;
        let mine: Vec<u32> = self
            .carry
            .calculated
            .iter()
            .filter(|(s, _)| *s == id)
            .map(|(_, n)| *n)
            .collect();
        if mine.is_empty() {
            return;
        }
        let Some(form) = self.acro_form(true) else {
            return;
        };
        let mut order = self.field_kids(form, b"CO");
        order.retain(|n| !mine.contains(n));
        if self.carry.renames.iter().any(|(s, ..)| *s == id) {
            for &n in &mine {
                let actions = self.entry(n, b"AA");
                if let Some(Object::Dictionary(mut actions)) = actions.map(|a| self.resolve(&a))
                    && dict_remove(&mut actions, b"C").is_some()
                {
                    self.carry.report.calculations += 1;
                    self.set_entry(n, b"AA", Object::Dictionary(actions));
                }
            }
            self.carry.calculated.retain(|(s, _)| *s != id);
        } else if let Some(theirs) = source.acro_form(false) {
            for n in source.field_kids(theirs, b"CO") {
                if let Some(&to) = self.copied.get(&(id, n))
                    && !order.contains(&to)
                {
                    order.push(to);
                }
            }
        }
        if let Some(d) = self.dict_mut(form) {
            if order.is_empty() {
                dict_remove(d, b"CO");
            } else {
                let order = order.into_iter().map(reference).collect();
                dict_set(d, b"CO", Object::Array(order));
            }
        }
    }

    /// Turns a signature's widget into a picture of it (a stamp).
    pub(crate) fn make_picture(&mut self, number: u32) {
        if let Some(d) = self.dict_mut(number) {
            for key in [
                &b"FT"[..],
                b"T",
                b"TU",
                b"TM",
                b"V",
                b"DV",
                b"Ff",
                b"MK",
                b"AA",
                b"A",
                b"H",
                b"Parent",
                b"Kids",
                b"Lock",
                b"SV",
                b"DA",
                b"Q",
            ] {
                dict_remove(d, key);
            }
            dict_set(d, b"Subtype", name(b"Stamp"));
        }
    }

    // ---- a page shown twice ----------------------------------------------

    /// Gives a page that shares its annotations with another page copies
    /// of its own. A field's widget is copied as a second widget of the
    /// same field.
    pub(crate) fn own_annotations(&mut self, page: u32) {
        let old = self.annotations(page);
        if old.is_empty() {
            return;
        }
        let mut copies: Vec<(u32, u32)> = Vec::new();
        let mut list = Vec::with_capacity(old.len());
        for &a in &old {
            let Some(mut d) = self.dict(a).cloned() else {
                continue;
            };
            dict_set(&mut d, b"P", reference(page));
            let widget = is_widget(&d);
            let copy = self.add(Object::Dictionary(d));
            if widget && !self.second_widget(a, copy) {
                continue;
            }
            copies.push((a, copy));
            list.push(copy);
        }
        // Comments refer to each other (a note's pop-up, a reply).
        for &copy in &list {
            if let Some(d) = self.dict_mut(copy) {
                let widget = is_widget(d);
                for key in [&b"Popup"[..], b"IRT", b"Parent"] {
                    if widget && key == b"Parent" {
                        continue;
                    }
                    if let Some(Object::Reference(n, _)) = d.get(key)
                        && let Some(&(_, to)) = copies.iter().find(|c| c.0 == *n)
                    {
                        dict_set(d, key, reference(to));
                    }
                }
            }
        }
        if let Some(d) = self.dict_mut(page) {
            let list = list.into_iter().map(reference).collect();
            dict_set(d, b"Annots", Object::Array(list));
        }
    }

    /// Links `copy`, a copy of widget `a`, into a's field; false when it
    /// has no place (an empty signature field).
    fn second_widget(&mut self, a: u32, copy: u32) -> bool {
        let chain = self.field_chain(a);
        let ft = self.field_type(&chain);
        match ft.as_deref() {
            None => return true,
            Some(b"Sig") => {
                let signed = matches!(self.inherited(&chain, b"V"), Some(Object::Dictionary(_)));
                self.make_picture(copy);
                return signed;
            }
            _ => {}
        }
        let own = chain.len() == 1 || self.dict(a).is_some_and(|d| d.get(b"T").is_some());
        let field = if own { self.split_field(a) } else { chain[1] };
        if own {
            // What the field keeps now, the copy must not repeat.
            let Some(d) = self.dict(a).cloned() else {
                return true;
            };
            let page = self.dict(copy).and_then(|c| c.get(b"P").cloned());
            let mut d = d;
            if let Some(p) = page {
                dict_set(&mut d, b"P", p);
            }
            self.set(copy, Object::Dictionary(d));
        }
        let option = self.option_of(field, a);
        self.set_entry(copy, b"Parent", reference(field));
        if let Some(d) = self.dict_mut(field) {
            push(d, b"Kids", reference(copy));
        }
        if let Some(option) = option {
            let mut options = match self.entry(field, b"Opt") {
                Some(o) => match self.resolve(&o) {
                    Object::Array(items) => items,
                    _ => Vec::new(),
                },
                None => Vec::new(),
            };
            options.push(option);
            self.set_entry(field, b"Opt", Object::Array(options));
        }
        true
    }

    /// Splits a field that is its own widget into a field with that widget
    /// as its only kid; the field's new number.
    fn split_field(&mut self, a: u32) -> u32 {
        const FIELD: [&[u8]; 14] = [
            b"FT", b"T", b"TU", b"TM", b"Ff", b"V", b"DV", b"MaxLen", b"Opt", b"TI", b"I", b"RV",
            b"DS", b"Parent",
        ];
        let Some(widget) = self.dict(a).cloned() else {
            return a;
        };
        let mut field = Dictionary::default();
        let mut rest = Dictionary::default();
        for (key, value) in widget.0 {
            if FIELD.contains(&key.as_slice()) {
                field.0.push((key, value));
            } else {
                if key == b"DA" || key == b"Q" {
                    field.0.push((key.clone(), value.clone()));
                }
                rest.0.push((key, value));
            }
        }
        // The field's own events (typing, formatting, checking,
        // calculating) go with it, the widget's stay.
        if let Some(actions) = dict_remove(&mut rest, b"AA")
            && let Object::Dictionary(actions) = self.resolve(&actions)
        {
            let (ours, theirs): (Vec<_>, Vec<_>) = actions
                .0
                .into_iter()
                .partition(|(k, _)| matches!(k.as_slice(), b"K" | b"F" | b"V" | b"C"));
            if !ours.is_empty() {
                dict_set(&mut field, b"AA", Object::Dictionary(Dictionary(ours)));
            }
            if !theirs.is_empty() {
                dict_set(&mut rest, b"AA", Object::Dictionary(Dictionary(theirs)));
            }
        }
        dict_set(&mut field, b"Kids", Object::Array(vec![reference(a)]));
        let parent = match field.get(b"Parent") {
            Some(Object::Reference(n, _)) => Some(*n),
            _ => None,
        };
        let number = self.add(Object::Dictionary(field));
        dict_set(&mut rest, b"Parent", reference(number));
        self.set(a, Object::Dictionary(rest));
        let form = self.acro_form(true);
        let mut lists = vec![(form, &b"CO"[..])];
        match parent {
            Some(p) => lists.push((Some(p), b"Kids")),
            None => lists.push((form, b"Fields")),
        }
        for (holder, key) in lists {
            let Some(holder) = holder else { continue };
            if self.dict(holder).is_none_or(|d| d.get(key).is_none()) {
                continue;
            }
            let mut listed = self.field_kids(holder, key);
            let mut found = false;
            for n in &mut listed {
                if *n == a {
                    *n = number;
                    found = true;
                }
            }
            if found && let Some(d) = self.dict_mut(holder) {
                let listed = listed.into_iter().map(reference).collect();
                dict_set(d, key, Object::Array(listed));
            }
        }
        for (_, n) in &mut self.carry.calculated {
            if *n == a {
                *n = number;
            }
        }
        number
    }

    // ---- pages taken out ----------------------------------------------------

    /// Takes the widgets of removed pages out of the form, with the fields
    /// that have no widget left, and the bookmarks that led to those pages.
    /// Called before saving.
    pub(crate) fn settle_removed_pages(&mut self) {
        let removed = std::mem::take(&mut self.carry.removed);
        let present: HashSet<u32> = self.pages.iter().copied().collect();
        let removed: Vec<u32> = removed
            .into_iter()
            .filter(|p| !present.contains(p))
            .collect();
        if removed.is_empty() {
            return;
        }
        let mut kept = HashSet::new();
        for page in self.pages.clone() {
            kept.extend(self.annotations(page));
        }
        let mut gone = Vec::new();
        for &page in &removed {
            gone.extend(
                self.annotations(page)
                    .into_iter()
                    .filter(|a| !kept.contains(a)),
            );
        }
        self.drop_widgets(&gone);
        let removed: HashSet<u32> = removed.into_iter().collect();
        let outline = self.read_outline();
        fn leads(list: &[Bookmark], to: &HashSet<u32>) -> bool {
            list.iter().any(|b| {
                b.target.as_ref().is_some_and(|(p, _)| to.contains(p)) || leads(&b.kids, to)
            })
        }
        if leads(&outline, &removed) {
            let kept = self.keep_bookmarks(outline, true, &mut |_, page| {
                (!removed.contains(&page)).then_some(page)
            });
            if let Some(catalog) = self.catalog_number()
                && let Some(d) = self.dict_mut(catalog)
            {
                dict_remove(d, b"Outlines");
            }
            self.write_outline(kept);
        }
    }

    /// Unlinks widgets from their fields; a field left with none goes too.
    pub(crate) fn drop_widgets(&mut self, widgets: &[u32]) {
        for &w in widgets {
            if !self.dict(w).is_some_and(is_widget) {
                continue;
            }
            let chain = self.field_chain(w);
            for (k, &node) in chain.iter().enumerate() {
                let (holder, key) = match chain.get(k + 1) {
                    Some(&up) => (up, &b"Kids"[..]),
                    None => match self.acro_form(false) {
                        Some(form) => (form, &b"Fields"[..]),
                        None => break,
                    },
                };
                let options = if key == b"Kids" {
                    self.option_of(holder, node)
                        .and_then(|_| self.dict(holder)?.get(b"Opt").cloned())
                } else {
                    None
                };
                let mut listed = self.field_kids(holder, key);
                let at = listed.iter().position(|&n| n == node);
                listed.retain(|&n| n != node);
                let empty = listed.is_empty();
                // A button field's options go by its widgets' places.
                let options = match (options.map(|o| self.resolve(&o)), at) {
                    (Some(Object::Array(mut o)), Some(at))
                        if o.len() > at && self.field_type(&chain).as_deref() == Some(b"Btn") =>
                    {
                        o.remove(at);
                        Some(o)
                    }
                    _ => None,
                };
                if let Some(d) = self.dict_mut(holder) {
                    let listed = listed.into_iter().map(reference).collect();
                    dict_set(d, key, Object::Array(listed));
                    if let Some(o) = options {
                        dict_set(d, b"Opt", Object::Array(o));
                    }
                }
                if !empty || key == b"Fields" {
                    break;
                }
            }
        }
        if let Some(form) = self.acro_form(false) {
            let calculated = self.field_kids(form, b"CO");
            if !calculated.is_empty() {
                let live: HashSet<u32> = self.form_tree().iter().map(|f| f.number).collect();
                let order = calculated
                    .into_iter()
                    .filter(|n| live.contains(n))
                    .map(reference)
                    .collect();
                self.set_entry(form, b"CO", Object::Array(order));
            }
        }
    }

    // ---- bookmarks -------------------------------------------------------------

    fn read_outline(&mut self) -> Vec<Bookmark> {
        let Some(Object::Dictionary(root)) = self.catalog_entry(b"Outlines") else {
            return Vec::new();
        };
        let mut seen = HashSet::new();
        match root.get(b"First") {
            Some(Object::Reference(n, _)) => self.read_bookmarks(*n, &mut seen, 0),
            _ => Vec::new(),
        }
    }

    fn read_bookmarks(
        &mut self,
        first: u32,
        seen: &mut HashSet<u32>,
        depth: usize,
    ) -> Vec<Bookmark> {
        let mut out = Vec::new();
        let mut next = Some(first);
        while let Some(n) = next {
            if depth >= DEPTH || seen.len() >= BOOKMARKS || !seen.insert(n) {
                break;
            }
            let Some(d) = self.dict(n).cloned() else {
                break;
            };
            next = match d.get(b"Next") {
                Some(Object::Reference(n, _)) => Some(*n),
                _ => None,
            };
            let action = match d.get(b"A").map(|a| self.resolve(a)) {
                Some(Object::Dictionary(a)) => Some(a),
                _ => None,
            };
            let goes = action.as_ref().is_some_and(|a| name_is(a, b"S", b"GoTo"));
            let dest = d.get(b"Dest").cloned().or_else(|| {
                action
                    .as_ref()
                    .filter(|_| goes)
                    .and_then(|a| a.get(b"D").cloned())
            });
            let target = dest.and_then(|dest| self.destination(&dest));
            let action = action
                .filter(|a| !goes && name_is(a, b"S", b"URI"))
                .map(|a| {
                    let uri = a.get(b"URI").map(|u| self.resolve(u));
                    Object::Dictionary(dict(vec![
                        (b"S", name(b"URI")),
                        (b"URI", uri.unwrap_or(Object::Null)),
                    ]))
                });
            let mut look = Vec::new();
            for key in [&b"C"[..], b"F"] {
                if let Some(v) = d.get(key) {
                    look.push((key, self.resolve(v)));
                }
            }
            let title = match d.get(b"Title").map(|t| self.resolve(t)) {
                Some(t @ Object::String(_)) => t,
                _ => Object::String(Vec::new()),
            };
            let kids = match d.get(b"First") {
                Some(Object::Reference(n, _)) => self.read_bookmarks(*n, seen, depth + 1),
                _ => Vec::new(),
            };
            out.push(Bookmark {
                title,
                target,
                action,
                look,
                open: d.get(b"Count").and_then(Object::as_integer).unwrap_or(0) > 0,
                kids,
            });
        }
        out
    }

    /// The bookmarks whose page `map` still knows, with their parents.
    fn keep_bookmarks(
        &mut self,
        list: Vec<Bookmark>,
        actions: bool,
        map: &mut dyn FnMut(&mut Document, u32) -> Option<u32>,
    ) -> Vec<Bookmark> {
        let mut out = Vec::new();
        for mut b in list {
            let kids = std::mem::take(&mut b.kids);
            let had_target = b.target.is_some();
            b.kids = self.keep_bookmarks(kids, actions, map);
            b.target = b
                .target
                .and_then(|(page, rest)| map(self, page).map(|p| (p, rest)));
            if !actions {
                b.action = None;
            }
            // A heading that never led anywhere stays when nothing is cut.
            let heading = actions && !had_target && b.kids.is_empty();
            if b.target.is_some() || b.action.is_some() || !b.kids.is_empty() || heading {
                out.push(b);
            }
        }
        out
    }

    /// Adds bookmarks at the end of the outline; how many.
    fn write_outline(&mut self, list: Vec<Bookmark>) -> usize {
        if list.is_empty() {
            return 0;
        }
        let Some(catalog) = self.catalog_number() else {
            return 0;
        };
        let root = match self.entry(catalog, b"Outlines") {
            Some(Object::Reference(n, _)) if self.dict(n).is_some() => n,
            _ => {
                let n = self.add(Object::Dictionary(dict(vec![(b"Type", name(b"Outlines"))])));
                self.set_entry(catalog, b"Outlines", reference(n));
                n
            }
        };
        let last = match self.entry(root, b"Last") {
            Some(Object::Reference(n, _)) if self.dict(n).is_some() => Some(n),
            _ => None,
        };
        let shown = self
            .dict(root)
            .and_then(|d| d.get(b"Count").and_then(Object::as_integer))
            .unwrap_or(0)
            .max(0);
        let mut total = 0;
        let (first, end, visible) = self.write_bookmarks(list, root, last, &mut total);
        if let Some(d) = self.dict_mut(root) {
            if last.is_none() {
                dict_set(d, b"First", reference(first));
            }
            dict_set(d, b"Last", reference(end));
            dict_set(d, b"Count", Object::Integer(shown + visible));
        }
        total
    }

    fn write_bookmarks(
        &mut self,
        list: Vec<Bookmark>,
        parent: u32,
        mut previous: Option<u32>,
        total: &mut usize,
    ) -> (u32, u32, i64) {
        let mut first = 0;
        let mut end = 0;
        let mut visible = 0;
        for (k, b) in list.into_iter().enumerate() {
            let mut d = dict(vec![(b"Title", b.title), (b"Parent", reference(parent))]);
            if let Some((page, rest)) = b.target {
                let mut dest = vec![reference(page)];
                dest.extend(rest);
                dict_set(&mut d, b"Dest", Object::Array(dest));
            } else if let Some(action) = b.action {
                dict_set(&mut d, b"A", action);
            }
            for (key, value) in b.look {
                dict_set(&mut d, key, value);
            }
            if let Some(p) = previous {
                dict_set(&mut d, b"Prev", reference(p));
            }
            let n = self.add(Object::Dictionary(d));
            if let Some(p) = previous {
                self.set_entry(p, b"Next", reference(n));
            }
            *total += 1;
            visible += 1;
            if !b.kids.is_empty() {
                let (kid, last_kid, inside) = self.write_bookmarks(b.kids, n, None, total);
                if b.open {
                    visible += inside;
                }
                if let Some(d) = self.dict_mut(n) {
                    dict_set(d, b"First", reference(kid));
                    dict_set(d, b"Last", reference(last_kid));
                    let count = if b.open { inside } else { -inside };
                    dict_set(d, b"Count", Object::Integer(count));
                }
            }
            if k == 0 {
                first = n;
            }
            previous = Some(n);
            end = n;
        }
        (first, end, visible)
    }

    /// Adds `source`'s bookmarks that lead to pages copied from it (and
    /// their parents) after this document's own, pointing at the copies.
    /// With `under`, they go under one bookmark of that name, which leads
    /// to the first of the copied pages and is there even when the source
    /// has none. Returns how many bookmarks were added.
    pub fn copy_outline(&mut self, source: &mut Document, under: Option<&str>) -> usize {
        let here: HashSet<u32> = self.pages.iter().copied().collect();
        let id = source.id;
        let copy_of = |doc: &Document, page: u32| {
            let to = *doc.copied.get(&(id, page))?;
            here.contains(&to).then_some(to)
        };
        let copies: HashSet<u32> = source
            .pages
            .iter()
            .filter_map(|&p| copy_of(self, p))
            .collect();
        let whole = source.pages.iter().all(|&p| copy_of(self, p).is_some());
        let outline = source.read_outline();
        let mut kept = self.keep_bookmarks(outline, whole, &mut |doc, page| copy_of(doc, page));
        if let Some(title) = under
            && let Some(&first) = self.pages.iter().find(|p| copies.contains(p))
        {
            kept = vec![Bookmark {
                title: Object::String(encode_text(title)),
                target: Some((first, vec![name(b"Fit")])),
                action: None,
                look: Vec::new(),
                open: kept.len() <= 12,
                kids: kept,
            }];
        }
        let added = self.write_outline(kept);
        self.carry.report.bookmarks += added;
        added
    }

    /// What came along with the pages copied into this document.
    pub fn carried(&self) -> &Carried {
        &self.carry.report
    }
}
