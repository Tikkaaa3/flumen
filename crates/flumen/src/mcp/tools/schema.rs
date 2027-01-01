//! The tool list: each tool's name, one-line description, and input
//! schema, as `tools/list` gives them and as every call is checked.
//!
//! A tool that is switched off in Settings isn't listed. Each tool's first
//! required argument comes first in `required`, which the `flumen` command
//! takes without its name.

use serde_json::{Value, json};

use crate::mcp::settings::McpSettings;
use crate::mcp::words::THIS_COMPUTER;

// Annotations give only what differs from the MCP defaults (readOnlyHint
// false, destructiveHint true, idempotentHint false), so a client asks
// before a change that can remove what is there. openWorldHint is left at
// its default: no client acts on it, and the list's room is better spent.

fn reads() -> Value {
    json!({ "readOnlyHint": true })
}

fn writes() -> Value {
    json!({ "destructiveHint": false })
}

/// A write that can remove what is there, so clients ask first: the
/// default, so it says nothing.
fn removes() -> Value {
    json!({})
}

fn strings() -> Value {
    json!({ "type": "array", "items": { "type": "string" } })
}

fn notes_list() -> Value {
    json!({ "type": "array", "items": { "type": "string" }, "minItems": 1, "maxItems": 50, "description": "Paths" })
}

/// The notes a task is linked to or unlinked from: none is no error.
fn links() -> Value {
    json!({ "type": "array", "items": { "type": "string" }, "maxItems": 50 })
}

fn detail() -> Value {
    json!({ "type": "string", "enum": ["full"] })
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
            "id": { "type": "string", "description": "A key naming it in each call" },
            "text": { "type": "string", "description": "Markdown" },
            "image": { "type": "string", "description": format!("Makes an image box: an image file's full path on {THIS_COMPUTER}, or an image hash") },
            "alt": { "type": "string" },
            "type": { "type": "string", "enum": ["text", "file"] },
            "x": { "type": "number" },
            "y": { "type": "number" },
            "width": { "type": "number", "description": "Default 320" },
            "height": { "type": "number", "description": "Least height; text can grow it" },
            "note": { "type": "string", "description": "Makes a note card for this note path" },
            "url": { "type": "string", "description": "Makes a link card; never fetched" },
            "title": { "type": "string", "description": "A link card's title" },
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

/// Style fields few diagrams use, which the list leaves off its boxes,
/// shapes, and lines to stay short: every call takes them, `flumen help`
/// shows them, and a call with a wrong field is told every field there is.
const RARE_STYLE: [&str; 13] = [
    "angle",
    "strokeWidth",
    "dash",
    "rough",
    "round",
    "opacity",
    "layer",
    "labelPosition",
    "gradient",
    "fromSide",
    "toSide",
    "fromEnd",
    "toEnd",
];

/// The fields that lay a note space out, on create_canvas and
/// edit_canvas.
/// The list says them once, on create_canvas.
fn layout_fields(props: &mut Value, said: bool) {
    match said {
        false => {
            props["layout"] = json!({ "type": "string", "enum": ["auto", "manual"], "description": "Default auto: Flumen places what has no x and y" });
            props["direction"] =
                json!({ "type": "string", "enum": ["down", "right", "up", "left"] });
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
                "description": format!("Boxes: id (your key for it in every call), text (Markdown) or image (a file's full path), x and y (top-left), color (border) and background ({COLORS}). Boxes and shapes take below, rightOf, above, or leftOf (a key) with gap")
            },
            "shapes": {
                "type": "array",
                "items": shape_schema(),
                "description": "label is Markdown centred on the shape; a frame is a titled area behind what it holds"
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
    let mut op = json!({
        "type": "object",
        "required": ["op"],
        "properties": {
            "op": { "type": "string", "enum": ["replace", "change", "insert", "append", "prepend", "remove", "cards", "alt"] },
            "find": { "type": "string", "description": "replace: words anywhere. Else: the block" },
            "with": { "type": "string" },
            "all": { "type": "boolean", "description": "replace: every match" },
            "block": { "type": "string" },
            "markdown": { "type": "string", "description": "change: the whole block" },
            "kind": { "type": "string", "enum": ["paragraph", "heading1", "heading2", "heading3", "bulleted", "numbered", "check", "quote", "code", "card"] },
            "done": { "type": "boolean" },
            "lang": { "type": "string" },
            "color": { "type": ["string", "null"] },
            "after": { "type": "string" },
            "before": { "type": "string" },
            "section": { "type": "boolean", "description": "after a heading's whole section" },
            "under": { "type": "string", "description": "append, prepend, cards: a heading" },
            "cards": {
                "type": "array",
                "minItems": 1,
                "description": "Each {question, answer} or {cloze: \"Paris is in {{c1::France}}\"}",
                "items": card
            },
            "alt": { "type": ["string", "null"] }
        }
    });
    // Rare fields: help shows them, and every call takes them.
    if !full && let Some(props) = op["properties"].as_object_mut() {
        for rare in ["lang", "color", "section", "alt", "block"] {
            props.remove(rare);
        }
        // A wrong kind is told the kinds there are.
        if let Some(kind) = props.get_mut("kind").and_then(Value::as_object_mut) {
            kind.remove("enum");
        }
    }
    op
}

/// The MCP `tools/list` entries `settings` allows.
pub fn tool_definitions(settings: &McpSettings) -> Vec<Value> {
    definitions(settings, false)
        .into_iter()
        .map(|mut tool| {
            let name = tool["name"].as_str().unwrap_or_default().to_owned();
            if let Some(props) = tool["inputSchema"]["properties"].as_object_mut() {
                for (_, field) in UNLISTED.iter().filter(|(of, _)| *of == name) {
                    props.remove(*field);
                }
            }
            tool["inputSchema"] = unbounded(tool["inputSchema"].take());
            // A tool whose hints are all the defaults says none.
            if tool["annotations"]
                .as_object()
                .is_some_and(serde_json::Map::is_empty)
                && let Some(fields) = tool.as_object_mut()
            {
                fields.remove("annotations");
            }
            tool
        })
        .collect()
}

/// The most characters the MCP tool list may take, and the share of it the
/// two diagram tools may take; the other tools share the rest, so neither
/// part grows into the other's room. 12,000 at first; 13,100 since AI apps
/// reach reminders, deleting tasks, card colours, the `board` tool, stars,
/// page covers, and the timer's settings; 13,500 since they reach how
/// flashcards were graded.
#[cfg(test)]
pub(super) const LIST_MAX: usize = 13_500;
#[cfg(test)]
pub(super) const DIAGRAM_SHARE: usize = 3_320;

/// How many characters of a tool list the diagram tools take, and how many
/// the whole list less them.
#[cfg(test)]
pub(super) fn list_shares(tools: &[Value]) -> (usize, usize) {
    let whole = json!({ "tools": tools }).to_string().len();
    let diagrams: usize = tools
        .iter()
        .filter(|tool| matches!(tool["name"].as_str(), Some("create_canvas" | "edit_canvas")))
        .map(|tool| tool.to_string().len() + 1)
        .sum();
    (diagrams, whole - diagrams)
}

/// Fields the MCP list leaves out to stay short, which every call still
/// takes and `flumen help` shows: what a reply or an error names when it is
/// needed (a cut-off read's `next_from`), and what few jobs use.
const UNLISTED: [(&str, &str); 31] = [
    ("edit_page", "detail"),
    ("create_page", "rules"),
    ("browse", "detail"),
    ("browse", "filter"),
    ("search", "filter"),
    ("search", "kind"),
    ("search", "limit"),
    ("search", "detail"),
    ("read", "from"),
    ("read", "max_blocks"),
    ("read", "images"),
    ("read", "blocks"),
    ("read", "detail"),
    ("create_page", "detail"),
    ("create_page", "if_exists"),
    ("create_page", "project"),
    ("create_page", "log"),
    ("create_canvas", "log"),
    ("create_canvas", "project"),
    ("create_canvas", "detail"),
    ("edit_canvas", "detail"),
    ("decide", "status"),
    ("decide", "project"),
    ("decide", "log"),
    ("tick", "block"),
    ("tick", "add_before"),
    ("tick", "project"),
    ("tick", "log"),
    ("cards", "limit"),
    ("tasks", "include_done"),
    ("tasks", "detail"),
];

/// The tools with every field of every argument and its words, as calls
/// are checked: what `flumen help <tool>` shows. Fields only for a switch
/// that is off are left out, as in the MCP list.
pub fn full_tool_definitions(settings: &McpSettings) -> Vec<Value> {
    let mut tools = definitions(settings, true);
    // The flumen command takes the token a crucial change to a shared note
    // asked about. The MCP list leaves it out, for its size: any call
    // takes it all the same.
    for tool in &mut tools {
        if super::READS_ONLY.contains(&tool["name"].as_str().unwrap_or_default()) {
            continue;
        }
        if let Some(props) = tool["inputSchema"]["properties"].as_object_mut() {
            props.insert(
                "confirm".into(),
                json!({
                    "type": "string",
                    "description": "The token a needs_confirmation reply gave, once the user said yes"
                }),
            );
        }
    }
    let (trash, read) = (settings.can_trash(), settings.notes_access.can_read());
    for tool in &mut tools {
        let off: &[&str] = match tool["name"].as_str() {
            Some("browse") if !trash => &["trash"],
            Some("search") if !trash => &["in_trash"],
            Some("create_task") if !read => &["notes"],
            Some("update_task") if !read => &["add_notes", "remove_notes"],
            _ => continue,
        };
        if let Some(props) = tool["inputSchema"]["properties"].as_object_mut() {
            for field in off {
                props.remove(*field);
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
    // The picture tool became read with render.
    if name == "view" {
        return "\"view\" is read now: read with note and render=true draws a note space, and image shows one image".into();
    }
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
        "tasks" | "create_task" | "update_task" | "board" => super::require_tasks(settings),
        "timer" => super::require_timer(settings),
        "setup" if !settings.notes_access.can_write() => {
            return super::setup::NEEDS_EDIT.to_owned();
        }
        "browse" | "search" | "read" | "cards" => super::require_read(settings),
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
        "description": "The project's places, next decision number, and this connection's access; only when work needs them.",
        "annotations": reads(),
        "inputSchema": { "type": "object", "properties": {
            "project": { "type": "string" }
        } }
    }));

    if settings.notes_access.can_read() {
        let mut browse = json!({
            "folder": { "type": "string", "description": "\"\" is top level" },
            "depth": { "type": "integer", "minimum": 1, "maximum": 4 },
            "filter": { "type": "string", "description": "A saved filter's name" },
            "detail": detail()
        });
        let mut search = json!({
            "query": { "type": "string" },
            "folder": { "type": "string" },
            "tags": { "type": "array", "items": { "type": "string" } },
            "kind": { "type": "string", "enum": ["page", "canvas", "pdf"] },
            "filter": { "type": "string" },
            "limit": { "type": "integer", "minimum": 1, "maximum": 50, "description": "Default 10" },
            "detail": detail()
        });
        // Checked always, so a call with the Trash off is told why.
        if full || trash {
            browse["trash"] = json!({ "type": "boolean", "description": "The Trash instead" });
            search["in_trash"] = json!({ "type": "boolean" });
        }
        tools.push(json!({
            "name": "browse",
            "description": "List folder, project or root: Index, folders, newest notes.",
            "annotations": reads(),
            "inputSchema": { "type": "object", "properties": browse }
        }));
        tools.push(json!({
            "name": "search",
            "description": "Find notes holding every word, best first, with matching lines.",
            "annotations": reads(),
            "inputSchema": { "type": "object", "properties": search, "required": ["query"] }
        }));
        let mut read = json!({
            "note": { "type": ["string", "array"], "items": { "type": "string" }, "minItems": 1, "maxItems": 10, "description": "A path, or up to 10" },
            "from": { "type": "string", "description": "A cut read's next_from" },
            "max_blocks": { "type": "integer", "minimum": 1, "maximum": 2000 },
            "blocks": { "type": "boolean", "description": "List blocks with ids" },
            "images": { "type": "boolean", "description": "Up to 6 images" },
            "render": { "type": "boolean", "description": "A note space's picture instead" },
            "image": { "type": "string", "description": "One image: its box or block id" },
            "detail": detail()
        });
        // A picture's finer settings, for help and checking.
        if full {
            read["crop"] = json!({ "type": "object", "description": "With image: part of it, in its pixels", "properties": { "x": { "type": "integer", "minimum": 0 }, "y": { "type": "integer", "minimum": 0 }, "width": { "type": "integer", "minimum": 1 }, "height": { "type": "integer", "minimum": 1 } }, "required": ["x", "y", "width", "height"] });
            read["max_side"] = json!({ "type": "integer", "minimum": 64, "maximum": 4096, "description": "Longest side in px (default 1568)" });
            read["background"] =
                json!({ "type": "string", "enum": ["light", "dark", "transparent"] });
        }
        tools.push(json!({
            "name": "read",
            "description": "Read Markdown, boxes, lines and links.",
            "annotations": reads(),
            "inputSchema": { "type": "object", "properties": read, "required": ["note"] }
        }));
        tools.push(json!({
            "name": "cards",
            "description": "Flashcards the user studied, hardest first, with their grades.",
            "annotations": reads(),
            "inputSchema": { "type": "object", "properties": {
                "folder": { "type": "string" },
                "last_grade": { "type": ["string", "array"], "items": { "type": "string" }, "description": "again, hard, good, easy" },
                "since": { "type": "string", "description": "Studied since YYYY-MM-DD" },
                "limit": { "type": "integer", "minimum": 1, "maximum": super::study::MAX_CARDS, "description": "Default 20" }
            } }
        }));
    }

    if settings.notes_access.can_write() {
        let folder =
            json!({ "type": "string", "description": "Default: kind's place, or the project" });
        let log = json!({ "type": "boolean", "description": "false: no Log line" });
        let mut page = json!({
            "title": { "type": "string" },
            "markdown": { "type": "string" },
            "file": { "type": "string", "description": "Or a .md or .txt file's path" },
            "folder": folder,
            "tags": strings(),
            "kind": { "type": "string", "enum": ["plan", "research", "topic", "preference", "roadmap"], "description": "plan: goal, steps, open_questions. research: question, findings, sources (\"Title URL\"). topic: topic (Rust), summary, points, sources. preference: rule, topic. roadmap: milestone, steps ([x] marks done)" },
            "if_exists": { "type": "string", "enum": ["append"] },
            "project": { "type": "string" },
            "log": log.clone(),
            "detail": detail()
        });
        for (field, list) in [
            ("goal", false),
            ("steps", true),
            ("open_questions", true),
            ("question", false),
            ("findings", false),
            ("sources", true),
            ("topic", false),
            ("summary", false),
            ("points", true),
            ("rule", false),
            ("rules", true),
            ("milestone", false),
        ] {
            page[field] = match list {
                true => strings(),
                false => json!({ "type": "string" }),
            };
        }
        tools.push(json!({
            "name": "create_page",
            "description": "Create and log a page from Markdown or fields.",
            "annotations": writes(),
            "inputSchema": { "type": "object", "properties": page }
        }));
        let canvas = match full {
            true => canvas_schema(),
            // Each list's own line says what its items take, and what a
            // shape says once a box and a line don't say again.
            false => {
                let mut listed = bare(canvas_schema());
                let nodes = &mut listed["properties"]["nodes"]["items"]["properties"];
                // `type` is only there so a box copied from a read is taken,
                // few diagrams give a box a least `height`, and the canvas
                // rulebook teaches cards; `flumen help` shows them all.
                if let Some(fields) = nodes.as_object_mut() {
                    for field in ["type", "height", "note", "url", "title"] {
                        fields.remove(field);
                    }
                }
                for list in ["nodes", "shapes", "edges"] {
                    if let Some(fields) =
                        listed["properties"][list]["items"]["properties"].as_object_mut()
                    {
                        for key in BESIDE.iter().chain(&RARE_STYLE) {
                            fields.remove(*key);
                        }
                    }
                }
                // The edges' line names its ends.
                if let Some(fields) =
                    listed["properties"]["edges"]["items"]["properties"].as_object_mut()
                {
                    for end in [
                        "fromNode",
                        "fromShape",
                        "fromPoint",
                        "toNode",
                        "toShape",
                        "toPoint",
                    ] {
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
            "project": { "type": "string" },
            "tags": strings(),
            "log": log.clone(),
            "detail": detail()
        });
        layout_fields(&mut create, false);
        tools.push(json!({
            "name": "create_canvas",
            "description": "Make a note space: boxes, shapes, and lines, laid out and sized to fit. The reply says what to fix.",
            "annotations": writes(),
            "inputSchema": { "type": "object", "properties": create, "required": ["canvas"] }
        }));
        tools.push(json!({
            "name": "edit_page",
            "description": "Append Markdown or edit by text atomically. ?? lines are cards.",
            "annotations": removes(),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "note": { "type": "string" },
                    "append": { "type": "string" },
                    "under": { "type": "string" },
                    "ops": { "type": "array", "minItems": 1, "maxItems": 200, "items": page_op_schema(full) },
                    "detail": detail()
                },
                "required": ["note"]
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
        let mut update_node = update_of(
            node_schema(),
            &["color", "background", "alt"],
            &["image", "type"],
        );
        // A number, or null to let the text alone set the height again.
        update_node["properties"]["height"]["type"] = json!(["number", "null"]);
        // The colour of every flashcard in the box.
        update_node["properties"]["cardColor"] = json!({ "type": ["string", "null"] });
        let (node, node_update) = items(node_schema(), update_node);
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
            "insert": {
                "type": "array",
                "description": "{id, text, between: [a, b]} puts a box on line a -> b",
                "items": {
                    "type": "object",
                    "required": ["text", "between"],
                    "properties": {
                        "id": { "type": "string" },
                        "text": { "type": "string" },
                        "kind": { "type": "string", "enum": ["box", "rectangle", "diamond", "ellipse"] },
                        "color": { "type": "string" },
                        "between": { "type": "array", "items": { "type": "string" }, "minItems": 2, "maxItems": 2 }
                    }
                }
            },
            "update_nodes": { "type": "array", "items": node_update, "description": "Each a key or id and the fields to change; null clears a colour or alt" },
            "update_shapes": { "type": "array", "items": shape_update, "description": "Not kind; null label removes it" },
            "update_edges": { "type": "array", "items": edge_update, "description": "A new from*/to* or side moves that end" },
            "remove": { "type": "array", "items": { "type": "string" }, "description": "Keys or ids; a line also as a -> b" },
            "relayout": { "type": "array", "items": { "type": "string" }, "description": "Ids to lay out again; the rest stay" },
            "pinned": { "type": "array", "items": { "type": "string" }, "description": "Or ids to keep; the rest is laid out" },
            "detail": detail()
        });
        layout_fields(&mut edit, !full);
        if !full {
            // Their items are said in create_canvas and in each line.
            for list in [
                "add_nodes",
                "add_shapes",
                "add_edges",
                "relayout",
                "pinned",
                "insert",
            ] {
                if let Some(fields) = edit[list].as_object_mut() {
                    fields.remove("items");
                }
            }
        }
        tools.push(json!({
            "name": "edit_canvas",
            "description": "Change a note space as one undo step: add, update, or remove items by key or id.",
            "annotations": removes(),
            "inputSchema": { "type": "object", "properties": edit, "required": ["note"] }
        }));
        tools.push(json!({
            "name": "organize",
            "description": "Move, rename, tag, star notes; set a page's cover. Move, rename, remove shared folders.",
            "annotations": writes(),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "notes": notes_list(),
                    "folders": { "type": "array", "items": { "type": "string" } },
                    "move_to": { "type": "string", "description": "Made if missing; \"\": top level" },
                    "rename": { "type": "string", "description": "For one" },
                    "remove": { "type": "boolean" },
                    "add_tags": strings(),
                    "remove_tags": strings(),
                    "star": { "type": "boolean" },
                    "cover": { "type": ["string", "null"], "description": "An image file's full path" }
                }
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
            "description": "Add a dated line to the project's Log for work outside Flumen.",
            "annotations": writes(),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "text": { "type": "string" },
                    "project": project.clone()
                },
                "required": ["text"]
            }
        }));
        tools.push(json!({
            "name": "decide",
            "description": "Record the project's next numbered decision, with Status and Log lines.",
            "annotations": writes(),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "title": { "type": "string", "description": "Without a number" },
                    "context": { "type": "string" },
                    "options": strings(),
                    "decision": { "type": "string" },
                    "consequences": strings(),
                    "status": { "type": "string", "description": "Default accepted" },
                    "markdown": { "type": "string" },
                    "project": project.clone(),
                    "log": log.clone()
                },
                "required": ["title"]
            }
        }));
        tools.push(json!({
            "name": "tick",
            "description": "Tick a checklist step (default: the project's Roadmap), add one beside it, log it.",
            "annotations": writes(),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "step": { "type": "string", "description": "Its text or a unique part" },
                    "block": { "type": "string", "description": "Or its id" },
                    "note": { "type": "string" },
                    "project": project,
                    "done": { "type": "boolean", "description": "false unticks" },
                    "add_after": { "type": "string", "description": "A new step's text" },
                    "add_before": { "type": "string" },
                    "log": log
                }
            }
        }));
        tools.push(json!({
            "name": "setup",
            "description": "Preview AI setup, then submit answers.",
            "annotations": writes(),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "review":{"type":"string","description":"open or key"},
                    "preview":{"type":"object","description":"answers, workspace or reorganize"},
                    "answers":{"type":"object","description":"language, date, labels, project, about, picks, workspace or reorganize"}
                }
            }
        }));
        if trash {
            tools.push(json!({
                "name": "trash",
                "description": "Move notes to the Trash for 30 days, all or none.",
                "annotations": removes(),
                "inputSchema": { "type": "object", "properties": { "notes": notes_list() }, "required": ["notes"] }
            }));
            tools.push(json!({
                "name": "restore",
                "description": "Bring notes back from the Trash.",
                "annotations": writes(),
                "inputSchema": { "type": "object", "properties": { "notes": notes_list() }, "required": ["notes"] }
            }));
        }
    }

    if settings.allow_tasks {
        let estimate = "30m or 1h 15m";
        let repeat = "daily, weekly, monthly, yearly, or every 2 weeks";
        let reminder = r#"09:00, 2026-12-20 09:00 or {offset_days:-1,time:"09:00"}"#;
        let colors = json!([
            "red", "orange", "yellow", "green", "teal", "blue", "purple", "pink"
        ]);
        let names = json!({ "type": ["string", "array"], "items": { "type": "string" } });
        tools.push(json!({
            "name": "tasks",
            "description": "List tasks, or the board's cards.",
            "annotations": reads(),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "view": { "type": "string", "enum": ["all", "today", "upcoming", "board"] },
                    "column": { "type": "string", "description": "A column's name" },
                    "label": { "type": "string" },
                    "include_done": { "type": "boolean" },
                    "detail": detail()
                }
            }
        }));
        let mut create = json!({
            "title": { "type": "string" },
            "due": { "type": "string", "description": "YYYY-MM-DD" },
            "column": { "type": "string" },
            "description": { "type": "string" },
            "checklist": strings(),
            "estimate": { "type": ["string", "integer"], "description": estimate },
            "repeat": { "type": "string", "description": repeat },
            "reminder": { "type": ["string","object"], "description": reminder },
            "labels": strings(),
            "cover": { "type": "string", "enum": colors }
        });
        let mut update = json!({
            "task": { "type": "string", "description": "Title or id" },
            "title": { "type": "string" },
            "done": { "type": "boolean" },
            "due": { "type": ["string", "null"] },
            "column": { "type": "string" },
            "description": { "type": "string" },
            "add_checklist": strings(),
            "tick": { "type": "string", "description": "A checklist step" },
            "untick": { "type": "string" },
            "remove_step": { "type": "string" },
            "estimate": { "type": ["string", "integer", "null"] },
            "repeat": { "type": ["string", "null"] },
            "reminder": { "type": ["string","object","null"] },
            "labels": { "type": "array", "items": { "type": "string" }, "description": "Replaces all" },
            "cover": { "type": ["string", "null"] },
            "delete": { "type": "boolean", "description": "false undoes it" }
        });
        // Checked always, so a call with notes off is told why.
        if full || settings.notes_access.can_read() {
            create["notes"] = links();
            create["notes"]["description"] = json!("Paths");
            update["add_notes"] = links();
            update["remove_notes"] = links();
        }
        tools.push(json!({
            "name": "create_task",
            "description": "Add a task; with column, description, checklist, or labels, a board card.",
            "annotations": writes(),
            "inputSchema": {
                "type": "object",
                "properties": create,
                "required": ["title"]
            }
        }));
        tools.push(json!({
            "name": "update_task",
            "description": "Change a task or card; null clears a field.",
            "annotations": writes(),
            "inputSchema": {
                "type": "object",
                "properties": update,
                "required": ["task"]
            }
        }));
        tools.push(json!({
            "name": "board",
            "description": "Make the board's columns and labels, rename one, or colour labels.",
            "annotations": writes(),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "column": names.clone(),
                    "label": names,
                    "rename": { "type": "string", "description": "The named one's new name" },
                    "color": { "type": "string", "description": "A label's, as a card's cover" }
                }
            }
        }));
    }

    if settings.allow_timer {
        let mut lengths = json!({ "type": "object", "description": "Minutes: focus, short_break, long_break, countdown; and long_break_every" });
        if full {
            let minutes = json!({ "type": "integer", "description": "Minutes" });
            lengths["properties"] = json!({
                "focus": minutes.clone(),
                "short_break": minutes.clone(),
                "long_break": minutes.clone(),
                "countdown": minutes,
                "long_break_every": { "type": "integer", "description": "Focus intervals before a long break" },
                "sound": { "type": "boolean", "description": "Read only: the user's" },
                "notification": { "type": "boolean", "description": "Read only: the user's" }
            });
        }
        tools.push(json!({
            "name": "timer",
            "description": "Read or control the Focus timer and its settings.",
            "annotations": writes(),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["start", "pause", "resume", "stop", "reset", "start_next"] },
                    "mode": { "type": "string", "enum": ["pomodoro", "countdown", "stopwatch"] },
                    "minutes": { "type": "integer", "minimum": 1, "maximum": 600, "description": "A countdown's length" },
                    "task": { "type": "string", "description": "Title or id" },
                    "settings": lengths
                }
            }
        }));
    }

    // Any call may name the model the app runs, for today's note history.
    // The list offers it on context, whose words say every tool takes it.
    for tool in &mut tools {
        let name = tool["name"].as_str().unwrap_or_default().to_owned();
        let about = match name.as_str() {
            "context" => {
                json!({ "type": "string", "description": "Your model, for note history; any tool takes it" })
            }
            _ => json!({ "type": "string" }),
        };
        if full || name == "context" {
            tool["inputSchema"]["properties"]["model"] = about;
        }
        if full && let Some(example) = example(tool["name"].as_str().unwrap_or_default()) {
            tool["example"] = example;
        }
    }
    tools
}

/// The one call `flumen help <tool>` shows for each tool.
fn example(tool: &str) -> Option<Value> {
    Some(match tool {
        "context" => json!({ "model": "Claude Opus 5.5" }),
        "browse" => json!({ "folder": "AI/Projects/Flumen" }),
        "search" => json!({ "query": "sync conflicts" }),
        "read" => json!({ "note": "AI/Projects/Flumen/Plans/Sync plan" }),
        "cards" => json!({ "last_grade": ["again", "hard"] }),
        "create_page" => {
            json!({ "kind": "plan", "title": "Sync plan", "goal": "Keep notes the same on two PCs.", "steps": ["Pick a format", "Upload changes"] })
        }
        "create_canvas" => {
            json!({ "title": "Sync flow", "canvas": { "nodes": [{ "id": "a", "text": "Edit" }, { "id": "b", "text": "Upload" }], "edges": [{ "fromNode": "a", "toNode": "b" }] } })
        }
        "edit_page" => {
            json!({ "note": "AI/Projects/Flumen/Roadmap", "under": "M2. Sync", "append": "- [ ] Show the last sync time" })
        }
        "edit_canvas" => {
            json!({ "note": "AI/Projects/Flumen/Diagrams/Sync flow", "add_nodes": [{ "id": "c", "text": "Merge", "below": "b" }] })
        }
        "organize" => json!({ "notes": ["Buy milk"], "move_to": "Inbox" }),
        "note" => json!({ "text": "Call the bank about the card." }),
        "log" => json!({ "text": "Built the sync prototype." }),
        "decide" => {
            json!({ "title": "Keep versions in SQLite", "context": "Restores must be atomic.", "decision": "Keep versions as rows in SQLite." })
        }
        "tick" => json!({ "step": "Upload changes", "add_after": "Retry failed uploads" }),
        "setup" => json!({ "answers": { "date": "27.11.2026" } }),
        "trash" => json!({ "notes": ["Old draft"] }),
        "restore" => json!({ "notes": ["Old draft"] }),
        "tasks" => json!({ "view": "today" }),
        "create_task" => json!({ "title": "Renew my passport", "due": "2026-12-01" }),
        "update_task" => json!({ "task": "Renew my passport", "reminder": "1 day before 09:00" }),
        "board" => json!({ "label": "Waiting", "color": "orange" }),
        "timer" => json!({ "action": "start", "minutes": 25, "task": "Renew my passport" }),
        _ => return None,
    })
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
        let (diagrams, rest) = list_shares(&tool_definitions(&all_on()));
        eprintln!(
            "diagram tools {diagrams} of their {DIAGRAM_SHARE}; the rest {rest} of {}",
            LIST_MAX - DIAGRAM_SHARE
        );
        assert!(
            rest <= LIST_MAX - DIAGRAM_SHARE,
            "the tools but the diagram ones take {rest} characters"
        );
        assert!(
            diagrams <= DIAGRAM_SHARE,
            "the diagram tools take {diagrams} characters"
        );
    }

    /// The full list `flumen help` is written from, kept beside the command
    /// so its tests check every tool's help: `FLUMEN_BLESS=1 cargo test -p
    /// flumen the_command_help_fixture` writes it again.
    #[test]
    fn the_command_help_fixture_is_the_full_tool_list() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../flumen-cli/tests/tools-full.json");
        // The file is in Windows' words. A Mac's list only names the computer
        // differently.
        let now = json!({ "tools": full_tool_definitions(&all_on()) }).to_string();
        let now: Value = serde_json::from_str(&now.replace(THIS_COMPUTER, "this PC")).unwrap();
        if std::env::var_os("FLUMEN_BLESS").is_some() {
            std::fs::write(&path, serde_json::to_string_pretty(&now).unwrap() + "\n").unwrap();
        }
        let saved: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap_or_default())
                .unwrap_or(Value::Null);
        assert!(
            saved == now,
            "{} is out of date; run FLUMEN_BLESS=1 cargo test -p flumen the_command_help_fixture",
            path.display()
        );
    }

    #[test]
    fn the_whole_tool_list_fits_its_budget() {
        let tools = json!({ "tools": tool_definitions(&all_on()) }).to_string();
        eprintln!("tools/list: {} characters", tools.chars().count());
        assert!(
            tools.chars().count() <= LIST_MAX,
            "tools/list is {} characters",
            tools.chars().count()
        );
    }

    #[test]
    fn the_tools_are_listed_by_what_is_switched_on() {
        assert_eq!(
            names(&all_on()),
            [
                "context",
                "browse",
                "search",
                "read",
                "cards",
                "create_page",
                "create_canvas",
                "edit_page",
                "edit_canvas",
                "organize",
                "note",
                "log",
                "decide",
                "tick",
                "setup",
                "trash",
                "restore",
                "tasks",
                "create_task",
                "update_task",
                "board",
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
            ["context", "browse", "search", "read", "cards"]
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
            ("create_canvas", "canvas"),
            ("edit_page", "note"),
            ("edit_canvas", "note"),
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
            // A tool that can remove what is there keeps the default hints.
            let removes = matches!(name, "edit_page" | "edit_canvas" | "trash");
            assert_eq!(tool.get("annotations").is_none(), removes, "{name}");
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
        for read in ["context", "browse", "search", "read", "cards", "tasks"] {
            assert_eq!(hint(read, "readOnlyHint"), json!(true), "{read}");
        }
        for removes in ["edit_page", "edit_canvas", "trash"] {
            assert_eq!(
                hint(removes, "destructiveHint"),
                Value::Null,
                "{removes}: the default, true"
            );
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
        assert!(shape.get("gradient").is_none() && shape["title"].is_object());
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
