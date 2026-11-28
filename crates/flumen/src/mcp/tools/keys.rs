//! The keys that name a diagram's boxes, shapes, and lines across calls.
//!
//! A key an agent gives an item in `create_canvas` or `edit_canvas`
//! ("walk", "read") keeps naming it in every later call, so an agent never
//! needs a real id. A box or shape made without one gets a key from its
//! text ("sort_files_by") when it is made or read. A line is named by its
//! own key, or by its ends: `"walk -> read"`. Real ids keep working.
//!
//! The keys are kept beside the database, in `diagram-keys.json` in the
//! data folder, one map per note space from key to id, as the notes bar
//! keeps its tabs in `tabs.json`. They are only names: a key whose item is
//! gone names nothing and is dropped the next time the note's keys are
//! saved, and a lost file loses only the names, never the diagram.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use flumen_model::{
    BoxId, ConnectionId, Document, EndAt, Fill, InkColor, ShapeId, ShapeKind, SpaceId, Tint,
    label_shape,
};
use serde_json::{Map, Value};

use super::Host;
use crate::mcp::canvas_json::{color_name, labelled_shape, node_name, shape_name};

/// The file under the data folder that keeps every note space's keys.
pub(super) const FILE: &str = "diagram-keys.json";

/// How long a key Flumen makes from an item's text runs, at most.
const MADE_CHARS: usize = 24;
/// How many words of an item's text a key Flumen makes takes.
const MADE_WORDS: usize = 3;

/// A box, shape, or line of one note space.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) enum Item {
    Box(BoxId),
    Shape(ShapeId),
    Line(ConnectionId),
}

impl Item {
    pub fn id(self) -> String {
        match self {
            Item::Box(id) => id.to_string(),
            Item::Shape(id) => id.to_string(),
            Item::Line(id) => id.to_string(),
        }
    }

    /// The item `raw` is the id of, when `doc` holds it. A shape's label
    /// box is named by its shape.
    fn of_id(doc: &Document, raw: &str) -> Option<Item> {
        let raw = raw.trim();
        if let Some(id) = BoxId::parse_str(raw).filter(|id| doc.textbox(*id).is_some()) {
            return Some(match label_shape(doc, id) {
                Some(shape) => Item::Shape(shape),
                None => Item::Box(id),
            });
        }
        if let Some(id) = ShapeId::parse_str(raw).filter(|id| doc.shape(*id).is_some()) {
            return Some(Item::Shape(id));
        }
        ConnectionId::parse_str(raw)
            .filter(|id| doc.connection(*id).is_some())
            .map(Item::Line)
    }

    fn exists(self, doc: &Document) -> bool {
        match self {
            Item::Box(id) => doc.textbox(id).is_some() && label_shape(doc, id).is_none(),
            Item::Shape(id) => doc.shape(id).is_some(),
            Item::Line(id) => doc.connection(id).is_some(),
        }
    }

    /// What it is, for a message: "box", "shape", or "line".
    pub fn kind(self) -> &'static str {
        match self {
            Item::Box(_) => "box",
            Item::Shape(_) => "shape",
            Item::Line(_) => "line",
        }
    }
}

/// The item at one end of a line, with a label box counted as its shape.
fn end_item(doc: &Document, at: EndAt) -> Option<Item> {
    match at {
        EndAt::Box { textbox, .. } => Some(match labelled_shape(doc, textbox) {
            Some(shape) => Item::Shape(shape),
            None => Item::Box(textbox),
        }),
        EndAt::Shape { shape, .. } => Some(Item::Shape(shape)),
        EndAt::Free { .. } => None,
    }
}

/// Every note space's keys, as the file keeps them: note id to key to id.
pub(super) type Book = BTreeMap<String, BTreeMap<String, String>>;

/// The keys in `file`, or none when it is missing or can't be read.
pub(super) fn load(file: Option<&Path>) -> Book {
    file.and_then(|file| std::fs::read(file).ok())
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// Writes `book` to `file`, through a file beside it so a crash leaves the
/// old one whole. The keys are only names, so a write that fails loses
/// nothing but them.
pub(super) fn save(file: Option<&Path>, book: &Book) {
    let Some(file) = file else { return };
    let Ok(bytes) = serde_json::to_vec(book) else {
        return;
    };
    let next = file.with_extension("json.new");
    if std::fs::write(&next, bytes).is_ok() {
        let _ = std::fs::rename(&next, file);
    }
}

/// The keys kept for `note` that still name something in it.
pub(super) fn of_note<H: Host>(host: &mut H, note: SpaceId) -> Keys {
    let book = load(host.keys_file().as_deref());
    host.lib(|lib| {
        lib.document(note)
            .map(|doc| Keys::of(&book, note, doc))
            .unwrap_or_default()
    })
}

/// Keeps `keys` for `note`, without the ones whose items are gone, and
/// drops the keys of notes that are gone.
pub(super) fn keep<H: Host>(host: &mut H, note: SpaceId, keys: &mut Keys) {
    let file = host.keys_file();
    let mut book = load(file.as_deref());
    host.lib(|lib| {
        if let Some(doc) = lib.document(note) {
            keys.retain(doc);
        }
        keys.store(&mut book, note, |space| {
            SpaceId::parse_str(space).is_some_and(|id| lib.space(id).is_some())
        });
    });
    save(file.as_deref(), &book);
}

/// One note space's keys while a call works on it.
#[derive(Clone, Default, Debug)]
pub(super) struct Keys {
    by_key: HashMap<String, Item>,
    key_of: HashMap<Item, String>,
}

impl Keys {
    /// The keys `book` keeps for `note` that still name something in `doc`.
    pub fn of(book: &Book, note: SpaceId, doc: &Document) -> Keys {
        let mut keys = Keys::default();
        let Some(kept) = book.get(&note.to_string()) else {
            return keys;
        };
        for (key, id) in kept {
            if let Some(item) = Item::of_id(doc, id).filter(|item| item.exists(doc)) {
                keys.insert(key.clone(), item);
            }
        }
        keys
    }

    /// Puts these keys in `book` for `note`, and drops the notes `alive`
    /// says are gone.
    pub fn store(&self, book: &mut Book, note: SpaceId, alive: impl Fn(&str) -> bool) {
        book.retain(|space, _| alive(space));
        let kept: BTreeMap<String, String> = self
            .by_key
            .iter()
            .map(|(key, item)| (key.clone(), item.id()))
            .collect();
        match kept.is_empty() {
            true => book.remove(&note.to_string()),
            false => book.insert(note.to_string(), kept),
        };
    }

    /// Drops the keys whose items `doc` no longer holds.
    pub fn retain(&mut self, doc: &Document) {
        self.by_key.retain(|_, item| item.exists(doc));
        self.key_of.retain(|item, _| item.exists(doc));
    }

    /// Names `item` by `key`, in place of any key either had.
    pub fn insert(&mut self, key: String, item: Item) {
        if let Some(old) = self.key_of.remove(&item) {
            self.by_key.remove(&old);
        }
        if let Some(old) = self.by_key.remove(&key) {
            self.key_of.remove(&old);
        }
        self.key_of.insert(item, key.clone());
        self.by_key.insert(key, item);
    }

    pub fn item(&self, key: &str) -> Option<Item> {
        self.by_key.get(key.trim()).copied()
    }

    pub fn key(&self, item: Item) -> Option<&str> {
        self.key_of.get(&item).map(String::as_str)
    }

    /// The item `raw` names in `doc`: a key, a real id, or a line as
    /// `"a -> b"` by the keys or ids of its ends.
    pub fn find(&self, doc: &Document, raw: &str) -> Option<Item> {
        let raw = raw.trim();
        if let Some(item) = self.item(raw).filter(|item| item.exists(doc)) {
            return Some(item);
        }
        if let Some(item) = Item::of_id(doc, raw) {
            return Some(item);
        }
        let (from, to) = split_line(raw)?;
        let (from, to) = (self.find(doc, from)?, self.find(doc, to)?);
        let joins = |a: Item, b: Item| {
            doc.connections()
                .find(|line| {
                    end_item(doc, line.from().at) == Some(a)
                        && end_item(doc, line.to().at) == Some(b)
                })
                .map(|line| Item::Line(line.id()))
        };
        joins(from, to).or_else(|| joins(to, from))
    }

    /// What a reply calls `item`: its key, else its name.
    pub fn name(&self, doc: &Document, item: Item) -> String {
        if let Some(key) = self.key(item) {
            return key.to_owned();
        }
        match item {
            Item::Box(id) => node_name(doc, id),
            Item::Shape(id) => shape_name(doc, id),
            Item::Line(id) => self.line(doc, id),
        }
    }

    /// A box as a reply names it, a shape's label box by its shape.
    pub fn box_name(&self, doc: &Document, id: BoxId) -> String {
        match labelled_shape(doc, id) {
            Some(shape) => self.name(doc, Item::Shape(shape)),
            None => self.name(doc, Item::Box(id)),
        }
    }

    /// A line as `"a -> b"` by its ends' keys, with its label after a
    /// colon when it has one.
    pub fn line(&self, doc: &Document, id: ConnectionId) -> String {
        let Some(line) = doc.connection(id) else {
            return "a line".into();
        };
        let end = |at: EndAt| match (at, end_item(doc, at)) {
            (_, Some(item)) => self.name(doc, item),
            (EndAt::Free { at }, None) => format!("({}, {})", at[0].round(), at[1].round()),
            _ => "a point".into(),
        };
        let ends = format!("{} -> {}", end(line.from().at), end(line.to().at));
        match line.label().trim() {
            "" => ends,
            label => format!("{ends}: {}", label.replace('\n', " ")),
        }
    }

    /// Gives `item` a key made from its text, unless it has one, and says
    /// the key.
    pub fn make(&mut self, doc: &Document, item: Item) -> String {
        if let Some(key) = self.key(item) {
            return key.to_owned();
        }
        let base = match item {
            Item::Box(id) => slug(&box_text(doc, id), "box"),
            Item::Shape(id) => {
                let kind = doc.shape(id).map_or("shape", |shape| shape.kind().key());
                let text = match (doc.shape(id), flumen_model::shape_label(doc, id)) {
                    (Some(shape), _) if shape.kind().is_frame() => shape.title().to_owned(),
                    (_, Some(label)) => box_text(doc, label),
                    _ => String::new(),
                };
                slug(&text, kind)
            }
            Item::Line(_) => "line".to_owned(),
        };
        let mut key = base.clone();
        let mut n = 2;
        while self.by_key.contains_key(&key) {
            key = format!("{base}_{n}");
            n += 1;
        }
        self.insert(key.clone(), item);
        key
    }

    /// Gives every box and shape in `doc` without a key one. True when any
    /// was made.
    pub fn make_all(&mut self, doc: &Document) -> bool {
        let mut made = false;
        let mut boxes: Vec<_> = doc
            .boxes()
            .filter(|tb| labelled_shape(doc, tb.id()).is_none())
            .map(|tb| (tb.seq(), Item::Box(tb.id())))
            .collect();
        boxes.extend(
            doc.shapes()
                .map(|shape| (shape.seq(), Item::Shape(shape.id()))),
        );
        boxes.sort_by_key(|(seq, _)| *seq);
        for (_, item) in boxes {
            if self.key(item).is_none() {
                self.make(doc, item);
                made = true;
            }
        }
        made
    }
}

/// `raw` split at its arrow, as `"a -> b"` or `"a → b"` names a line.
fn split_line(raw: &str) -> Option<(&str, &str)> {
    let (from, to) = raw.split_once("->").or_else(|| raw.split_once('→'))?;
    let (from, to) = (from.trim(), to.trim());
    (!from.is_empty() && !to.is_empty()).then_some((from, to))
}

/// A key from `text`: its first words in lower case, joined by `_`.
pub(super) fn slug(text: &str, kind: &str) -> String {
    let lower: String = text
        .chars()
        .map(|c| match c.is_alphanumeric() {
            true => c.to_lowercase().next().unwrap_or(c),
            false => ' ',
        })
        .collect();
    let mut key = String::new();
    for word in lower.split_whitespace().take(MADE_WORDS) {
        if key.chars().count() + word.chars().count() >= MADE_CHARS {
            break;
        }
        if !key.is_empty() {
            key.push('_');
        }
        key.push_str(word);
    }
    match key.is_empty() || key.starts_with(|c: char| c.is_ascii_digit()) {
        true if key.is_empty() => kind.to_owned(),
        true => format!("{kind}_{key}"),
        false => key,
    }
}

/// What a read calls the note a note card shows, by its box: its path,
/// for a note the caller may see.
pub(super) type CardNotes = HashMap<BoxId, String>;

/// The box or shape `key: text`, as a read lists it, with its kind and
/// colours after it when they aren't the plain ones. A note card reads
/// `note card`, with its note's path when `cards` gives one.
pub(super) fn item_line(keys: &Keys, doc: &Document, item: Item, cards: &CardNotes) -> String {
    let mut about: Vec<String> = Vec::new();
    let text = match item {
        Item::Box(id) => {
            let tb = doc.textbox(id);
            if let Some(tint) = tb.and_then(|tb| tb.border()) {
                about.push(tint_name(tint));
            }
            if let Some(fill) = tb.and_then(|tb| tb.fill()) {
                about.push(format!("background {}", tint_name(fill.color)));
            }
            match cards.get(&id) {
                Some(path) => format!("note card {path}"),
                None => box_text(doc, id),
            }
        }
        Item::Shape(id) => {
            let Some(shape) = doc.shape(id) else {
                return String::new();
            };
            let kind = shape.kind();
            if kind != ShapeKind::Rectangle {
                about.push(kind.key().to_owned());
            }
            let look = shape.look();
            if !matches!(look.stroke, InkColor::Ink | InkColor::Tint(Tint::Text)) {
                about.push(color_name(look.stroke));
            }
            if look.fill != Fill::None {
                about.push(format!("fill {}", color_name(look.fill_color)));
            }
            match (kind, flumen_model::shape_label(doc, id)) {
                (ShapeKind::Frame, _) => shape.title().trim().to_owned(),
                (_, Some(label)) => box_text(doc, label),
                (_, None) => String::new(),
            }
        }
        Item::Line(id) => return keys.line(doc, id),
    };
    let key = keys.name(doc, item);
    let mut out = match text.is_empty() {
        true => key,
        false => format!("{key}: {text}"),
    };
    if !about.is_empty() {
        out.push_str(&format!(" ({})", about.join(", ")));
    }
    out
}

fn tint_name(tint: Tint) -> String {
    color_name(InkColor::Tint(tint))
}

/// A box's text as one line: its blocks joined, an image by its alt text,
/// a note card as `note card` and nothing of its note, and a link card by
/// its title and address.
fn box_text(doc: &Document, id: BoxId) -> String {
    let blocks = doc
        .box_blocks(id)
        .into_iter()
        .flatten()
        .filter_map(|ix| doc.get(ix));
    let mut parts: Vec<String> = Vec::new();
    for block in blocks {
        let text = match block.kind() {
            flumen_model::BlockKind::Image { .. } => format!("[image: {}]", block.alt().trim()),
            flumen_model::BlockKind::NoteCard { .. } => "note card".to_owned(),
            flumen_model::BlockKind::LinkCard => format!(
                "{} <{}>",
                block.text().trim(),
                block.url().unwrap_or_default()
            )
            .trim()
            .to_owned(),
            _ => block.text().trim().to_owned(),
        };
        if !text.is_empty() {
            parts.push(text.replace('\n', " / "));
        }
    }
    parts.join(" / ")
}

/// The fields of `edit_canvas`'s lists that name an item already in the
/// note, which `resolve` turns from keys into ids.
const ENDS: [&str; 4] = ["fromNode", "toNode", "fromShape", "toShape"];
const BESIDE: [&str; 4] = ["below", "rightOf", "above", "leftOf"];

/// The keys `edit_canvas`'s adds give, by list and place, for checking.
fn added_keys(args: &Value) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for list in ["add_nodes", "add_shapes", "add_edges", "insert"] {
        for (ix, item) in each(args, list).iter().enumerate() {
            if let Some(key) = item.get("id").and_then(Value::as_str) {
                out.push((format!("{list}[{ix}].id"), key.trim().to_owned()));
            }
        }
    }
    out
}

fn each<'a>(args: &'a Value, key: &str) -> &'a [Value] {
    args.get(key)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

/// Turns every key in `edit_canvas`'s `args` that names an item in the
/// note into that item's id, so the rest of the tool sees ids as before.
/// A key this call's adds give is left for the call to resolve. An update
/// of a box that names a shape moves to `update_shapes`, its text as the
/// label. Refuses a new key that already names an item, and a name that
/// names nothing.
pub(super) fn resolve(keys: &Keys, doc: &Document, args: &mut Value) -> Result<(), String> {
    let removed: HashSet<Item> = each(args, "remove")
        .iter()
        .filter_map(Value::as_str)
        .filter_map(|raw| keys.find(doc, raw))
        .collect();
    let mut new_keys: HashSet<String> = HashSet::new();
    let added = added_keys(args);
    // One key names one item: a box and a line given the same key in one
    // call would leave one of them named by something else.
    for (ix, (at, key)) in added.iter().enumerate() {
        if let Some((first, _)) = added[..ix].iter().find(|(_, other)| other == key) {
            return Err(format!(
                "{at}: {key:?} is also {first} in this call; give each new item its own key"
            ));
        }
    }
    for (at, key) in added {
        if let Some(item) = keys.item(&key).filter(|item| item.exists(doc))
            && !removed.contains(&item)
        {
            let list = match item {
                Item::Box(_) => "update_nodes",
                Item::Shape(_) => "update_shapes",
                Item::Line(_) => "update_edges",
            };
            return Err(format!(
                "{at}: {key:?} already names a {} in this note ({}); give the new one another key, or change that one with {list} and id {key:?}",
                item.kind(),
                keys.name_or_text(doc, item)
            ));
        }
        new_keys.insert(key);
    }
    let find = |at: &str, raw: &str| -> Result<Option<Item>, String> {
        let raw = raw.trim();
        if new_keys.contains(raw) {
            return Ok(None);
        }
        keys.find(doc, raw).map(Some).ok_or_else(|| {
            format!(
                "{at}: no box, shape, or line {raw:?} in this note or this call; give a key from this call, or one a read of the note lists"
            )
        })
    };
    let Some(obj) = args.as_object_mut() else {
        return Ok(());
    };
    // Updates by key, each moved to the list for what it names.
    let mut moved_to_shapes: Vec<Value> = Vec::new();
    for list in ["update_nodes", "update_shapes", "update_edges"] {
        let Some(items) = obj.get_mut(list).and_then(Value::as_array_mut) else {
            continue;
        };
        let mut kept = Vec::with_capacity(items.len());
        for (ix, mut item) in items.drain(..).enumerate() {
            let at = format!("{list}[{ix}]");
            if let Some(raw) = item.get("id").and_then(Value::as_str).map(str::to_owned)
                && let Some(found) = find(&format!("{at}.id"), &raw)?
            {
                item["id"] = Value::String(found.id());
                match (list, found) {
                    ("update_nodes", Item::Shape(_)) => {
                        if let Some(map) = item.as_object_mut()
                            && let Some(text) = map.remove("text")
                        {
                            map.insert("label".into(), text);
                        }
                        moved_to_shapes.push(item);
                        continue;
                    }
                    ("update_edges", Item::Box(_) | Item::Shape(_))
                    | ("update_nodes" | "update_shapes", Item::Line(_)) => {
                        let fix = match found {
                            Item::Line(_) => "update_edges",
                            _ => "update_nodes or update_shapes",
                        };
                        return Err(format!(
                            "{at}.id: {raw:?} is a {}; change it with {fix}",
                            found.kind()
                        ));
                    }
                    ("update_shapes", Item::Box(_)) => {
                        return Err(format!(
                            "{at}.id: {raw:?} is a box, not a shape; change it with update_nodes"
                        ));
                    }
                    _ => {}
                }
            }
            kept.push(item);
        }
        *items = kept;
    }
    if !moved_to_shapes.is_empty() {
        let shapes = obj
            .entry("update_shapes")
            .or_insert_with(|| Value::Array(vec![]));
        if let Some(list) = shapes.as_array_mut() {
            list.extend(moved_to_shapes);
        }
    }
    // The ends of lines, and the boxes placed beside another.
    for list in [
        "add_nodes",
        "add_shapes",
        "add_edges",
        "update_nodes",
        "update_shapes",
        "update_edges",
    ] {
        let Some(items) = obj.get_mut(list).and_then(Value::as_array_mut) else {
            continue;
        };
        for (ix, item) in items.iter_mut().enumerate() {
            let Some(map) = item.as_object_mut() else {
                continue;
            };
            for field in ENDS.iter().chain(&BESIDE) {
                let Some(raw) = map.get(*field).and_then(Value::as_str).map(str::to_owned) else {
                    continue;
                };
                if let Some(found) = find(&format!("{list}[{ix}].{field}"), &raw)? {
                    if matches!(found, Item::Line(_)) {
                        return Err(format!(
                            "{list}[{ix}].{field}: {raw:?} is a line; give a box or shape"
                        ));
                    }
                    map.insert((*field).into(), Value::String(found.id()));
                }
            }
        }
    }
    // `remove`, `relayout`, and `pinned` name items in the note, so a key
    // there is the item it names now, even when an add of this call takes
    // the key over.
    for list in ["remove", "relayout", "pinned"] {
        let Some(items) = obj.get_mut(list).and_then(Value::as_array_mut) else {
            continue;
        };
        for (ix, item) in items.iter_mut().enumerate() {
            let Some(raw) = item.as_str().map(str::to_owned) else {
                continue;
            };
            match keys.find(doc, &raw) {
                Some(found) => *item = Value::String(found.id()),
                None => {
                    find(&format!("{list}[{ix}]"), &raw)?;
                }
            }
        }
    }
    Ok(())
}

impl Keys {
    /// An item's key, else its name, for a message about it.
    fn name_or_text(&self, doc: &Document, item: Item) -> String {
        match item {
            Item::Box(id) => node_name(doc, id),
            Item::Shape(id) => shape_name(doc, id),
            Item::Line(id) => self.line(doc, id),
        }
    }
}

/// The keys the new items of a call get: each key the call gave, and one
/// made from its text for each box and shape it gave none. Gives the made
/// ones, key to name, for the reply.
pub(super) fn keep_new(
    keys: &mut Keys,
    doc: &Document,
    nodes: &[(Option<String>, BoxId)],
    shapes: &[(Option<String>, ShapeId)],
    lines: &[(Option<String>, ConnectionId)],
) -> Map<String, Value> {
    let given = nodes
        .iter()
        .map(|(key, id)| (key, Item::Box(*id)))
        .chain(shapes.iter().map(|(key, id)| (key, Item::Shape(*id))))
        .chain(lines.iter().map(|(key, id)| (key, Item::Line(*id))));
    let mut unnamed = Vec::new();
    for (key, item) in given {
        match key.as_deref().map(str::trim).filter(|key| !key.is_empty()) {
            Some(key) => keys.insert(key.to_owned(), item),
            None if !matches!(item, Item::Line(_)) => unnamed.push(item),
            None => {}
        }
    }
    let mut made = Map::new();
    for item in unnamed {
        let name = match item {
            Item::Box(id) => node_name(doc, id),
            Item::Shape(id) => shape_name(doc, id),
            Item::Line(_) => continue,
        };
        made.insert(keys.make(doc, item), Value::String(name));
    }
    made
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_made_from_the_first_words() {
        assert_eq!(slug("Sort files by name", "box"), "sort_files_by");
        assert_eq!(slug("Looks binary?", "shape"), "looks_binary");
        assert_eq!(slug("", "box"), "box");
        assert_eq!(slug("2 retries", "box"), "box_2_retries");
        assert_eq!(
            slug("Übersicht der Dateien", "box"),
            "übersicht_der_dateien"
        );
    }

    #[test]
    fn a_line_is_named_by_its_ends() {
        assert_eq!(split_line("walk -> read"), Some(("walk", "read")));
        assert_eq!(split_line("walk→read"), Some(("walk", "read")));
        assert_eq!(split_line("walk ->"), None);
        assert_eq!(split_line("walk"), None);
    }
}
