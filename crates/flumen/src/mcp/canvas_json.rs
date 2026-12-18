//! Extended `.canvas` JSON codec and compact ink summary for Local AI (MCP).
//!
//! - Extends JSON Canvas 1.0 with `shapes` and shape-attached / free-end arrows.
//! - Keeps raw pen-stroke point arrays completely out of text responses,
//!   returning a compact `ink_summary` instead (vision LLMs inspect sketches
//!   via `view`).

use std::collections::{BTreeMap, HashMap, HashSet};

use flumen_model::{
    Block, BlockKind, BoxFill, BoxId, BoxSide, CanvasEdgeEndSpec, CanvasEdgeSpec, CanvasEdgeUpdate,
    CanvasLayer, CanvasLookPatch, CanvasNodeSpec, CanvasNodeUpdate, CanvasOps, CanvasShapeSpec,
    CanvasShapeUpdate, CanvasSpec, ConnectionId, Dash, Document, End, EndAt, Fill, Gradient,
    GradientDir, Head, InkAnchor, InkColor, InkWidth, LabelAt, LineStyle, Look, NodeCard, PenKind,
    Removed, Rough, ShapeId, ShapeKind, ShapeLabel, TagColor, TextBox, Tint, WebUrl, box_markdown,
    parse_hex, shape_label,
};
use serde_json::{Value, json};

use crate::editor::Crossing;

/// Builds a compact ink summary without ever exposing raw stroke point arrays.
pub fn ink_summary(doc: &Document) -> Value {
    let mut pen_count = 0usize;
    let mut highlighter_count = 0usize;
    let mut by_color: BTreeMap<String, usize> = BTreeMap::new();
    let mut blocks_with_ink: BTreeMap<String, usize> = BTreeMap::new();
    let mut bounds: Option<[f32; 4]> = None;

    for stroke in doc.strokes() {
        match stroke.look().pen {
            PenKind::Pen => pen_count += 1,
            PenKind::Highlighter => highlighter_count += 1,
        }
        *by_color.entry(color_name(stroke.color())).or_insert(0) += 1;
        match stroke.anchor() {
            InkAnchor::Text { block, .. } | InkAnchor::Margin { block, .. } => {
                *blocks_with_ink.entry(block.to_string()).or_insert(0) += 1;
            }
            InkAnchor::Canvas { origin } => {
                let b = stroke.bounds();
                let rect = [
                    origin[0] + b[0],
                    origin[1] + b[1],
                    origin[0] + b[2],
                    origin[1] + b[3],
                ];
                bounds = Some(match bounds {
                    Some(acc) => [
                        acc[0].min(rect[0]),
                        acc[1].min(rect[1]),
                        acc[2].max(rect[2]),
                        acc[3].max(rect[3]),
                    ],
                    None => rect,
                });
            }
        }
    }

    let total = pen_count + highlighter_count;
    let bounds_val = bounds.map(|[min_x, min_y, max_x, max_y]| {
        json!({
            "min_x": min_x.round() as i64,
            "min_y": min_y.round() as i64,
            "max_x": max_x.round() as i64,
            "max_y": max_y.round() as i64,
        })
    });

    json!({
        "stroke_count": total,
        "pen_strokes": pen_count,
        "highlighter_strokes": highlighter_count,
        "shape_count": doc.shapes().len(),
        "edge_count": doc.connections().len(),
        "by_color": by_color,
        "blocks_with_ink": blocks_with_ink,
        "canvas_ink_bounds": bounds_val,
        "note": if total > 0 {
            "Pen strokes aren't listed; view shows them."
        } else {
            "No hand-drawn pen strokes."
        }
    })
}

/// Serializes a Canvas `Document` into extended `.canvas` JSON (`nodes`,
/// `shapes`, `edges`) with full block/node/shape/edge UUIDs, optional measured
/// outer heights, and zero raw pen-stroke point arrays.
/// A note space as `read` gives it. Styles at their defaults are left out
/// (see `SHAPE_DEFAULTS` and `EDGE_DEFAULTS`), and a text node lists its
/// blocks only with `include_blocks`. A shape gives its label's text, so
/// label nodes aren't listed among the nodes; an image node gives its
/// `image_hash` and `alt`, and `read`'s `images` describes each image
/// in full; and an
/// edge gives the `name` of what it runs between.
pub fn document_to_canvas_value(
    doc: &Document,
    heights: Option<&HashMap<BoxId, f32>>,
    include_blocks: bool,
) -> Value {
    let label_of: HashMap<BoxId, ShapeId> = doc
        .shapes()
        .filter_map(|shape| Some((shape_label(doc, shape.id())?, shape.id())))
        .collect();
    let mut boxes: Vec<&TextBox> = doc
        .boxes()
        .filter(|textbox| !label_of.contains_key(&textbox.id()))
        .collect();
    boxes.sort_by_key(|b| (b.seq(), b.id()));

    let nodes: Vec<Value> = boxes
        .into_iter()
        .map(|textbox| {
            let blocks: Vec<&Block> = doc
                .box_blocks(textbox.id())
                .into_iter()
                .flatten()
                .filter_map(|ix| doc.get(ix))
                .collect();
            let [x, y] = textbox.origin();
            let width = textbox.width();
            let is_image = blocks.iter().any(|b| b.kind().is_image());
            let card = blocks.iter().find(|b| b.kind().is_embed());
            let mut obj = serde_json::Map::new();
            obj.insert("id".into(), json!(textbox.id().to_string()));
            obj.insert("x".into(), json!(x.round() as i64));
            obj.insert("y".into(), json!(y.round() as i64));
            obj.insert("width".into(), json!(width.round() as i64));
            if let Some(h) = textbox.min_height() {
                obj.insert("min_height".into(), json!(h));
            }
            if let Some(fixed) = textbox.fixed_width() {
                obj.insert("fixed_width".into(), json!(fixed));
            }
            if let Some(h) = heights.and_then(|map| map.get(&textbox.id()).copied()) {
                obj.insert("height".into(), json!(h.ceil() as i64));
            }
            if let Some(tint) = textbox.border() {
                obj.insert("color".into(), json!(tint.key()));
            }
            if let Some(fill) = textbox.fill() {
                obj.insert("background".into(), json!(fill.color.key()));
                if let Some((to, dir)) = fill.gradient {
                    obj.insert(
                        "gradient".into(),
                        json!({ "to": to.key(), "direction": dir.key() }),
                    );
                }
            }
            if textbox.locked() {
                obj.insert("locked".into(), json!(true));
            }
            if let Some(card) = card {
                // A note card says only that it is one; `read` adds its
                // note's path for a note the caller sees.
                match card.url() {
                    Some(url) => {
                        obj.insert("url".into(), json!(url));
                        obj.insert("title".into(), json!(card.text()));
                    }
                    None => {
                        obj.insert("card".into(), json!("note card"));
                    }
                }
            } else if is_image {
                obj.insert("type".into(), json!("file"));
                if let Some(BlockKind::Image { image, .. }) =
                    blocks.iter().map(|b| b.kind()).find(|k| k.is_image())
                {
                    if !obj.contains_key("height") {
                        let h =
                            width * image.size.height.get() as f32 / image.size.width.get() as f32;
                        obj.insert("height".into(), json!(h.round() as i64));
                    }
                    obj.insert("image_hash".into(), json!(image.hash.to_hex()));
                }
                if let Some(block) = blocks.iter().find(|b| b.kind().is_image()) {
                    obj.insert("alt".into(), json!(block.alt()));
                }
            } else {
                obj.insert("type".into(), json!("text"));
                let md = box_markdown(doc, textbox.id());
                obj.insert("text".into(), json!(md));
                if include_blocks {
                    let block_list: Vec<Value> =
                        blocks.iter().map(|b| block_summary(doc, b)).collect();
                    obj.insert("blocks".into(), Value::Array(block_list));
                }
            }
            Value::Object(obj)
        })
        .collect();

    let mut shapes: Vec<_> = doc
        .shapes()
        .filter(|s| matches!(s.anchor(), InkAnchor::Canvas { .. }))
        .collect();
    shapes.sort_by_key(|s| (s.seq(), s.id()));
    let shape_vals: Vec<Value> = shapes
        .into_iter()
        .map(|shape| {
            let origin = match shape.anchor() {
                InkAnchor::Canvas { origin } => origin,
                _ => [0., 0.],
            };
            let look = shape.look();
            let mut out = serde_json::Map::new();
            out.insert("id".into(), json!(shape.id().to_string()));
            out.insert("kind".into(), json!(shape.kind().key()));
            out.insert(
                "x".into(),
                json!((origin[0] + shape.at()[0]).round() as i64),
            );
            out.insert(
                "y".into(),
                json!((origin[1] + shape.at()[1]).round() as i64),
            );
            out.insert("width".into(), json!(shape.size()[0].round() as i64));
            out.insert("height".into(), json!(shape.size()[1].round() as i64));
            let styles = [
                ("angle", json!(shape.angle())),
                ("strokeColor", json!(color_name(look.stroke))),
                ("fill", json!(look.fill.key())),
                ("fillColor", json!(color_name(look.fill_color))),
                ("strokeWidth", json!(look.width.key())),
                ("dash", json!(look.dash.key())),
                ("rough", json!(look.rough.key())),
                ("round", json!(look.round)),
                ("opacity", json!(look.opacity)),
            ];
            let defaults: &[(&str, &str)] = match shape.kind().is_frame() {
                true => &FRAME_DEFAULTS,
                false => &SHAPE_DEFAULTS,
            };
            insert_unless_default(&mut out, styles, defaults);
            if let Some(gradient) = look.gradient {
                out.insert(
                    "gradient".into(),
                    json!({ "to": color_name(gradient.to), "direction": gradient.dir.key() }),
                );
            }
            if shape.kind().is_frame() {
                out.insert("title".into(), json!(shape.title()));
            }
            if shape.locked() {
                out.insert("locked".into(), json!(true));
            }
            if let Some(label) = shape_label(doc, shape.id()) {
                out.insert("label".into(), json!(box_markdown(doc, label)));
                out.insert("label_node".into(), json!(label.to_string()));
            }
            Value::Object(out)
        })
        .collect();

    let mut conns: Vec<_> = doc.connections().collect();
    conns.sort_by_key(|c| (c.seq(), c.id()));
    let edge_vals: Vec<Value> = conns
        .into_iter()
        .filter_map(|conn| {
            let origin = match conn.anchor() {
                InkAnchor::Canvas { origin } => origin,
                _ => return None,
            };
            let mut obj = serde_json::Map::new();
            obj.insert("id".into(), json!(conn.id().to_string()));
            obj.insert("name".into(), json!(edge_name(doc, conn.id())));
            insert_end(&mut obj, "from", conn.from(), origin, Head::None);
            insert_end(&mut obj, "to", conn.to(), origin, Head::Arrow);
            if conn.tint() != Tint::Text {
                obj.insert("color".into(), json!(conn.tint().key()));
            }
            if !conn.label().is_empty() {
                obj.insert("label".into(), json!(conn.label()));
            }
            let look = conn.look();
            let styles = [
                ("lineStyle", json!(conn.line().key())),
                ("strokeWidth", json!(look.width.key())),
                ("dash", json!(look.dash.key())),
                ("rough", json!(look.rough.key())),
                ("opacity", json!(look.opacity)),
            ];
            insert_unless_default(&mut obj, styles, &EDGE_DEFAULTS);
            Some(Value::Object(obj))
        })
        .collect();

    json!({
        "nodes": nodes,
        "shapes": shape_vals,
        "edges": edge_vals,
    })
}

/// A shape's styles as a read leaves them out: what a new shape gets.
pub const SHAPE_DEFAULTS: [(&str, &str); 9] = [
    ("angle", "0.0"),
    ("strokeColor", "\"text\""),
    ("fill", "\"none\""),
    ("fillColor", "\"text\""),
    ("strokeWidth", "\"medium\""),
    ("dash", "\"solid\""),
    ("rough", "\"some\""),
    ("round", "false"),
    ("opacity", "100"),
];

/// A frame's styles as a read leaves them out: what a new frame gets.
pub const FRAME_DEFAULTS: [(&str, &str); 9] = [
    ("angle", "0.0"),
    ("strokeColor", "\"text\""),
    ("fill", "\"none\""),
    ("fillColor", "\"text\""),
    ("strokeWidth", "\"fine\""),
    ("dash", "\"solid\""),
    ("rough", "\"none\""),
    ("round", "true"),
    ("opacity", "100"),
];

/// An edge's styles as a read leaves them out: what a new edge gets.
pub const EDGE_DEFAULTS: [(&str, &str); 5] = [
    ("lineStyle", "\"curve\""),
    ("strokeWidth", "\"fine\""),
    ("dash", "\"solid\""),
    ("rough", "\"none\""),
    ("opacity", "100"),
];

/// Puts each style in `obj` unless it is its default, compared as JSON.
fn insert_unless_default<const N: usize>(
    obj: &mut serde_json::Map<String, Value>,
    styles: [(&str, Value); N],
    defaults: &[(&str, &str)],
) {
    for (key, value) in styles {
        let default = defaults
            .iter()
            .find(|(k, _)| *k == key)
            .and_then(|(_, raw)| serde_json::from_str::<Value>(raw).ok());
        let is_default = match (&default, &value) {
            (Some(Value::Number(a)), Value::Number(b)) => a.as_f64() == b.as_f64(),
            (Some(a), b) => a == b,
            (None, _) => false,
        };
        if !is_default {
            obj.insert(key.into(), value);
        }
    }
}

fn insert_end(
    obj: &mut serde_json::Map<String, Value>,
    prefix: &str,
    end: End,
    origin: [f32; 2],
    default_head: Head,
) {
    if end.head != default_head {
        obj.insert(format!("{prefix}End"), json!(end.head.key()));
    }
    match end.at {
        EndAt::Box { textbox, side } => {
            obj.insert(format!("{prefix}Node"), json!(textbox.to_string()));
            obj.insert(format!("{prefix}Side"), json!(side.key()));
        }
        EndAt::Shape { shape, side } => {
            obj.insert(format!("{prefix}Shape"), json!(shape.to_string()));
            obj.insert(format!("{prefix}Side"), json!(side.key()));
        }
        EndAt::Free { at } => {
            obj.insert(
                format!("{prefix}Point"),
                json!([
                    (origin[0] + at[0]).round() as i64,
                    (origin[1] + at[1]).round() as i64
                ]),
            );
        }
    }
}

/// A colour as a call names it: `text` for the default (stored as the
/// pen's ink or the text tint, which draw alike), a tag colour by its own
/// name (`teal`, not `tag-teal`), and anything else by its key.
pub fn color_name(color: InkColor) -> String {
    match color {
        InkColor::Ink | InkColor::Tint(Tint::Text) => "text".into(),
        InkColor::Tint(Tint::Tag(tag)) => tag.key().into(),
        other => other.key(),
    }
}

/// How long a `name` in a response runs, in characters.
pub const NAME_CHARS: usize = 40;

/// The first line of `text` that has something on it, cut to `NAME_CHARS`.
fn first_line(text: &str) -> Option<String> {
    let line = text.lines().map(str::trim).find(|line| !line.is_empty())?;
    let mut out: String = line.chars().take(NAME_CHARS).collect();
    if line.chars().count() > NAME_CHARS {
        out.push('…');
    }
    Some(out)
}

/// What a response calls a node: its first line of text, or an image's
/// alt text.
pub fn node_name(doc: &Document, id: BoxId) -> String {
    let blocks = doc
        .box_blocks(id)
        .into_iter()
        .flatten()
        .filter_map(|ix| doc.get(ix));
    for block in blocks {
        let text = match block.kind() {
            BlockKind::Image { .. } if block.alt().trim().is_empty() => "an image",
            BlockKind::Image { .. } => block.alt(),
            // Nothing of the note a card shows: a read names it apart, and
            // only to a caller that may see it.
            BlockKind::NoteCard { .. } => "a note card",
            BlockKind::LinkCard if !block.has_text() => block.url().unwrap_or("a link card"),
            _ => block.text(),
        };
        if let Some(line) = first_line(text) {
            return line;
        }
    }
    "an empty node".into()
}

/// What a response calls a shape: its label, or its kind when it has none.
pub fn shape_name(doc: &Document, id: ShapeId) -> String {
    match shape_label(doc, id) {
        Some(label) => node_name(doc, label),
        None => match doc.shape(id) {
            Some(shape) => match shape.kind() {
                ShapeKind::Frame if !shape.title().trim().is_empty() => {
                    first_line(shape.title()).unwrap_or_else(|| "a frame".into())
                }
                ShapeKind::Frame => "a frame with no title".into(),
                ShapeKind::Ellipse => "an ellipse with no label".into(),
                kind => format!("a {} with no label", kind.key()),
            },
            None => "a shape".into(),
        },
    }
}

/// What every response calls an edge: what it runs between, then its
/// label ("API → DB (reads)"), so two edges labelled "no" differ. Reads,
/// edit replies, removals, and the check lists all use this one name.
pub fn edge_name(doc: &Document, id: ConnectionId) -> String {
    let ends = ends_name(doc, id);
    match doc.connection(id).and_then(|line| first_line(line.label())) {
        Some(label) => format!("{ends} ({label})"),
        None => ends,
    }
}

/// What an edge runs between, as "from → to" by their names.
fn ends_name(doc: &Document, id: ConnectionId) -> String {
    let Some(line) = doc.connection(id) else {
        return "an edge".into();
    };
    let end = |at: EndAt| match at {
        EndAt::Box { textbox, .. } => node_name(doc, textbox),
        EndAt::Shape { shape, .. } => shape_name(doc, shape),
        EndAt::Free { .. } => "a point".into(),
    };
    format!("{} → {}", end(line.from().at), end(line.to().at))
}

/// The nodes and shapes with at least one line at them, the ones with a
/// line coming in and with one going out, and how many lines leave each
/// diamond, a decision's ways out.
#[derive(Default)]
pub struct Linked {
    nodes: HashSet<BoxId>,
    shapes: HashSet<ShapeId>,
    entered: HashSet<String>,
    left: HashSet<String>,
    exits: HashMap<ShapeId, usize>,
}

/// The id of what a line's end is on, or `None` for a free end.
fn end_item(at: EndAt) -> Option<String> {
    match at {
        EndAt::Box { textbox, .. } => Some(textbox.to_string()),
        EndAt::Shape { shape, .. } => Some(shape.to_string()),
        EndAt::Free { .. } => None,
    }
}

impl Linked {
    pub fn of(doc: &Document) -> Linked {
        let mut linked = Linked::default();
        for line in doc.connections() {
            if let EndAt::Shape { shape, .. } = line.from().at
                && doc
                    .shape(shape)
                    .is_some_and(|s| s.kind() == flumen_model::ShapeKind::Diamond)
            {
                *linked.exits.entry(shape).or_default() += 1;
            }
            linked.left.extend(end_item(line.from().at));
            linked.entered.extend(end_item(line.to().at));
            for end in [line.from().at, line.to().at] {
                match end {
                    EndAt::Box { textbox, .. } => {
                        linked.nodes.insert(textbox);
                    }
                    EndAt::Shape { shape, .. } => {
                        linked.shapes.insert(shape);
                    }
                    EndAt::Free { .. } => {}
                }
            }
        }
        linked
    }

    /// A warning for each node and shape that had a line before and,
    /// still on `doc`, has none now.
    pub fn lost_on(&self, doc: &Document) -> Vec<String> {
        let now = Linked::of(doc);
        let mut nodes: Vec<BoxId> = self
            .nodes
            .iter()
            .copied()
            .filter(|id| doc.textbox(*id).is_some() && !now.nodes.contains(id))
            .collect();
        nodes.sort();
        let mut shapes: Vec<ShapeId> = self
            .shapes
            .iter()
            .copied()
            .filter(|id| doc.shape(*id).is_some() && !now.shapes.contains(id))
            .collect();
        shapes.sort();
        let nodes = nodes
            .into_iter()
            .map(|id| ("node", id.to_string(), node_name(doc, id)));
        let shapes = shapes
            .into_iter()
            .map(|id| ("shape", id.to_string(), shape_name(doc, id)));
        let mut warnings: Vec<String> = nodes
            .chain(shapes)
            .map(|(kind, id, name)| {
                format!(
                    "{kind} {name:?} ({id}) has no lines now: this call removed its last one; add_edges connects it again, or remove it too if it should go"
                )
            })
            .collect();
        let mut decisions: Vec<ShapeId> = self
            .exits
            .iter()
            .filter(|(id, was)| **was >= 2 && now.exits.get(id) == Some(&1))
            .map(|(id, _)| *id)
            .collect();
        decisions.sort();
        warnings.extend(decisions.into_iter().map(|id| {
            format!(
                "decision {:?} ({id}) has one way out now: this call removed its other lines; add_edges gives it another branch, or make it a plain step",
                shape_name(doc, id)
            )
        }));
        // Still has lines going out, but nothing leads to it any more: the
        // steps after it are cut off from the start.
        let mut cut_off: Vec<(&str, String, String)> = Vec::new();
        for id in &self.entered {
            if now.entered.contains(id) || !now.left.contains(id) {
                continue;
            }
            if let Some(node) = BoxId::parse_str(id).filter(|n| doc.textbox(*n).is_some()) {
                cut_off.push(("node", id.clone(), node_name(doc, node)));
            } else if let Some(shape) = ShapeId::parse_str(id).filter(|s| doc.shape(*s).is_some()) {
                cut_off.push(("shape", id.clone(), shape_name(doc, shape)));
            }
        }
        cut_off.sort_by(|a, b| a.1.cmp(&b.1));
        warnings.extend(cut_off.into_iter().map(|(kind, id, name)| {
            format!(
                "{kind} {name:?} ({id}) has no line coming in now, so nothing leads to it or to what follows it: this call removed or moved the one that did; add_edges leads a line to it again, or remove it too if it should go"
            )
        }));
        warnings
    }
}

/// Every node's, shape's, and edge's name by its id, kept from before a
/// call removes some of them.
pub fn names_of(doc: &Document) -> HashMap<String, String> {
    let nodes = doc
        .boxes()
        .map(|node| (node.id().to_string(), node_name(doc, node.id())));
    let shapes = doc
        .shapes()
        .map(|shape| (shape.id().to_string(), shape_name(doc, shape.id())));
    let edges = doc
        .connections()
        .map(|line| (line.id().to_string(), edge_name(doc, line.id())));
    nodes.chain(shapes).chain(edges).collect()
}

/// A canvas update's `removed`: each kind it removed, with names from
/// before, the lines and labels that went along included. `None` when the
/// call removed nothing.
pub fn removed_json(removed: &Removed, names: &HashMap<String, String>) -> Option<Value> {
    fn named<T: ToString>(ids: &[T], names: &HashMap<String, String>) -> Value {
        ids.iter()
            .map(|id| {
                let id = id.to_string();
                let name = names.get(&id).cloned().unwrap_or_default();
                json!({ "id": id, "name": name })
            })
            .collect()
    }
    let mut out = serde_json::Map::new();
    for (key, list) in [
        ("nodes", named(&removed.nodes, names)),
        ("shapes", named(&removed.shapes, names)),
        ("edges", named(&removed.edges, names)),
        ("label_nodes", named(&removed.label_nodes, names)),
    ] {
        if list.as_array().is_some_and(|items| !items.is_empty()) {
            out.insert(key.into(), list);
        }
    }
    (!out.is_empty()).then_some(Value::Object(out))
}

/// The shape a node labels, if it is a shape's label.
pub fn labelled_shape(doc: &Document, id: BoxId) -> Option<ShapeId> {
    let group = doc.textbox(id)?.group()?;
    doc.shapes()
        .filter(|shape| shape.group() == Some(group))
        .map(|shape| shape.id())
        .find(|shape| shape_label(doc, *shape) == Some(id))
}

/// A node in a create or update response: its key (when the call gave
/// one), id, and name, where it is and how big, its image's hash and alt,
/// and the shape it labels.
pub fn node_summary(
    doc: &Document,
    key: Option<&str>,
    id: BoxId,
    heights: Option<&HashMap<BoxId, f32>>,
) -> Value {
    let mut obj = serde_json::Map::new();
    if let Some(key) = key {
        obj.insert("key".into(), json!(key));
    }
    obj.insert("id".into(), json!(id.to_string()));
    obj.insert("name".into(), json!(node_name(doc, id)));
    if let Some(tb) = doc.textbox(id) {
        let [x, y] = tb.origin();
        obj.insert("x".into(), json!(x.round() as i64));
        obj.insert("y".into(), json!(y.round() as i64));
        obj.insert("width".into(), json!(tb.width().round() as i64));
    }
    if let Some(h) = heights.and_then(|map| map.get(&id).copied()) {
        obj.insert("height".into(), json!(h.ceil() as i64));
    }
    let image = doc.box_blocks(id).and_then(|mut run| {
        run.find_map(|ix| match doc.get(ix)?.kind() {
            BlockKind::Image { image, .. } => Some(image.hash.to_hex()),
            _ => None,
        })
    });
    if let Some(hash) = image {
        obj.insert("image_hash".into(), json!(hash));
        if let Some(alt) = image_alt(doc, id) {
            obj.insert("alt".into(), json!(alt));
        }
    }
    if let Some(shape) = labelled_shape(doc, id) {
        obj.insert("label_of".into(), json!(shape.to_string()));
    }
    let card = doc
        .box_blocks(id)
        .and_then(|run| doc.get(run.start))
        .filter(|block| block.kind().is_embed());
    match card.map(|card| (card.url(), card.text())) {
        Some((Some(url), title)) => {
            obj.insert("url".into(), json!(url));
            obj.insert("title".into(), json!(title));
        }
        Some((None, _)) => {
            obj.insert("card".into(), json!("note card"));
        }
        None => {}
    }
    Value::Object(obj)
}

/// Each note card's note in `doc` that the caller may see, by the card's
/// box: its path, which a read gives as the node's `note`.
pub fn card_notes(
    doc: &Document,
    path: &dyn Fn(flumen_model::SpaceId) -> Option<String>,
) -> HashMap<BoxId, String> {
    doc.iter()
        .filter_map(|(block, _)| {
            let target = block.kind().card_target()?;
            Some((block.textbox()?, path(target)?))
        })
        .collect()
}

/// Puts each node's `note` path from `notes` into a read's `canvas`.
pub fn name_card_notes(canvas: &mut Value, notes: &HashMap<BoxId, String>) {
    let Some(nodes) = canvas.get_mut("nodes").and_then(Value::as_array_mut) else {
        return;
    };
    for node in nodes {
        let id = node
            .get("id")
            .and_then(Value::as_str)
            .and_then(BoxId::parse_str);
        if let Some(path) = id.and_then(|id| notes.get(&id)) {
            node["note"] = json!(path);
        }
    }
}

/// A shape in a create or update response: its key, id, and name, kind,
/// place and size, and its label node's id and height when it has a label.
pub fn shape_summary(
    doc: &Document,
    key: Option<&str>,
    id: ShapeId,
    heights: Option<&HashMap<BoxId, f32>>,
) -> Value {
    let mut obj = serde_json::Map::new();
    if let Some(key) = key {
        obj.insert("key".into(), json!(key));
    }
    obj.insert("id".into(), json!(id.to_string()));
    obj.insert("name".into(), json!(shape_name(doc, id)));
    if let Some(shape) = doc.shape(id) {
        let origin = match shape.anchor() {
            InkAnchor::Canvas { origin } => origin,
            _ => [0., 0.],
        };
        obj.insert("kind".into(), json!(shape.kind().key()));
        obj.insert(
            "x".into(),
            json!((origin[0] + shape.at()[0]).round() as i64),
        );
        obj.insert(
            "y".into(),
            json!((origin[1] + shape.at()[1]).round() as i64),
        );
        obj.insert("width".into(), json!(shape.size()[0].round() as i64));
        obj.insert("height".into(), json!(shape.size()[1].round() as i64));
    }
    if let Some(label) = shape_label(doc, id) {
        obj.insert("label_node".into(), json!(label.to_string()));
        if let Some(height) = heights.and_then(|map| map.get(&label)) {
            obj.insert("label_height".into(), json!(height.ceil() as i64));
        }
    }
    Value::Object(obj)
}

/// One edge as every edit reply gives it: its key (when the call gave
/// one), id, and name. A read gives its ends, label, and styles too.
pub fn edge_summary(doc: &Document, key: Option<&str>, id: ConnectionId) -> Value {
    let mut obj = serde_json::Map::new();
    if let Some(key) = key {
        obj.insert("key".into(), json!(key));
    }
    obj.insert("id".into(), json!(id.to_string()));
    obj.insert("name".into(), json!(edge_name(doc, id)));
    Value::Object(obj)
}

/// The lists every Space response carries with `detail: "full"`, each
/// empty when there is nothing to fix: `overlaps`, `hidden`, `crossings`,
/// and `warnings`, and `tight` when a shape's label is longer than the
/// shape grows to fit.
pub fn layout_lists(
    doc: &Document,
    heights: &HashMap<BoxId, f32>,
    crossings: &[Crossing],
    warnings: Vec<String>,
) -> serde_json::Map<String, Value> {
    let mut out = serde_json::Map::new();
    let (tight, rest): (Vec<Crossing>, Vec<Crossing>) = crossings
        .iter()
        .partition(|crossing| matches!(crossing, Crossing::LabelOverflow { .. }));
    let crossings = rest.as_slice();
    out.insert(
        "overlaps".into(),
        Value::Array(detect_node_overlaps(doc, heights)),
    );
    out.insert(
        "hidden".into(),
        Value::Array(detect_hidden_nodes(doc, heights)),
    );
    out.insert(
        "crossings".into(),
        Value::Array(crossings_json(doc, crossings)),
    );
    if !crossings.is_empty() {
        let minor = crossings.iter().filter(|c| is_minor(c)).count();
        let major = crossings.len() - minor;
        out.insert(
            "crossings_summary".into(),
            json!({ "major": major, "minor": minor }),
        );
        if major >= TIP_MAJOR || crossings.len() >= TIP_ALL {
            out.insert("layout_tip".into(), json!(LAYOUT_TIP));
        }
    }
    if !tight.is_empty() {
        let tight: Vec<Value> = tight
            .iter()
            .map(|crossing| crossing_json(doc, crossing))
            .collect();
        out.insert("tight".into(), Value::Array(tight));
    }
    out.insert("warnings".into(), json!(warnings));
    out
}

/// How long a block's `preview` runs, in characters.
pub const PREVIEW_CHARS: usize = 80;

/// One block in a Page's or a canvas node's `blocks`: its id, kind, and the
/// start of its text. The full text is in the note's `markdown` (or the
/// node's `text`), so it isn't sent twice.
pub fn block_summary(doc: &Document, block: &Block) -> Value {
    let ink_count = doc.strokes_in(block.id()).count();
    let mut obj = serde_json::Map::new();
    obj.insert("id".into(), json!(block.id().to_string()));
    obj.insert("kind".into(), json!(kind_key(block.kind())));
    match block.kind() {
        BlockKind::Check { done } => {
            obj.insert("done".into(), json!(done));
        }
        BlockKind::Code(lang) => {
            obj.insert("lang".into(), json!(lang.key()));
        }
        BlockKind::Card if flumen_model::has_clozes(block.text()) => {
            obj.insert("card".into(), json!("cloze"));
            obj.insert(
                "clozes".into(),
                json!(flumen_model::cloze_indices(block.text())),
            );
        }
        BlockKind::Card => {
            obj.insert("card".into(), json!("qa"));
        }
        BlockKind::Callout(callout) => {
            obj.insert("callout".into(), json!(callout.type_name()));
            if callout.folded {
                obj.insert("folded".into(), json!(true));
            }
        }
        BlockKind::Table(table) => {
            obj.insert("cols".into(), json!(table.cols()));
            obj.insert("header".into(), json!(table.header));
        }
        BlockKind::Image { image, .. } => {
            obj.insert("image_hash".into(), json!(image.hash.to_hex()));
            // Always there, so a cleared alt reads as "" and not as missing.
            obj.insert("alt".into(), json!(block.alt()));
        }
        _ => {}
    }
    let shown = block_preview(block);
    if !shown.is_empty() {
        obj.insert("preview".into(), json!(shown));
    }
    if ink_count > 0 {
        obj.insert("ink_count".into(), json!(ink_count));
    }
    Value::Object(obj)
}

/// The start of a block's text, or an image's alt text, as `preview`.
pub fn block_preview(block: &Block) -> String {
    match block.kind().is_image() {
        true => preview(block.alt()),
        false => preview(block.text()),
    }
}

/// An image node's alt text; `None` on a text node.
pub fn image_alt(doc: &Document, id: BoxId) -> Option<String> {
    doc.box_blocks(id)?
        .filter_map(|ix| doc.get(ix))
        .find(|block| block.kind().is_image())
        .map(|block| block.alt().to_owned())
}

/// A block kind as `kind` names it in requests and responses.
pub fn kind_key(kind: BlockKind) -> &'static str {
    match kind {
        BlockKind::Paragraph => "paragraph",
        BlockKind::Heading(flumen_model::HeadingLevel::One) => "heading1",
        BlockKind::Heading(flumen_model::HeadingLevel::Two) => "heading2",
        BlockKind::Heading(flumen_model::HeadingLevel::Three) => "heading3",
        BlockKind::Bulleted => "bulleted",
        BlockKind::Numbered => "numbered",
        BlockKind::Check { .. } => "check",
        BlockKind::Code(_) => "code",
        BlockKind::Card => "card",
        BlockKind::Quote => "quote",
        BlockKind::Divider => "divider",
        BlockKind::Callout(_) => "callout",
        BlockKind::Table(_) => "table",
        BlockKind::Image { .. } => "image",
        BlockKind::NoteCard { .. } => "note_card",
        BlockKind::LinkCard => "link_card",
    }
}

/// `text` on one line, cut on a character boundary to `PREVIEW_CHARS`.
pub fn preview(text: &str) -> String {
    let flat = text.replace('\n', " / ");
    let mut out: String = flat.chars().take(PREVIEW_CHARS).collect();
    if flat.chars().count() > PREVIEW_CHARS {
        out.push('…');
    }
    out
}

/// Parses an extended `.canvas` JSON object into a `CanvasSpec`.
pub fn parse_canvas_spec(value: &Value) -> Result<CanvasSpec, String> {
    let obj = value
        .as_object()
        .ok_or_else(|| "canvas must be a JSON object".to_owned())?;
    // One key names one item, across the boxes, shapes, and lines.
    let mut keys: Vec<(String, &str)> = Vec::new();
    for list in ["nodes", "shapes", "edges"] {
        let items = obj.get(list).and_then(Value::as_array);
        for (ix, item) in items.into_iter().flatten().enumerate() {
            let key = item.get("id").and_then(Value::as_str).map(str::trim);
            let Some(key) = key.filter(|key| !key.is_empty()) else {
                continue;
            };
            let at = format!("{list}[{ix}].id");
            if let Some((first, _)) = keys.iter().find(|(_, other)| *other == key) {
                return Err(format!(
                    "{at}: {key:?} is also {first}; give each item its own key"
                ));
            }
            keys.push((at, key));
        }
    }
    let mut nodes = Vec::new();
    if let Some(arr) = obj.get("nodes").and_then(Value::as_array) {
        for item in arr {
            nodes.push(parse_node_spec(item)?);
        }
    }
    let mut shapes = Vec::new();
    if let Some(arr) = obj.get("shapes").and_then(Value::as_array) {
        for item in arr {
            shapes.push(parse_shape_spec(item)?);
        }
    }
    let mut edges = Vec::new();
    if let Some(arr) = obj.get("edges").and_then(Value::as_array) {
        for item in arr {
            edges.push(parse_edge_spec(item)?);
        }
    }
    Ok(CanvasSpec {
        nodes,
        shapes,
        edges,
    })
}

/// Parses `edit_canvas`'s lists into `CanvasOps`.
pub fn parse_canvas_ops(value: &Value) -> Result<CanvasOps, String> {
    let obj = value
        .as_object()
        .ok_or_else(|| "edit_canvas takes an object".to_owned())?;
    let mut ops = CanvasOps::default();

    if let Some(arr) = obj.get("add_nodes").and_then(Value::as_array) {
        for item in arr {
            ops.add_nodes.push(parse_node_spec(item)?);
        }
    }
    if let Some(arr) = obj.get("update_nodes").and_then(Value::as_array) {
        for item in arr {
            let o = item
                .as_object()
                .ok_or_else(|| "update_nodes item must be an object".to_owned())?;
            let id_str = o
                .get("id")
                .and_then(Value::as_str)
                .ok_or_else(|| "update_nodes item missing id".to_owned())?;
            let id = BoxId::parse_str(id_str).ok_or_else(|| bad_id("node", id_str))?;
            let border = match o.get("color") {
                None => None,
                Some(Value::Null) => Some(None),
                Some(Value::String(s)) if s.trim().is_empty() || s.eq_ignore_ascii_case("none") => {
                    Some(None)
                }
                Some(Value::String(s)) => Some(Some(
                    parse_tint(s).ok_or_else(|| format!("unknown node border color {s:?}"))?,
                )),
                Some(_) => return Err("node color/border must be a string or null".into()),
            };
            let markdown = o.get("text").and_then(Value::as_str).map(str::to_owned);
            ops.update_nodes.push(CanvasNodeUpdate {
                fill: parse_box_fill_update(o)?,
                id,
                x: opt_f32(o, "x"),
                y: opt_f32(o, "y"),
                width: opt_f32(o, "width"),
                height: match o.get("height") {
                    None => None,
                    Some(Value::Null) => Some(None),
                    Some(value) => Some(Some(value.as_f64().ok_or_else(|| {
                        "a node's height must be a number, or null to fit its text".to_owned()
                    })? as f32)),
                },
                border,
                markdown,
                layer: parse_layer(o)?,
                alt: match o.get("alt") {
                    None => None,
                    Some(Value::Null) => Some(String::new()),
                    Some(Value::String(alt)) => Some(alt.clone()),
                    Some(_) => return Err("a node's alt must be a string or null".into()),
                },
                card: parse_card_change(o)?,
                card_color: match o.get("cardColor") {
                    None => None,
                    Some(Value::Null) => Some(None),
                    Some(Value::String(raw)) => Some(Some(
                        flumen_model::TagColor::from_key(&raw.trim().to_ascii_lowercase())
                            .ok_or_else(|| {
                                format!(
                                    "unknown cardColor {raw:?}; a card takes red, orange, yellow, green, teal, blue, purple, or pink"
                                )
                            })?,
                    )),
                    Some(_) => return Err("a node's cardColor must be a string or null".into()),
                },
            });
        }
    }
    if let Some(arr) = obj.get("remove_nodes").and_then(Value::as_array) {
        for item in arr {
            let s = item
                .as_str()
                .ok_or_else(|| "remove_nodes items must be strings".to_owned())?;
            let id = BoxId::parse_str(s).ok_or_else(|| bad_id("node", s))?;
            ops.remove_nodes.push(id);
        }
    }

    if let Some(arr) = obj.get("add_shapes").and_then(Value::as_array) {
        for item in arr {
            ops.add_shapes.push(parse_shape_spec(item)?);
        }
    }
    if let Some(arr) = obj.get("update_shapes").and_then(Value::as_array) {
        for item in arr {
            let o = item
                .as_object()
                .ok_or_else(|| "update_shapes item must be an object".to_owned())?;
            let id_str = o
                .get("id")
                .and_then(Value::as_str)
                .ok_or_else(|| "update_shapes item missing id".to_owned())?;
            let id = ShapeId::parse_str(id_str).ok_or_else(|| bad_id("shape", id_str))?;
            let has_look = [
                "strokeColor",
                "fill",
                "fillColor",
                "strokeWidth",
                "dash",
                "rough",
                "round",
                "opacity",
                "gradient",
            ]
            .iter()
            .any(|k| o.contains_key(*k));
            let look = match has_look {
                true => Some(parse_look_patch(o)?),
                false => None,
            };
            ops.update_shapes.push(CanvasShapeUpdate {
                title: o.get("title").and_then(Value::as_str).map(str::to_owned),
                id,
                x: opt_f32(o, "x"),
                y: opt_f32(o, "y"),
                width: opt_f32(o, "width"),
                height: opt_f32(o, "height"),
                angle: opt_f32(o, "angle"),
                look,
                layer: parse_layer(o)?,
                label: parse_shape_label(o, true)?,
            });
        }
    }
    if let Some(arr) = obj.get("remove_shapes").and_then(Value::as_array) {
        for item in arr {
            let s = item
                .as_str()
                .ok_or_else(|| "remove_shapes items must be strings".to_owned())?;
            let id = ShapeId::parse_str(s).ok_or_else(|| bad_id("shape", s))?;
            ops.remove_shapes.push(id);
        }
    }

    if let Some(arr) = obj.get("add_edges").and_then(Value::as_array) {
        for item in arr {
            ops.add_edges.push(parse_edge_spec(item)?);
        }
    }
    if let Some(arr) = obj.get("update_edges").and_then(Value::as_array) {
        for item in arr {
            let o = item
                .as_object()
                .ok_or_else(|| "update_edges item must be an object".to_owned())?;
            let id_str = o
                .get("id")
                .and_then(Value::as_str)
                .ok_or_else(|| "update_edges item missing id".to_owned())?;
            let id = ConnectionId::parse_str(id_str).ok_or_else(|| bad_id("edge", id_str))?;
            // An edge's colour is `color` alone; `strokeColor` is a shape's.
            let has_look = ["strokeWidth", "dash", "rough", "opacity"]
                .iter()
                .any(|k| o.contains_key(*k));
            let side = |key: &str| -> Result<Option<BoxSide>, String> {
                o.get(key)
                    .and_then(Value::as_str)
                    .map(|raw| {
                        BoxSide::from_key(raw).ok_or_else(|| {
                            format!("unknown {key} {raw:?} (use top, right, bottom, or left)")
                        })
                    })
                    .transpose()
            };
            ops.update_edges.push(CanvasEdgeUpdate {
                id,
                // null clears the label, as "" does.
                label: match o.get("label") {
                    Some(Value::Null) => Some(String::new()),
                    other => other.and_then(Value::as_str).map(str::to_owned),
                },
                tint: o
                    .get("color")
                    .and_then(Value::as_str)
                    .map(|raw| {
                        parse_tint(raw)
                            .map(Tint::palette)
                            .ok_or_else(|| format!("unknown edge color {raw:?}"))
                    })
                    .transpose()?,
                from_head: o
                    .get("fromEnd")
                    .and_then(Value::as_str)
                    .and_then(Head::from_key),
                to_head: o
                    .get("toEnd")
                    .and_then(Value::as_str)
                    .and_then(Head::from_key),
                line: o
                    .get("lineStyle")
                    .and_then(Value::as_str)
                    .map(|raw| {
                        LineStyle::from_key(raw).ok_or_else(|| {
                            format!("unknown lineStyle {raw:?} (use curve, straight, or elbow)")
                        })
                    })
                    .transpose()?,
                from: moved_end(o, "from")?,
                to: moved_end(o, "to")?,
                from_side: side("fromSide")?,
                to_side: side("toSide")?,
                look: match has_look {
                    true => Some(CanvasLookPatch {
                        gradient: None,
                        stroke: None,
                        ..parse_look_patch(o)?
                    }),
                    false => None,
                },
                layer: parse_layer(o)?,
            });
        }
    }
    if let Some(arr) = obj.get("remove_edges").and_then(Value::as_array) {
        for item in arr {
            let s = item
                .as_str()
                .ok_or_else(|| "remove_edges items must be strings".to_owned())?;
            let id = ConnectionId::parse_str(s).ok_or_else(|| bad_id("edge", s))?;
            ops.remove_edges.push(id);
        }
    }

    Ok(ops)
}

fn parse_node_spec(value: &Value) -> Result<CanvasNodeSpec, String> {
    let o = value
        .as_object()
        .ok_or_else(|| "node must be an object".to_owned())?;
    let key = o.get("id").and_then(Value::as_str).map(str::to_owned);
    let x = opt_f32(o, "x").unwrap_or(0.0);
    let y = opt_f32(o, "y").unwrap_or(0.0);
    let width = opt_f32(o, "width").unwrap_or(TextBox::NEW_WIDTH);
    let border = o.get("color").and_then(Value::as_str).and_then(parse_tint);
    let markdown = o
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    Ok(CanvasNodeSpec {
        fill: parse_box_fill(o)?,
        key,
        x,
        y,
        width,
        height: opt_f32(o, "height"),
        border,
        markdown,
        layer: parse_layer(o)?,
        image: match o.get("image") {
            None | Some(Value::Null) => None,
            Some(value) => Some(stored_image(value)?),
        },
        alt: o
            .get("alt")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        card: parse_node_card(o)?,
    })
}

/// What an update changes of a card: a `note`, or a link card's `url`,
/// `title`, or both, each left out keeping what the card has.
fn parse_card_change(o: &serde_json::Map<String, Value>) -> Result<Option<NodeCard>, String> {
    let url = o.get("url").filter(|v| !v.is_null());
    let title = o.get("title").filter(|v| !v.is_null());
    if o.get("note").is_some_and(|v| !v.is_null()) || (url.is_none() && title.is_none()) {
        return parse_node_card(o);
    }
    let url = match url {
        None => None,
        Some(Value::String(url)) => Some(
            WebUrl::from_typed(url)
                .ok_or_else(|| format!("{url:?} isn't a web address a link card can open"))?,
        ),
        Some(_) => return Err("a node's url must be a string".into()),
    };
    let title = match title {
        None => None,
        Some(Value::String(title)) => Some(title.clone()),
        Some(_) => return Err("a node's title must be a string".into()),
    };
    Ok(Some(NodeCard::LinkChange { url, title }))
}

/// A node's `note`, a path an agent's scope looks up, or its `url` and
/// `title`: what it shows as a note card or a link card. `None` for a box
/// of text or an image.
fn parse_node_card(o: &serde_json::Map<String, Value>) -> Result<Option<NodeCard>, String> {
    let text = |key: &str| match o.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(format!("a node's {key} must be a string")),
    };
    let (note, url, title) = (text("note")?, text("url")?, text("title")?);
    if o.get("image").is_some_and(|v| !v.is_null()) && (note.is_some() || url.is_some()) {
        return Err("a node shows an image, a note, or a url, one of them".into());
    }
    match (note, url) {
        (Some(_), Some(_)) => Err("a node shows a note or a url, not both".into()),
        (Some(note), None) if note.trim().is_empty() => {
            Err("a node's note must name a note by its path".into())
        }
        (Some(note), None) => Ok(Some(NodeCard::Named(note))),
        (None, Some(url)) => {
            let url = WebUrl::from_typed(&url)
                .ok_or_else(|| format!("{url:?} isn't a web address a link card can open"))?;
            Ok(Some(NodeCard::Link {
                url,
                title: title.unwrap_or_default(),
            }))
        }
        (None, None) if title.is_some() => Err("a node's title goes with a url".into()),
        (None, None) => Ok(None),
    }
}

/// A node's `"image"` once the tools have stored it:
/// `{"hash", "pixel_width", "pixel_height"}`. A path or a bare hash is
/// resolved to this before the canvas is parsed.
fn stored_image(value: &Value) -> Result<flumen_model::Image, String> {
    let bad = || {
        "a node's image must be a path to a PNG, JPEG, GIF, WebP, or BMP file, or {\"hash\": ...} of an image already in Flumen".to_owned()
    };
    let hash = value
        .get("hash")
        .and_then(Value::as_str)
        .and_then(|hex| flumen_model::ImageHash::parse(&hex.to_ascii_lowercase()))
        .ok_or_else(bad)?;
    let side = |key: &str| {
        value
            .get(key)
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok())
            .and_then(std::num::NonZeroU32::new)
            .ok_or_else(bad)
    };
    Ok(flumen_model::Image {
        hash,
        size: flumen_model::PixelSize {
            width: side("pixel_width")?,
            height: side("pixel_height")?,
        },
    })
}

/// Why an id given to an update or a removal isn't one: a UUID is needed,
/// and a symbolic key names only what the same call adds.
fn bad_id(kind: &str, raw: &str) -> String {
    format!(
        "invalid {kind} id {raw:?}: give the {kind}'s id from the reply that made it, or from a read; a key only names what the same call adds"
    )
}

/// An optional `"layer"`: `"front"` or `"back"`.
fn parse_layer(o: &serde_json::Map<String, Value>) -> Result<Option<CanvasLayer>, String> {
    match o.get("layer").and_then(Value::as_str) {
        None => Ok(None),
        Some(raw) => match raw.trim().to_ascii_lowercase().as_str() {
            "front" | "top" => Ok(Some(CanvasLayer::Front)),
            "back" | "bottom" => Ok(Some(CanvasLayer::Back)),
            _ => Err(format!("unknown layer {raw:?} (use front or back)")),
        },
    }
}

/// The end an edge update moves `prefix` (`from` or `to`) onto, if it
/// names one.
fn moved_end(
    o: &serde_json::Map<String, Value>,
    prefix: &str,
) -> Result<Option<CanvasEdgeEndSpec>, String> {
    let names = ["Point", "Shape", "Node"]
        .iter()
        .any(|what| o.contains_key(&format!("{prefix}{what}")));
    names.then(|| parse_edge_end(o, prefix)).transpose()
}

/// Detects pairwise axis-aligned bounding-box collisions among canvas text/image
/// nodes using their measured outer heights. Returns an empty Vec when layout
/// has no node-on-node overlaps.
pub fn detect_node_overlaps(doc: &Document, heights: &HashMap<BoxId, f32>) -> Vec<Value> {
    let mut rects: Vec<(BoxId, [f32; 4])> = doc
        .boxes()
        .filter_map(|b| Some((b.id(), node_frame(doc, b, heights)?)))
        .collect();
    rects.sort_by_key(|(id, _)| *id);

    let mut overlaps = Vec::new();
    for i in 0..rects.len() {
        for j in (i + 1)..rects.len() {
            let (id_a, a) = rects[i];
            let (id_b, b) = rects[j];
            let ox = a[2].min(b[2]) - a[0].max(b[0]);
            let oy = a[3].min(b[3]) - a[1].max(b[1]);
            if ox > 1.0 && oy > 1.0 {
                overlaps.push(json!({
                    "a": id_a.to_string(),
                    "a_name": node_name(doc, id_a),
                    "b": id_b.to_string(),
                    "b_name": node_name(doc, id_b),
                    "overlap_x": ox.ceil() as i64,
                    "overlap_y": oy.ceil() as i64,
                }));
            }
        }
    }
    overlaps
}

/// Where node `b`'s painted frame sits, as `[left, top, right, bottom]`:
/// its text's origin and width with the frame's padding around them, and
/// its measured outer height, which already holds that padding.
fn node_frame(doc: &Document, b: &TextBox, heights: &HashMap<BoxId, f32>) -> Option<[f32; 4]> {
    let h = heights.get(&b.id()).copied()?;
    let [x, y] = b.origin();
    let [px, py] = doc.box_pad(b.id());
    Some([x - px, y - py, x + b.width() + px, y - py + h])
}

/// The nodes a filled shape paints over: a shape later in the one paint
/// order whose box meets the node's, so its fill covers the node's text.
/// Each comes back as a warning naming both, with the way out.
pub fn detect_hidden_nodes(doc: &Document, heights: &HashMap<BoxId, f32>) -> Vec<Value> {
    let mut hidden = Vec::new();
    for shape in doc.shapes() {
        // A frame paints under everything, so it hides nothing.
        if shape.look().fill == Fill::None || shape.kind().is_frame() {
            continue;
        }
        let InkAnchor::Canvas { origin } = shape.anchor() else {
            continue;
        };
        let ([x, y], [w, h]) = (shape.at(), shape.size());
        let (x, y) = (origin[0] + x, origin[1] + y);
        for node in doc.boxes().filter(|node| node.seq() < shape.seq()) {
            let Some([nl, nt, nr, nb]) = node_frame(doc, node, heights) else {
                continue;
            };
            let ox = (x + w).min(nr) - x.max(nl);
            let oy = (y + h).min(nb) - y.max(nt);
            if ox > 1.0 && oy > 1.0 {
                hidden.push(json!({
                    "node": node.id().to_string(),
                    "node_name": node_name(doc, node.id()),
                    "shape": shape.id().to_string(),
                    "shape_name": shape_name(doc, shape.id()),
                    "hint": "this filled shape paints over the node's text; give the shape \"layer\": \"back\" or \"fill\": \"none\"",
                }));
            }
        }
    }
    hidden
}

fn parse_shape_spec(value: &Value) -> Result<CanvasShapeSpec, String> {
    let o = value
        .as_object()
        .ok_or_else(|| "shape must be an object".to_owned())?;
    let key = o.get("id").and_then(Value::as_str).map(str::to_owned);
    let kind_str = o.get("kind").and_then(Value::as_str).unwrap_or("rectangle");
    let kind = parse_shape_kind(kind_str).ok_or_else(|| {
        format!("unknown shape kind {kind_str:?} (use rectangle, diamond, ellipse, or frame)")
    })?;
    let x = opt_f32(o, "x").unwrap_or(0.0);
    let y = opt_f32(o, "y").unwrap_or(0.0);
    let width = opt_f32(o, "width").unwrap_or(160.0);
    let height = opt_f32(o, "height").unwrap_or(100.0);
    let angle = opt_f32(o, "angle").unwrap_or(0.0);
    let base = match kind.is_frame() {
        true => Look::frame(),
        false => Look::default(),
    };
    let look = parse_look(o, base)?;
    Ok(CanvasShapeSpec {
        title: o
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        key,
        kind,
        x,
        y,
        width,
        height,
        angle,
        look,
        layer: parse_layer(o)?,
        label: parse_shape_label(o, false)?,
    })
}

/// A shape's `"label"` (or `"text"`) and `"labelPosition"`. On an update,
/// `null` or an empty label removes it.
fn parse_shape_label(
    o: &serde_json::Map<String, Value>,
    update: bool,
) -> Result<Option<ShapeLabel>, String> {
    let at = match o.get("labelPosition").and_then(Value::as_str) {
        None => LabelAt::Middle,
        Some(raw) => match raw.trim().to_ascii_lowercase().as_str() {
            "middle" | "center" | "centre" => LabelAt::Middle,
            "top" => LabelAt::Top,
            _ => return Err(format!("unknown labelPosition {raw:?} (use middle or top)")),
        },
    };
    let Some(value) = o.get("label").or_else(|| o.get("text")) else {
        return Ok(None);
    };
    let markdown = match value {
        Value::String(text) => text.clone(),
        Value::Null if update => String::new(),
        _ => return Err("a shape's label must be a string".into()),
    };
    if markdown.trim().is_empty() && !update {
        return Ok(None);
    }
    Ok(Some(ShapeLabel { markdown, at }))
}

/// Each place a line or its label runs into a node, a shape, or another
/// line, with what to do about it, naming each item as well as giving its
/// id. The ones that hide or cut through something come first; near misses
/// and two lines crossing, which often can't be helped, say `minor`.
pub fn crossings_json(doc: &Document, crossings: &[Crossing]) -> Vec<Value> {
    let mut items: Vec<(bool, Value)> = crossings
        .iter()
        .map(|crossing| {
            let minor = is_minor(crossing);
            let mut item = crossing_json(doc, crossing);
            if minor {
                item["minor"] = json!(true);
            }
            (minor, item)
        })
        .collect();
    items.sort_by_key(|(minor, _)| *minor);
    items.into_iter().map(|(_, item)| item).collect()
}

/// A near miss, or two lines crossing: worth a look, but often fine to
/// leave.
fn is_minor(crossing: &Crossing) -> bool {
    matches!(
        crossing,
        Crossing::Through { near: true, .. }
            | Crossing::AlongShape { .. }
            | Crossing::LineOverLabel { near: true, .. }
            | Crossing::LinesCross { .. }
    )
}

/// From this many crossings that aren't minor, or this many in all, a
/// reply adds `layout_tip`: moving items one by one rarely clears them.
const TIP_MAJOR: usize = 5;
const TIP_ALL: usize = 10;

const LAYOUT_TIP: &str = "this many crossings usually means the layout fights the flow, so moving items one at a time rarely clears them: lay it all out again with edit_canvas, relayout naming every box and shape, in another direction; else take out a line that isn't needed, or split the diagram in two; fix the items that aren't minor first, since minor ones can often stay";

fn crossing_json(doc: &Document, crossing: &Crossing) -> Value {
    match *crossing {
        Crossing::Through {
            line,
            node,
            near: false,
        } => json!({
            "edge": line.to_string(),
            "edge_name": edge_name(doc, line),
            "node": node.to_string(),
            "node_name": node_name(doc, node),
            "problem": "the edge runs through this node",
            "hint": format!("route it around: move one of the nodes, attach it by other sides (fromSide/toSide), or {}", restyle(doc, line)),
        }),
        Crossing::Through {
            line,
            node,
            near: true,
        } => json!({
            "edge": line.to_string(),
            "edge_name": edge_name(doc, line),
            "node": node.to_string(),
            "node_name": node_name(doc, node),
            "near": true,
            "problem": format!("the edge passes within {} units of this node, so it looks like it clips its corner or side", crate::editor::NEAR),
            "hint": "give it more room: move the node or the edge's ends, or attach it by other sides (fromSide/toSide)",
        }),
        Crossing::LabelOverflow { shape, label } => json!({
            "shape": shape.to_string(),
            "shape_name": shape_name(doc, shape),
            "node": label.to_string(),
            "problem": "the shape's label is longer than a shape grows to fit, so it runs out past its outline or wraps onto another row",
            "hint": "shorten the label",
        }),
        Crossing::AlongShape { line, shape } => json!({
            "edge": line.to_string(),
            "edge_name": edge_name(doc, line),
            "shape": shape.to_string(),
            "shape_name": shape_name(doc, shape),
            "near": true,
            "problem": format!("the edge runs along this shape's outline, within {} units of it for {} or more, so it reads as part of the outline", crate::editor::NEAR, crate::editor::ALONG),
            "hint": "give it room: move the shape or the edge's nodes, or attach the edge by other sides (fromSide/toSide)",
        }),
        Crossing::ThroughShape { line, shape } => json!({
            "edge": line.to_string(),
            "edge_name": edge_name(doc, line),
            "shape": shape.to_string(),
            "shape_name": shape_name(doc, shape),
            "problem": "the edge runs through this shape",
            "hint": format!("move the shape or the edge's nodes, attach it by other sides (fromSide/toSide), or {}", elbow_advice(doc, &[line])),
        }),
        Crossing::LineOverLabel {
            line,
            other,
            near: false,
        } => json!({
            "edge": line.to_string(),
            "edge_name": edge_name(doc, line),
            "other_edge": other.to_string(),
            "other_edge_name": edge_name(doc, other),
            "problem": "the edge runs under the other edge's label, which hides it",
            "hint": format!("move the label: change the other edge's ends or its nodes so its middle is clear, or {}", elbow_advice(doc, &[line, other])),
        }),
        Crossing::LineOverLabel {
            line,
            other,
            near: true,
        } => json!({
            "edge": line.to_string(),
            "edge_name": edge_name(doc, line),
            "other_edge": other.to_string(),
            "other_edge_name": edge_name(doc, other),
            "near": true,
            "problem": format!("the edge passes within {} units of the other edge's label, so it looks like it touches it", crate::editor::NEAR),
            "hint": "give the label room: move the other edge's ends or its nodes so its middle moves off this edge, or attach this edge by another side (fromSide/toSide)",
        }),
        Crossing::LinesOverlap { a, b } => json!({
            "edge": a.to_string(),
            "edge_name": edge_name(doc, a),
            "other_edge": b.to_string(),
            "other_edge_name": edge_name(doc, b),
            "problem": format!("these two edges run on top of each other for {} units or more, so they read as one", crate::editor::ALONG),
            "hint": format!("attach one by another side (fromSide/toSide), give one another lineStyle ({}), or move its node so the two part", styles_now(doc, &[a, b])),
        }),
        Crossing::LinesCross { a, b, at } => json!({
            "edge": a.to_string(),
            "edge_name": edge_name(doc, a),
            "other_edge": b.to_string(),
            "other_edge_name": edge_name(doc, b),
            "at": at,
            "problem": "these two edges cross each other",
            "hint": "move a node so the two don't cross (often swapping two nodes' places does it), or attach one by another side (fromSide/toSide); leave it if the crossing can't be avoided",
        }),
        Crossing::LabelOnNode { line, node } => json!({
            "edge": line.to_string(),
            "edge_name": edge_name(doc, line),
            "node": node.to_string(),
            "node_name": node_name(doc, node),
            "problem": "the edge's label sits on this node",
            "hint": "a label sits halfway along its edge: lengthen the edge or move the node so the middle is clear, or shorten the label",
        }),
        Crossing::LabelOnShape { line, shape } => json!({
            "edge": line.to_string(),
            "edge_name": edge_name(doc, line),
            "shape": shape.to_string(),
            "shape_name": shape_name(doc, shape),
            "problem": "the edge's label sits on this shape's outline, which runs through its words",
            "hint": "a label sits halfway along its edge: move the shapes apart or lengthen the edge so the middle is clear, or shorten the label",
        }),
        Crossing::LabelsMeet { a, b } => json!({
            "edge": a.to_string(),
            "edge_name": edge_name(doc, a),
            "other_edge": b.to_string(),
            "other_edge_name": edge_name(doc, b),
            "problem": "these two edges' labels sit on each other",
            "hint": "move one edge's ends or its nodes so the middles of the two edges are apart",
        }),
    }
}

const STYLES: [LineStyle; 3] = [LineStyle::Curve, LineStyle::Straight, LineStyle::Elbow];

/// The lineStyle `line` has now.
fn style_of(doc: &Document, line: ConnectionId) -> Option<LineStyle> {
    doc.connection(line).map(|connection| connection.line())
}

/// Advice to give `line` another lineStyle, naming the ones it hasn't.
fn restyle(doc: &Document, line: ConnectionId) -> String {
    match style_of(doc, line) {
        Some(now) => {
            let others: Vec<&str> = STYLES
                .into_iter()
                .filter(|style| *style != now)
                .map(LineStyle::key)
                .collect();
            format!(
                "set its lineStyle to {} (it is {} now)",
                others.join(" or "),
                now.key()
            )
        }
        None => "change its lineStyle".into(),
    }
}

/// Advice to set lineStyle elbow on `lines`, or, when they all are elbow
/// already, another style.
fn elbow_advice(doc: &Document, lines: &[ConnectionId]) -> String {
    let not_elbow: Vec<ConnectionId> = lines
        .iter()
        .copied()
        .filter(|line| style_of(doc, *line).is_some_and(|style| style != LineStyle::Elbow))
        .collect();
    match (lines.len(), not_elbow.as_slice()) {
        (1, []) => restyle(doc, lines[0]),
        (_, []) => "set lineStyle: curve or straight on either (both are elbow now)".into(),
        (1, _) => "set lineStyle: elbow".into(),
        (_, [one]) => {
            let other = lines.iter().find(|line| *line != one).copied();
            format!(
                "set lineStyle: elbow on {:?} too ({:?} is elbow already)",
                edge_name(doc, *one),
                other.map(|line| edge_name(doc, line)).unwrap_or_default()
            )
        }
        _ => "set lineStyle: elbow on either".into(),
    }
}

/// The lineStyles `lines` have now, as "both are curve now" or "now curve
/// and elbow".
fn styles_now(doc: &Document, lines: &[ConnectionId]) -> String {
    let styles: Vec<&str> = lines
        .iter()
        .filter_map(|line| style_of(doc, *line))
        .map(LineStyle::key)
        .collect();
    match styles.as_slice() {
        [a, b] if a == b => format!("both are {a} now"),
        _ => format!("now {}", styles.join(" and ")),
    }
}

fn parse_shape_kind(raw: &str) -> Option<ShapeKind> {
    let key = raw.trim().to_ascii_lowercase();
    ShapeKind::from_key(&key).or(match key.as_str() {
        "rect" | "box" => Some(ShapeKind::Rectangle),
        "circle" | "oval" => Some(ShapeKind::Ellipse),
        "group" => Some(ShapeKind::Frame),
        _ => None,
    })
}

fn parse_fill(raw: &str) -> Option<Fill> {
    let key = raw.trim().to_ascii_lowercase();
    Fill::from_key(&key).or(match key.as_str() {
        "crosshatch" | "cross-hatch" | "cross_hatch" => Some(Fill::Cross),
        "hachure" | "hatched" => Some(Fill::Hatch),
        _ => None,
    })
}

fn parse_edge_spec(value: &Value) -> Result<CanvasEdgeSpec, String> {
    let o = value
        .as_object()
        .ok_or_else(|| "edge must be an object".to_owned())?;
    let from = parse_edge_end(o, "from")?;
    let to = parse_edge_end(o, "to")?;
    let from_head = o
        .get("fromEnd")
        .and_then(Value::as_str)
        .and_then(Head::from_key)
        .unwrap_or(Head::None);
    let to_head = o
        .get("toEnd")
        .and_then(Value::as_str)
        .and_then(Head::from_key)
        .unwrap_or(Head::Arrow);
    let label = o
        .get("label")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let line = o
        .get("lineStyle")
        .and_then(Value::as_str)
        .and_then(LineStyle::from_key)
        .unwrap_or(LineStyle::Curve);
    let base_color = o
        .get("color")
        .and_then(Value::as_str)
        .and_then(parse_tint)
        .map(|tint| InkColor::Tint(tint.palette()))
        .unwrap_or(InkColor::Tint(Tint::Text));
    let look = parse_look(o, Look::plain_line(base_color))?;
    Ok(CanvasEdgeSpec {
        key: o.get("id").and_then(Value::as_str).map(str::to_owned),
        layer: parse_layer(o)?,
        from,
        from_head,
        to,
        to_head,
        label,
        line,
        look,
    })
}

fn parse_edge_end(
    o: &serde_json::Map<String, Value>,
    prefix: &str,
) -> Result<CanvasEdgeEndSpec, String> {
    if let Some(arr) = o.get(&format!("{prefix}Point")).and_then(Value::as_array)
        && arr.len() == 2
        && let (Some(x), Some(y)) = (arr[0].as_f64(), arr[1].as_f64())
    {
        return Ok(CanvasEdgeEndSpec::Free {
            at: [x as f32, y as f32],
        });
    }
    let side = o
        .get(&format!("{prefix}Side"))
        .and_then(Value::as_str)
        .and_then(BoxSide::from_key)
        .unwrap_or(if prefix == "from" {
            BoxSide::Right
        } else {
            BoxSide::Left
        });
    if let Some(shape_id) = o.get(&format!("{prefix}Shape")).and_then(Value::as_str) {
        return Ok(CanvasEdgeEndSpec::Target {
            id: shape_id.to_owned(),
            side,
            prefer_shape: true,
        });
    }
    if let Some(node_id) = o.get(&format!("{prefix}Node")).and_then(Value::as_str) {
        return Ok(CanvasEdgeEndSpec::Target {
            id: node_id.to_owned(),
            side,
            prefer_shape: false,
        });
    }
    Err(format!(
        "edge missing {prefix}Node, {prefix}Shape, or {prefix}Point"
    ))
}

fn parse_look(o: &serde_json::Map<String, Value>, base: Look) -> Result<Look, String> {
    Ok(parse_look_patch(o)?.apply(base))
}

/// A `"gradient"`: `{"to": <colour>, "direction": <down, right, down-right,
/// up-right>}`, with `to` and `direction` each left out for its default.
fn gradient_parts(value: &Value) -> Result<(Option<&str>, GradientDir), String> {
    let obj = value
        .as_object()
        .ok_or_else(|| "gradient is {\"to\": \"blue\", \"direction\": \"down\"}".to_owned())?;
    let dir = match obj.get("direction").and_then(Value::as_str) {
        None => GradientDir::Down,
        Some(raw) => GradientDir::from_key(&raw.trim().to_ascii_lowercase()).ok_or_else(|| {
            format!("unknown gradient direction {raw:?} (use down, right, down-right, or up-right)")
        })?,
    };
    Ok((obj.get("to").and_then(Value::as_str), dir))
}

/// A shape's `"gradient"`, which shows with `fill: "solid"`; `null` takes
/// it off.
fn parse_gradient(
    o: &serde_json::Map<String, Value>,
    from: Option<InkColor>,
) -> Result<Option<Option<Gradient>>, String> {
    match o.get("gradient") {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(value) => {
            let (to, dir) = gradient_parts(value)?;
            let to = match to {
                Some(raw) => parse_ink_color(raw)
                    .ok_or_else(|| format!("unknown gradient colour {raw:?}"))?,
                None => flumen_model::second_color(from.unwrap_or(InkColor::Ink)),
            };
            Ok(Some(Some(Gradient { to, dir })))
        }
    }
}

/// A new node's `"background"` and `"gradient"`.
fn parse_box_fill(o: &serde_json::Map<String, Value>) -> Result<Option<BoxFill>, String> {
    Ok(parse_box_fill_update(o)?.flatten())
}

/// A node's `"background"` (a palette colour; `null` or `"none"` takes it
/// off) and `"gradient"` (into a second palette colour).
fn parse_box_fill_update(
    o: &serde_json::Map<String, Value>,
) -> Result<Option<Option<BoxFill>>, String> {
    let color = match o.get("background") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(Value::String(s)) if s.trim().is_empty() || s.eq_ignore_ascii_case("none") => {
            Some(None)
        }
        Some(Value::String(s)) => {
            Some(Some(parse_tint(s).map(Tint::palette).ok_or_else(|| {
                format!("unknown background colour {s:?}; a box takes a palette colour, like blue")
            })?))
        }
        Some(_) => return Err("a node's background must be a colour name or null".into()),
    };
    let gradient = match o.get("gradient") {
        None | Some(Value::Null) => None,
        Some(value) => {
            let (to, dir) = gradient_parts(value)?;
            let to = to
                .map(|raw| {
                    parse_tint(raw).map(Tint::palette).ok_or_else(|| {
                        format!("unknown gradient colour {raw:?}; a box takes a palette colour")
                    })
                })
                .transpose()?;
            Some((to, dir))
        }
    };
    match (color, gradient) {
        (None, None) => Ok(None),
        (Some(None), _) => Ok(Some(None)),
        (Some(Some(color)), gradient) => Ok(Some(Some(BoxFill {
            color,
            gradient: gradient.map(|(to, dir)| {
                (
                    to.unwrap_or(match color {
                        Tint::Tag(TagColor::Blue) => Tint::Tag(TagColor::Purple),
                        _ => Tint::Tag(TagColor::Blue),
                    }),
                    dir,
                )
            }),
        }))),
        (None, Some(_)) => {
            Err("a node's gradient needs its background too: the colour it starts from".into())
        }
    }
}

fn parse_look_patch(o: &serde_json::Map<String, Value>) -> Result<CanvasLookPatch, String> {
    let fill_color = o
        .get("fillColor")
        .and_then(Value::as_str)
        .and_then(parse_ink_color);
    Ok(CanvasLookPatch {
        gradient: parse_gradient(o, fill_color)?,
        stroke: o
            .get("strokeColor")
            .and_then(Value::as_str)
            .and_then(parse_ink_color),
        fill: o.get("fill").and_then(Value::as_str).and_then(parse_fill),
        fill_color,
        width: o
            .get("strokeWidth")
            .and_then(Value::as_str)
            .and_then(InkWidth::from_key),
        dash: o
            .get("dash")
            .and_then(Value::as_str)
            .and_then(Dash::from_key),
        rough: o
            .get("rough")
            .and_then(Value::as_str)
            .and_then(Rough::from_key),
        round: o.get("round").and_then(Value::as_bool),
        opacity: o
            .get("opacity")
            .and_then(Value::as_u64)
            .map(|op| op.min(100) as u8),
    })
}

fn parse_ink_color(raw: &str) -> Option<InkColor> {
    if let Some(c) = InkColor::from_key(raw) {
        return Some(c);
    }
    if let Some(t) = parse_tint(raw) {
        return Some(InkColor::Tint(t));
    }
    parse_hex(raw).map(InkColor::Custom)
}

/// Accepts JSON Canvas 1.0 preset numbers (`"1"`..`"6"`), Flumen tint names
/// (`"red"`, `"blue"`, etc.), the two hex colours a `.canvas` export writes
/// for Blue and Pink, or any other `#rrggbb` or `#rgb` as that exact colour.
/// A box's border keeps it; what takes only palette colours reads it as the
/// one nearest (`Tint::palette`).
pub fn parse_tint(raw: &str) -> Option<Tint> {
    let key = raw.trim().to_ascii_lowercase();
    // A palette name; a hex colour is read below, after the presets.
    if let Some(t) = Tint::from_key(&key).filter(|t| !matches!(t, Tint::Hex(_))) {
        return Some(t);
    }
    match key.as_str() {
        "ink" => Some(Tint::Text),
        "1" => Some(Tint::Tag(TagColor::Red)),
        "2" => Some(Tint::Tag(TagColor::Orange)),
        "3" => Some(Tint::Tag(TagColor::Yellow)),
        "4" => Some(Tint::Tag(TagColor::Green)),
        "5" => Some(Tint::Tag(TagColor::Teal)),
        "6" => Some(Tint::Tag(TagColor::Purple)),
        "#2b4f9b" => Some(Tint::Tag(TagColor::Blue)),
        "#963a68" => Some(Tint::Tag(TagColor::Pink)),
        _ if key.starts_with('#') => parse_hex(&short_hex(&key)).map(Tint::Hex),
        _ => None,
    }
}

/// `#rgb` written out as `#rrggbb`; anything else as it is.
fn short_hex(key: &str) -> String {
    match key.strip_prefix('#') {
        Some(digits) if digits.len() == 3 && digits.is_ascii() => {
            digits.chars().flat_map(|c| [c, c]).collect()
        }
        _ => key.to_owned(),
    }
}

fn opt_f32(o: &serde_json::Map<String, Value>, key: &str) -> Option<f32> {
    o.get(key).and_then(Value::as_f64).map(|v| v as f32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hex_colour_is_kept_exactly_and_reads_as_the_palette_colour_nearest_it() {
        let tint = |raw: &str| parse_tint(raw).map(Tint::palette);
        assert_eq!(parse_tint("#ff8800"), Some(Tint::Hex([0xff, 0x88, 0x00])));
        assert_eq!(parse_tint("#0cA"), Some(Tint::Hex([0x00, 0xcc, 0xaa])));
        assert_eq!(tint("#ff8800"), Some(Tint::Tag(TagColor::Orange)));
        assert_eq!(tint("#e03131"), Some(Tint::Tag(TagColor::Red)));
        assert_eq!(tint("#2f9e44"), Some(Tint::Tag(TagColor::Green)));
        assert_eq!(tint("#1971c2"), Some(Tint::Tag(TagColor::Blue)));
        assert_eq!(tint("#7048e8"), Some(Tint::Tag(TagColor::Purple)));
        assert_eq!(tint("#0cA"), Some(Tint::Tag(TagColor::Teal)));
        assert_eq!(tint("#f0c"), Some(Tint::Tag(TagColor::Pink)));
        assert_eq!(tint("#fab005"), Some(Tint::Tag(TagColor::Yellow)));
        // A grey has no hue: the text's colour.
        assert_eq!(tint("#808080"), Some(Tint::Text));
        assert_eq!(tint("#000000"), Some(Tint::Text));
        // The presets and names still read as they did.
        assert_eq!(parse_tint("5"), Some(Tint::Tag(TagColor::Teal)));
        assert_eq!(parse_tint("#2b4f9b"), Some(Tint::Tag(TagColor::Blue)));
        assert_eq!(parse_tint("not a colour"), None);
        assert_eq!(parse_tint("#12345"), None);
        // A colour without its `#` is no tint, so ink keeps it exactly.
        assert_eq!(parse_tint("123456"), None);
        assert_eq!(
            parse_ink_color("123456"),
            Some(InkColor::Custom([0x12, 0x34, 0x56]))
        );
        assert_eq!(
            parse_ink_color("#123456"),
            Some(InkColor::Custom([0x12, 0x34, 0x56]))
        );
    }

    #[test]
    fn blocks_read_back_as_short_previews() {
        let space = flumen_model::SpaceId::from_bytes(&[1; 16]).unwrap();
        let block = |n: u8, kind: BlockKind, text: &str| {
            Block::from_stored(
                flumen_model::BlockId::from_bytes(&[n; 16]).unwrap(),
                space,
                None,
                flumen_model::OrderKey::from_bytes(vec![n]).unwrap(),
                kind,
                text.to_owned(),
                flumen_model::Marks::plain(text.len() as u32),
                None,
            )
            .unwrap()
        };
        let long = "é".repeat(100);
        let doc = Document::pages(
            space,
            vec![
                block(
                    1,
                    BlockKind::Card,
                    "{{c2::Paris}} is in {{c1::France}}\nOn the Seine",
                ),
                block(2, BlockKind::Card, "What is Flumen?\nA notes app."),
                block(3, BlockKind::Check { done: true }, &long),
                block(4, BlockKind::Paragraph, ""),
            ],
            vec![],
        )
        .unwrap();
        let blocks: Vec<Value> = doc.iter().map(|(b, _)| block_summary(&doc, b)).collect();
        assert_eq!(blocks[0]["card"], "cloze");
        assert_eq!(blocks[0]["clozes"], json!([1, 2]));
        assert_eq!(
            blocks[0]["preview"],
            "{{c2::Paris}} is in {{c1::France}} / On the Seine"
        );
        assert_eq!(blocks[1]["card"], "qa");
        assert_eq!(blocks[1]["preview"], "What is Flumen? / A notes app.");
        assert_eq!(blocks[2]["done"], true);
        assert_eq!(blocks[2]["preview"], format!("{}…", "é".repeat(80)));
        assert_eq!(
            blocks[3],
            json!({ "id": doc.iter().nth(3).unwrap().0.id().to_string(), "kind": "paragraph" })
        );
    }

    #[test]
    fn parses_extended_canvas_with_shapes_and_shape_attached_arrows() {
        let input = json!({
            "nodes": [
                { "id": "box1", "type": "text", "text": "# Idea\n- Bullet", "x": 10, "y": 20, "width": 300, "color": "4" }
            ],
            "shapes": [
                { "id": "dia1", "kind": "diamond", "x": 400, "y": 40, "width": 140, "height": 90, "fill": "hatch", "strokeColor": "blue" }
            ],
            "edges": [
                { "fromNode": "box1", "fromSide": "right", "toShape": "dia1", "toSide": "left", "label": "next", "lineStyle": "elbow" }
            ]
        });
        let spec = parse_canvas_spec(&input).unwrap();
        assert_eq!(spec.nodes.len(), 1);
        assert_eq!(spec.nodes[0].border, Some(Tint::Tag(TagColor::Green)));
        assert_eq!(spec.shapes.len(), 1);
        assert_eq!(spec.shapes[0].kind, ShapeKind::Diamond);
        assert_eq!(spec.shapes[0].look.fill, Fill::Hatch);
        assert_eq!(spec.edges.len(), 1);
        assert_eq!(spec.edges[0].line, LineStyle::Elbow);
        assert_eq!(spec.edges[0].label, "next");
    }

    #[test]
    fn parses_friendly_shape_and_fill_aliases() {
        let input = json!({
            "shapes": [
                { "id": "s1", "kind": "circle", "fill": "crosshatch" },
                { "id": "s2", "kind": "rect", "fill": "hachure" }
            ]
        });
        let spec = parse_canvas_spec(&input).unwrap();
        assert_eq!(spec.shapes[0].kind, ShapeKind::Ellipse);
        assert_eq!(spec.shapes[0].look.fill, Fill::Cross);
        assert_eq!(spec.shapes[1].kind, ShapeKind::Rectangle);
        assert_eq!(spec.shapes[1].look.fill, Fill::Hatch);
    }

    #[test]
    fn parses_shape_labels_and_their_removal() {
        let spec = parse_canvas_spec(&json!({
            "shapes": [
                { "id": "a", "label": "Store" },
                { "id": "b", "text": "Band", "labelPosition": "top" },
                { "id": "c", "label": "  " }
            ]
        }))
        .unwrap();
        let label = |ix: usize| spec.shapes[ix].label.clone();
        assert_eq!(
            label(0),
            Some(ShapeLabel {
                markdown: "Store".into(),
                at: LabelAt::Middle
            })
        );
        assert_eq!(label(1).map(|l| l.at), Some(LabelAt::Top));
        assert_eq!(label(2), None);
        assert!(parse_canvas_spec(&json!({ "shapes": [{ "label": 3 }] })).is_err());
        assert!(
            parse_canvas_spec(&json!({ "shapes": [{ "label": "x", "labelPosition": "left" }] }))
                .is_err()
        );
        let id = ShapeId::from_bytes(&[7; 16]).unwrap();
        let ops = parse_canvas_ops(&json!({
            "update_shapes": [{ "id": id.to_string(), "label": null }]
        }))
        .unwrap();
        assert_eq!(
            ops.update_shapes[0]
                .label
                .as_ref()
                .map(|l| l.markdown.as_str()),
            Some("")
        );
    }

    #[test]
    fn crossings_name_what_meets_and_how_to_fix_it() {
        let (lib, space, ids) = sample_canvas();
        let doc = lib.document(space).unwrap();
        let (line, node) = (ids.edges[0], ids.nodes[1]);
        let out = crossings_json(
            doc,
            &[
                Crossing::Through {
                    line,
                    node,
                    near: false,
                },
                Crossing::LabelsMeet { a: line, b: line },
                Crossing::Through {
                    line,
                    node,
                    near: true,
                },
                Crossing::LabelOverflow {
                    shape: ids.shapes[0],
                    label: ids.label,
                },
                Crossing::ThroughShape {
                    line,
                    shape: ids.shapes[1],
                },
                Crossing::LineOverLabel {
                    line: ids.edges[1],
                    other: line,
                    near: false,
                },
                Crossing::LinesOverlap {
                    a: line,
                    b: ids.edges[1],
                },
                Crossing::LinesCross {
                    a: line,
                    b: ids.edges[1],
                    at: [400, 60],
                },
            ],
        );
        // The ones that cut through or hide something come first, in the
        // order found; then the near miss and the crossing, marked minor.
        let minor: Vec<bool> = out.iter().map(|item| item.get("minor").is_some()).collect();
        assert_eq!(
            minor,
            [false, false, false, false, false, false, true, true]
        );
        // Both edges are curves: the hints name the other styles.
        assert!(
            out[0]["hint"]
                .as_str()
                .unwrap()
                .contains("set its lineStyle to straight or elbow (it is curve now)")
        );
        assert!(
            out[3]["hint"]
                .as_str()
                .unwrap()
                .ends_with("set lineStyle: elbow")
        );
        assert!(
            out[5]["hint"]
                .as_str()
                .unwrap()
                .contains("(both are curve now)")
        );
        assert_eq!(out[7]["at"], json!([400, 60]));
        assert!(out[7]["problem"].as_str().unwrap().contains("cross"));
        assert!(out[0].get("near").is_none());
        assert_eq!(out[6]["near"], true);
        assert!(
            out[6]["problem"]
                .as_str()
                .unwrap()
                .contains("within 6 units")
        );
        assert_eq!(out[2]["shape_name"], "Allowed?");
        assert!(out[2]["hint"].as_str().unwrap().contains("shorten"));
        assert_eq!(out[3]["shape_name"], "an ellipse with no label");
        assert_eq!(out[4]["other_edge_name"], "Client → Allowed? (asks)");
        assert!(out[5]["problem"].as_str().unwrap().contains("30 units"));
        assert!(
            out.iter().all(|item| item["hint"].is_string()),
            "every kind has a hint"
        );
        assert_eq!(out[0]["edge"], json!(line.to_string()));
        assert_eq!(out[0]["edge_name"], "Client → Allowed? (asks)");
        assert_eq!(out[0]["node"], json!(node.to_string()));
        assert_eq!(out[0]["node_name"], "Store");
        assert!(out[0]["hint"].as_str().unwrap().contains("fromSide"));
        assert_eq!(out[1]["other_edge"], json!(line.to_string()));
        assert_eq!(out[1]["other_edge_name"], "Client → Allowed? (asks)");
    }

    struct SampleIds {
        nodes: Vec<BoxId>,
        shapes: Vec<ShapeId>,
        edges: Vec<ConnectionId>,
        label: BoxId,
    }

    /// A Space with two nodes ("# Client" over a long second line, and
    /// "Store"), a labelled diamond and a bare ellipse, a labelled edge, and
    /// one between the client and the ellipse with no label.
    fn sample_canvas() -> (
        flumen_model::Library<Vec<Vec<flumen_model::Change>>>,
        flumen_model::SpaceId,
        SampleIds,
    ) {
        let now = flumen_model::Timestamp::from_millis(1000);
        let mut lib = flumen_model::Library::open(
            flumen_model::Snapshot::default(),
            Vec::<Vec<flumen_model::Change>>::new(),
            now,
        );
        let spec = parse_canvas_spec(&json!({
            "nodes": [
                { "id": "client", "x": 0, "y": 0, "width": 260, "text": "# Client\n- sends requests" },
                { "id": "store", "x": 700, "y": 0, "width": 260, "text": "Store" }
            ],
            "shapes": [
                { "id": "gate", "kind": "diamond", "x": 350, "y": 0, "width": 200, "height": 120, "label": "**Allowed?**" },
                { "id": "blob", "kind": "ellipse", "x": 350, "y": 400, "strokeColor": "teal", "fillColor": "ink" }
            ],
            "edges": [
                { "id": "ask", "fromNode": "client", "toShape": "gate", "label": "asks" },
                { "fromNode": "client", "fromSide": "bottom", "toShape": "blob", "toSide": "top" }
            ]
        }))
        .unwrap();
        let created = lib
            .create_ai_canvas(Some("Sample"), spec, "ai", &[], &|_, _| [40., 20.], now)
            .unwrap();
        let ids = SampleIds {
            nodes: created.node_ids.iter().map(|(_, id)| *id).collect(),
            shapes: created.shape_ids.iter().map(|(_, id)| *id).collect(),
            edges: created.edge_ids.iter().map(|(_, id)| *id).collect(),
            label: created.shape_labels[0].1,
        };
        (lib, created.space_id, ids)
    }

    #[test]
    fn every_kind_of_item_has_a_name() {
        let (lib, space, ids) = sample_canvas();
        let doc = lib.document(space).unwrap();
        assert_eq!(node_name(doc, ids.nodes[0]), "Client");
        assert_eq!(node_name(doc, ids.label), "Allowed?");
        assert_eq!(shape_name(doc, ids.shapes[0]), "Allowed?");
        assert_eq!(shape_name(doc, ids.shapes[1]), "an ellipse with no label");
        assert_eq!(edge_name(doc, ids.edges[0]), "Client → Allowed? (asks)");
        assert_eq!(
            edge_name(doc, ids.edges[1]),
            "Client → an ellipse with no label"
        );
        let long = "x".repeat(60);
        assert_eq!(
            first_line(&format!("\n  {long}\nmore")),
            Some(format!("{}…", "x".repeat(40)))
        );
        let names = names_of(doc);
        // An edge by its ends and its label, so two "no" edges differ.
        assert_eq!(names[&ids.edges[0].to_string()], "Client → Allowed? (asks)");
        assert_eq!(
            names.len(),
            3 + 2 + 2,
            "two nodes and a label, two shapes, two edges"
        );
    }

    #[test]
    fn responses_give_geometry_keys_and_the_four_lists() {
        let (lib, space, ids) = sample_canvas();
        let doc = lib.document(space).unwrap();
        let heights: HashMap<BoxId, f32> = doc.boxes().map(|b| (b.id(), 60.0)).collect();

        let node = node_summary(doc, Some("client"), ids.nodes[0], Some(&heights));
        assert_eq!(
            node,
            json!({ "key": "client", "id": ids.nodes[0].to_string(), "name": "Client", "x": 0, "y": 0, "width": 260, "height": 60 })
        );
        let label = node_summary(doc, None, ids.label, None);
        assert_eq!(label["label_of"], json!(ids.shapes[0].to_string()));
        assert!(label.get("key").is_none(), "no key, no null");

        let shape = shape_summary(doc, Some("gate"), ids.shapes[0], Some(&heights));
        assert_eq!(shape["kind"], "diamond");
        assert_eq!(
            [&shape["x"], &shape["y"], &shape["width"], &shape["height"]],
            [&json!(350), &json!(0), &json!(200), &json!(120)]
        );
        assert_eq!(shape["label_node"], json!(ids.label.to_string()));
        assert_eq!(shape["label_height"], 60);
        assert!(
            shape_summary(doc, None, ids.shapes[1], None)
                .get("label_node")
                .is_none()
        );

        // An edge in an edit reply is its key, id, and the one name.
        let edge = edge_summary(doc, Some("ask"), ids.edges[0]);
        assert_eq!(
            edge,
            json!({ "key": "ask", "id": ids.edges[0].to_string(), "name": "Client → Allowed? (asks)" })
        );
        assert!(edge_summary(doc, None, ids.edges[1]).get("key").is_none());

        let lists = layout_lists(doc, &heights, &[], vec![]);
        let mut keys: Vec<&str> = lists.keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(keys, ["crossings", "hidden", "overlaps", "warnings"]);
        assert!(lists.values().all(|list| list == &json!([])));

        // A read gives a shape its label's text and leaves the label node
        // out of `nodes`, names each edge by its ends, and gives public
        // colour names.
        let read = document_to_canvas_value(doc, Some(&heights), false);
        assert!(
            read["nodes"]
                .as_array()
                .unwrap()
                .iter()
                .all(|n| n["id"] != json!(ids.label.to_string()))
        );
        assert_eq!(read["shapes"][0]["label"], "**Allowed?**");
        // Every reply names an edge the same way.
        let names = names_of(doc);
        for (i, edge) in read["edges"].as_array().unwrap().iter().enumerate() {
            let id = ids.edges[i];
            assert_eq!(edge["name"], json!(edge_name(doc, id)));
            assert_eq!(edge["name"], json!(names[&id.to_string()]));
            assert_eq!(edge["name"], edge_summary(doc, None, id)["name"]);
        }
        assert_eq!(read["edges"][0]["name"], "Client → Allowed? (asks)");
        let blob = &read["shapes"][1];
        assert_eq!(blob["strokeColor"], "teal");
        // Styles at their defaults are left out, and so are node blocks
        // unless asked for.
        assert_eq!(blob["fillColor"], Value::Null);
        assert_eq!(read["shapes"][0]["strokeColor"], Value::Null);
        assert_eq!(read["shapes"][0]["opacity"], Value::Null);
        assert!(
            read["nodes"]
                .as_array()
                .unwrap()
                .iter()
                .all(|n| n.get("blocks").is_none())
        );
        for edge in read["edges"].as_array().unwrap() {
            for key in ["fromEnd", "toEnd", "lineStyle", "dash", "opacity"] {
                assert!(
                    edge.get(key).is_none() || edge[key] != json!("solid"),
                    "{edge}"
                );
            }
        }
        let with_blocks = document_to_canvas_value(doc, Some(&heights), true);
        assert!(with_blocks["nodes"][0]["blocks"].is_array());
        assert_eq!(
            read["shapes"][0]["label_node"],
            json!(ids.label.to_string())
        );
    }

    #[test]
    fn a_removal_is_reported_with_the_names_from_before() {
        let (mut lib, space, ids) = sample_canvas();
        let names = names_of(lib.document(space).unwrap());
        let ops =
            parse_canvas_ops(&json!({ "remove_shapes": [ids.shapes[0].to_string()] })).unwrap();
        let updated = lib
            .apply_ai_canvas_ops(
                space,
                "ai",
                None,
                ops,
                &|_, _| [40., 20.],
                flumen_model::Timestamp::from_millis(2000),
            )
            .unwrap();
        let removed = removed_json(&updated.removed, &names).unwrap();
        assert_eq!(
            removed,
            json!({
                "shapes": [{ "id": ids.shapes[0].to_string(), "name": "Allowed?" }],
                "edges": [{ "id": ids.edges[0].to_string(), "name": "Client → Allowed? (asks)" }],
                "label_nodes": [{ "id": ids.label.to_string(), "name": "Allowed?" }],
            })
        );
        assert_eq!(removed_json(&Removed::default(), &names), None);
    }

    #[test]
    fn a_removal_that_leaves_a_decision_one_way_out_is_warned() {
        let now = flumen_model::Timestamp::from_millis(1000);
        let mut lib = flumen_model::Library::open(
            flumen_model::Snapshot::default(),
            Vec::<Vec<flumen_model::Change>>::new(),
            now,
        );
        let spec = parse_canvas_spec(&json!({
            "nodes": [
                { "id": "yes", "x": 400, "y": 0, "text": "Ship" },
                { "id": "no", "x": 400, "y": 300, "text": "Cancel" },
                { "id": "later", "x": 400, "y": 600, "text": "Wait" }
            ],
            "shapes": [
                { "id": "ask", "kind": "diamond", "x": 0, "y": 0, "width": 200, "height": 120, "label": "In stock?" }
            ],
            "edges": [
                { "fromShape": "ask", "toNode": "yes", "label": "yes" },
                { "fromShape": "ask", "toNode": "no", "label": "no" },
                { "fromShape": "ask", "toNode": "later", "label": "later" }
            ]
        }))
        .unwrap();
        let created = lib
            .create_ai_canvas(Some("Flow"), spec, "ai", &[], &|_, _| [40., 20.], now)
            .unwrap();
        let space = created.space_id;
        let node = |ix: usize| created.node_ids[ix].1.to_string();
        let remove = |lib: &mut flumen_model::Library<Vec<Vec<flumen_model::Change>>>,
                      id: String| {
            let linked = Linked::of(lib.document(space).unwrap());
            let ops = parse_canvas_ops(&json!({ "remove_nodes": [id] })).unwrap();
            lib.apply_ai_canvas_ops(space, "ai", None, ops, &|_, _| [40., 20.], now)
                .unwrap();
            linked.lost_on(lib.document(space).unwrap())
        };
        // Three ways out to two is still a decision.
        assert_eq!(remove(&mut lib, node(2)), Vec::<String>::new());
        let warnings = remove(&mut lib, node(1));
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].starts_with("decision \"In stock?\"")
                && warnings[0].contains("one way out"),
            "{warnings:?}"
        );
    }

    #[test]
    fn a_removal_that_cuts_a_decision_off_from_the_start_is_warned() {
        let now = flumen_model::Timestamp::from_millis(1000);
        let mut lib = flumen_model::Library::open(
            flumen_model::Snapshot::default(),
            Vec::<Vec<flumen_model::Change>>::new(),
            now,
        );
        let spec = parse_canvas_spec(&json!({
            "nodes": [
                { "id": "start", "x": -400, "y": 0, "text": "Order" },
                { "id": "yes", "x": 400, "y": 0, "text": "Ship" },
                { "id": "no", "x": 400, "y": 300, "text": "Cancel" }
            ],
            "shapes": [
                { "id": "ask", "kind": "diamond", "x": 0, "y": 0, "width": 200, "height": 120, "label": "In stock?" }
            ],
            "edges": [
                { "fromNode": "start", "toShape": "ask" },
                { "fromShape": "ask", "toNode": "yes", "label": "yes" },
                { "fromShape": "ask", "toNode": "no", "label": "no" }
            ]
        }))
        .unwrap();
        let created = lib
            .create_ai_canvas(Some("Flow"), spec, "ai", &[], &|_, _| [40., 20.], now)
            .unwrap();
        let space = created.space_id;
        let linked = Linked::of(lib.document(space).unwrap());
        let start = created.node_ids[0].1.to_string();
        let ops = parse_canvas_ops(&json!({ "remove_nodes": [start] })).unwrap();
        lib.apply_ai_canvas_ops(space, "ai", None, ops, &|_, _| [40., 20.], now)
            .unwrap();
        let warnings = linked.lost_on(lib.document(space).unwrap());
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].starts_with("shape \"In stock?\"")
                && warnings[0].contains("no line coming in"),
            "{warnings:?}"
        );
    }

    #[test]
    fn colours_read_back_by_the_names_calls_use() {
        assert_eq!(color_name(InkColor::Ink), "text");
        assert_eq!(color_name(InkColor::Tint(Tint::Text)), "text");
        assert_eq!(
            color_name(InkColor::Tint(Tint::Tag(TagColor::Teal))),
            "teal"
        );
        assert_eq!(color_name(InkColor::Red), "red");
        assert_eq!(color_name(InkColor::Custom([0xff, 0xf3, 0xe0])), "#fff3e0");
        assert_eq!(parse_tint("ink"), Some(Tint::Text));
        let edge = "01a204bf-2c8e-7649-8148-9744c1926019";
        let ops = parse_canvas_ops(&json!({
            "update_edges": [{ "id": edge, "strokeColor": "red", "dash": "dashed" }]
        }))
        .unwrap();
        assert_eq!(
            ops.update_edges[0].look.and_then(|look| look.stroke),
            None,
            "an edge's colour is `color`, never strokeColor"
        );
    }

    #[test]
    fn serializes_heights_and_detects_node_overlaps() {
        let now = flumen_model::Timestamp::from_millis(1000);
        let mut lib = flumen_model::Library::open(
            flumen_model::Snapshot::default(),
            Vec::<Vec<flumen_model::Change>>::new(),
            now,
        );
        let spec = parse_canvas_spec(&json!({
            "nodes": [
                { "id": "n1", "x": 0, "y": 0, "width": 200, "text": "Box 1" },
                { "id": "n2", "x": 150, "y": 40, "width": 200, "text": "Box 2" },
                { "id": "n3", "x": 500, "y": 0, "width": 200, "text": "Box 3" }
            ]
        }))
        .unwrap();
        let created = lib
            .create_ai_canvas(Some("Overlap test"), spec, "ai", &[], &|_, _| [0., 0.], now)
            .unwrap();
        let doc = lib.document(created.space_id).unwrap();
        let heights: HashMap<BoxId, f32> = created
            .node_ids
            .iter()
            .map(|(_, id)| (*id, 100.0))
            .collect();

        let val = document_to_canvas_value(doc, Some(&heights), true);
        let nodes = val["nodes"].as_array().unwrap();
        assert_eq!(nodes.len(), 3);
        assert_eq!(nodes[0]["height"], json!(100));

        let overlaps = detect_node_overlaps(doc, &heights);
        assert_eq!(overlaps.len(), 1);
        assert!(overlaps[0]["overlap_x"].as_i64().unwrap() > 0);
        assert!(overlaps[0]["overlap_y"].as_i64().unwrap() > 0);
    }

    #[test]
    fn parses_layers_edge_keys_and_edge_end_moves_and_explains_bad_ids() {
        let spec = parse_canvas_spec(&json!({
            "shapes": [{ "id": "band", "layer": "back" }],
            "edges": [{ "id": "e1", "fromShape": "band", "toPoint": [5, 5], "layer": "front" }]
        }))
        .unwrap();
        assert_eq!(spec.shapes[0].layer, Some(CanvasLayer::Back));
        assert_eq!(spec.edges[0].key.as_deref(), Some("e1"));
        assert_eq!(spec.edges[0].layer, Some(CanvasLayer::Front));
        assert!(parse_canvas_spec(&json!({ "shapes": [{ "layer": "middle" }] })).is_err());

        let edge = "01a204bf-2c8e-7649-8148-9744c1926019";
        let ops = parse_canvas_ops(&json!({
            "update_edges": [{ "id": edge, "toNode": "api", "fromSide": "top", "dash": "dotted" }]
        }))
        .unwrap();
        let update = &ops.update_edges[0];
        assert!(matches!(&update.to, Some(CanvasEdgeEndSpec::Target { id, .. }) if id == "api"));
        assert_eq!(update.from, None, "the start stays where it is");
        assert_eq!(update.from_side, Some(BoxSide::Top));
        assert_eq!(update.look.and_then(|look| look.dash), Some(Dash::Dotted));
        assert!(
            parse_canvas_ops(&json!({ "update_edges": [{ "id": edge, "color": "mauve" }] }))
                .is_err(),
            "an unknown colour is refused, not dropped"
        );

        let err =
            parse_canvas_ops(&json!({ "update_nodes": [{ "id": "client", "x": 1 }] })).unwrap_err();
        assert!(
            err.contains("a key only names what the same call adds"),
            "{err}"
        );
    }
}
