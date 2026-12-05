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
//! layout goes around it: boxes, shapes, frames, and pen strokes alike.
//!
//! An edit that only adds or places boxes beside others gives the layout
//! what is near them, and the rest of a big note space only as places to
//! keep clear of, so it costs the same at any size. Only a relayout
//! (`relayout` or `pinned`) is held to `MAX_ITEMS` and `MAX_LINES`.
//!
//! Where a call placed an item beside another (`below` and the rest) is
//! kept beside the database, so a later relayout of that item places it
//! beside the same one again.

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
use crate::editor::{box_sizes, line_label_size, measure_box};
use crate::mcp::canvas_json::{labelled_shape, node_name, shape_name};
use crate::shell::AppLibrary;

/// The most boxes and shapes one layout takes, pinned ones included, and
/// the most lines. Beyond them it is slow even off the UI thread (500
/// boxes and 10,000 lines take seconds), so the call is refused instead.
pub(super) const MAX_ITEMS: usize = 600;
pub(super) const MAX_LINES: usize = 3000;

/// Past this many boxes and shapes, an edit that lays nothing out again
/// gives the layout only what is near what it places (see `near_only`).
const LOCAL_FROM: usize = 200;
/// The most boxes and shapes such an edit gives the layout, what it places
/// and what that hangs from included when they are more.
const LOCAL_KEEP: usize = 200;
/// How far around what a local edit's items hang from the layout looks for
/// boxes to route their lines around.
const LOCAL_REACH: f32 = 1200.;
/// The room a frame's title takes above it, kept clear with the frame.
const FRAME_TITLE_ROOM: f32 = 32.;
/// How far a frame placed around what a call adds reaches past it.
const FRAME_PAD: f32 = 40.;
/// Pen strokes count as obstacles merged into squares this big, so a note
/// full of ink costs no more than one with a few strokes.
const INK_CELL: f32 = 200.;
/// The narrowest the layout makes a new box given no width. Narrower,
/// boxes in a layer sit so close that their lines cross more often.
const NARROWEST: f32 = flumen_model::TextBox::NEW_WIDTH / 2.;
/// The file under the data folder that keeps where calls placed items
/// beside others, as `keys::FILE` keeps their keys.
pub(super) const PLACES_FILE: &str = "diagram-places.json";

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
    /// It gives a width.
    sized: bool,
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
    let sized = item.get("width").is_some_and(Value::is_number);
    Ok(Asks { placed, sized, rel })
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
    /// How wide each box's widest row of text runs.
    widest: HashMap<BoxId, f32>,
    /// The widths the layout narrows new boxes to (see `narrowed`).
    narrow: HashMap<BoxId, f32>,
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
    let (heights, widest) = box_sizes(&doc, wts);
    Some(DryRun {
        heights,
        widest,
        narrow: HashMap::new(),
        labels: label_sizes(&doc, wts),
        doc,
        nodes: made.node_ids.iter().map(|(_, id)| *id).collect(),
        shapes: made.shape_ids.iter().map(|(_, id)| *id).collect(),
        edges: made.edge_ids.iter().map(|(_, id)| *id).collect(),
    })
}

/// `edit_canvas`'s ops on a scratch copy of `note`. A relayout of a note
/// too big to lay out is refused before the copy is made; an edit that
/// lays nothing out again works at any size.
pub(super) fn dry_edit(
    lib: &AppLibrary,
    note: SpaceId,
    scope: &AiScope,
    wanted: &Wanted,
    ops: &CanvasOps,
    wts: &WindowTextSystem,
    now: Timestamp,
) -> Result<Option<DryRun>, String> {
    let Some(doc) = lib.document(note) else {
        return Ok(None);
    };
    if wanted.args.asks_relayout() {
        too_many(
            doc.boxes().len() + doc.shapes().len() + ops.add_nodes.len() + ops.add_shapes.len(),
            doc.connections().len() + ops.add_edges.len(),
        )?;
    }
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
    let (heights, widest) = box_sizes(&doc, wts);
    Some(DryRun {
        heights,
        widest,
        narrow: HashMap::new(),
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

/// Where a call placed an item: beside another (which side, of what, and
/// the gap), or `None` by x and y.
type PlacedBeside<T> = Option<(Beside, T, Option<f32>)>;

/// Where an item was placed beside another, as the places file keeps it
/// for a note: item id to placement.
type Kept = HashMap<String, Rel>;

/// The frame an item is placed beside.
#[derive(Clone, Copy)]
enum FrameAt {
    /// The new frame the layout puts around the rest (`Placing::frame`).
    New,
    /// A frame there already, where it is drawn: x, y, width, height.
    There([f32; 4]),
}

/// An item placed beside a frame: its entry, the frame, the side, and the
/// gap.
struct BesideFrame {
    at: usize,
    frame: FrameAt,
    beside: Beside,
    gap: Option<f32>,
}

/// What a layout's result is written back with.
pub(super) struct Placing {
    entries: Vec<Entry>,
    lines: Vec<LineTarget>,
    /// Per line: whether its from and to sides are the call's own.
    kept_sides: Vec<(bool, bool)>,
    /// A new frame the call adds with no place, laid out around the rest
    /// of what the call adds: its index in `add_shapes`.
    frame: Option<usize>,
    /// Each entry the call placed beside another, with what it is beside
    /// and the gap, and each it placed by x and y (`None`), for
    /// `remember`.
    places: Vec<(usize, PlacedBeside<Target>)>,
    /// Each entry placed beside a frame, `frame` or one there: it goes
    /// there once the rest is laid out, with what is placed beside it, and
    /// `frame` doesn't go around them.
    beside_frame: Vec<BesideFrame>,
    /// Per entry: the entry the layout placed it beside.
    hangs_from: Vec<Option<usize>>,
    /// What the layout kept clear of, to keep clear of again when the
    /// whole drawing is shifted back to where it was.
    obstacles: Vec<[f32; 4]>,
    /// Frames in `obstacles` (as x, y, width, height, without title room)
    /// that hold a frame something is placed beside.
    outer_frames: Vec<[f32; 4]>,
}

/// What `lay_out_ops` did: a warning for each locked item it left in
/// place, and the placements to keep for a later relayout (`remember`).
#[derive(Default)]
pub(super) struct Laid {
    pub stayed: Vec<String>,
    places: Vec<(Target, PlacedBeside<Target>)>,
}

impl Laid {
    /// Forgets where an earlier call placed each box and shape `wanted`
    /// updates with x and y and no place beside another, whether the
    /// layout ran or not (`layout: "manual"` included).
    pub(super) fn forget_placed(&mut self, wanted: &Wanted) {
        for (id, asks) in &wanted.updates {
            if !asks.placed || asks.rel.is_some() {
                continue;
            }
            let target = BoxId::parse_str(id)
                .map(Target::Box)
                .or_else(|| ShapeId::parse_str(id).map(Target::Shape));
            if let Some(target) = target {
                self.places.push((target, None));
            }
        }
    }
}

/// The layout a call needs, from its dry run: the request for
/// `lay_out`, and how to write its result back. `Ok(None)` when nothing
/// moves. `kept` is where earlier calls placed the note's items beside
/// others.
fn prepare(
    wanted: &Wanted,
    dry: &DryRun,
    ops: &CanvasOps,
    kept: &Kept,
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
    // Per entry: whether its placement beside another came from an earlier
    // call, so an anchor gone since leaves it free instead of refusing.
    let mut from_kept: Vec<bool> = Vec::new();
    // Per entry: whether the call gave it both x and y.
    let mut given: Vec<bool> = Vec::new();
    let mut of_box: HashMap<BoxId, usize> = HashMap::new();
    let mut of_shape: HashMap<ShapeId, usize> = HashMap::new();
    // A box is laid out by its painted frame, as the overlap check counts
    // it; its height already holds the frame's padding.
    let box_rect = |id: BoxId| -> Option<[f32; 4]> {
        let tb = doc.textbox(id)?;
        let [x, y] = tb.origin();
        let [px, py] = doc.box_pad(id);
        let h = dry.heights.get(&id).copied().unwrap_or(40.);
        let w = dry.narrow.get(&id).copied().unwrap_or(tb.width());
        Some([x - px, y - py, w + 2. * px, h])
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
    let lays_out = |asks: &Asks| asks.rel.is_some() || (auto && !asks.placed);
    for (ix, id) in dry.nodes.iter().enumerate() {
        let asks = wanted.nodes.get(ix).cloned().unwrap_or_default();
        let Some(rect) = box_rect(*id) else { continue };
        of_box.insert(*id, entries.len());
        entries.push(Entry {
            target: Target::NewNode(ix),
            rect,
            pad: doc.box_pad(*id),
            moves: lays_out(&asks),
        });
        given.push(asks.placed);
        rels.push(asks.rel);
        from_kept.push(false);
    }
    // One new frame with no place, beside other new items the call lays
    // out, is laid out around them: a frame is the area behind what it
    // holds. With more than one, which holds what can't be told, so each
    // is laid out as a box.
    let new_frames: Vec<usize> = dry
        .shapes
        .iter()
        .enumerate()
        .filter(|(ix, id)| {
            let asks = wanted.shapes.get(*ix).cloned().unwrap_or_default();
            asks.rel.is_none()
                && lays_out(&asks)
                && doc.shape(**id).is_some_and(|shape| shape.kind().is_frame())
        })
        .map(|(ix, _)| ix)
        .collect();
    let others_laid = entries.iter().filter(|entry| entry.moves).count()
        + dry
            .shapes
            .iter()
            .enumerate()
            .filter(|(ix, _)| {
                !new_frames.contains(ix)
                    && lays_out(&wanted.shapes.get(*ix).cloned().unwrap_or_default())
            })
            .count();
    // Each other new item laid out: its key, and the key it is placed
    // beside.
    let asks_of = |list: &[Asks], ix: usize| list.get(ix).cloned().unwrap_or_default();
    let laid_new: Vec<(Option<&str>, Option<String>)> = ops
        .add_nodes
        .iter()
        .enumerate()
        .map(|(ix, spec)| (spec.key.as_deref(), asks_of(&wanted.nodes, ix)))
        .chain(
            ops.add_shapes
                .iter()
                .enumerate()
                .filter(|(ix, _)| !new_frames.contains(ix))
                .map(|(ix, spec)| (spec.key.as_deref(), asks_of(&wanted.shapes, ix))),
        )
        .filter(|(_, asks)| lays_out(asks))
        .map(|(key, asks)| (key, asks.rel.map(|rel| rel.of)))
        .collect();
    // What hangs from the frame or from a frame there already, beside it
    // or beside what is beside it, goes beside that frame, not inside the
    // new one. When nothing else is left, the new frame has nothing to go
    // around: it is laid out as a box.
    let frame_there_id = |raw: &str| {
        ShapeId::parse_str(raw)
            .filter(|id| !new_shapes.contains(id))
            .and_then(|id| doc.shape(id))
            .is_some_and(|shape| shape.kind().is_frame())
    };
    let holds_something = |ix: usize| -> bool {
        let key = ops.add_shapes.get(ix).and_then(|spec| spec.key.as_deref());
        let root = |of: &str| Some(of) == key || frame_there_id(of);
        let mut hung: HashSet<&str> = HashSet::new();
        loop {
            let before = hung.len();
            for (own, of) in &laid_new {
                if let (Some(own), Some(of)) = (own, of)
                    && (root(of) || hung.contains(of.as_str()))
                {
                    hung.insert(own);
                }
            }
            if hung.len() == before {
                break;
            }
        }
        laid_new.iter().any(|(_, of)| {
            !of.as_deref()
                .is_some_and(|of| root(of) || hung.contains(of))
        })
    };
    let frame = match new_frames.as_slice() {
        [one] if others_laid > 0 && holds_something(*one) => Some(*one),
        _ => None,
    };
    for (ix, id) in dry.shapes.iter().enumerate() {
        if frame == Some(ix) {
            continue;
        }
        let asks = wanted.shapes.get(ix).cloned().unwrap_or_default();
        let Some(rect) = shape_rect(*id) else {
            continue;
        };
        of_shape.insert(*id, entries.len());
        entries.push(Entry {
            target: Target::NewShape(ix),
            rect,
            pad: [0., 0.],
            moves: lays_out(&asks),
        });
        given.push(asks.placed);
        rels.push(asks.rel);
        from_kept.push(false);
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
    // An item laid out again without a place of its own in the call goes
    // beside the one an earlier call placed it beside.
    let kept_rel = |id: String, asks: &Asks, by_list: bool| -> Option<Rel> {
        (asks.rel.is_none() && !asks.placed && by_list)
            .then(|| kept.get(&id).cloned())
            .flatten()
    };
    for tb in doc.boxes() {
        let id = tb.id();
        if new_boxes.contains(&id) || label_of.contains_key(&id) {
            continue;
        }
        let Some(rect) = box_rect(id) else { continue };
        let asks = update_asks(id.to_string());
        let by_list = moved_by_list(Target::Box(id));
        let mut moves = asks.rel.is_some() || (!asks.placed && by_list);
        // A locked box is pinned, whatever the call says.
        if moves && tb.locked() {
            moves = false;
            stayed.push(locked_warning(node_name(doc, id)));
        }
        let old = kept_rel(id.to_string(), &asks, by_list);
        of_box.insert(id, entries.len());
        entries.push(Entry {
            target: Target::Box(id),
            rect,
            pad: doc.box_pad(id),
            moves,
        });
        given.push(asks.placed);
        from_kept.push(old.is_some());
        rels.push(asks.rel.or(old));
    }
    // Frames there already: not laid out, since a frame would leave what it
    // holds behind, but kept clear of, title and all, unless they hold
    // something that moves.
    let mut frames: Vec<(ShapeId, [f32; 4])> = Vec::new();
    for shape in doc.shapes() {
        let id = shape.id();
        if new_shapes.contains(&id) {
            continue;
        }
        let Some(rect) = shape_rect(id) else { continue };
        let asks = update_asks(id.to_string());
        let by_list = moved_by_list(Target::Shape(id));
        let mut moves = asks.rel.is_some() || (!asks.placed && by_list);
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
            frames.push((id, rect));
            continue;
        }
        if moves && shape.locked() {
            moves = false;
            stayed.push(locked_warning(shape_name(doc, id)));
        }
        let old = kept_rel(id.to_string(), &asks, by_list);
        of_shape.insert(id, entries.len());
        entries.push(Entry {
            target: Target::Shape(id),
            rect,
            pad: [0., 0.],
            moves,
        });
        given.push(asks.placed);
        from_kept.push(old.is_some());
        rels.push(asks.rel.or(old));
    }
    // A frame there that the call places something beside is not given to
    // the layout, which would keep what it holds out of it: what is beside
    // it goes there once the rest is laid out.
    let frame_there = |raw: &str| {
        let id = ShapeId::parse_str(raw)?;
        frames.iter().find(|(frame, _)| *frame == id).copied()
    };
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
    // The new frame laid out around the rest, by its key: what is placed
    // beside it goes there once the frame is.
    let frame_key = frame.and_then(|ix| ops.add_shapes.get(ix)?.key.as_deref());
    let mut beside_frame = Vec::new();
    let mut relative: Vec<Option<Relative>> = Vec::with_capacity(entries.len());
    let mut places = Vec::new();
    for (at, rel) in rels.iter().enumerate() {
        let Some(rel) = rel else {
            if given[at] {
                places.push((at, None));
            }
            relative.push(None);
            continue;
        };
        let anchor_frame = match frame {
            Some(ix) if frame_key == Some(rel.of.as_str()) => {
                Some((Target::NewShape(ix), FrameAt::New))
            }
            _ => frame_there(&rel.of).map(|(id, rect)| (Target::Shape(id), FrameAt::There(rect))),
        };
        if let Some((target, frame_at)) = anchor_frame {
            if entries[at].moves {
                beside_frame.push(BesideFrame {
                    at,
                    frame: frame_at,
                    beside: rel.beside,
                    gap: rel.gap,
                });
                if !from_kept[at] {
                    places.push((at, Some((rel.beside, target, rel.gap))));
                }
            }
            relative.push(None);
            continue;
        }
        let of = match (resolve(&rel.of), from_kept[at]) {
            (Some(of), _) if of != at => of,
            // What an earlier call placed it beside is gone.
            (_, true) => {
                relative.push(None);
                continue;
            }
            (Some(_), false) => {
                return Err(format!("{}: a box can't be placed beside itself", rel.at));
            }
            (None, false) => {
                return Err(format!(
                    "{}: no box or shape {:?} in this call or this note; give a key from this call or an id from the note",
                    rel.at, rel.of
                ));
            }
        };
        if !from_kept[at] && entries[at].moves {
            places.push((at, Some((rel.beside, entries[of].target, rel.gap))));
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
    let mut ends = Vec::new();
    // The lines there first, then the call's in the order it gives them:
    // ids made in the same moment sort by chance, and the same call must
    // be laid out the same way every time.
    let mut ordered: Vec<_> = doc.connections().collect();
    ordered.sort_by_key(|line| new_lines.get(&line.id()).map_or((0, 0), |ix| (1, *ix)));
    for line in ordered {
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
        ends.push((from, to));
    }

    // Frames, unless they hold something that moves or what something
    // that moves is placed beside, and pen strokes on the canvas are in
    // the way of what is laid out.
    let moving: Vec<[f32; 4]> = entries
        .iter()
        .filter(|entry| entry.moves && matches!(entry.target, Target::Box(_) | Target::Shape(_)))
        .map(|entry| entry.rect)
        .collect();
    let anchors: Vec<(Target, [f32; 4])> = relative
        .iter()
        .zip(&entries)
        .filter(|(_, entry)| entry.moves)
        .filter_map(|(rel, _)| rel.as_ref()?.of.parse::<usize>().ok())
        .filter_map(|of| entries.get(of))
        // A new item has no place yet, so it can't be in a frame.
        .filter(|entry| matches!(entry.target, Target::Box(_) | Target::Shape(_)))
        .map(|entry| (entry.target, entry.rect))
        .collect();
    let inside = |[mx, my, mw, mh]: [f32; 4], [x, y, w, h]: [f32; 4]| {
        mx >= x && my >= y && mx + mw <= x + w && my + mh <= y + h
    };
    let in_the_way: Vec<[f32; 4]> = frames
        .iter()
        .filter(|(id, rect)| {
            !moving.iter().any(|m| inside(*m, *rect))
                && !anchors
                    .iter()
                    .any(|(target, a)| *target != Target::Shape(*id) && inside(*a, *rect))
        })
        .map(|(_, rect)| *rect)
        .collect();
    // A frame something is placed beside, inside another frame: what goes
    // beside the inner one may go inside the outer one, so `place_beside_frames`
    // leaves the outer one out while what it places fits in it.
    let outer_frames: Vec<[f32; 4]> = in_the_way
        .iter()
        .filter(|rect| {
            beside_frame.iter().any(|item| match item.frame {
                FrameAt::There(inner) => !same_rect(inner, **rect) && inside(inner, **rect),
                FrameAt::New => false,
            })
        })
        .copied()
        .collect();
    let mut obstacles: Vec<[f32; 4]> = in_the_way.iter().copied().map(frame_obstacle).collect();
    obstacles.extend(ink_in_the_way(doc));

    // A local edit on a big note space lays out only what is near it; the
    // rest is kept clear of.
    let keep = match !wanted.args.asks_relayout() && entries.len() > LOCAL_FROM {
        true => near_only(&entries, &relative, &ends),
        false => vec![true; entries.len()],
    };
    obstacles.extend(
        entries
            .iter()
            .zip(&keep)
            .filter(|(_, keep)| !**keep)
            .map(|(entry, _)| entry.rect),
    );
    let joined: Vec<bool> = ends.iter().map(|&(a, b)| keep[a] && keep[b]).collect();
    retain_by(&mut edges, &joined);
    retain_by(&mut lines, &joined);
    retain_by(&mut kept_sides, &joined);

    too_many(keep.iter().filter(|keep| **keep).count(), edges.len())?;
    // The layout checks line against line only up to a limit. Past it, the
    // lines that stay are left out, so the ones that move still get checked
    // when they alone are few enough.
    if edges.len() > CHECKED_LINES {
        let moving: Vec<bool> = lines
            .iter()
            .map(|line| *line != LineTarget::Stays)
            .collect();
        retain_by(&mut edges, &moving);
        retain_by(&mut kept_sides, &moving);
        lines.retain(|line| *line != LineTarget::Stays);
    }

    let hangs_from: Vec<Option<usize>> = relative
        .iter()
        .map(|rel| rel.as_ref()?.of.parse().ok())
        .collect();
    let nodes = entries
        .iter()
        .zip(relative)
        .enumerate()
        .filter(|(ix, _)| keep[*ix])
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
    let mut request = LayoutRequest::new(nodes, edges, wanted.args.direction);
    // When everything moves, the drawing is packed as if alone, so frames
    // and ink don't spread it out, and `place` moves it clear of them once
    // it is back where it was.
    if entries.iter().any(|entry| !entry.moves) {
        request.obstacles = obstacles.clone();
    }
    Ok(Some((
        request,
        Placing {
            entries,
            lines,
            kept_sides,
            frame,
            places,
            beside_frame,
            hangs_from,
            obstacles,
            outer_frames,
        },
    )))
}

/// Keeps the items of `items` whose place in `keep` is true.
fn retain_by<T>(items: &mut Vec<T>, keep: &[bool]) {
    let mut each = keep.iter();
    items.retain(|_| each.next().copied().unwrap_or(true));
}

/// Which entries a local edit gives the layout: what moves, what it hangs
/// from (what it is placed beside, and the other end of each of its
/// lines), and the nearest others within `LOCAL_REACH` of those, up to
/// `LOCAL_KEEP` in all. The layout keeps clear of the rest without
/// routing lines around them, so the edit costs the same at any size.
fn near_only(
    entries: &[Entry],
    relative: &[Option<Relative>],
    ends: &[(usize, usize)],
) -> Vec<bool> {
    let mut keep: Vec<bool> = entries.iter().map(|entry| entry.moves).collect();
    for (at, rel) in relative.iter().enumerate() {
        if entries[at].moves
            && let Some(of) = rel.as_ref().and_then(|rel| rel.of.parse::<usize>().ok())
            && of < keep.len()
        {
            keep[of] = true;
        }
    }
    for &(a, b) in ends {
        if entries[a].moves || entries[b].moves {
            keep[a] = true;
            keep[b] = true;
        }
    }
    let ltrb = |[x, y, w, h]: [f32; 4]| [x, y, x + w, y + h];
    let Some([l, t, r, b]) = entries
        .iter()
        .zip(&keep)
        .filter(|(entry, keep)| **keep && !entry.moves)
        .map(|(entry, _)| ltrb(entry.rect))
        .reduce(|a, b| {
            [
                a[0].min(b[0]),
                a[1].min(b[1]),
                a[2].max(b[2]),
                a[3].max(b[3]),
            ]
        })
    else {
        // It hangs from nothing there: it goes beside everything, and only
        // keeps clear of it.
        return keep;
    };
    let room = LOCAL_KEEP.saturating_sub(keep.iter().filter(|keep| **keep).count());
    let mut near: Vec<(f32, usize)> = entries
        .iter()
        .enumerate()
        .filter(|(ix, _)| !keep[*ix])
        .filter_map(|(ix, entry)| {
            let [el, et, er, eb] = ltrb(entry.rect);
            let dx = (l - er).max(el - r).max(0.);
            let dy = (t - eb).max(et - b).max(0.);
            let away = dx.hypot(dy);
            (away <= LOCAL_REACH).then_some((away, ix))
        })
        .collect();
    near.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    for (_, ix) in near.into_iter().take(room) {
        keep[ix] = true;
    }
    keep
}

/// The pen strokes drawn on the canvas, as rectangles to keep clear of,
/// merged into `INK_CELL` squares by where each one starts.
fn ink_in_the_way(doc: &Document) -> Vec<[f32; 4]> {
    let mut cells: HashMap<(i64, i64), [f32; 4]> = HashMap::new();
    for stroke in doc.strokes() {
        let InkAnchor::Canvas { origin } = stroke.anchor() else {
            continue;
        };
        let [l, t, r, b] = stroke.bounds();
        let half = stroke.width().page_units() / 2.;
        let rect = [
            origin[0] + l - half,
            origin[1] + t - half,
            origin[0] + r + half,
            origin[1] + b + half,
        ];
        if !rect.iter().all(|v| v.is_finite()) {
            continue;
        }
        let cell = (
            (rect[0] / INK_CELL).floor() as i64,
            (rect[1] / INK_CELL).floor() as i64,
        );
        cells
            .entry(cell)
            .and_modify(|had| {
                *had = [
                    had[0].min(rect[0]),
                    had[1].min(rect[1]),
                    had[2].max(rect[2]),
                    had[3].max(rect[3]),
                ]
            })
            .or_insert(rect);
    }
    let mut out: Vec<[f32; 4]> = cells
        .into_values()
        .map(|[l, t, r, b]| [l, t, r - l, b - t])
        .collect();
    // The same note gives the same layout, whatever order the map keeps.
    out.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
    out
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
    // Which item placed beside a frame each entry goes with: itself, or
    // what it is placed beside, or what that is, and so on.
    let group_of: Vec<Option<usize>> = (0..entries.len())
        .map(|ix| {
            if !entries[ix].moves {
                return None;
            }
            // The walk stops at anything that stays, such as a locked box:
            // what hangs from it stays with it.
            let mut on = ix;
            for _ in 0..entries.len() {
                if !entries[on].moves {
                    return None;
                }
                if let Some(g) = placing.beside_frame.iter().position(|b| b.at == on) {
                    return Some(g);
                }
                on = placing.hangs_from.get(on).copied().flatten()?;
            }
            None
        })
        .collect();
    let free = |ix: usize| group_of[ix].is_none();
    // With nothing pinned the drawing starts at (0, 0); a note space laid
    // out again whole stays where it was.
    if entries.iter().all(|e| e.moves) {
        let was = entries
            .iter()
            .enumerate()
            .filter(|(ix, e)| free(*ix) && matches!(e.target, Target::Box(_) | Target::Shape(_)))
            .map(|(_, e)| [e.rect[0], e.rect[1]])
            .reduce(|a, b| [a[0].min(b[0]), a[1].min(b[1])]);
        let now = at
            .iter()
            .enumerate()
            .filter(|(ix, _)| free(*ix))
            .map(|(_, p)| *p)
            .reduce(|a, b| [a[0].min(b[0]), a[1].min(b[1])]);
        if let (Some(was), Some(now)) = (was, now) {
            let shift = [was[0] - now[0], was[1] - now[1]];
            for p in &mut at {
                *p = [p[0] + shift[0], p[1] + shift[1]];
            }
        }
        // The shift, or a drawing at (0, 0) on a note with ink, can land
        // it on what the layout kept clear of: then all of it moves down
        // past that.
        let sizes: Vec<[f32; 2]> = entries.iter().map(|e| [e.rect[2], e.rect[3]]).collect();
        let down = clear_below(&sizes, &at, free, &placing.obstacles);
        for p in &mut at {
            p[1] += down;
        }
    }
    // A new frame goes around the new items laid out with it, and what is
    // placed beside a frame goes there.
    let around = entries
        .iter()
        .zip(&at)
        .enumerate()
        .filter(|(ix, (e, _))| {
            e.moves && matches!(e.target, Target::NewNode(_) | Target::NewShape(_)) && free(*ix)
        })
        .map(|(_, (e, p))| [p[0], p[1], p[0] + e.rect[2], p[1] + e.rect[3]])
        .reduce(|a, b| {
            [
                a[0].min(b[0]),
                a[1].min(b[1]),
                a[2].max(b[2]),
                a[3].max(b[3]),
            ]
        });
    let mut new_frame = None;
    if let Some(ix) = placing.frame
        && let Some(spec) = ops.add_shapes.get_mut(ix)
        && let Some([l, t, r, b]) = around
    {
        let [x, y, w, h] = [
            l - FRAME_PAD,
            t - FRAME_PAD,
            r - l + 2. * FRAME_PAD,
            b - t + 2. * FRAME_PAD,
        ];
        (spec.x, spec.y, spec.width, spec.height) = (x, y, w, h);
        new_frame = Some([x, y, w, h]);
    }
    place_beside_frames(placing, &group_of, new_frame, &mut at);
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
                        card_color: None,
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
/// thread, in `note` when the call edits one.
pub(super) async fn lay_out_ops<H: Host>(
    host: &mut H,
    wanted: &Wanted,
    dry: Option<DryRun>,
    note: Option<SpaceId>,
    ops: &mut CanvasOps,
) -> Result<Laid, String> {
    let mut laid = Laid::default();
    let Some(mut dry) = dry else { return Ok(laid) };
    grown_shapes(ops, &dry);
    narrowed(wanted, ops, &mut dry);
    let kept = match note {
        Some(note) => kept_places(host, note),
        None => Kept::new(),
    };
    let Some((request, placing)) = prepare(wanted, &dry, ops, &kept, &mut laid.stayed)? else {
        return Ok(laid);
    };
    let result = host.offload(move || lay_out(&request)).await;
    place(ops, &placing, &result);
    laid.places = placing
        .places
        .iter()
        .map(|&(at, rel)| (placing.entries[at].target, rel))
        .collect();
    Ok(laid)
}

/// Moves each item placed beside a frame to that side of it, centred, and
/// what is placed beside the item (and so on) with it; then on along that
/// side until the lot is clear of every other item and obstacle, so items
/// on one side of a frame stack instead of landing on each other.
/// `new_frame` is where the call's new frame went, if it went anywhere.
fn place_beside_frames(
    placing: &Placing,
    group_of: &[Option<usize>],
    new_frame: Option<[f32; 4]>,
    at: &mut [[f32; 2]],
) {
    let entries = &placing.entries;
    let rect_at = |ix: usize, at: &[[f32; 2]]| {
        let [_, _, w, h] = entries[ix].rect;
        [at[ix][0], at[ix][1], w, h]
    };
    let mut done = vec![false; placing.beside_frame.len()];
    for (g, item) in placing.beside_frame.iter().enumerate() {
        done[g] = true;
        let frame = match item.frame {
            FrameAt::New => new_frame,
            FrameAt::There(rect) => Some(rect),
        };
        let members: Vec<usize> = (0..entries.len())
            .filter(|ix| group_of[*ix] == Some(g))
            .collect();
        let shift = |at: &mut [[f32; 2]], by: [f32; 2]| {
            for &m in &members {
                at[m] = [at[m][0] + by[0], at[m][1] + by[1]];
            }
        };
        // With no frame to go beside, it stays where the layout put it.
        if let Some([x, y, w, h]) = frame {
            let [_, _, bw, bh] = entries[item.at].rect;
            let gap = item.gap.unwrap_or(flumen_model::RELATIVE_GAP);
            let to = match item.beside {
                Beside::Below => [x + (w - bw) / 2., y + h + gap],
                Beside::Above => [x + (w - bw) / 2., y - FRAME_TITLE_ROOM - gap - bh],
                Beside::RightOf => [x + w + gap, y + (h - bh) / 2.],
                Beside::LeftOf => [x - gap - bw, y + (h - bh) / 2.],
            };
            let from = at[item.at];
            shift(at, [to[0] - from[0], to[1] - from[1]]);
            let Some(bounds) = members.iter().map(|&m| rect_at(m, at)).reduce(|a, b| {
                let (l, t) = (a[0].min(b[0]), a[1].min(b[1]));
                let (r, b) = (
                    (a[0] + a[2]).max(b[0] + b[2]),
                    (a[1] + a[3]).max(b[1] + b[3]),
                );
                [l, t, r - l, b - t]
            }) else {
                continue;
            };
            // Everything else where it now is: what isn't beside a frame,
            // and what was put beside one before this (not this one), but
            // not a frame this one is in.
            let this_frame = frame_obstacle([x, y, w, h]);
            let outer: Vec<[f32; 4]> = placing
                .outer_frames
                .iter()
                .filter(|f| contains(**f, [x, y, w, h]))
                .map(|f| frame_obstacle(*f))
                .collect();
            let mut others: Vec<[f32; 4]> = (0..entries.len())
                .filter(|ix| group_of[*ix].is_none_or(|o| o != g && done[o]))
                .map(|ix| rect_at(ix, at))
                .chain(
                    placing
                        .obstacles
                        .iter()
                        .filter(|o| {
                            !same_rect(**o, this_frame) && !outer.iter().any(|f| same_rect(*f, **o))
                        })
                        .copied(),
                )
                .collect();
            let mut clear = push_clear(bounds, &others, item.beside, gap);
            // Across the border of a frame it is in: it goes out past
            // that frame instead.
            if outer.iter().any(|f| {
                let [fx, fy, fw, fh] = *f;
                let body = [fx, fy + FRAME_TITLE_ROOM, fw, fh - FRAME_TITLE_ROOM];
                overlaps(clear, *f) && !contains(body, clear)
            }) {
                others.extend(outer);
                clear = push_clear(bounds, &others, item.beside, gap);
            }
            shift(at, [clear[0] - bounds[0], clear[1] - bounds[1]]);
        }
    }
}

/// A frame (x, y, width, height) as an obstacle: with the room for its
/// title above it.
fn frame_obstacle([x, y, w, h]: [f32; 4]) -> [f32; 4] {
    [x, y - FRAME_TITLE_ROOM, w, h + FRAME_TITLE_ROOM]
}

/// Whether rectangle `outer` holds all of rectangle `r`.
fn contains([ox, oy, ow, oh]: [f32; 4], [x, y, w, h]: [f32; 4]) -> bool {
    x >= ox && y >= oy && x + w <= ox + ow && y + h <= oy + oh
}

/// Whether two rectangles share any area.
fn overlaps([x, y, w, h]: [f32; 4], [ox, oy, ow, oh]: [f32; 4]) -> bool {
    x < ox + ow && ox < x + w && y < oy + oh && oy < y + h
}

/// Whether two rectangles are the same, but for rounding.
fn same_rect(a: [f32; 4], b: [f32; 4]) -> bool {
    a.iter().zip(&b).all(|(a, b)| (a - b).abs() < 0.5)
}

/// Moves `r` (x, y, width, height) along `beside` until it is `gap` clear
/// of every rectangle in `others`. It only ever moves further out, so each
/// rectangle it is pushed past stays behind it: one step per rectangle,
/// and one passed is never looked at again.
fn push_clear(mut r: [f32; 4], others: &[[f32; 4]], beside: Beside, gap: f32) -> [f32; 4] {
    // Exactly `gap` apart can read as a hair closer after rounding; that
    // isn't a clash.
    const SLACK: f32 = 0.01;
    let reach = (gap - SLACK).max(0.);
    let near = |[x, y, w, h]: [f32; 4], [ox, oy, ow, oh]: [f32; 4]| {
        x < ox + ow + reach && ox < x + w + reach && y < oy + oh + reach && oy < y + h + reach
    };
    let mut passed = vec![false; others.len()];
    for _ in 0..others.len() {
        let Some(k) = (0..others.len()).find(|&k| !passed[k] && near(r, others[k])) else {
            break;
        };
        passed[k] = true;
        let [ox, oy, ow, oh] = others[k];
        match beside {
            Beside::Below => r[1] = r[1].max(oy + oh + gap),
            Beside::Above => r[1] = r[1].min(oy - gap - r[3]),
            Beside::RightOf => r[0] = r[0].max(ox + ow + gap),
            Beside::LeftOf => r[0] = r[0].min(ox - gap - r[2]),
        }
    }
    r
}

/// How far down a drawing placed at `at` must move so none of its items
/// is within `FRAME_PAD` of an obstacle: past each one it meets, whole,
/// so it never meets that one again and this ends. An obstacle it was
/// moved past is never looked at again, so one that rounding leaves a hair
/// short can't use up the steps of the others. Only the items `counts`
/// says are counted.
fn clear_below(
    sizes: &[[f32; 2]],
    at: &[[f32; 2]],
    counts: impl Fn(usize) -> bool,
    obstacles: &[[f32; 4]],
) -> f32 {
    // A box set exactly `FRAME_PAD` from an obstacle can read as a hair
    // closer after rounding; that isn't a clash.
    const SLACK: f32 = 0.01;
    let items: Vec<([f32; 2], [f32; 2])> = sizes
        .iter()
        .zip(at)
        .enumerate()
        .filter(|(ix, _)| counts(*ix))
        .map(|(_, (size, p))| (*size, *p))
        .collect();
    let Some(top) = items.iter().map(|(_, p)| p[1]).reduce(f32::min) else {
        return 0.;
    };
    let reach = FRAME_PAD - SLACK;
    let mut down = 0f32;
    let mut passed = vec![false; obstacles.len()];
    for _ in 0..obstacles.len() {
        let hit = (0..obstacles.len()).find(|&k| {
            let [ox, oy, ow, oh] = obstacles[k];
            !passed[k]
                && items.iter().any(|([w, h], p)| {
                    let [x, y] = [p[0], p[1] + down];
                    x < ox + ow + reach
                        && ox < x + w + reach
                        && y < oy + oh + reach
                        && oy < y + h + reach
                })
        });
        let Some(k) = hit else { break };
        passed[k] = true;
        let [_, oy, _, oh] = obstacles[k];
        down = down.max(oy + oh + FRAME_PAD - top);
    }
    down
}

/// Each new text box the layout places, given no width, as wide as its
/// text runs instead of the 320 a new box takes, down to `NARROWEST`, so
/// a line ends near its words, not well past them.
fn narrowed(wanted: &Wanted, ops: &mut CanvasOps, dry: &mut DryRun) {
    for (ix, (spec, id)) in ops.add_nodes.iter_mut().zip(&dry.nodes).enumerate() {
        let asks = wanted.nodes.get(ix).cloned().unwrap_or_default();
        let laid = asks.rel.is_some() || (wanted.auto && !asks.placed);
        if asks.sized || !laid || spec.image.is_some() || spec.card.is_some() {
            continue;
        }
        let Some(widest) = dry.widest.get(id).copied().filter(|w| *w > 0.) else {
            continue;
        };
        // A pixel or two over, so no row wraps again at its new width.
        let width = (widest.ceil() + 2.).clamp(NARROWEST.min(spec.width), spec.width);
        if width < spec.width {
            spec.width = width;
            dry.narrow.insert(*id, width);
        }
    }
}

/// The places file's placements for `note`: item id to where it was
/// placed, as `"below|<id>|<gap>"`.
fn kept_places<H: Host>(host: &mut H, note: SpaceId) -> Kept {
    let file = places_file(host);
    let book = super::keys::load(file.as_deref());
    let Some(kept) = book.get(&note.to_string()) else {
        return Kept::new();
    };
    kept.iter()
        .filter_map(|(item, raw)| {
            let mut parts = raw.split('|');
            let beside = match parts.next()? {
                "below" => Beside::Below,
                "rightOf" => Beside::RightOf,
                "above" => Beside::Above,
                "leftOf" => Beside::LeftOf,
                _ => return None,
            };
            let of = parts.next()?.to_owned();
            let gap = parts.next().and_then(|gap| gap.parse::<f32>().ok());
            let at = format!("kept placement of {item}");
            Some((
                item.clone(),
                Rel {
                    beside,
                    of,
                    gap,
                    at,
                },
            ))
        })
        .collect()
}

fn places_file<H: Host>(host: &mut H) -> Option<std::path::PathBuf> {
    host.keys_file()
        .map(|keys| keys.with_file_name(PLACES_FILE))
}

/// Keeps where `laid` placed items beside others in `note`, for a later
/// relayout, and forgets it for each item the call placed by x and y.
/// `nodes` and `shapes` are the ids the call's adds were given, in order.
/// Placements whose items are gone are dropped.
pub(super) fn remember<H: Host>(
    host: &mut H,
    note: SpaceId,
    laid: &Laid,
    nodes: &[(Option<String>, BoxId)],
    shapes: &[(Option<String>, ShapeId)],
) {
    let id_of = |target: Target| -> Option<String> {
        match target {
            Target::NewNode(ix) => nodes.get(ix).map(|(_, id)| id.to_string()),
            Target::NewShape(ix) => shapes.get(ix).map(|(_, id)| id.to_string()),
            Target::Box(id) => Some(id.to_string()),
            Target::Shape(id) => Some(id.to_string()),
        }
    };
    let file = places_file(host);
    let mut book = super::keys::load(file.as_deref());
    let had = book.get(&note.to_string()).cloned().unwrap_or_default();
    let mut kept = had.clone();
    for (target, rel) in &laid.places {
        let Some(item) = id_of(*target) else { continue };
        match rel.and_then(|(beside, of, gap)| Some((beside, id_of(of)?, gap))) {
            Some((beside, of, gap)) => {
                let beside = BESIDE
                    .iter()
                    .find(|(_, b)| *b == beside)
                    .map_or("below", |(key, _)| key);
                let gap = gap.map(|gap| gap.to_string()).unwrap_or_default();
                kept.insert(item, format!("{beside}|{of}|{gap}"));
            }
            None => {
                kept.remove(&item);
            }
        }
    }
    host.lib(|lib| {
        let alive = |id: &str| {
            lib.document(note).is_some_and(|doc| {
                BoxId::parse_str(id).is_some_and(|id| doc.textbox(id).is_some())
                    || ShapeId::parse_str(id).is_some_and(|id| doc.shape(id).is_some())
            })
        };
        kept.retain(|item, raw| alive(item) && raw.split('|').nth(1).is_some_and(&alive));
        book.retain(|space, _| SpaceId::parse_str(space).is_some_and(|id| lib.space(id).is_some()));
    });
    if kept == had {
        return;
    }
    match kept.is_empty() {
        true => book.remove(&note.to_string()),
        false => book.insert(note.to_string(), kept),
    };
    super::keys::save(file.as_deref(), &book);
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

#[cfg(test)]
mod tests {
    use super::{FRAME_PAD, clear_below};

    /// Whether an item at `p` of size `size` is within `FRAME_PAD` of an
    /// obstacle, but for rounding.
    fn clashes(size: [f32; 2], p: [f32; 2], obstacles: &[[f32; 4]]) -> bool {
        let reach = FRAME_PAD - 0.05;
        obstacles.iter().any(|[ox, oy, ow, oh]| {
            p[0] < ox + ow + reach
                && *ox < p[0] + size[0] + reach
                && p[1] < oy + oh + reach
                && *oy < p[1] + size[1] + reach
        })
    }

    #[test]
    fn a_drawing_moved_down_passes_every_obstacle_rounding_leaves_it_on() {
        let sizes = [[100., 56.3377]];
        let at = [[0., -125.29698]];
        let obstacles = [[0., -124.95992, 100., 157.9041], [0., 92.944, 100., 150.]];
        let down = clear_below(&sizes, &at, |_| true, &obstacles);
        let p = [at[0][0], at[0][1] + down];
        assert!(!clashes(sizes[0], p, &obstacles), "ends at {p:?}");
    }

    #[test]
    fn a_drawing_moved_down_clears_any_obstacles() {
        // A small fixed-seed generator, so a failure repeats.
        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        let mut next = move |lo: f32, hi: f32| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            lo + (hi - lo) * ((seed >> 40) as f32 / (1u64 << 24) as f32)
        };
        for _ in 0..2000 {
            let items = 1 + next(0., 4.) as usize;
            let sizes: Vec<[f32; 2]> = (0..items)
                .map(|_| [next(10., 400.), next(10., 300.)])
                .collect();
            let base = next(-5000., 5000.);
            let at: Vec<[f32; 2]> = (0..items)
                .map(|_| [next(-300., 300.), base + next(0., 500.)])
                .collect();
            let count = next(1., 8.) as usize;
            let obstacles: Vec<[f32; 4]> = (0..count)
                .map(|_| {
                    [
                        next(-400., 400.),
                        base + next(-200., 1500.),
                        next(10., 400.),
                        next(10., 300.),
                    ]
                })
                .collect();
            let down = clear_below(&sizes, &at, |_| true, &obstacles);
            assert!(down >= 0.);
            for (size, p) in sizes.iter().zip(&at) {
                let p = [p[0], p[1] + down];
                assert!(
                    !clashes(*size, p, &obstacles),
                    "{size:?} at {p:?} with {obstacles:?}"
                );
            }
        }
    }
}
