//! What a diagram write and a diagram read say by default, by the keys
//! that name each item (`keys`): the problems to fix as short lines, and a
//! note space's boxes and lines as text. `detail: "full"` gives the JSON
//! with places and sizes instead. Also `edit_canvas`'s `insert`, which puts
//! a new box on a line between two joined boxes.

use std::collections::{HashMap, HashSet};

use flumen_model::{BoxId, ConnectionId, Document, EndAt, ShapeId};
use serde_json::{Map, Value, json};

use super::keys::{Item, Keys, item_line, slug};
use crate::editor::Crossing;
use crate::mcp::canvas_json::{color_name, detect_hidden_nodes, detect_node_overlaps};

/// Splits the shapes whose label can't fit, which a reply calls `tight`,
/// from the other crossings.
pub(super) fn tight_of(crossings: &[Crossing]) -> (Vec<Crossing>, Vec<ShapeId>) {
    let mut rest = Vec::new();
    let mut tight = Vec::new();
    for crossing in crossings {
        match crossing {
            Crossing::LabelOverflow { shape, .. } => tight.push(*shape),
            other => rest.push(*other),
        }
    }
    (rest, tight)
}

/// The words for a shape whose label can't fit, by its name.
pub(super) fn tight_line(name: &str) -> String {
    format!("{name}: its label is longer than a shape grows to fit; shorten it")
}

/// A near miss, or two lines crossing: worth a look, but often fine.
fn minor(crossing: &Crossing) -> bool {
    matches!(
        crossing,
        Crossing::Through { near: true, .. }
            | Crossing::AlongShape { .. }
            | Crossing::LineOverLabel { near: true, .. }
            | Crossing::LinesCross { .. }
    )
}

/// One crossing as a short line, by keys.
fn crossing_line(keys: &Keys, doc: &Document, crossing: &Crossing) -> String {
    let line = |id: ConnectionId| format!("line {}", keys.line(doc, id));
    let node = |id: BoxId| keys.box_name(doc, id);
    let shape = |id: ShapeId| keys.name(doc, Item::Shape(id));
    match *crossing {
        Crossing::Through {
            line: l,
            node: n,
            near: false,
        } => {
            format!("{} runs through {}", line(l), node(n))
        }
        Crossing::Through {
            line: l,
            node: n,
            near: true,
        } => {
            format!("{} passes close to {}", line(l), node(n))
        }
        Crossing::LabelOverflow { shape: s, .. } => tight_line(&shape(s)),
        Crossing::AlongShape { line: l, shape: s } => {
            format!("{} runs along the outline of {}", line(l), shape(s))
        }
        Crossing::ThroughShape { line: l, shape: s } => {
            format!("{} runs through {}", line(l), shape(s))
        }
        Crossing::LineOverLabel {
            line: l,
            other,
            near: false,
        } => {
            format!("{} runs under the label of {}", line(l), line(other))
        }
        Crossing::LineOverLabel {
            line: l,
            other,
            near: true,
        } => {
            format!("{} passes close to the label of {}", line(l), line(other))
        }
        Crossing::LinesOverlap { a, b } => {
            format!("{} and {} run on top of each other", line(a), line(b))
        }
        Crossing::LinesCross { a, b, .. } => format!("{} crosses {}", line(a), line(b)),
        Crossing::LabelOnNode { line: l, node: n } => {
            format!("the label of {} sits on {}", line(l), node(n))
        }
        Crossing::LabelOnShape { line: l, shape: s } => {
            format!(
                "the label of {} sits on the outline of {}",
                line(l),
                shape(s)
            )
        }
        Crossing::LabelsMeet { a, b } => {
            format!("the labels of {} and {} meet", line(a), line(b))
        }
    }
}

/// What a diagram write or read gives by default: only the lists with
/// something in them, each item a short line by keys. `overlaps`,
/// `hidden`, `crossings` (the minor ones last, marked), `tight`, and
/// `warnings`, and a `fix` line when a crossing isn't minor.
pub(super) fn problems(
    keys: &Keys,
    doc: &Document,
    heights: &HashMap<BoxId, f32>,
    crossings: &[Crossing],
    warnings: Vec<String>,
) -> Map<String, Value> {
    let mut out = Map::new();
    let box_named = |raw: &Value| {
        raw.as_str()
            .and_then(BoxId::parse_str)
            .map(|id| keys.box_name(doc, id))
            .unwrap_or_default()
    };
    let overlaps: Vec<Value> = detect_node_overlaps(doc, heights)
        .iter()
        .map(|o| {
            json!(format!(
                "{} overlaps {}",
                box_named(&o["a"]),
                box_named(&o["b"])
            ))
        })
        .collect();
    let hidden: Vec<Value> = detect_hidden_nodes(doc, heights)
        .iter()
        .map(|h| {
            let shape = h["shape"]
                .as_str()
                .and_then(ShapeId::parse_str)
                .map(|id| keys.name(doc, Item::Shape(id)))
                .unwrap_or_default();
            json!(format!(
                "{shape} paints over {}; give the shape layer \"back\" or fill \"none\"",
                box_named(&h["node"])
            ))
        })
        .collect();
    let (rest, tight) = tight_of(crossings);
    let mut sorted: Vec<&Crossing> = rest.iter().collect();
    sorted.sort_by_key(|crossing| minor(crossing));
    let major = sorted.iter().filter(|crossing| !minor(crossing)).count();
    let crossings: Vec<Value> = sorted
        .iter()
        .map(|crossing| {
            let said = crossing_line(keys, doc, crossing);
            json!(match minor(crossing) {
                true => format!("{said} (minor)"),
                false => said,
            })
        })
        .collect();
    let tight: Vec<Value> = tight
        .iter()
        .map(|shape| json!(tight_line(&keys.name(doc, Item::Shape(*shape)))))
        .collect();
    for (key, list) in [
        ("overlaps", overlaps),
        ("hidden", hidden),
        ("crossings", crossings),
        ("tight", tight),
    ] {
        if !list.is_empty() {
            out.insert(key.into(), Value::Array(list));
        }
    }
    if major > 0 {
        out.insert(
            "fix".into(),
            json!("edit_canvas with relayout naming the boxes involved lays them out again; detail \"full\" says how to fix each"),
        );
    }
    if !warnings.is_empty() {
        out.insert("warnings".into(), json!(warnings));
    }
    out
}

/// How far apart, down the page, two items' middles may be and still be
/// read as one row.
const ROW: f32 = 40.;

/// A note space as a read gives it by default: each box and shape as
/// `key: text` (its kind and colours after it), in reading order (top to
/// bottom, then left to right, by their middles), each line as
/// `a -> b: label` in the order they were drawn, and how many ink strokes
/// it has, if any.
pub(super) fn read_text(
    keys: &Keys,
    doc: &Document,
    cards: &super::keys::CardNotes,
) -> Map<String, Value> {
    let middle = |[x, y]: [f32; 2], [w, h]: [f32; 2]| [x + w / 2., y + h / 2.];
    let mut items: Vec<([f32; 2], Item)> = doc
        .boxes()
        .filter(|tb| crate::mcp::canvas_json::labelled_shape(doc, tb.id()).is_none())
        .map(|tb| (middle(tb.origin(), [tb.width(), 0.]), Item::Box(tb.id())))
        .collect();
    items.extend(doc.shapes().map(|shape| {
        let origin = match shape.anchor() {
            flumen_model::InkAnchor::Canvas { origin } => origin,
            _ => [0., 0.],
        };
        let [x, y] = shape.at();
        (
            middle([origin[0] + x, origin[1] + y], shape.size()),
            Item::Shape(shape.id()),
        )
    }));
    items.sort_by(|(a, _), (b, _)| {
        let row = |y: f32| (y / ROW).round() as i64;
        row(a[1]).cmp(&row(b[1])).then(a[0].total_cmp(&b[0]))
    });
    let boxes: Vec<Value> = items
        .iter()
        .map(|(_, item)| json!(item_line(keys, doc, *item, cards)))
        .collect();
    let mut lines: Vec<_> = doc.connections().collect();
    lines.sort_by_key(|line| line.seq());
    // Two lines with the same ends are told apart by their keys.
    let mut seen: HashMap<String, usize> = HashMap::new();
    for line in &lines {
        *seen.entry(keys.line(doc, line.id())).or_default() += 1;
    }
    let lines: Vec<Value> = lines
        .iter()
        .map(|line| {
            let said = keys.line(doc, line.id());
            match (
                seen.get(&said).copied().unwrap_or(0) > 1,
                keys.key(Item::Line(line.id())),
            ) {
                (true, Some(key)) => json!(format!("{said} [{key}]")),
                _ => json!(said),
            }
        })
        .collect();
    let mut out = Map::new();
    out.insert("boxes".into(), Value::Array(boxes));
    out.insert("lines".into(), Value::Array(lines));
    let strokes = doc.strokes().count();
    if strokes > 0 {
        out.insert("ink_strokes".into(), json!(strokes));
    }
    out
}

/// One line while `insert` is worked out: its ends, each a real id or a
/// key this call adds, and which line it is.
struct Joined {
    from: String,
    to: String,
    line: Joins,
}

enum Joins {
    /// A line in the note, by its id.
    Old(ConnectionId),
    /// The line `add_edges[ix]` this call adds.
    New(usize),
}

/// The item at a line's end, a label box counted as its shape.
fn end_ref(doc: &Document, at: EndAt) -> Option<Item> {
    match at {
        EndAt::Box { textbox, .. } => Some(
            match crate::mcp::canvas_json::labelled_shape(doc, textbox) {
                Some(shape) => Item::Shape(shape),
                None => Item::Box(textbox),
            },
        ),
        EndAt::Shape { shape, .. } => Some(Item::Shape(shape)),
        EndAt::Free { .. } => None,
    }
}

/// The boxes and shapes joined to any of `start` through lines, the
/// part of the diagram they are in, without frames and locked items.
fn part_of(doc: &Document, start: &[Item]) -> Vec<Item> {
    let mut next: HashMap<Item, Vec<Item>> = HashMap::new();
    for line in doc.connections() {
        if let (Some(a), Some(b)) = (end_ref(doc, line.from().at), end_ref(doc, line.to().at)) {
            next.entry(a).or_default().push(b);
            next.entry(b).or_default().push(a);
        }
    }
    let mut seen: HashSet<Item> = start.iter().copied().collect();
    let mut todo: Vec<Item> = start.to_vec();
    while let Some(item) = todo.pop() {
        for other in next.get(&item).into_iter().flatten() {
            if seen.insert(*other) {
                todo.push(*other);
            }
        }
    }
    let mut part: Vec<Item> = seen
        .into_iter()
        .filter(|item| match item {
            Item::Box(id) => doc.textbox(*id).is_some_and(|tb| !tb.locked()),
            Item::Shape(id) => doc
                .shape(*id)
                .is_some_and(|shape| !shape.locked() && !shape.kind().is_frame()),
            Item::Line(_) => false,
        })
        .collect();
    part.sort_by_key(|item| item.id());
    part
}

/// A key for a new box from its text that nothing in `taken` or `keys`
/// has.
fn fresh_key(keys: &Keys, taken: &HashSet<String>, text: &str) -> String {
    let base = slug(text, "box");
    let mut key = base.clone();
    let mut n = 2;
    while taken.contains(&key) || keys.item(&key).is_some() {
        key = format!("{base}_{n}");
        n += 1;
    }
    key
}

/// Turns `edit_canvas`'s `insert` into the adds and line changes it makes:
/// each item a new box (or a shape, with `kind`) between the two joined
/// items `between` names. The line from the first to the second now ends
/// on the new box, keeping its label, and a new line runs on from the new
/// box to the second. The part of the diagram they are in is laid out
/// again, unless the call says what to lay out. Gives the keys it made
/// for new boxes given none, each with its text.
pub(super) fn expand_insert(
    keys: &Keys,
    doc: &Document,
    args: &mut Value,
) -> Result<Vec<(String, String)>, String> {
    let Some(inserts) = args
        .as_object_mut()
        .and_then(|obj| obj.remove("insert"))
        .and_then(|value| match value {
            Value::Array(items) => Some(items),
            _ => None,
        })
    else {
        return Ok(vec![]);
    };
    if inserts.is_empty() {
        return Ok(vec![]);
    }
    if args.get("layout").and_then(Value::as_str) == Some("manual") {
        return Err(
            "insert: it lays out the part around the new box again, and layout is \"manual\"; leave layout out, or add the box with add_nodes and x and y"
                .into(),
        );
    }
    let mut taken: HashSet<String> = HashSet::new();
    for list in ["add_nodes", "add_shapes", "add_edges"] {
        for item in args
            .get(list)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if let Some(key) = item.get("id").and_then(Value::as_str) {
                taken.insert(key.trim().to_owned());
            }
        }
    }
    let mut joined: Vec<Joined> = doc
        .connections()
        .filter_map(|line| {
            Some(Joined {
                from: end_ref(doc, line.from().at)?.id(),
                to: end_ref(doc, line.to().at)?.id(),
                line: Joins::Old(line.id()),
            })
        })
        .collect();
    let mut add_nodes: Vec<Value> = Vec::new();
    let mut add_shapes: Vec<Value> = Vec::new();
    let mut add_edges: Vec<Value> = args
        .get("add_edges")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut moved: Vec<(ConnectionId, String)> = Vec::new();
    let mut around: Vec<Item> = Vec::new();
    let mut made: Vec<(String, String)> = Vec::new();
    for (ix, item) in inserts.into_iter().enumerate() {
        let at = format!("insert[{ix}]");
        let Value::Object(mut item) = item else {
            return Err(format!(
                "{at}: give {{\"id\", \"text\", \"between\": [a, b]}}"
            ));
        };
        let between: Vec<String> = item
            .remove("between")
            .and_then(|value| value.as_array().cloned())
            .unwrap_or_default()
            .iter()
            .filter_map(|v| v.as_str().map(|s| s.trim().to_owned()))
            .collect();
        let [first, second] = between.as_slice() else {
            return Err(format!(
                "{at}.between: give the two joined boxes, like [\"walk\", \"read\"]"
            ));
        };
        // Each end as the line names it: a real id, or a key this call
        // adds (an earlier insert's).
        let end = |raw: &str| -> Result<String, String> {
            if taken.contains(raw) {
                return Ok(raw.to_owned());
            }
            match keys.find(doc, raw) {
                Some(Item::Line(_)) => Err(format!(
                    "{at}.between: {raw:?} is a line; give the boxes at its ends"
                )),
                Some(found) => Ok(found.id()),
                None => Err(format!(
                    "{at}.between: no box or shape {raw:?} in this note; give the key a read of the note lists"
                )),
            }
        };
        let (a, b) = (end(first)?, end(second)?);
        let found = joined
            .iter()
            .rposition(|line| line.from == a && line.to == b)
            .or_else(|| {
                joined
                    .iter()
                    .rposition(|line| line.from == b && line.to == a)
            });
        let Some(found) = found else {
            return Err(format!(
                "{at}.between: no line joins {first:?} and {second:?}; add the box with add_nodes and its lines with add_edges"
            ));
        };
        let text = item
            .get("text")
            .or_else(|| item.get("label"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let key = match item.get("id").and_then(Value::as_str).map(str::trim) {
            Some(key) if !key.is_empty() => key.to_owned(),
            _ => {
                let key = fresh_key(keys, &taken, &text);
                made.push((key.clone(), text.clone()));
                key
            }
        };
        if taken.contains(&key) {
            return Err(format!(
                "{at}.id: {key:?} is given twice in this call; give each new item its own key"
            ));
        }
        taken.insert(key.clone());
        item.insert("id".into(), json!(key));
        // With `kind`, the new item is a shape labelled with its text.
        match item.remove("kind") {
            Some(Value::String(kind)) if kind != "box" => {
                item.insert("kind".into(), json!(kind));
                if let Some(text) = item.remove("text") {
                    item.insert("label".into(), text);
                }
                add_shapes.push(Value::Object(item));
            }
            _ => add_nodes.push(Value::Object(item)),
        }
        // The line now ends on the new box, and a new one runs on, styled
        // as the line was and with its ends: both parts keep the line's
        // start end and finish end, so a plain line stays plain and an
        // arrow points on.
        let (from, to) = (joined[found].from.clone(), joined[found].to.clone());
        let mut onward = json!({ "fromNode": key, "toNode": to });
        match joined[found].line {
            Joins::Old(id) => {
                if let Some(line) = doc.connection(id) {
                    let style = line.line().key();
                    if style != "curve" {
                        onward["lineStyle"] = json!(style);
                    }
                    let tint = color_name(flumen_model::InkColor::Tint(line.tint()));
                    if tint != "text" {
                        onward["color"] = json!(tint);
                    }
                    let look = line.look();
                    onward["fromEnd"] = json!(line.from().head.key());
                    onward["toEnd"] = json!(line.to().head.key());
                    onward["strokeWidth"] = json!(look.width.key());
                    onward["dash"] = json!(look.dash.key());
                    onward["rough"] = json!(look.rough.key());
                    onward["opacity"] = json!(look.opacity);
                }
                match moved.iter_mut().find(|(was, _)| *was == id) {
                    Some(entry) => entry.1 = key.clone(),
                    None => moved.push((id, key.clone())),
                }
            }
            Joins::New(edge) => {
                if let Some(map) = add_edges.get_mut(edge).and_then(Value::as_object_mut) {
                    for style in [
                        "lineStyle",
                        "color",
                        "fromEnd",
                        "toEnd",
                        "strokeWidth",
                        "dash",
                        "rough",
                        "opacity",
                    ] {
                        if let Some(value) = map.get(style) {
                            onward[style] = value.clone();
                        }
                    }
                    map.remove("toShape");
                    map.remove("toSide");
                    map.insert("toNode".into(), json!(key));
                }
            }
        }
        joined[found].to = key.clone();
        joined.push(Joined {
            from: key.clone(),
            to,
            line: Joins::New(add_edges.len()),
        });
        add_edges.push(onward);
        for raw in [
            &from,
            &joined.last().map(|j| j.to.clone()).unwrap_or_default(),
        ] {
            if let Some(found) = keys.find(doc, raw) {
                around.push(found);
            }
        }
    }
    let Some(obj) = args.as_object_mut() else {
        return Ok(made);
    };
    let mut extend = |list: &str, items: Vec<Value>| {
        if items.is_empty() {
            return;
        }
        let slot = obj.entry(list).or_insert_with(|| Value::Array(vec![]));
        if let Some(have) = slot.as_array_mut() {
            have.extend(items);
        }
    };
    extend("add_nodes", add_nodes);
    extend("add_shapes", add_shapes);
    let updates: Vec<Value> = moved
        .iter()
        .map(|(id, key)| json!({ "id": id.to_string(), "toNode": key }))
        .collect();
    extend("update_edges", updates);
    obj.insert("add_edges".into(), Value::Array(add_edges));
    let names_some = |key: &str| {
        obj.get(key)
            .and_then(Value::as_array)
            .is_some_and(|items| !items.is_empty())
    };
    if !names_some("relayout") && !names_some("pinned") {
        let part: Vec<Value> = part_of(doc, &around)
            .into_iter()
            .map(|item| json!(item.id()))
            .collect();
        if !part.is_empty() {
            obj.insert("relayout".into(), Value::Array(part));
        }
    }
    Ok(made)
}
