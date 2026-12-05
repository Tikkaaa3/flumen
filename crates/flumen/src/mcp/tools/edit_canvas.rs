//! `edit_canvas`: adds, updates, and removes boxes, shapes, and lines on a
//! note space, as one undo step, and says what it touched.

use std::collections::{HashMap, HashSet};

use flumen_model::{
    AiNoteError, BoxId, CanvasOps, ConnectionId, Document, Layout, ShapeId, UpdatedCanvas,
};
use serde_json::{Map, Value, json};

use super::create::{
    clamp_warnings, heights_kept, nodes_without_alt, note_error, resolve_node_images,
};
use super::{
    Call, Host, Reply, auto_layout, diagram, full, keep_after, keys, note_ref, open_note,
    require_write, str_arg, text,
};
use crate::editor::{check_canvas, measure_box};
use crate::mcp::canvas_json::{
    Linked, edge_summary, layout_lists, names_of, node_name, node_summary, parse_canvas_ops,
    removed_json, shape_name, shape_summary,
};

/// How many times an edit is laid out again when the note changes in
/// Flumen while it is laid out.
const LAYOUT_TRIES: usize = 3;

/// The lists of the call that change the note.
const LISTS: [&str; 8] = [
    "add_nodes",
    "add_shapes",
    "add_edges",
    "update_nodes",
    "update_shapes",
    "update_edges",
    "remove",
    "insert",
];

pub(super) async fn edit_canvas<H: Host>(host: &mut H, call: &Call, args: &Value) -> Reply {
    require_write(&call.settings)?;
    // The layout fields are checked before the note is looked up.
    auto_layout::LayoutArgs::of(args)?;
    let scope = &call.scope;
    let detail = full(args);
    let note = open_note(host, call, "note", str_arg(args, "note").unwrap_or("")).await?;
    // Keys and lines named `a -> b` become ids, and `insert` the adds and
    // line changes it makes, so the rest works on ids as before.
    let mut keys = keys::of_note(host, note);
    let (args, inserted) = host.lib(|lib| -> Result<(Value, Vec<(String, String)>), String> {
        canvas_only(lib, scope, note)?;
        let real = lib.document(note).ok_or_else(super::gone)?;
        let hidden = |id| lib.ai_hidden_title(id, scope);
        let masked = real.hiding_links(&hidden);
        let doc = masked.as_ref().unwrap_or(real);
        let mut args = args.clone();
        let inserted = diagram::expand_insert(&keys, doc, &mut args)?;
        keys::resolve(&keys, doc, &mut args)?;
        Ok((args, inserted))
    })?;
    let args = &args;
    let wanted = auto_layout::Wanted::for_edit(args)?;
    let asks = LISTS.iter().any(|key| {
        args.get(*key)
            .and_then(Value::as_array)
            .is_some_and(|items| !items.is_empty())
    });
    if !asks && !wanted.args.asks_relayout() {
        return Err(format!(
            "nothing to change: give at least one of {}, relayout, or pinned",
            LISTS.join(", ")
        ));
    }
    let ops_json = resolve_node_images(host, args.clone(), "add_nodes", "add_nodes").await?;

    // `remove` names boxes, shapes, and lines alike, so each id is looked
    // up in the note as it is.
    let removals = host.lib(|lib| -> Result<Removals, String> {
        canvas_only(lib, scope, note)?;
        let real = lib.document(note).ok_or_else(super::gone)?;
        let hidden = |id| lib.ai_hidden_title(id, scope);
        let masked = real.hiding_links(&hidden);
        let doc = masked.as_ref().unwrap_or(real);
        removals_of(doc, args.get("remove"))
    })?;
    let mut ops = parse_canvas_ops(&ops_json)?;
    ops.remove_nodes = removals.nodes;
    ops.remove_shapes = removals.shapes;
    ops.remove_edges = removals.edges;
    let mut kept = host.lib(|lib| {
        lib.document(note)
            .map(|real| {
                let hidden = |id| lib.ai_hidden_title(id, scope);
                let masked = real.hiding_links(&hidden);
                keep_what_stays(masked.as_ref().unwrap_or(real), &mut ops, &ops_json)
            })
            .unwrap_or_default()
    });

    let now = host.now();
    let wts = host.text();
    // Laid out from the sizes a dry run on a copy measures, then applied
    // once, as one undo step. The layout runs off the UI thread, so the
    // user may change the note meanwhile: then it is laid out again from
    // the note as it is now, and refused when it keeps changing.
    let mut laid = auto_layout::Laid::default();
    if wanted.runs() {
        let rev = |host: &mut H| host.lib(|lib| lib.document(note).map(|doc| doc.rev()));
        let mut tries = 0;
        loop {
            let before = rev(host);
            let dry =
                host.lib(|lib| auto_layout::dry_edit(lib, note, scope, &wanted, &ops, &wts, now))?;
            let mut placed = ops.clone();
            let done =
                auto_layout::lay_out_ops(host, &wanted, dry, Some(note), &mut placed).await?;
            if rev(host) == before {
                ops = placed;
                laid = done;
                break;
            }
            tries += 1;
            if tries == LAYOUT_TRIES {
                return Err(
                    "note: it kept changing in Flumen while it was laid out; nothing in this call was applied; try again"
                        .into(),
                );
            }
        }
        kept.extend(std::mem::take(&mut laid.stayed));
    }
    let (out, added) = host.lib_mut(|lib| -> Result<(Value, UpdatedCanvas), String> {
        let measure = |doc: &Document, id: BoxId| measure_box(doc, id, &wts);
        let asked = Asked::of(&ops);
        // Names from before, for what the call removes; what had lines, to
        // say what a removal leaves without one; and each line's route,
        // to say which lines a moved box or shape took along.
        // What the reply says of the note names no note this agent can't
        // see: its words come from a copy with such links hidden.
        let (names, linked, routes_before) = match lib.document(note) {
            Some(real) => {
                let hidden = |id| lib.ai_hidden_title(id, scope);
                let masked = real.hiding_links(&hidden);
                let doc = masked.as_ref().unwrap_or(real);
                (
                    match asked.removes {
                        true => names_of(doc),
                        false => HashMap::new(),
                    },
                    match asked.removes {
                        true => Linked::of(doc),
                        false => Linked::default(),
                    },
                    match asked.moves {
                        true => check_canvas(real, &wts).routes,
                        false => HashMap::new(),
                    },
                )
            }
            None => (HashMap::new(), Linked::default(), HashMap::new()),
        };
        let updated = lib
            .ai_apply_canvas_ops(note, scope, None, ops, &measure, now)
            .map_err(|err| match err {
                AiNoteError::InvalidOp(why) => format!("{why}; nothing in this call was applied"),
                other => note_error(other, "note"),
            })?;
        let real = lib
            .document(note)
            .ok_or_else(|| "note: it couldn't be read back; read it".to_owned())?;
        let check = check_canvas(real, &wts);
        let hidden = |id| lib.ai_hidden_title(id, scope);
        let masked = real.hiding_links(&hidden);
        let doc = masked.as_ref().unwrap_or(real);
        let heights = &check.heights;
        let mut requested = asked.widths.clone();
        requested.extend(
            updated
                .added_nodes
                .iter()
                .map(|(_, id)| *id)
                .zip(asked.added_widths.iter().copied()),
        );
        let mut warnings = clamp_warnings(Some(doc), &requested, &ops_json);
        warnings.extend(kept);
        warnings.extend(linked.lost_on(doc));
        warnings.extend(nodes_without_alt(
            doc,
            updated
                .added_nodes
                .iter()
                .map(|(_, id)| *id)
                .chain(asked.nodes.iter().copied()),
        ));
        warnings.extend(heights_kept(
            doc,
            updated
                .added_nodes
                .iter()
                .zip(&asked.added_heights)
                .filter(|(_, given)| **given)
                .map(|((_, id), _)| *id)
                .chain(asked.heights.iter().copied()),
        ));
        let mut made = keys::keep_new(
            &mut keys,
            doc,
            &updated.added_nodes,
            &updated.added_shapes,
            &updated.added_edges,
        );
        let mut out = Map::new();
        if !detail {
            out.insert(
                "path".into(),
                json!(lib.ai_note_path(note, scope).unwrap_or_default()),
            );
            for (key, text) in inserted {
                made.insert(key, json!(text));
            }
            if !made.is_empty() {
                out.insert("keys".into(), Value::Object(made));
            }
            out.extend(diagram::problems(
                &keys,
                doc,
                heights,
                &check.crossings,
                warnings,
            ));
            return Ok((Value::Object(out), updated));
        }
        if let Value::Object(named) = note_ref(lib, scope, note) {
            out.extend(named);
        }
        out.extend(touched(
            doc,
            &asked,
            &updated,
            &routes_before,
            &check.routes,
            heights,
        ));
        if let Some(removed) = removed_json(&updated.removed, &names) {
            out.insert("removed".into(), removed);
        }
        out.extend(layout_lists(doc, heights, &check.crossings, warnings));
        Ok((Value::Object(out), updated))
    })?;
    laid.forget_placed(&wanted);
    auto_layout::remember(host, note, &laid, &added.added_nodes, &added.added_shapes);
    keys::keep(host, note, &mut keys);
    keep_after(host, call, note);
    match wanted.args.render {
        true => Ok(auto_layout::with_picture(host, call, note, text(out)).await),
        false => Ok(text(out)),
    }
}

/// Refuses a note the call can't see, and one that isn't a note space.
fn canvas_only(
    lib: &crate::shell::AppLibrary,
    scope: &flumen_model::AiScope,
    note: flumen_model::SpaceId,
) -> Result<(), String> {
    if !lib.ai_visible(note, scope) {
        return Err(super::gone());
    }
    match lib.space(note).map(|space| space.layout()) {
        Some(Layout::Canvas) => Ok(()),
        Some(Layout::Pages) => Err("note: this note is a page; edit_page changes it".into()),
        _ => Err("note: a PDF can't be edited".into()),
    }
}

/// What the note holds that the call's updates keep: a box or shape
/// locked in Flumen stays where it is, and a new `background` alone keeps
/// the box's gradient (`gradient: null` takes it off). Says which locked
/// items stayed.
fn keep_what_stays(doc: &Document, ops: &mut CanvasOps, ops_json: &Value) -> Vec<String> {
    let mut stayed = Vec::new();
    let raw = |key: &str| {
        ops_json
            .get(key)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    // Each update was parsed from its item, in order.
    for (upd, item) in ops.update_nodes.iter_mut().zip(raw("update_nodes")) {
        let Some(tb) = doc.textbox(upd.id) else {
            continue;
        };
        if tb.locked() && (upd.x.is_some() || upd.y.is_some()) {
            (upd.x, upd.y) = (None, None);
            stayed.push(node_name(doc, upd.id));
        }
        if item.get("gradient").is_none()
            && let Some(Some(fill)) = upd.fill.as_mut()
        {
            fill.gradient = tb.fill().and_then(|was| was.gradient);
        }
    }
    for upd in &mut ops.update_shapes {
        if doc.shape(upd.id).is_some_and(|shape| shape.locked())
            && (upd.x.is_some() || upd.y.is_some())
        {
            (upd.x, upd.y) = (None, None);
            stayed.push(shape_name(doc, upd.id));
        }
    }
    stayed
        .into_iter()
        .map(auto_layout::locked_warning)
        .collect()
}

/// What `remove` names, each id as the kind of item it is.
#[derive(Default)]
struct Removals {
    nodes: Vec<BoxId>,
    shapes: Vec<ShapeId>,
    edges: Vec<ConnectionId>,
}

fn removals_of(doc: &Document, remove: Option<&Value>) -> Result<Removals, String> {
    let mut out = Removals::default();
    let ids = remove.and_then(Value::as_array).into_iter().flatten();
    for (ix, raw) in ids.filter_map(Value::as_str).enumerate() {
        let raw = raw.trim();
        let node = BoxId::parse_str(raw).filter(|id| doc.textbox(*id).is_some());
        let shape = ShapeId::parse_str(raw).filter(|id| doc.shape(*id).is_some());
        let edge = ConnectionId::parse_str(raw).filter(|id| doc.connection(*id).is_some());
        match (node, shape, edge) {
            (Some(node), ..) => out.nodes.push(node),
            (None, Some(shape), _) => out.shapes.push(shape),
            (None, None, Some(edge)) => out.edges.push(edge),
            (None, None, None) => {
                return Err(format!(
                    "remove[{ix}]: no box, shape, or line in this note has the id {raw:?}; read the note for its keys; nothing in this call was applied"
                ));
            }
        }
    }
    Ok(out)
}

/// What the call asks to change in place, kept from before it is applied.
struct Asked {
    nodes: Vec<BoxId>,
    shapes: Vec<ShapeId>,
    edges: Vec<ConnectionId>,
    /// Each updated box with the width asked for it.
    widths: Vec<(BoxId, f32)>,
    added_widths: Vec<f32>,
    /// The updated boxes given a least height, and which adds are.
    heights: Vec<BoxId>,
    added_heights: Vec<bool>,
    removes: bool,
    moves: bool,
}

impl Asked {
    fn of(ops: &CanvasOps) -> Asked {
        let nodes: Vec<BoxId> = ops.update_nodes.iter().map(|u| u.id).collect();
        let shapes: Vec<ShapeId> = ops.update_shapes.iter().map(|u| u.id).collect();
        Asked {
            moves: !(nodes.is_empty() && shapes.is_empty()),
            removes: !(ops.remove_nodes.is_empty()
                && ops.remove_shapes.is_empty()
                && ops.remove_edges.is_empty()),
            widths: ops
                .update_nodes
                .iter()
                .filter_map(|upd| Some((upd.id, upd.width?)))
                .collect(),
            added_widths: ops.add_nodes.iter().map(|node| node.width).collect(),
            heights: ops
                .update_nodes
                .iter()
                .filter(|upd| matches!(upd.height, Some(Some(_))))
                .map(|upd| upd.id)
                .collect(),
            added_heights: ops
                .add_nodes
                .iter()
                .map(|node| node.height.is_some())
                .collect(),
            edges: ops.update_edges.iter().map(|u| u.id).collect(),
            nodes,
            shapes,
        }
    }
}

/// Only what the call touched: the boxes, shapes, and lines it added
/// (`change: "added"`) or changed (`"updated"`), the lines it didn't name
/// but moved by moving what they run between (`"rerouted"`), and the label
/// boxes it placed.
fn touched(
    doc: &Document,
    asked: &Asked,
    updated: &UpdatedCanvas,
    routes_before: &HashMap<ConnectionId, Vec<[f32; 2]>>,
    routes: &HashMap<ConnectionId, Vec<[f32; 2]>>,
    heights: &HashMap<BoxId, f32>,
) -> Map<String, Value> {
    let tagged = |mut item: Value, change: &str| {
        item["change"] = json!(change);
        item
    };
    let node_item = |key: Option<&str>, id: BoxId| node_summary(doc, key, id, Some(heights));
    let shape_item = |key: Option<&str>, id: ShapeId| shape_summary(doc, key, id, Some(heights));
    let mut seen = HashSet::new();
    let mut nodes = Vec::new();
    for (key, id) in &updated.added_nodes {
        seen.insert(*id);
        nodes.push(tagged(node_item(key.as_deref(), *id), "added"));
    }
    for id in &asked.nodes {
        if doc.textbox(*id).is_some() && seen.insert(*id) {
            nodes.push(tagged(node_item(None, *id), "updated"));
        }
    }
    for (_, id) in &updated.shape_labels {
        if doc.textbox(*id).is_some() && seen.insert(*id) {
            nodes.push(node_item(None, *id));
        }
    }
    let mut shapes: Vec<Value> = updated
        .added_shapes
        .iter()
        .map(|(key, id)| tagged(shape_item(key.as_deref(), *id), "added"))
        .collect();
    shapes.extend(
        asked
            .shapes
            .iter()
            .filter(|id| doc.shape(**id).is_some())
            .map(|id| tagged(shape_item(None, *id), "updated")),
    );
    let mut listed: HashSet<ConnectionId> = updated.added_edges.iter().map(|(_, id)| *id).collect();
    listed.extend(asked.edges.iter().copied());
    let added = updated
        .added_edges
        .iter()
        .map(|(key, id)| tagged(edge_summary(doc, key.as_deref(), *id), "added"));
    let changed = asked
        .edges
        .iter()
        .filter(|id| doc.connection(**id).is_some())
        .map(|id| tagged(edge_summary(doc, None, *id), "updated"));
    let mut rerouted: Vec<ConnectionId> = routes_before
        .iter()
        .filter(|(id, before)| {
            !listed.contains(id) && routes.get(id).is_some_and(|after| after != *before)
        })
        .map(|(id, _)| *id)
        .collect();
    rerouted.sort();
    let rerouted = rerouted
        .into_iter()
        .map(|id| tagged(edge_summary(doc, None, id), "rerouted"));
    let edges: Vec<Value> = added.chain(changed).chain(rerouted).collect();
    let mut out = Map::new();
    out.insert("nodes".into(), Value::Array(nodes));
    out.insert("shapes".into(), Value::Array(shapes));
    out.insert("edges".into(), Value::Array(edges));
    out
}
