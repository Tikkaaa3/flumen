//! Note spaces, pictures, tasks, the timer, the context, and what the pipe
//! answers besides tool calls.

use serde_json::{Value, json};

use super::Bench;

fn find<'a>(list: &'a Value, key: &str, value: &str) -> &'a Value {
    list.as_array()
        .unwrap()
        .iter()
        .find(|item| item[key] == value)
        .unwrap_or_else(|| panic!("no item with {key} {value:?} in {list}"))
}

#[test]
fn a_note_space_round_trips_backgrounds_gradients_frames_and_shape_text() {
    let mut bench = Bench::new();
    let made = bench.ok(
        "create_canvas",
        json!({ "detail": "full",
            "title": "How sync works",
            "folder": "Projects/Flumen/Diagrams",
            "tags": ["diagram"],
            "canvas": {
                "nodes": [
                    { "id": "app", "text": "## App\nThe notes window", "x": 0, "y": 0, "width": 260, "color": "blue", "background": "teal", "gradient": { "to": "purple", "direction": "right" } },
                    { "id": "store", "text": "## Store\n?? Where is it kept?\nIn SQLite.", "x": 600, "y": 0, "width": 260, "background": "green" }
                ],
                "shapes": [
                    { "id": "gate", "kind": "diamond", "x": 330, "y": 300, "width": 220, "height": 120, "fill": "solid", "fillColor": "yellow", "gradient": { "to": "orange", "direction": "down-right" }, "label": "**Changed?**" },
                    { "id": "area", "kind": "frame", "x": -60, "y": -80, "width": 1000, "height": 560, "title": "Sync" }
                ],
                "edges": [
                    { "id": "writes", "fromNode": "app", "toNode": "store", "label": "writes" },
                    { "fromShape": "gate", "fromSide": "top", "toNode": "app", "toSide": "bottom", "lineStyle": "elbow" }
                ]
            }
        }),
    );
    assert_eq!(made["path"], "Projects/Flumen/Diagrams/How sync works");
    // The reply echoes each item's place and size, by the key it was given.
    let app = find(&made["nodes"], "key", "app");
    assert_eq!(
        (app["x"].clone(), app["y"].clone(), app["width"].clone()),
        (json!(0), json!(0), json!(260))
    );
    assert!(app["height"].as_i64().unwrap() > 20);
    let gate = find(&made["shapes"], "key", "gate");
    assert_eq!(
        (
            gate["x"].clone(),
            gate["width"].clone(),
            gate["height"].clone()
        ),
        (json!(330), json!(220), json!(120))
    );
    assert_eq!(gate["name"], "Changed?");
    assert_eq!(find(&made["shapes"], "key", "area")["name"], "Sync");
    assert_eq!(
        find(&made["edges"], "key", "writes")["name"],
        "App → Store (writes)"
    );
    for list in ["overlaps", "hidden", "crossings", "warnings"] {
        assert!(made[list].is_array(), "{list}");
    }
    let (app_id, gate_id, area_id) = (
        app["id"].as_str().unwrap().to_owned(),
        gate["id"].as_str().unwrap().to_owned(),
        find(&made["shapes"], "key", "area")["id"]
            .as_str()
            .unwrap()
            .to_owned(),
    );
    let edge_id = find(&made["edges"], "key", "writes")["id"]
        .as_str()
        .unwrap()
        .to_owned();

    bench.host.reopen();
    let read = bench.ok(
        "read",
        json!({ "note": "Projects/Flumen/Diagrams/How sync works", "blocks": true }),
    );
    assert_eq!(read["kind"], "canvas");
    let canvas = &read["canvas"];
    let app = find(&canvas["nodes"], "id", &app_id);
    assert_eq!(app["background"], "teal");
    assert_eq!(
        app["gradient"],
        json!({ "to": "purple", "direction": "right" })
    );
    assert_eq!(app["color"], "blue");
    let store = canvas["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["id"] != app_id)
        .unwrap();
    assert_eq!(store["background"], "green");
    assert!(store.get("gradient").is_none());
    assert_eq!(
        store["text"],
        "## Store\n\n?? Where is it kept?\nIn SQLite."
    );
    let card = find(&store["blocks"], "kind", "card");
    assert_eq!(card["study"], json!([{ "status": "new" }]));
    assert_eq!(read["cards"], json!({ "count": 1, "due": 0, "new": 1 }));
    let gate = find(&canvas["shapes"], "id", &gate_id);
    assert_eq!(gate["label"], "**Changed?**");
    assert_eq!(
        (gate["fill"].clone(), gate["fillColor"].clone()),
        (json!("solid"), json!("yellow"))
    );
    assert_eq!(
        gate["gradient"],
        json!({ "to": "orange", "direction": "down-right" })
    );
    let area = find(&canvas["shapes"], "id", &area_id);
    assert_eq!(
        (area["kind"].clone(), area["title"].clone()),
        (json!("frame"), json!("Sync"))
    );
    assert!(
        area.get("rough").is_none(),
        "a frame's own look is its default: {area}"
    );
    assert_eq!(find(&canvas["edges"], "id", &edge_id)["label"], "writes");
    assert_eq!(read["index"], Value::Null);

    // Edit it: restyle, retitle, add a box with a line to it by its key,
    // and remove a line by its id.
    let edited = bench.ok(
        "edit_canvas",
        json!({ "detail": "full",
            "note": read["id"],
            "update_nodes": [{ "id": app_id, "background": null, "text": "## App\nThe main window" }],
            "update_shapes": [
                { "id": gate_id, "gradient": null, "label": "Changed since the last sync?" , "width": 320 },
                { "id": area_id, "title": "Sync, end to end" }
            ],
            "add_nodes": [{ "id": "cli", "text": "The flumen command", "x": 0, "y": 420, "background": "pink" }],
            "add_edges": [{ "fromNode": "cli", "toNode": app_id, "fromSide": "top", "toSide": "bottom", "label": "calls" }],
            "remove": [edge_id]
        }),
    );
    assert_eq!(find(&edited["nodes"], "key", "cli")["change"], "added");
    assert_eq!(find(&edited["nodes"], "id", &app_id)["change"], "updated");
    // Given too narrow for its label, the diamond grew to fit it.
    assert!(
        find(&edited["shapes"], "id", &gate_id)["width"]
            .as_i64()
            .unwrap()
            > 320
    );
    assert!(edited.get("tight").is_none(), "{edited}");
    assert_eq!(
        edited["removed"]["edges"][0]["name"],
        "App → Store (writes)"
    );
    assert_eq!(
        edited["edges"][0]["name"],
        "The flumen command → App (calls)"
    );
    let read = bench.ok(
        "read",
        json!({ "note": "Projects/Flumen/Diagrams/How sync works", "detail": "full" }),
    );
    let canvas = &read["canvas"];
    let app = find(&canvas["nodes"], "id", &app_id);
    assert!(
        app.get("background").is_none() && app.get("gradient").is_none(),
        "{app}"
    );
    assert_eq!(app["text"], "## App\n\nThe main window");
    assert!(
        find(&canvas["shapes"], "id", &gate_id)
            .get("gradient")
            .is_none()
    );
    assert_eq!(
        find(&canvas["shapes"], "id", &area_id)["title"],
        "Sync, end to end"
    );
    assert_eq!(canvas["edges"].as_array().unwrap().len(), 2);
    assert_eq!(canvas["nodes"].as_array().unwrap().len(), 3);
    // One call, one undo.
    let now = bench.host.now;
    let note = flumen_model::SpaceId::parse_str(read["id"].as_str().unwrap()).unwrap();
    bench.host.library().undo(note, now);
    let undone = bench.ok(
        "read",
        json!({ "note": note.to_string(), "detail": "full" }),
    );
    assert_eq!(undone["canvas"]["nodes"].as_array().unwrap().len(), 2);
    assert_eq!(
        find(&undone["canvas"]["nodes"], "id", &app_id)["background"],
        "teal"
    );

    // Errors leave it as it was.
    for (args, starts) in [
        (
            json!({ "note": note.to_string() }),
            "nothing to change: give at least one of add_nodes",
        ),
        (
            json!({ "note": note.to_string(), "remove": ["nope"] }),
            "remove[0]: no box, shape, or line \"nope\" in this note",
        ),
        (
            json!({ "note": note.to_string(), "update_nodes": [{ "id": "ghost", "x": 1 }] }),
            "update_nodes[0].id: no box, shape, or line \"ghost\" in this note",
        ),
        (
            json!({ "note": note.to_string(), "update_shapes": [{ "id": gate_id, "title": "No" }] }),
            "shape ",
        ),
        (
            json!({ "note": note.to_string(), "add_nodes": [{ "text": "x", "gradient": { "to": "blue" } }] }),
            "a node's gradient needs its background too",
        ),
        (
            json!({ "note": note.to_string(), "add_nodes": [{ "text": "x", "background": "#12345" }] }),
            "unknown background colour \"#12345\"",
        ),
        (
            json!({ "note": note.to_string(), "add_shapes": [{ "kind": "frame", "gradient": { "direction": "sideways" } }] }),
            "add_shapes[0].gradient.direction must be one of",
        ),
        (
            json!({ "note": note.to_string(), "add_edges": [{ "fromNode": "ghost", "toNode": app_id }] }),
            "add_edges[0].fromNode: no box, shape, or line \"ghost\"",
        ),
    ] {
        let err = bench.err("edit_canvas", args);
        assert!(err.contains(starts), "{err}\n  should hold: {starts}");
    }
    let after = bench.ok(
        "read",
        json!({ "note": note.to_string(), "detail": "full" }),
    );
    assert_eq!(after["canvas"], undone["canvas"]);
    let err = bench.err(
        "create_canvas",
        json!({ "detail": "full", "canvas": { "shapes": [{ "kind": "blob" }] } }),
    );
    assert!(
        err.starts_with("canvas.shapes[0].kind must be one of"),
        "{err}"
    );
    bench.assert_nothing_private();
}

#[test]
fn a_label_on_a_shapes_outline_is_reported_and_read_renders_the_note_space() {
    let mut bench = Bench::new();
    let made = bench.ok(
        "create_canvas",
        json!({ "detail": "full",
            "title": "Tight",
            "canvas": {
                "shapes": [
                    { "id": "a", "x": 0, "y": 0, "width": 200, "height": 100, "label": "A" },
                    { "id": "b", "x": 260, "y": 0, "width": 200, "height": 100, "label": "B" }
                ],
                "edges": [{ "fromShape": "a", "toShape": "b", "lineStyle": "straight", "label": "a long label here" }]
            }
        }),
    );
    let on_outline: Vec<&Value> = made["crossings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| {
            c["problem"]
                .as_str()
                .unwrap()
                .contains("sits on this shape's outline")
        })
        .collect();
    assert_eq!(on_outline.len(), 2, "{}", made["crossings"]);
    assert_eq!(on_outline[0]["edge_name"], "A → B (a long label here)");
    assert!(on_outline[0].get("minor").is_none());
    assert_eq!(made["crossings_summary"]["major"], 2);

    let (parts, failed) = bench.call_parts(
        "read",
        json!({ "note": "AI/Tight", "render": true, "max_side": 400 }),
    );
    assert!(!failed);
    assert_eq!(parts[0]["type"], "image");
    assert_eq!(parts[0]["mimeType"], "image/png");
    assert!(parts[0]["data"].as_str().unwrap().len() > 500);
    let about: Value = serde_json::from_str(parts[1]["text"].as_str().unwrap()).unwrap();
    assert_eq!(about["path"], "AI/Tight");
    assert_eq!(
        about["width_px"]
            .as_u64()
            .unwrap()
            .max(about["height_px"].as_u64().unwrap()),
        400
    );
    assert!(
        about["scale"].as_f64().unwrap() > 0.0
            && about["canvas_bounds"]["width"].as_i64().unwrap() > 400
    );
    for (args, starts) in [
        (
            json!({ "note": "Loose note" }),
            "note: this note is a page, so there is no drawing to see",
        ),
        (
            json!({ "note": "AI/Tight", "crop": { "x": 0, "y": 0, "width": 5, "height": 5 } }),
            "crop: it cuts one image",
        ),
        (
            json!({ "note": "AI/Tight", "image": "nope" }),
            "image: this note has no images",
        ),
        (
            json!({ "note": "AI/Tight", "image": "x", "background": "dark" }),
            "background: only a note space takes one",
        ),
        (
            json!({ "note": "No such" }),
            "note: no visible note \"No such\"",
        ),
    ] {
        let mut args = args;
        if args.get("image").is_none() {
            args["render"] = json!(true);
        }
        let err = bench.err("read", args);
        assert!(err.starts_with(starts), "{err}\n  should start: {starts}");
    }
    bench.said.clear();
}

#[test]
fn tasks_know_the_board_with_its_columns_descriptions_checklists_and_labels() {
    let mut bench = Bench::new();
    // The list: a title, a due day, an estimate, a repeat.
    let task = bench.ok(
        "create_task",
        json!({ "title": "Water the plants", "due": "2026-11-27", "estimate": "30m", "repeat": "every 2 days" }),
    );
    assert_eq!(
        task,
        json!({ "id": task["id"], "title": "Water the plants", "done": false, "due": "2026-11-27", "estimate": "30m", "repeat": "every 2 days" })
    );
    bench.ok(
        "create_task",
        json!({ "title": "Call Sam", "due": "2026-11-26", "estimate": 15 }),
    );
    // The board: a card with what a card holds, in the first column.
    let card = bench.ok(
        "create_task",
        json!({ "title": "Write the release notes", "due": "2026-11-28", "estimate": "1h 15m", "labels": ["work", "Writing"], "checklist": ["List the changes", "Thank the testers"], "description": "For 2.0.\nKeep it short." }),
    );
    assert_eq!(card["column"], "To do");
    assert_eq!(card["labels"], json!(["work", "Writing"]));
    assert_eq!(card["checklist"], "0/2");
    assert!(
        !bench.host.library().ui().tasks_board(),
        "the user's view stays the list"
    );
    bench.ok(
        "create_task",
        json!({ "title": "Fix the build", "column": "doing", "labels": ["Work"] }),
    );

    let all = bench.ok("tasks", json!({}));
    assert_eq!(all["view"], "all");
    let titles = |list: &Value| -> Vec<String> {
        list["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["title"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(
        titles(&all),
        ["Water the plants", "Call Sam"],
        "cards stay off the list"
    );
    assert_eq!(
        titles(&bench.ok("tasks", json!({ "view": "today" }))),
        ["Call Sam"]
    );
    assert_eq!(
        titles(&bench.ok("tasks", json!({ "view": "upcoming" }))),
        ["Water the plants"]
    );
    let board = bench.ok("tasks", json!({ "view": "board", "detail": "full" }));
    assert_eq!(
        board["columns"],
        json!([{ "name": "To do", "cards": 1 }, { "name": "Doing", "cards": 1 }, { "name": "Done", "cards": 0, "done_column": true }])
    );
    let notes = find(&board["tasks"], "title", "Write the release notes");
    assert_eq!(notes["description"], "For 2.0.\nKeep it short.");
    assert_eq!(
        notes["steps"],
        json!([{ "text": "List the changes", "done": false }, { "text": "Thank the testers", "done": false }])
    );
    assert_eq!(notes["estimate"], "1h 15m");
    assert_eq!(
        titles(&bench.ok("tasks", json!({ "column": "Doing" }))),
        ["Fix the build"]
    );
    assert_eq!(
        titles(&bench.ok("tasks", json!({ "view": "board", "label": "work" }))).len(),
        2
    );
    assert_eq!(
        titles(&bench.ok("tasks", json!({ "label": "writing" }))),
        ["Write the release notes"]
    );
    // A label with view all means the board's cards too.
    assert_eq!(
        titles(&bench.ok("tasks", json!({ "view": "all", "label": "work" }))).len(),
        2
    );

    // Changing a card: by id or exact title.
    let id = card["id"].as_str().unwrap().to_owned();
    let ticked = bench.ok(
        "update_task",
        json!({ "task": id, "tick": "List the changes", "add_checklist": ["Post the notes"] }),
    );
    assert_eq!(ticked["checklist"], "1/3");
    // A step ticked by mistake comes off again, and one can go.
    let unticked = bench.ok(
        "update_task",
        json!({ "task": id, "untick": "List the changes", "remove_step": "Post the notes" }),
    );
    assert_eq!(unticked["checklist"], "0/2");
    let err = bench.err(
        "update_task",
        json!({ "task": id, "remove_step": "Nothing like it" }),
    );
    assert!(err.starts_with("remove_step: no one step"), "{err}");
    bench.ok(
        "update_task",
        json!({ "task": id, "tick": "List the changes", "add_checklist": ["Post the notes"] }),
    );
    let moved = bench.ok("update_task", json!({ "task": "write the release notes", "column": "Doing", "labels": ["Urgent"], "due": null, "estimate": null, "description": "For 2.0." }));
    assert_eq!(moved["column"], "Doing");
    assert_eq!(moved["labels"], json!(["Urgent"]));
    assert!(moved.get("due").is_none() && moved.get("estimate").is_none());
    let done = bench.ok("update_task", json!({ "task": id, "done": true }));
    assert_eq!(
        (done["done"].clone(), done["column"].clone()),
        (json!(true), json!("Done"))
    );
    assert_eq!(
        titles(&bench.ok("tasks", json!({ "view": "board" }))),
        ["Fix the build"]
    );
    assert_eq!(
        titles(&bench.ok("tasks", json!({ "view": "board", "include_done": true }))).len(),
        2
    );
    // A repeating task checked moves to its next day and stays open.
    let again = bench.ok("update_task", json!({ "task": task["id"], "done": true }));
    assert_eq!(
        (again["done"].clone(), again["due"].clone()),
        (json!(false), json!("2026-11-29"))
    );
    let stopped = bench.ok(
        "update_task",
        json!({ "task": task["id"], "repeat": null, "title": "Water the ferns", "estimate": "45" }),
    );
    assert!(stopped.get("repeat").is_none());
    assert_eq!(
        (stopped["title"].clone(), stopped["estimate"].clone()),
        (json!("Water the ferns"), json!("45m"))
    );
    let weekly = bench.ok(
        "update_task",
        json!({ "task": task["id"], "repeat": "weekly after done" }),
    );
    assert_eq!(weekly["repeat"], "weekly after done");

    for (tool, args, starts) in [
        (
            "create_task",
            json!({ "title": "  " }),
            "title: it is empty",
        ),
        (
            "create_task",
            json!({ "title": "x", "due": "tomorrow" }),
            "due: \"tomorrow\" isn't a date; write it like 2026-11-27",
        ),
        (
            "create_task",
            json!({ "title": "x", "estimate": "soon" }),
            "estimate: write it like 30m",
        ),
        (
            "create_task",
            json!({ "title": "x", "repeat": "daily" }),
            "repeat: a repeating task needs a due date",
        ),
        (
            "create_task",
            json!({ "title": "x", "due": "2026-12-01", "repeat": "often" }),
            "repeat: \"often\" isn't one",
        ),
        (
            "create_task",
            json!({ "title": "x", "column": "Later" }),
            "column: no column \"Later\"; the board's columns are To do, Doing, Done",
        ),
        (
            "update_task",
            json!({ "task": "No such task", "done": true }),
            "task: no task has the id or title \"No such task\"",
        ),
        (
            "update_task",
            json!({ "task": id }),
            "nothing to change: give title",
        ),
        (
            "update_task",
            json!({ "task": id, "tick": "Nope" }),
            "tick: no one step is \"Nope\"; the checklist's steps are List the changes, Thank the testers, Post the notes",
        ),
        (
            "update_task",
            json!({ "task": "Call Sam", "column": "Doing" }),
            "column: this task is on the list, and only a card on the board has it",
        ),
        (
            "update_task",
            json!({ "task": "Call Sam", "tick": "x" }),
            "tick: this task is on the list",
        ),
        (
            "tasks",
            json!({ "view": "today", "column": "Doing" }),
            "view: column and label narrow the board's cards",
        ),
        (
            "tasks",
            json!({ "label": "nope" }),
            "label: no label \"nope\"; the board's labels are work, Writing, Urgent",
        ),
    ] {
        let err = bench.err(tool, args);
        assert!(
            err.starts_with(starts),
            "{tool}: {err}\n  should start: {starts}"
        );
    }

    // A task that is a checklist line of a visible note changes that note,
    // and the change is kept as a version by the app.
    let (roadmap, line) = {
        let now = bench.host.now;
        let roadmap = bench.world.roadmap;
        let lib = bench.host.library();
        let block = lib.document(roadmap).unwrap().get(1).unwrap().id();
        (roadmap, lib.promote_line(roadmap, block, now).unwrap())
    };
    bench.host.reopen();
    let checked = bench.ok(
        "update_task",
        json!({ "task": line.to_string(), "done": true }),
    );
    assert_eq!(checked["done"], true);
    let md = bench.ok("read", json!({ "note": roadmap.to_string() }))["markdown"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(md.contains("- [x] M2 Sync"), "{md}");
    let kept = bench.versions(roadmap);
    assert_eq!(kept[0].ai_app.as_deref(), Some("Claude Code"));
    assert_eq!(kept[1].ai_app, None);
    // One in a private note is that note's text: it isn't listed, and to a
    // call it is no task.
    let private = {
        let now = bench.host.now;
        let hidden = bench.page("Hidden list", "- [ ] xylophone lessons", None, false, &[]);
        let lib = bench.host.library();
        let block = lib.document(hidden).unwrap().get(0).unwrap().id();
        lib.promote_line(hidden, block, now).unwrap()
    };
    let err = bench.err(
        "update_task",
        json!({ "task": private.to_string(), "done": true }),
    );
    assert!(
        err.starts_with("task: no task has the id or title"),
        "{err}"
    );
    let err = bench.err(
        "update_task",
        json!({ "task": "xylophone lessons", "due": "2026-12-01" }),
    );
    assert!(
        err.starts_with("task: no task has the id or title"),
        "{err}"
    );
    let now = bench.host.now;
    let _ = bench.host.library().set_picks(
        [private, line].into_iter().collect(),
        Default::default(),
        now,
    );
    let all = bench.ok("tasks", json!({ "include_done": true, "detail": "full" }));
    let timer = bench.ok("timer", json!({}));
    assert_eq!(timer["tasks"], json!(["M2 Sync"]));
    assert!(!all.to_string().contains("xylophone"), "{all}");
    assert!(!bench.host.library().task(private).unwrap().is_done());
    // The line stops being a checklist item, so the task leaves it and
    // keeps its words: still that note's text, still not shown.
    {
        let now = bench.host.now;
        let lib = bench.host.library();
        let hidden = lib.task(private).unwrap().line().unwrap().space();
        let block = lib.document(hidden).unwrap().get(0).unwrap().id();
        let tag = lib
            .tag_space(
                hidden,
                &flumen_model::parse_allowlist_tag("ai").unwrap(),
                now,
            )
            .unwrap();
        lib.apply_ai_page_ops(
            hidden,
            "ai",
            None,
            vec![flumen_model::PageOp::UpdateBlock {
                block_id: block,
                kind: Some(flumen_model::BlockKind::Bulleted),
                markdown: None,
                done: None,
                lang: None,
            }],
            now,
        )
        .unwrap();
        lib.untag_space(hidden, tag).unwrap();
        let task = lib.task(private).unwrap();
        assert!(task.is_live() && task.joined_line().is_none() && task.line().is_some());
        assert_eq!(task.display_title(), "xylophone lessons");
    }
    let all = bench.ok("tasks", json!({ "include_done": true, "detail": "full" }));
    assert!(!all.to_string().contains("xylophone"), "{all}");
    assert_eq!(bench.ok("timer", json!({}))["tasks"], json!(["M2 Sync"]));
    let err = bench.err(
        "update_task",
        json!({ "task": private.to_string(), "due": "2026-12-01" }),
    );
    assert!(
        err.starts_with("task: no task has the id or title"),
        "{err}"
    );
    bench.said = bench.said.replace("xylophone lessons\\\"; tasks lists", "");
    bench.assert_nothing_private();
}

#[test]
fn the_timer_is_read_and_controlled() {
    let mut bench = Bench::new();
    let idle = bench.ok("timer", json!({}));
    assert_eq!(idle["state"], "idle");
    let running = bench.ok("timer", json!({ "action": "start", "mode": "stopwatch" }));
    assert_eq!(
        (running["state"].clone(), running["mode"].clone()),
        (json!("running"), json!("stopwatch"))
    );
    bench.host.now = flumen_model::Timestamp::from_millis(super::NOON + 90_000);
    assert_eq!(bench.ok("timer", json!({}))["elapsed_seconds"], 90);
    assert_eq!(
        bench.ok("timer", json!({ "action": "pause" }))["state"],
        "paused"
    );
    assert_eq!(
        bench.ok("timer", json!({ "action": "resume" }))["state"],
        "running"
    );
    assert_eq!(
        bench.ok("timer", json!({ "action": "stop" }))["state"],
        "idle"
    );
    let err = bench.err("timer", json!({ "action": "explode" }));
    assert!(err.starts_with("action must be one of: \"start\""), "{err}");
}

#[test]
fn context_gives_setup_the_preferences_the_project_and_what_is_allowed() {
    let mut bench = Bench::new();
    let before = bench.ok("context", json!({}));
    assert_eq!(
        before,
        json!({
            "setup": "not run", "app": "Claude Code", "project": null,
            "language":"English","ui_language":"English","notes_language":"en","date_format":"YYYY-MM-DD", "home": "AI",
            "always": [], "save_to": "AI",
            "access": { "notes": "edit", "tasks": true, "timer": true, "trash": true },
            "places": { "projects": "AI/Projects", "topics": "AI/Topics", "quick": "AI/Quick notes" }
        })
    );
    // A private top-level note titled Index is no setup.
    bench.page("Index", "My private xylophone list", None, false, &[]);
    assert_eq!(bench.ok("context", json!({}))["setup"], "not run");

    // Setup, as an agent runs it: the root Index, the preferences, a topic,
    // and a project's Index.
    let lines: String = (1..=12)
        .map(|n| format!("- Rule {n}. (2026-11-26, Claude Code)\n"))
        .collect();
    for (title, folder, markdown) in [
        (
            "Index",
            "",
            "Agents' notes sit beside mine.\n\nFlumen setup 1, 2026-11-26".to_owned(),
        ),
        ("Index", "Preferences", format!("# Always\n\n{lines}")),
        (
            "Git",
            "Preferences",
            "- Commit messages say why.".to_owned(),
        ),
        ("3D", "Preferences", "- Use metric units.".to_owned()),
        (
            "Index",
            "Projects/Elsewhere",
            "Elsewhere is a test repo.\n\n- Plans go in Plans/".to_owned(),
        ),
    ] {
        bench.ok(
            "create_page",
            json!({ "title": title, "folder": folder, "markdown": markdown }),
        );
    }
    bench.host.reopen();
    // The project is the folder named after the one the app works in.
    let context = bench.ok("context", json!({ "model": "  Claude Opus 5.5 " }));
    assert_eq!(context["setup"], "done");
    // The old layout: the notes are at the top level.
    assert_eq!(context["home"], "/");
    // The top-level Index's first line, not its whole text.
    assert_eq!(context["index"], "Agents' notes sit beside mine.");
    assert!(context.get("root_index").is_none());
    assert_eq!(context["always"].as_array().unwrap().len(), 10);
    assert_eq!(context["always"][0], "Rule 1. (2026-11-26, Claude Code)");
    assert!(context["always_more"].is_string());
    assert_eq!(context["preference_topics"], json!(["3D", "Git"]));
    assert_eq!(
        context["project"],
        json!({ "path": "Projects/Elsewhere", "index": "Elsewhere is a test repo.\n\n- Plans go in Plans/" })
    );
    assert_eq!(context["save_to"], "Projects/Elsewhere");
    assert_eq!(context["model"], "Claude Opus 5.5");
    // The model is kept for that app, and its other folders get it too.
    let cwd = bench.client["cwd"].clone();
    bench.client = json!({ "app": "claude", "via": "command", "cwd": "D:\\other" });
    let other = bench.ok("context", json!({}));
    assert_eq!(other["model"], "Claude Opus 5.5");
    assert_eq!(other["project"], Value::Null);
    assert_eq!(other["save_to"], "");
    bench.client = json!({ "app": "codex", "via": "mcp", "cwd": cwd,
        "carries": ["preferences", "project_index"] });
    let codex = bench.ok("context", json!({}));
    assert!(codex.get("model").is_none());
    assert_eq!(codex["app"], "Codex");
    // The MCP server's instructions carried the preferences and the
    // project's Index, so context doesn't send them again. The topics come
    // by name all the same.
    for carried in ["always", "always_more"] {
        assert!(codex.get(carried).is_none(), "{carried}: {codex}");
    }
    assert_eq!(codex["preference_topics"], json!(["3D", "Git"]));
    assert_eq!(codex["project"], json!({ "path": "Projects/Elsewhere" }));
    // A command app whose instructions file Connect wrote the block into
    // gets the project's Index, which the block doesn't hold, and not the
    // preferences, which it does.
    bench.client = json!({ "app": "claude", "via": "command", "cwd": cwd });
    bench
        .settings
        .connected
        .insert("claude".into(), crate::mcp::settings::WayIn::Command);
    let blocked = bench.ok("context", json!({}));
    assert!(blocked.get("always").is_none(), "{blocked}");
    assert_eq!(
        blocked["project"]["index"],
        "Elsewhere is a test repo.\n\n- Plans go in Plans/"
    );
    // A topic named like the project is in the block already; an app without
    // one still hears of it.
    bench.ok(
        "create_page",
        json!({ "title": "elsewhere", "folder": "Preferences", "markdown": "- Ask before a release." }),
    );
    let blocked = bench.ok("context", json!({}));
    assert_eq!(blocked["preference_topics"], json!(["3D", "Git"]));
    bench.settings.connected.clear();
    let bare = bench.ok("context", json!({}));
    assert_eq!(bare["preference_topics"], json!(["3D", "elsewhere", "Git"]));
    // A request without a client is an unknown app over the MCP, whose
    // instructions may hold nothing: it gets the preferences.
    bench.client = Value::Null;
    let unknown = bench.ok("context", json!({}));
    assert_eq!(unknown["app"], "AI app");
    assert!(
        unknown.get("always").is_some(),
        "nothing says its instructions carried them: {unknown}"
    );
    assert_eq!(unknown["project"], Value::Null);
    bench.assert_nothing_private();
}

#[test]
fn the_pipe_lists_the_tools_and_no_prompts_or_guide() {
    let mut bench = Bench::new();
    assert_eq!(bench.request("ping", json!({}))["result"]["ok"], true);
    let tools = bench.request("tools/list", json!({}));
    let listed = tools["result"]["tools"].as_array().unwrap().clone();
    let (_, rest) = crate::mcp::tools::schema::list_shares(&listed);
    let most = crate::mcp::tools::schema::LIST_MAX - crate::mcp::tools::schema::DIAGRAM_SHARE;
    assert!(rest <= most, "{rest} characters");
    assert_eq!(
        bench.request("prompts/list", json!({}))["result"]["prompts"],
        json!([])
    );
    assert_eq!(
        bench.request("resources/list", json!({}))["result"]["resources"],
        json!([])
    );
    assert_eq!(
        bench.request("prompts/get", json!({ "name": "diagram" }))["ok"],
        false
    );
    assert_eq!(
        bench.request("resources/read", json!({ "uri": "flumen://guide" }))["ok"],
        false
    );
    assert_eq!(bench.request("nope", json!({}))["ok"], false);
    // A call is checked against its schema, and an old tool name says what
    // the tools are.
    let err = bench.err("read", json!({ "note_id": "x" }));
    assert!(
        err.starts_with("unknown field \"note_id\" in read; known fields: note, from"),
        "{err}"
    );
    let err = bench.err("read_note", json!({ "note_id": "x" }));
    assert!(
        err.starts_with(
            "\"read_note\" isn't a Flumen tool; the tools are context, browse, search, read"
        ),
        "{err}"
    );
    let err = bench.err("search", json!({}));
    assert_eq!(err, "missing required field \"query\" in search");
}

#[test]
fn images_come_in_by_path_get_alt_text_and_are_seen_one_at_a_time() {
    let mut bench = Bench::new();
    let file = bench.host.dir.0.join("shot.png");
    image::RgbaImage::from_pixel(64, 48, image::Rgba([200, 30, 30, 255]))
        .save(&file)
        .unwrap();
    let path = file.to_str().unwrap().to_owned();
    let page = bench.ok(
        "create_page",
        json!({ "title": "Shots", "folder": "Projects/Flumen", "markdown": format!("Before\n\n![]({path})\n\nAfter") }),
    );
    assert!(
        page["warnings"][0]
            .as_str()
            .unwrap()
            .contains("has no alt text"),
        "{page}"
    );
    bench.host.reopen();
    let read = bench.ok(
        "read",
        json!({ "note": "Projects/Flumen/Shots", "blocks": true, "detail": "full" }),
    );
    let image = &read["images"][0];
    assert_eq!(
        (image["pixel_width"].clone(), image["pixel_height"].clone()),
        (json!(64), json!(48))
    );
    assert_eq!(
        (image["text_before"].clone(), image["text_after"].clone()),
        (json!("Before"), json!("After"))
    );
    let block = image["block_id"].as_str().unwrap().to_owned();
    let hash = image["image_hash"].as_str().unwrap().to_owned();
    assert!(
        read["markdown"]
            .as_str()
            .unwrap()
            .contains(&format!("![](flumen-image:{hash})"))
    );
    // Alt text by the block's id, then by the alt text it has.
    bench.ok(
        "edit_page",
        json!({ "note": "Projects/Flumen/Shots", "ops": [{ "op": "alt", "block": block, "alt": "A red box" }] }),
    );
    bench.ok(
        "edit_page",
        json!({ "note": "Projects/Flumen/Shots", "ops": [{ "op": "alt", "find": "A red", "alt": "A red rectangle" }] }),
    );
    let md = bench.ok("read", json!({ "note": "Projects/Flumen/Shots" }))["markdown"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(md.contains("![A red rectangle](flumen-image:"), "{md}");
    // One image, cut to a part of it; a crop past its edge is held to it.
    let (parts, failed) = bench.call_parts(
        "read",
        json!({ "note": "Projects/Flumen/Shots", "image": block, "crop": { "x": 32, "y": 24, "width": 100, "height": 100 } }),
    );
    assert!(!failed, "{parts:?}");
    assert_eq!(parts[0]["type"], "image");
    let about: Value = serde_json::from_str(parts[1]["text"].as_str().unwrap()).unwrap();
    assert_eq!(
        about["crop"],
        json!({ "x": 32, "y": 24, "width": 32, "height": 24 })
    );
    assert_eq!(about["clamped"], true);
    assert_eq!(about["alt"], "A red rectangle");
    let (by_hash, failed) = bench.call_parts(
        "read",
        json!({ "note": "Projects/Flumen/Shots", "image": hash }),
    );
    assert!(!failed && by_hash[0]["type"] == "image");
    // A read attaches them on asking.
    let (parts, _) = bench.call_parts(
        "read",
        json!({ "note": "Projects/Flumen/Shots", "images": true }),
    );
    assert_eq!(parts.len(), 2);
    assert_eq!(parts[1]["type"], "image");

    // On a note space an image is a box.
    let canvas = bench.ok(
        "create_canvas",
        json!({ "detail": "full", "title": "Board", "folder": "Projects/Flumen", "canvas": { "nodes": [{ "id": "shot", "image": path, "alt": "The red box" }] } }),
    );
    assert_eq!(canvas["nodes"][0]["image_hash"], hash);
    assert_eq!(canvas["nodes"][0]["alt"], "The red box");
    assert_eq!(canvas["warnings"], json!([]));
    let node = canvas["nodes"][0]["id"].as_str().unwrap().to_owned();
    let (parts, failed) = bench.call_parts(
        "read",
        json!({ "note": "Projects/Flumen/Board", "image": node }),
    );
    assert!(!failed && parts[0]["type"] == "image");
    let cleared = bench.ok(
        "edit_canvas",
        json!({ "detail": "full", "note": "Projects/Flumen/Board", "update_nodes": [{ "id": node, "alt": null }] }),
    );
    assert!(
        cleared["warnings"][0]
            .as_str()
            .unwrap()
            .contains("has no alt text")
    );
    // A path that holds no image says one thing, whatever is there, and a
    // file that isn't named as an image is never opened.
    let (missing, settings) = match cfg!(target_os = "macos") {
        true => ("/no/such/shot.png", "/etc/hosts"),
        false => (r"C:\no\such\shot.png", r"C:\Windows\win.ini"),
    };
    let gone = bench.err(
        "create_canvas",
        json!({ "detail": "full", "canvas": { "nodes": [{ "image": missing }] } }),
    );
    assert!(
        gone.starts_with("canvas.nodes[0].image: no PNG, JPEG, GIF, WebP, or BMP image"),
        "{gone}"
    );
    let ini = bench.err(
        "edit_canvas",
        json!({ "detail": "full", "note": "Projects/Flumen/Board", "add_nodes": [{ "image": settings }] }),
    );
    assert!(
        ini.starts_with("add_nodes[0].image: ") && ini.contains("isn't named as an image"),
        "{ini}"
    );
    let err = bench.err(
        "read",
        json!({ "note": "Projects/Flumen/Shots", "image": "nope" }),
    );
    assert!(
        err.starts_with("image: no image \"nope\" in this note; its images are "),
        "{err}"
    );
}

/// Every call the `flumen` skill shows is one the tools take: the tool is
/// there, and its arguments pass that tool's own schema. The automatic
/// layout's arguments are the Layout lane's and are left out of the check
/// until it adds them.
#[test]
fn every_call_the_skill_shows_passes_the_tools_own_schemas() {
    use crate::mcp::skill::{SkillFlavor, SkillVia, rendered_skill_files};
    use crate::mcp::tools::schema::input_schema;
    use crate::mcp::validate::check_args;

    const LAYOUT_LANE: [&str; 5] = ["layout", "direction", "render", "relayout", "pinned"];
    const PLACING: [&str; 5] = ["below", "rightOf", "above", "leftOf", "gap"];
    let settings = super::all_on();
    let flavor = SkillFlavor::for_settings(SkillVia::Mcp, &settings, "flumen");
    let tools: Vec<String> = crate::mcp::tools::schema::tool_definitions(&settings)
        .iter()
        .map(|tool| tool["name"].as_str().unwrap().to_owned())
        .collect();
    let mut checked = 0;
    for (path, text) in rendered_skill_files(&flavor) {
        for tool in &tools {
            let opening = format!("`{tool} {{");
            for (at, _) in text.match_indices(&opening) {
                let json = &text[at + opening.len() - 1..];
                let mut stream = serde_json::Deserializer::from_str(json).into_iter::<Value>();
                let Some(Ok(mut args)) = stream.next() else {
                    panic!(
                        "{path}: the call to {tool} isn't JSON: {}",
                        &json[..80.min(json.len())]
                    );
                };
                let fields = args.as_object_mut().unwrap();
                for later in LAYOUT_LANE {
                    fields.remove(later);
                }
                for list in ["add_nodes", "add_shapes", "update_nodes", "update_shapes"] {
                    for item in fields
                        .get_mut(list)
                        .and_then(Value::as_array_mut)
                        .into_iter()
                        .flatten()
                    {
                        for later in PLACING {
                            item.as_object_mut().unwrap().remove(later);
                        }
                    }
                }
                // What is left of a call that only laid boxes out again.
                if fields.len() == 1 && fields.contains_key("note") && tool == "edit_canvas" {
                    continue;
                }
                let schema = input_schema(&settings, tool).unwrap();
                if let Err(why) = check_args(tool, &schema, &args) {
                    panic!("{path}: {tool} {args}: {why}");
                }
                checked += 1;
            }
        }
    }
    assert!(
        checked >= 40,
        "only {checked} calls were found in the skill"
    );
}

#[test]
fn new_text_for_a_box_keeps_its_unchanged_cards_schedules_and_takes_a_card_colour() {
    let mut bench = Bench::new();
    let made = bench.ok(
        "create_canvas",
        json!({ "detail": "full",
            "title": "Study box",
            "canvas": { "nodes": [
                { "id": "deck", "text": "?? Two plus two?\nFour.\n\n?? The capital of France?\nParis.", "x": 0, "y": 0, "width": 300 },
                { "id": "plain", "text": "No cards here", "x": 500, "y": 0 }
            ] }
        }),
    );
    let note = flumen_model::SpaceId::parse_str(made["id"].as_str().unwrap()).unwrap();
    let deck = find(&made["nodes"], "key", "deck")["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let plain = find(&made["nodes"], "key", "plain")["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let cards = |bench: &mut Bench| -> Vec<(flumen_model::BlockId, String)> {
        let lib = bench.host.library();
        let doc = lib.document(note).unwrap();
        let id = flumen_model::BoxId::parse_str(&deck).unwrap();
        doc.box_blocks(id)
            .unwrap()
            .filter_map(|ix| doc.get(ix))
            .filter(|b| b.kind() == flumen_model::BlockKind::Card)
            .map(|b| (b.id(), b.text().to_owned()))
            .collect()
    };
    let before = cards(&mut bench);
    assert_eq!(before.len(), 2);
    let paris = before[1].0;
    let today = flumen_model::Day::from_days((super::NOON / 86_400_000) as i32);
    bench
        .host
        .library()
        .grade_card(
            flumen_model::CardRef {
                space: note,
                block: paris,
                cloze: 0,
            },
            flumen_model::Grade::Good,
            flumen_model::Sight::First,
            today,
        )
        .unwrap();
    // A heading and a new card go first; the card on Paris keeps its text.
    bench.ok(
        "edit_canvas",
        json!({ "note": made["id"], "update_nodes": [{ "id": deck,
            "text": "## Facts\n\n?? The largest ocean?\nThe Pacific.\n\n?? The capital of France?\nParis.",
            "cardColor": "teal" }] }),
    );
    let after = cards(&mut bench);
    assert_eq!(after.len(), 2, "{after:?}");
    assert_eq!(after[1].0, paris, "the unchanged card kept its block");
    assert!(
        bench.host.library().card_schedule(paris, 0).is_some(),
        "and its schedule"
    );
    let read = bench.ok(
        "read",
        json!({ "detail": "full", "note": made["id"], "blocks": true }),
    );
    let node = find(&read["canvas"]["nodes"], "id", &deck);
    for block in node["blocks"].as_array().unwrap() {
        if block["kind"] == "card" {
            assert_eq!(block["color"], "teal", "{block}");
        }
    }
    let err = bench.err(
        "edit_canvas",
        json!({ "note": made["id"], "update_nodes": [{ "id": plain, "cardColor": "teal" }] }),
    );
    assert!(err.contains("holds no flashcard"), "{err}");
}

/// A deck box made from `text`, its cards each graded once, and a way to
/// read its cards back.
struct Deck {
    note: flumen_model::SpaceId,
    box_id: String,
}

impl Deck {
    fn new(bench: &mut Bench, text: &str) -> Deck {
        let made = bench.ok(
            "create_canvas",
            json!({ "detail": "full", "title": "Deck", "canvas": { "nodes": [
                { "id": "deck", "text": text, "x": 0, "y": 0, "width": 300 }
            ] } }),
        );
        let note = flumen_model::SpaceId::parse_str(made["id"].as_str().unwrap()).unwrap();
        let box_id = find(&made["nodes"], "key", "deck")["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let deck = Deck { note, box_id };
        let today = flumen_model::Day::from_days((super::NOON / 86_400_000) as i32);
        for (block, _) in deck.cards(bench) {
            bench
                .host
                .library()
                .grade_card(
                    flumen_model::CardRef {
                        space: note,
                        block,
                        cloze: 0,
                    },
                    flumen_model::Grade::Good,
                    flumen_model::Sight::First,
                    today,
                )
                .unwrap();
        }
        deck
    }

    fn cards(&self, bench: &mut Bench) -> Vec<(flumen_model::BlockId, String)> {
        let lib = bench.host.library();
        let doc = lib.document(self.note).unwrap();
        let id = flumen_model::BoxId::parse_str(&self.box_id).unwrap();
        doc.box_blocks(id)
            .unwrap()
            .filter_map(|ix| doc.get(ix))
            .filter(|b| b.kind() == flumen_model::BlockKind::Card)
            .map(|b| (b.id(), b.text().to_owned()))
            .collect()
    }

    fn texts(&self, bench: &mut Bench) -> Vec<String> {
        let lib = bench.host.library();
        let doc = lib.document(self.note).unwrap();
        let id = flumen_model::BoxId::parse_str(&self.box_id).unwrap();
        doc.box_blocks(id)
            .unwrap()
            .filter_map(|ix| doc.get(ix))
            .map(|b| b.text().to_owned())
            .collect()
    }

    fn set(&self, bench: &mut Bench, text: &str) {
        bench.ok(
            "edit_canvas",
            json!({ "note": self.note.to_string(),
                "update_nodes": [{ "id": self.box_id, "text": text }] }),
        );
    }

    fn scheduled(&self, bench: &mut Bench, block: flumen_model::BlockId) -> bool {
        bench.host.library().card_schedule(block, 0).is_some()
    }
}

#[test]
fn reordered_swapped_and_edited_cards_keep_their_blocks_and_schedules() {
    const A: &str = "?? One?\nUno.";
    const B: &str = "?? Two?\nDos.";
    const C: &str = "?? Three?\nTres.";
    let mut bench = Bench::new();

    // Reordered: C, A, B.
    let deck = Deck::new(&mut bench, &[A, B, C].join("\n\n"));
    let before = deck.cards(&mut bench);
    assert_eq!(before.len(), 3, "{before:?}");
    deck.set(&mut bench, &[C, A, B].join("\n\n"));
    let after = deck.cards(&mut bench);
    let ids = |list: &[(flumen_model::BlockId, String)]| -> Vec<flumen_model::BlockId> {
        list.iter().map(|(id, _)| *id).collect()
    };
    assert_eq!(
        ids(&after),
        vec![before[2].0, before[0].0, before[1].0],
        "{after:?}"
    );
    assert!(
        after[0].1.contains("Three") && after[2].1.contains("Two"),
        "{after:?}"
    );
    for (id, _) in &after {
        assert!(deck.scheduled(&mut bench, *id), "{after:?}");
    }

    // Swapped: B, A.
    let deck = Deck::new(&mut bench, &[A, B].join("\n\n"));
    let before = deck.cards(&mut bench);
    deck.set(&mut bench, &[B, A].join("\n\n"));
    let after = deck.cards(&mut bench);
    assert_eq!(ids(&after), vec![before[1].0, before[0].0], "{after:?}");
    for (id, _) in &after {
        assert!(deck.scheduled(&mut bench, *id), "{after:?}");
    }

    // A paragraph removed and the card's typo fixed: the card keeps its block.
    let deck = Deck::new(
        &mut bench,
        "An intro line\n\n?? The capitol of France?\nParis.",
    );
    let before = deck.cards(&mut bench);
    deck.set(&mut bench, "?? The capital of France?\nParis.");
    let after = deck.cards(&mut bench);
    assert_eq!(ids(&after), ids(&before), "{after:?}");
    assert!(after[0].1.contains("capital"), "{after:?}");
    assert!(deck.scheduled(&mut bench, after[0].0));
    let texts = deck.texts(&mut bench);
    assert!(!texts.iter().any(|t| t.contains("intro")), "{texts:?}");

    // Two cards with the same text and one between: each keeps a block, in
    // order, and the one between moves to the front.
    let deck = Deck::new(&mut bench, &[A, B, A].join("\n\n"));
    let before = deck.cards(&mut bench);
    deck.set(&mut bench, &[B, A, A].join("\n\n"));
    let after = deck.cards(&mut bench);
    assert_eq!(
        ids(&after),
        vec![before[1].0, before[0].0, before[2].0],
        "{after:?}"
    );
    for (id, _) in &after {
        assert!(deck.scheduled(&mut bench, *id), "{after:?}");
    }
}

#[test]
fn an_edited_card_keeps_the_schedule_of_the_card_its_question_is_most_like() {
    const FRANCE: &str = "?? Capital of France?\nParis";
    const SPAIN: &str = "?? Capital of Spain?\nMadrid";
    let mut bench = Bench::new();
    let ids = |list: &[(flumen_model::BlockId, String)]| -> Vec<flumen_model::BlockId> {
        list.iter().map(|(id, _)| *id).collect()
    };

    // Only an edited Spain card left: it keeps Spain's block, not France's.
    let deck = Deck::new(&mut bench, &[FRANCE, SPAIN].join("\n\n"));
    let before = deck.cards(&mut bench);
    deck.set(&mut bench, "?? The capital of Spain?\nMadrid.");
    let after = deck.cards(&mut bench);
    assert_eq!(ids(&after), vec![before[1].0], "{after:?}");
    assert!(deck.scheduled(&mut bench, after[0].0));

    // Reordered and both edited: each keeps its own block.
    let deck = Deck::new(&mut bench, &[FRANCE, SPAIN].join("\n\n"));
    let before = deck.cards(&mut bench);
    deck.set(
        &mut bench,
        "?? What is the capital of Spain?\nMadrid.\n\n?? What is the capital of France?\nParis.",
    );
    let after = deck.cards(&mut bench);
    assert_eq!(ids(&after), vec![before[1].0, before[0].0], "{after:?}");
    assert!(after[0].1.contains("Spain"), "{after:?}");

    // A card that replaces another but is like no card there is new: it has
    // no schedule, and the card it replaced is gone.
    let deck = Deck::new(&mut bench, &[FRANCE, SPAIN].join("\n\n"));
    let before = deck.cards(&mut bench);
    deck.set(
        &mut bench,
        &[FRANCE, "?? Boiling point of water?\n100 °C"].join("\n\n"),
    );
    let after = deck.cards(&mut bench);
    assert_eq!(after.len(), 2, "{after:?}");
    assert_eq!(after[0].0, before[0].0, "{after:?}");
    assert!(deck.scheduled(&mut bench, after[0].0));
    assert!(!ids(&before).contains(&after[1].0), "{after:?}");
    assert!(after[1].1.contains("Boiling"), "{after:?}");
    assert!(!deck.scheduled(&mut bench, after[1].0), "{after:?}");

    // A typo in the answer only: the card keeps its block.
    let deck = Deck::new(&mut bench, &[FRANCE, SPAIN].join("\n\n"));
    let before = deck.cards(&mut bench);
    deck.set(
        &mut bench,
        &[FRANCE, "?? Capital of Spain?\nMadird"].join("\n\n"),
    );
    assert_eq!(ids(&deck.cards(&mut bench)), ids(&before));

    // Every card replaced by one like none: the box keeps new cards, with
    // no schedule, and nothing breaks.
    let deck = Deck::new(&mut bench, FRANCE);
    let before = deck.cards(&mut bench);
    deck.set(&mut bench, "?? Boiling point of water?\n100 °C");
    let after = deck.cards(&mut bench);
    assert_eq!(after.len(), 1, "{after:?}");
    assert_ne!(after[0].0, before[0].0);
    assert!(after[0].1.contains("Boiling"), "{after:?}");
    assert!(!deck.scheduled(&mut bench, after[0].0));
    let deck = Deck::new(&mut bench, &[FRANCE, SPAIN].join("\n\n"));
    deck.set(
        &mut bench,
        "?? Two plus two?\nFour\n\n?? Largest ocean?\nPacific",
    );
    let after = deck.cards(&mut bench);
    assert_eq!(after.len(), 2, "{after:?}");
    assert!(after[0].1.contains("Two") && after[1].1.contains("ocean"));
}

#[test]
fn cards_that_share_a_question_line_keep_their_schedules_by_their_answers() {
    let mut bench = Bench::new();
    let ids = |list: &[(flumen_model::BlockId, String)]| -> Vec<flumen_model::BlockId> {
        list.iter().map(|(id, _)| *id).collect()
    };
    let swapped = |bench: &mut Bench, old: [&str; 2], new: [&str; 2]| {
        let deck = Deck::new(bench, &old.join("\n\n"));
        let before = deck.cards(bench);
        deck.set(bench, &new.join("\n\n"));
        let after = deck.cards(bench);
        assert_eq!(ids(&after), vec![before[1].0, before[0].0], "{after:?}");
        for (id, _) in &after {
            assert!(deck.scheduled(bench, *id), "{after:?}");
        }
    };

    // The same question, the answers edited and swapped.
    swapped(
        &mut bench,
        ["?? Translate:\nHund", "?? Translate:\nKatze"],
        ["?? Translate:\ndie Katze", "?? Translate:\nder Hund"],
    );
    // No question line at all.
    swapped(
        &mut bench,
        ["??\nThe first answer", "??\nAnother one"],
        ["??\nAnother one, edited", "??\nThe first answer, edited"],
    );
    // Cloze cards that share a long first line.
    swapped(
        &mut bench,
        [
            "?? In this long line every card starts the same\n{{c1::Paris}} is in France",
            "?? In this long line every card starts the same\n{{c1::Madrid}} is in Spain",
        ],
        [
            "?? In this long line every card starts the same\n{{c1::Madrid}} is in Spain.",
            "?? In this long line every card starts the same\n{{c1::Paris}} lies in France",
        ],
    );

    // A card replaced by another with no question line and an unlike
    // answer is a new card.
    let new_card = |bench: &mut Bench, old: &str, new: &str| {
        let deck = Deck::new(bench, old);
        let before = deck.cards(bench);
        deck.set(bench, new);
        let after = deck.cards(bench);
        assert_eq!(after.len(), 1, "{after:?}");
        assert_ne!(after[0].0, before[0].0, "{old} to {new}: {after:?}");
        assert!(!deck.scheduled(bench, after[0].0), "{old} to {new}");
    };
    new_card(&mut bench, "??\nParis", "??\nBoiling");
    new_card(
        &mut bench,
        "??\nThe {{c1::mitochondria}} powers a cell",
        "??\nParis is on the {{c1::Seine}}",
    );
    // A templated question with another answer is a new card, short or
    // long.
    new_card(
        &mut bench,
        "?? Capital of Spain?\nMadrid",
        "?? Capital of Italy?\nRome",
    );
    new_card(
        &mut bench,
        "?? What is the capital city of Spain?\nMadrid",
        "?? What is the capital city of Italy?\nRome",
    );
    new_card(&mut bench, "?? What is 7 x 8?\n56", "?? What is 7 x 9?\n63");
    // A common answer doesn't join two unlike cards.
    new_card(
        &mut bench,
        "?? Is the sky blue?\nYes",
        "?? Do penguins fly south in June?\nYes",
    );
    new_card(
        &mut bench,
        "?? The sun is a star\nTrue",
        "?? Spiders are insects\ntrue",
    );
    new_card(
        &mut bench,
        "?? Days in a week\n7",
        "?? Wonders of the ancient world\n7.",
    );
    // A card with a common answer and its question edited: the same card.
    let deck = Deck::new(&mut bench, "?? Is the sky blue?\nYes");
    let before = deck.cards(&mut bench);
    deck.set(&mut bench, "?? Is the sky blue at noon?\nYes");
    assert_eq!(ids(&deck.cards(&mut bench)), ids(&before));
    // A question nearly the same, its answer wholly new: the same card.
    let deck = Deck::new(&mut bench, "?? The capital of Australia?\nSydney");
    let before = deck.cards(&mut bench);
    deck.set(&mut bench, "?? Capital of Australia?\nCanberra");
    assert_eq!(ids(&deck.cards(&mut bench)), ids(&before));

    // A question edited past likeness, its answer the same: the same card.
    let deck = Deck::new(&mut bench, "?? Hund\nDog\n\n?? Katze\nCat");
    let before = deck.cards(&mut bench);
    deck.set(&mut bench, "?? Hnud\nDog\n\n?? Katze\nCat");
    assert_eq!(ids(&deck.cards(&mut bench)), ids(&before));

    // The same answer on a new card, while the card it was on keeps its
    // question and gets a longer answer: that card keeps its schedule, and
    // the new one starts fresh.
    let deck = Deck::new(&mut bench, "?? Capital of France?\nParis");
    let before = deck.cards(&mut bench);
    deck.set(
        &mut bench,
        "?? Capital of France?\nParis, on the Seine\n\n?? Where is the Eiffel Tower?\nParis",
    );
    let after = deck.cards(&mut bench);
    assert_eq!(after.len(), 2, "{after:?}");
    assert_eq!(after[0].0, before[0].0, "{after:?}");
    assert!(after[0].1.contains("Seine"), "{after:?}");
    assert!(deck.scheduled(&mut bench, after[0].0));
    assert!(!deck.scheduled(&mut bench, after[1].0), "{after:?}");
}

#[test]
fn a_boxs_exact_border_reads_back_as_its_hex_and_a_background_as_the_nearest_colour() {
    let mut bench = Bench::new();
    let made = bench.ok(
        "create_canvas",
        json!({ "detail": "full", "title": "Colours", "canvas": { "nodes": [
            { "id": "a", "text": "Exact", "x": 0, "y": 0, "color": "#FF8800" },
            { "id": "b", "text": "Palette", "x": 500, "y": 0, "color": "teal", "background": "#ff8800" }
        ] } }),
    );
    let id = |key: &str| {
        find(&made["nodes"], "key", key)["id"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let read = bench.ok("read", json!({ "detail": "full", "note": made["id"] }));
    let node = |key: &str| find(&read["canvas"]["nodes"], "id", &id(key)).clone();
    assert_eq!(node("a")["color"], "#ff8800", "{}", node("a"));
    assert_eq!(node("b")["color"], "teal");
    assert_eq!(node("b")["background"], "orange");
    // And an update to another exact colour.
    bench.ok(
        "edit_canvas",
        json!({ "note": made["id"], "update_nodes": [{ "id": id("b"), "color": "#123456" }] }),
    );
    let read = bench.ok("read", json!({ "detail": "full", "note": made["id"] }));
    let b = find(&read["canvas"]["nodes"], "id", &id("b"));
    assert_eq!(b["color"], "#123456", "{b}");
}

#[test]
fn a_frames_exact_colour_goes_out_in_a_canvas_file_after_a_restart() {
    let mut bench = Bench::new();
    let made = bench.ok(
        "create_canvas",
        json!({ "detail": "full", "title": "Exact", "canvas": {
            "nodes": [
                { "id": "a", "text": "A", "x": 0, "y": 0 },
                { "id": "b", "text": "B", "x": 500, "y": 0 }
            ],
            "shapes": [{ "id": "g", "kind": "frame", "x": -100, "y": -100, "width": 900,
                "height": 400, "title": "Area", "strokeColor": "#ff8800" }]
        } }),
    );
    let note = flumen_model::SpaceId::parse_str(made["id"].as_str().unwrap()).unwrap();
    bench.host.reopen();
    // An edit loads the note again from the database.
    let a = find(&made["nodes"], "key", "a")["id"].clone();
    bench.ok(
        "edit_canvas",
        json!({ "note": made["id"], "update_nodes": [{ "id": a, "text": "A again" }] }),
    );
    let lib = bench.host.library();
    let (json, _) =
        flumen_model::export::json_canvas(lib.document(note).unwrap(), "Exact", |_| "png");
    let file: Value = serde_json::from_str(&json).unwrap();
    let group = find(&file["nodes"], "type", "group");
    assert_eq!(group["color"], "#ff8800", "{group}");
}

#[test]
fn a_changed_list_line_takes_the_depth_its_markdown_gives() {
    let mut bench = Bench::new();
    bench.ok(
        "create_page",
        json!({ "title": "Depths", "markdown": "- Top\n- Second" }),
    );
    bench.ok(
        "edit_page",
        json!({ "note": "AI/Depths", "ops": [{ "op": "change", "find": "Second", "markdown": "  - Second, under Top" }] }),
    );
    let read = bench.ok("read", json!({ "note": "AI/Depths", "blocks": true }));
    let line = find(&read["blocks"], "preview", "Second, under Top");
    assert_eq!(line["depth"], 1, "{line}");

    // Indents as a read writes them: a numbered line two spaces under a
    // bullet, and a bullet six spaces under two numbered lines.
    bench.ok(
        "create_page",
        json!({ "title": "Mixed", "markdown": "- Bullet\n- Was top\n\n1. One\n   1. Two\n   2. Was two" }),
    );
    bench.ok(
        "edit_page",
        json!({ "note": "AI/Mixed", "ops": [
            { "op": "change", "find": "Was top", "markdown": "  1. Numbered under the bullet" },
            { "op": "change", "find": "Was two", "markdown": "      - Under two" }
        ] }),
    );
    let read = bench.ok("read", json!({ "note": "AI/Mixed", "blocks": true }));
    let depth = |preview: &str| find(&read["blocks"], "preview", preview)["depth"].clone();
    assert_eq!(depth("Numbered under the bullet"), 1);
    assert_eq!(depth("Under two"), 2);

    // No indent keeps the depth it had.
    bench.ok(
        "edit_page",
        json!({ "note": "AI/Mixed", "ops": [{ "op": "change", "find": "Under two", "markdown": "- Still under two" }] }),
    );
    let read = bench.ok("read", json!({ "note": "AI/Mixed", "blocks": true }));
    let line = find(&read["blocks"], "preview", "Still under two");
    assert_eq!(line["depth"], 2, "{line}");
}

#[test]
fn today_and_upcoming_list_the_app_s_lists_and_the_cards_due_then_beside_them() {
    let mut bench = Bench::new();
    bench.ok(
        "create_task",
        json!({ "title": "Call Sam", "due": "2026-11-26" }),
    );
    bench.ok(
        "create_task",
        json!({ "title": "Ship 2.0", "column": "Doing", "due": "2026-11-26" }),
    );
    bench.ok(
        "create_task",
        json!({ "title": "Plan 3.0", "column": "To do", "due": "2026-12-20" }),
    );
    bench.ok(
        "create_task",
        json!({ "title": "Someday card", "column": "To do" }),
    );
    let titles = |list: &Value, key: &str| -> Vec<String> {
        list[key]
            .as_array()
            .into_iter()
            .flatten()
            .map(|t| t["title"].as_str().unwrap().to_owned())
            .collect()
    };
    // The list is the app's Today: no cards. The card due today is beside
    // it, with its column.
    let today = bench.ok("tasks", json!({ "view": "today" }));
    assert_eq!(titles(&today, "tasks"), ["Call Sam"], "{today}");
    assert_eq!(titles(&today, "board"), ["Ship 2.0"], "{today}");
    assert_eq!(today["board"][0]["column"], "Doing", "{today}");
    assert!(today.get("board_cards").is_none(), "{today}");
    let upcoming = bench.ok("tasks", json!({ "view": "upcoming" }));
    assert!(titles(&upcoming, "tasks").is_empty(), "{upcoming}");
    assert_eq!(titles(&upcoming, "board"), ["Plan 3.0"], "{upcoming}");
    // The whole list counts the open cards, as before.
    let all = bench.ok("tasks", json!({}));
    assert_eq!(all["board_cards"], 3, "{all}");
}
