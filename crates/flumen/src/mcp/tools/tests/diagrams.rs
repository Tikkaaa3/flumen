//! Diagrams an agent makes without help: shapes that grow to fit their
//! text, keys that keep naming items, a box put between two joined boxes in
//! one change, short replies, a read as text, and the project's Diagrams
//! place.

use serde_json::{Value, json};

use super::Bench;

/// The most a diagram write says unless `detail: "full"` is asked.
const WRITE_BUDGET: usize = 1_200;

/// A call that should work, its JSON reply, and how long its text is.
fn sized(bench: &mut Bench, tool: &str, args: Value) -> (Value, usize) {
    let reply = bench.ok(tool, args);
    let size = reply.to_string().len();
    (reply, size)
}

/// A read's list, sorted, for checks that don't depend on the layout.
fn sorted(list: &Value) -> Vec<String> {
    let mut items: Vec<String> = list
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item.as_str().unwrap().to_owned())
        .collect();
    items.sort();
    items
}

/// No overlaps, nothing hidden or tight, and only minor crossings.
fn fits(reply: &Value) {
    for list in ["overlaps", "hidden", "tight"] {
        assert!(reply.get(list).is_none(), "{list} in {reply}");
    }
    for crossing in reply["crossings"].as_array().into_iter().flatten() {
        let said = crossing.as_str().unwrap();
        assert!(said.ends_with("(minor)"), "a major crossing: {said}");
    }
    assert!(reply.get("fix").is_none(), "{reply}");
}

/// The real case: a flowchart of twelve items made from a conversation,
/// three of them diamonds with two- to four-word labels.
fn flowchart() -> Value {
    let step = |id: &str, text: &str| json!({ "id": id, "text": text });
    let ask = |id: &str, label: &str| json!({ "id": id, "kind": "diamond", "label": label });
    let line = |from: &str, to: &str| json!({ "fromNode": from, "toNode": to });
    let says = |from: &str, to: &str, label: &str| json!({ "fromNode": from, "toNode": to, "label": label });
    json!({
        "nodes": [
            step("start", "Start"),
            step("walk", "Walk folder"),
            step("read", "Read file"),
            step("skip", "Skip file"),
            step("parse", "Parse text"),
            step("front", "Read front matter"),
            step("index", "Index words"),
            step("write", "Write index"),
            step("done", "Done"),
        ],
        "shapes": [
            ask("binary", "Looks binary?"),
            ask("has_front", "Has front matter?"),
            ask("more", "Any more files left?"),
        ],
        "edges": [
            line("start", "walk"),
            line("walk", "read"),
            line("read", "binary"),
            says("binary", "skip", "yes"),
            says("binary", "parse", "no"),
            line("parse", "has_front"),
            says("has_front", "front", "yes"),
            says("has_front", "index", "no"),
            line("front", "index"),
            line("index", "more"),
            line("skip", "more"),
            says("more", "walk", "yes"),
            says("more", "write", "no"),
            line("write", "done"),
        ]
    })
}

#[test]
#[cfg_attr(
    target_os = "macos",
    ignore = "a label left behind by its moved shape is measured in bold, which wraps in a Mac's font"
)]
fn a_twelve_box_flowchart_fits_by_itself_and_answers_short() {
    let mut bench = Bench::new();
    let (made, size) = sized(
        &mut bench,
        "create_canvas",
        json!({ "title": "Indexer", "folder": "Projects/Flumen", "canvas": flowchart() }),
    );
    eprintln!("create_canvas, 12 items: {size} characters: {made}");
    assert!(size <= WRITE_BUDGET, "{size} characters: {made}");
    assert_eq!(made["path"], "Projects/Flumen/Indexer");
    fits(&made);
    // Every item had a key, so no key is sent back, and no place or size.
    assert!(
        made.get("keys").is_none() && made.get("nodes").is_none(),
        "{made}"
    );

    // Each diamond grew to hold its label on one row, inside its outline.
    let read = bench.ok(
        "read",
        json!({ "note": "Projects/Flumen/Indexer", "detail": "full" }),
    );
    assert!(read.get("tight").is_none(), "{read}");
    for shape in read["canvas"]["shapes"].as_array().unwrap() {
        assert!(shape["width"].as_f64().unwrap() > 160., "{shape}");
    }
    assert_eq!(read["overlaps"], json!([]));

    // The same call with detail full gives the places and sizes, as before.
    let (full, full_size) = sized(
        &mut bench,
        "create_canvas",
        json!({ "title": "Indexer full", "folder": "Projects/Flumen", "canvas": flowchart(), "detail": "full" }),
    );
    eprintln!("create_canvas, 12 items, detail full: {full_size} characters");
    assert_eq!(full["nodes"].as_array().unwrap().len(), 9);

    // Sort the files between walking the folder and reading each: one
    // change, and the part around it is laid out again.
    let (edited, size) = sized(
        &mut bench,
        "edit_canvas",
        json!({
            "note": "Projects/Flumen/Indexer",
            "insert": [{ "id": "sort", "text": "Sort files by name", "between": ["walk", "read"] }]
        }),
    );
    eprintln!("edit_canvas insert on the 12 items: {size} characters: {edited}");
    assert!(size <= WRITE_BUDGET, "{size} characters: {edited}");
    fits(&edited);
    let read = bench.ok("read", json!({ "note": "Projects/Flumen/Indexer" }));
    let lines: Vec<&str> = read["lines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|line| line.as_str().unwrap())
        .collect();
    assert!(lines.contains(&"walk -> sort"), "{lines:?}");
    assert!(lines.contains(&"sort -> read"), "{lines:?}");
    assert!(!lines.contains(&"walk -> read"), "{lines:?}");
    assert!(lines.contains(&"binary -> skip: yes"), "{lines:?}");
}

#[test]
fn insert_keeps_the_old_lines_label_on_the_first_part_and_says_what_it_needs() {
    let mut bench = Bench::new();
    bench.ok(
        "create_canvas",
        json!({
            "title": "Steps",
            "folder": "Projects/Flumen",
            "canvas": {
                "nodes": [{ "id": "a", "text": "Plan" }, { "id": "b", "text": "Ship" }],
                "edges": [{ "fromNode": "a", "toNode": "b", "label": "then", "color": "blue" }]
            }
        }),
    );
    let note = "Projects/Flumen/Steps";
    // Named the other way round, and as a diamond.
    let edited = bench.ok(
        "edit_canvas",
        json!({ "note": note, "insert": [{ "id": "ok", "text": "Tested?", "kind": "diamond", "between": ["b", "a"] }] }),
    );
    fits(&edited);
    let read = bench.ok("read", json!({ "note": note }));
    assert_eq!(read["lines"], json!(["a -> ok: then", "ok -> b"]), "{read}");
    assert!(
        read["boxes"]
            .as_array()
            .unwrap()
            .contains(&json!("ok: Tested? (diamond)")),
        "{read}"
    );
    // The new line has the old one's colour.
    let full = bench.ok("read", json!({ "note": note, "detail": "full" }));
    let onward = full["canvas"]["edges"]
        .as_array()
        .unwrap()
        .iter()
        .find(|edge| edge.get("label").is_none())
        .unwrap()
        .clone();
    assert_eq!(onward["color"], "blue", "{onward}");

    // Two in one call, the second on the line the first made, and one
    // without a key gets one from its text.
    let edited = bench.ok(
        "edit_canvas",
        json!({ "note": note, "insert": [
            { "id": "build", "text": "Build it", "between": ["a", "ok"] },
            { "text": "Lint the code", "between": ["build", "ok"] }
        ] }),
    );
    assert_eq!(
        edited["keys"],
        json!({ "lint_the_code": "Lint the code" }),
        "{edited}"
    );
    let read = bench.ok("read", json!({ "note": note }));
    assert_eq!(
        read["lines"],
        json!([
            "a -> build: then",
            "ok -> b",
            "build -> lint_the_code",
            "lint_the_code -> ok"
        ]),
        "{read}"
    );

    // What isn't joined, or isn't there, says the call to make instead.
    let err = bench.err(
        "edit_canvas",
        json!({ "note": note, "insert": [{ "text": "X", "between": ["a", "b"] }] }),
    );
    assert!(
        err.starts_with(
            "insert[0].between: no line joins \"a\" and \"b\"; add the box with add_nodes"
        ),
        "{err}"
    );
    let err = bench.err(
        "edit_canvas",
        json!({ "note": note, "insert": [{ "text": "X", "between": ["a", "nope"] }] }),
    );
    assert!(
        err.starts_with("insert[0].between: no box or shape \"nope\""),
        "{err}"
    );
    let err = bench.err(
        "edit_canvas",
        json!({ "note": note, "layout": "manual", "insert": [{ "text": "X", "between": ["a", "build"] }] }),
    );
    assert!(
        err.starts_with("insert: it lays out the part around"),
        "{err}"
    );
}

#[test]
fn keys_keep_naming_items_in_later_calls_and_after_a_restart() {
    let mut bench = Bench::new();
    let made = bench.ok(
        "create_canvas",
        json!({
            "title": "Keys",
            "folder": "Projects/Flumen",
            "canvas": {
                "nodes": [{ "id": "walk", "text": "Walk folder" }, { "id": "read", "text": "Read file" }],
                "shapes": [{ "id": "gate", "kind": "diamond", "label": "Binary?" }],
                "edges": [
                    { "id": "first", "fromNode": "walk", "toNode": "read" },
                    { "fromNode": "read", "toShape": "gate" }
                ]
            }
        }),
    );
    fits(&made);
    let note = "Projects/Flumen/Keys";
    // A key from the first call, a shape's key in update_nodes (its text
    // becomes the label), and a line by its key.
    bench.ok(
        "edit_canvas",
        json!({
            "note": note,
            "update_nodes": [{ "id": "walk", "text": "Walk the folder" }, { "id": "gate", "text": "Looks binary?" }],
            "update_edges": [{ "id": "first", "label": "each file" }]
        }),
    );
    bench.host.reopen();
    let read = bench.ok("read", json!({ "note": note }));
    // Laid out down, so they read top to bottom.
    assert_eq!(
        read["boxes"],
        json!([
            "walk: Walk the folder",
            "read: Read file",
            "gate: Looks binary? (diamond)"
        ]),
        "{read}"
    );
    assert_eq!(
        read["lines"],
        json!(["walk -> read: each file", "read -> gate"])
    );
    // After the restart: a new box beside one by its key, a line by its
    // ends, and a real id still work.
    let full = bench.ok("read", json!({ "note": note, "detail": "full" }));
    let read_id = full["canvas"]["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|node| node["text"] == "Read file")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    bench.ok(
        "edit_canvas",
        json!({
            "note": note,
            "add_nodes": [{ "id": "log", "text": "Log it", "rightOf": "gate" }],
            "add_edges": [{ "fromNode": "gate", "toNode": "log" }],
            "update_nodes": [{ "id": read_id, "color": "red" }],
            "remove": ["read -> gate"]
        }),
    );
    let read = bench.ok("read", json!({ "note": note }));
    assert_eq!(
        read["lines"],
        json!(["walk -> read: each file", "gate -> log"])
    );
    assert!(
        read["boxes"]
            .as_array()
            .unwrap()
            .contains(&json!("read: Read file (red)")),
        "{read}"
    );
    // A new item can't take a key that names one already.
    let err = bench.err(
        "edit_canvas",
        json!({ "note": note, "add_nodes": [{ "id": "walk", "text": "Another" }] }),
    );
    assert!(
        err.starts_with("add_nodes[0].id: \"walk\" already names a box in this note (Walk the folder); give the new one another key, or change that one with update_nodes"),
        "{err}"
    );
    // A removed item's key is free again.
    bench.ok(
        "edit_canvas",
        json!({ "note": note, "remove": ["log"], "add_nodes": [{ "id": "log", "text": "Log again" }] }),
    );
    let read = bench.ok("read", json!({ "note": note }));
    assert!(
        read["boxes"]
            .as_array()
            .unwrap()
            .contains(&json!("log: Log again")),
        "{read}"
    );
}

#[test]
fn boxes_made_without_keys_get_them_from_their_text() {
    let mut bench = Bench::new();
    let made = bench.ok(
        "create_canvas",
        json!({
            "title": "Unkeyed",
            "folder": "Projects/Flumen",
            "canvas": {
                "nodes": [{ "text": "Walk folder" }, { "text": "Walk folder" }, { "id": "x", "text": "Kept" }],
                "shapes": [{ "kind": "ellipse" }]
            }
        }),
    );
    assert_eq!(
        made["keys"],
        json!({ "walk_folder": "Walk folder", "walk_folder_2": "Walk folder", "ellipse": "an ellipse with no label" }),
        "{made}"
    );
    let read = bench.ok("read", json!({ "note": "Projects/Flumen/Unkeyed" }));
    assert_eq!(
        sorted(&read["boxes"]),
        [
            "ellipse (ellipse)",
            "walk_folder: Walk folder",
            "walk_folder_2: Walk folder",
            "x: Kept"
        ],
    );
    bench.ok(
        "edit_canvas",
        json!({ "note": "Projects/Flumen/Unkeyed", "remove": ["walk_folder_2"] }),
    );
    let read = bench.ok("read", json!({ "note": "Projects/Flumen/Unkeyed" }));
    assert_eq!(read["boxes"].as_array().unwrap().len(), 3, "{read}");

    // A diagram made before keys were kept gets them when it is read.
    std::fs::remove_file(bench.host.dir.0.join(crate::mcp::tools::keys::FILE)).unwrap();
    let read = bench.ok("read", json!({ "note": "Projects/Flumen/Unkeyed" }));
    assert_eq!(
        sorted(&read["boxes"]),
        [
            "ellipse (ellipse)",
            "kept: Kept",
            "walk_folder: Walk folder"
        ],
    );
}

#[test]
fn a_read_gives_boxes_and_lines_as_text_and_detail_full_the_json() {
    let mut bench = Bench::new();
    bench.ok(
        "create_canvas",
        json!({
            "title": "Colours",
            "folder": "Projects/Flumen",
            "canvas": {
                "nodes": [
                    { "id": "a", "text": "## Plan\nThe first step", "color": "red", "background": "yellow" },
                    { "id": "b", "text": "Ship" }
                ],
                "shapes": [
                    { "id": "c", "kind": "ellipse", "label": "Users", "strokeColor": "blue" },
                    { "id": "area", "kind": "frame", "title": "Release" }
                ],
                "edges": [{ "fromNode": "a", "toNode": "b", "label": "then" }, { "fromShape": "c", "toNode": "a" }]
            }
        }),
    );
    let read = bench.ok("read", json!({ "note": "Projects/Flumen/Colours" }));
    assert_eq!(
        sorted(&read["boxes"]),
        [
            "a: Plan / The first step (red, background yellow)",
            "area: Release (frame)",
            "b: Ship",
            "c: Users (ellipse, blue)",
        ],
        "{read}"
    );
    assert_eq!(read["lines"], json!(["a -> b: then", "c -> a"]));
    assert!(read.get("canvas").is_none(), "{read}");
    let full = bench.ok(
        "read",
        json!({ "note": "Projects/Flumen/Colours", "detail": "full" }),
    );
    assert_eq!(
        full["canvas"]["nodes"].as_array().unwrap().len(),
        2,
        "{full}"
    );
    assert!(full.get("boxes").is_none());
}

#[test]
fn shapes_grow_to_fit_their_labels_and_a_label_too_long_is_tight() {
    let mut bench = Bench::new();
    let made = bench.ok(
        "create_canvas",
        json!({
            "title": "Gates",
            "folder": "Projects/Flumen",
            "canvas": {
                "shapes": [
                    { "id": "narrow", "kind": "diamond", "label": "Looks binary?", "width": 90, "height": 40 },
                    { "id": "round", "kind": "ellipse", "label": "Has front matter?", "width": 60 },
                    { "id": "band", "kind": "rectangle", "label": "Read every file in the folder", "width": 50 }
                ]
            }
        }),
    );
    fits(&made);
    let read = bench.ok(
        "read",
        json!({ "note": "Projects/Flumen/Gates", "detail": "full" }),
    );
    assert!(read.get("tight").is_none(), "{read}");
    assert_eq!(read["crossings"], json!([]), "{read}");
    for shape in read["canvas"]["shapes"].as_array().unwrap() {
        assert!(shape["width"].as_f64().unwrap() > 90., "{shape}");
    }

    // Laid out by hand, a shape too small for its label grows around its
    // middle, and an update that makes it smaller grows it back.
    let made = bench.ok(
        "create_canvas",
        json!({
            "title": "By hand",
            "folder": "Projects/Flumen",
            "layout": "manual",
            "detail": "full",
            "canvas": { "shapes": [{ "id": "q", "kind": "diamond", "label": "Is it valid?", "x": 0, "y": 0, "width": 100, "height": 60 }] }
        }),
    );
    let q = &made["shapes"][0];
    let (w, h) = (q["width"].as_i64().unwrap(), q["height"].as_i64().unwrap());
    assert!(w > 100 && h >= 60, "{q}");
    assert!((q["x"].as_i64().unwrap() + (w - 100) / 2).abs() <= 1, "{q}");
    let edited = bench.ok(
        "edit_canvas",
        json!({ "note": "Projects/Flumen/By hand", "update_shapes": [{ "id": "q", "width": 40 }] }),
    );
    fits(&edited);

    // A label longer than a shape grows to is reported, by the shape's key.
    let long = "word".repeat(120);
    let made = bench.ok(
        "create_canvas",
        json!({
            "title": "Too long",
            "folder": "Projects/Flumen",
            "canvas": { "shapes": [{ "id": "huge", "kind": "diamond", "label": long }] }
        }),
    );
    assert_eq!(
        made["tight"],
        json!(["huge: its label is longer than a shape grows to fit; shorten it"]),
        "{made}"
    );
}

#[test]
fn a_diagram_in_a_project_goes_to_its_diagrams_place() {
    let mut bench = Bench::new();
    bench.work_in("Flumen");
    let made = bench.ok(
        "create_canvas",
        json!({ "title": "Sync flow", "canvas": { "nodes": [{ "id": "a", "text": "App" }] } }),
    );
    assert_eq!(made["path"], "Projects/Flumen/Diagrams/Sync flow", "{made}");
    // A folder the call names wins.
    let made = bench.ok(
        "create_canvas",
        json!({ "title": "Elsewhere", "folder": "Projects/Flumen/Plans", "canvas": { "nodes": [{ "id": "a", "text": "App" }] } }),
    );
    assert_eq!(made["path"], "Projects/Flumen/Plans/Elsewhere");
}

#[test]
fn insert_keeps_the_lines_ends_and_style_on_both_parts() {
    let mut bench = Bench::new();
    bench.ok(
        "create_canvas",
        json!({
            "title": "Plain",
            "folder": "Projects/Flumen",
            "canvas": {
                "nodes": [{ "id": "a", "text": "Plan" }, { "id": "b", "text": "Ship" }],
                "edges": [{ "fromNode": "a", "toNode": "b", "fromEnd": "arrow", "toEnd": "none", "dash": "dashed", "strokeWidth": "bold" }]
            }
        }),
    );
    let note = "Projects/Flumen/Plain";
    bench.ok(
        "edit_canvas",
        json!({ "note": note, "insert": [{ "id": "mid", "text": "Test", "between": ["a", "b"] }] }),
    );
    let full = bench.ok("read", json!({ "note": note, "detail": "full" }));
    let edges = full["canvas"]["edges"].as_array().unwrap();
    assert_eq!(edges.len(), 2, "{full}");
    for edge in edges {
        // No arrowhead at the finish, as the line had none; its start end,
        // its dash, and its width stay on both.
        assert_eq!(edge["toEnd"], "none", "{edge}");
        assert_eq!(edge["fromEnd"], "arrow", "{edge}");
        assert_eq!(edge["dash"], "dashed", "{edge}");
        assert_eq!(edge["strokeWidth"], "bold", "{edge}");
    }
    let read = bench.ok("read", json!({ "note": note }));
    assert_eq!(read["lines"], json!(["a -> mid", "mid -> b"]), "{read}");
}

#[test]
fn a_key_given_twice_across_lists_in_one_call_is_refused() {
    let mut bench = Bench::new();
    bench.ok(
        "create_canvas",
        json!({
            "title": "Twice",
            "folder": "Projects/Flumen",
            "canvas": { "nodes": [{ "id": "x", "text": "Start" }] }
        }),
    );
    let err = bench.err(
        "edit_canvas",
        json!({
            "note": "Projects/Flumen/Twice",
            "add_nodes": [{ "id": "a", "text": "Plan" }],
            "add_edges": [{ "id": "a", "fromNode": "x", "toNode": "a" }]
        }),
    );
    assert!(
        err.starts_with("add_edges[0].id: \"a\" is also add_nodes[0].id in this call; give each new item its own key"),
        "{err}"
    );
    let read = bench.ok("read", json!({ "note": "Projects/Flumen/Twice" }));
    assert_eq!(
        read["boxes"],
        json!(["x: Start"]),
        "nothing was added: {read}"
    );
    // In a new diagram too, and two boxes of one key.
    for canvas in [
        json!({ "nodes": [{ "id": "a", "text": "Plan" }, { "id": "b", "text": "Ship" }],
                "edges": [{ "id": "a", "fromNode": "a", "toNode": "b" }] }),
        json!({ "nodes": [{ "id": "a", "text": "Plan" }],
                "shapes": [{ "id": "a", "kind": "diamond", "label": "Ok?" }] }),
    ] {
        let err = bench.err(
            "create_canvas",
            json!({ "title": "Twice again", "folder": "Projects/Flumen", "canvas": canvas }),
        );
        assert!(
            err.contains("\"a\" is also") && err.contains("give each item its own key"),
            "{err}"
        );
    }
}
