//! Automatic layout for `create_canvas` and `edit_canvas`: an agent gives
//! boxes, shapes, and lines with no x or y, and Flumen places them.
//!
//! A call is first applied to a scratch library that holds a copy of the
//! note, so every box is measured as the editor lays it out (its height
//! comes from its text and width). Those sizes go to `flumen_model::lay_out`
//! off the UI thread, and the places and line sides it gives are written
//! into the call, which is then applied to the real note once: one undo
//! step and one version, as a call with x and y given.
//!
//! What moves: in `create_canvas`, every box and shape without both x and
//! y (or every one with `below`, `rightOf`, `above`, or `leftOf`); in
//! `edit_canvas`, the boxes and shapes it adds, the ones named in
//! `relayout` (or all but the ones in `pinned`), and the ones it places
//! beside another. Everything else stays exactly where it is, and the
//! layout goes around it.

use std::collections::{HashMap, HashSet};

use flumen_model::{
    AiScope, Beside, BoxId, BoxSide, CHECKED_LINES, CanvasEdgeEndSpec, CanvasEdgeUpdate,
    CanvasNodeUpdate, CanvasOps, CanvasShapeUpdate, CanvasSpec, Change, ConnectionId, Direction,
    Document, EndAt, InkAnchor, LayoutEdge, LayoutNode, LayoutRequest, LayoutResult, Library,
    Relative, ShapeId, Snapshot, SpaceId, Timestamp, lay_out, parse_allowlist_tag,
};
use gpui::WindowTextSystem;
use serde_json::{Value, json};

use super::{Call, Host};
use crate::editor::{box_heights, line_label_size, measure_box};
use crate::mcp::canvas_json::{labelled_shape, node_name, shape_name};
use crate::shell::AppLibrary;

/// The most boxes and shapes one layout takes, pinned ones included, and
/// the most lines. Beyond them it is slow even off the UI thread (500
/// boxes and 10,000 lines take seconds), so the call is refused instead.
pub(super) const MAX_ITEMS: usize = 600;
pub(super) const MAX_LINES: usize = 3000;

/// The layout fields of a call.
#[derive(Debug)]
pub(super) struct LayoutArgs {
    /// `layout`: `Some(true)` auto, `Some(false)` manual, `None` decided by
    /// whether the call gives places.
    layout: Option<bool>,
    direction: Direction,
    pub render: bool,
    pinned: Option<Vec<String>>,
    relayout: Option<Vec<String>>,
}

impl LayoutArgs {
    pub(super) fn of(args: &Value) -> Result<LayoutArgs, String> {
        let layout = match args.get("layout").and_then(Value::as_str).map(str::trim) {
            None => None,
            Some(raw) if raw.eq_ignore_ascii_case("auto") => Some(true),
            Some(raw) if raw.eq_ignore_ascii_case("manual") => Some(false),
            Some(raw) => return Err(format!("layout: {raw:?} isn't one; use auto or manual")),
        };
        let direction = match args.get("direction").and_then(Value::as_str).map(str::trim) {
            None => Direction::Down,
            Some(raw) => match raw.to_ascii_lowercase().as_str() {
                "down" => Direction::Down,
                "right" => Direction::Right,
                "up" => Direction::Up,
                "left" => Direction::Left,
                _ => {
                    return Err(format!(
                        "direction: {raw:?} isn't one; use down, right, up, or left"
                    ));
                }
            },
        };
        let ids = |key: &str| -> Option<Vec<String>> {
            args.get(key)
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .map(|id| id.trim().to_owned())
                        .collect::<Vec<_>>()
                })
                // An empty list names nothing, so it asks for nothing: an
                // empty `pinned` must never lay out the whole note.
                .filter(|ids| !ids.is_empty())
        };
        let (pinned, relayout) = (ids("pinned"), ids("relayout"));
        if pinned.is_some() && relayout.is_some() {
            return Err(
                "relayout: give relayout (what moves) or pinned (what stays), not both".into(),
            );
        }
        if layout == Some(false) && (pinned.is_some() || relayout.is_some()) {
            let key = if pinned.is_some() {
                "pinned"
            } else {
                "relayout"
            };
            return Err(format!(
                "{key}: it lays boxes out, and layout is \"manual\"; leave layout out"
            ));
        }
        Ok(LayoutArgs {
            layout,
            direction,
            render: args.get("render").and_then(Value::as_bool).unwrap_or(false),
            pinned,
            relayout,
        })
    }

    pub(super) fn asks_relayout(&self) -> bool {
        self.pinned.is_some() || self.relayout.is_some()
    }
}

/// A box or shape placed beside another, as the call wrote it.
#[derive(Clone, Debug)]
struct Rel {
    beside: Beside,
    of: String,
    gap: Option<f32>,
    /// The field, for errors: `canvas.nodes[2].below`.
    at: String,
}

/// What one item the call adds or updates asks of the layout.
#[derive(Clone, Debug, Default)]
struct Asks {
    /// It gives both x and y.
    placed: bool,
    rel: Option<Rel>,
}

/// What a call asks the layout to do, read from its JSON before anything
/// is applied.
#[derive(Debug)]
pub(super) struct Wanted {
    pub args: LayoutArgs,
    auto: bool,
    nodes: Vec<Asks>,
    shapes: Vec<Asks>,
    /// For each line the call adds: whether it gives `fromSide`, `toSide`.
    edge_sides: Vec<(bool, bool)>,
    /// Updated boxes and shapes, by the id the call gave.
    updates: HashMap<String, Asks>,
}

const BESIDE: [(&str, Beside); 4] = [
    ("below", Beside::Below),
    ("rightOf", Beside::RightOf),
    ("above", Beside::Above),
    ("leftOf", Beside::LeftOf),
];

fn asks_of(item: &Value, at: &str) -> Result<Asks, String> {
    let mut rel: Option<Rel> = None;
    for (key, beside) in BESIDE {
        let Some(raw) = item.get(key) else { continue };
        let of = raw.as_str().map(str::trim).unwrap_or("");
        if of.is_empty() {
            return Err(format!("{at}.{key}: give the key or id of a box or shape"));
        }
        if let Some(first) = &rel {
            return Err(format!(
                "{at}.{key}: give one place beside another, and this item has {} too",
                first.at.rsplit('.').next().unwrap_or("one")
            ));
        }
        rel = Some(Rel {
            beside,
            of: of.to_owned(),
            gap: None,
            at: format!("{at}.{key}"),
        });
    }
    if let Some(gap) = item.get("gap") {
        let Some(rel) = rel.as_mut() else {
            return Err(format!(
                "{at}.gap: it goes with below, rightOf, above, or leftOf"
            ));
        };
        match gap.as_f64() {
            Some(g) if g.is_finite() && (0.0..=10_000.0).contains(&g) => rel.gap = Some(g as f32),
            _ => return Err(format!("{at}.gap: give a number from 0 to 10000")),
        }
    }
    let placed =
        item.get("x").is_some_and(Value::is_number) && item.get("y").is_some_and(Value::is_number);
    Ok(Asks { placed, rel })
}

fn list<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value
        .get(key)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

fn gives_place(items: &[Value]) -> bool {
    items
        .iter()
        .any(|item| item.get("x").is_some() || item.get("y").is_some())
}

impl Wanted {
    /// `create_canvas`: the lists of `canvas`.
    pub(super) fn for_create(args: &Value, canvas: &Value) -> Result<Wanted, String> {
        // The schema has no pinned or relayout here: all of it is new.
        let args_ = LayoutArgs::of(args)?;
        Wanted::of(
            args_,
            canvas,
            ["nodes", "shapes", "edges"],
            "canvas.",
            false,
        )
    }

    /// `edit_canvas`: what it adds, and the boxes and shapes it updates.
    pub(super) fn for_edit(args: &Value) -> Result<Wanted, String> {
        let args_ = LayoutArgs::of(args)?;
        let mut wanted = Wanted::of(
            args_,
            args,
            ["add_nodes", "add_shapes", "add_edges"],
            "",
            true,
        )?;
        for key in ["update_nodes", "update_shapes"] {
            for (ix, item) in list(args, key).iter().enumerate() {
                let asks = asks_of(item, &format!("{key}[{ix}]"))?;
                if let Some(id) = item.get("id").and_then(Value::as_str) {
                    // By the id as the note writes it, so an id in capitals
                    // or without hyphens is still the same box.
                    let id = id.trim();
                    let key = BoxId::parse_str(id)
                        .map(|id| id.to_string())
                        .or_else(|| ShapeId::parse_str(id).map(|id| id.to_string()))
                        .unwrap_or_else(|| id.to_owned());
                    wanted.updates.insert(key, asks);
                }
            }
        }
        Ok(wanted)
    }

    fn of(
        args: LayoutArgs,
        lists: &Value,
        [nodes, shapes, edges]: [&str; 3],
        prefix: &str,
        edit: bool,
    ) -> Result<Wanted, String> {
        let each = |key: &str| -> Result<Vec<Asks>, String> {
            list(lists, key)
                .iter()
                .enumerate()
                .map(|(ix, item)| asks_of(item, &format!("{prefix}{key}[{ix}]")))
                .collect()
        };
        let given = gives_place(list(lists, nodes)) || gives_place(list(lists, shapes));
        // A call that places nothing by hand is laid out; in edit_canvas,
        // asking for relayout or pinned is too.
        let auto = args.layout.unwrap_or(!given) || (edit && args.asks_relayout());
        Ok(Wanted {
            auto,
            nodes: each(nodes)?,
            shapes: each(shapes)?,
            edge_sides: list(lists, edges)
                .iter()
                .map(|edge| (edge.get("fromSide").is_some(), edge.get("toSide").is_some()))
                .collect(),
            updates: HashMap::new(),
            args,
        })
    }

    /// Whether the layout has anything to do.
    pub(super) fn runs(&self) -> bool {
        let rel = self
            .nodes
            .iter()
            .chain(&self.shapes)
            .chain(self.updates.values())
            .any(|asks| asks.rel.is_some());
        let adds = !(self.nodes.is_empty() && self.shapes.is_empty());
        rel || (self.auto && (adds || self.args.asks_relayout()))
    }
}

/// The warning for a locked box or shape the call would have moved.
pub(super) fn locked_warning(name: String) -> String {
    format!("{name:?} is locked in Flumen, so it stayed where it is")
}

/// Refuses a layout of more than `MAX_ITEMS` boxes and shapes or
/// `MAX_LINES` lines.
pub(super) fn too_many(items: usize, lines: usize) -> Result<(), String> {
    match items > MAX_ITEMS || lines > MAX_LINES {
        false => Ok(()),
        true => Err(format!(
            "layout: automatic layout takes at most {MAX_ITEMS} boxes and shapes and {MAX_LINES} lines, and this would be {items} and {lines}; give x and y with layout \"manual\", or split the diagram"
        )),
    }
}

/// A call applied to a scratch copy, for the sizes and ids it gives.
pub(super) struct DryRun {
    doc: Document,
    heights: HashMap<BoxId, f32>,
    /// How wide and tall each labelled line's label shows.
    labels: HashMap<ConnectionId, (f32, f32)>,
    nodes: Vec<BoxId>,
    shapes: Vec<ShapeId>,
    edges: Vec<ConnectionId>,
}

/// The size of every line label in `doc`, as the editor shows it.
fn label_sizes(doc: &Document, wts: &WindowTextSystem) -> HashMap<ConnectionId, (f32, f32)> {
    doc.connections()
        .filter_map(|line| Some((line.id(), line_label_size(line.label(), wts)?)))
        .collect()
}

fn scratch_tag() -> flumen_model::TagName {
    parse_allowlist_tag("ai").expect("\"ai\" is a tag name")
}

/// A note card's note, named by its path, as a scratch run takes it: a
/// card the same size, showing a note that is never looked up, since only
/// the real call looks notes up, as its scope allows.
fn stand_in(card: &mut Option<flumen_model::NodeCard>) {
    if let Some(flumen_model::NodeCard::Named(path)) = card {
        let title = std::mem::take(path);
        *card = Some(flumen_model::NodeCard::Note {
            target: SpaceId::INBOX,
            title,
        });
    }
}

/// `create_canvas`'s spec on a scratch library. `None` when it is
/// refused; the real call then says why.
pub(super) fn dry_create(
    spec: &CanvasSpec,
    wts: &WindowTextSystem,
    now: Timestamp,
) -> Result<Option<DryRun>, String> {
    too_many(spec.nodes.len() + spec.shapes.len(), spec.edges.len())?;
    Ok(dry_create_unchecked(spec, wts, now))
}

fn dry_create_unchecked(
    spec: &CanvasSpec,
    wts: &WindowTextSystem,
    now: Timestamp,
) -> Option<DryRun> {
    let mut scratch = Library::open(Snapshot::default(), Vec::<Vec<Change>>::new(), now);
    let measure = |doc: &Document, id: BoxId| measure_box(doc, id, wts);
    let mut spec = spec.clone();
    for node in &mut spec.nodes {
        stand_in(&mut node.card);
    }
    let made = scratch
        .create_ai_canvas(None, spec, "ai", &[], &measure, now)
        .ok()?;
    let doc = scratch.document(made.space_id)?.clone();
    Some(DryRun {
        heights: box_heights(&doc, wts),
        labels: label_sizes(&doc, wts),
        doc,
        nodes: made.node_ids.iter().map(|(_, id)| *id).collect(),
        shapes: made.shape_ids.iter().map(|(_, id)| *id).collect(),
        edges: made.edge_ids.iter().map(|(_, id)| *id).collect(),
    })
}

/// `edit_canvas`'s ops on a scratch copy of `note`.
pub(super) fn dry_edit(
    lib: &AppLibrary,
    note: SpaceId,
    scope: &AiScope,
    ops: &CanvasOps,
    wts: &WindowTextSystem,
    now: Timestamp,
) -> Result<Option<DryRun>, String> {
    let Some(doc) = lib.document(note) else {
        return Ok(None);
    };
    too_many(
        doc.boxes().len() + doc.shapes().len() + ops.add_nodes.len() + ops.add_shapes.len(),
        doc.connections().len() + ops.add_edges.len(),
    )?;
    Ok(dry_edit_unchecked(lib, note, scope, ops, wts, now))
}

/// The dry run works on the note as the caller read it, a link to a note
/// it can't see masked, so nothing it measures or says names that note.
fn dry_edit_unchecked(
    lib: &AppLibrary,
    note: SpaceId,
    scope: &AiScope,
    ops: &CanvasOps,
    wts: &WindowTextSystem,
    now: Timestamp,
) -> Option<DryRun> {
    let space = lib.space(note)?.clone();
    let real = lib.document(note)?;
    let hidden = |id| lib.ai_hidden_title(id, scope);
    let doc = real.hiding_links(&hidden).unwrap_or_else(|| real.clone());
    let snapshot = Snapshot {
        spaces: vec![space],
        ..Snapshot::default()
    };
    let mut scratch = Library::open(snapshot, Vec::<Vec<Change>>::new(), now);
    scratch.attach_document(doc, now);
    scratch.tag_space(note, &scratch_tag(), now).ok()?;
    let measure = |doc: &Document, id: BoxId| measure_box(doc, id, wts);
    let mut ops = ops.clone();
    for node in &mut ops.add_nodes {
        stand_in(&mut node.card);
    }
    for node in &mut ops.update_nodes {
        stand_in(&mut node.card);
    }
    let updated = scratch
        .apply_ai_canvas_ops(note, "ai", None, ops, &measure, now)
        .ok()?;
    let doc = scratch.document(note)?.clone();
    Some(DryRun {
        heights: box_heights(&doc, wts),
        labels: label_sizes(&doc, wts),
        doc,
        nodes: updated.added_nodes.iter().map(|(_, id)| *id).collect(),
        shapes: updated.added_shapes.iter().map(|(_, id)| *id).collect(),
        edges: updated.added_edges.iter().map(|(_, id)| *id).collect(),
    })
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Target {
    NewNode(usize),
    NewShape(usize),
    Box(BoxId),
    Shape(ShapeId),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum LineTarget {
    New(usize),
    Old(ConnectionId),
    /// A line between two items that stay: the layout keeps other lines
    /// off it, and it stays as it is.
    Stays,
}

struct Entry {
    target: Target,
    /// Where it is drawn now, top-left and size.
    rect: [f32; 4],
    /// How far a box's frame reaches past its stored origin, so the place
    /// the layout gives the frame is written back as the text's. Zero for
    /// a shape.
    pad: [f32; 2],
    moves: bool,
}

/// What a layout's result is written back with.
pub(super) struct Placing {
    entries: Vec<Entry>,
    lines: Vec<LineTarget>,
    /// Per line: whether its from and to sides are the call's own.
    kept_sides: Vec<(bool, bool)>,
}

/// The layout a call needs, from its dry run: the request for
/// `lay_out`, and how to write its result back. `Ok(None)` when nothing
/// moves.
pub(super) fn prepare(
    wanted: &Wanted,
    dry: &DryRun,
    ops: &CanvasOps,
    stayed: &mut Vec<String>,
) -> Result<Option<(LayoutRequest, Placing)>, String> {
    let doc = &dry.doc;
    let new_boxes: HashSet<BoxId> = dry.nodes.iter().copied().collect();
    let new_shapes: HashSet<ShapeId> = dry.shapes.iter().copied().collect();
    // A shape's label moves with its shape, so it is never laid out on its
    // own; naming it names the shape.
    let label_of: HashMap<BoxId, ShapeId> = doc
        .boxes()
        .filter_map(|tb| Some((tb.id(), labelled_shape(doc, tb.id())?)))
        .collect();

    let mut entries: Vec<Entry> = Vec::new();
    let mut rels: Vec<Option<Rel>> = Vec::new();
    let mut of_box: HashMap<BoxId, usize> = HashMap::new();
    let mut of_shape: HashMap<ShapeId, usize> = HashMap::new();
    // A box is laid out by its painted frame, as the overlap check counts
    // it; its height already holds the frame's padding.
    let box_rect = |id: BoxId| -> Option<[f32; 4]> {
        let tb = doc.textbox(id)?;
        let [x, y] = tb.origin();
        let [px, py] = doc.box_pad(id);
        let h = dry.heights.get(&id).copied().unwrap_or(40.);
        Some([x - px, y - py, tb.width() + 2. * px, h])
    };
    let shape_rect = |id: ShapeId| -> Option<[f32; 4]> {
        let shape = doc.shape(id)?;
        let origin = match shape.anchor() {
            InkAnchor::Canvas { origin } => origin,
            _ => return None,
        };
        let ([x, y], [w, h]) = (shape.at(), shape.size());
        Some([origin[0] + x, origin[1] + y, w, h])
    };
    let auto = wanted.auto;
    for (ix, id) in dry.nodes.iter().enumerate() {
        let asks = wanted.nodes.get(ix).cloned().unwrap_or_default();
        let Some(rect) = box_rect(*id) else { continue };
        of_box.insert(*id, entries.len());
        entries.push(Entry {
            target: Target::NewNode(ix),
            rect,
            pad: doc.box_pad(*id),
            moves: asks.rel.is_some() || (auto && !asks.placed),
        });
        rels.push(asks.rel);
    }
    for (ix, id) in dry.shapes.iter().enumerate() {
        let asks = wanted.shapes.get(ix).cloned().unwrap_or_default();
        let Some(rect) = shape_rect(*id) else {
            continue;
        };
        of_shape.insert(*id, entries.len());
        entries.push(Entry {
            target: Target::NewShape(ix),
            rect,
            pad: [0., 0.],
            moves: asks.rel.is_some() || (auto && !asks.placed),
        });
        rels.push(asks.rel);
    }

    // What `relayout` or `pinned` names, each as the box or shape it is.
    let named = |key: &str, ids: &[String]| -> Result<HashSet<Target>, String> {
        ids.iter()
            .map(|raw| {
                let found = BoxId::parse_str(raw)
                    .filter(|id| doc.textbox(*id).is_some() && !new_boxes.contains(id))
                    .map(|id| match label_of.get(&id) {
                        Some(shape) => Target::Shape(*shape),
                        None => Target::Box(id),
                    })
                    .or_else(|| {
                        ShapeId::parse_str(raw)
                            .filter(|id| doc.shape(*id).is_some() && !new_shapes.contains(id))
                            .map(Target::Shape)
                    });
                found.ok_or_else(|| {
                    format!(
                        "{key}: no box or shape in this note has the id {raw:?}; read the note for its ids"
                    )
                })
            })
            .collect()
    };
    let relayout = match &wanted.args.relayout {
        Some(ids) => Some(named("relayout", ids)?),
        None => None,
    };
    let pinned = match &wanted.args.pinned {
        Some(ids) => Some(named("pinned", ids)?),
        None => None,
    };
    let moved_by_list = |target: Target| match (&relayout, &pinned) {
        (Some(set), _) => set.contains(&target),
        (_, Some(set)) => !set.contains(&target),
        _ => false,
    };
    let update_asks = |id: String| wanted.updates.get(&id).cloned().unwrap_or_default();
    for tb in doc.boxes() {
        let id = tb.id();
        if new_boxes.contains(&id) || label_of.contains_key(&id) {
            continue;
        }
        let Some(rect) = box_rect(id) else { continue };
        let asks = update_asks(id.to_string());
        let mut moves = asks.rel.is_some() || (!asks.placed && moved_by_list(Target::Box(id)));
        // A locked box is pinned, whatever the call says.
        if moves && tb.locked() {
            moves = false;
            stayed.push(locked_warning(node_name(doc, id)));
        }
        of_box.insert(id, entries.len());
        entries.push(Entry {
            target: Target::Box(id),
            rect,
            pad: doc.box_pad(id),
            moves,
        });
        rels.push(asks.rel);
    }
    for shape in doc.shapes() {
        let id = shape.id();
        if new_shapes.contains(&id) {
            continue;
        }
        let Some(rect) = shape_rect(id) else { continue };
        let asks = update_asks(id.to_string());
        let mut moves = asks.rel.is_some() || (!asks.placed && moved_by_list(Target::Shape(id)));
        // A frame is the area behind what it holds, so it is neither laid
        // out (it would leave what it holds behind) nor in the way.
        if shape.kind().is_frame() {
            let named = asks.rel.is_some()
                || relayout
                    .as_ref()
                    .is_some_and(|set| set.contains(&Target::Shape(id)));
            if named {
                stayed.push(format!(
                    "{:?} is a frame, so it stayed where it is; move what it holds and then the frame",
                    shape_name(doc, id)
                ));
            }
            continue;
        }
        if moves && shape.locked() {
            moves = false;
            stayed.push(locked_warning(shape_name(doc, id)));
        }
        of_shape.insert(id, entries.len());
        entries.push(Entry {
            target: Target::Shape(id),
            rect,
            pad: [0., 0.],
            moves,
        });
        rels.push(asks.rel);
    }
    for (ix, label) in &label_of {
        if let Some(&at) = of_shape.get(label) {
            of_box.insert(*ix, at);
        }
    }

    // `below` and the rest name a key from the call, or an id in the note.
    let new_node_keys: HashMap<&str, usize> = ops
        .add_nodes
        .iter()
        .zip(&dry.nodes)
        .filter_map(|(spec, id)| Some((spec.key.as_deref()?, *of_box.get(id)?)))
        .collect();
    let new_shape_keys: HashMap<&str, usize> = ops
        .add_shapes
        .iter()
        .zip(&dry.shapes)
        .filter_map(|(spec, id)| Some((spec.key.as_deref()?, *of_shape.get(id)?)))
        .collect();
    let resolve = |raw: &str| -> Option<usize> {
        new_node_keys
            .get(raw)
            .or_else(|| new_shape_keys.get(raw))
            .copied()
            .or_else(|| BoxId::parse_str(raw).and_then(|id| of_box.get(&id).copied()))
            .or_else(|| ShapeId::parse_str(raw).and_then(|id| of_shape.get(&id).copied()))
    };
    let mut relative: Vec<Option<Relative>> = Vec::with_capacity(entries.len());
    for (at, rel) in rels.iter().enumerate() {
        let Some(rel) = rel else {
            relative.push(None);
            continue;
        };
        let of = resolve(&rel.of).ok_or_else(|| {
            format!(
                "{}: no box or shape {:?} in this call or this note; give a key from this call or an id from the note",
                rel.at, rel.of
            )
        })?;
        if of == at {
            return Err(format!("{}: a box can't be placed beside itself", rel.at));
        }
        relative.push(Some(Relative {
            beside: rel.beside,
            of: of.to_string(),
            gap: rel.gap,
        }));
    }

    if !entries.iter().any(|entry| entry.moves) {
        return Ok(None);
    }

    // The lines between what is laid out: every one with an end that moves
    // gets its sides from the layout. The others stay as they are, and the
    // layout keeps the new lines off them and their labels.
    let new_lines: HashMap<ConnectionId, usize> = dry
        .edges
        .iter()
        .enumerate()
        .map(|(ix, id)| (*id, ix))
        .collect();
    let end_of = |at: EndAt| -> Option<usize> {
        match at {
            EndAt::Box { textbox, .. } => of_box.get(&textbox).copied(),
            EndAt::Shape { shape, .. } => of_shape.get(&shape).copied(),
            EndAt::Free { .. } => None,
        }
    };
    let mut edges = Vec::new();
    let mut lines = Vec::new();
    let mut kept_sides = Vec::new();
    for line in doc.connections() {
        let (Some(from), Some(to)) = (end_of(line.from().at), end_of(line.to().at)) else {
            continue;
        };
        let target = match new_lines.get(&line.id()) {
            _ if !(entries[from].moves || entries[to].moves) => LineTarget::Stays,
            Some(ix) => LineTarget::New(*ix),
            None => LineTarget::Old(line.id()),
        };
        let kept = match target {
            LineTarget::Stays => (true, true),
            LineTarget::New(ix) => wanted.edge_sides.get(ix).copied().unwrap_or_default(),
            LineTarget::Old(id) => ops
                .update_edges
                .iter()
                .find(|upd| upd.id == id)
                .map(|upd| (upd.from_side.is_some(), upd.to_side.is_some()))
                .unwrap_or_default(),
        };
        kept_sides.push(kept);
        // The layout keeps other lines off the label, and works around a
        // side the call gave.
        let side_of = |at: EndAt| match at {
            EndAt::Box { side, .. } | EndAt::Shape { side, .. } => Some(side),
            EndAt::Free { .. } => None,
        };
        let mut edge = LayoutEdge::new(from.to_string(), to.to_string());
        edge.label = dry.labels.get(&line.id()).copied();
        edge.from_side = kept.0.then(|| side_of(line.from().at)).flatten();
        edge.to_side = kept.1.then(|| side_of(line.to().at)).flatten();
        edges.push(edge);
        lines.push(target);
    }

    too_many(entries.len(), edges.len())?;
    // The layout checks line against line only up to a limit. Past it, the
    // lines that stay are left out, so the ones that move still get checked
    // when they alone are few enough.
    if edges.len() > CHECKED_LINES {
        let moving: Vec<bool> = lines
            .iter()
            .map(|line| *line != LineTarget::Stays)
            .collect();
        let mut each = moving.iter();
        edges.retain(|_| each.next().copied().unwrap_or(true));
        let mut each = moving.iter();
        kept_sides.retain(|_| each.next().copied().unwrap_or(true));
        lines.retain(|line| *line != LineTarget::Stays);
    }

    let nodes = entries
        .iter()
        .zip(relative)
        .enumerate()
        .map(|(ix, (entry, relative))| {
            let [x, y, w, h] = entry.rect;
            let mut node = LayoutNode::new(ix.to_string(), w, h);
            if !entry.moves {
                node.pinned = Some((x, y));
            }
            node.relative = relative;
            node
        })
        .collect();
    let request = LayoutRequest::new(nodes, edges, wanted.args.direction);
    Ok(Some((
        request,
        Placing {
            entries,
            lines,
            kept_sides,
        },
    )))
}

/// Writes a layout's places and line sides into `ops`, as moves of the
/// boxes and shapes it laid out and sides of the lines between them.
pub(super) fn place(ops: &mut CanvasOps, placing: &Placing, result: &LayoutResult) {
    let entries = &placing.entries;
    let mut at: Vec<[f32; 2]> = entries.iter().map(|e| [e.rect[0], e.rect[1]]).collect();
    for (key, x, y) in &result.positions {
        if let Some(ix) = key.parse::<usize>().ok().filter(|ix| *ix < at.len())
            && x.is_finite()
            && y.is_finite()
        {
            at[ix] = [*x, *y];
        }
    }
    // With nothing pinned the drawing starts at (0, 0); a note space laid
    // out again whole stays where it was.
    if entries.iter().all(|e| e.moves) {
        let was = entries
            .iter()
            .filter(|e| matches!(e.target, Target::Box(_) | Target::Shape(_)))
            .map(|e| [e.rect[0], e.rect[1]])
            .reduce(|a, b| [a[0].min(b[0]), a[1].min(b[1])]);
        let now = at
            .iter()
            .copied()
            .reduce(|a, b| [a[0].min(b[0]), a[1].min(b[1])]);
        if let (Some(was), Some(now)) = (was, now) {
            let shift = [was[0] - now[0], was[1] - now[1]];
            for p in &mut at {
                *p = [p[0] + shift[0], p[1] + shift[1]];
            }
        }
    }
    for (entry, [x, y]) in entries.iter().zip(at) {
        if !entry.moves {
            continue;
        }
        match entry.target {
            Target::NewNode(ix) => {
                if let Some(spec) = ops.add_nodes.get_mut(ix) {
                    (spec.x, spec.y) = (x + entry.pad[0], y + entry.pad[1]);
                }
            }
            Target::NewShape(ix) => {
                if let Some(spec) = ops.add_shapes.get_mut(ix) {
                    (spec.x, spec.y) = (x, y);
                }
            }
            Target::Box(id) => {
                let (x, y) = (Some(x + entry.pad[0]), Some(y + entry.pad[1]));
                match ops.update_nodes.iter_mut().find(|upd| upd.id == id) {
                    Some(upd) => (upd.x, upd.y) = (x, y),
                    None => ops.update_nodes.push(CanvasNodeUpdate {
                        id,
                        x,
                        y,
                        width: None,
                        height: None,
                        border: None,
                        markdown: None,
                        layer: None,
                        alt: None,
                        fill: None,
                        card: None,
                    }),
                }
            }
            Target::Shape(id) => match ops.update_shapes.iter_mut().find(|upd| upd.id == id) {
                Some(upd) => (upd.x, upd.y) = (Some(x), Some(y)),
                None => ops.update_shapes.push(CanvasShapeUpdate {
                    id,
                    x: Some(x),
                    y: Some(y),
                    width: None,
                    height: None,
                    angle: None,
                    look: None,
                    layer: None,
                    label: None,
                    title: None,
                }),
            },
        }
    }
    for &(ix, from, to) in &result.sides {
        let (Some(line), Some(&(keep_from, keep_to))) =
            (placing.lines.get(ix), placing.kept_sides.get(ix))
        else {
            continue;
        };
        match *line {
            LineTarget::Stays => {}
            LineTarget::New(ix) => {
                if let Some(spec) = ops.add_edges.get_mut(ix) {
                    if !keep_from {
                        set_side(&mut spec.from, from);
                    }
                    if !keep_to {
                        set_side(&mut spec.to, to);
                    }
                }
            }
            LineTarget::Old(id) => {
                let (from, to) = ((!keep_from).then_some(from), (!keep_to).then_some(to));
                match ops.update_edges.iter_mut().find(|upd| upd.id == id) {
                    Some(upd) => {
                        upd.from_side = upd.from_side.or(from);
                        upd.to_side = upd.to_side.or(to);
                    }
                    None => ops.update_edges.push(CanvasEdgeUpdate {
                        id,
                        label: None,
                        tint: None,
                        from_head: None,
                        to_head: None,
                        line: None,
                        from: None,
                        to: None,
                        from_side: from,
                        to_side: to,
                        look: None,
                        layer: None,
                    }),
                }
            }
        }
    }
}

/// Lays out `ops` as `wanted` asks, from the call's dry run, off the UI
/// thread. Gives a warning for each locked item it left in place.
pub(super) async fn lay_out_ops<H: Host>(
    host: &mut H,
    wanted: &Wanted,
    dry: Option<DryRun>,
    ops: &mut CanvasOps,
) -> Result<Vec<String>, String> {
    let mut stayed = Vec::new();
    let Some(dry) = dry else { return Ok(stayed) };
    grown_shapes(ops, &dry);
    let Some((request, placing)) = prepare(wanted, &dry, ops, &mut stayed)? else {
        return Ok(stayed);
    };
    let result = host.offload(move || lay_out(&request)).await;
    place(ops, &placing, &result);
    Ok(stayed)
}

/// Each new shape at the size and place the dry run gave it: a shape grows
/// around its middle to fit its label, so the call makes it that big where
/// the dry run put it, and the layout places it at that size.
fn grown_shapes(ops: &mut CanvasOps, dry: &DryRun) {
    for (spec, id) in ops.add_shapes.iter_mut().zip(&dry.shapes) {
        let Some(shape) = dry.doc.shape(*id) else {
            continue;
        };
        let origin = match shape.anchor() {
            InkAnchor::Canvas { origin } => origin,
            _ => [0., 0.],
        };
        let ([x, y], [w, h]) = (shape.at(), shape.size());
        if (w - spec.width).abs() > 0.01 || (h - spec.height).abs() > 0.01 {
            (spec.x, spec.y) = (origin[0] + x, origin[1] + y);
            (spec.width, spec.height) = (w, h);
        }
    }
}

/// `reply` with a picture of `note` after it, as `view` draws it, for
/// `render: true`.
pub(super) async fn with_picture<H: Host>(
    host: &mut H,
    call: &Call,
    note: SpaceId,
    mut reply: Vec<Value>,
) -> Vec<Value> {
    match super::view::view(host, call, &json!({ "note": note.to_string() })).await {
        Ok(parts) => reply.extend(parts.into_iter().filter(|part| part["type"] == "image")),
        Err(why) => reply.push(json!({ "type": "text", "text": format!("render: {why}") })),
    }
    reply
}

fn set_side(end: &mut CanvasEdgeEndSpec, to: BoxSide) {
    if let CanvasEdgeEndSpec::Target { side, .. } = end {
        *side = to;
    }
}

/// `CanvasSpec` as the adds of `CanvasOps`, so one code path places both
/// tools' items.
pub(super) fn spec_as_ops(spec: CanvasSpec) -> CanvasOps {
    CanvasOps {
        add_nodes: spec.nodes,
        add_shapes: spec.shapes,
        add_edges: spec.edges,
        ..CanvasOps::default()
    }
}

pub(super) fn ops_as_spec(ops: CanvasOps) -> CanvasSpec {
    CanvasSpec {
        nodes: ops.add_nodes,
        shapes: ops.add_shapes,
        edges: ops.add_edges,
    }
}
