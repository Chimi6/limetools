//! Filling in forms (AcroForm, ISO 32000-1 §12.7): reading the fields as
//! a page can offer them, setting their values, and turning a form into
//! plain page content.
//!
//! A value goes into the field and into the **appearance** of every widget
//! that shows it (`look`), so it reads the same in every viewer, not only
//! in one that redraws forms. The first change also settles what would
//! contradict the new values: an XFA copy of the form is dropped (viewers
//! that know XFA would show it instead of the fields), signatures become
//! pictures of themselves (they cannot verify a changed file), and a form
//! that asked its viewer to draw the fields (`NeedAppearances`) has them
//! all drawn here.
//!
//! Scripts are never run: a field that a script formats is written as
//! typed, and `Field::format` and `Field::calculated` say so to the caller.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use crate::Error;
use crate::carry::FieldNode;
use crate::cos::write::{write_name, write_real};
use crate::cos::{Dictionary, Object, dict_remove, dict_set, name};
use crate::doc::{Document, decode_text, encode_text};
use crate::font::FontId;
use crate::geom::{Matrix, Rect};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FieldKind {
    Text,
    Checkbox,
    Radio,
    /// A list that opens (a combo box).
    Dropdown,
    List,
    /// A push button: nothing to fill in.
    Button,
    Signature,
}

/// How a field's script writes its value: known by the names of the
/// functions Acrobat's own dialogs put there, never by running them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Format {
    /// `date`, `time`, `number`, `percent`, `special` or `custom`.
    pub kind: &'static str,
    /// The call's arguments as written (`"mm/dd/yyyy"`).
    pub detail: String,
}

/// Where a field is shown.
#[derive(Debug, Clone, PartialEq)]
pub struct Widget {
    /// The widget's id (its object number).
    pub id: u32,
    pub page: usize,
    /// [x0, y0, x1, y1] in default user space.
    pub rect: [f64; 4],
    /// The turn of its text, counter-clockwise: 0, 90, 180 or 270.
    pub rotation: i32,
    /// A check box's or radio button's value when on.
    pub state: String,
    /// What that choice is called in exported data, when it has a name of
    /// its own there.
    pub export: String,
    pub on: bool,
    /// Not shown on screen.
    pub hidden: bool,
    /// A button's caption, or the ZapfDingbats character of its mark.
    pub caption: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Field {
    /// The field's id (its object number).
    pub id: u32,
    pub name: String,
    /// The description for people (`TU`), when there is one.
    pub label: String,
    pub kind: FieldKind,
    pub read_only: bool,
    pub required: bool,
    pub multiline: bool,
    pub password: bool,
    /// One character to a cell, `max_length` cells.
    pub comb: bool,
    pub max_length: Option<u32>,
    /// A dropdown that also takes typed text.
    pub editable: bool,
    /// A list that takes several choices.
    pub multiple: bool,
    /// A radio group that cannot be cleared by clicking.
    pub always_one: bool,
    pub value: String,
    pub default: String,
    /// (exported value, shown text).
    pub options: Vec<(String, String)>,
    /// The options chosen.
    pub selected: Vec<usize>,
    /// 0 left, 1 centred, 2 right.
    pub align: u8,
    /// The font size asked for; 0 fits the text to the box.
    pub size: f64,
    pub format: Option<Format>,
    /// A script works this value out from other fields.
    pub calculated: bool,
    /// It has a script that checks what is typed.
    pub checked: bool,
    pub widgets: Vec<Widget>,
}

/// A form, as a page would show it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Form {
    /// Fields shown on a page, in the form's order.
    pub fields: Vec<Field>,
    /// Widget ids in tab order, page by page.
    pub order: Vec<u32>,
    /// Fields that are on no page.
    pub unplaced: usize,
    /// `none`; `beside`: an XFA copy of the fields; `only`: an XFA form
    /// that viewers without XFA cannot show.
    pub xfa: &'static str,
    /// Signatures with a value.
    pub signatures: usize,
    /// The document has scripts of its own.
    pub scripts: bool,
}

/// How a value came out on the page.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Filled {
    /// Characters no font at hand can draw: in the field, not on the page.
    pub missing: String,
    /// The text is longer than its box, so its end is cut off.
    pub clipped: bool,
}

impl Filled {
    pub(crate) fn add(&mut self, other: Filled) {
        for c in other.missing.chars() {
            if !self.missing.contains(c) {
                self.missing.push(c);
            }
        }
        self.clipped |= other.clipped;
    }
}

/// A form being filled in.
#[derive(Default)]
pub(crate) struct FormState {
    /// The first change has been settled (`touch_form`).
    touched: bool,
    /// `set_form_fonts`.
    pub fonts: Vec<FontId>,
    /// What each of the form's fonts can draw, by its object number.
    pub codes: Vec<(u32, Rc<FontCodes>)>,
    structure: Option<Rc<HashMap<u32, u32>>>,
}

/// What one of the form's fonts has: its characters, sorted, each with its
/// bytes and width, and its ascent and descent in ems.
pub(crate) struct FontCodes {
    pub chars: Vec<(char, Vec<u8>, f64)>,
    pub ascent: f64,
    pub descent: f64,
}

impl FontCodes {
    pub fn get(&self, c: char) -> Option<(&[u8], f64)> {
        let at = self.chars.binary_search_by(|e| e.0.cmp(&c)).ok()?;
        let (_, bytes, width) = &self.chars[at];
        Some((bytes, *width))
    }
}

// Field flags (tables 221, 226, 228 and 230).
pub(crate) const READ_ONLY: i64 = 1;
const REQUIRED: i64 = 1 << 1;
pub(crate) const MULTILINE: i64 = 1 << 12;
pub(crate) const PASSWORD: i64 = 1 << 13;
const NO_TOGGLE_TO_OFF: i64 = 1 << 14;
const RADIO: i64 = 1 << 15;
const PUSH_BUTTON: i64 = 1 << 16;
const COMBO: i64 = 1 << 17;
const EDIT: i64 = 1 << 18;
const FILE_SELECT: i64 = 1 << 20;
const MULTI_SELECT: i64 = 1 << 21;
pub(crate) const COMB: i64 = 1 << 24;
const IN_UNISON: i64 = 1 << 25;

/// Text of a name or string value: names are UTF-8 when valid.
fn value_text(value: &Object) -> String {
    match value {
        Object::String(s) => decode_text(s),
        Object::Name(n) => match std::str::from_utf8(n) {
            Ok(t) => t.to_string(),
            Err(_) => decode_text(n),
        },
        Object::Integer(_) | Object::Real(_) => {
            String::from_utf8_lossy(&crate::cos::write::to_bytes(value)).into_owned()
        }
        _ => String::new(),
    }
}

impl Document {
    pub(crate) fn field_flags(&mut self, chain: &[u32]) -> i64 {
        self.inherited(chain, b"Ff")
            .and_then(|v| v.as_integer())
            .unwrap_or(0)
    }

    fn field_kind(&mut self, chain: &[u32]) -> Option<FieldKind> {
        let flags = self.field_flags(chain);
        let Some(Object::Name(ft)) = self.inherited(chain, b"FT") else {
            return None;
        };
        Some(match ft.as_slice() {
            b"Tx" => FieldKind::Text,
            b"Btn" if flags & PUSH_BUTTON != 0 => FieldKind::Button,
            b"Btn" if flags & RADIO != 0 => FieldKind::Radio,
            b"Btn" => FieldKind::Checkbox,
            b"Ch" if flags & COMBO != 0 => FieldKind::Dropdown,
            b"Ch" => FieldKind::List,
            b"Sig" => FieldKind::Signature,
            _ => return None,
        })
    }

    /// A string or stream value as text (a rich or long value may be a
    /// stream).
    pub(crate) fn text_value(&mut self, chain: &[u32], key: &[u8]) -> String {
        for &n in chain {
            match self.entry(n, key) {
                None | Some(Object::Null) => continue,
                Some(Object::Reference(s, _)) if self.stream(s).is_some() => {
                    let bytes = self.stream(s).and_then(|s| s.decoded().ok());
                    return decode_text(&bytes.unwrap_or_default());
                }
                Some(v) => return value_text(&self.resolve(&v)),
            }
        }
        String::new()
    }

    pub(crate) fn field_options(&mut self, chain: &[u32]) -> Vec<(String, String)> {
        let Some(Object::Array(items)) = self.inherited(chain, b"Opt") else {
            return Vec::new();
        };
        items
            .iter()
            .map(|item| match self.resolve(item) {
                Object::Array(pair) => {
                    let first = pair.first().map(|o| self.resolve(o));
                    let second = pair.get(1).map(|o| self.resolve(o));
                    let value = first.as_ref().map(value_text).unwrap_or_default();
                    let shown = second.as_ref().map(value_text);
                    let shown = shown.unwrap_or_else(|| value.clone());
                    (value, shown)
                }
                other => {
                    let t = value_text(&other);
                    (t.clone(), t)
                }
            })
            .collect()
    }

    /// The options a choice field has chosen, by its value, else by `I`.
    pub(crate) fn field_selection(
        &mut self,
        chain: &[u32],
        options: &[(String, String)],
    ) -> Vec<usize> {
        let values: Vec<String> = match self.inherited(chain, b"V") {
            Some(Object::Array(items)) => items
                .iter()
                .map(|v| {
                    let v = self.resolve(v);
                    value_text(&v)
                })
                .collect(),
            Some(v) => vec![value_text(&v)],
            None => return Vec::new(),
        };
        let index: Vec<usize> = match self.inherited(chain, b"I") {
            Some(Object::Array(items)) => items
                .iter()
                .filter_map(|v| usize::try_from(v.as_integer()?).ok())
                .filter(|&i| i < options.len())
                .collect(),
            _ => Vec::new(),
        };
        // `I` tells apart options with the same value, when it agrees.
        if index.len() == values.len()
            && index
                .iter()
                .zip(&values)
                .all(|(&i, v)| options[i].0 == *v || options[i].1 == *v)
        {
            return index;
        }
        let mut out = Vec::new();
        for v in values {
            let at = options
                .iter()
                .position(|o| o.0 == v)
                .or_else(|| options.iter().position(|o| o.1 == v));
            if let Some(at) = at
                && !out.contains(&at)
            {
                out.push(at);
            }
        }
        out.sort_unstable();
        out
    }

    /// A script's text, from an entry of a field's additional actions.
    fn script(&mut self, chain: &[u32], event: &[u8]) -> Option<String> {
        let Object::Dictionary(actions) = self.inherited(&chain[..1], b"AA")? else {
            return None;
        };
        let Object::Dictionary(action) = self.resolve(actions.get(event)?) else {
            return None;
        };
        let js = action.get(b"JS")?.clone();
        if let Object::Reference(n, _) = js
            && let Some(s) = self.stream(n)
        {
            return Some(decode_text(&s.decoded().unwrap_or_default()));
        }
        match self.resolve(&js) {
            Object::String(s) => Some(decode_text(&s)),
            _ => None,
        }
    }

    fn field_format(&mut self, chain: &[u32]) -> Option<Format> {
        let js = self
            .script(chain, b"F")
            .or_else(|| self.script(chain, b"K"))?;
        if js.trim().is_empty() {
            return None;
        }
        for (function, kind) in [
            ("AFDate_", "date"),
            ("AFTime_", "time"),
            ("AFNumber_", "number"),
            ("AFPercent_", "percent"),
            ("AFSpecial_", "special"),
        ] {
            if let Some(at) = js.find(function) {
                let rest = &js[at..];
                let detail = rest
                    .find('(')
                    .and_then(|open| Some(&rest[open + 1..rest.rfind(')')?.max(open + 1)]))
                    .map(|d| d.split(");").next().unwrap_or(d))
                    .unwrap_or("");
                return Some(Format {
                    kind,
                    detail: detail.trim().chars().take(200).collect(),
                });
            }
        }
        Some(Format {
            kind: "custom",
            detail: String::new(),
        })
    }

    /// The name of a check box's or radio button's "on" appearance.
    pub(crate) fn on_state(&mut self, widget: u32) -> Option<Vec<u8>> {
        let ap = self.dict(widget)?.get(b"AP").cloned();
        if let Some(Object::Dictionary(ap)) = ap.map(|a| self.resolve(&a)) {
            for key in [&b"N"[..], b"D"] {
                let Some(Object::Reference(..) | Object::Dictionary(_)) = ap.get(key) else {
                    continue;
                };
                if let Some(Object::Reference(n, _)) = ap.get(key)
                    && self.stream(*n).is_some()
                {
                    continue;
                }
                if let Object::Dictionary(states) = self.resolve(ap.get(key)?)
                    && let Some((on, _)) = states.0.iter().find(|(k, _)| k != b"Off")
                {
                    return Some(on.clone());
                }
            }
        }
        match self.dict(widget)?.get(b"AS") {
            Some(Object::Name(n)) if n != b"Off" => Some(n.clone()),
            _ => None,
        }
    }

    pub(crate) fn rect_of(&mut self, number: u32) -> Option<Rect> {
        let r = self.dict(number)?.get(b"Rect")?.clone();
        let Object::Array(v) = self.resolve(&r) else {
            return None;
        };
        if v.len() != 4 {
            return None;
        }
        let mut n = [0.0; 4];
        for (slot, v) in n.iter_mut().zip(&v) {
            *slot = self.resolve(v).as_number().filter(|v| v.is_finite())?;
        }
        Some(Rect::new(n[0], n[1], n[2], n[3]))
    }

    /// The page each widget is on.
    fn widget_pages(&mut self) -> HashMap<u32, u32> {
        let mut out = HashMap::new();
        for (index, page) in self.pages.clone().into_iter().enumerate() {
            for a in self.annotations(page) {
                out.entry(a).or_insert(index as u32);
            }
        }
        out
    }

    /// The form's fields as they are shown, with their values.
    pub fn form(&mut self) -> Form {
        let pages = self.widget_pages();
        let mut out = Form {
            xfa: "none",
            ..Form::default()
        };
        for node in self.form_tree() {
            let chain = self.field_chain(node.number);
            let Some(kind) = self.field_kind(&chain) else {
                continue;
            };
            let widgets = self.read_widgets(&node, &chain, kind, &pages);
            if kind == FieldKind::Signature
                && matches!(self.inherited(&chain, b"V"), Some(Object::Dictionary(_)))
            {
                out.signatures += 1;
            }
            if widgets.is_empty() {
                out.unplaced += usize::from(kind != FieldKind::Signature);
                continue;
            }
            // Two fields of one name are one field, shown in both places.
            if !node.name.is_empty()
                && let Some(same) = out
                    .fields
                    .iter_mut()
                    .find(|f| f.name == node.name && f.kind == kind)
            {
                same.widgets.extend(widgets);
                continue;
            }
            let field = self.read_field(&node, &chain, kind, widgets);
            out.fields.push(field);
        }
        let shown: HashSet<u32> = out
            .fields
            .iter()
            .flat_map(|f| f.widgets.iter().map(|w| w.id))
            .collect();
        for index in 0..self.pages.len() {
            out.order.extend(
                self.tab_order(index)
                    .into_iter()
                    .filter(|w| shown.contains(w)),
            );
        }
        if let Some(form) = self.acro_form(false)
            && self.dict(form).is_some_and(|d| d.get(b"XFA").is_some())
        {
            let catalog = self.catalog_number();
            let rendered = catalog
                .and_then(|c| self.dict(c))
                .is_some_and(|d| d.get(b"NeedsRendering") == Some(&Object::Bool(true)));
            out.xfa = if rendered || out.fields.is_empty() {
                "only"
            } else {
                "beside"
            };
        }
        out.scripts = self.document_scripts();
        out
    }

    fn read_widgets(
        &mut self,
        node: &FieldNode,
        chain: &[u32],
        kind: FieldKind,
        pages: &HashMap<u32, u32>,
    ) -> Vec<Widget> {
        let value = self.inherited(chain, b"V");
        let mut out = Vec::new();
        let exports = match self.inherited(chain, b"Opt") {
            Some(Object::Array(v)) if matches!(kind, FieldKind::Checkbox | FieldKind::Radio) => v,
            _ => Vec::new(),
        };
        for (place, &id) in node.widgets.iter().enumerate() {
            let (Some(&page), Some(rect)) = (pages.get(&id), self.rect_of(id)) else {
                continue;
            };
            let flags = self
                .dict(id)
                .and_then(|d| d.get(b"F"))
                .and_then(Object::as_integer)
                .unwrap_or(0);
            let mk = self.widget_entry(id, b"MK");
            let part = |doc: &mut Document, key: &[u8]| {
                mk.as_ref().and_then(|d| d.get(key)).map(|v| doc.resolve(v))
            };
            let rotation = part(self, b"R").and_then(|v| v.as_integer()).unwrap_or(0);
            let caption = part(self, b"CA")
                .map(|v| value_text(&v))
                .unwrap_or_default();
            let button = matches!(kind, FieldKind::Checkbox | FieldKind::Radio);
            let state = if button { self.on_state(id) } else { None };
            // Shown on or off by `AS`; without it, by the field's value.
            let on = button
                && match self.entry(id, b"AS") {
                    Some(Object::Name(s)) => s != b"Off",
                    _ => match (&value, &state) {
                        (Some(Object::Name(v)), Some(s)) => v == s,
                        _ => false,
                    },
                };
            out.push(Widget {
                id,
                page: page as usize,
                rect: [rect.x0, rect.y0, rect.x1, rect.y1],
                rotation: crate::doc::normalize_rotation(rotation),
                state: state
                    .map(|s| value_text(&Object::Name(s)))
                    .unwrap_or_default(),
                export: exports
                    .get(place)
                    .map(|v| value_text(&self.resolve(v)))
                    .unwrap_or_default(),
                on,
                hidden: flags & 0b10_0010 != 0 || rect.is_empty(),
                caption,
            });
        }
        out
    }

    pub(crate) fn widget_entry(&mut self, widget: u32, key: &[u8]) -> Option<Dictionary> {
        let v = self.dict(widget)?.get(key)?.clone();
        match self.resolve(&v) {
            Object::Dictionary(d) => Some(d),
            _ => None,
        }
    }

    fn read_field(
        &mut self,
        node: &FieldNode,
        chain: &[u32],
        kind: FieldKind,
        widgets: Vec<Widget>,
    ) -> Field {
        let flags = self.field_flags(chain);
        let options = match kind {
            FieldKind::Dropdown | FieldKind::List => self.field_options(chain),
            _ => Vec::new(),
        };
        let selected = self.field_selection(chain, &options);
        let max_length = self
            .inherited(chain, b"MaxLen")
            .and_then(|v| u32::try_from(v.as_integer()?).ok())
            .filter(|&n| n > 0 && kind == FieldKind::Text);
        let text = kind == FieldKind::Text;
        let widget_chain = self.field_chain(widgets[0].id);
        let da = self.default_appearance(&widget_chain);
        let align = self.alignment(&widget_chain);
        let calculated = self
            .script(chain, b"C")
            .is_some_and(|s| !s.trim().is_empty());
        Field {
            id: node.number,
            name: node.name.clone(),
            label: self.text_value(chain, b"TU"),
            kind,
            read_only: flags & READ_ONLY != 0,
            required: flags & REQUIRED != 0,
            multiline: text && flags & MULTILINE != 0,
            password: text && flags & PASSWORD != 0,
            comb: text
                && max_length.is_some()
                && flags & COMB != 0
                && flags & (MULTILINE | PASSWORD | FILE_SELECT) == 0,
            max_length,
            editable: kind == FieldKind::Dropdown && flags & EDIT != 0,
            multiple: kind == FieldKind::List && flags & MULTI_SELECT != 0,
            always_one: kind == FieldKind::Radio && flags & NO_TOGGLE_TO_OFF != 0,
            value: match (kind, selected.first()) {
                (FieldKind::Signature | FieldKind::Button, _) => String::new(),
                (FieldKind::Dropdown, Some(&i)) => options[i].1.clone(),
                _ => self.text_value(chain, b"V"),
            },
            default: match kind {
                FieldKind::Signature | FieldKind::Button => String::new(),
                _ => self.text_value(chain, b"DV"),
            },
            options,
            selected,
            align,
            size: da.size,
            format: self.field_format(chain),
            calculated,
            checked: self
                .script(chain, b"V")
                .is_some_and(|s| !s.trim().is_empty()),
            widgets,
        }
    }

    // ---- the order of the Tab key ------------------------------------------

    /// A page's widgets in the order its `Tabs` entry asks for: by rows, by
    /// columns, by the document's structure, else as they are listed.
    fn tab_order(&mut self, index: usize) -> Vec<u32> {
        let page = self.pages[index];
        let mut widgets = Vec::new();
        for a in self.annotations(page) {
            if self.dict(a).is_some_and(crate::carry::is_widget) {
                widgets.push(a);
            }
        }
        let tabs = match self.entry(page, b"Tabs") {
            Some(Object::Name(n)) => n,
            _ => return widgets,
        };
        match tabs.as_slice() {
            b"R" | b"C" => {
                let rotation = self.page_info(index).map_or(0, |p| p.rotation);
                let mut places = Vec::with_capacity(widgets.len());
                for &w in &widgets {
                    let r = self.rect_of(w).unwrap_or(Rect::new(0.0, 0.0, 0.0, 0.0));
                    // Left, top and extent as the page is shown, y down.
                    let (x, y, wide, high) = match rotation {
                        90 => (r.y0, r.x0, r.y1 - r.y0, r.x1 - r.x0),
                        180 => (-r.x1, r.y0, r.x1 - r.x0, r.y1 - r.y0),
                        270 => (-r.y1, -r.x1, r.y1 - r.y0, r.x1 - r.x0),
                        _ => (r.x0, -r.y1, r.x1 - r.x0, r.y1 - r.y0),
                    };
                    places.push(if tabs == b"R" {
                        (y + high / 2.0, x, high, w)
                    } else {
                        (x + wide / 2.0, y, wide, w)
                    });
                }
                places.sort_by(|a, b| a.0.total_cmp(&b.0));
                let mut out = Vec::with_capacity(places.len());
                let mut line: Vec<(f64, f64, f64, u32)> = Vec::new();
                for p in places {
                    // A line ends where a widget's middle is past half of
                    // the first one's extent.
                    if line.first().is_some_and(|f| p.0 - f.0 > f.2.min(p.2) / 2.0) {
                        line.sort_by(|a, b| a.1.total_cmp(&b.1));
                        out.extend(line.drain(..).map(|p| p.3));
                    }
                    line.push(p);
                }
                line.sort_by(|a, b| a.1.total_cmp(&b.1));
                out.extend(line.into_iter().map(|p| p.3));
                out
            }
            b"S" => {
                let rank = self.structure_order();
                widgets.sort_by_key(|w| rank.get(w).copied().unwrap_or(u32::MAX));
                widgets
            }
            _ => widgets,
        }
    }

    /// Annotations in the order the structure tree mentions them.
    fn structure_order(&mut self) -> Rc<HashMap<u32, u32>> {
        if let Some(known) = &self.forms.structure {
            return Rc::clone(known);
        }
        let mut rank = HashMap::new();
        let mut seen = HashSet::new();
        let root = self
            .catalog_number()
            .and_then(|c| self.dict(c)?.get(b"StructTreeRoot").cloned());
        let mut stack: Vec<Object> = root.into_iter().collect();
        while let Some(node) = stack.pop() {
            if let Object::Reference(n, _) = node
                && (seen.len() > 500_000 || !seen.insert(n))
            {
                continue;
            }
            match self.resolve(&node) {
                Object::Dictionary(d) => {
                    if let Some(Object::Reference(n, _)) = d.get(b"Obj") {
                        let next = rank.len() as u32;
                        rank.entry(*n).or_insert(next);
                    }
                    if let Some(kids) = d.get(b"K") {
                        stack.push(kids.clone());
                    }
                }
                Object::Array(items) => {
                    stack.extend(items.into_iter().rev());
                }
                _ => {}
            }
        }
        let rank = Rc::new(rank);
        self.forms.structure = Some(Rc::clone(&rank));
        rank
    }

    // ---- filling in ------------------------------------------------------------

    /// Fonts for characters a form's own fonts and the standard ones do not
    /// have, tried in order.
    pub fn set_form_fonts(&mut self, fonts: Vec<FontId>) {
        self.forms.fonts = fonts;
    }

    /// The nodes that make up field `id`: itself and others of its name.
    fn field_nodes(&mut self, id: u32) -> Result<(FieldKind, Vec<FieldNode>), Error> {
        let tree = self.form_tree();
        let own = tree
            .iter()
            .find(|f| f.number == id)
            .cloned()
            .ok_or(Error::NoField)?;
        let chain = self.field_chain(id);
        let kind = self.field_kind(&chain).ok_or(Error::NoField)?;
        let mut out = vec![own.clone()];
        if !own.name.is_empty() {
            for node in tree {
                if node.number != id && node.name == own.name {
                    let chain = self.field_chain(node.number);
                    if self.field_kind(&chain) == Some(kind) {
                        out.push(node);
                    }
                }
            }
        }
        Ok((kind, out))
    }

    /// Settles what would contradict new values: see the module's notes.
    fn touch_form(&mut self) -> Filled {
        let mut out = Filled::default();
        if self.forms.touched {
            return out;
        }
        self.forms.touched = true;
        self.release_signatures();
        let Some(form) = self.acro_form(false) else {
            return out;
        };
        let redraw =
            self.dict(form).and_then(|d| d.get(b"NeedAppearances")) == Some(&Object::Bool(true));
        if let Some(d) = self.dict_mut(form) {
            dict_remove(d, b"XFA");
            dict_remove(d, b"NeedAppearances");
        }
        if let Some(catalog) = self.catalog_number()
            && let Some(d) = self.dict_mut(catalog)
        {
            dict_remove(d, b"NeedsRendering");
        }
        for node in self.form_tree() {
            let chain = self.field_chain(node.number);
            match self.field_kind(&chain) {
                Some(FieldKind::Text | FieldKind::Dropdown | FieldKind::List) => {
                    for w in node.widgets {
                        let drawn = self.widget_entry(w, b"AP").is_some();
                        // A value without a look shows as nothing.
                        if redraw || !drawn {
                            out.add(self.draw_value(w));
                        }
                    }
                }
                Some(FieldKind::Checkbox | FieldKind::Radio) => {
                    for (k, w) in node.widgets.into_iter().enumerate() {
                        self.draw_button(w, k);
                    }
                }
                Some(FieldKind::Button) => {
                    for w in node.widgets {
                        if self.widget_entry(w, b"AP").is_none() {
                            self.draw_caption(w);
                        }
                    }
                }
                _ => {}
            }
        }
        out
    }

    /// Signatures become pictures of themselves, and what Reader's extra
    /// rights hung on goes: neither survives a change to the file.
    fn release_signatures(&mut self) {
        let mut signed = Vec::new();
        for node in self.form_tree() {
            let chain = self.field_chain(node.number);
            if self.field_kind(&chain) == Some(FieldKind::Signature)
                && matches!(self.inherited(&chain, b"V"), Some(Object::Dictionary(_)))
            {
                signed.extend(node.widgets);
            }
        }
        if !signed.is_empty() {
            self.drop_widgets(&signed);
            for w in signed {
                self.make_picture(w);
            }
        }
        if let Some(catalog) = self.catalog_number()
            && let Some(d) = self.dict_mut(catalog)
        {
            dict_remove(d, b"Perms");
        }
        if let Some(form) = self.acro_form(false)
            && let Some(d) = self.dict_mut(form)
        {
            dict_remove(d, b"SigFlags");
        }
    }

    /// Stores a field's value, dropping what else would speak for it.
    fn store_value(&mut self, node: &FieldNode, value: Object, index: Option<Object>) {
        if let Some(d) = self.dict_mut(node.number) {
            dict_set(d, b"V", value);
            dict_remove(d, b"RV");
            dict_remove(d, b"I");
            if let Some(index) = index {
                dict_set(d, b"I", index);
            }
        }
        for &w in &node.widgets {
            if w != node.number
                && let Some(d) = self.dict_mut(w)
            {
                for key in [&b"V"[..], b"RV", b"I"] {
                    dict_remove(d, key);
                }
            }
        }
    }

    /// Types `text` into a text field, or into a dropdown that takes text.
    pub fn set_field_text(&mut self, id: u32, text: &str) -> Result<Filled, Error> {
        let (kind, nodes) = self.field_nodes(id)?;
        let chain = self.field_chain(id);
        let flags = self.field_flags(&chain);
        match kind {
            FieldKind::Text => {}
            FieldKind::Dropdown if flags & EDIT != 0 || text.is_empty() => {}
            _ => return Err(Error::Unsupported("typing in this field".into())),
        }
        // Lines end with a carriage return in a field's value.
        let mut value = text.replace("\r\n", "\r").replace('\n', "\r");
        if kind == FieldKind::Dropdown || flags & MULTILINE == 0 {
            value = value.replace('\r', " ");
        }
        if let Some(max) = self
            .inherited(&chain, b"MaxLen")
            .and_then(|v| usize::try_from(v.as_integer()?).ok())
            .filter(|&n| n > 0 && kind == FieldKind::Text)
        {
            value = value.chars().take(max).collect();
        }
        self.touch_form();
        let mut out = Filled::default();
        for node in nodes {
            self.store_value(&node, Object::String(encode_text(&value)), None);
            for w in node.widgets {
                out.add(self.draw_value(w));
            }
        }
        Ok(out)
    }

    /// Chooses options of a dropdown or list by their places.
    pub fn set_field_choice(&mut self, id: u32, chosen: &[usize]) -> Result<Filled, Error> {
        let (kind, nodes) = self.field_nodes(id)?;
        if !matches!(kind, FieldKind::Dropdown | FieldKind::List) {
            return Err(Error::Unsupported("choosing in this field".into()));
        }
        let chain = self.field_chain(id);
        let options = self.field_options(&chain);
        let several = kind == FieldKind::List && self.field_flags(&chain) & MULTI_SELECT != 0;
        let mut chosen: Vec<usize> = chosen
            .iter()
            .copied()
            .filter(|&i| i < options.len())
            .collect();
        chosen.sort_unstable();
        chosen.dedup();
        if !several {
            chosen.truncate(1);
        }
        let export = |i: usize| Object::String(encode_text(&options[i].0));
        let value = match chosen.as_slice() {
            [] => Object::String(Vec::new()),
            [one] => export(*one),
            many => Object::Array(many.iter().map(|&i| export(i)).collect()),
        };
        let index = Object::Array(chosen.iter().map(|&i| Object::Integer(i as i64)).collect());
        self.touch_form();
        let mut out = Filled::default();
        for node in nodes {
            let index = (!chosen.is_empty()).then(|| index.clone());
            self.store_value(&node, value.clone(), index);
            for w in node.widgets {
                out.add(self.draw_value(w));
            }
        }
        Ok(out)
    }

    /// Turns a check box or radio button on by its widget's id, or all of
    /// the field off (None).
    pub fn set_field_button(&mut self, id: u32, widget: Option<u32>) -> Result<(), Error> {
        let (kind, nodes) = self.field_nodes(id)?;
        if !matches!(kind, FieldKind::Checkbox | FieldKind::Radio) {
            return Err(Error::Unsupported("ticking this field".into()));
        }
        if let Some(w) = widget
            && !nodes.iter().any(|n| n.widgets.contains(&w))
        {
            return Err(Error::NoField);
        }
        self.touch_form();
        let chain = self.field_chain(id);
        let together = kind == FieldKind::Checkbox || self.field_flags(&chain) & IN_UNISON != 0;
        let state = match widget {
            Some(w) => self.on_state(w).ok_or(Error::NoField)?,
            None => b"Off".to_vec(),
        };
        for node in nodes {
            self.store_value(&node, name(&state), None);
            for w in node.widgets {
                let own = self.on_state(w);
                let on = widget.is_some()
                    && (Some(w) == widget || together && own.as_ref() == Some(&state));
                if let Some(d) = self.dict_mut(w) {
                    dict_set(d, b"AS", name(if on { &state } else { b"Off" }));
                }
            }
        }
        Ok(())
    }

    /// Draws the fields that have none of the looks they should have (all
    /// of them when the form asks its viewer to), as before the first
    /// change; for a form that is shown or saved without being changed.
    pub fn draw_fields(&mut self) -> Filled {
        self.touch_form()
    }

    // ---- flattening --------------------------------------------------------------

    /// Turns every field into page content as it looks now, and leaves no
    /// form behind.
    pub fn flatten_form(&mut self) -> Result<usize, Error> {
        self.touch_form();
        let tree = self.form_tree();
        let mut widgets = HashSet::new();
        for index in 0..self.pages.len() {
            let page = self.pages[index];
            let mut kept = Vec::new();
            let mut any = false;
            for a in self.annotations(page) {
                if !self.dict(a).is_some_and(crate::carry::is_widget) {
                    kept.push(Object::Reference(a, 0));
                    continue;
                }
                any = true;
                self.paint_widget(index, a)?;
                widgets.insert(a);
            }
            if any && let Some(d) = self.dict_mut(page) {
                if kept.is_empty() {
                    dict_remove(d, b"Annots");
                } else {
                    dict_set(d, b"Annots", Object::Array(kept));
                }
            }
        }
        // Nothing may still lead to a value: the structure tree refers to
        // widgets, and actions to fields.
        let count = tree.len();
        for node in tree {
            let chain = self.field_chain(node.number);
            widgets.extend(chain);
            widgets.extend(node.widgets);
        }
        for n in widgets {
            self.set(n, Object::Null);
        }
        if let Some(catalog) = self.catalog_number()
            && let Some(d) = self.dict_mut(catalog)
        {
            dict_remove(d, b"AcroForm");
        }
        Ok(count)
    }

    /// Paints a widget's appearance onto its page (§12.5.5, algorithm 8.1).
    fn paint_widget(&mut self, index: usize, widget: u32) -> Result<(), Error> {
        let flags = self
            .dict(widget)
            .and_then(|d| d.get(b"F"))
            .and_then(Object::as_integer)
            .unwrap_or(0);
        let (Some(rect), Some(form)) = (self.rect_of(widget), self.shown_look(widget)) else {
            return Ok(());
        };
        if flags & 0b10_0010 != 0 || rect.is_empty() {
            return Ok(());
        }
        let Some(d) = self.dict(form).cloned() else {
            return Ok(());
        };
        let numbers = |doc: &mut Document, key: &[u8]| -> Option<Vec<f64>> {
            let Object::Array(v) = doc.resolve(d.get(key)?) else {
                return None;
            };
            v.iter().map(|o| doc.resolve(o).as_number()).collect()
        };
        let Some(bbox) = numbers(self, b"BBox").filter(|b| b.len() == 4) else {
            return Ok(());
        };
        let matrix: Matrix = match numbers(self, b"Matrix").as_deref() {
            Some([a, b, c, d, e, f]) => [*a, *b, *c, *d, *e, *f],
            _ => crate::geom::IDENTITY,
        };
        let placed = Rect::new(bbox[0], bbox[1], bbox[2], bbox[3]).transform(&matrix);
        if placed.is_empty() {
            return Ok(());
        }
        let sx = (rect.x1 - rect.x0) / (placed.x1 - placed.x0);
        let sy = (rect.y1 - rect.y0) / (placed.y1 - placed.y0);
        // An appearance that leans on the form's resources takes them along.
        if d.get(b"Resources").is_none()
            && let Some(form_dict) = self.acro_form(false)
            && let Some(dr) = self.entry(form_dict, b"DR")
            && let Some(s) = self.stream_mut(form)
        {
            dict_set(&mut s.dict, b"Resources", dr);
        }
        if let Some(s) = self.stream_mut(form) {
            // Some writers leave these out of appearances.
            dict_set(&mut s.dict, b"Type", name(b"XObject"));
            dict_set(&mut s.dict, b"Subtype", name(b"Form"));
        }
        let key = self.page_object(index, form)?;
        let mut ops = Vec::new();
        for v in [
            sx,
            0.0,
            0.0,
            sy,
            rect.x0 - placed.x0 * sx,
            rect.y0 - placed.y0 * sy,
        ] {
            write_real(&mut ops, v);
            ops.push(b' ');
        }
        ops.extend_from_slice(b"cm\n");
        write_name(&mut ops, &key);
        ops.extend_from_slice(b" Do");
        self.append_content(index, &ops)
    }

    /// The appearance stream a widget shows now.
    fn shown_look(&mut self, widget: u32) -> Option<u32> {
        let ap = self.widget_entry(widget, b"AP")?;
        let mut look = ap.get(b"N")?.clone();
        if let Object::Reference(n, _) = look
            && self.stream(n).is_some()
        {
            return Some(n);
        }
        let Object::Dictionary(states) = self.resolve(&look) else {
            return None;
        };
        let state = match self.dict(widget)?.get(b"AS") {
            Some(Object::Name(s)) => s.clone(),
            _ => b"Off".to_vec(),
        };
        look = states.get(&state)?.clone();
        match look {
            Object::Reference(n, _) if self.stream(n).is_some() => Some(n),
            _ => None,
        }
    }
}
