//! MCP tool definitions and GPUI-side dispatcher.
//!
//! Every tool executes silently through `Library` and `Tx` (never UI
//! automation, never stealing focus, live UI updates, full `Ctrl+Z` undo,
//! safe single-writer SQLite access).

use std::collections::{HashMap, HashSet};

use base64::Engine as _;
use focus_model::{
    AI_FOLDER, BlockId, BlockKind, BoxId, CodeLang, ConnectionId, Day, Document, Estimate, HeadingLevel,
    ImportNote, Layout, Mode, PageOp, ShapeId, SpaceId, TRASH_RETENTION_DAYS, TagName, TaskId,
    parse_allowlist_tag, parse_code_lang, parse_inline_markdown,
};
use focus_store::{Hit, HitAt, SearchError, Writer, tag_term};
use gpui::{AsyncApp, Entity, WindowTextSystem};
use serde_json::{Value, json};

use super::canvas_json::{
    Linked, block_preview, block_summary, document_to_canvas_value, edge_summary, image_alt,
    ink_summary, kind_key, labelled_shape, layout_lists, names_of, node_name, node_summary,
    parse_canvas_ops, parse_canvas_spec, preview, removed_json, shape_name, shape_summary,
};
use super::images::{self as note_images, Piece};
use super::settings::McpSettings;
use super::validate::{self, edit_distance};
use crate::clock::Clock;
use crate::editor::{CanvasBackground, canvas_png_fit, check_canvas, measure_box};
use crate::images::Images;
use crate::loads;
use crate::shell::AppLibrary;

// Annotations give only what differs from the MCP defaults (readOnlyHint
// false, destructiveHint true, idempotentHint false, openWorldHint true).

fn read_only_annotations() -> Value {
    json!({ "readOnlyHint": true, "openWorldHint": false })
}

fn write_annotations() -> Value {
    json!({ "destructiveHint": false, "openWorldHint": false })
}

/// A write that can remove what is there, so clients ask first.
fn destructive_annotations() -> Value {
    json!({ "destructiveHint": true, "openWorldHint": false })
}

fn canvas_node_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "id": { "type": "string", "description": "Symbolic key (e.g. \"api\") edges use in this call" },
            "text": { "type": "string", "description": "Markdown body" },
            "image": { "type": "string", "description": "Makes an image node: an absolute path to a PNG, JPEG, GIF, WebP, or BMP on this PC (at most 25 MB), or an image_hash already in Focus" },
            "alt": { "type": "string", "description": "An image node's alt text" },
            "type": { "type": "string", "enum": ["text", "file"] },
            "x": { "type": "number", "description": "Left edge (+x right, default 0)" },
            "y": { "type": "number", "description": "Top edge (+y down, default 0)" },
            "width": { "type": "number", "description": "Default 320; 260-340 reads best" },
            "color": { "type": "string", "description": "Border color (see focus://guide); none by default" },
            "layer": { "type": "string", "enum": ["front", "back"], "description": "front or back of the shared paint order; back for bands and frames" }
        }
    })
}

fn canvas_shape_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "id": { "type": "string", "description": "Symbolic key edges use in this call" },
            "kind": { "type": "string", "enum": ["rectangle", "diamond", "ellipse"] },
            "x": { "type": "number" },
            "y": { "type": "number" },
            "width": { "type": "number", "description": "Default 160" },
            "height": { "type": "number", "description": "Default 100" },
            "angle": { "type": "number", "description": "Radians" },
            "strokeColor": { "type": "string", "description": "Color name or #rrggbb" },
            "fill": { "type": "string", "enum": ["none", "hatch", "cross", "solid"] },
            "fillColor": { "type": "string", "description": "Color name or #rrggbb" },
            "strokeWidth": { "type": "string", "enum": ["fine", "medium", "bold"] },
            "dash": { "type": "string", "enum": ["solid", "dashed", "dotted"] },
            "rough": { "type": "string", "enum": ["none", "some", "full"], "description": "Sketchiness (default some)" },
            "round": { "type": "boolean" },
            "opacity": { "type": "integer", "minimum": 10, "maximum": 100 },
            "layer": { "type": "string", "enum": ["front", "back"], "description": "front or back of the shared paint order; back for bands and frames" },
            "label": { "type": "string", "description": "Markdown centred on the shape and grouped with it (returned as label_node)" },
            "labelPosition": { "type": "string", "enum": ["middle", "top"], "description": "top for a band's or frame's title" }
        }
    })
}

fn canvas_edge_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "id": { "type": "string", "description": "Symbolic key, given back beside the edge's UUID" },
            "fromNode": { "type": "string", "description": "Node UUID or key" },
            "fromShape": { "type": "string", "description": "Shape UUID or key" },
            "fromPoint": { "type": "array", "items": { "type": "number" }, "minItems": 2, "maxItems": 2, "description": "Free start [x, y]" },
            "fromSide": { "type": "string", "enum": ["top", "right", "bottom", "left"], "description": "Default right" },
            "fromEnd": { "type": "string", "enum": ["none", "arrow"], "description": "Default none" },
            "toNode": { "type": "string" },
            "toShape": { "type": "string" },
            "toPoint": { "type": "array", "items": { "type": "number" }, "minItems": 2, "maxItems": 2 },
            "toSide": { "type": "string", "enum": ["top", "right", "bottom", "left"], "description": "Default left" },
            "toEnd": { "type": "string", "enum": ["none", "arrow"], "description": "Default arrow" },
            "label": { "type": "string" },
            "color": { "type": "string", "description": "Color name (default text)" },
            "lineStyle": { "type": "string", "enum": ["curve", "straight", "elbow"], "description": "Default curve" },
            "strokeWidth": { "type": "string", "enum": ["fine", "medium", "bold"] },
            "dash": { "type": "string", "enum": ["solid", "dashed", "dotted"] },
            "rough": { "type": "string", "enum": ["none", "some", "full"] },
            "opacity": { "type": "integer", "minimum": 10, "maximum": 100 },
            "layer": { "type": "string", "enum": ["front", "back"], "description": "front or back of the shared paint order; back for bands and frames" }
        }
    })
}

/// `canvas` as the tool list shows it: the fields without their
/// descriptions, which focus://guide gives, and a line on each list.
fn listed_canvas_schema() -> Value {
    let mut schema = bare(canvas_schema());
    for (key, about) in [
        (
            "nodes",
            "Boxes: id (a key for edges in this call), text (Markdown) or image (an absolute file path or image_hash) with alt, x and y (top-left, +y down), width (default 320), color (border)",
        ),
        (
            "shapes",
            "label is Markdown centred on the shape (labelPosition top for a band's title)",
        ),
        (
            "edges",
            "From fromNode, fromShape, or fromPoint to toNode, toShape, or toPoint (UUIDs or keys from this call); fromSide default right, toSide left",
        ),
    ] {
        schema["properties"][key]["description"] = json!(about);
    }
    schema
}

fn canvas_schema() -> Value {
    json!({
        "type": "object",
        "description": "Extended .canvas object with optional nodes[], shapes[], and edges[]",
        "properties": {
            "nodes": { "type": "array", "items": canvas_node_schema() },
            "shapes": { "type": "array", "items": canvas_shape_schema() },
            "edges": { "type": "array", "items": canvas_edge_schema() }
        }
    })
}

fn page_operation_schema() -> Value {
    json!({
        "type": "object",
        "required": ["op"],
        "properties": {
            "op": {
                "type": "string",
                "enum": ["append_markdown", "insert_after", "insert_before", "update_block", "replace_text", "remove_block", "set_alt"]
            },
            "block_id": { "type": "string", "description": "The block; replace_text without it searches the whole note" },
            "find": { "type": "string", "description": "replace_text: the text to replace, matching once unless all. Other block ops: exact, case-sensitive text in exactly one block, instead of block_id" },
            "markdown": { "type": "string", "description": "Any number of blocks; update_block: one block's worth (raw code on a code block)" },
            "kind": {
                "type": "string",
                "enum": ["paragraph", "heading1", "heading2", "heading3", "bulleted", "numbered", "check", "code", "card"],
                "description": "update_block: new kind"
            },
            "done": { "type": "boolean", "description": "update_block: tick a checklist item" },
            "lang": { "type": "string", "description": "update_block: code language key, e.g. rust" },
            "alt": { "type": ["string", "null"], "description": "set_alt: the image's alt text; null clears it" },
            "replace": { "type": "string" },
            "all": { "type": "boolean", "description": "replace_text: every match, counted in `replaced`" },
            "section": { "type": "boolean", "description": "insert_after on a heading: after its whole section, before the next heading of its level or higher" }
        }
    })
}

/// `canvas_ops`. The list a client sees (`full` false) leaves out the
/// fields of each item, which repeat `create_note_space`'s `canvas`; calls
/// are still checked against the full schema.
fn canvas_ops_schema(full: bool) -> Value {
    let mut schema = canvas_ops_full();
    if !full {
        for (key, required) in [
            ("add_nodes", false),
            ("update_nodes", true),
            ("add_shapes", false),
            ("update_shapes", true),
            ("add_edges", false),
            ("update_edges", true),
        ] {
            let item = if required {
                json!({ "type": "object", "required": ["id"] })
            } else {
                json!({ "type": "object" })
            };
            schema["properties"][key]["items"] = item;
        }
    }
    schema
}

fn canvas_ops_full() -> Value {
    bare(json!({
        "type": "object",
        "properties": {
            "add_nodes": { "type": "array", "items": bare(canvas_node_schema()), "description": "Fields as in create_note_space's canvas" },
            "update_nodes": {
                "type": "array",
                "description": "Each a node's id plus the fields to change (x, y, width, text, color, alt, layer); null color or alt clears it",
                "items": {
                    "type": "object",
                    "required": ["id"],
                    "properties": {
                        "id": { "type": "string", "description": "Existing node UUID" },
                        "x": { "type": "number" },
                        "y": { "type": "number" },
                        "width": { "type": "number" },
                        "color": { "type": ["string", "null"], "description": "Border color name or null/\"none\" to clear" },
                        "text": { "type": "string", "description": "Replacement Markdown content for the node" },
                        "alt": { "type": ["string", "null"], "description": "An image node's new alt text; null or \"\" clears it" },
                        "layer": { "type": "string", "enum": ["front", "back"], "description": "front or back of the shared paint order; back for bands and frames" }
                    }
                }
            },
            "remove_nodes": { "type": "array", "items": { "type": "string" } },
            "add_shapes": { "type": "array", "items": bare(canvas_shape_schema()) },
            "update_shapes": {
                "type": "array",
                "description": "Each a shape's id plus the fields to change (not kind); null label removes it",
                "items": {
                    "type": "object",
                    "required": ["id"],
                    "properties": {
                        "id": { "type": "string", "description": "Existing shape UUID" },
                        "x": { "type": "number" },
                        "y": { "type": "number" },
                        "width": { "type": "number" },
                        "height": { "type": "number" },
                        "angle": { "type": "number" },
                        "strokeColor": { "type": "string" },
                        "fill": { "type": "string", "enum": ["none", "hatch", "cross", "solid"] },
                        "fillColor": { "type": "string" },
                        "strokeWidth": { "type": "string", "enum": ["fine", "medium", "bold"] },
                        "dash": { "type": "string", "enum": ["solid", "dashed", "dotted"] },
                        "rough": { "type": "string", "enum": ["none", "some", "full"] },
                        "round": { "type": "boolean" },
                        "opacity": { "type": "integer", "minimum": 10, "maximum": 100 },
                        "layer": { "type": "string", "enum": ["front", "back"], "description": "front or back of the shared paint order; back for bands and frames" },
                        "label": { "type": ["string", "null"], "description": "New label text, centred again; null or \"\" removes it. A moved or resized shape takes its label along without this" },
                        "labelPosition": { "type": "string", "enum": ["middle", "top"], "description": "Where a new label sits (default middle)" }
                    }
                }
            },
            "remove_shapes": { "type": "array", "items": { "type": "string" } },
            "add_edges": { "type": "array", "items": bare(canvas_edge_schema()) },
            "update_edges": {
                "type": "array",
                "description": "Each an edge's id plus the fields to change; a new from*/to* or a side alone moves that end",
                "items": {
                    "type": "object",
                    "required": ["id"],
                    "properties": {
                        "id": { "type": "string", "description": "Existing edge UUID" },
                        "label": { "type": ["string", "null"], "description": "null or \"\" removes it" },
                        "color": { "type": "string" },
                        "fromEnd": { "type": "string", "enum": ["none", "arrow"] },
                        "toEnd": { "type": "string", "enum": ["none", "arrow"] },
                        "lineStyle": { "type": "string", "enum": ["curve", "straight", "elbow"] },
                        "fromNode": { "type": "string", "description": "Move the start onto this node (UUID, or a key from add_nodes in this call)" },
                        "fromShape": { "type": "string", "description": "Move the start onto this shape" },
                        "fromPoint": { "type": "array", "items": { "type": "number" }, "minItems": 2, "maxItems": 2, "description": "Move the start to a free [x, y]" },
                        "fromSide": { "type": "string", "enum": ["top", "right", "bottom", "left"], "description": "Side the start attaches on; alone it moves the start around what it is on" },
                        "toNode": { "type": "string", "description": "Move the end onto this node" },
                        "toShape": { "type": "string", "description": "Move the end onto this shape" },
                        "toPoint": { "type": "array", "items": { "type": "number" }, "minItems": 2, "maxItems": 2, "description": "Move the end to a free [x, y]" },
                        "toSide": { "type": "string", "enum": ["top", "right", "bottom", "left"] },
                        "strokeWidth": { "type": "string", "enum": ["fine", "medium", "bold"] },
                        "dash": { "type": "string", "enum": ["solid", "dashed", "dotted"] },
                        "rough": { "type": "string", "enum": ["none", "some", "full"] },
                        "opacity": { "type": "integer", "minimum": 10, "maximum": 100 },
                        "layer": { "type": "string", "enum": ["front", "back"], "description": "front or back of the shared paint order; back for bands and frames" }
                    }
                }
            },
            "remove_edges": { "type": "array", "items": { "type": "string" } }
        }
    }))
}

/// `schema` with its properties' descriptions taken off, at every depth:
/// for item schemas whose fields another tool describes. The array
/// descriptions above it stay.
fn bare(mut schema: Value) -> Value {
    if let Some(props) = schema.get_mut("properties").and_then(Value::as_object_mut) {
        for prop in props.values_mut() {
            if prop.get("type") != Some(&json!("array"))
                && let Some(obj) = prop.as_object_mut()
            {
                obj.remove("description");
            }
            *prop = bare(prop.take());
        }
    }
    if let Some(items) = schema.get_mut("items") {
        *items = bare(items.take());
    }
    schema
}

/// Returns the MCP `tools/list` schema entries allowed by `settings`.
pub fn tool_definitions(settings: &McpSettings) -> Vec<Value> {
    definitions(settings, false)
}

/// The schema a call to `name` is checked against: the listed one, with
/// every item's fields spelled out.
fn input_schema(settings: &McpSettings, name: &str) -> Option<Value> {
    definitions(settings, true)
        .into_iter()
        .find(|tool| tool["name"] == name)
        .map(|tool| tool["inputSchema"].clone())
}

fn definitions(settings: &McpSettings, full: bool) -> Vec<Value> {
    if !settings.enabled {
        return Vec::new();
    }
    let tag = &settings.allowlist_tag;
    let mut tools = Vec::new();

    if settings.notes_access.can_read() {
        let mut list_fields = json!({
            "layout": { "type": "string", "enum": ["pages", "canvas", "pdf"] },
            "tags": { "type": "array", "items": { "type": "string" }, "description": "Tags a note must all carry, e.g. [\"my-project\"]" },
            "limit": { "type": "integer", "minimum": 1, "maximum": 200, "description": "Default 50" }
        });
        // Checked in full always, so a call with the Trash off is told why.
        if full || settings.can_trash() {
            list_fields["in_trash"] = json!({ "type": "boolean", "description": "List the Trash instead, with days_left" });
        }
        tools.push(json!({
            "name": "list_ai_notes",
            "description": format!("List active Focus notes tagged #{tag}, last updated first, with total and truncated. Call it first to find a plan or diagram to update instead of creating another. Notes without #{tag} are never visible."),
            "annotations": read_only_annotations(),
            "inputSchema": {
                "type": "object",
                "properties": list_fields
            }
        }));
        let mut search_fields = json!({
            "query": { "type": "string" },
            "tags": { "type": "array", "items": { "type": "string" }, "description": "Tags every hit's note must carry" },
            "limit": { "type": "integer", "minimum": 1, "maximum": 100, "description": "Max notes (default 25)" }
        });
        if full || settings.can_trash() {
            search_fields["in_trash"] =
                json!({ "type": "boolean", "description": "Search the Trash" });
        }
        tools.push(json!({
            "name": "search_ai_notes",
            "description": format!("Full-text search inside active notes tagged #{tag}. A note matches when it holds every word. Gives each matching note once, best first, with up to 3 hits, one per word first (block_id, the block's kind, done on a checklist item, and snippet), plus total and truncated."),
            "annotations": read_only_annotations(),
            "inputSchema": {
                "type": "object",
                "properties": search_fields,
                "required": ["query"]
            }
        }));
        tools.push(json!({
            "name": "list_ai_tags",
            "description": format!("List the tags #{tag} notes carry, with how many notes carry each, to narrow list_ai_notes or search_ai_notes with `tags`."),
            "annotations": read_only_annotations(),
            "inputSchema": { "type": "object", "properties": {} }
        }));
        tools.push(json!({
            "name": "read_note",
            "description": format!("Read a #{tag} note by id: a Note Page as Markdown (a long one in windows of max_blocks), or a Space (canvas) as .canvas JSON with measured heights and the lists overlaps, hidden, crossings, and warnings. Every image is described in `images`. Edits by find need no read."),
            "annotations": read_only_annotations(),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "note_id": { "type": "string" },
                    "include_blocks": { "type": "boolean", "description": "Also list blocks as {id, kind, preview} (default false; find and replace_text need none)" },
                    "from_block": { "type": "string", "description": "Pages: the next_from_block a cut-off read gave" },
                    "max_blocks": { "type": "integer", "minimum": 1, "maximum": 2000, "description": "Pages: default 400" },
                    "include_images": { "type": "boolean", "description": "Also attach up to 6 images as pictures, 400-800 tokens each (default false)" },
                    "image_max_side": { "type": "integer", "minimum": 64, "maximum": 2048, "description": "Their longest side in px (default 768)" }
                },
                "required": ["note_id"]
            }
        }));
        tools.push(json!({
            "name": "read_image",
            "description": format!("Look at one image in a #{tag} note, by its node_id (canvas), block_id (page), or image_hash: the picture, upright, at most max_side px (default 1568). crop zooms into part of it at full sharpness."),
            "annotations": read_only_annotations(),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "note_id": { "type": "string" },
                    "image": { "type": "string" },
                    "crop": { "type": "object", "description": "In the image's own pixels from its top-left; cut to the edge and reported in `clamped`", "properties": { "x": { "type": "integer", "minimum": 0 }, "y": { "type": "integer", "minimum": 0 }, "width": { "type": "integer", "minimum": 1 }, "height": { "type": "integer", "minimum": 1 } }, "required": ["x", "y", "width", "height"] },
                    "max_side": { "type": "integer", "minimum": 64, "maximum": 2048 }
                },
                "required": ["note_id", "image"]
            }
        }));
        tools.push(json!({
            "name": "render_canvas_image",
            "description": format!("Render a #{tag} Space (canvas) to a PNG to check its layout and ink. The text part gives the pixel size, scale (pixels per canvas unit), and canvas_bounds: canvas x = bounds.x + pixel x / scale."),
            "annotations": read_only_annotations(),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "note_id": { "type": "string" },
                    "background": { "type": "string", "enum": ["light", "dark", "transparent"] },
                    "max_side": { "type": "integer", "minimum": 64, "maximum": 4096, "description": "Default 1568 px" }
                },
                "required": ["note_id"]
            }
        }));
    }

    if settings.notes_access.can_write() {
        tools.push(json!({
            "name": "create_note_page",
            "description": format!("Create a Note Page from Markdown: headings, lists, checklists, fenced code, **bold**/*italic*/`code`, and flashcards (`?? Question` with the answer on the next lines; `?? Paris is in {{{{c1::France}}}}` for cloze). A line `![alt](C:\\path\\shot.png)` adds that image file, `![alt](focus-image:<hash>)` one in Focus. Tables, quotes, links, and nested lists are converted and listed in `converted`. Returns block_count, headings with ids, and the first and last block ids. Tagged #{tag}."),
            "annotations": write_annotations(),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "title": { "type": "string", "description": "Left out, the note follows its first line until a title is set" },
                    "markdown": { "type": "string" },
                    "tags": { "type": "array", "items": { "type": "string" }, "description": "Extra tags, e.g. [\"my-project\", \"plan\"]" },
                    "folder": { "type": "string" },
                    "return_block_ids": { "type": "boolean", "description": "Also every block id" }
                },
                "required": ["markdown"]
            }
        }));
        let canvas = if full {
            canvas_schema()
        } else {
            listed_canvas_schema()
        };
        tools.push(json!({
            "name": "create_note_space",
            "description": format!("Create a Space (canvas) diagram from extended .canvas JSON: Markdown nodes, sketchy shapes, and labelled lines between nodes, shapes, or points. Returns note_id, each node and shape by its key with UUID, place, and measured size, each edge, and overlaps, hidden, crossings, and warnings to fix (empty when clean). focus://guide has every field and an example. Tagged #{tag}."),
            "annotations": write_annotations(),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "title": { "type": "string" },
                    "canvas": canvas,
                    "canvas_json": { "type": "string", "description": "Instead of canvas: the same object as a JSON string" },
                    "tags": { "type": "array", "items": { "type": "string" } },
                    "folder": { "type": "string" }
                }
            }
        }));
        tools.push(json!({
            "name": "update_note",
            "description": format!("Edit a #{tag} note: a Note Page with append_markdown or operations, a Space with canvas_ops, either one's title or tags. It can remove content; each call is one Ctrl+Z. A page edit returns added, updated, and removed blocks; a Space edit the nodes, shapes, and edges it added, changed, or re-routed (each with `change` and `name`), `removed`, and the four check lists."),
            "annotations": destructive_annotations(),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "note_id": { "type": "string" },
                    "title": { "type": "string", "description": "New title (not empty; the first heading stays)" },
                    "add_tags": { "type": "array", "items": { "type": "string" } },
                    "remove_tags": { "type": "array", "items": { "type": "string" }, "description": "Not #ai; not part of Ctrl+Z" },
                    "folder": { "type": "string" },
                    "append_markdown": { "type": "string", "description": "Markdown added at the end of a page (the same as an append_markdown op)" },
                    "operations": {
                        "type": "array",
                        "description": "Page ops, applied in order and all or none",
                        "items": page_operation_schema()
                    },
                    "canvas_ops": canvas_ops_schema(full)
                },
                "required": ["note_id"]
            }
        }));
        tools.push(json!({
            "name": "add_flashcards",
            "description": format!("Add flashcards to the end of a #{tag} Note Page, or as one new box on a Space. Each card is {{question, answer}} or {{cloze}}; if one is invalid nothing is added and the error lists each bad card. Returns `cards`, each block as a read gives it ({{id, kind, card, preview}}), plus on a Space the box's node_id, x, y, and check lists. To change a card, update_block it with ?? Markdown."),
            "annotations": write_annotations(),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "note_id": { "type": "string" },
                    "cards": {
                        "type": "array",
                        "minItems": 1,
                        "items": {
                            "type": "object",
                            "properties": {
                                "question": { "type": "string" },
                                "answer": { "type": "string", "description": "Not empty; may run over several lines" },
                                "cloze": { "type": "string", "description": "Instead of question/answer: text with {{c1::answer}} or {{c1::answer::hint}} spans" }
                            }
                        }
                    }
                },
                "required": ["note_id", "cards"]
            }
        }));
        if settings.can_trash() {
            let note_ids = json!({
                "type": "object",
                "properties": {
                    "note_ids": { "type": "array", "items": { "type": "string" }, "minItems": 1, "maxItems": 50 }
                },
                "required": ["note_ids"]
            });
            tools.push(json!({
                "name": "trash_note",
                "description": format!("Move #{tag} notes to the Focus Trash by note_ids (1 to 50). #{tag} is the user's consent to remove a note; trash what the task or the user calls for. One id that isn't an active #{tag} note fails the call and nothing moves. For {TRASH_RETENTION_DAYS} days list_ai_notes with in_trash lists them and restore_note brings them back."),
                "annotations": destructive_annotations(),
                "inputSchema": note_ids.clone()
            }));
            tools.push(json!({
                "name": "restore_note",
                "description": format!("Bring #{tag} notes back from the Focus Trash by note_ids (1 to 50), as they were. One id not in the Trash fails the call and nothing moves."),
                "annotations": write_annotations(),
                "inputSchema": note_ids
            }));
        }
    }

    if settings.allow_tasks {
        tools.push(json!({
            "name": "list_tasks",
            "description": "List Focus tasks (open or completed).",
            "annotations": read_only_annotations(),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "view": { "type": "string", "enum": ["all", "today", "upcoming"], "description": "Default all" },
                    "include_done": { "type": "boolean", "description": "Default false" }
                }
            }
        }));
        tools.push(json!({
            "name": "create_task",
            "description": "Create a task in Focus.",
            "annotations": write_annotations(),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "title": { "type": "string" },
                    "due_day": { "type": "string", "description": "YYYY-MM-DD" },
                    "estimate_minutes": { "type": "integer", "minimum": 1, "maximum": 480 }
                },
                "required": ["title"]
            }
        }));
        tools.push(json!({
            "name": "update_task",
            "description": "Change a Focus task's title, done state, or due date.",
            "annotations": write_annotations(),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "task_id": { "type": "string" },
                    "title": { "type": "string" },
                    "done": { "type": "boolean" },
                    "due_day": { "type": ["string", "null"], "description": "YYYY-MM-DD, or null to clear" }
                },
                "required": ["task_id"]
            }
        }));
    }

    if settings.allow_timer {
        tools.push(json!({
            "name": "get_focus_timer",
            "description": "Read the Focus timer: state, mode, phase, and time left or elapsed.",
            "annotations": read_only_annotations(),
            "inputSchema": { "type": "object", "properties": {} }
        }));
        tools.push(json!({
            "name": "control_focus_timer",
            "description": "Start, pause, resume, stop, reset, or start_next the Focus timer; while it is idle, mode sets pomodoro, countdown, or stopwatch.",
            "annotations": write_annotations(),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["start", "pause", "resume", "stop", "reset", "start_next"] },
                    "mode": { "type": "string", "enum": ["pomodoro", "countdown", "stopwatch"] }
                },
                "required": ["action"]
            }
        }));
    }

    tools
}

/// Returns MCP `prompts/list` definitions allowed by `settings`.
pub fn prompt_definitions(settings: &McpSettings) -> Vec<Value> {
    if !settings.enabled {
        return Vec::new();
    }
    let tag = &settings.allowlist_tag;
    let mut prompts = Vec::new();
    if settings.notes_access.can_write() {
        prompts.push(json!({
            "name": "diagram",
            "description": "Create a clean Focus Space (canvas) diagram (architecture, flowchart, state machine) and verify its layout visually.",
            "arguments": [
                { "name": "topic", "description": "What to diagram (system, data flow, workflow, etc.)", "required": true },
                { "name": "project", "description": "Optional project tag name (e.g. focus, api)", "required": false }
            ]
        }));
        prompts.push(json!({
            "name": "project-plan",
            "description": "Find or create a structured Focus Note Page for a project plan, RFC, or milestone checklist.",
            "arguments": [
                { "name": "project", "description": "Project or repository name used as a tag", "required": true },
                { "name": "goal", "description": "What the plan should cover", "required": true }
            ]
        }));
        prompts.push(json!({
            "name": "study-flashcards",
            "description": "Add Q&A or cloze flashcards on a topic to a Focus note.",
            "arguments": [
                { "name": "topic", "description": "Subject or concept to generate flashcards for", "required": true },
                { "name": "note_id", "description": "Optional existing note UUID to append cards to", "required": false }
            ]
        }));
    }
    if settings.notes_access.can_read() {
        prompts.push(json!({
            "name": "review-ai-notes",
            "description": format!("List and summarize active Focus notes tagged #{tag}."),
            "arguments": [
                { "name": "tag", "description": "Optional extra tag filter (e.g. a project name)", "required": false }
            ]
        }));
    }
    prompts
}

fn get_prompt(params: &Value, settings: &McpSettings) -> Result<Value, String> {
    let name = params
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| "prompt name is required".to_owned())?;
    let args = params.get("arguments").and_then(Value::as_object);
    let arg_str = |key: &str| -> String {
        args.and_then(|a| a.get(key))
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("")
            .to_owned()
    };
    let tag = &settings.allowlist_tag;

    match name {
        "diagram" => {
            require_notes_write(settings)?;
            let topic = arg_str("topic");
            let topic_text = if topic.is_empty() {
                "the current system or topic"
            } else {
                &topic
            };
            let project = arg_str("project");
            let tag_hint = if project.is_empty() {
                "[\"diagram\"]".to_owned()
            } else {
                format!("[\"{project}\", \"diagram\"]")
            };
            Ok(json!({
                "description": "Create and visually verify a Focus Space (canvas) diagram",
                "messages": [{
                    "role": "user",
                    "content": {
                        "type": "text",
                        "text": format!(
                            "Create a clear Focus Space (canvas) diagram for: {topic_text}.\n\
            1. First call `list_ai_notes` (layout=\"canvas\") to see if a diagram for this topic already exists (tagged #{tag}).\n\
            2. Use `create_note_space` (or `update_note` if updating an existing diagram) with tags {tag_hint}.\n\
            - Organize left-to-right or top-to-bottom (+x right, +y down).\n\
            - Use node `width` 260-340, horizontal gaps >= 100, vertical gaps >= 200.\n\
            - Give related layers distinct border `color`s (`blue`, `teal`, `green`, `orange`, `purple`), use `shapes` (diamonds for decisions, ellipses for entry/exit) where helpful, and label every key arrow.\n\
            3. Check the measured `height`s and the `overlaps`, `hidden`, and `crossings` lists; each item names what it hit and gives a hint. Fix them with `update_note` until the lists are empty.\n\
            4. Call `render_canvas_image` once to visually inspect the diagram, fix any crowding, and summarize the created note title and ID."
                        )
                    }
                }]
            }))
        }
        "project-plan" => {
            require_notes_write(settings)?;
            let project = arg_str("project");
            let goal = arg_str("goal");
            let proj_label = if project.is_empty() {
                "project"
            } else {
                &project
            };
            let goal_text = if goal.is_empty() {
                "the requested feature or milestone"
            } else {
                &goal
            };
            Ok(json!({
                "description": "Create or update a Focus Note Page project plan",
                "messages": [{
                    "role": "user",
                    "content": {
                        "type": "text",
                        "text": format!(
                            "Create or update a Focus Note Page plan for project `{proj_label}` covering: {goal_text}.\n\
            1. Call `list_ai_notes` with `tags: [\"{proj_label}\"]` and `search_ai_notes` to find any existing #{tag} plan for this project.\n\
            2. If an existing plan matches, read it with `read_note` and evolve it with ink-safe `update_note` operations; otherwise call `create_note_page` with `tags: [\"{proj_label}\", \"plan\"]`.\n\
            3. Structure the Markdown with clear `##` headings (Context, Milestones, Architecture, Open Questions) and `- [ ]` checklists for actionable items."
                        )
                    }
                }]
            }))
        }
        "study-flashcards" => {
            require_notes_write(settings)?;
            let topic = arg_str("topic");
            let note_id = arg_str("note_id");
            let target_step = if note_id.is_empty() {
                format!(
                    "Search existing #{tag} notes with `search_ai_notes` for a matching study note, or create one with `create_note_page` tagged `[\"study\"]`."
                )
            } else {
                format!("Use target note ID `{note_id}`.")
            };
            Ok(json!({
                "description": "Generate and append Focus flashcards",
                "messages": [{
                    "role": "user",
                    "content": {
                        "type": "text",
                        "text": format!(
                            "Generate concise, high-signal flashcards for: {}.\n\
            1. {target_step}\n\
            2. Call `add_flashcards` with atomic Q&A (`{{question, answer}}`) or cloze (`{{cloze: \"... {{{{c1::key term}}}} ...\"}}`) cards. If one is invalid, nothing is added and the error lists each bad card.",
                            if topic.is_empty() { "the requested topic" } else { &topic }
                        )
                    }
                }]
            }))
        }
        "review-ai-notes" => {
            require_notes_read(settings)?;
            let extra_tag = arg_str("tag");
            let filter_hint = if extra_tag.is_empty() {
                String::new()
            } else {
                format!(" filtered by `tags: [\"{extra_tag}\"]`")
            };
            Ok(json!({
                "description": "Review active Focus AI notes",
                "messages": [{
                    "role": "user",
                    "content": {
                        "type": "text",
                        "text": format!(
                            "Call `list_ai_notes`{filter_hint} and summarize the active #{tag} notes grouped by project/tag and layout (Note Pages vs Spaces). Use `read_note` (Markdown only, the default) if you need details from a specific Note Page."
                        )
                    }
                }]
            }))
        }
        other => Err(format!("Unknown prompt: {other}")),
    }
}

/// Returns MCP `resources/list` entries allowed by `settings`.
pub fn resource_definitions(settings: &McpSettings) -> Vec<Value> {
    if !settings.enabled {
        return Vec::new();
    }
    let tag = &settings.allowlist_tag;
    let mut resources = vec![json!({
        "uri": "focus://guide",
        "name": "Focus MCP Usage Guide",
        "description": "Concise reference for Note Pages, extended .canvas JSON diagrams, layout spacing rules, tagging conventions, and ink-safe updates.",
        "mimeType": "text/markdown"
    })];
    if settings.notes_access.can_read() {
        resources.push(json!({
            "uri": "focus://notes",
            "name": format!("Active #{tag} Notes Index"),
            "description": format!("Live JSON index of all active Focus notes carrying #{tag}."),
            "mimeType": "application/json"
        }));
    }
    resources
}

fn focus_guide_markdown(settings: &McpSettings) -> String {
    let allowlist_tag = settings.allowlist_tag.as_str();
    // Tasks, the timer, and the Trash come up only when this connection
    // has their tools.
    let mut also = Vec::new();
    if settings.allow_tasks {
        also.push("tasks (`list_tasks`, `create_task`, `update_task`)");
    }
    if settings.allow_timer {
        also.push("the focus timer (`get_focus_timer`, `control_focus_timer`)");
    }
    let intro = match also.as_slice() {
        [] => "Focus is a local-first notes and visual canvas app.".to_owned(),
        _ => format!(
            "Focus is a local-first notes and visual canvas app. This connection can also reach {}.",
            also.join(" and ")
        ),
    };
    let trash = if settings.can_trash() {
        format!(
            "\n- Clean-up: `trash_note` moves notes to the Focus Trash by their `note_ids` (1 to 50, every id checked first, so one bad id moves nothing). The #{allowlist_tag} tag is the user's consent for AI apps to change and remove a note, whoever made it, so trash what the task or the user calls for. A trashed note leaves list, search, and read (a read says it is in the Trash). For {TRASH_RETENTION_DAYS} days `list_ai_notes` with `in_trash: true` lists them (with `days_left`), `search_ai_notes` with `in_trash: true` finds them by their words (with the same hit fields as any search), `tags` narrows both, and `restore_note` brings them back by their `note_ids`, as they were; the user can also restore them from Focus → Trash. Trashing and restoring count as changes, so `updated_at_ms` moves. Nothing is ever deleted permanently through Local AI."
        )
    } else {
        String::new()
    };
    format!(
        r###"# Focus MCP Guide

{intro}
Every MCP operation is strictly isolated to notes carrying `#{allowlist_tag}` and never deletes notes permanently. Each content edit is one `Ctrl+Z` step for the user; tag changes and moving notes to the Trash aren't, and a trashed note comes back from the Trash instead.

## 1. Where to look first
- Always call `list_ai_notes` (optionally filtering by `tags` or `layout`) or `search_ai_notes` before creating a new note so you update existing project notes instead of creating duplicates.
- The cheapest way to change an existing note: `search_ai_notes` finds it, then `update_note` with `replace_text` and no `block_id` changes the words without a read. To add after a heading, or change or remove a block, name it by `find` (text that is in that one block) instead of `block_id`; that needs no read either. Next cheapest is `read_note` as it comes (Markdown only); ask for `include_blocks: true` only when you need block ids. A checklist item, for example, takes two calls and no read: `search_ai_notes` with a few of its words gives the item's text (with `kind` and `done`), then `update_note` with `{{"op": "update_block", "find": "<its text>", "done": true}}` ticks it; `insert_after` with the same `find` adds a step after it.
- Every call is checked against its schema: an unknown field, a wrong type, or a value out of range is an error that names it and says what was expected.
- Ink is what the user draws by hand with a pen or highlighter. It stays anchored to the block or node it was drawn on, and your edits never move or erase it; `read_note` sums it up in `ink_summary` when there is some.
- Recommended tag convention (`#{allowlist_tag}` is always added automatically):
  - Project plans / specs / checklists: `["<project>", "plan"]` (Note Page)
  - Architecture / flowcharts / system maps: `["<project>", "diagram"]` (a Space, Focus's canvas)
  - Study notes / decks: `["<subject>", "study"]`{trash}

## 2. Note Pages (`create_note_page`, `update_note`, `add_flashcards`)
- Supports `#`/`##`/`###` headings, `- ` bullets, `1. ` numbered lists, `- [ ]` / `- [x]` checklists, fenced code blocks (```` ```rust ````), inline `**bold**`, `*italic*`, `` `code` ``, and flashcards. Lines next to each other join into one paragraph, and `converted` says where (`lines joined`); leave a blank line between paragraphs, or make each line a list item.
- Flashcards: one syntax for writing them anywhere Markdown goes. `?? Question` with its answer on the lines below it is a Q&A card; `?? The capital of France is {{{{c1::Paris}}}}` is a cloze card (`{{{{c1::answer::hint}}}}` gives a hint; `c2`, `c3` blank separately, one review each). `add_flashcards` takes the same cards as `{{question, answer}}` or `{{cloze}}`; a Q&A card needs an answer and a cloze card a valid span, or nothing is added. On a Space the cards go in one new box beside everything else, and the answer gives its place and the four check lists; move it with `canvas_ops.update_nodes`. To edit a card, `update_block` its block with the same `??` Markdown. Reads give cards back in the same `??` form (a Q&A card whose answer would read back differently comes as `**Q:** …` / `**A:** …`, which Focus also reads); with `include_blocks` each card says `card: "qa"` or `"cloze"` (with its `clozes` numbers).
- Focus has no tables, quotes, links, or nested lists, so these are converted, and the response lists each conversion in `converted` (`line`, `construct`, `became`): a table becomes a code block with its rows as written, a `> quote` its contents without the `>`, `[text](url)` becomes `text (url)`, an indented list item a top-level one (the note says how many items and how deep; to keep a hierarchy, use headings or "Parent: child" lines), `####` to `######` a `###` heading, front matter a code block, a fence in a language Focus doesn't highlight (such as `yaml`) a plain code block, and one in a language Focus knows by another name (`bash`, `py`) reads back by Focus's name (`shell`, `python`). Horizontal rules, HTML, footnotes, and strikethrough stay as text. Nothing is dropped without a note in `converted`. Later reads give what Focus stored (a quote as a plain paragraph, a table as a code block), so the create or update response's `converted` is the only record of what changed.
- Edits: `replace_text` must match once; without a `block_id` it searches the whole note (the cheapest way to change a word), and `all: true` replaces every match. Only the part that changes is replaced, so the text around it keeps its bold or italic; if the changed part itself mixes formatting, the response's `warnings` says so (set it exactly with `update_block` and Markdown). `update_block` changes one block, and Markdown that makes more is an error (add the rest with `insert_after`). `insert_after` on a heading with `section: true` adds after the heading's whole section (before the next heading of its level or higher), so a new section doesn't split a heading from its content; on a code block its `markdown` is the raw code, a ``` fence around it is taken off, and an unknown `lang` is an error that lists the known ones. `done` only ticks checklist items; send `kind: "check"` with it to turn another block into one.
- Titles and tags: the title is separate from the page's first heading, so renaming doesn't edit the H1. Left out on create, the note is named after its first line and keeps following it until a title is set, so an edit can rename it: the response then gives `retitled` (`from`, `to`). On `update_note`, left out keeps the title, and an empty one is an error. `update_note` takes `add_tags` and `remove_tags` (not part of Ctrl+Z); `#{allowlist_tag}` always stays. Tags match ignoring case and are kept without a leading `#`: a new tag keeps the spelling it is first given, and one that matches an existing tag takes that tag's spelling (`#Ops` joins an existing `ops`). A call that wrote a tag otherwise than the note now carries it gets `tags_normalized` (`from`, `to`). A note's `tags` in responses leave out `#{allowlist_tag}`, which every note here carries. Its top-level `append_markdown` is the same as one `append_markdown` op.
- Reading: `read_note` gives a page's Markdown, and no block list unless you ask (`include_blocks` defaults to false). Pass `include_blocks: true` when you need `block_id`s; each block comes as `{{id, kind, preview}}` (the first 80 characters), with `done`, `lang`, or `card` where they apply. `replace_text` without a `block_id`, and `insert_after`, `insert_before`, `update_block`, and `remove_block` with `find`, need no read at all. `find` is exact, case-sensitive text, matched against the note as it was before the call; no match, or text in several blocks, is an error that lists them with their ids. `set_alt` takes the image's `block_id`, which `read_note` lists in `images`.
- Page edit responses: `added`, `updated`, and `removed` say what the call did as a whole, each block as `{{id, kind, preview}}` (`removed` gives `id` and `kind`); a list over 10 is cut, with its full count in `added_total`, `updated_total`, or `removed_total` and its last block's id in `added_last_id`, `updated_last_id`, or `removed_last_id`. The first block of each run in `added` gives `after`, the preview of the block before it (null at the top of the page). A page always keeps one block: removing them all leaves an empty paragraph, listed in `added`. A page over `max_blocks` (default 400) comes in windows: the answer says `truncated` and gives `next_from_block` to pass as `from_block`.
- `create_note_page` returns `block_count`, the first 50 `headings` with their ids (`headings_total` when there are more), and `first_block_id` / `last_block_id`; `return_block_ids: true` gives every id.
- A Space read leaves out styles at their defaults: a shape's `angle` 0, `strokeColor` and `fillColor` `text`, `fill` `none`, `strokeWidth` `medium`, `dash` `solid`, `rough` `some`, `round` false, `opacity` 100; an edge's `lineStyle` `curve`, `strokeWidth` `fine`, `dash` `solid`, `rough` `none`, `opacity` 100, `fromEnd` `none`, `toEnd` `arrow`. A text node gives its Markdown in `text`, and its `blocks` only with `include_blocks: true`. A shape gives its label's Markdown in `label`, and its label node's id in `label_node`; label nodes aren't listed in `nodes`. Each edge gives `name`, what it runs between and its label ("API → DB (reads)"). An image node gives its `image_hash` and `alt`; `images` describes it in full.
- Lists and search: `list_ai_notes` and `search_ai_notes` give `total` and `truncated`; on a Space a hit in a node gives its `node_id` and `node_name` (or `shape_id` and `shape_name` for a shape's label), which `canvas_ops` take; a note matches a search when its title and blocks between them hold every word (a word also matches the start of a longer one), and search gives each note once, best first, with up to 3 `hits`, first one for each word of the query, each block hit with its block's `kind` (and `done` on a checklist item), so a search is enough to act on.

## 3. Spaces / Diagrams (`create_note_space`, `update_note`, `render_canvas_image`)
- Coordinates: `+x` right, `+y` down.
- `create_note_space` takes the diagram as a `canvas` object, or as `canvas_json`, the same object as a string; pass one, not both.
- Fields: a node takes `id` (a key edges use in this call), `text` (Markdown) or `image` (an absolute file path or an `image_hash`) with `alt`, `x`, `y`, `width` (default 320), `color`, and `layer`. A shape takes `id`, `kind`, `x`, `y`, `width` (default 160), `height` (default 100), `angle` (radians), `strokeColor`, `fill`, `fillColor`, `strokeWidth`, `dash`, `rough` (default `some`), `round`, `opacity` (10 to 100), `layer`, `label`, and `labelPosition`. An edge takes `id` (a key given back beside its UUID), its two ends, `label`, `color`, `lineStyle`, `fromEnd` (default `none`), `toEnd` (default `arrow`), `strokeWidth`, `dash`, `rough`, `opacity`, and `layer`.
- Recommended spacing: node `width` 260-340, horizontal gap >= 100, vertical row gap >= 180-240.
- Colors: `text` (the default, which follows the theme; `ink` means the same), `red`, `orange`, `yellow`, `green`, `teal`, `blue`, `purple`, `pink` (or JSON Canvas `"1"`..`"6"`, or `#rrggbb` for shape strokes/fills). Nodes and edges take `color`; shapes take `strokeColor` and `fillColor`. Reads give colours back by these names.
- Shapes: a diamond's label gets half its width and an ellipse's 70%, so make a decision diamond at least 200 wide for a two-word label. `kind`: `rectangle` | `diamond` | `ellipse`; `fill`: `none` | `hatch` | `cross` | `solid`; `strokeWidth`: `fine` | `medium` | `bold`; `dash`: `solid` | `dashed` | `dotted`; `rough`: `none` | `some` | `full`.
- Edges: attach via `fromNode`/`toNode`, `fromShape`/`toShape`, or `fromPoint`/`toPoint` `[x, y]`; `fromSide`/`toSide`: `top` | `right` | `bottom` | `left`; `lineStyle`: `curve` | `straight` | `elbow`; `fromEnd`/`toEnd`: `none` | `arrow`.
- Ids: responses name the note `note_id`; every `id` inside `nodes`, `shapes`, and `edges` belongs to that item. `read_note`, `update_note`, and `render_canvas_image` take the `note_id`. Symbolic keys (`"id": "api"`) only name items added in the same call; later calls use the UUIDs the response gave back.
- Layers: boxes, shapes, and edges share one paint order, and the newest item paints on top. Within one call, shapes go lowest, then edges, then nodes, so a band or frame drawn around text never hides it. `"layer": "back"` sends an item under everything (a background band added later), and `"layer": "front"` brings it over everything; both work on add and update.
- A shape's `opacity` fades its outline and fill together; for a soft band use `fill: "solid"` with a pale `fillColor` and low `opacity`.
- Nodes: `width` is 80 to 1600 (a wider or narrower one is held to the limit and reported in `warnings`); an image node's defaults to the image's own, up to 640. A node with no `color` has no border, so give it one when it should read as a box. Its box is drawn 4 units outside its `x`/`y`/`width`, so to line a node up with a shape, place the node 4 units inside.
- Shape labels: give a shape `"label": "Database"` and Focus centres the text on it (`"labelPosition": "top"` for a band's or frame's title), as a borderless node grouped with the shape. Don't place your own node over a shape for its name. Moving or resizing the shape with `update_shapes` takes the label along; `"label": null` removes it.
- Edge routing: an edge attaches at the middle of the side you name. `straight` is one line. `elbow` leaves each end 24 units straight out of its side, then turns at the midpoint between the ends, so two boxes in one row joined top-to-top run 24 units above them. `curve` bends smoothly between the two sides. Every label sits halfway along its edge, so leave room there; several edges on one side meet at the same point. Edges attach at a node's drawn border, and an arrowhead stops just short of it. For a grid, connect one row to the next with `elbow` edges from `bottom` to `top`; an edge from the end of one row back to the start of the next otherwise runs across the whole row.
- Folders: the user files notes in folders in the notes bar. A new note goes to the `AI` folder unless `folder` names a path such as `"Projects/Focus"` (made if missing; `""` is the top level); `update_note` with `folder` moves a note. List, search, and read give each note's `folder`; file a note beside related ones.
- Projects: tag notes with the project name (`"tags": ["my-project"]`), find the tags in use with `list_ai_tags`, and narrow `list_ai_notes` or `search_ai_notes` with `"tags": ["my-project"]`. Tags only narrow within `#{allowlist_tag}`.
- Images: `read_note` lists every image in `images` with its `image_hash`, `pixel_width`/`pixel_height`, `format`, `bytes`, `alt` text, its `node_id` on a canvas, and on a page the text just before and after it. Call `read_image` with its node_id, block_id, or image_hash to see one (`crop` zooms into part of it), or pass `include_images: true` to `read_note` to see the first few at once (768 px on the longest side unless `image_max_side` says otherwise, about 400 to 800 tokens each, roughly width × height / 750, so ask only when you need to see them). Adding an image without alt text gives a warning. Add an image on a page with a Markdown line `![alt text](C:\Users\you\Pictures\shot.png)` (inside a JSON string each backslash is written twice, `C:\\Users\\...`), or `![alt text](focus-image:<image_hash>)` for one already in Focus (reads write page images this way), and on a canvas with a node's `"image"` (a path or an `image_hash`; the node needs no `type`); give it alt text saying what it shows. On a canvas `images[].node_id` is the image's node, which `read_image` takes as well as its `image_hash`. The path must be a full local path to a file named `.png`, `.jpg`, `.jpeg`, `.jfif`, `.gif`, `.webp`, or `.bmp`: another name, a relative path, an unknown image_hash, or a network path (`\\server\share`, which would make Windows sign in to that machine) is an error, and a web image stays a line of text, since Focus doesn't download images. A path where Focus finds no image it can read gets one message whether the file is missing, unreadable, too big, or not an image, so check the path you meant. Change alt text with the page op `set_alt` or a node's `alt` in `update_nodes`.
- `canvas_ops.update_edges` can move an end (`fromNode`/`toNode`, `fromShape`/`toShape`, `fromPoint`/`toPoint`, or a side alone) and restyle it (`strokeWidth`, `dash`, `rough`, `opacity`, `color`, `lineStyle`, arrowheads) without removing the edge; `"label": null` (or `""`) removes its label.
- `create_note_space`, `update_note`, and `read_note` on a Space always give four lists, empty when clean: `overlaps` (boxes that collide), `hidden` (a filled shape paints over a node's text), `crossings` (an edge runs through a node or a shape that isn't one of its ends, or along a shape's outline within 6 units with `near: true`, or within 6 units of a node's border with `near: true`; it runs back over its own shape's label; it runs under another edge's label or along another edge; two edges cross, with `at` where; an edge's label sits on a node or on another label, or another edge passes within 6 units of it with `near: true`; a shape's label runs past its shape or wraps, so the shape needs to be wider), and `warnings` (a value Focus held to its limits, a node or shape a removal left with no lines, a decision diamond a removal left with one way out, a node or shape a removal left with lines out but none coming in, or an image without alt text). Each item gives ids and names (`a_name`, `node_name`, `edge_name`: a node's first line, a shape's label, an edge's "from → to (label)") and a hint. `crossings` lists the ones that cut through or hide something first; near misses and two edges crossing say `minor: true`, and can often stay when a fix would make the layout worse. When there are crossings, `crossings_summary` counts `major` and `minor`, and with many a `layout_tip` says how to lay the diagram out again instead of moving items one at a time. Fix the major ones before you finish.
- Responses: every item has one shape in every reply. A node or shape is its `id`, `name`, `x`, `y`, `width`, and `height` (and `key` when the call gave one; a shape's label node is its `label_node`, an image node adds its `alt`). An edge is its `id` and `name` (and `key`); only a read adds its ends, label, and styles. An edge's `name` is always its ends, then its label: "In stock? → Cancel (no)". Create gives every item. A canvas update gives only what it touched: the `nodes`, `shapes`, and `edges` it added or changed, with `"change": "added"` or `"updated"`; edges the call didn't name but moved, by moving or changing what they run between, with `"change": "rerouted"`; the label nodes it placed (with `label_of`); and `removed`, which lists the lines and labels that went with a removed node or shape as well as what you named, by id and name. Call `render_canvas_image` once on complex diagrams to visually inspect spacing and hand-drawn ink; `max_side` sets its size (default 1568 px), and its text part gives `scale` and `canvas_bounds`, so canvas x = `canvas_bounds.x` + pixel x / `scale`.
- `update_note`'s `canvas_ops` items take the same fields as `create_note_space`'s `canvas` items, plus `id` for an update.

### Minimal `.canvas` Example
```json
{{
  "nodes": [
    {{ "id": "client", "x": 0, "y": 40, "width": 260, "color": "blue", "text": "## Client\n- Sends JSON-RPC" }},
    {{ "id": "db", "x": 620, "y": 40, "width": 260, "color": "green", "text": "## Store\n- Persists state" }}
  ],
  "shapes": [
    {{ "id": "gate", "kind": "diamond", "x": 360, "y": 30, "width": 160, "height": 110, "strokeColor": "orange", "fill": "solid", "fillColor": "#fff3e0", "label": "**Auth?**" }}
  ],
  "edges": [
    {{ "fromNode": "client", "fromSide": "right", "toShape": "gate", "toSide": "left", "label": "request", "lineStyle": "curve" }},
    {{ "fromShape": "gate", "fromSide": "right", "toNode": "db", "toSide": "left", "label": "allowed", "color": "green", "lineStyle": "elbow" }}
  ]
}}
```
"###
    )
}

fn read_resource(
    params: &Value,
    library: Entity<AppLibrary>,
    settings: &McpSettings,
    cx: &mut AsyncApp,
) -> Result<Value, String> {
    let uri = params
        .get("uri")
        .and_then(Value::as_str)
        .ok_or_else(|| "resource uri is required".to_owned())?;
    match uri {
        "focus://guide" => Ok(json!({
            "contents": [{
                "uri": "focus://guide",
                "mimeType": "text/markdown",
                "text": focus_guide_markdown(settings)
            }]
        })),
        "focus://notes" => {
            require_notes_read(settings)?;
            let notes = cx.update(|cx| {
                let lib = library.read(cx);
                lib.ai_notes(&settings.allowlist_tag)
                    .into_iter()
                    .take(200)
                    .map(|s| {
                        json!({
                            "note_id": s.id().to_string(),
                            "title": s.title().map(|t| t.as_str()).unwrap_or("Untitled"),
                            "layout": layout_key(s.layout()),
                            "tags": shown_tags(lib, s, &settings.allowlist_tag),
                            "updated_at_ms": s.updated_at().as_millis(),
                        })
                    })
                    .collect::<Vec<_>>()
            });
            let body = json!({
                "allowlist_tag": format!("#{}", settings.allowlist_tag),
                "count": notes.len(),
                "notes": notes,
            })
            .to_string();
            Ok(json!({
                "contents": [{
                    "uri": "focus://notes",
                    "mimeType": "application/json",
                    "text": body
                }]
            }))
        }
        other => Err(format!("Unknown resource URI: {other}")),
    }
}

/// Dispatches one framed IPC request JSON from the `--mcp` bridge and returns the
/// JSON response payload.
pub async fn handle_ipc_request(
    req: Value,
    library: Entity<AppLibrary>,
    store: Writer,
    settings: McpSettings,
    cx: &mut AsyncApp,
) -> Value {
    let method = req
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or_default();

    if !settings.enabled {
        return ipc_error("Local AI (MCP) is disabled in Focus Settings.");
    }

    match method {
        "ping" => ipc_ok(json!({ "ok": true })),
        "tools/list" => ipc_ok(json!({ "tools": tool_definitions(&settings) })),
        "prompts/list" => ipc_ok(json!({ "prompts": prompt_definitions(&settings) })),
        "prompts/get" => {
            let params = req.get("params").cloned().unwrap_or_else(|| json!({}));
            match get_prompt(&params, &settings) {
                Ok(result) => ipc_ok(result),
                Err(msg) => ipc_error(&msg),
            }
        }
        "resources/list" => ipc_ok(json!({ "resources": resource_definitions(&settings) })),
        "resources/read" => {
            let params = req.get("params").cloned().unwrap_or_else(|| json!({}));
            match read_resource(&params, library, &settings, cx) {
                Ok(result) => ipc_ok(result),
                Err(msg) => ipc_error(&msg),
            }
        }
        "tools/call" => {
            let name = req
                .get("params")
                .and_then(|p| p.get("name"))
                .and_then(Value::as_str)
                .unwrap_or_default();
            let args = req
                .get("params")
                .and_then(|p| p.get("arguments"))
                .cloned()
                .unwrap_or_else(|| json!({}));
            // Every call is checked against the tool's own schema first.
            let schema = input_schema(&settings, name);
            let checked = match schema {
                Some(schema) => validate::check_args(name, &schema, &args),
                None => Ok(()),
            };
            let result = match checked {
                Ok(()) => call_tool(name, args, library, store, &settings, cx).await,
                Err(msg) => Err(msg),
            };
            match result {
                Ok(content) => ipc_ok(json!({
                    "content": content,
                    "isError": false
                })),
                Err(msg) => ipc_ok(json!({
                    "content": [{ "type": "text", "text": msg }],
                    "isError": true
                })),
            }
        }
        other => ipc_error(&format!("unknown IPC method: {other}")),
    }
}

fn ipc_ok(result: Value) -> Value {
    json!({ "ok": true, "result": result })
}

fn ipc_error(message: &str) -> Value {
    json!({ "ok": false, "error": message })
}

/// One compact JSON text part: indentation would cost a quarter or more of
/// every response's tokens.
fn text_content(value: Value) -> Vec<Value> {
    let text = value.to_string();
    vec![json!({ "type": "text", "text": text })]
}

async fn call_tool(
    name: &str,
    args: Value,
    library: Entity<AppLibrary>,
    store: Writer,
    settings: &McpSettings,
    cx: &mut AsyncApp,
) -> Result<Vec<Value>, String> {
    match name {
        "list_ai_notes" => {
            require_notes_read(settings)?;
            tool_list_ai_notes(args, library, settings, cx)
        }
        "list_ai_tags" => {
            require_notes_read(settings)?;
            tool_list_ai_tags(library, settings, cx)
        }
        "search_ai_notes" => {
            require_notes_read(settings)?;
            tool_search_ai_notes(args, library, store, settings, cx).await
        }
        "read_note" => {
            require_notes_read(settings)?;
            tool_read_note(args, library, store, settings, cx).await
        }
        "render_canvas_image" => {
            require_notes_read(settings)?;
            tool_render_canvas_image(args, library, store, settings, cx).await
        }
        "read_image" => {
            require_notes_read(settings)?;
            tool_read_image(args, library, store, settings, cx).await
        }
        "create_note_page" => {
            require_notes_write(settings)?;
            let (asked, lib) = (args.clone(), library.clone());
            let path = folder_arg(&asked)?.unwrap_or_else(|| AI_FOLDER.to_owned());
            let answer = tool_create_note_page(args, library, settings, cx).await;
            let answer = file_new_note(answer, &path, &lib, cx);
            let renamed = cx.update(|cx| tags_normalized(lib.read(cx), &asked, &["tags"]));
            with_field(answer, "tags_normalized", renamed)
        }
        "create_note_space" => {
            require_notes_write(settings)?;
            let (asked, lib) = (args.clone(), library.clone());
            let path = folder_arg(&asked)?.unwrap_or_else(|| AI_FOLDER.to_owned());
            let answer = tool_create_note_space(args, library, settings, cx).await;
            let answer = file_new_note(answer, &path, &lib, cx);
            let renamed = cx.update(|cx| tags_normalized(lib.read(cx), &asked, &["tags"]));
            with_field(answer, "tags_normalized", renamed)
        }
        "update_note" => {
            require_notes_write(settings)?;
            let mut args = args;
            let folder = folder_arg(&args)?;
            if let Some(path) = &folder {
                let id = parse_space_id(&args, "note_id")?;
                let placed = move_ai_note(id, path, &library, settings, cx)?;
                if let Some(obj) = args.as_object_mut() {
                    obj.remove("folder");
                }
                let only_moved = args
                    .as_object()
                    .is_some_and(|obj| obj.keys().all(|key| key == "note_id"));
                if only_moved {
                    return Ok(text_content(json!({ "note_id": id.to_string(), "folder": placed })));
                }
            }
            let (asked, lib) = (args.clone(), library.clone());
            // A tag taken off may go with its last note, so it is looked up
            // first; one put on, after.
            let taken_off = cx.update(|cx| tags_normalized(lib.read(cx), &asked, &["remove_tags"]));
            let answer = tool_update_note(args, library, store, settings, cx).await;
            let mut renamed = cx.update(|cx| tags_normalized(lib.read(cx), &asked, &["add_tags"]));
            renamed.extend(taken_off);
            with_field(answer, "tags_normalized", renamed)
        }
        "add_flashcards" => {
            require_notes_write(settings)?;
            tool_add_flashcards(args, library, store, settings, cx).await
        }
        "trash_note" => {
            require_trash(settings)?;
            tool_trash_note(args, library, settings, cx)
        }
        "restore_note" => {
            require_trash(settings)?;
            tool_restore_note(args, library, settings, cx)
        }
        "list_tasks" => {
            require_tasks(settings)?;
            tool_list_tasks(args, library, settings, cx)
        }
        "create_task" => {
            require_tasks(settings)?;
            tool_create_task(args, library, cx)
        }
        "update_task" => {
            require_tasks(settings)?;
            tool_update_task(args, library, store, settings, cx).await
        }
        "get_focus_timer" => {
            require_timer(settings)?;
            tool_get_focus_timer(library, settings, cx)
        }
        "control_focus_timer" => {
            require_timer(settings)?;
            tool_control_focus_timer(args, library, settings, cx)
        }
        _ => Err(format!("Unknown tool: {name}")),
    }
}

/// Each tag a call wrote otherwise than the note carries it, as
/// `{from, to}`: without its leading `#`, and in the spelling of the tag it
/// matched, since tags match ignoring case and keep the spelling they were
/// first given (`#Ops` joins an existing `ops`).
fn tags_normalized(lib: &AppLibrary, args: &Value, keys: &[&str]) -> Vec<Value> {
    keys.iter()
        .filter_map(|key| args.get(*key).and_then(Value::as_array))
        .flatten()
        .filter_map(Value::as_str)
        .filter_map(|raw| {
            let name = parse_allowlist_tag(raw)?;
            let stored = lib.tags().find(|tag| tag.key() == name.key()).map_or_else(
                || name.as_str().to_owned(),
                |tag| tag.name().as_str().to_owned(),
            );
            (stored != raw).then(|| json!({ "from": raw, "to": stored }))
        })
        .collect()
}

/// A tool's answer with `key` added to its JSON part, unless `items` is
/// empty.
fn with_field(
    answer: Result<Vec<Value>, String>,
    key: &str,
    items: Vec<Value>,
) -> Result<Vec<Value>, String> {
    let mut content = answer?;
    if items.is_empty() {
        return Ok(content);
    }
    if let Some(first) = content.first_mut()
        && let Some(Ok(Value::Object(mut obj))) =
            first["text"].as_str().map(serde_json::from_str::<Value>)
    {
        obj.insert(key.into(), Value::Array(items));
        first["text"] = json!(Value::Object(obj).to_string());
    }
    Ok(content)
}

fn require_notes_read(settings: &McpSettings) -> Result<(), String> {
    if settings.notes_access.can_read() {
        Ok(())
    } else {
        Err("Note access is disabled in Focus Settings → Local AI (MCP).".into())
    }
}

fn require_notes_write(settings: &McpSettings) -> Result<(), String> {
    if settings.notes_access.can_write() {
        Ok(())
    } else {
        Err(
            "Note editing/creation is disabled (currently Read only or Off in Focus Settings → Local AI (MCP))."
                .into(),
        )
    }
}

fn require_trash(settings: &McpSettings) -> Result<(), String> {
    require_notes_write(settings)?;
    if settings.can_trash() {
        Ok(())
    } else {
        Err("Moving notes to the Trash and back is off in Focus Settings → Local AI (MCP); the user can restore notes from Focus → Trash.".into())
    }
}

fn require_tasks(settings: &McpSettings) -> Result<(), String> {
    if settings.allow_tasks {
        Ok(())
    } else {
        Err("Tasks access is disabled in Focus Settings → Local AI (MCP).".into())
    }
}

fn require_timer(settings: &McpSettings) -> Result<(), String> {
    if settings.allow_timer {
        Ok(())
    } else {
        Err("Focus timer access is disabled in Focus Settings → Local AI (MCP).".into())
    }
}

/// Ensures an allowlist-tagged note's document is loaded in memory.
/// Always returns the generic `"Note not found"` if the note does not exist or
/// does not carry the allowlist tag — never reveals untagged notes.
/// Gives each block hit in a search result its block's `kind`, and a
/// checklist item's `done`, so a search is enough to act on. A note that
/// can't be loaded keeps its hits as they are.
async fn mark_hit_blocks(
    result: &mut Value,
    library: &Entity<AppLibrary>,
    store: &Writer,
    settings: &McpSettings,
    cx: &mut AsyncApp,
) {
    let Some(space) = result["note_id"].as_str().and_then(SpaceId::parse_str) else {
        return;
    };
    let hits_blocks = result["hits"]
        .as_array()
        .is_some_and(|hits| hits.iter().any(|hit| hit.get("block_id").is_some()));
    if !hits_blocks
        || ensure_ai_document_loaded(space, library, store, settings, cx)
            .await
            .is_err()
    {
        return;
    }
    cx.update(|cx| {
        let lib = library.read(cx);
        if let Some(doc) = lib.document(space) {
            hit_details(doc, &mut result["hits"]);
        }
    });
}

/// What every block hit says, in the Trash or out: its block's `kind`, a
/// checklist item's `done`, and on a Space the node the text is in (or the
/// shape it labels), which canvas_ops take.
fn hit_details(doc: &Document, hits: &mut Value) {
    for hit in hits.as_array_mut().into_iter().flatten() {
        let block = hit
            .get("block_id")
            .and_then(Value::as_str)
            .and_then(BlockId::parse_str)
            .and_then(|id| doc.block(id));
        let Some(block) = block else {
            continue;
        };
        hit["kind"] = json!(kind_key(block.kind()));
        if let BlockKind::Check { done } = block.kind() {
            hit["done"] = json!(done);
        }
        if let Some(node) = block.textbox() {
            match labelled_shape(doc, node) {
                Some(shape) => {
                    hit["shape_id"] = json!(shape.to_string());
                    hit["shape_name"] = json!(shape_name(doc, shape));
                }
                None => {
                    hit["node_id"] = json!(node.to_string());
                    hit["node_name"] = json!(node_name(doc, node));
                }
            }
        }
    }
}

/// A note as every list, search, Trash, and restore reply names it.
fn note_entry(lib: &AppLibrary, space: &focus_model::Space, allowlist_tag: &str) -> Value {
    let mut entry = json!({
        "note_id": space.id().to_string(),
        "title": space.title().map(|t| t.as_str()).unwrap_or("Untitled"),
        "layout": layout_key(space.layout()),
        "tags": shown_tags(lib, space, allowlist_tag),
    });
    if let Some(folder) = lib.space_folder(space.id()) {
        entry["folder"] = json!(lib.folder_path(folder));
    }
    entry
}

/// The `folder` a call names: `None` when it names none, `Some("")` for
/// the top level.
fn folder_arg(args: &Value) -> Result<Option<String>, String> {
    match args.get("folder") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(path)) => Ok(Some(path.trim().to_owned())),
        Some(_) => Err("folder is a path string, like \"Projects/Focus\"".into()),
    }
}

/// Puts a note the call just made in the folder at `path`, and says where
/// in its answer.
fn file_new_note(
    answer: Result<Vec<Value>, String>,
    path: &str,
    library: &Entity<AppLibrary>,
    cx: &mut AsyncApp,
) -> Result<Vec<Value>, String> {
    let mut content = answer?;
    let Some(first) = content.first_mut() else {
        return Ok(content);
    };
    let Some(Ok(Value::Object(mut obj))) = first["text"].as_str().map(serde_json::from_str::<Value>)
    else {
        return Ok(content);
    };
    let Some(id) = obj
        .get("note_id")
        .and_then(Value::as_str)
        .and_then(SpaceId::parse_str)
    else {
        return Ok(content);
    };
    let placed = cx.update(|cx| {
        let now = Clock::now(cx);
        library.update(cx, |lib, cx| {
            let folder = lib.ensure_folder_path(path, now).ok().flatten();
            let _ = lib.set_space_folder(id, folder);
            cx.notify();
            lib.space_folder(id).map(|f| lib.folder_path(f))
        })
    });
    obj.insert("folder".into(), json!(placed.unwrap_or_default()));
    first["text"] = json!(Value::Object(obj).to_string());
    Ok(content)
}

/// Moves an active #ai note to the folder at `path`, made if missing, and
/// gives the path it landed in, empty at the top level.
fn move_ai_note(
    id: SpaceId,
    path: &str,
    library: &Entity<AppLibrary>,
    settings: &McpSettings,
    cx: &mut AsyncApp,
) -> Result<String, String> {
    cx.update(|cx| {
        let now = Clock::now(cx);
        library.update(cx, |lib, cx| {
            if !lib
                .ai_notes(&settings.allowlist_tag)
                .iter()
                .any(|space| space.id() == id)
            {
                return Err(NOTE_NOT_FOUND.to_owned());
            }
            let folder = lib
                .ensure_folder_path(path, now)
                .map_err(|_| format!("folder {path:?} can't be made"))?;
            lib.set_space_folder(id, folder)
                .map_err(|_| "this note can't move to a folder".to_owned())?;
            cx.notify();
            Ok(folder.map(|f| lib.folder_path(f)).unwrap_or_default())
        })
    })
}

/// A note in the Trash adds when it went there and how long it has left.
fn in_trash_since(
    mut entry: Value,
    at: focus_model::Timestamp,
    now: focus_model::Timestamp,
) -> Value {
    entry["trashed_at_ms"] = json!(at.as_millis());
    entry["days_left"] = json!(days_left(at, now));
    entry
}

async fn ensure_ai_document_loaded(
    space_id: SpaceId,
    library: &Entity<AppLibrary>,
    store: &Writer,
    settings: &McpSettings,
    cx: &mut AsyncApp,
) -> Result<(), String> {
    let allowlist_tag = settings.allowlist_tag.as_str();
    let needs_load = cx.update(|cx| {
        let lib = library.read(cx);
        if !lib.is_ai_note(space_id, allowlist_tag) {
            let now = Clock::now(cx);
            return Err(note_not_found(lib, &space_id.to_string(), settings, now));
        }
        Ok(lib.needs_document(space_id))
    })?;
    if needs_load {
        let task = cx.update(|cx| loads::load(store, library, space_id, cx));
        task.await?;
        // Re-check allowlist after async load in case tag was removed mid-load.
        let still_allowed = cx.update(|cx| library.read(cx).is_ai_note(space_id, allowlist_tag));
        if !still_allowed {
            return Err(NOTE_NOT_FOUND.to_owned());
        }
    }
    Ok(())
}

/// "Note not found", naming the note `raw` belongs to when it is the id of
/// a node, a shape, or an edge in an allowlisted note rather than a note's,
/// as a model easily mistakes one for the other. Only allowlisted notes
/// already loaded are looked in, so nothing untagged is ever revealed.
fn note_not_found(
    lib: &AppLibrary,
    raw: &str,
    settings: &McpSettings,
    now: focus_model::Timestamp,
) -> String {
    let allowlist_tag = settings.allowlist_tag.as_str();
    if let Some(trashed) = in_trash(lib, raw, settings, now) {
        return format!("Note not found among active notes: {trashed}");
    }
    if SpaceId::parse_str(raw).is_none() {
        return NOTE_NOT_FOUND.to_owned();
    }
    if let Some((kind, space)) = owner_of(lib, raw, allowlist_tag) {
        let title = space.title().map(|t| t.as_str()).unwrap_or("Untitled");
        return format!(
            "Note not found: {raw} is the id of a {kind} in the note {title:?}; pass that note's note_id {}",
            space.id()
        );
    }
    let notes = lib.ai_notes(allowlist_tag);
    // A mistyped id is a few characters off the one meant.
    let want = raw.trim().to_ascii_lowercase();
    let near = notes
        .iter()
        .map(|space| (edit_distance(&want, &space.id().to_string()), space))
        .filter(|(distance, _)| *distance <= 4)
        .min_by_key(|(distance, _)| *distance);
    if let Some((_, space)) = near {
        let title = space.title().map(|t| t.as_str()).unwrap_or("Untitled");
        return format!(
            "Note not found: did you mean {} ({title:?})? list_ai_notes or search_ai_notes give note ids",
            space.id()
        );
    }
    NOTE_NOT_FOUND.to_owned()
}

/// The allowlisted note, already loaded, that holds the node, shape, edge,
/// or block `raw` names, with which kind of item it is. Nothing untagged is
/// looked in.
fn owner_of<'a>(
    lib: &'a AppLibrary,
    raw: &str,
    allowlist_tag: &str,
) -> Option<(&'static str, &'a focus_model::Space)> {
    let (node, shape, edge, block) = (
        BoxId::parse_str(raw)?,
        ShapeId::parse_str(raw)?,
        ConnectionId::parse_str(raw)?,
        BlockId::parse_str(raw)?,
    );
    lib.ai_notes(allowlist_tag).into_iter().find_map(|space| {
        let doc = lib.document(space.id())?;
        let kind = if doc.textbox(node).is_some() {
            "node"
        } else if doc.shape(shape).is_some() {
            "shape"
        } else if doc.connection(edge).is_some() {
            "edge"
        } else if doc.block(block).is_some() {
            "block"
        } else {
            return None;
        };
        Some((kind, space))
    })
}

/// How many of its days in the Trash a note trashed `at` has left.
fn days_left(at: focus_model::Timestamp, now: focus_model::Timestamp) -> i64 {
    let gone = now.as_millis().saturating_sub(at.as_millis()) / 86_400_000;
    (TRASH_RETENTION_DAYS - gone).max(0)
}

/// When `raw` is a note in the Trash that carries the allowlist tag: which
/// note, and how to bring it back.
fn in_trash(
    lib: &AppLibrary,
    raw: &str,
    settings: &McpSettings,
    now: focus_model::Timestamp,
) -> Option<String> {
    let id = SpaceId::parse_str(raw)?;
    let (note, at) = lib.trashed_ai_note(id, &settings.allowlist_tag)?;
    let title = note.title().map(|t| t.as_str()).unwrap_or("Untitled");
    let back = if settings.can_trash() {
        "restore_note brings it back, then read or edit it"
    } else {
        "the user can restore it from Focus → Trash"
    };
    Some(format!(
        "{id} ({title:?}) is in the Focus Trash, {} days before Focus deletes it; {back}",
        days_left(at, now)
    ))
}

/// A warning for each image among a page's `blocks` with no alt text.
fn blocks_without_alt(doc: &Document, blocks: impl Iterator<Item = BlockId>) -> Vec<String> {
    blocks
        .filter(|id| {
            doc.block(*id)
                .is_some_and(|block| block.kind().is_image() && block.alt().trim().is_empty())
        })
        .map(|id| {
            format!(
                "image block {id} has no alt text, so a reader can't tell what it shows without opening it; set_alt with its block_id describes it"
            )
        })
        .collect()
}

/// A warning for each image node among `nodes` with no alt text.
fn nodes_without_alt(doc: &Document, nodes: impl Iterator<Item = BoxId>) -> Vec<String> {
    nodes
        .filter(|id| image_alt(doc, *id).is_some_and(|alt| alt.trim().is_empty()))
        .map(|id| {
            format!(
                "image node {id} has no alt text, so a reader can't tell what it shows without opening it; update_nodes with its id and alt describes it"
            )
        })
        .collect()
}

/// What Focus changed in what a call asked for: each node width it held to
/// what a box may be, and each opacity it held to 10 to 100. `requested`
/// pairs a node with the width the call gave it.
fn clamp_warnings(
    doc: Option<&Document>,
    requested: &[(BoxId, f32)],
    canvas: &Value,
) -> Vec<String> {
    let mut warnings = Vec::new();
    for (id, want) in requested {
        if let Some(doc) = doc
            && let Some(got) = doc.textbox(*id).map(|tb| tb.width())
            && (got - want).abs() > 0.5
        {
            let name = node_name(doc, *id);
            warnings.push(format!(
                "node {id} ({name:?}): width {want} was held to {got} (a node is {} to {} wide)",
                focus_model::TextBox::MIN_WIDTH,
                focus_model::TextBox::MAX_WIDTH
            ));
        }
    }
    fn walk(value: &Value, out: &mut Vec<String>) {
        match value {
            Value::Object(map) => {
                if let Some(op) = map.get("opacity").and_then(Value::as_f64)
                    && !(10.0..=100.0).contains(&op)
                {
                    let held = op.clamp(10.0, 100.0);
                    let who = map.get("id").and_then(Value::as_str).unwrap_or("an item");
                    out.push(format!(
                        "{who}: opacity {op} was held to {held} (10 to 100)"
                    ));
                }
                map.values().for_each(|v| walk(v, out));
            }
            Value::Array(items) => items.iter().for_each(|v| walk(v, out)),
            _ => {}
        }
    }
    walk(canvas, &mut warnings);
    warnings
}

fn layout_key(layout: Layout) -> &'static str {
    match layout {
        Layout::Pages => "pages",
        Layout::Canvas => "canvas",
        Layout::Pdf => "pdf",
    }
}

fn parse_layout_filter(raw: &str) -> Result<Layout, String> {
    match raw {
        "pages" => Ok(Layout::Pages),
        "canvas" => Ok(Layout::Canvas),
        "pdf" => Ok(Layout::Pdf),
        other => Err(format!(
            "invalid layout {other:?} (use pages, canvas, or pdf)"
        )),
    }
}

/// A note's tags as a response gives them: every tag but the allowlist
/// tag, which every note here carries.
fn shown_tags(lib: &AppLibrary, space: &focus_model::Space, allowlist_tag: &str) -> Vec<String> {
    let allow = parse_allowlist_tag(allowlist_tag).map(|t| t.key());
    space_tags(lib, space)
        .into_iter()
        .filter(|name| parse_allowlist_tag(name).map(|t| t.key()) != allow)
        .collect()
}

/// Searches the allowlisted notes in the Trash, which the index leaves out:
/// a note matches when its title and text hold every word, each as the
/// start of a word. Each comes with up to 3 hits and its days left.
async fn search_trash(
    raw_query: &str,
    args: &Value,
    limit: usize,
    library: Entity<AppLibrary>,
    store: Writer,
    settings: &McpSettings,
    cx: &mut AsyncApp,
) -> Result<Vec<Value>, String> {
    let words = query_word_list(raw_query);
    if words.is_empty() {
        return Err("query needs at least one word".into());
    }
    let wanted = filter_tags(args)?;
    let (now, notes) = cx.update(|cx| {
        let lib = library.read(cx);
        let keys: Vec<_> = wanted.iter().map(|name| name.key()).collect();
        let notes: Vec<(SpaceId, String, Layout, Value, focus_model::Timestamp)> = lib
            .trashed_ai_notes(&settings.allowlist_tag)
            .into_iter()
            .filter(|(space, _)| {
                keys.iter().all(|key| {
                    space
                        .tags()
                        .iter()
                        .filter_map(|id| lib.tag(*id))
                        .any(|tag| tag.key() == *key)
                })
            })
            .map(|(space, at)| {
                (
                    space.id(),
                    space
                        .title()
                        .map(|t| t.as_str())
                        .unwrap_or("Untitled")
                        .to_owned(),
                    space.layout(),
                    note_entry(lib, space, &settings.allowlist_tag),
                    at,
                )
            })
            .collect();
        (Clock::now(cx), notes)
    });
    let holds = holds_word;
    let mut results = Vec::new();
    for (id, title, layout, entry, at) in notes {
        let doc = match layout {
            Layout::Pdf => None,
            _ => store.load_document(id, layout).await.ok(),
        };
        let blocks: Vec<(BlockId, String)> = doc
            .iter()
            .flat_map(|doc| {
                doc.iter()
                    .map(|(block, _)| (block.id(), block.text().to_owned()))
            })
            .collect();
        let every = words
            .iter()
            .all(|word| holds(&title, word) || blocks.iter().any(|(_, text)| holds(text, word)));
        if !every {
            continue;
        }
        let mut candidates = Vec::new();
        if words.iter().any(|word| holds(&title, word)) {
            candidates.push((title.clone(), json!({ "match_kind": "title" })));
        }
        let mut found: Vec<(usize, &(BlockId, String))> = blocks
            .iter()
            .map(|block| (words.iter().filter(|w| holds(&block.1, w)).count(), block))
            .filter(|(count, _)| *count > 0)
            .collect();
        found.sort_by_key(|b| std::cmp::Reverse(b.0));
        candidates.extend(found.into_iter().map(|(_, (block, text))| {
            (
                text.clone(),
                json!({
                    "match_kind": "block",
                    "block_id": block.to_string(),
                    "snippet": preview(text),
                }),
            )
        }));
        let mut hits = Value::Array(pick_hits(&words, candidates));
        if let Some(doc) = &doc {
            hit_details(doc, &mut hits);
        }
        let mut result = in_trash_since(entry, at, now);
        result["hits"] = hits;
        results.push(result);
    }
    let total = results.len();
    results.truncate(limit);
    Ok(text_content(json!({
        "query": raw_query,
        "allowlist_tag": format!("#{}", settings.allowlist_tag),
        "in_trash": true,
        "count": results.len(),
        "total": total,
        "truncated": total > results.len(),
        "results": results,
        "restore": "restore_note with their note_ids brings them back",
    })))
}

fn space_tags(lib: &AppLibrary, space: &focus_model::Space) -> Vec<String> {
    space
        .tags()
        .iter()
        .filter_map(|id| lib.tag(*id))
        .map(|t| t.name().as_str().to_owned())
        .collect()
}

/// The tags a list or a search narrows to, all of which a note must carry:
/// `tags`, which only narrow within the allowlist tag, never widen past
/// it.
fn filter_tags(args: &Value) -> Result<Vec<TagName>, String> {
    let names: Vec<&str> = args
        .get("tags")
        .and_then(Value::as_array)
        .map(|items| items.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let mut out: Vec<TagName> = Vec::new();
    for raw in names {
        let name = parse_allowlist_tag(raw).ok_or_else(|| format!("invalid tag {raw:?}"))?;
        if !out.iter().any(|seen| seen.key() == name.key()) {
            out.push(name);
        }
    }
    Ok(out)
}

/// The tags the allowlisted notes carry besides the allowlist tag, with how
/// many notes carry each, most used first: the projects and kinds an agent
/// can narrow a list or a search to.
fn tool_list_ai_tags(
    library: Entity<AppLibrary>,
    settings: &McpSettings,
    cx: &mut AsyncApp,
) -> Result<Vec<Value>, String> {
    let tags = cx.update(|cx| {
        let lib = library.read(cx);
        let allow = parse_allowlist_tag(&settings.allowlist_tag).map(|t| t.key());
        let mut counts: std::collections::HashMap<String, usize> = Default::default();
        for space in lib.ai_notes(&settings.allowlist_tag) {
            for name in space_tags(lib, space) {
                let key = parse_allowlist_tag(&name).map(|t| t.key());
                if key.is_some() && key != allow {
                    *counts.entry(name).or_default() += 1;
                }
            }
        }
        let mut tags: Vec<(String, usize)> = counts.into_iter().collect();
        tags.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        tags.into_iter()
            .map(|(tag, notes)| json!({ "tag": tag, "notes": notes }))
            .collect::<Vec<_>>()
    });
    Ok(text_content(json!({
        "allowlist_tag": format!("#{}", settings.allowlist_tag),
        "count": tags.len(),
        "tags": tags,
    })))
}

fn tool_list_ai_notes(
    args: Value,
    library: Entity<AppLibrary>,
    settings: &McpSettings,
    cx: &mut AsyncApp,
) -> Result<Vec<Value>, String> {
    let layout_filter = match args.get("layout").and_then(Value::as_str) {
        Some(raw) => Some(parse_layout_filter(raw)?),
        None => None,
    };
    let wanted = filter_tags(&args)?;
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .unwrap_or(50)
        .clamp(1, 200) as usize;
    let in_trash = args
        .get("in_trash")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if in_trash {
        require_trash(settings)?;
    }

    let notes = cx.update(|cx| {
        let lib = library.read(cx);
        let now = Clock::now(cx);
        let ids: Vec<_> = wanted
            .iter()
            .filter_map(|name| {
                lib.tags()
                    .find(|t| t.name().key() == name.key())
                    .map(|t| t.id())
            })
            .collect();
        // A tag no note carries matches nothing.
        if ids.len() < wanted.len() {
            return (0, Vec::new());
        }
        let matching: Vec<(&focus_model::Space, Option<focus_model::Timestamp>)> = if in_trash {
            lib.trashed_ai_notes(&settings.allowlist_tag)
                .into_iter()
                .map(|(s, at)| (s, Some(at)))
                .collect()
        } else {
            lib.ai_notes(&settings.allowlist_tag)
                .into_iter()
                .map(|s| (s, None))
                .collect()
        };
        let matching: Vec<_> = matching
            .into_iter()
            .filter(|(s, _)| layout_filter.is_none_or(|l| s.layout() == l))
            .filter(|(s, _)| ids.iter().all(|tid| s.tags().contains(tid)))
            .collect();
        let total = matching.len();
        let notes = matching
            .into_iter()
            .take(limit)
            .map(|(s, trashed_at)| {
                let mut note = note_entry(lib, s, &settings.allowlist_tag);
                note["favorite"] = json!(s.is_favorite());
                note["created_at_ms"] = json!(s.created_at().as_millis());
                note["updated_at_ms"] = json!(s.updated_at().as_millis());
                match trashed_at {
                    Some(at) => in_trash_since(note, at, now),
                    None => note,
                }
            })
            .collect::<Vec<_>>();
        (total, notes)
    });
    let (total, notes) = notes;

    let mut out = json!({
        "allowlist_tag": format!("#{}", settings.allowlist_tag),
        "count": notes.len(),
        "total": total,
        "truncated": total > notes.len(),
        "notes": notes,
    });
    if in_trash {
        out["in_trash"] = json!(true);
        out["restore"] = json!(
            "restore_note with their note_ids brings them back; Focus deletes each for good when its days_left run out"
        );
    }
    Ok(text_content(out))
}

/// How many matches a search looks through, how many it gives per note,
/// and how many it weighs per note to give one for each word.
const SEARCH_HITS: usize = 500;
const HITS_PER_NOTE: usize = 3;
const CANDIDATES_PER_NOTE: usize = 12;

/// The words of a query, lowercased, as the index splits them.
fn query_word_list(raw: &str) -> Vec<String> {
    focus_store::query_words(raw)
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// Whether `word` starts a word of `text`, as the index matches.
fn holds_word(text: &str, word: &str) -> bool {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .any(|token| token.starts_with(word))
}

/// Up to `HITS_PER_NOTE` of a note's `candidates` (each its text and its
/// hit), best first: first one for each query word a hit holds, so a
/// two-word search shows where each word is, then the best of the rest.
fn pick_hits(words: &[String], candidates: Vec<(String, Value)>) -> Vec<Value> {
    let mut picked: Vec<usize> = Vec::new();
    let mut uncovered: Vec<&String> = words.iter().collect();
    for (ix, (text, _)) in candidates.iter().enumerate() {
        if picked.len() >= HITS_PER_NOTE || uncovered.is_empty() {
            break;
        }
        if uncovered.iter().any(|w| holds_word(text, w)) {
            uncovered.retain(|w| !holds_word(text, w));
            picked.push(ix);
        }
    }
    for ix in 0..candidates.len() {
        if picked.len() >= HITS_PER_NOTE {
            break;
        }
        if !picked.contains(&ix) {
            picked.push(ix);
        }
    }
    picked.sort_unstable();
    let mut candidates: Vec<Option<Value>> =
        candidates.into_iter().map(|(_, hit)| Some(hit)).collect();
    picked
        .into_iter()
        .filter_map(|ix| candidates[ix].take())
        .collect()
}

async fn tool_search_ai_notes(
    args: Value,
    library: Entity<AppLibrary>,
    store: Writer,
    settings: &McpSettings,
    cx: &mut AsyncApp,
) -> Result<Vec<Value>, String> {
    let raw_query = args
        .get("query")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .unwrap_or(25)
        .clamp(1, 100) as usize;
    if args.get("in_trash").and_then(Value::as_bool) == Some(true) {
        require_trash(settings)?;
        return search_trash(raw_query, &args, limit, library, store, settings, cx).await;
    }
    let allow_name = parse_allowlist_tag(&settings.allowlist_tag)
        .ok_or_else(|| "invalid allowlist tag".to_owned())?;

    // Strip any user-supplied `#tag` tokens from raw_query and force ONLY the
    // allowlist tag prefix so search can never widen outside `#ai`.
    let clean_words = focus_store::query_words(raw_query);
    let narrowing: String = filter_tags(&args)?.iter().map(tag_term).collect();
    let scoped_query = format!("{}{}{}", tag_term(&allow_name), narrowing, clean_words);

    // Each note the answer shows comes with its next best matches.
    let more = focus_store::More {
        spaces: limit,
        per_space: CANDIDATES_PER_NOTE,
    };
    let words = query_word_list(raw_query);
    let search_result = store.search_more(&scoped_query, SEARCH_HITS, more).await;
    let hits = match search_result {
        Ok(hits) => hits,
        Err(SearchError::UnknownTag { .. }) => Vec::new(),
        Err(SearchError::Stopped) => return Err("Focus storage thread stopped".into()),
        Err(SearchError::Failed { reason }) => return Err(format!("Search failed: {reason}")),
    };

    let notes_found = hits
        .iter()
        .filter_map(|hit| match hit {
            Hit::Space { space, .. } => Some(*space),
            Hit::Task { .. } => None,
        })
        .collect::<std::collections::HashSet<_>>()
        .len();
    let cut_short = notes_found >= SEARCH_HITS;
    let (total, results) = cx.update(|cx| {
        let lib = library.read(cx);
        // Each note once, in rank order, with its first few matches.
        let mut order: Vec<SpaceId> = Vec::new();
        let mut matches: HashMap<SpaceId, Vec<(String, Value)>> = HashMap::new();
        for hit in hits {
            let Hit::Space { space, at, snippet } = hit else {
                continue;
            };
            // Defense-in-depth hard allowlist post-filter!
            if !lib.is_ai_note(space, &settings.allowlist_tag) {
                continue;
            }
            let found = matches.entry(space).or_insert_with(|| {
                order.push(space);
                Vec::new()
            });
            if found.len() >= CANDIDATES_PER_NOTE {
                continue;
            }
            let mut each = match at {
                HitAt::Title => json!({ "match_kind": "title" }),
                HitAt::Block(bid) => json!({ "match_kind": "block", "block_id": bid.to_string() }),
                HitAt::Page(p) => json!({ "match_kind": "pdf_page", "page": p }),
            };
            each["snippet"] = json!(snippet.text());
            found.push((snippet.text().to_owned(), each));
        }
        let total = order.len();
        let results: Vec<Value> = order
            .into_iter()
            .take(limit)
            .filter_map(|space| {
                let meta = lib.space(space)?;
                let mut result = note_entry(lib, meta, &settings.allowlist_tag);
                result["hits"] = json!(pick_hits(
                    &words,
                    matches.remove(&space).unwrap_or_default()
                ));
                Some(result)
            })
            .collect();
        (total, results)
    });
    let mut results = results;
    for result in &mut results {
        mark_hit_blocks(result, &library, &store, settings, cx).await;
    }

    Ok(text_content(json!({
        "query": raw_query,
        "allowlist_tag": format!("#{}", settings.allowlist_tag),
        "count": results.len(),
        "total": total,
        "truncated": cut_short || total > results.len(),
        "results": results,
    })))
}

async fn tool_read_note(
    args: Value,
    library: Entity<AppLibrary>,
    store: Writer,
    settings: &McpSettings,
    cx: &mut AsyncApp,
) -> Result<Vec<Value>, String> {
    let note_id = parse_space_id(&args, "note_id")?;
    let include_blocks = args
        .get("include_blocks")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let from_block = args
        .get("from_block")
        .and_then(Value::as_str)
        .map(|raw| {
            BlockId::parse_str(raw).ok_or_else(|| format!("from_block {raw:?} isn't a block id"))
        })
        .transpose()?;
    let max_blocks = args
        .get("max_blocks")
        .and_then(Value::as_u64)
        .unwrap_or(PAGE_BLOCKS as u64)
        .clamp(1, MAX_PAGE_BLOCKS as u64) as usize;
    let include_images = args
        .get("include_images")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let image_side = args
        .get("image_max_side")
        .and_then(Value::as_u64)
        .map_or(note_images::READ_SIDE, |side| {
            side.min(u32::MAX as u64) as u32
        });
    ensure_ai_document_loaded(note_id, &library, &store, settings, cx).await?;
    let image_store = image_store(cx)?;

    let (mut payload, attach) = cx.update(
        |cx| -> Result<(Value, Vec<note_images::NoteImage>), String> {
            let text_system = cx.text_system().clone();
            let lib = library.read(cx);
            if !lib.is_ai_note(note_id, &settings.allowlist_tag) {
                return Err(NOTE_NOT_FOUND.to_owned());
            }
            let meta = lib
                .space(note_id)
                .ok_or_else(|| NOTE_NOT_FOUND.to_owned())?;
            let title = meta.title().map(|t| t.as_str()).unwrap_or("Untitled");
            let tags = shown_tags(lib, meta, &settings.allowlist_tag);
            let doc = lib
                .document(note_id)
                .ok_or_else(|| "Note document unavailable".to_owned())?;

            match meta.layout() {
                Layout::Pages => {
                    let total = doc.iter().len();
                    let range = page_window(doc, from_block, max_blocks)?;
                    let (start, end) = (range.start, range.end);
                    let window;
                    let shown = if start == 0 && end == total {
                        doc
                    } else {
                        window = window_page(doc, range)?;
                        &window
                    };
                    let (md, assets) = focus_model::markdown_with(
                        shown,
                        title,
                        vec![],
                        |_| "png",
                        focus_model::Cards::Shorthand,
                    );
                    let md = note_images::link_images(md, &assets);
                    let mut obj = serde_json::Map::new();
                    obj.insert("note_id".into(), json!(note_id.to_string()));
                    obj.insert("title".into(), json!(title));
                    obj.insert("layout".into(), json!("pages"));
                    obj.insert("tags".into(), json!(tags));
                    obj.insert("updated_at_ms".into(), json!(meta.updated_at().as_millis()));
                    obj.insert("markdown".into(), json!(md));
                    if include_blocks {
                        let blocks: Vec<Value> =
                            shown.iter().map(|(b, _)| block_summary(doc, b)).collect();
                        obj.insert("blocks".into(), Value::Array(blocks));
                    }
                    if start > 0 || end < total {
                        obj.insert("total_blocks".into(), json!(total));
                        obj.insert("truncated".into(), json!(end < total));
                        if let Some((next, _)) = doc.iter().nth(end) {
                            obj.insert("next_from_block".into(), json!(next.id().to_string()));
                        }
                    }
                    insert_ink(&mut obj, doc);
                    Ok((Value::Object(obj), note_images::images_in(shown)))
                }
                Layout::Canvas => {
                    let wts = WindowTextSystem::new(text_system);
                    let check = check_canvas(doc, &wts);
                    let heights = check.heights;
                    let mut obj = serde_json::Map::new();
                    obj.insert("note_id".into(), json!(note_id.to_string()));
                    obj.insert("title".into(), json!(title));
                    obj.insert("layout".into(), json!("canvas"));
                    obj.insert("tags".into(), json!(tags));
                    obj.insert("updated_at_ms".into(), json!(meta.updated_at().as_millis()));
                    obj.insert(
                        "canvas".into(),
                        document_to_canvas_value(doc, Some(&heights), include_blocks),
                    );
                    obj.extend(layout_lists(doc, &heights, &check.crossings, vec![]));
                    insert_ink(&mut obj, doc);
                    Ok((Value::Object(obj), note_images::images_in(doc)))
                }
                Layout::Pdf => {
                    let mut obj = serde_json::Map::new();
                    obj.insert("note_id".into(), json!(note_id.to_string()));
                    obj.insert("title".into(), json!(title));
                    obj.insert("layout".into(), json!("pdf"));
                    obj.insert("tags".into(), json!(tags));
                    obj.insert("updated_at_ms".into(), json!(meta.updated_at().as_millis()));
                    obj.insert("note".into(), json!("PDF note content is read-only."));
                    insert_ink(&mut obj, doc);
                    Ok((Value::Object(obj), vec![]))
                }
            }
        },
    )?;

    // Every image is described; with `include_images` the first few are
    // attached too, within the byte budget.
    let described = cx.update(|cx| {
        let lib = library.read(cx);
        let doc = lib.document(note_id)?;
        Some(
            attach
                .iter()
                .map(|each| note_images::image_meta(&image_store, doc, each))
                .collect::<Vec<Value>>(),
        )
    });
    // A Space's image nodes give only their `image_hash`; `images` has the
    // rest.
    if payload["layout"] != "canvas" {
        note_images::annotate(&mut payload, &image_store);
    }
    if let Some(described) = described.filter(|d| !d.is_empty()) {
        payload["images"] = Value::Array(described);
    }
    let mut out = Vec::new();
    if include_images && !attach.is_empty() {
        let store = image_store.clone();
        let wanted = attach.clone();
        let sent = cx
            .background_executor()
            .spawn(async move {
                let mut sent = Vec::new();
                let mut bytes = 0;
                for each in wanted.iter().take(note_images::ATTACH_MAX) {
                    let Ok(raw) = store.read(each.image.hash) else {
                        continue;
                    };
                    let Ok(picture) = note_images::picture(&raw, None, image_side) else {
                        continue;
                    };
                    if bytes + picture.bytes.len() > note_images::ATTACH_BYTES {
                        break;
                    }
                    bytes += picture.bytes.len();
                    sent.push((each.block, picture));
                }
                sent
            })
            .await;
        let attached: Vec<String> = sent.iter().map(|(block, _)| block.to_string()).collect();
        payload["images_attached"] = json!(attached);
        if attached.len() < attach.len() {
            payload["images_not_attached"] = json!(format!(
                "{} more image(s) not attached to keep this answer small; use read_image for each",
                attach.len() - attached.len()
            ));
        }
        out.extend(
            sent.iter()
                .map(|(_, picture)| note_images::image_content(picture)),
        );
    }
    let mut content = text_content(payload);
    content.extend(out);
    Ok(content)
}

/// Which blocks of a page one `read_note` gives: from `from_block` (or the
/// top), at most `max_blocks` of them.
fn page_window(
    doc: &Document,
    from_block: Option<BlockId>,
    max_blocks: usize,
) -> Result<std::ops::Range<usize>, String> {
    let start = match from_block {
        Some(id) => doc.index_of(id).ok_or_else(|| {
            format!(
                "from_block {id} isn't in this note; read_note without it to start from the top"
            )
        })?,
        None => 0,
    };
    Ok(start..(start + max_blocks).min(doc.iter().len()))
}

/// The blocks in `range` as a page of their own, to export a long page a
/// window at a time.
fn window_page(doc: &Document, range: std::ops::Range<usize>) -> Result<Document, String> {
    let blocks: Vec<focus_model::Block> = doc
        .iter()
        .skip(range.start)
        .take(range.len())
        .map(|(b, _)| b.clone())
        .collect();
    Document::pages(doc.space(), blocks, vec![])
        .map_err(|_| "couldn't cut the page into a window".to_owned())
}

/// How many blocks `read_note` gives at once by default, and at most.
const PAGE_BLOCKS: usize = 400;
const MAX_PAGE_BLOCKS: usize = 2000;

/// `ink_summary`, given only when the note has ink.
fn insert_ink(obj: &mut serde_json::Map<String, Value>, doc: &Document) {
    if doc.strokes().next().is_some() {
        obj.insert("ink_summary".into(), ink_summary(doc));
    }
}

/// The image store, which the app sets up at startup.
fn image_store(cx: &mut AsyncApp) -> Result<std::sync::Arc<focus_store::ImageStore>, String> {
    cx.update(|cx| cx.try_global::<Images>().map(|images| images.0.clone()))
        .ok_or_else(|| "Image store unavailable".to_owned())
}

async fn tool_read_image(
    args: Value,
    library: Entity<AppLibrary>,
    store: Writer,
    settings: &McpSettings,
    cx: &mut AsyncApp,
) -> Result<Vec<Value>, String> {
    let note_id = parse_space_id(&args, "note_id")?;
    let raw = args
        .get("image")
        .and_then(Value::as_str)
        .ok_or_else(|| "image is required: a node_id, block_id, or image_hash".to_owned())?
        .to_owned();
    let crop = match args.get("crop") {
        None | Some(Value::Null) => None,
        Some(value) => {
            let side = |key: &str| {
                value
                    .get(key)
                    .and_then(Value::as_u64)
                    .and_then(|n| u32::try_from(n).ok())
                    .ok_or_else(|| format!("crop needs a whole-number {key}"))
            };
            Some([side("x")?, side("y")?, side("width")?, side("height")?])
        }
    };
    let max_side = args
        .get("max_side")
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok())
        .unwrap_or(note_images::SEND_SIDE);
    ensure_ai_document_loaded(note_id, &library, &store, settings, cx).await?;
    let image_store = image_store(cx)?;
    let (found, meta) = cx.update(|cx| {
        let lib = library.read(cx);
        if !lib.is_ai_note(note_id, &settings.allowlist_tag) {
            return Err(NOTE_NOT_FOUND.to_owned());
        }
        let doc = lib
            .document(note_id)
            .ok_or_else(|| "Note document unavailable".to_owned())?;
        let found = note_images::find_image(doc, &raw)?;
        let meta = note_images::image_meta(&image_store, doc, &found);
        Ok((found, meta))
    })?;
    let hash = found.image.hash;
    let sent = cx
        .background_executor()
        .spawn(async move {
            let bytes = image_store
                .read(hash)
                .map_err(|_| "the image's file is missing from Focus's image folder".to_owned())?;
            note_images::picture(&bytes, crop, max_side)
        })
        .await?;
    let mut meta = meta;
    meta["sent_width"] = json!(sent.size[0]);
    meta["sent_height"] = json!(sent.size[1]);
    if let Some([x, y, w, h]) = sent.crop {
        meta["crop"] = json!({ "x": x, "y": y, "width": w, "height": h });
        if crop != sent.crop {
            meta["clamped"] = json!({ "crop": [x, y, w, h] });
        }
    }
    let mut content = vec![note_images::image_content(&sent)];
    content.extend(text_content(meta));
    Ok(content)
}

async fn tool_render_canvas_image(
    args: Value,
    library: Entity<AppLibrary>,
    store: Writer,
    settings: &McpSettings,
    cx: &mut AsyncApp,
) -> Result<Vec<Value>, String> {
    let note_id = parse_space_id(&args, "note_id")?;
    let background = match args
        .get("background")
        .and_then(Value::as_str)
        .unwrap_or("light")
    {
        "light" => CanvasBackground::Light,
        "dark" => CanvasBackground::Dark,
        "transparent" => CanvasBackground::Transparent,
        other => {
            return Err(format!(
                "invalid background {other:?} (use light, dark, or transparent)"
            ));
        }
    };
    let max_side = args
        .get("max_side")
        .and_then(Value::as_u64)
        .unwrap_or(note_images::SEND_SIDE as u64)
        .clamp(64, MAX_RENDER_SIDE as u64) as u32;

    ensure_ai_document_loaded(note_id, &library, &store, settings, cx).await?;

    let (doc, title, images, text_system) = cx.update(|cx| {
        let lib = library.read(cx);
        if !lib.is_ai_note(note_id, &settings.allowlist_tag) {
            return Err(NOTE_NOT_FOUND.to_owned());
        }
        let meta = lib
            .space(note_id)
            .ok_or_else(|| NOTE_NOT_FOUND.to_owned())?;
        if meta.layout() != Layout::Canvas {
            return Err("render_canvas_image only draws a Space (canvas).".to_owned());
        }
        let doc = lib
            .document(note_id)
            .cloned()
            .ok_or_else(|| "Canvas document not loaded".to_owned())?;
        let title = meta
            .title()
            .map(|t| t.as_str().to_owned())
            .unwrap_or_else(|| "Untitled".to_owned());
        let images = cx
            .try_global::<Images>()
            .map(|img| img.0.clone())
            .ok_or_else(|| "Image store unavailable".to_owned())?;
        let text_system = cx.text_system().clone();
        Ok((doc, title, images, text_system))
    })?;

    let drawn = cx
        .background_executor()
        .spawn(async move {
            let wts = WindowTextSystem::new(text_system);
            canvas_png_fit(
                &doc,
                &wts,
                background,
                |hash| images.read(hash).ok(),
                max_side,
            )
        })
        .await?;

    let b64 = base64::engine::general_purpose::STANDARD.encode(&drawn.png);
    let [x, y, width, height] = drawn.bounds;
    // Enough to map a pixel back to the canvas: canvas = x + pixel / scale.
    let about = json!({
        "note_id": note_id.to_string(),
        "title": title,
        "width_px": drawn.pixels[0],
        "height_px": drawn.pixels[1],
        "scale": (f64::from(drawn.scale) * 1000.0).round() / 1000.0,
        "canvas_bounds": { "x": x.round() as i64, "y": y.round() as i64, "width": width.round() as i64, "height": height.round() as i64 },
        "background": background.key(),
    });
    let mut out = vec![json!({
        "type": "image",
        "data": b64,
        "mimeType": "image/png"
    })];
    out.extend(text_content(about));
    Ok(out)
}

/// The longest side `render_canvas_image` draws.
const MAX_RENDER_SIDE: u32 = 4096;

async fn tool_create_note_page(
    args: Value,
    library: Entity<AppLibrary>,
    settings: &McpSettings,
    cx: &mut AsyncApp,
) -> Result<Vec<Value>, String> {
    let title = parse_title(&args, Titling::Create)?;
    let markdown = args
        .get("markdown")
        .and_then(Value::as_str)
        .ok_or_else(|| "markdown is required".to_owned())?;
    let extra_tags = parse_extra_tags(&args);
    let return_ids = args
        .get("return_block_ids")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let (parsed, notes) = page_blocks(markdown, cx).await?;

    let result = cx.update(|cx| {
        let now = Clock::now(cx);
        library.update(cx, |lib, cx| {
            let (id, block_ids) = lib
                .create_ai_page(title, parsed, &settings.allowlist_tag, &extra_tags, now)
                .map_err(ai_err_message)?;
            cx.notify();
            let meta = lib.space(id).unwrap();
            // The headings are enough to aim an edit; every id comes on asking.
            let headings: Vec<Value> = lib
                .document(id)
                .map(|doc| {
                    doc.iter()
                        .filter_map(|(block, _)| {
                            let level = match block.kind() {
                                BlockKind::Heading(HeadingLevel::One) => 1,
                                BlockKind::Heading(HeadingLevel::Two) => 2,
                                BlockKind::Heading(HeadingLevel::Three) => 3,
                                _ => return None,
                            };
                            Some(json!({ "id": block.id().to_string(), "level": level, "text": block.text() }))
                        })
                        .collect()
                })
                .unwrap_or_default();
            let mut out = json!({
                "note_id": id.to_string(),
                "title": meta.title().map(|t| t.as_str()).unwrap_or("Untitled"),
                "layout": "pages",
                "tags": shown_tags(lib, meta, &settings.allowlist_tag),
                "block_count": block_ids.len(),
            });
            if let (Some(first), Some(last)) = (block_ids.first(), block_ids.last()) {
                out["first_block_id"] = json!(first.to_string());
                out["last_block_id"] = json!(last.to_string());
            }
            if !headings.is_empty() {
                let total = headings.len();
                out["headings"] = json!(headings.into_iter().take(HEADINGS_MAX).collect::<Vec<_>>());
                if total > HEADINGS_MAX {
                    out["headings_total"] = json!(total);
                }
            }
            if return_ids {
                out["block_ids"] = json!(block_ids.iter().map(|b| b.to_string()).collect::<Vec<_>>());
            }
            if block_ids.len() > PAGE_BLOCKS {
                out["reads"] = json!(format!(
                    "read_note gives {PAGE_BLOCKS} blocks at a time, so this page takes {} reads; max_blocks up to {MAX_PAGE_BLOCKS} takes fewer",
                    block_ids.len().div_ceil(PAGE_BLOCKS)
                ));
            }
            if !notes.is_empty() {
                out["converted"] = json!(converted_json(None, &notes));
            }
            let warnings: Vec<String> = lib
                .document(id)
                .map(|doc| blocks_without_alt(doc, block_ids.iter().copied()))
                .unwrap_or_default();
            if !warnings.is_empty() {
                out["warnings"] = json!(warnings);
            }
            Ok::<Value, String>(out)
        })
    })?;

    Ok(text_content(result))
}

async fn tool_create_note_space(
    args: Value,
    library: Entity<AppLibrary>,
    settings: &McpSettings,
    cx: &mut AsyncApp,
) -> Result<Vec<Value>, String> {
    let title = parse_title(&args, Titling::Create)?;
    let extra_tags = parse_extra_tags(&args);
    if args.get("canvas").is_some() && args.get("canvas_json").is_some() {
        return Err("pass canvas or canvas_json, not both".into());
    }
    let canvas_val = if let Some(obj) = args.get("canvas") {
        obj.clone()
    } else if let Some(raw) = args.get("canvas_json").and_then(Value::as_str) {
        let parsed = serde_json::from_str::<Value>(raw)
            .map_err(|e| format!("canvas_json isn't valid JSON: {e}"))?;
        validate::check_args("canvas_json", &canvas_schema(), &parsed)?;
        parsed
    } else {
        json!({})
    };
    let canvas_val = resolve_node_images(canvas_val, "nodes", cx).await?;
    let spec = parse_canvas_spec(&canvas_val)?;
    let widths: Vec<f32> = spec.nodes.iter().map(|node| node.width).collect();

    let result = cx.update(|cx| {
        let now = Clock::now(cx);
        let wts = WindowTextSystem::new(cx.text_system().clone());
        let measure = |doc: &Document, id: BoxId| measure_box(doc, id, &wts);
        library.update(cx, |lib, cx| {
            let tag = &settings.allowlist_tag;
            let created = lib
                .create_ai_canvas(title, spec, tag, &extra_tags, &measure, now)
                .map_err(ai_err_message)?;
            cx.notify();
            let meta = lib.space(created.space_id).unwrap();
            let doc = lib
                .document(created.space_id)
                .ok_or_else(|| "the new Space isn't loaded".to_owned())?;
            let check = check_canvas(doc, &wts);
            let heights = &check.heights;
            let requested: Vec<(BoxId, f32)> = created
                .node_ids
                .iter()
                .map(|(_, id)| *id)
                .zip(widths.iter().copied())
                .collect();
            let mut warnings = clamp_warnings(Some(doc), &requested, &canvas_val);
            warnings.extend(nodes_without_alt(
                doc,
                created.node_ids.iter().map(|(_, id)| *id),
            ));
            let nodes: Vec<Value> = created
                .node_ids
                .iter()
                .map(|(key, id)| node_summary(doc, key.as_deref(), *id, Some(heights)))
                .collect();
            let shapes: Vec<Value> = created
                .shape_ids
                .iter()
                .map(|(key, id)| shape_summary(doc, key.as_deref(), *id, Some(heights)))
                .collect();
            // The call just sent each edge's ends, so they aren't sent back.
            let edges: Vec<Value> = created
                .edge_ids
                .iter()
                .map(|(key, id)| edge_summary(doc, key.as_deref(), *id))
                .collect();
            let mut out = serde_json::Map::new();
            out.insert("note_id".into(), json!(created.space_id.to_string()));
            out.insert(
                "title".into(),
                json!(meta.title().map(|t| t.as_str()).unwrap_or("Untitled")),
            );
            out.insert("layout".into(), json!("canvas"));
            out.insert(
                "tags".into(),
                json!(shown_tags(lib, meta, &settings.allowlist_tag)),
            );
            out.insert("nodes".into(), Value::Array(nodes));
            out.insert("shapes".into(), Value::Array(shapes));
            out.insert("edges".into(), Value::Array(edges));
            out.extend(layout_lists(doc, heights, &check.crossings, warnings));
            Ok::<Value, String>(Value::Object(out))
        })
    })?;

    Ok(text_content(result))
}

async fn tool_update_note(
    args: Value,
    library: Entity<AppLibrary>,
    store: Writer,
    settings: &McpSettings,
    cx: &mut AsyncApp,
) -> Result<Vec<Value>, String> {
    let note_id = parse_space_id(&args, "note_id")?;
    ensure_ai_document_loaded(note_id, &library, &store, settings, cx).await?;

    let rename = parse_title(&args, Titling::Update)?;
    let retag = parse_retag(&args, &settings.allowlist_tag)?;
    if rename.is_none()
        && !EDIT_FIELDS
            .iter()
            .any(|key| asks_for_change(args.get(*key)))
    {
        return Err(
            "nothing to change: update_note takes title, add_tags, or remove_tags, and append_markdown or operations on a Note Page, or canvas_ops on a Space"
                .into(),
        );
    }
    let (layout, title_before) = cx.update(|cx| {
        let lib = library.read(cx);
        if !lib.is_ai_note(note_id, &settings.allowlist_tag) {
            return Err(NOTE_NOT_FOUND.to_owned());
        }
        let space = lib
            .space(note_id)
            .ok_or_else(|| NOTE_NOT_FOUND.to_owned())?;
        retag.check(lib, space)?;
        Ok((space.layout(), title_of(lib, note_id)))
    })?;

    // Page edits and canvas edits don't mix, and a field for the other
    // layout would otherwise do nothing.
    let page_fields = ["append_markdown", "operations"]
        .into_iter()
        .find(|key| args.get(*key).is_some());
    match (layout, page_fields, args.get("canvas_ops").is_some()) {
        (Layout::Pages, _, true) => {
            return Err(
                "this note is a Note Page; canvas_ops only edits a Space (canvas). Use operations or append_markdown"
                    .into(),
            );
        }
        (Layout::Canvas, Some(key), _) => {
            return Err(format!(
                "this note is a Space (canvas); {key} only edits a Note Page. Use canvas_ops"
            ));
        }
        _ => {}
    }

    match layout {
        Layout::Pages => {
            // Each op with the name its `converted` notes give it.
            let mut ops = Vec::new();
            if let Some(md) = args.get("append_markdown").and_then(Value::as_str) {
                ops.push((
                    "append_markdown".to_owned(),
                    PageOp::AppendMarkdown {
                        markdown: md.to_owned(),
                    },
                ));
            }
            if let Some(arr) = args.get("operations").and_then(Value::as_array) {
                // `find` names a block in the note as it is before the call.
                let mut find_block = |find: &str| {
                    cx.update(|cx| {
                        library
                            .read(cx)
                            .find_ai_block(note_id, &settings.allowlist_tag, find)
                            .map_err(ai_err_message)
                    })
                };
                let mut sections = Vec::new();
                for (ix, item) in arr.iter().enumerate() {
                    let op = parse_page_op(item, &mut find_block)
                        .map_err(|e| format!("operations[{ix}]: {e}"))?;
                    if item.get("section").and_then(Value::as_bool) == Some(true) {
                        sections.push(ops.len());
                    }
                    ops.push((format!("operations[{ix}]"), op));
                }
                // `section: true` inserts after the heading's whole
                // section, as the note is before the call.
                cx.update(|cx| {
                    let lib = library.read(cx);
                    let doc = lib
                        .document(note_id)
                        .ok_or_else(|| NOTE_NOT_FOUND.to_owned())?;
                    for at in sections {
                        let (name, op) = &mut ops[at];
                        if let PageOp::InsertAfter { block_id, .. } = op {
                            *block_id =
                                section_end(doc, *block_id).map_err(|e| format!("{name}: {e}"))?;
                        }
                    }
                    Ok::<_, String>(())
                })?;
            }
            // Markdown that adds blocks is parsed here, images stored and
            // conversions noted, and goes in as blocks.
            let mut parsed_ops = Vec::with_capacity(ops.len());
            let mut op_names = Vec::with_capacity(ops.len());
            let mut converted = Vec::new();
            let mut updates = Vec::new();
            for (name, op) in ops {
                op_names.push(name.clone());
                let (at, markdown) = match &op {
                    PageOp::AppendMarkdown { markdown } => (focus_model::InsertAt::End, markdown),
                    PageOp::InsertAfter { block_id, markdown } => {
                        (focus_model::InsertAt::After(*block_id), markdown)
                    }
                    PageOp::InsertBefore { block_id, markdown } => {
                        (focus_model::InsertAt::Before(*block_id), markdown)
                    }
                    PageOp::UpdateBlock {
                        block_id,
                        kind,
                        markdown: Some(markdown),
                        ..
                    } => {
                        updates.push((name, *block_id, *kind, markdown.clone()));
                        parsed_ops.push(op);
                        continue;
                    }
                    _ => {
                        parsed_ops.push(op);
                        continue;
                    }
                };
                let (blocks, notes) = page_blocks(markdown, cx)
                    .await
                    .map_err(|e| format!("{name}: {e}"))?;
                converted.extend(converted_json(Some(&name), &notes));
                parsed_ops.push(PageOp::InsertBlocks { at, blocks });
            }
            let ops = parsed_ops;
            let names = op_names;
            let result = cx.update(|cx| {
                let now = Clock::now(cx);
                library.update(cx, |lib, cx| {
                    // What an update_block's Markdown loses, unless it lands
                    // in a code block, which takes it as written.
                    for (name, block_id, kind, markdown) in &updates {
                        let current = lib
                            .document(note_id)
                            .and_then(|doc| doc.block(*block_id))
                            .map(|block| block.kind());
                        if kind.or(current).is_some_and(BlockKind::is_code) {
                            continue;
                        }
                        let (_, notes) = focus_model::parse_markdown_report(markdown);
                        converted.extend(converted_json(Some(name), &notes));
                    }
                    let replaces = ops
                        .iter()
                        .any(|op| matches!(op, PageOp::ReplaceText { .. }));
                    let edits = lib
                        .apply_ai_page_ops(note_id, &settings.allowlist_tag, rename, ops, now)
                        .map_err(|err| page_err_message(err, &names))?;
                    retag.apply(lib, note_id, &settings.allowlist_tag, now)?;
                    cx.notify();
                    let meta = lib.space(note_id).unwrap();
                    let mut out = json!({
                        "note_id": note_id.to_string(),
                        "title": meta.title().map(|t| t.as_str()).unwrap_or("Untitled"),
                        "layout": "pages",
                        "tags": shown_tags(lib, meta, &settings.allowlist_tag),
                    });
                    if let Some(change) = retitled(&title_before, &title_of(lib, note_id))
                        && rename.is_none()
                    {
                        out["retitled"] = change;
                    }
                    let doc = lib.document(note_id).unwrap();
                    let summaries = |ids: &[BlockId]| -> Vec<Value> {
                        ids.iter()
                            .filter_map(|id| doc.block(*id))
                            .map(|block| block_summary(doc, block))
                            .collect()
                    };
                    let removed: Vec<Value> = edits
                        .removed
                        .iter()
                        .map(|(id, kind)| json!({ "id": id.to_string(), "kind": kind_key(*kind) }))
                        .collect();
                    // The first block of each run the call added says what
                    // it follows: the preview of the block before it, or
                    // null at the top of the page.
                    let fresh: HashSet<BlockId> = edits.added.iter().copied().collect();
                    let mut added = summaries(&edits.added);
                    for (item, id) in added.iter_mut().zip(&edits.added) {
                        let before = doc
                            .index_of(*id)
                            .and_then(|ix| ix.checked_sub(1))
                            .and_then(|ix| doc.get(ix));
                        match before {
                            Some(block) if fresh.contains(&block.id()) => {}
                            Some(block) => item["after"] = json!(block_preview(block)),
                            None => item["after"] = Value::Null,
                        }
                    }
                    for (key, list) in [
                        ("added", added),
                        ("updated", summaries(&edits.updated)),
                        ("removed", removed),
                    ] {
                        let total = list.len();
                        let last = list.last().and_then(|item| item.get("id")).cloned();
                        out[key] = Value::Array(list.into_iter().take(EDIT_LIST_MAX).collect());
                        if total > EDIT_LIST_MAX {
                            out[format!("{key}_total")] = json!(total);
                            // The end of what it did, for the next edit to aim at.
                            if let Some(last) = last {
                                out[format!("{key}_last_id")] = last;
                            }
                        }
                    }
                    if replaces {
                        out["replaced"] = json!(edits.replaced);
                    }
                    let mut warnings: Vec<String> = edits
                        .mixed_marks
                        .iter()
                        .map(|id| {
                            format!(
                                "replace_text in block {id}: the replaced text mixed formatting (such as bold and plain), so the new text took the formatting where it starts; set it exactly with update_block and Markdown"
                            )
                        })
                        .collect();
                    // New images, and images whose alt text the call cleared.
                    warnings.extend(blocks_without_alt(
                        doc,
                        edits.added.iter().chain(&edits.updated).copied(),
                    ));
                    if !warnings.is_empty() {
                        out["warnings"] = json!(warnings);
                    }
                    if !converted.is_empty() {
                        out["converted"] = Value::Array(converted);
                    }
                    Ok::<Value, String>(out)
                })
            })?;
            Ok(text_content(result))
        }
        Layout::Canvas => {
            let ops_json = match args.get("canvas_ops").cloned() {
                Some(ops) => resolve_node_images(ops, "add_nodes", cx).await?,
                None => Value::Null,
            };
            let canvas_ops = match &ops_json {
                Value::Null => focus_model::CanvasOps::default(),
                ops => parse_canvas_ops(ops)?,
            };
            let updated_widths: Vec<(BoxId, f32)> = canvas_ops
                .update_nodes
                .iter()
                .filter_map(|upd| Some((upd.id, upd.width?)))
                .collect();
            // What the call changes in place, to give back with what it adds.
            let updated_nodes: Vec<BoxId> = canvas_ops.update_nodes.iter().map(|u| u.id).collect();
            let updated_shapes: Vec<ShapeId> =
                canvas_ops.update_shapes.iter().map(|u| u.id).collect();
            let updated_edges: Vec<ConnectionId> =
                canvas_ops.update_edges.iter().map(|u| u.id).collect();
            let removes = !(canvas_ops.remove_nodes.is_empty()
                && canvas_ops.remove_shapes.is_empty()
                && canvas_ops.remove_edges.is_empty());
            let moves = !(updated_nodes.is_empty() && updated_shapes.is_empty());
            let added_widths: Vec<f32> =
                canvas_ops.add_nodes.iter().map(|node| node.width).collect();
            let result = cx.update(|cx| {
                let now = Clock::now(cx);
                let wts = WindowTextSystem::new(cx.text_system().clone());
                let measure = |doc: &Document, id: BoxId| measure_box(doc, id, &wts);
                library.update(cx, |lib, cx| {
                    let tag = &settings.allowlist_tag;
                    // Names from before, for what the call removes, and what
                    // had lines, to say what a removal leaves without one.
                    let (names, linked) = match lib.document(note_id) {
                        Some(doc) if removes => (names_of(doc), Linked::of(doc)),
                        _ => (HashMap::new(), Linked::default()),
                    };
                    // Each line's route from before, when the call moves or
                    // changes a node or shape, to say which lines it moved.
                    let routes_before = match lib.document(note_id) {
                        Some(doc) if moves => check_canvas(doc, &wts).routes,
                        _ => HashMap::new(),
                    };
                    let updated = lib
                        .apply_ai_canvas_ops(note_id, tag, rename, canvas_ops, &measure, now)
                        .map_err(ai_err_message)?;
                    retag.apply(lib, note_id, tag, now)?;
                    cx.notify();
                    let meta = lib.space(note_id).unwrap();
                    let doc = lib
                        .document(note_id)
                        .ok_or_else(|| "the Space isn't loaded".to_owned())?;
                    let check = check_canvas(doc, &wts);
                    let heights = &check.heights;
                    let mut requested = updated_widths.clone();
                    requested.extend(
                        updated
                            .added_nodes
                            .iter()
                            .map(|(_, id)| *id)
                            .zip(added_widths.iter().copied()),
                    );
                    let mut warnings = clamp_warnings(Some(doc), &requested, &ops_json);
                    warnings.extend(linked.lost_on(doc));
                    warnings.extend(nodes_without_alt(
                        doc,
                        updated
                            .added_nodes
                            .iter()
                            .map(|(_, id)| *id)
                            .chain(updated_nodes.iter().copied()),
                    ));
                    // Only what the call touched: what it added, what it
                    // changed, and the label nodes it placed, once each.
                    let tagged = |mut item: Value, change: &str| {
                        item["change"] = json!(change);
                        item
                    };
                    // The same items create gives, each with its name.
                    let node_item =
                        |key: Option<&str>, id: BoxId| node_summary(doc, key, id, Some(heights));
                    let shape_item =
                        |key: Option<&str>, id: ShapeId| shape_summary(doc, key, id, Some(heights));
                    let edge_item =
                        |key: Option<&str>, id: ConnectionId| edge_summary(doc, key, id);
                    let mut seen = HashSet::new();
                    let mut nodes = Vec::new();
                    for (key, id) in &updated.added_nodes {
                        seen.insert(*id);
                        nodes.push(tagged(node_item(key.as_deref(), *id), "added"));
                    }
                    for id in &updated_nodes {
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
                        updated_shapes
                            .iter()
                            .filter(|id| doc.shape(**id).is_some())
                            .map(|id| tagged(shape_item(None, *id), "updated")),
                    );
                    let mut listed: HashSet<ConnectionId> =
                        updated.added_edges.iter().map(|(_, id)| *id).collect();
                    listed.extend(updated_edges.iter().copied());
                    let added = updated
                        .added_edges
                        .iter()
                        .map(|(key, id)| tagged(edge_item(key.as_deref(), *id), "added"));
                    let changed = updated_edges
                        .iter()
                        .filter(|id| doc.connection(**id).is_some())
                        .map(|id| tagged(edge_item(None, *id), "updated"));
                    // Lines the call didn't name but moved, by moving or
                    // changing what they run between.
                    let mut rerouted: Vec<ConnectionId> = routes_before
                        .iter()
                        .filter(|(id, before)| {
                            !listed.contains(id)
                                && check.routes.get(id).is_some_and(|after| after != *before)
                        })
                        .map(|(id, _)| *id)
                        .collect();
                    rerouted.sort();
                    let rerouted = rerouted
                        .into_iter()
                        .map(|id| tagged(edge_item(None, id), "rerouted"));
                    let edges: Vec<Value> = added.chain(changed).chain(rerouted).collect();
                    let mut out = serde_json::Map::new();
                    out.insert("note_id".into(), json!(note_id.to_string()));
                    out.insert(
                        "title".into(),
                        json!(meta.title().map(|t| t.as_str()).unwrap_or("Untitled")),
                    );
                    out.insert("layout".into(), json!("canvas"));
                    if let Some(change) = retitled(&title_before, &title_of(lib, note_id))
                        && rename.is_none()
                    {
                        out.insert("retitled".into(), change);
                    }
                    out.insert(
                        "tags".into(),
                        json!(shown_tags(lib, meta, &settings.allowlist_tag)),
                    );
                    out.insert("nodes".into(), Value::Array(nodes));
                    out.insert("shapes".into(), Value::Array(shapes));
                    out.insert("edges".into(), Value::Array(edges));
                    if let Some(removed) = removed_json(&updated.removed, &names) {
                        out.insert("removed".into(), removed);
                    }
                    out.extend(layout_lists(doc, heights, &check.crossings, warnings));
                    Ok::<Value, String>(Value::Object(out))
                })
            })?;
            Ok(text_content(result))
        }
        Layout::Pdf => Err("PDF notes cannot be edited via MCP.".into()),
    }
}

/// Moves allowlisted notes to the Trash, all or none: every id is checked
/// before any note moves. The user restores them from the Trash; nothing is
/// deleted permanently.
fn tool_trash_note(
    args: Value,
    library: Entity<AppLibrary>,
    settings: &McpSettings,
    cx: &mut AsyncApp,
) -> Result<Vec<Value>, String> {
    let raw: Vec<&str> = args
        .get("note_ids")
        .and_then(Value::as_array)
        .map(|ids| ids.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let tag = &settings.allowlist_tag;
    let (trashed, repeats) = cx.update(|cx| {
        let lib = library.read(cx);
        let now = Clock::now(cx);
        let mut ids: Vec<SpaceId> = Vec::new();
        let mut repeats = 0;
        for (ix, raw) in raw.iter().enumerate() {
            let Some(id) = SpaceId::parse_str(raw).filter(|id| lib.is_ai_note(*id, tag)) else {
                return Err(format!(
                    "note_ids[{ix}]: {}; nothing was moved to the Trash",
                    not_trashable(lib, raw, settings, now)
                ));
            };
            if ids.contains(&id) {
                repeats += 1;
            } else {
                ids.push(id);
            }
        }
        // Tags tell apart notes with the same title.
        let trashed: Vec<Value> = ids
            .iter()
            .filter_map(|id| lib.space(*id))
            .map(|space| in_trash_since(note_entry(lib, space, tag), now, now))
            .collect();
        library.update(cx, |lib, cx| {
            for id in &ids {
                lib.trash_space(*id, now);
            }
            cx.notify();
        });
        Ok::<_, String>((trashed, repeats))
    })?;
    let mut out = json!({
        "trashed": trashed,
        "count": trashed.len(),
        "restore": format!("Nothing was deleted permanently: for {TRASH_RETENTION_DAYS} days restore_note brings them back (list_ai_notes with in_trash lists them), and the user can restore them from Focus → Trash."),
    });
    if repeats > 0 {
        out["ignored_repeats"] = json!(repeats);
    }
    Ok(text_content(out))
}

/// Why `raw` can't go to the Trash. An id of something inside a note says
/// how to take out just that, never which whole note to trash.
fn not_trashable(
    lib: &AppLibrary,
    raw: &str,
    settings: &McpSettings,
    now: focus_model::Timestamp,
) -> String {
    if let Some(trashed) = in_trash(lib, raw, settings, now) {
        return format!("already in the Trash: {trashed}");
    }
    if let Some((kind, space)) = owner_of(lib, raw, &settings.allowlist_tag) {
        let title = space.title().map(|t| t.as_str()).unwrap_or("Untitled");
        let how = match kind {
            "block" => "update_note's remove_block",
            "node" => "update_note's canvas_ops remove_nodes",
            "shape" => "update_note's canvas_ops remove_shapes",
            _ => "update_note's canvas_ops remove_edges",
        };
        return format!(
            "{raw} is a {kind} in the note {title:?}, not a note; to take out just that {kind}, use {how}"
        );
    }
    note_not_found(lib, raw, settings, now)
}

/// Brings allowlisted notes back from the Trash, all or none.
fn tool_restore_note(
    args: Value,
    library: Entity<AppLibrary>,
    settings: &McpSettings,
    cx: &mut AsyncApp,
) -> Result<Vec<Value>, String> {
    let raw: Vec<&str> = args
        .get("note_ids")
        .and_then(Value::as_array)
        .map(|ids| ids.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let tag = &settings.allowlist_tag;
    let (restored, repeats) = cx.update(|cx| {
        let lib = library.read(cx);
        let mut ids: Vec<SpaceId> = Vec::new();
        let mut repeats = 0;
        for (ix, raw) in raw.iter().enumerate() {
            let id = SpaceId::parse_str(raw);
            let Some(id) = id.filter(|id| lib.trashed_ai_note(*id, tag).is_some()) else {
                let why = match id {
                    Some(id) if lib.is_ai_note(id, tag) => format!(
                        "{id} ({:?}) isn't in the Trash; it is an active note already",
                        title_of(lib, id)
                    ),
                    _ => format!(
                        "no #{tag} note in the Trash has the id {raw:?}; list_ai_notes with in_trash: true gives their ids"
                    ),
                };
                return Err(format!("note_ids[{ix}]: {why}; nothing was restored"));
            };
            if ids.contains(&id) {
                repeats += 1;
            } else {
                ids.push(id);
            }
        }
        // Tags and when it went to the Trash tell apart notes with the same
        // title.
        let restored: Vec<Value> = ids
            .iter()
            .filter_map(|id| lib.trashed_ai_note(*id, tag))
            .map(|(space, at)| {
                let mut entry = note_entry(lib, space, tag);
                entry["trashed_at_ms"] = json!(at.as_millis());
                entry
            })
            .collect();
        let now = Clock::now(cx);
        library.update(cx, |lib, cx| {
            for id in &ids {
                lib.restore_space(*id, now);
            }
            cx.notify();
        });
        Ok::<_, String>((restored, repeats))
    })?;
    let mut out = json!({
        "restored": restored,
        "count": restored.len(),
    });
    if repeats > 0 {
        out["ignored_repeats"] = json!(repeats);
    }
    Ok(text_content(out))
}

async fn tool_add_flashcards(
    args: Value,
    library: Entity<AppLibrary>,
    store: Writer,
    settings: &McpSettings,
    cx: &mut AsyncApp,
) -> Result<Vec<Value>, String> {
    let note_id = parse_space_id(&args, "note_id")?;
    let cards_val = args
        .get("cards")
        .and_then(Value::as_array)
        .ok_or_else(|| "cards array is required".to_owned())?;
    let mut parsed_cards = Vec::with_capacity(cards_val.len());
    let mut bad = Vec::new();
    for (ix, item) in cards_val.iter().enumerate() {
        match parse_card(item) {
            Ok(card) => parsed_cards.push(card),
            Err(why) => bad.push(format!("cards[{ix}]: {why}")),
        }
    }
    if !bad.is_empty() {
        return Err(format!(
            "{} of {} cards can't be added, so none were:\n{}",
            bad.len(),
            cards_val.len(),
            bad.join("\n")
        ));
    }
    ensure_ai_document_loaded(note_id, &library, &store, settings, cx).await?;

    let result = cx.update(|cx| {
        let now = Clock::now(cx);
        let wts = WindowTextSystem::new(cx.text_system().clone());
        library.update(cx, |lib, cx| {
            let added = lib
                .add_ai_flashcards(note_id, &settings.allowlist_tag, parsed_cards, now)
                .map_err(ai_err_message)?;
            cx.notify();
            // Each card as a read and a page edit give a block.
            let cards: Vec<Value> = lib
                .document(note_id)
                .map(|doc| {
                    added
                        .blocks
                        .iter()
                        .filter_map(|id| doc.block(*id))
                        .map(|block| block_summary(doc, block))
                        .collect()
                })
                .unwrap_or_default();
            let mut out = json!({
                "note_id": note_id.to_string(),
                "added_count": cards.len(),
                "cards": cards,
            });
            if let Some((node, [x, y])) = added.node {
                out["node_id"] = json!(node.to_string());
                out["x"] = json!(x.round() as i64);
                out["y"] = json!(y.round() as i64);
                // The new box is checked like any other canvas change.
                if let (Some(doc), Some(obj)) = (lib.document(note_id), out.as_object_mut()) {
                    let check = check_canvas(doc, &wts);
                    obj.extend(layout_lists(doc, &check.heights, &check.crossings, vec![]));
                }
            }
            Ok::<Value, String>(out)
        })
    })?;

    Ok(text_content(result))
}

fn tool_list_tasks(
    args: Value,
    library: Entity<AppLibrary>,
    settings: &McpSettings,
    cx: &mut AsyncApp,
) -> Result<Vec<Value>, String> {
    let view = args.get("view").and_then(Value::as_str).unwrap_or("all");
    let include_done = args
        .get("include_done")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let items = cx.update(|cx| {
        let today = Clock::today(cx);
        let lib = library.read(cx);
        let mut tasks: Vec<&focus_model::Task> = match view {
            "today" => lib.tasks_today(today),
            "upcoming" => lib.tasks_upcoming(today),
            _ => lib.tasks_open(),
        };
        if include_done && view == "all" {
            tasks.extend(lib.tasks_done());
        }
        tasks
            .into_iter()
            .map(|t| {
                // Only reveal linked notes when notes_access allows reading AND
                // the linked note carries the allowlist tag.
                let linked_ai_notes: Vec<String> = if settings.notes_access.can_read() {
                    lib.task_spaces(t.id())
                        .into_iter()
                        .filter(|sid| lib.is_ai_note(*sid, &settings.allowlist_tag))
                        .map(|sid| sid.to_string())
                        .collect()
                } else {
                    Vec::new()
                };
                json!({
                    "id": t.id().to_string(),
                    "title": t.title(),
                    "done": t.is_done(),
                    "due_day": t.due().map(format_day),
                    "estimate_minutes": t.estimate().map(|e| e.minutes()),
                    "linked_ai_notes": linked_ai_notes,
                })
            })
            .collect::<Vec<_>>()
    });

    Ok(text_content(json!({
        "view": view,
        "count": items.len(),
        "tasks": items,
    })))
}

fn tool_create_task(
    args: Value,
    library: Entity<AppLibrary>,
    cx: &mut AsyncApp,
) -> Result<Vec<Value>, String> {
    let title = args
        .get("title")
        .and_then(Value::as_str)
        .ok_or_else(|| "title is required".to_owned())?;
    let due = match args.get("due_day").and_then(Value::as_str) {
        Some(s) => Some(parse_day(s)?),
        None => None,
    };
    let estimate = match args.get("estimate_minutes").and_then(Value::as_u64) {
        Some(m) => {
            let mins = u32::try_from(m).map_err(|_| "estimate_minutes out of range".to_owned())?;
            Some(
                Estimate::from_minutes(mins)
                    .ok_or_else(|| "estimate_minutes out of supported range".to_owned())?,
            )
        }
        None => None,
    };

    let result = cx.update(|cx| {
        let now = Clock::now(cx);
        library.update(cx, |lib, cx| {
            let id = lib
                .add_task(title, due, now)
                .ok_or_else(|| "task title cannot be blank".to_owned())?;
            if let Some(est) = estimate {
                lib.set_estimate(id, Some(est), now);
            }
            cx.notify();
            let t = lib.task(id).unwrap();
            Ok::<Value, String>(json!({
                "id": id.to_string(),
                "title": t.title(),
                "done": t.is_done(),
                "due_day": t.due().map(format_day),
                "estimate_minutes": t.estimate().map(|e| e.minutes()),
            }))
        })
    })?;

    Ok(text_content(result))
}

async fn tool_update_task(
    args: Value,
    library: Entity<AppLibrary>,
    store: Writer,
    settings: &McpSettings,
    cx: &mut AsyncApp,
) -> Result<Vec<Value>, String> {
    let task_id_str = args
        .get("task_id")
        .and_then(Value::as_str)
        .ok_or_else(|| "task_id is required".to_owned())?;
    let task_id =
        TaskId::parse_str(task_id_str).ok_or_else(|| format!("invalid task_id {task_id_str:?}"))?;

    let new_title = args.get("title").and_then(Value::as_str).map(str::to_owned);
    let new_done = args.get("done").and_then(Value::as_bool);
    let new_due = if args.as_object().is_some_and(|o| o.contains_key("due_day")) {
        match args.get("due_day") {
            Some(Value::String(s)) => Some(Some(parse_day(s)?)),
            Some(Value::Null) => Some(None),
            _ => return Err("due_day must be YYYY-MM-DD or null".into()),
        }
    } else {
        None
    };

    // If modifying `title` or `done` on a task synced to a note's checklist
    // line, enforce BOTH `notes_access.can_write()` and the `#ai` allowlist so
    // `allow_tasks` can never mutate or load a private/untagged note.
    let edits_line = new_title.is_some() || new_done.is_some();
    let joined_space = cx.update(|cx| {
        let lib = library.read(cx);
        let task = lib
            .task(task_id)
            .filter(|t| t.is_live())
            .ok_or_else(|| "Task not found".to_owned())?;
        if edits_line
            && let Some(line) = task.joined_line()
        {
            if !settings.notes_access.can_write()
                || !lib.is_ai_note(line.space(), &settings.allowlist_tag)
            {
                return Err(
                    "Cannot edit title or completion of a task synced to a note without AI write access."
                        .to_owned(),
                );
            }
            return Ok::<Option<SpaceId>, String>(
                lib.needs_document(line.space()).then_some(line.space()),
            );
        }
        Ok(None)
    })?;
    if let Some(sid) = joined_space {
        let task = cx.update(|cx| loads::load(&store, &library, sid, cx));
        task.await?;
    }

    let result = cx.update(|cx| {
        let now = Clock::now(cx);
        library.update(cx, |lib, cx| {
            let Some(task) = lib.task(task_id).filter(|t| t.is_live()) else {
                return Err("Task not found".to_owned());
            };
            // Re-check allowlist after any async document load.
            if edits_line
                && let Some(line) = task.joined_line()
                && (!settings.notes_access.can_write()
                    || !lib.is_ai_note(line.space(), &settings.allowlist_tag))
            {
                return Err(
                    "Cannot edit title or completion of a task synced to a note without AI write access."
                        .to_owned(),
                );
            }
            if let Some(ref title) = new_title {
                lib.rename_task(task_id, title, now)
                    .map_err(|_| "Could not update task".to_owned())?;
            }
            if let Some(done) = new_done {
                lib.set_task_done(task_id, done, now)
                    .map_err(|_| "Could not update task".to_owned())?;
            }
            if let Some(due) = new_due {
                lib.set_due(task_id, due, now);
            }
            cx.notify();
            let t = lib.task(task_id).unwrap();
            Ok::<Value, String>(json!({
                "id": task_id.to_string(),
                "title": t.title(),
                "done": t.is_done(),
                "due_day": t.due().map(format_day),
            }))
        })
    })?;

    Ok(text_content(result))
}

fn tool_get_focus_timer(
    library: Entity<AppLibrary>,
    settings: &McpSettings,
    cx: &mut AsyncApp,
) -> Result<Vec<Value>, String> {
    let val = cx.update(|cx| {
        let now = Clock::now(cx);
        let lib = library.read(cx);
        timer_snapshot(lib, settings, now)
    });
    Ok(text_content(val))
}

fn tool_control_focus_timer(
    args: Value,
    library: Entity<AppLibrary>,
    settings: &McpSettings,
    cx: &mut AsyncApp,
) -> Result<Vec<Value>, String> {
    let action = args
        .get("action")
        .and_then(Value::as_str)
        .ok_or_else(|| "action is required".to_owned())?;
    let mode = match args.get("mode").and_then(Value::as_str) {
        Some("pomodoro") => Some(Mode::Pomodoro),
        Some("countdown") => Some(Mode::Countdown),
        Some("stopwatch") => Some(Mode::Stopwatch),
        Some(other) => {
            return Err(format!(
                "invalid mode {other:?} (use pomodoro, countdown, or stopwatch)"
            ));
        }
        None => None,
    };

    let val = cx.update(|cx| {
        let now = Clock::now(cx);
        library.update(cx, |lib, cx| {
            if let Some(m) = mode {
                let _ = lib.set_timer_mode(m, now);
            }
            match action {
                "start" => {
                    let _ = lib.start_timer(now);
                }
                "pause" => {
                    let _ = lib.pause_timer(now);
                }
                "resume" => {
                    let _ = lib.resume_timer(now);
                }
                "stop" => {
                    let _ = lib.stop_timer(now);
                }
                "reset" => {
                    let _ = lib.reset_timer(now);
                }
                "start_next" => {
                    let _ = lib.start_next(now);
                }
                other => return Err(format!("invalid timer action {other:?}")),
            }
            cx.notify();
            Ok::<Value, String>(timer_snapshot(lib, settings, now))
        })
    })?;

    Ok(text_content(val))
}

fn timer_snapshot(lib: &AppLibrary, settings: &McpSettings, now: focus_model::Timestamp) -> Value {
    let timer = lib.timer();
    let phase_key = |p: focus_model::Phase| match p {
        focus_model::Phase::Focus => "focus",
        focus_model::Phase::ShortBreak => "short_break",
        focus_model::Phase::LongBreak => "long_break",
    };
    let (state, phase, elapsed_ms, remaining_ms) = match timer.state() {
        focus_model::State::Idle => ("idle", "focus", 0i64, None),
        focus_model::State::Running {
            interval,
            length_ms,
            ..
        } => {
            let elapsed = timer.elapsed_ms(now).unwrap_or(0);
            let rem = length_ms.map(|len| (len - elapsed).max(0));
            ("running", phase_key(interval.phase()), elapsed, rem)
        }
        focus_model::State::Paused {
            interval,
            banked_ms,
            length_ms,
        } => {
            let rem = length_ms.map(|len| (len - banked_ms).max(0));
            ("paused", phase_key(interval.phase()), banked_ms, rem)
        }
        focus_model::State::Waiting { next } => ("waiting", phase_key(next), 0, Some(0)),
    };
    let mode = match timer.mode() {
        Mode::Pomodoro => "pomodoro",
        Mode::Countdown => "countdown",
        Mode::Stopwatch => "stopwatch",
    };
    let picked_tasks: Vec<String> = if settings.allow_tasks {
        timer
            .picks()
            .tasks()
            .iter()
            .map(|id| id.to_string())
            .collect()
    } else {
        Vec::new()
    };
    let picked_ai_notes: Vec<String> = if settings.notes_access.can_read() {
        timer
            .picks()
            .spaces()
            .iter()
            .filter(|sid| lib.is_ai_note(**sid, &settings.allowlist_tag))
            .map(|sid| sid.to_string())
            .collect()
    } else {
        Vec::new()
    };
    json!({
        "state": state,
        "mode": mode,
        "phase": phase,
        "elapsed_ms": elapsed_ms,
        "remaining_ms": remaining_ms,
        "picked_tasks": picked_tasks,
        "picked_ai_notes": picked_ai_notes,
    })
}

/// One `add_flashcards` card as a card block's text, or what is wrong with
/// it.
fn parse_card(item: &Value) -> Result<(String, focus_model::Marks), String> {
    let obj = item
        .as_object()
        .ok_or_else(|| "a card is an object: {question, answer} or {cloze}".to_owned())?;
    let field = |key: &str| obj.get(key).and_then(Value::as_str);
    match (field("cloze"), field("question"), field("answer")) {
        (Some(_), Some(_), _) | (Some(_), _, Some(_)) => {
            Err("give either cloze or question and answer, not both".into())
        }
        (Some(cloze), None, None) => {
            let (text, marks) = parse_inline_markdown(cloze);
            check_cloze(&text)?;
            Ok((text, marks))
        }
        (None, Some(question), answer) => {
            let answer = answer.unwrap_or("");
            if question.trim().is_empty() {
                return Err("the question is empty".into());
            }
            if question.contains("{{") || answer.contains("{{") {
                return Err(
                    "a Q&A card can't hold {{…}}; for a fill-in-the-blank card send {\"cloze\": \"The capital of France is {{c1::Paris}}\"} instead"
                        .into(),
                );
            }
            if answer.trim().is_empty() {
                return Err(
                    "the answer is empty; every Q&A card needs one (use cloze for a fill-in-the-blank card)"
                        .into(),
                );
            }
            Ok(build_qa_card(question, answer))
        }
        (None, None, Some(_)) => Err("an answer needs its question".into()),
        (None, None, None) => Err("a card needs {question, answer} or {cloze}".into()),
    }
}

/// Refuses cloze text without a valid span, or with a `{{` that isn't one
/// (empty, or not closed), which would show as literal braces.
fn check_cloze(text: &str) -> Result<(), String> {
    const EXAMPLE: &str = "e.g. \"The capital of France is {{c1::Paris}}\"";
    if text.trim().is_empty() {
        return Err(format!("the cloze text is empty; {EXAMPLE}"));
    }
    let spans = focus_model::parse_clozes(text);
    // A span that opens and never closes isn't "no span": say what's missing.
    let open_at = |from: usize| {
        text[from..]
            .find("{{")
            .map(|pos| from + pos)
            .filter(|pos| !text[*pos..].contains("}}"))
    };
    let unclosed = |pos: usize| {
        let bit: String = text[pos..].chars().take(30).collect();
        format!("{bit:?} has no closing }}}}; write each span as {{{{c1::answer}}}}")
    };
    if spans.is_empty() {
        if let Some(pos) = open_at(0) {
            return Err(unclosed(pos));
        }
        return Err(format!(
            "the cloze text has no {{{{c1::answer}}}} span; {EXAMPLE}"
        ));
    }
    if let Some(pos) = spans.last().and_then(|last| open_at(last.full.end)) {
        return Err(unclosed(pos));
    }
    // `{{c1:x}}` reads as a cloze of "c1:x", and `{{c1}}` as one of "c1";
    // both are almost always a typo.
    for span in &spans {
        let inner = text[span.full.start + 2..span.full.end - 2].trim();
        let number = inner.strip_prefix(['c', 'C']).and_then(|rest| {
            let after = rest.trim_start_matches(|c: char| c.is_ascii_digit());
            let digits = &rest[..rest.len() - after.len()];
            (!digits.is_empty()).then_some((digits, after))
        });
        let bit: String = text[span.full.clone()].chars().take(30).collect();
        match number {
            Some((_, "")) => {
                return Err(format!(
                    "{bit:?} has no answer; write {{{{c1::answer}}}}, with the hidden words after the two colons"
                ));
            }
            Some((digits, _)) if digits.bytes().all(|b| b == b'0') => {
                return Err(format!(
                    "{bit:?} is numbered 0; cloze numbers start at 1, as in {{{{c1::answer}}}}"
                ));
            }
            Some((_, after)) if after.starts_with(':') && !after.starts_with("::") => {
                return Err(format!(
                    "{bit:?} has one colon after the number; write {{{{c1::answer}}}} with two"
                ));
            }
            _ => {}
        }
    }
    let mut rest = String::new();
    let mut at = 0;
    for span in &spans {
        rest.push_str(&text[at..span.full.start]);
        rest.push(' ');
        at = span.full.end;
    }
    rest.push_str(&text[at..]);
    if let Some(pos) = rest.find("{{").or_else(|| rest.find("}}")) {
        let bit: String = rest[pos..].chars().take(30).collect();
        return Err(format!(
            "{bit:?} isn't a cloze span (empty, or not closed); write each one as {{{{c1::answer}}}} or {{{{c1::answer::hint}}}}"
        ));
    }
    Ok(())
}

/// Builds a flashcard block directly from `{question, answer}` without
/// re-parsing through block-level Markdown, so multiline questions, blank lines,
/// or bulleted/headed answers are never dropped or truncated.
fn build_qa_card(question: &str, answer: &str) -> (String, focus_model::Marks) {
    let (q_text, q_marks) = parse_inline_markdown(question);
    let mut full = q_text;
    let mut spans = q_marks.spans();
    let mut links = q_marks.links().to_vec();
    let norm_answer = answer.replace("\r\n", "\n").replace('\r', "\n");
    if !norm_answer.is_empty() {
        for line in norm_answer.split('\n') {
            full.push('\n');
            let base = full.len() as u32;
            let (a_text, a_marks) = parse_inline_markdown(line);
            full.push_str(&a_text);
            for span in a_marks.spans() {
                spans.push(focus_model::MarkSpan {
                    start: base + span.start,
                    end: base + span.end,
                    mark: span.mark,
                });
            }
            links.extend(a_marks.links().iter().map(|link| focus_model::LinkSpan {
                start: base + link.start,
                end: base + link.end,
                target: link.target.clone(),
            }));
        }
    }
    let marks = focus_model::Marks::from_spans(&full, &spans)
        .and_then(|marks| marks.with_links(&full, links))
        .unwrap_or_else(|_| focus_model::Marks::plain(full.len() as u32));
    (full, marks)
}

fn parse_space_id(args: &Value, field: &str) -> Result<SpaceId, String> {
    let raw = args
        .get(field)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("{field} is required"))?;
    // A malformed id says only that it isn't one, which reveals no note.
    SpaceId::parse_str(raw).ok_or_else(|| {
        format!(
            "Note not found: {field} {raw:?} is not a note UUID (32 hex digits as 8-4-4-4-12, like 01a20000-0000-7000-8000-000000000000); copy it from list_ai_notes or search_ai_notes"
        )
    })
}

/// A `title` the call gives, which can't be blank: leaving it out keeps the
/// current one.
/// Whether a `title` names a new note or renames one.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Titling {
    Create,
    Update,
}

fn parse_title(args: &Value, titling: Titling) -> Result<Option<&str>, String> {
    // `""` typed as the title is an empty title in quotes.
    let blank = |title: &str| {
        title
            .trim_matches(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '“' | '”'))
            .is_empty()
    };
    match args.get("title").and_then(Value::as_str) {
        Some(title) if blank(title) => Err(match titling {
            Titling::Create => {
                "title can't be empty; leave it out to name the note after its first line"
            }
            Titling::Update => "title can't be empty; leave it out to keep the current title",
        }
        .into()),
        other => Ok(other),
    }
}

/// A note's title as responses give it.
fn title_of(lib: &AppLibrary, id: SpaceId) -> String {
    lib.space(id)
        .and_then(|space| space.title())
        .map_or("Untitled", |title| title.as_str())
        .to_owned()
}

/// What an update that didn't set a title renamed the note from and to,
/// as a note named after its first line follows it.
fn retitled(before: &str, after: &str) -> Option<Value> {
    (before != after).then(|| json!({ "from": before, "to": after }))
}

/// "Note not found", with where to find note ids.
const NOTE_NOT_FOUND: &str = "Note not found: no note here has this note_id (a note's id, not a block's, node's, or edge's); list_ai_notes or search_ai_notes give note ids";

/// The `update_note` fields that change a note besides `title`.
const EDIT_FIELDS: [&str; 5] = [
    "append_markdown",
    "operations",
    "canvas_ops",
    "add_tags",
    "remove_tags",
];

/// Whether a field's value asks for a change: not empty, and for
/// `canvas_ops` with at least one list that isn't.
fn asks_for_change(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::String(text)) => !text.is_empty(),
        Some(Value::Array(items)) => !items.is_empty(),
        Some(Value::Object(fields)) => fields.values().any(|value| asks_for_change(Some(value))),
        Some(_) => true,
    }
}

/// The tags an `update_note` adds and takes off.
struct Retag {
    add: Vec<TagName>,
    remove: Vec<TagName>,
}

fn parse_retag(args: &Value, allowlist_tag: &str) -> Result<Retag, String> {
    let names = |key: &str| -> Result<Vec<TagName>, String> {
        let Some(list) = args.get(key).and_then(Value::as_array) else {
            return Ok(Vec::new());
        };
        list.iter()
            .filter_map(Value::as_str)
            .map(|raw| {
                parse_allowlist_tag(raw).ok_or_else(|| format!("{key}: {raw:?} isn't a tag name"))
            })
            .collect()
    };
    let retag = Retag {
        add: names("add_tags")?,
        remove: names("remove_tags")?,
    };
    let allow = parse_allowlist_tag(allowlist_tag).map(|t| t.key());
    if retag.remove.iter().any(|name| Some(name.key()) == allow) {
        return Err(format!(
            "#{allowlist_tag} can't be removed through Local AI; it is what keeps the note visible here"
        ));
    }
    if let Some(name) = retag
        .add
        .iter()
        .find(|name| retag.remove.iter().any(|other| other.key() == name.key()))
    {
        return Err(format!(
            "{:?} is in both add_tags and remove_tags",
            name.as_str()
        ));
    }
    Ok(retag)
}

impl Retag {
    /// Refuses taking off a tag the note doesn't carry.
    fn check(&self, lib: &AppLibrary, space: &focus_model::Space) -> Result<(), String> {
        for name in &self.remove {
            let carried = space
                .tags()
                .iter()
                .filter_map(|id| lib.tag(*id))
                .any(|tag| tag.key() == name.key());
            if !carried {
                return Err(format!(
                    "the note doesn't carry {:?}; its tags are {}",
                    name.as_str(),
                    space_tags(lib, space).join(", ")
                ));
            }
        }
        Ok(())
    }

    /// Puts the tags on and takes them off, which marks the note changed.
    fn apply(
        &self,
        lib: &mut AppLibrary,
        space: SpaceId,
        allowlist_tag: &str,
        now: focus_model::Timestamp,
    ) -> Result<(), String> {
        if !self.add.is_empty() || !self.remove.is_empty() {
            lib.touch_ai_note(space, allowlist_tag, now);
        }
        for name in &self.add {
            lib.tag_space(space, name, now)
                .map_err(|_| format!("couldn't tag the note {:?}", name.as_str()))?;
        }
        for name in &self.remove {
            let tag = lib
                .tags()
                .find(|tag| tag.key() == name.key())
                .map(|tag| tag.id());
            if let Some(tag) = tag {
                lib.untag_space(space, tag)
                    .map_err(|_| format!("couldn't take {:?} off the note", name.as_str()))?;
            }
        }
        Ok(())
    }
}

fn parse_extra_tags(args: &Value) -> Vec<TagName> {
    args.get("tags")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .filter_map(parse_allowlist_tag)
                .collect()
        })
        .unwrap_or_default()
}

/// Markdown as Pages blocks, any images stored off the main thread, with a
/// note for each thing Focus converted.
async fn page_blocks(
    markdown: &str,
    cx: &mut AsyncApp,
) -> Result<(Vec<focus_model::ParsedBlock>, Vec<ImportNote>), String> {
    let pieces: Vec<Piece> = note_images::pieces(markdown)?;
    if !note_images::has_images(&pieces) {
        return note_images::page_blocks(None, pieces);
    }
    let store = image_store(cx)?;
    cx.background_executor()
        .spawn(async move { note_images::page_blocks(Some(&store), pieces) })
        .await
}

/// The `converted` notes a response gives, each naming the Markdown it came
/// from when a call had several.
fn converted_json(source: Option<&str>, notes: &[ImportNote]) -> Vec<Value> {
    notes
        .iter()
        .map(|note| {
            let mut out = json!({
                "line": note.line,
                "construct": note.construct,
                "became": note.became,
            });
            if let Some(source) = source {
                out["in"] = json!(source);
            }
            out
        })
        .collect()
}

/// Stores the images that `key`'s nodes name by path or hash, off the main
/// thread, and gives back the JSON with each in stored form.
async fn resolve_node_images(
    mut value: Value,
    key: &'static str,
    cx: &mut AsyncApp,
) -> Result<Value, String> {
    let names_images = value
        .get(key)
        .and_then(Value::as_array)
        .is_some_and(|nodes| nodes.iter().any(|node| node.get("image").is_some()));
    if !names_images {
        return Ok(value);
    }
    let store = image_store(cx)?;
    cx.background_executor()
        .spawn(async move {
            let field = match key {
                "add_nodes" => "canvas_ops.add_nodes",
                _ => "canvas.nodes",
            };
            note_images::resolve_canvas_images(value.get_mut(key), &store, field)?;
            Ok(value)
        })
        .await
}

/// How many headings `create_note_page` lists.
const HEADINGS_MAX: usize = 50;

/// How many blocks a page edit's `added`, `updated`, or `removed` lists.
const EDIT_LIST_MAX: usize = 10;

/// One `update_note` page operation. `find_block` turns a block op's
/// `find` into the one block whose text has it.
fn parse_page_op(
    value: &Value,
    find_block: &mut dyn FnMut(&str) -> Result<BlockId, String>,
) -> Result<PageOp, String> {
    let obj = value
        .as_object()
        .ok_or_else(|| "each operation must be an object".to_owned())?;
    let op = obj
        .get("op")
        .and_then(Value::as_str)
        .ok_or_else(|| "operation missing 'op' field".to_owned())?;
    // A field another op takes would otherwise do nothing here.
    let takes: &[&str] = match op {
        "append_markdown" => &["markdown"],
        "insert_after" => &["block_id", "find", "markdown", "section"],
        "insert_before" => &["block_id", "find", "markdown"],
        "update_block" => &["block_id", "find", "markdown", "kind", "done", "lang"],
        "replace_text" => &["block_id", "find", "replace", "all"],
        "remove_block" => &["block_id", "find"],
        "set_alt" => &["block_id", "alt"],
        _ => &[],
    };
    if let Some(stray) = obj
        .keys()
        .find(|key| *key != "op" && !takes.contains(&key.as_str()))
    {
        let fields: Vec<String> = takes.iter().map(|key| format!("{key:?}")).collect();
        return Err(format!(
            "{op} doesn't take {stray:?}; it takes {}",
            fields.join(", ")
        ));
    }
    match op {
        "append_markdown" => {
            let markdown = obj
                .get("markdown")
                .and_then(Value::as_str)
                .ok_or_else(|| "append_markdown requires 'markdown'".to_owned())?
                .to_owned();
            Ok(PageOp::AppendMarkdown { markdown })
        }
        "set_alt" => {
            let block_id = parse_block_id(obj)?;
            let alt = match obj.get("alt") {
                Some(Value::String(alt)) => alt.clone(),
                Some(Value::Null) | None => String::new(),
                Some(_) => return Err("set_alt's alt must be a string or null".into()),
            };
            Ok(PageOp::SetAlt { block_id, alt })
        }
        "insert_after" => {
            let block_id = target_block(obj, op, find_block)?;
            let markdown = obj
                .get("markdown")
                .and_then(Value::as_str)
                .ok_or_else(|| "insert_after requires 'markdown'".to_owned())?
                .to_owned();
            Ok(PageOp::InsertAfter { block_id, markdown })
        }
        "insert_before" => {
            let block_id = target_block(obj, op, find_block)?;
            let markdown = obj
                .get("markdown")
                .and_then(Value::as_str)
                .ok_or_else(|| "insert_before requires 'markdown'".to_owned())?
                .to_owned();
            Ok(PageOp::InsertBefore { block_id, markdown })
        }
        "update_block" => {
            let block_id = target_block(obj, op, find_block)?;
            let lang = obj
                .get("lang")
                .and_then(Value::as_str)
                .map(parse_lang)
                .transpose()?;
            let kind = match obj.get("kind").and_then(Value::as_str) {
                Some(raw) => Some(parse_block_kind(
                    raw,
                    obj.get("done").and_then(Value::as_bool),
                    lang,
                )?),
                None => None,
            };
            let markdown = obj
                .get("markdown")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let done = obj.get("done").and_then(Value::as_bool);
            Ok(PageOp::UpdateBlock {
                block_id,
                kind,
                markdown,
                done,
                lang,
            })
        }
        "replace_text" => {
            let block_id = match obj.get("block_id") {
                Some(_) => Some(parse_block_id(obj)?),
                None => None,
            };
            let all = obj.get("all").and_then(Value::as_bool).unwrap_or(false);
            let find = obj
                .get("find")
                .and_then(Value::as_str)
                .ok_or_else(|| "replace_text requires 'find'".to_owned())?
                .to_owned();
            let replace = obj
                .get("replace")
                .and_then(Value::as_str)
                .ok_or_else(|| "replace_text requires 'replace'".to_owned())?
                .to_owned();
            Ok(PageOp::ReplaceText {
                block_id,
                find,
                replace,
                all,
            })
        }
        "remove_block" => {
            let block_id = target_block(obj, op, find_block)?;
            Ok(PageOp::RemoveBlock { block_id })
        }
        other => Err(format!("unknown page operation {other:?}")),
    }
}

/// The last block of the section `heading` starts: the block before the
/// next heading of its level or higher, or the page's last block.
fn section_end(doc: &Document, heading: BlockId) -> Result<BlockId, String> {
    let rank = |kind: BlockKind| match kind {
        BlockKind::Heading(HeadingLevel::One) => Some(1),
        BlockKind::Heading(HeadingLevel::Two) => Some(2),
        BlockKind::Heading(HeadingLevel::Three) => Some(3),
        _ => None,
    };
    let ix = doc
        .index_of(heading)
        .ok_or_else(|| format!("block {heading} isn't in this note"))?;
    let kind = doc.get(ix).map(|block| block.kind());
    let Some(level) = kind.and_then(rank) else {
        let what = kind.map_or("block", kind_key);
        return Err(format!(
            "section: true needs a heading, and this block is a {what}; leave section out to insert right after it"
        ));
    };
    let mut last = ix;
    while let Some(block) = doc.get(last + 1) {
        if rank(block.kind()).is_some_and(|other| other <= level) {
            break;
        }
        last += 1;
    }
    Ok(doc.get(last).map_or(heading, |block| block.id()))
}

/// The block a block op names, by `block_id` or by `find`.
fn target_block(
    obj: &serde_json::Map<String, Value>,
    op: &str,
    find_block: &mut dyn FnMut(&str) -> Result<BlockId, String>,
) -> Result<BlockId, String> {
    match (obj.contains_key("block_id"), obj.get("find")) {
        (true, Some(_)) => Err(format!("{op} takes block_id or find, not both")),
        (true, None) => parse_block_id(obj),
        (false, Some(find)) => {
            let find = find
                .as_str()
                .ok_or_else(|| "find must be a string".to_owned())?;
            find_block(find)
        }
        (false, None) => Err(format!(
            "{op} needs block_id, or find with text from the block"
        )),
    }
}

fn parse_block_id(obj: &serde_json::Map<String, Value>) -> Result<BlockId, String> {
    let raw = obj
        .get("block_id")
        .and_then(Value::as_str)
        .ok_or_else(|| "operation missing 'block_id'".to_owned())?;
    BlockId::parse_str(raw).ok_or_else(|| format!("invalid block_id {raw:?}"))
}

/// A code language key, or an error listing the keys.
fn parse_lang(raw: &str) -> Result<CodeLang, String> {
    let lang = parse_code_lang(raw);
    let plain = matches!(
        raw.trim().to_ascii_lowercase().as_str(),
        "" | "plain" | "text" | "txt" | "plaintext"
    );
    if lang != CodeLang::Plain || plain {
        return Ok(lang);
    }
    let keys: Vec<&str> = CodeLang::ALL.iter().map(|(_, key, _)| *key).collect();
    Err(format!(
        "unknown lang {raw:?}; use one of: {}",
        keys.join(", ")
    ))
}

fn parse_block_kind(
    raw: &str,
    done: Option<bool>,
    lang: Option<CodeLang>,
) -> Result<BlockKind, String> {
    match raw {
        "paragraph" => Ok(BlockKind::Paragraph),
        "heading1" | "h1" => Ok(BlockKind::Heading(HeadingLevel::One)),
        "heading2" | "h2" => Ok(BlockKind::Heading(HeadingLevel::Two)),
        "heading3" | "h3" => Ok(BlockKind::Heading(HeadingLevel::Three)),
        "bulleted" | "bullet" => Ok(BlockKind::Bulleted),
        "numbered" => Ok(BlockKind::Numbered),
        "check" | "checklist" => Ok(BlockKind::Check {
            done: done.unwrap_or(false),
        }),
        "code" => Ok(BlockKind::Code(lang.unwrap_or(CodeLang::Plain))),
        "card" | "flashcard" => Ok(BlockKind::Card),
        other => Err(format!("unknown block kind {other:?}")),
    }
}

fn format_day(day: Day) -> String {
    let (y, m, d) = day.civil();
    format!("{y:04}-{m:02}-{d:02}")
}

fn parse_day(raw: &str) -> Result<Day, String> {
    let parts: Vec<&str> = raw.trim().split('-').collect();
    if parts.len() != 3 {
        return Err(format!("invalid date {raw:?} (expected YYYY-MM-DD)"));
    }
    let y: i32 = parts[0]
        .parse()
        .map_err(|_| format!("invalid year in {raw:?}"))?;
    let m: u32 = parts[1]
        .parse()
        .map_err(|_| format!("invalid month in {raw:?}"))?;
    let d: u32 = parts[2]
        .parse()
        .map_err(|_| format!("invalid day in {raw:?}"))?;
    Day::from_civil(y, m, d).ok_or_else(|| format!("invalid calendar date {raw:?}"))
}

fn ai_err_message(err: focus_model::AiNoteError) -> String {
    match err {
        focus_model::AiNoteError::NotFound => NOTE_NOT_FOUND.into(),
        focus_model::AiNoteError::NeedsDocument(_) => "Document not loaded".into(),
        focus_model::AiNoteError::WrongLayout => {
            "Operation does not match this note's layout".into()
        }
        focus_model::AiNoteError::InvalidOp(msg) => msg,
        focus_model::AiNoteError::InOp { index, message } => {
            format!("operation {index}: {message}; nothing in this call was applied")
        }
    }
}

/// `ai_err_message`, naming a page op that failed by `names`, the names
/// the call's ops go by.
fn page_err_message(err: focus_model::AiNoteError, names: &[String]) -> String {
    match err {
        focus_model::AiNoteError::InOp { index, message } => format!(
            "{}: {message}; nothing in this call was applied",
            names.get(index).map_or("an operation", String::as_str)
        ),
        other => ai_err_message(other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tag_filters_read_tags_and_drop_repeats() {
        let names = |args: Value| -> Vec<String> {
            filter_tags(&args)
                .unwrap()
                .iter()
                .map(|t| t.as_str().to_owned())
                .collect()
        };
        assert_eq!(names(json!({})), Vec::<String>::new());
        assert_eq!(
            names(json!({ "tags": ["focus-app", "#diagram", "Focus-App"] })),
            ["focus-app", "diagram"]
        );
        assert!(filter_tags(&json!({ "tags": ["  "] })).is_err());
    }

    #[test]
    fn a_near_miss_is_a_few_edits_away() {
        let id = "01a2050b-1492-705a-8d16-ec2c5daa97bc";
        assert_eq!(edit_distance(id, "01a2050b-1492-705a-8d16-ec2c5daa97bd"), 1);
        assert!(edit_distance(id, "01a2050b-1659-718a-849a-62a7502a5c2f") > 4);
    }

    #[test]
    fn an_opacity_out_of_range_is_reported() {
        let warnings = clamp_warnings(
            None,
            &[],
            &json!({ "shapes": [{ "id": "band", "opacity": 5 }, { "opacity": 40 }] }),
        );
        assert_eq!(warnings, ["band: opacity 5 was held to 10 (10 to 100)"]);
    }
    use crate::mcp::NotesAccess;

    #[test]
    fn a_long_page_reads_in_windows_that_join_with_no_gaps() {
        let space = SpaceId::from_bytes(&[1; 16]).unwrap();
        let blocks: Vec<focus_model::Block> = (0..1000u32)
            .map(|n| {
                let text = format!("line {n}");
                focus_model::Block::from_stored(
                    BlockId::from_bytes(&[&[0x10; 12][..], &n.to_be_bytes()].concat()).unwrap(),
                    space,
                    None,
                    focus_model::OrderKey::from_bytes(vec![(n >> 8) as u8, n as u8, 1]).unwrap(),
                    BlockKind::Paragraph,
                    text.clone(),
                    focus_model::Marks::plain(text.len() as u32),
                    None,
                )
                .unwrap()
            })
            .collect();
        let doc = Document::pages(space, blocks, vec![]).unwrap();
        let all: Vec<BlockId> = doc.iter().map(|(b, _)| b.id()).collect();

        let mut seen = Vec::new();
        let mut from = None;
        let mut reads = 0;
        loop {
            let range = page_window(&doc, from, PAGE_BLOCKS).unwrap();
            assert!(range.len() <= PAGE_BLOCKS);
            let window = window_page(&doc, range.clone()).unwrap();
            let (md, _) = focus_model::markdown(&window, "T", vec![], |_| "png");
            assert!(md.contains(&format!("line {}\n", range.start)), "{reads}");
            seen.extend(window.iter().map(|(b, _)| b.id()));
            reads += 1;
            match all.get(range.end) {
                Some(next) => from = Some(*next),
                None => break,
            }
        }
        assert_eq!(reads, 3);
        assert_eq!(seen, all);
        assert_eq!(page_window(&doc, None, PAGE_BLOCKS).unwrap(), 0..400);
        let stray = BlockId::from_bytes(&[9; 16]).unwrap();
        assert!(
            page_window(&doc, Some(stray), 10)
                .unwrap_err()
                .contains("isn't in this note")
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
        // The note tools alone, the Trash, its search, and restoring from it
        // included.
        let notes = McpSettings {
            allow_tasks: false,
            allow_timer: false,
            ..all_on()
        };
        // 100 more since note tools take a folder path.
        let notes = json!({ "tools": tool_definitions(&notes) }).to_string();
        eprintln!("note tools {} chars", notes.len());
        assert!(
            notes.len() <= 13_800,
            "the note tools are {} characters",
            notes.len()
        );
    }

    fn all_on() -> McpSettings {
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

    /// What the check says about calling `tool` with `args`.
    fn check(tool: &str, args: Value) -> Result<(), String> {
        let schema = input_schema(&all_on(), tool).unwrap();
        validate::check_args(tool, &schema, &args)
    }

    #[test]
    fn the_guide_example_and_every_schema_hold_together() {
        let guide = focus_guide_markdown(&all_on());
        let start = guide.find("```json\n").unwrap() + "```json\n".len();
        let end = start + guide[start..].find("```").unwrap();
        let example: Value = serde_json::from_str(&guide[start..end]).unwrap();
        assert_eq!(
            validate::check_args("canvas", &canvas_schema(), &example),
            Ok(())
        );
        assert_eq!(
            check("create_note_space", json!({ "canvas": example })),
            Ok(())
        );
        // Every schema is a closed object, so a stray field is an error.
        for tool in tool_definitions(&all_on()) {
            let name = tool["name"].as_str().unwrap();
            let err = check(name, json!({ "zzz_stray": 1 })).unwrap_err();
            assert!(err.contains("unknown field \"zzz_stray\""), "{name}: {err}");
        }
    }

    #[test]
    fn the_testers_bad_calls_get_errors_that_say_the_fix() {
        let err = |tool, args| check(tool, args).unwrap_err();
        assert_eq!(
            err("list_ai_notes", json!({ "tags": "atlas" })),
            "tags must be an array of strings, got a string; use [\"atlas\"]"
        );
        assert_eq!(
            err("read_note", json!({ "note_id": 12345 })),
            "note_id must be a string, got a number"
        );
        assert!(
            err(
                "update_note",
                json!({ "note_id": "x", "canvas_ops": { "add_node": [] } })
            )
            .contains("unknown field \"add_node\" in canvas_ops; did you mean \"add_nodes\"?")
        );
        assert!(
            err(
                "update_note",
                json!({ "note_id": "x", "canvas_ops": { "add_nodes": [{ "colour": "red" }] } })
            )
            .contains("in canvas_ops.add_nodes[0]; did you mean \"color\"?")
        );
        assert!(
            err("update_note", json!({ "note_id": "x", "operations": [{ "op": "update_block", "kind": "header" }] }))
                .starts_with("operations[0].kind must be one of: \"paragraph\", \"heading1\"")
        );
        assert!(
            err("read_image", json!({ "note_id": "x", "image": "y", "crop": { "x": -5, "y": 0, "width": 9, "height": 9 } }))
                .starts_with("crop.x must be at least 0")
        );
        assert!(err("create_note_page", json!({})).contains("missing required field \"markdown\""));
        // A node copied from read_note keeps its JSON Canvas type.
        assert_eq!(
            check(
                "create_note_space",
                json!({ "canvas": { "nodes": [{ "type": "text", "text": "a" }] } })
            ),
            Ok(())
        );
    }

    #[test]
    fn titles_and_tags_refuse_what_would_do_nothing_or_hide_the_note() {
        assert!(
            parse_title(&json!({ "title": "  " }), Titling::Update)
                .unwrap_err()
                .contains("can't be empty")
        );
        assert_eq!(
            parse_title(&json!({ "title": "Plan" }), Titling::Update),
            Ok(Some("Plan"))
        );
        assert_eq!(parse_title(&json!({}), Titling::Update), Ok(None));
        assert_eq!(
            parse_title(&json!({ "title": "" }), Titling::Create),
            Err("title can't be empty; leave it out to name the note after its first line".into())
        );

        let retag = parse_retag(
            &json!({ "add_tags": ["Atlas"], "remove_tags": ["old"] }),
            "ai",
        )
        .unwrap();
        assert_eq!(retag.add.len(), 1);
        assert_eq!(retag.remove[0].as_str(), "old");
        assert!(
            parse_retag(&json!({ "remove_tags": ["AI"] }), "ai")
                .err()
                .unwrap()
                .contains("#ai can't be removed")
        );
        assert!(
            parse_retag(&json!({ "add_tags": ["x"], "remove_tags": ["X"] }), "ai")
                .err()
                .unwrap()
                .contains("in both")
        );
    }

    #[test]
    fn cards_need_an_answer_or_a_real_cloze_span() {
        let err = |card: Value| parse_card(&card).unwrap_err();
        assert!(
            err(json!({ "question": "Q?", "answer": "  " })).starts_with("the answer is empty")
        );
        assert!(err(json!({ "question": "Q?" })).starts_with("the answer is empty"));
        assert!(
            err(json!({ "question": "Capital is {{c1::Paris}}", "answer": "x" }))
                .contains("send {\"cloze\"")
        );
        assert!(err(json!({ "cloze": "No span here" })).contains("has no {{c1::answer}} span"));
        assert_eq!(
            err(json!({ "cloze": "A {{c1:missing colon}} typo" })),
            "\"{{c1:missing colon}}\" has one colon after the number; write {{c1::answer}} with two"
        );
        assert!(parse_card(&json!({ "cloze": "Time is {{c1::12:30}} and {{c2::a:b}}" })).is_ok());
        assert!(parse_card(&json!({ "cloze": "Old style {{cloze: text}}" })).is_ok());
        assert!(err(json!({ "cloze": "Gas is {{c0::CO2}}" })).contains("start at 1"));
        assert!(err(json!({ "cloze": "{{c00::x}}" })).contains("start at 1"));
        assert!(parse_card(&json!({ "cloze": "{{c10::x}}" })).is_ok());
        for bare in ["Malformed {{c1}}", "Two {{c2 }} here", "{{C12}}"] {
            assert!(
                err(json!({ "cloze": bare })).contains("has no answer"),
                "{bare}"
            );
        }
        // A shorthand span whose answer merely starts with c is fine.
        assert!(parse_card(&json!({ "cloze": "The {{cat}} sat" })).is_ok());
        assert!(err(json!({ "cloze": "Empty {{c1::}} span" })).contains("has no"));
        let mixed = err(json!({ "cloze": "{{c1::Paris}} and {{c2::}}" }));
        assert!(
            mixed.starts_with("\"{{c2::}}\" isn't a cloze span"),
            "{mixed}"
        );
        let open = err(json!({ "cloze": "{{c1::Paris}} and {{c2::Lyon" }));
        assert!(
            open.starts_with("\"{{c2::Lyon\" has no closing }}"),
            "{open}"
        );
        // A lone span that never closes says so, not "no span".
        let lone = err(json!({ "cloze": "The capital is {{c1::Paris" }));
        assert!(
            lone.starts_with("\"{{c1::Paris\" has no closing }}"),
            "{lone}"
        );
        assert!(err(json!({ "cloze": "{{c1::a}}", "answer": "b" })).contains("not both"));
        assert!(err(json!({ "answer": "b" })).contains("needs its question"));

        let (text, _) =
            parse_card(&json!({ "cloze": "The **capital** is {{c1::Paris::city}}" })).unwrap();
        assert_eq!(text, "The capital is {{c1::Paris::city}}");
        assert!(focus_model::has_clozes(&text));
        let (text, _) = parse_card(&json!({ "question": "Q?", "answer": "A\nmore" })).unwrap();
        assert_eq!(text, "Q?\nA\nmore");
        assert!(!focus_model::has_clozes(&text));
    }

    /// `parse_page_op` for a call with no note to find blocks in.
    fn parse_op(value: &Value) -> Result<PageOp, String> {
        parse_page_op(value, &mut |_| Err("no note here".into()))
    }

    #[test]
    fn block_ops_name_their_block_by_id_or_find() {
        let id = "01a205b4-2f9a-709a-955c-c70ca2c52a6d";
        let found = BlockId::parse_str(id).unwrap();
        let mut asked = Vec::new();
        let mut find = |text: &str| {
            asked.push(text.to_owned());
            Ok(found)
        };
        for op in [
            "insert_after",
            "insert_before",
            "update_block",
            "remove_block",
        ] {
            let mut args = json!({ "op": op, "find": "## Risks" });
            if op.starts_with("insert") {
                args["markdown"] = json!("x");
            }
            let parsed = parse_page_op(&args, &mut find).unwrap();
            let named = match parsed {
                PageOp::InsertAfter { block_id, .. }
                | PageOp::InsertBefore { block_id, .. }
                | PageOp::UpdateBlock { block_id, .. }
                | PageOp::RemoveBlock { block_id } => block_id,
                other => panic!("{other:?}"),
            };
            assert_eq!(named, found);
        }
        assert_eq!(asked.len(), 4);
        let err =
            parse_op(&json!({ "op": "remove_block", "block_id": id, "find": "x" })).unwrap_err();
        assert_eq!(err, "remove_block takes block_id or find, not both");
        let err = parse_op(&json!({ "op": "remove_block" })).unwrap_err();
        assert_eq!(
            err,
            "remove_block needs block_id, or find with text from the block"
        );
        let err = parse_op(&json!({ "op": "set_alt", "find": "x", "alt": "y" })).unwrap_err();
        assert!(err.starts_with("set_alt doesn't take \"find\""), "{err}");
    }

    #[test]
    fn page_ops_take_only_their_own_fields_and_known_langs() {
        let id = "01a205b4-2f9a-709a-955c-c70ca2c52a6d";
        let err = parse_op(&json!({ "op": "replace_text", "block_id": id, "find": "a", "replace": "b", "kind": "code" }))
            .unwrap_err();
        assert_eq!(
            err,
            "replace_text doesn't take \"kind\"; it takes \"block_id\", \"find\", \"replace\", \"all\""
        );
        let op =
            parse_op(&json!({ "op": "replace_text", "find": "a", "replace": "b", "all": true }))
                .unwrap();
        assert!(matches!(
            op,
            PageOp::ReplaceText {
                block_id: None,
                all: true,
                ..
            }
        ));
        let err = parse_op(&json!({ "op": "update_block", "block_id": id, "lang": "rustt" }))
            .unwrap_err();
        assert!(
            err.starts_with("unknown lang \"rustt\"; use one of: plain, rust"),
            "{err}"
        );
        let op = parse_op(&json!({ "op": "update_block", "block_id": id, "lang": "py" })).unwrap();
        assert!(matches!(
            op,
            PageOp::UpdateBlock {
                lang: Some(CodeLang::Python),
                ..
            }
        ));
        assert!(parse_lang("text").is_ok());
    }

    #[test]
    fn schemas_include_annotations_and_nested_canvas_and_page_fields() {
        let settings = McpSettings {
            enabled: true,
            notes_access: NotesAccess::ReadWrite,
            allow_tasks: true,
            allow_timer: true,
            allow_trash: false,
            allowlist_tag: "ai".into(),
            ..McpSettings::default()
        };
        let tools = tool_definitions(&settings);
        assert_eq!(tools.len(), 15);
        assert!(tools.iter().all(|t| t["name"] != "trash_note"));

        // Every tool carries MCP annotations; a hint left out takes the
        // MCP default.
        let hint = |tool: &Value, key: &str, default: bool| {
            tool["annotations"][key].as_bool().unwrap_or(default)
        };
        for tool in &tools {
            assert!(
                tool["annotations"].is_object(),
                "missing annotations on {tool}"
            );
            let read_only = hint(tool, "readOnlyHint", false);
            let destructive = !read_only && hint(tool, "destructiveHint", true);
            assert_eq!(
                destructive,
                tool["name"] == "update_note",
                "{}",
                tool["name"]
            );
            assert!(!hint(tool, "openWorldHint", true), "{}", tool["name"]);
        }

        let read_note = tools.iter().find(|t| t["name"] == "read_note").unwrap();
        assert!(hint(read_note, "readOnlyHint", false));
        assert!(read_note["inputSchema"]["properties"]["include_blocks"].is_object());

        let create_space = tools
            .iter()
            .find(|t| t["name"] == "create_note_space")
            .unwrap();
        assert!(!hint(create_space, "readOnlyHint", false));
        let shape_props = &create_space["inputSchema"]["properties"]["canvas"]["properties"]["shapes"]
            ["items"]["properties"];
        assert_eq!(
            shape_props["kind"]["enum"],
            json!(["rectangle", "diamond", "ellipse"])
        );
        assert_eq!(
            shape_props["fill"]["enum"],
            json!(["none", "hatch", "cross", "solid"])
        );
        let edge_props = &create_space["inputSchema"]["properties"]["canvas"]["properties"]["edges"]
            ["items"]["properties"];
        assert_eq!(
            edge_props["lineStyle"]["enum"],
            json!(["curve", "straight", "elbow"])
        );
        assert!(edge_props["fromShape"].is_object());

        let update_note = tools.iter().find(|t| t["name"] == "update_note").unwrap();
        let op_props =
            &update_note["inputSchema"]["properties"]["operations"]["items"]["properties"];
        assert!(op_props["block_id"].is_object());
        assert!(op_props["find"].is_object());
        // The list names canvas_ops' item fields once; calls are checked
        // against all of them.
        assert_eq!(
            update_note["inputSchema"]["properties"]["canvas_ops"]["properties"]["update_nodes"]["items"],
            json!({ "type": "object", "required": ["id"] })
        );
        let full = input_schema(&settings, "update_note").unwrap();
        let canvas_ops_props = &full["properties"]["canvas_ops"]["properties"];
        assert!(canvas_ops_props["update_nodes"]["items"]["properties"]["x"].is_object());
        assert!(canvas_ops_props["update_shapes"]["items"]["properties"]["fill"].is_object());
    }

    #[test]
    fn trash_note_is_listed_only_with_its_switch_and_edit_access() {
        let names = |settings: &McpSettings| -> Vec<String> {
            tool_definitions(settings)
                .iter()
                .map(|t| t["name"].as_str().unwrap().to_owned())
                .collect()
        };
        let on = all_on();
        assert!(names(&on).contains(&"trash_note".to_owned()));
        assert!(names(&on).contains(&"restore_note".to_owned()));
        let tool = tool_definitions(&on)
            .into_iter()
            .find(|t| t["name"] == "trash_note")
            .unwrap();
        assert_eq!(tool["annotations"]["destructiveHint"], json!(true));
        let off = McpSettings {
            allow_trash: false,
            ..all_on()
        };
        assert!(!names(&off).contains(&"trash_note".to_owned()));
        assert!(!names(&off).contains(&"restore_note".to_owned()));
        assert!(require_trash(&off).is_err());
        // The Trash list is offered only with the switch, and checked always,
        // so a call with it off is told why instead of "unknown field".
        let list_fields = |settings: &McpSettings| {
            tool_definitions(settings)
                .into_iter()
                .find(|t| t["name"] == "list_ai_notes")
                .unwrap()["inputSchema"]["properties"]
                .clone()
        };
        assert!(list_fields(&on).get("in_trash").is_some());
        assert!(list_fields(&off).get("in_trash").is_none());
        assert_eq!(
            validate::check_args(
                "list_ai_notes",
                &input_schema(&off, "list_ai_notes").unwrap(),
                &json!({ "in_trash": true })
            ),
            Ok(())
        );
        let read_only = McpSettings {
            notes_access: NotesAccess::ReadOnly,
            ..all_on()
        };
        assert!(!names(&read_only).contains(&"trash_note".to_owned()));
        assert!(require_trash(&read_only).is_err());
        assert!(require_trash(&on).is_ok());

        // 1 to 50 ids, as strings.
        assert!(check("trash_note", json!({ "note_ids": [] })).is_err());
        let many: Vec<String> = (0..51).map(|n| format!("id-{n}")).collect();
        assert!(check("trash_note", json!({ "note_ids": many })).is_err());
        assert!(check("trash_note", json!({ "note_ids": "one" })).is_err());
        assert_eq!(check("trash_note", json!({ "note_ids": ["one"] })), Ok(()));
        assert!(check("restore_note", json!({ "note_ids": [] })).is_err());
        assert_eq!(
            check("restore_note", json!({ "note_ids": ["one"] })),
            Ok(())
        );

        // The guide mentions it only when it is there.
        assert!(focus_guide_markdown(&on).contains("`trash_note`"));
        assert!(focus_guide_markdown(&on).contains("`restore_note`"));
        assert!(!focus_guide_markdown(&off).contains("trash_note"));
    }

    #[test]
    fn the_guide_mentions_tasks_and_the_timer_only_when_they_are_on() {
        let none = McpSettings {
            allow_tasks: false,
            allow_timer: false,
            ..all_on()
        };
        let guide = focus_guide_markdown(&none);
        // "the task" an agent is doing may come up; the Tasks tools don't.
        assert!(
            !guide.contains("_task") && !guide.contains("tasks (") && !guide.contains("timer"),
            "{guide}"
        );
        let guide = focus_guide_markdown(&all_on());
        assert!(guide.contains("`list_tasks`") && guide.contains("`get_focus_timer`"));
        let timer_only = McpSettings {
            allow_tasks: false,
            ..all_on()
        };
        let guide = focus_guide_markdown(&timer_only);
        assert!(guide.contains("timer") && !guide.contains("list_tasks"));
    }

    #[test]
    fn dropped_aliases_are_errors_that_name_the_field_to_use() {
        let err = check("list_ai_notes", json!({ "tag": "atlas" })).unwrap_err();
        assert!(err.contains("did you mean \"tags\"?"), "{err}");
        let err = check(
            "create_note_space",
            json!({ "canvas": { "nodes": [{ "id": "a", "markdown": "Hi" }] } }),
        )
        .unwrap_err();
        assert!(err.contains("unknown field \"markdown\""), "{err}");
        let err = check(
            "update_note",
            json!({ "note_id": "x", "canvas_ops": { "update_nodes": [{ "id": "a", "markdown": "Hi" }] } }),
        )
        .unwrap_err();
        assert!(err.contains("unknown field \"markdown\""), "{err}");
        // What stays: canvas_json and the top-level append_markdown.
        assert_eq!(
            check("create_note_space", json!({ "canvas_json": "{}" })),
            Ok(())
        );
        assert_eq!(
            check(
                "update_note",
                json!({ "note_id": "x", "append_markdown": "More" })
            ),
            Ok(())
        );
    }

    #[test]
    fn a_section_ends_before_the_next_heading_of_its_level_or_higher() {
        let space = SpaceId::from_bytes(&[2; 16]).unwrap();
        let h = |level| BlockKind::Heading(level);
        let lines = [
            (h(HeadingLevel::One), "Plan"),
            (h(HeadingLevel::Two), "Milestones"),
            (BlockKind::Bulleted, "One"),
            (h(HeadingLevel::Three), "Details"),
            (BlockKind::Paragraph, "More"),
            (h(HeadingLevel::Two), "Risks"),
            (BlockKind::Paragraph, "Last"),
        ];
        let blocks: Vec<focus_model::Block> = lines
            .iter()
            .enumerate()
            .map(|(n, (kind, text))| {
                focus_model::Block::from_stored(
                    BlockId::from_bytes(&[&[0x20; 15][..], &[n as u8]].concat()).unwrap(),
                    space,
                    None,
                    focus_model::OrderKey::from_bytes(vec![n as u8 + 1]).unwrap(),
                    *kind,
                    (*text).to_owned(),
                    focus_model::Marks::plain(text.len() as u32),
                    None,
                )
                .unwrap()
            })
            .collect();
        let doc = Document::pages(space, blocks, vec![]).unwrap();
        let id = |ix: usize| doc.get(ix).unwrap().id();
        // Milestones runs through its ### subsection, up to Risks.
        assert_eq!(section_end(&doc, id(1)), Ok(id(4)));
        assert_eq!(section_end(&doc, id(3)), Ok(id(4)));
        // The last section and the H1 run to the end of the page.
        assert_eq!(section_end(&doc, id(5)), Ok(id(6)));
        assert_eq!(section_end(&doc, id(0)), Ok(id(6)));
        let err = section_end(&doc, id(2)).unwrap_err();
        assert!(
            err.contains("needs a heading") && err.contains("bulleted"),
            "{err}"
        );
        // section is for insert_after alone.
        assert!(
            parse_op(&json!({ "op": "insert_before", "block_id": id(1).to_string(), "markdown": "x", "section": true }))
                .unwrap_err()
                .contains("doesn't take \"section\"")
        );
        assert!(
            parse_op(&json!({ "op": "insert_after", "block_id": id(1).to_string(), "markdown": "x", "section": true }))
                .is_ok()
        );
    }

    #[test]
    fn prompts_and_resources_respect_settings_permissions() {
        let disabled = McpSettings::default();
        assert!(prompt_definitions(&disabled).is_empty());
        assert!(resource_definitions(&disabled).is_empty());

        let read_only = McpSettings {
            enabled: true,
            notes_access: NotesAccess::ReadOnly,
            allow_tasks: false,
            allow_timer: false,
            allow_trash: false,
            allowlist_tag: "shared".into(),
            ..McpSettings::default()
        };
        let ro_prompts = prompt_definitions(&read_only);
        assert_eq!(ro_prompts.len(), 1);
        assert_eq!(ro_prompts[0]["name"], json!("review-ai-notes"));
        assert!(get_prompt(&json!({"name": "diagram"}), &read_only).is_err());

        let ro_resources = resource_definitions(&read_only);
        assert_eq!(ro_resources.len(), 2);
        assert_eq!(ro_resources[0]["uri"], json!("focus://guide"));
        assert_eq!(ro_resources[1]["uri"], json!("focus://notes"));

        let rw = McpSettings {
            enabled: true,
            notes_access: NotesAccess::ReadWrite,
            allow_tasks: false,
            allow_timer: false,
            allow_trash: false,
            allowlist_tag: "ai".into(),
            ..McpSettings::default()
        };
        assert_eq!(prompt_definitions(&rw).len(), 4);
        let diagram_prompt = get_prompt(
            &json!({"name": "diagram", "arguments": {"topic": "Auth flow", "project": "focus"}}),
            &rw,
        )
        .unwrap();
        let msg = diagram_prompt["messages"][0]["content"]["text"]
            .as_str()
            .unwrap();
        assert!(msg.contains("Auth flow"));
        assert!(msg.contains("focus"));
        assert!(msg.contains("render_canvas_image"));
    }
}
