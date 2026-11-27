//! The tool list: each tool's name, one-line description, and input
//! schema, as `tools/list` gives them and as every call is checked.
//!
//! A tool that is switched off in Settings isn't listed. Each tool's first
//! required argument comes first in `required`, which the `flumen` command
//! takes without its name.

use serde_json::{Value, json};

use crate::mcp::settings::McpSettings;

// Annotations give only what differs from the MCP defaults (readOnlyHint
// false, destructiveHint true, idempotentHint false, openWorldHint true).

fn reads() -> Value {
    json!({ "readOnlyHint": true, "openWorldHint": false })
}

fn writes() -> Value {
    json!({ "destructiveHint": false, "openWorldHint": false })
}

/// A write that can remove what is there, so clients ask first.
fn removes() -> Value {
    json!({ "destructiveHint": true, "openWorldHint": false })
}

fn strings() -> Value {
    json!({ "type": "array", "items": { "type": "string" } })
}

fn notes_list() -> Value {
    json!({ "type": "array", "items": { "type": "string" }, "minItems": 1, "maxItems": 50, "description": "Paths or ids, 1 to 50" })
}

fn detail() -> Value {
    json!({ "type": "string", "enum": ["full"], "description": "More fields" })
}

const COLORS: &str = "text, red, orange, yellow, green, teal, blue, purple, or pink";

fn gradient() -> Value {
    json!({
        "type": ["object", "null"],
        "description": "Runs the background or a solid fill into a second colour",
        "properties": {
            "to": { "type": "string" },
            "direction": { "type": "string", "enum": ["down", "right", "down-right", "up-right"] }
        }
    })
}

fn layer() -> Value {
    json!({ "type": "string", "enum": ["front", "back"] })
}

fn node_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "id": { "type": "string", "description": "A key lines in this call use" },
            "text": { "type": "string", "description": "Markdown" },
            "image": { "type": "string", "description": "Makes an image box: the full path of an image file on this PC, or an image hash" },
            "alt": { "type": "string" },
            "type": { "type": "string", "enum": ["text", "file"] },
            "x": { "type": "number" },
            "y": { "type": "number" },
            "width": { "type": "number", "description": "Default 320" },
            "color": { "type": "string", "description": "Border colour" },
            "background": { "type": "string" },
            "gradient": gradient(),
            "layer": layer(),
            "below": beside(),
            "rightOf": beside(),
            "above": beside(),
            "leftOf": beside(),
            "gap": { "type": "number", "minimum": 0, "maximum": 10000 }
        }
    })
}

/// `below`, `rightOf`, `above`, `leftOf`: a key from the call or an id.
fn beside() -> Value {
    json!({ "type": "string" })
}

/// The fields that place one box or shape beside another, which the list
/// gives in words on `nodes` instead of on every item.
const BESIDE: [&str; 5] = ["below", "rightOf", "above", "leftOf", "gap"];

/// The fields that lay a note space out, on create_canvas and
/// edit_canvas.
/// The list says them once, on create_canvas.
fn layout_fields(props: &mut Value, said: bool) {
    match said {
        false => {
            props["layout"] = json!({ "type": "string", "enum": ["auto", "manual"], "description": "Default auto: Flumen places what has no x and y" });
            props["direction"] = json!({ "type": "string", "enum": ["down", "right", "up", "left"] });
            props["render"] = json!({ "type": "boolean", "description": "Send a picture too" });
        }
        true => {
            props["layout"] = json!({ "type": "string" });
            props["direction"] = json!({ "type": "string" });
            props["render"] = json!({ "type": "boolean" });
        }
    }
}

fn shape_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "id": { "type": "string" },
            "kind": { "type": "string", "enum": ["rectangle", "diamond", "ellipse", "frame"] },
            "x": { "type": "number" },
            "y": { "type": "number" },
            "width": { "type": "number" },
            "height": { "type": "number" },
            "angle": { "type": "number" },
            "strokeColor": { "type": "string" },
            "fill": { "type": "string", "enum": ["none", "hatch", "cross", "solid"] },
            "fillColor": { "type": "string" },
            "gradient": gradient(),
            "strokeWidth": { "type": "string", "enum": ["fine", "medium", "bold"] },
            "dash": { "type": "string", "enum": ["solid", "dashed", "dotted"] },
            "rough": { "type": "string", "enum": ["none", "some", "full"] },
            "round": { "type": "boolean" },
            "opacity": { "type": "integer", "minimum": 10, "maximum": 100 },
            "layer": layer(),
            "label": { "type": "string" },
            "labelPosition": { "type": "string", "enum": ["middle", "top"] },
            "title": { "type": "string" },
            "below": beside(),
            "rightOf": beside(),
            "above": beside(),
            "leftOf": beside(),
            "gap": { "type": "number", "minimum": 0, "maximum": 10000 }
        }
    })
}

fn point() -> Value {
    json!({ "type": "array", "items": { "type": "number" }, "minItems": 2, "maxItems": 2 })
}

fn side() -> Value {
    json!({ "type": "string", "enum": ["top", "right", "bottom", "left"] })
}

fn edge_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "id": { "type": "string" },
            "fromNode": { "type": "string" },
            "fromShape": { "type": "string" },
            "fromPoint": point(),
            "fromSide": side(),
            "fromEnd": { "type": "string", "enum": ["none", "arrow"] },
            "toNode": { "type": "string" },
            "toShape": { "type": "string" },
            "toPoint": point(),
            "toSide": side(),
            "toEnd": { "type": "string", "enum": ["none", "arrow"] },
            "label": { "type": "string" },
            "color": { "type": "string" },
            "lineStyle": { "type": "string", "enum": ["curve", "straight", "elbow"] },
            "strokeWidth": { "type": "string", "enum": ["fine", "medium", "bold"] },
            "dash": { "type": "string", "enum": ["solid", "dashed", "dotted"] },
            "rough": { "type": "string", "enum": ["none", "some", "full"] },
            "opacity": { "type": "integer", "minimum": 10, "maximum": 100 },
            "layer": layer()
        }
    })
}

/// `canvas`: the lists a new note space is made from.
pub(super) fn canvas_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "nodes": {
                "type": "array",
                "items": node_schema(),
                "description": format!("Boxes: id (a key lines in this call use), text (Markdown) or image (a full file path), x and y (top-left, +y down), color (border) and background ({COLORS}). Boxes and shapes take below, rightOf, above, or leftOf (a key or id) with gap")
            },
            "shapes": {
                "type": "array",
                "items": shape_schema(),
                "description": "label is Markdown centred on the shape; a frame is a titled area behind what it holds; gradient {to, direction} needs fill solid"
            },
            "edges": {
                "type": "array",
                "items": edge_schema(),
                "description": "Lines from fromNode, fromShape, or fromPoint [x, y] to toNode, toShape, or toPoint (keys or ids), with an arrow at the to end"
            }
        }
    })
}

/// An item of an `update_*` list: the item's id and the fields to change.
/// A field that can be cleared also takes null.
fn update_of(mut item: Value, clears: &[&str], drops: &[&str]) -> Value {
    item["required"] = json!(["id"]);
    if let Some(props) = item["properties"].as_object_mut() {
        for key in drops {
            props.remove(*key);
        }
        for key in clears {
            if let Some(prop) = props.get_mut(*key) {
                prop["type"] = json!(["string", "null"]);
            }
        }
    }
    item
}

/// `schema` as the list shows an item's fields: without their
/// descriptions, at every depth, and a point as just an array. The
/// descriptions of the lists themselves stay.
fn bare(mut schema: Value) -> Value {
    if let Some(props) = schema.get_mut("properties").and_then(Value::as_object_mut) {
        for prop in props.values_mut() {
            let list = prop.get("type") == Some(&json!("array"));
            if let Some(obj) = prop.as_object_mut() {
                if !list {
                    obj.remove("description");
                }
                if list && obj.contains_key("minItems") {
                    *obj = serde_json::Map::from_iter([("type".to_owned(), json!("array"))]);
                }
            }
            *prop = bare(prop.take());
        }
    }
    if let Some(items) = schema.get_mut("items") {
        *items = bare(items.take());
    }
    schema
}

/// `schema` without the limits on its numbers and lists, at every depth.
/// The list leaves them to the descriptions, which say the ones that
/// matter; a call is still checked against every one.
fn unbounded(mut schema: Value) -> Value {
    match &mut schema {
        Value::Object(map) => {
            for limit in ["minimum", "maximum", "minItems", "maxItems"] {
                map.remove(limit);
            }
            for value in map.values_mut() {
                *value = unbounded(value.take());
            }
        }
        Value::Array(items) => {
            for value in items.iter_mut() {
                *value = unbounded(value.take());
            }
        }
        _ => {}
    }
    schema
}

/// One op of `edit_page`. The list (`full` false) says a card in words;
/// a call is checked against its fields.
fn page_op_schema(full: bool) -> Value {
    let card = match full {
        true => json!({
            "type": "object",
            "properties": {
                "question": { "type": "string" },
                "answer": { "type": "string" },
                "cloze": { "type": "string" },
                "color": { "type": "string" }
            }
        }),
        false => json!({ "type": "object" }),
    };
    json!({
        "type": "object",
        "required": ["op"],
        "properties": {
            "op": { "type": "string", "enum": ["replace", "change", "insert", "append", "prepend", "remove", "cards", "alt"] },
            "find": { "type": "string", "description": "replace: the words to replace, anywhere in the page. change, remove, alt: the block" },
            "with": { "type": "string" },
            "all": { "type": "boolean", "description": "replace: every match" },
            "block": { "type": "string", "description": "A block id, instead of find" },
            "markdown": { "type": "string", "description": "change: the whole new block. insert, append, prepend: any number" },
            "kind": { "type": "string", "enum": ["paragraph", "heading1", "heading2", "heading3", "bulleted", "numbered", "check", "quote", "code", "card"], "description": "change" },
            "done": { "type": "boolean", "description": "change: ticks a checklist item" },
            "lang": { "type": "string", "description": "change: a code block's language" },
            "color": { "type": ["string", "null"], "description": "change: a card's colour" },
            "after": { "type": "string", "description": "insert: the block to add after" },
            "before": { "type": "string" },
            "section": { "type": "boolean", "description": "insert after a heading: after its whole section" },
            "under": { "type": "string", "description": "append, prepend, cards: a heading" },
            "cards": {
                "type": "array",
                "minItems": 1,
                "description": "Each {question, answer} or {cloze: \"Paris is in {{c1::France}}\"}",
                "items": card
            },
            "alt": { "type": ["string", "null"] }
        }
    })
}

/// The MCP `tools/list` entries `settings` allows.
pub fn tool_definitions(settings: &McpSettings) -> Vec<Value> {
    definitions(settings, false)
        .into_iter()
        .map(|mut tool| {
            tool["inputSchema"] = unbounded(tool["inputSchema"].take());
            tool
        })
        .collect()
}

/// The tools with every field of every argument and its words, as calls
/// are checked: what `flumen help <tool>` shows. Fields only for a switch
/// that is off are left out, as in the MCP list.
pub fn full_tool_definitions(settings: &McpSettings) -> Vec<Value> {
    let mut tools = definitions(settings, true);
    if !settings.can_trash() {
        for tool in &mut tools {
            let field = match tool["name"].as_str() {
                Some("browse") => "trash",
                Some("search") => "in_trash",
                _ => continue,
            };
            if let Some(props) = tool["inputSchema"]["properties"].as_object_mut() {
                props.remove(field);
            }
        }
    }
    tools
}

/// The schema a call to `name` is checked against: the listed one, with
/// every item's fields spelled out.
pub(super) fn input_schema(settings: &McpSettings, name: &str) -> Option<Value> {
    definitions(settings, true)
        .into_iter()
        .find(|tool| tool["name"] == name)
        .map(|tool| tool["inputSchema"].clone())
}

/// Why `name` can't be called: it is switched off, or it is no tool.
pub(super) fn not_a_tool(settings: &McpSettings, name: &str) -> String {
    let all = McpSettings {
        enabled: true,
        notes_access: crate::mcp::NotesAccess::ReadWrite,
        allow_tasks: true,
        allow_timer: true,
        allow_trash: true,
        ..settings.clone()
    };
    let names = |settings: &McpSettings| -> Vec<String> {
        definitions(settings, false)
            .iter()
            .filter_map(|tool| tool["name"].as_str().map(str::to_owned))
            .collect()
    };
    if !names(&all).iter().any(|known| known == name) {
        return format!(
            "{name:?} isn't a Flumen tool; the tools are {}",
            names(settings).join(", ")
        );
    }
    let what = match name {
        "trash" | "restore" => {
            return match super::require_trash(settings) {
                Err(why) => why,
                Ok(()) => format!("{name} is off"),
            };
        }
        "tasks" | "create_task" | "update_task" => super::require_tasks(settings),
        "timer" => super::require_timer(settings),
        "browse" | "search" | "read" | "view" => super::require_read(settings),
        _ => super::require_write(settings),
    };
    what.err().unwrap_or_else(|| format!("{name} is off"))
}

fn definitions(settings: &McpSettings, full: bool) -> Vec<Value> {
    if !settings.enabled {
        return Vec::new();
    }
    let mut tools = Vec::new();
    let trash = settings.can_trash();

    tools.push(json!({
        "name": "context",
        "description": "What to know before a task: whether setup has run, the user's Always preferences and topic names, the project folder and its Index, where new notes go, and what this connection may do. Call it first.",
        "annotations": reads(),
        "inputSchema": {
            "type": "object",
            "properties": {
                "model": { "type": "string", "description": "Your model's name, shown in note history" }
            }
        }
    }));

    if settings.notes_access.can_read() {
        let mut browse = json!({
            "folder": { "type": "string", "description": "A path like \"Projects/Flumen\"; \"\" is the top level" },
            "depth": { "type": "integer", "minimum": 1, "maximum": 4, "description": "Levels of folders, 1 to 4 (default 1)" },
            "filter": { "type": "string", "description": "A saved filter's name" },
            "detail": detail()
        });
        let mut search = json!({
            "query": { "type": "string" },
            "folder": { "type": "string" },
            "tags": { "type": "array", "items": { "type": "string" }, "description": "Tags a note must all carry" },
            "kind": { "type": "string", "enum": ["page", "canvas", "pdf"] },
            "filter": { "type": "string" },
            "limit": { "type": "integer", "minimum": 1, "maximum": 50, "description": "Notes, up to 50 (default 10)" },
            "detail": detail()
        });
        // Checked always, so a call with the Trash off is told why.
        if full || trash {
            browse["trash"] = json!({ "type": "boolean", "description": "List the Trash instead, with days_left" });
            search["in_trash"] = json!({ "type": "boolean" });
        }
        tools.push(json!({
            "name": "browse",
            "description": "List a folder: its Index line, its folders, and its notes, newest first. With no folder: the project folder, or the top level, plus recent notes, tags, and saved filters. Only what is shared with AI apps shows.",
            "annotations": reads(),
            "inputSchema": { "type": "object", "properties": browse }
        }));
        tools.push(json!({
            "name": "search",
            "description": "Find notes that hold every word of the query, best first, each with its matching lines.",
            "annotations": reads(),
            "inputSchema": { "type": "object", "properties": search, "required": ["query"] }
        }));
        tools.push(json!({
            "name": "read",
            "description": "Read a note by path or id: a page as Markdown, a note space as canvas JSON with its layout checks. Also gives its links, backlinks, and its folder's Index.",
            "annotations": reads(),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "note": { "type": "string", "description": "A path like \"Projects/Flumen/Plans/Sync plan\", or an id" },
                    "from": { "type": "string", "description": "Pages: the next_from a cut-off read gave" },
                    "max_blocks": { "type": "integer", "minimum": 1, "maximum": 2000, "description": "Pages: default 400" },
                    "blocks": { "type": "boolean", "description": "Also list blocks as {id, kind, preview}, cards with their schedules" },
                    "images": { "type": "boolean", "description": "Also attach up to 6 of its images as pictures" },
                    "detail": detail()
                },
                "required": ["note"]
            }
        }));
        let crop = match full {
            true => {
                json!({ "type": "object", "properties": { "x": { "type": "integer", "minimum": 0 }, "y": { "type": "integer", "minimum": 0 }, "width": { "type": "integer", "minimum": 1 }, "height": { "type": "integer", "minimum": 1 } }, "required": ["x", "y", "width", "height"] })
            }
            false => {
                json!({ "type": "object", "description": "{x, y, width, height}: part of the image, in its pixels" })
            }
        };
        tools.push(json!({
            "name": "view",
            "description": "See a picture: a note space as drawn, or, with image, one image in a note.",
            "annotations": reads(),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "note": { "type": "string" },
                    "image": { "type": "string", "description": "A box id, block id, or image hash" },
                    "crop": crop,
                    "max_side": { "type": "integer", "minimum": 64, "maximum": 4096, "description": "Longest side in px (default 1568)" },
                    "background": { "type": "string", "enum": ["light", "dark", "transparent"] }
                },
                "required": ["note"]
            }
        }));
    }

    if settings.notes_access.can_write() {
        let folder = json!({ "type": "string", "description": "A path, made if missing; \"\" is the top level. Default: the project folder" });
        tools.push(json!({
            "name": "create_page",
            "description": "Make a note page from Markdown, with [[Note title]] links, ==highlight==, ~~strike~~, images as ![alt](C:\\path\\shot.png), and flashcards (`?? Question` with the answer on the next lines; `?? Paris is in {{c1::France}}` for cloze).",
            "annotations": writes(),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "title": { "type": "string", "description": "Left out, the note is named after its first line" },
                    "markdown": { "type": "string" },
                    "file": { "type": "string", "description": "Instead of markdown: the full path of a .md or .txt file on this PC" },
                    "folder": folder,
                    "tags": strings(),
                    "detail": detail()
                }
            }
        }));
        let canvas = match full {
            true => canvas_schema(),
            // Each list's own line says what its items take, and what a
            // shape says once a box and a line don't say again.
            false => {
                let mut listed = bare(canvas_schema());
                let nodes = &mut listed["properties"]["nodes"]["items"]["properties"];
                nodes["gradient"] = json!({ "type": "object" });
                // `type` is only there so a box copied from a read is taken.
                if let Some(fields) = nodes.as_object_mut() {
                    fields.remove("type");
                }
                for said in ["strokeWidth", "dash", "rough", "toSide", "toEnd", "layer"] {
                    listed["properties"]["edges"]["items"]["properties"][said] =
                        json!({ "type": "string" });
                }
                for list in ["nodes", "shapes"] {
                    if let Some(fields) =
                        listed["properties"][list]["items"]["properties"].as_object_mut()
                    {
                        for key in BESIDE {
                            fields.remove(key);
                        }
                    }
                }
                // The shapes' own line says these, and the boxes' list
                // gives layer's values.
                let shape = &mut listed["properties"]["shapes"]["items"]["properties"];
                shape["gradient"] = json!({ "type": "object" });
                shape["layer"] = json!({ "type": "string" });
                // The edges' line names its ends.
                if let Some(fields) =
                    listed["properties"]["edges"]["items"]["properties"].as_object_mut()
                {
                    for end in ["fromNode", "fromShape", "fromPoint", "toNode", "toShape", "toPoint"] {
                        fields.remove(end);
                    }
                }
                listed
            }
        };
        let mut create = json!({
            "canvas": canvas,
            "title": { "type": "string" },
            "folder": { "type": "string" },
            "tags": strings()
        });
        layout_fields(&mut create, false);
        tools.push(json!({
            "name": "create_canvas",
            "description": "Make a note space: a diagram of boxes, shapes, and lines. The reply gives each item's id, place, and size, and overlaps, hidden, crossings, and warnings to fix.",
            "annotations": writes(),
            "inputSchema": { "type": "object", "properties": create, "required": ["canvas"] }
        }));
        tools.push(json!({
            "name": "edit_page",
            "description": "Change a note page with ops, in order, all or none, as one undo step. find, after, before, and under name a block by exact text in it, as the page was before the call.",
            "annotations": removes(),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "note": { "type": "string" },
                    "ops": { "type": "array", "minItems": 1, "maxItems": 200, "items": page_op_schema(full) }
                },
                "required": ["note", "ops"]
            }
        }));
        let items = |item: Value, update: Value| -> (Value, Value) {
            match full {
                true => (item, update),
                false => (
                    json!({ "type": "object" }),
                    json!({ "type": "object", "required": ["id"] }),
                ),
            }
        };
        let (node, node_update) = items(
            node_schema(),
            update_of(
                node_schema(),
                &["color", "background", "alt"],
                &["image", "type"],
            ),
        );
        let (shape, shape_update) = items(
            shape_schema(),
            update_of(shape_schema(), &["label"], &["kind"]),
        );
        let (edge, edge_update) = items(edge_schema(), update_of(edge_schema(), &["label"], &[]));
        let mut edit = json!({
            "note": { "type": "string" },
            "add_nodes": { "type": "array", "items": node, "description": "As in create_canvas" },
            "add_shapes": { "type": "array", "items": shape },
            "add_edges": { "type": "array", "items": edge },
            "update_nodes": { "type": "array", "items": node_update, "description": "Each an id and the fields to change; null clears color, background, or alt" },
            "update_shapes": { "type": "array", "items": shape_update, "description": "Not kind; null label removes it" },
            "update_edges": { "type": "array", "items": edge_update, "description": "A new from*/to* or side moves that end" },
            "remove": { "type": "array", "items": { "type": "string" }, "description": "Ids of boxes, shapes, and lines; lines to a removed item go too" },
            "relayout": { "type": "array", "items": { "type": "string" }, "description": "Ids to lay out again; the rest stay" },
            "pinned": { "type": "array", "items": { "type": "string" }, "description": "Or ids to keep; the rest is laid out" }
        });
        layout_fields(&mut edit, !full);
        if !full {
            // Their items are said in create_canvas and in each line.
            for list in ["add_nodes", "add_shapes", "add_edges", "relayout", "pinned"] {
                if let Some(fields) = edit[list].as_object_mut() {
                    fields.remove("items");
                }
            }
        }
        tools.push(json!({
            "name": "edit_canvas",
            "description": "Change a note space as one undo step: add boxes, shapes, and lines, update them by id, remove them. Replies as create_canvas does, for what it touched.",
            "annotations": removes(),
            "inputSchema": { "type": "object", "properties": edit, "required": ["note"] }
        }));
        tools.push(json!({
            "name": "organize",
            "description": "Move, rename, and tag notes. Kept in note history, not in undo.",
            "annotations": writes(),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "notes": notes_list(),
                    "move_to": { "type": "string", "description": "A folder path, made if missing; \"\" is the top level" },
                    "rename": { "type": "string", "description": "A new title, for one note" },
                    "add_tags": strings(),
                    "remove_tags": strings()
                },
                "required": ["notes"]
            }
        }));
        // The common jobs, one call each, placed and named as the
        // top-level Index's Places section says.
        let project = json!({ "type": "string" });
        tools.push(json!({
            "name": "note",
            "description": "Save a quick note where the user keeps them.",
            "annotations": writes(),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "text": { "type": "string" },
                    "title": { "type": "string" },
                    "tags": strings()
                },
                "required": ["text"]
            }
        }));
        tools.push(json!({
            "name": "log",
            "description": "Add an entry to a project's Log (default: this connection's project), made if missing.",
            "annotations": writes(),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "text": { "type": "string", "description": "Starts with the date, as the user writes dates" },
                    "project": project.clone()
                },
                "required": ["text"]
            }
        }));
        tools.push(json!({
            "name": "decide",
            "description": "Record a decision as the project's next numbered decision page.",
            "annotations": writes(),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "title": { "type": "string", "description": "Without a number" },
                    "markdown": { "type": "string" },
                    "project": project.clone()
                },
                "required": ["title", "markdown"]
            }
        }));
        tools.push(json!({
            "name": "tick",
            "description": "Tick a checklist item and add a step beside it, as one undo step.",
            "annotations": writes(),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "step": { "type": "string", "description": "Its text or a unique part" },
                    "block": { "type": "string", "description": "Or its id" },
                    "note": { "type": "string", "description": "Default: the project's Roadmap" },
                    "project": project,
                    "done": { "type": "boolean", "description": "false unticks" },
                    "add_after": { "type": "string", "description": "A new step's text" },
                    "add_before": { "type": "string", "description": "Same, before" }
                }
            }
        }));
        if trash {
            tools.push(json!({
                "name": "trash",
                "description": "Move notes to the Flumen Trash, where they stay 30 days. One note not found and nothing moves.",
                "annotations": removes(),
                "inputSchema": { "type": "object", "properties": { "notes": notes_list() }, "required": ["notes"] }
            }));
            tools.push(json!({
                "name": "restore",
                "description": "Bring notes back from the Trash as they were (browse with trash lists them).",
                "annotations": writes(),
                "inputSchema": { "type": "object", "properties": { "notes": notes_list() }, "required": ["notes"] }
            }));
        }
    }

    if settings.allow_tasks {
        let estimate = "Like 30m, 1h 15m, or minutes";
        let repeat = "daily, weekly, monthly, yearly, or like \"every 2 weeks\"; needs due";
        tools.push(json!({
            "name": "tasks",
            "description": "List tasks: the list (all, today, upcoming) or the board's cards by column.",
            "annotations": reads(),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "view": { "type": "string", "enum": ["all", "today", "upcoming", "board"], "description": "Default all" },
                    "column": { "type": "string", "description": "A board column's name" },
                    "label": { "type": "string" },
                    "include_done": { "type": "boolean" },
                    "detail": detail()
                }
            }
        }));
        tools.push(json!({
            "name": "create_task",
            "description": "Add a task to the list, or, with column, description, checklist, or labels, a card to the board.",
            "annotations": writes(),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "title": { "type": "string" },
                    "due": { "type": "string", "description": "Like 2026-11-27" },
                    "column": { "type": "string", "description": "Default: the board's first column" },
                    "description": { "type": "string" },
                    "checklist": strings(),
                    "estimate": { "type": ["string", "integer"], "description": estimate },
                    "repeat": { "type": "string", "description": repeat },
                    "labels": strings()
                },
                "required": ["title"]
            }
        }));
        tools.push(json!({
            "name": "update_task",
            "description": "Change a task or a card. null clears due, estimate, or repeat.",
            "annotations": writes(),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "task": { "type": "string", "description": "Its id, or its exact title" },
                    "title": { "type": "string" },
                    "done": { "type": "boolean" },
                    "due": { "type": ["string", "null"] },
                    "column": { "type": "string", "description": "Moves a card" },
                    "description": { "type": "string" },
                    "add_checklist": strings(),
                    "tick": { "type": "string", "description": "A checklist step's text, to check it" },
                    "estimate": { "type": ["string", "integer", "null"] },
                    "repeat": { "type": ["string", "null"] },
                    "labels": { "type": "array", "items": { "type": "string" }, "description": "The card's labels, replacing those it has" }
                },
                "required": ["task"]
            }
        }));
    }

    if settings.allow_timer {
        tools.push(json!({
            "name": "timer",
            "description": "Read the Focus timer, or control it with action. mode applies while it is idle.",
            "annotations": writes(),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["start", "pause", "resume", "stop", "reset", "start_next"] },
                    "mode": { "type": "string", "enum": ["pomodoro", "countdown", "stopwatch"] }
                }
            }
        }));
    }

    tools
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::{NotesAccess, validate};

    pub(crate) fn all_on() -> McpSettings {
        McpSettings {
            enabled: true,
            notes_access: NotesAccess::ReadWrite,
            allow_tasks: true,
            allow_timer: true,
            allow_trash: true,
            allowlist_tag: "ai".into(),
            ..McpSettings::default()
        }
    }

    fn names(settings: &McpSettings) -> Vec<String> {
        tool_definitions(settings)
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_owned())
            .collect()
    }

    /// What the check says about calling `tool` with `args`.
    fn check(tool: &str, args: Value) -> Result<(), String> {
        let schema = input_schema(&all_on(), tool).unwrap();
        validate::check_args(tool, &schema, &args)
    }

    #[test]
    fn the_full_list_gives_every_field_of_a_box_shape_and_line() {
        let settings = McpSettings {
            enabled: true,
            notes_access: NotesAccess::ReadWrite,
            ..McpSettings::default()
        };
        let tools = full_tool_definitions(&settings);
        let tool = |name: &str| tools.iter().find(|t| t["name"] == name).unwrap().clone();
        let create = tool("create_canvas");
        let nodes = &create["inputSchema"]["properties"]["canvas"]["properties"]["nodes"];
        assert_eq!(
            nodes["items"]["properties"]["text"]["description"],
            "Markdown"
        );
        assert!(
            nodes["items"]["properties"]["gradient"]["properties"]["direction"]["enum"].is_array()
        );
        let edit = tool("edit_canvas");
        let props = &edit["inputSchema"]["properties"];
        for list in ["add_nodes", "add_shapes", "add_edges"] {
            assert_eq!(props[list]["items"]["type"], "object", "{list}");
            assert!(props[list]["items"]["properties"].is_object(), "{list}");
        }
        assert!(props["add_edges"]["items"]["properties"]["dash"]["enum"].is_array());
        // A switch that is off adds no field, and the MCP list stays short.
        let browse = tool("browse");
        assert!(browse["inputSchema"]["properties"].get("trash").is_none());
        let listed = tool_definitions(&settings);
        let listed_edit = listed.iter().find(|t| t["name"] == "edit_canvas").unwrap();
        assert!(
            listed_edit["inputSchema"]["properties"]["add_nodes"]["items"]
                .get("properties")
                .is_none()
        );
    }

    #[test]
    fn the_tool_list_fits_its_budget() {
        let tools = json!({ "tools": tool_definitions(&all_on()) }).to_string();
        let mut sizes: Vec<(usize, String)> = tool_definitions(&all_on())
            .iter()
            .map(|t| (t.to_string().len(), t["name"].as_str().unwrap().to_owned()))
            .collect();
        sizes.sort();
        eprintln!("tools/list {} chars: {sizes:?}", tools.len());
        assert!(
            tools.len() <= 15_500,
            "tools/list is {} characters",
            tools.len()
        );
    }

    #[test]
    fn the_twenty_tools_are_listed_by_what_is_switched_on() {
        assert_eq!(
            names(&all_on()),
            [
                "context",
                "browse",
                "search",
                "read",
                "view",
                "create_page",
                "create_canvas",
                "edit_page",
                "edit_canvas",
                "organize",
                "note",
                "log",
                "decide",
                "tick",
                "trash",
                "restore",
                "tasks",
                "create_task",
                "update_task",
                "timer"
            ]
        );
        assert!(tool_definitions(&McpSettings::default()).is_empty());
        let read_only = McpSettings {
            notes_access: NotesAccess::ReadOnly,
            allow_tasks: false,
            allow_timer: false,
            ..all_on()
        };
        assert_eq!(
            names(&read_only),
            ["context", "browse", "search", "read", "view"]
        );
        let no_trash = McpSettings {
            allow_trash: false,
            ..all_on()
        };
        assert!(!names(&no_trash).contains(&"trash".to_owned()));
        assert!(!names(&no_trash).contains(&"restore".to_owned()));
        // The Trash list is offered only with the switch, and checked
        // always, so a call with it off is told why.
        let browse = |settings: &McpSettings| {
            tool_definitions(settings)
                .into_iter()
                .find(|t| t["name"] == "browse")
                .unwrap()["inputSchema"]["properties"]
                .clone()
        };
        assert!(browse(&all_on()).get("trash").is_some());
        assert!(browse(&no_trash).get("trash").is_none());
        assert!(
            input_schema(&no_trash, "browse").unwrap()["properties"]
                .get("trash")
                .is_some()
        );
        // A tool that is off says how to turn it on; a made-up one lists
        // the tools there are.
        assert!(not_a_tool(&no_trash, "trash").contains("the Trash is off"));
        assert!(not_a_tool(&read_only, "create_page").contains("only read"));
        assert!(not_a_tool(&read_only, "tasks").contains("tasks are off"));
        assert!(not_a_tool(&read_only, "timer").contains("the timer is off"));
        let made_up = not_a_tool(&read_only, "read_note");
        assert!(
            made_up.contains("isn't a Flumen tool") && made_up.contains("browse, search, read"),
            "{made_up}"
        );
    }

    #[test]
    fn every_tool_is_short_plain_and_takes_its_first_required_argument_first() {
        let first = |name: &str| {
            tool_definitions(&all_on())
                .into_iter()
                .find(|t| t["name"] == name)
                .unwrap()["inputSchema"]["required"][0]
                .clone()
        };
        for (tool, arg) in [
            ("search", "query"),
            ("read", "note"),
            ("view", "note"),
            ("create_canvas", "canvas"),
            ("edit_page", "note"),
            ("edit_canvas", "note"),
            ("organize", "notes"),
            ("trash", "notes"),
            ("restore", "notes"),
            ("create_task", "title"),
            ("update_task", "task"),
        ] {
            assert_eq!(first(tool), json!(arg), "{tool}");
        }
        for tool in tool_definitions(&all_on()) {
            let name = tool["name"].as_str().unwrap();
            let about = tool["description"].as_str().unwrap();
            assert!(!about.contains("Claude"), "{name}: {about}");
            assert!(tool["annotations"].is_object(), "{name}");
            assert_eq!(tool["annotations"]["openWorldHint"], json!(false), "{name}");
            // Every schema is a closed object, so a stray field is an error.
            let mut args = json!({ "zzz_stray": 1 });
            for field in tool["inputSchema"]["required"]
                .as_array()
                .into_iter()
                .flatten()
            {
                args[field.as_str().unwrap()] = json!("x");
            }
            let err = check(name, args).unwrap_err();
            assert!(
                err.contains("zzz_stray") || err.contains("must be"),
                "{name}: {err}"
            );
        }
        let hint = |name: &str, key: &str| {
            tool_definitions(&all_on())
                .into_iter()
                .find(|t| t["name"] == name)
                .unwrap()["annotations"][key]
                .clone()
        };
        for read in ["context", "browse", "search", "read", "view", "tasks"] {
            assert_eq!(hint(read, "readOnlyHint"), json!(true), "{read}");
        }
        for removes in ["edit_page", "edit_canvas", "trash"] {
            assert_eq!(hint(removes, "destructiveHint"), json!(true), "{removes}");
        }
        for adds in [
            "create_page",
            "create_canvas",
            "organize",
            "restore",
            "timer",
        ] {
            assert_eq!(hint(adds, "destructiveHint"), json!(false), "{adds}");
        }
    }

    #[test]
    fn calls_are_checked_against_every_field_while_the_list_stays_short() {
        // The list names the canvas item fields once, in create_canvas.
        let listed = tool_definitions(&all_on());
        let edit = listed.iter().find(|t| t["name"] == "edit_canvas").unwrap();
        assert_eq!(
            edit["inputSchema"]["properties"]["update_nodes"]["items"],
            json!({ "type": "object", "required": ["id"] })
        );
        let create = listed
            .iter()
            .find(|t| t["name"] == "create_canvas")
            .unwrap();
        let shape = &create["inputSchema"]["properties"]["canvas"]["properties"]["shapes"]["items"]
            ["properties"];
        assert_eq!(
            shape["kind"]["enum"],
            json!(["rectangle", "diamond", "ellipse", "frame"])
        );
        assert!(shape["gradient"].is_object() && shape["title"].is_object());
        let err = |tool, args| check(tool, args).unwrap_err();
        assert!(
            err(
                "edit_canvas",
                json!({ "note": "x", "add_nodes": [{ "colour": "red" }] })
            )
            .contains("in add_nodes[0]; did you mean \"color\"?")
        );
        assert!(
            err(
                "edit_canvas",
                json!({ "note": "x", "update_shapes": [{ "id": "a", "kind": "diamond" }] })
            )
            .contains("unknown field \"kind\"")
        );
        assert_eq!(
            check(
                "edit_canvas",
                json!({ "note": "x", "update_nodes": [{ "id": "a", "background": null, "gradient": null }] })
            ),
            Ok(())
        );
        assert!(
            err(
                "edit_page",
                json!({ "note": "x", "ops": [{ "op": "update_block" }] })
            )
            .starts_with("ops[0].op must be one of: \"replace\", \"change\"")
        );
        assert_eq!(
            err("search", json!({ "query": "a", "tags": "atlas" })),
            "tags must be an array of strings, got a string; use [\"atlas\"]"
        );
        assert!(err("read", json!({})).contains("missing required field \"note\""));
        assert!(err("trash", json!({ "notes": [] })).contains("at least 1"));
        let many: Vec<String> = (0..51).map(|n| format!("n{n}")).collect();
        assert!(check("organize", json!({ "notes": many })).is_err());
        assert_eq!(
            check("create_task", json!({ "title": "t", "estimate": 30 })),
            Ok(())
        );
        assert_eq!(
            check("create_task", json!({ "title": "t", "estimate": "1h 15m" })),
            Ok(())
        );
        assert_eq!(
            check(
                "update_task",
                json!({ "task": "t", "due": null, "repeat": null })
            ),
            Ok(())
        );
        // A node copied from a read keeps its JSON Canvas type.
        assert_eq!(
            check(
                "create_canvas",
                json!({ "canvas": { "nodes": [{ "type": "text", "text": "a" }] } })
            ),
            Ok(())
        );
    }
}
