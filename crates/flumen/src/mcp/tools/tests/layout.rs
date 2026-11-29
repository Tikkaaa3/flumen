//! Automatic layout through `create_canvas` and `edit_canvas`: boxes
//! given no x or y are placed from their measured sizes, part of a note
//! space is laid out again with the rest kept exactly, and one box can be
//! placed beside another.

use std::collections::HashMap;

use flumen_model::{BoxId, SpaceId};
use serde_json::{Value, json};

use super::Bench;

/// Each box's and shape's id and drawn rectangle, from a reply's `nodes`
/// and `shapes`: `[left, top, right, bottom]`, borders included. A box's
/// frame is a card's, `CARD_PAD` past its text, and its height holds it.
fn rects(reply: &Value) -> HashMap<String, [i64; 4]> {
    const PX: i64 = flumen_model::CARD_PAD[0] as i64;
    const PY: i64 = flumen_model::CARD_PAD[1] as i64;
    let mut out = HashMap::new();
    for node in reply["nodes"].as_array().unwrap() {
        let (x, y) = (node["x"].as_i64().unwrap(), node["y"].as_i64().unwrap());
        let (w, h) = (
            node["width"].as_i64().unwrap(),
            node["height"].as_i64().unwrap(),
        );
        out.insert(
            node["key"]
                .as_str()
                .unwrap_or(node["id"].as_str().unwrap())
                .to_owned(),
            [x - PX, y - PY, x + w + PX, y - PY + h],
        );
    }
    for shape in reply["shapes"].as_array().unwrap() {
        let (x, y) = (shape["x"].as_i64().unwrap(), shape["y"].as_i64().unwrap());
        let (w, h) = (
            shape["width"].as_i64().unwrap(),
            shape["height"].as_i64().unwrap(),
        );
        out.insert(
            shape["key"]
                .as_str()
                .unwrap_or(shape["id"].as_str().unwrap())
                .to_owned(),
            [x, y, x + w, y + h],
        );
    }
    out
}

fn ids(reply: &Value) -> HashMap<String, String> {
    reply["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .chain(reply["shapes"].as_array().unwrap())
        .map(|item| {
            (
                item["key"].as_str().unwrap().to_owned(),
                item["id"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

fn no_two_meet(rects: &HashMap<String, [i64; 4]>) {
    let list: Vec<(&String, &[i64; 4])> = rects.iter().collect();
    for (i, (a, ra)) in list.iter().enumerate() {
        for (b, rb) in &list[i + 1..] {
            let apart = ra[2] <= rb[0] || rb[2] <= ra[0] || ra[3] <= rb[1] || rb[3] <= ra[1];
            assert!(apart, "{a} {ra:?} meets {b} {rb:?}");
        }
    }
}

fn clean(reply: &Value) {
    assert_eq!(reply["overlaps"], json!([]), "{reply}");
    assert_eq!(reply["hidden"], json!([]), "{reply}");
    assert_eq!(reply["crossings"], json!([]), "{reply}");
}

/// No overlaps, nothing hidden, and no crossing but minor ones: two lines
/// that cross, which a dense diagram can't always avoid.
fn no_major(reply: &Value) -> usize {
    assert_eq!(reply["overlaps"], json!([]), "{reply}");
    assert_eq!(reply["hidden"], json!([]), "{reply}");
    let crossings = reply["crossings"].as_array().unwrap();
    for crossing in crossings {
        assert_eq!(
            crossing["minor"],
            json!(true),
            "a major crossing: {crossing}"
        );
    }
    crossings.len()
}

/// Every box's top-left corner in the note, exactly.
fn corners(bench: &mut Bench, note: SpaceId) -> HashMap<BoxId, [f32; 2]> {
    bench
        .host
        .library()
        .document(note)
        .unwrap()
        .boxes()
        .map(|tb| (tb.id(), tb.origin()))
        .collect()
}

fn node(key: &str, text: &str) -> Value {
    json!({ "id": key, "text": text })
}

fn edge(from: &str, to: &str) -> Value {
    json!({ "fromNode": from, "toNode": to })
}

fn note_of(reply: &Value) -> SpaceId {
    SpaceId::parse_str(reply["id"].as_str().unwrap()).unwrap()
}

/// The roadmap's bar: a 12-box diagram with a cycle, given no x or y.
#[test]
fn a_twelve_box_architecture_with_a_cycle_has_no_overlaps_or_crossings() {
    let mut bench = Bench::new();
    let boxes = [
        ("client", "## Client\nThe desktop app"),
        ("gateway", "## Gateway\nChecks every request"),
        ("auth", "## Auth\nSign-in and tokens"),
        ("api", "## API\nThe main service"),
        ("cache", "## Cache\nHot reads"),
        ("db", "## Database\nPostgres"),
        ("queue", "## Queue\nJobs waiting"),
        ("worker", "## Worker\nRuns jobs\nRetries on failure"),
        ("search", "## Search\nFull text"),
        ("index", "## Index\nBuilt by workers"),
        ("metrics", "## Metrics\nCounts and timings"),
        ("alerts", "## Alerts\nPages someone"),
    ];
    let lines = [
        ("client", "gateway"),
        ("gateway", "auth"),
        ("gateway", "api"),
        ("api", "cache"),
        ("api", "db"),
        ("api", "queue"),
        ("queue", "worker"),
        ("worker", "db"),
        ("worker", "index"),
        ("api", "search"),
        ("search", "index"),
        ("worker", "metrics"),
        ("metrics", "alerts"),
        // The cycle: a failed job goes back to the API.
        ("worker", "api"),
    ];
    let made = bench.ok(
        "create_canvas",
        json!({ "detail": "full",
            "title": "Architecture",
            "canvas": {
                "nodes": boxes.iter().map(|(k, t)| node(k, t)).collect::<Vec<_>>(),
                "edges": lines.iter().map(|(a, b)| edge(a, b)).collect::<Vec<_>>(),
            }
        }),
    );
    // Fourteen lines with a cycle, and none of them cross.
    let minor = no_major(&made);
    assert!(minor <= 1, "{minor} minor crossings: {}", made["crossings"]);
    let rects = rects(&made);
    assert_eq!(rects.len(), 12);
    no_two_meet(&rects);
    // Laid out down: the client is above the gateway, the gateway above
    // the API.
    assert!(rects["client"][3] < rects["gateway"][1]);
    assert!(rects["gateway"][3] < rects["api"][1]);
}

#[test]
fn each_direction_runs_the_lines_its_way() {
    let mut bench = Bench::new();
    for (direction, sides) in [
        ("down", ("bottom", "top")),
        ("right", ("right", "left")),
        ("up", ("top", "bottom")),
        ("left", ("left", "right")),
    ] {
        let made = bench.ok(
            "create_canvas",
            json!({ "detail": "full",
                "title": format!("Steps {direction}"),
                "direction": direction,
                "canvas": {
                    "nodes": [node("a", "Plan"), node("b", "Build"), node("c", "Ship")],
                    "edges": [edge("a", "b"), edge("b", "c")]
                }
            }),
        );
        clean(&made);
        let r = rects(&made);
        let along = |k: &str| match direction {
            "down" => r[k][1],
            "up" => -r[k][1],
            "right" => r[k][0],
            _ => -r[k][0],
        };
        assert!(
            along("a") < along("b") && along("b") < along("c"),
            "{direction}: {r:?}"
        );
        let read = bench.ok("read", json!({ "detail": "full", "note": made["id"] }));
        for line in read["canvas"]["edges"].as_array().unwrap() {
            assert_eq!(
                (line["fromSide"].as_str(), line["toSide"].as_str()),
                (Some(sides.0), Some(sides.1)),
                "{direction}: {line}"
            );
        }
    }
    // A side the call gives is kept.
    let made = bench.ok(
        "create_canvas",
        json!({ "detail": "full",
            "title": "Kept side",
            "canvas": {
                "nodes": [node("a", "One"), node("b", "Two")],
                "edges": [{ "fromNode": "a", "toNode": "b", "fromSide": "left" }]
            }
        }),
    );
    let read = bench.ok("read", json!({ "detail": "full", "note": made["id"] }));
    let line = &read["canvas"]["edges"][0];
    assert_eq!(
        (&line["fromSide"], &line["toSide"]),
        (&json!("left"), &json!("top"))
    );
}

#[test]
fn a_box_placed_beside_another_sits_its_gap_away() {
    let mut bench = Bench::new();
    let made = bench.ok(
        "create_canvas",
        json!({ "detail": "full",
            "title": "Beside",
            "canvas": {
                "nodes": [
                    node("a", "## Anchor\nTwo lines"),
                    { "id": "b", "text": "Right of it", "rightOf": "a", "gap": 120 },
                    { "id": "c", "text": "Below it", "below": "a" }
                ],
                "shapes": [{ "id": "d", "kind": "ellipse", "label": "Left", "leftOf": "a" }]
            }
        }),
    );
    clean(&made);
    let r = rects(&made);
    no_two_meet(&r);
    // The gap is between the drawn edges, and the box is centred on its
    // anchor across.
    assert!((r["b"][0] - r["a"][2] - 120).abs() <= 1, "{r:?}");
    assert!(
        ((r["b"][1] + r["b"][3]) - (r["a"][1] + r["a"][3])).abs() <= 2,
        "{r:?}"
    );
    assert!((r["c"][1] - r["a"][3] - 60).abs() <= 1, "{r:?}");
    assert!((r["a"][0] - r["d"][2] - 60).abs() <= 1, "{r:?}");

    // In edit_canvas a new box goes beside a box already there, by its id,
    // and the boxes there don't move.
    let note = note_of(&made);
    let before = corners(&mut bench, note);
    let anchor = ids(&made)["c"].clone();
    let edited = bench.ok(
        "edit_canvas",
        json!({ "detail": "full",
            "note": note.to_string(),
            "add_nodes": [{ "id": "e", "text": "Under the last", "below": anchor, "gap": 80 }],
            "add_edges": [{ "fromNode": anchor, "toNode": "e" }]
        }),
    );
    clean(&edited);
    let after = corners(&mut bench, note);
    for (id, at) in &before {
        assert_eq!(after[id], *at, "a box that was there moved");
    }
    let e = rects(&edited)["e"];
    assert!(
        (e[1] - r["c"][3] - 80).abs() <= 1,
        "{e:?} under {:?}",
        r["c"]
    );

    for (args, says) in [
        (
            json!({ "title": "Bad", "canvas": { "nodes": [{ "id": "a", "text": "A", "below": "ghost" }] } }),
            "canvas.nodes[0].below: no box or shape \"ghost\"",
        ),
        (
            json!({ "title": "Bad", "canvas": { "nodes": [{ "id": "a", "text": "A", "below": "a" }] } }),
            "canvas.nodes[0].below: a box can't be placed beside itself",
        ),
        (
            json!({ "title": "Bad", "canvas": { "nodes": [{ "id": "a", "text": "A", "gap": 5 }] } }),
            "canvas.nodes[0].gap: it goes with below",
        ),
        (
            json!({ "title": "Bad", "canvas": { "nodes": [node("a", "A"), { "id": "b", "text": "B", "below": "a", "leftOf": "a" }] } }),
            "canvas.nodes[1].leftOf: give one place beside another",
        ),
    ] {
        let err = bench.err("create_canvas", args);
        assert!(err.starts_with(says), "{err}\n  should start: {says}");
    }
}

/// Five boxes placed by hand, in two rows.
fn by_hand(bench: &mut Bench) -> (SpaceId, HashMap<String, String>) {
    let at = |key: &str, x: i64, y: i64| json!({ "id": key, "text": format!("## {key}\nPlaced by hand"), "x": x, "y": y, "width": 260 });
    let made = bench.ok(
        "create_canvas",
        json!({ "detail": "full",
            "title": "By hand",
            "canvas": {
                "nodes": [at("a", 0, 0), at("b", 400, 0), at("c", 800, 0), at("d", 0, 400), at("e", 400, 400)],
                "shapes": [{ "id": "s", "kind": "diamond", "x": 800, "y": 400, "width": 200, "height": 120, "label": "Ok?" }],
                "edges": [edge("a", "b"), edge("b", "c"), edge("a", "d"), edge("d", "e"), { "fromNode": "e", "toShape": "s" }]
            }
        }),
    );
    (note_of(&made), ids(&made))
}

#[test]
fn relayout_moves_only_what_it_names_and_pinned_keeps_what_it_names() {
    let mut bench = Bench::new();
    let (note, ids) = by_hand(&mut bench);
    let before = corners(&mut bench, note);
    let moved = [ids["d"].clone(), ids["e"].clone(), ids["s"].clone()];
    let edited = bench.ok(
        "edit_canvas",
        json!({ "detail": "full", "note": note.to_string(), "relayout": moved, "direction": "right" }),
    );
    assert_eq!(edited["overlaps"], json!([]), "{edited}");
    let after = corners(&mut bench, note);
    for key in ["a", "b", "c"] {
        let id = BoxId::parse_str(&ids[key]).unwrap();
        assert_eq!(after[&id], before[&id], "{key} is kept exactly");
    }
    let (d, e) = (
        BoxId::parse_str(&ids["d"]).unwrap(),
        BoxId::parse_str(&ids["e"]).unwrap(),
    );
    assert!(after[&d] != before[&d] || after[&e] != before[&e]);
    // Laid out right: d, then e, in one row.
    assert!(
        after[&d][0] < after[&e][0],
        "{:?} {:?}",
        after[&d],
        after[&e]
    );
    // The shape's label went with it.
    let read = bench.ok(
        "read",
        json!({ "detail": "full", "note": note.to_string() }),
    );
    assert_eq!(read["overlaps"], json!([]), "{read}");
    assert_eq!(read["hidden"], json!([]), "{read}");

    // One call, one undo: back to where they were by hand.
    let now = bench.host.now;
    bench.host.library().undo(note, now);
    assert_eq!(corners(&mut bench, note), before);

    // pinned: everything else moves, the pinned ones stay exactly.
    let keep = [ids["a"].clone(), ids["c"].clone()];
    let edited = bench.ok(
        "edit_canvas",
        json!({ "detail": "full", "note": note.to_string(), "pinned": keep }),
    );
    assert_eq!(edited["overlaps"], json!([]), "{edited}");
    let after = corners(&mut bench, note);
    for key in ["a", "c"] {
        let id = BoxId::parse_str(&ids[key]).unwrap();
        assert_eq!(after[&id], before[&id], "{key} is pinned");
    }
    let b = BoxId::parse_str(&ids["b"]).unwrap();
    assert_ne!(after[&b], before[&b], "b is laid out");

    // Laid out again whole, it stays where it was on the page.
    let all: Vec<String> = ids.values().cloned().collect();
    let edited = bench.ok(
        "edit_canvas",
        json!({ "detail": "full", "note": note.to_string(), "relayout": all, "direction": "down" }),
    );
    clean(&edited);
    let after = corners(&mut bench, note);
    let left = after.values().map(|p| p[0]).fold(f32::MAX, f32::min);
    let top = after.values().map(|p| p[1]).fold(f32::MAX, f32::min);
    assert!(left > -50. && top > -50., "it moved off to {left}, {top}");

    for (args, says) in [
        (
            json!({ "note": note.to_string(), "relayout": ["not-an-id"] }),
            "relayout[0]: no box, shape, or line \"not-an-id\" in this note",
        ),
        (
            json!({ "note": note.to_string(), "relayout": [ids["a"]], "pinned": [ids["b"]] }),
            "relayout: give relayout (what moves) or pinned (what stays), not both",
        ),
        (
            json!({ "note": note.to_string(), "relayout": [ids["a"]], "layout": "manual" }),
            "relayout: it lays boxes out, and layout is \"manual\"",
        ),
    ] {
        let err = bench.err("edit_canvas", args);
        assert!(err.starts_with(says), "{err}\n  should start: {says}");
    }
    let err = bench.err(
        "create_canvas",
        json!({ "detail": "full", "title": "X", "relayout": ["a"], "canvas": { "nodes": [node("a", "A")] } }),
    );
    assert!(
        err.starts_with("unknown field \"relayout\" in create_canvas"),
        "{err}"
    );
}

#[test]
fn boxes_added_without_places_go_around_the_ones_there() {
    let mut bench = Bench::new();
    let (note, ids) = by_hand(&mut bench);
    let before = corners(&mut bench, note);
    let edited = bench.ok(
        "edit_canvas",
        json!({ "detail": "full",
            "note": note.to_string(),
            "add_nodes": [node("f", "## New\nFrom c"), node("g", "## Newer\nFrom f")],
            "add_edges": [{ "fromNode": ids["c"], "toNode": "f" }, edge("f", "g")]
        }),
    );
    assert_eq!(edited["overlaps"], json!([]), "{edited}");
    let after = corners(&mut bench, note);
    for (id, at) in &before {
        assert_eq!(after[id], *at, "a box that was there moved");
    }
    let read = bench.ok(
        "read",
        json!({ "detail": "full", "note": note.to_string() }),
    );
    assert_eq!(read["overlaps"], json!([]), "{read}");
}

#[test]
fn a_call_that_places_some_boxes_stays_manual() {
    let mut bench = Bench::new();
    let made = bench.ok(
        "create_canvas",
        json!({ "detail": "full",
            "title": "Mixed",
            "canvas": {
                "nodes": [
                    { "id": "a", "text": "Placed", "x": 500, "y": 300 },
                    node("b", "Not placed")
                ],
                "edges": [edge("a", "b")]
            }
        }),
    );
    let find = |key: &str| {
        made["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|n| n["key"] == key)
            .unwrap()
            .clone()
    };
    assert_eq!(
        (find("a")["x"].clone(), find("a")["y"].clone()),
        (json!(500), json!(300))
    );
    assert_eq!(
        (find("b")["x"].clone(), find("b")["y"].clone()),
        (json!(0), json!(0))
    );

    // layout: "auto" with some places keeps those and lays out the rest.
    let made = bench.ok(
        "create_canvas",
        json!({ "detail": "full",
            "title": "Mixed auto",
            "layout": "auto",
            "canvas": {
                "nodes": [
                    { "id": "a", "text": "Placed", "x": 500, "y": 300 },
                    node("b", "Not placed"),
                    node("c", "Not placed either")
                ],
                "edges": [edge("a", "b"), edge("a", "c")]
            }
        }),
    );
    let r = rects(&made);
    assert_eq!(
        [r["a"][0], r["a"][1]],
        [484, 288],
        "its card, 16 and 12 out from 500, 300"
    );
    no_two_meet(&r);
    assert_eq!(made["overlaps"], json!([]), "{made}");
}

#[test]
fn render_sends_the_picture_with_the_reply() {
    let mut bench = Bench::new();
    let (parts, failed) = bench.call_parts(
        "create_canvas",
        json!({ "detail": "full",
            "title": "Seen",
            "render": true,
            "canvas": { "nodes": [node("a", "One"), node("b", "Two")], "edges": [edge("a", "b")] }
        }),
    );
    assert!(!failed, "{parts:?}");
    assert_eq!(parts[0]["type"], "text");
    assert_eq!(parts[1]["type"], "image");
    assert_eq!(parts[1]["mimeType"], "image/png");
    assert!(parts[1]["data"].as_str().unwrap().len() > 500);
    let made: Value = serde_json::from_str(parts[0]["text"].as_str().unwrap()).unwrap();
    let (parts, failed) = bench.call_parts(
        "edit_canvas",
        json!({ "detail": "full", "note": made["id"], "add_nodes": [node("c", "Three")], "render": true }),
    );
    assert!(!failed, "{parts:?}");
    assert_eq!(parts.len(), 2);
    assert_eq!(parts[1]["type"], "image");
}

#[test]
fn a_layout_too_big_to_run_is_refused_with_the_way_out() {
    let mut bench = Bench::new();
    let many: Vec<Value> = (0..601).map(|i| node(&format!("n{i}"), "Box")).collect();
    let err = bench.err(
        "create_canvas",
        json!({ "detail": "full", "title": "Huge", "canvas": { "nodes": many } }),
    );
    assert!(
        err.starts_with("layout: automatic layout takes at most 600 boxes and shapes and 3000 lines, and this would be 601 and 0; give x and y with layout \"manual\""),
        "{err}"
    );
    // Lines count too.
    let lines: Vec<Value> = (0..3001).map(|_| edge("a", "b")).collect();
    let err = bench.err(
        "create_canvas",
        json!({ "detail": "full", "title": "Tangled", "canvas": { "nodes": [node("a", "A"), node("b", "B")], "edges": lines } }),
    );
    assert!(err.contains("this would be 2 and 3001"), "{err}");
}

#[test]
fn a_locked_box_or_shape_stays_put_through_relayout_and_updates() {
    let mut bench = Bench::new();
    let (note, ids) = by_hand(&mut bench);
    let (a, shape) = (
        BoxId::parse_str(&ids["a"]).unwrap(),
        flumen_model::ShapeId::parse_str(&ids["s"]).unwrap(),
    );
    let now = bench.host.now;
    let locked = bench.host.library().edit(
        note,
        flumen_model::Selected::Nothing,
        flumen_model::Edit::LockObjects {
            objects: flumen_model::ObjectIds {
                boxes: vec![a],
                shapes: vec![shape],
                ..flumen_model::ObjectIds::default()
            },
            locked: true,
        },
        now,
    );
    assert!(locked.is_some());
    let shape_at = |bench: &mut Bench| {
        let doc = bench.host.library().document(note).unwrap();
        doc.shape(shape).unwrap().at()
    };
    let (before, shape_before) = (corners(&mut bench, note), shape_at(&mut bench));

    // Laid out again whole: the locked box and shape are pinned.
    let all: Vec<String> = ids.values().cloned().collect();
    let edited = bench.ok(
        "edit_canvas",
        json!({ "detail": "full", "note": note.to_string(), "relayout": all, "direction": "right" }),
    );
    assert_eq!(edited["overlaps"], json!([]), "{edited}");
    let after = corners(&mut bench, note);
    assert_eq!(after[&a], before[&a]);
    assert_eq!(shape_at(&mut bench), shape_before);
    let b = BoxId::parse_str(&ids["b"]).unwrap();
    assert_ne!(after[&b], before[&b], "the rest is laid out");
    let warnings = edited["warnings"].to_string();
    assert!(
        warnings.contains("is locked in Flumen, so it stayed where it is"),
        "{warnings}"
    );

    // An update that moves them leaves them too, and says so, while the
    // rest of the update applies.
    let edited = bench.ok(
        "edit_canvas",
        json!({ "detail": "full",
            "note": note.to_string(),
            "update_nodes": [{ "id": ids["a"], "x": 2000, "y": 2000, "color": "red" }],
            "update_shapes": [{ "id": ids["s"], "x": 2000 }]
        }),
    );
    assert_eq!(corners(&mut bench, note)[&a], before[&a]);
    assert_eq!(shape_at(&mut bench), shape_before);
    assert_eq!(edited["warnings"].as_array().unwrap().len(), 2, "{edited}");
    let read = bench.ok(
        "read",
        json!({ "detail": "full", "note": note.to_string() }),
    );
    let box_a = read["canvas"]["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["id"] == ids["a"].as_str())
        .unwrap()
        .clone();
    assert_eq!(box_a["color"], "red");
}

#[test]
fn a_new_background_alone_keeps_the_boxs_gradient() {
    let mut bench = Bench::new();
    let made = bench.ok(
        "create_canvas",
        json!({ "detail": "full",
            "title": "Gradient",
            "canvas": { "nodes": [{ "id": "a", "text": "Fade", "background": "teal", "gradient": { "to": "purple", "direction": "right" } }] }
        }),
    );
    let id = ids(&made)["a"].clone();
    let note = made["id"].clone();
    let background = |bench: &mut Bench| {
        let read = bench.ok("read", json!({ "detail": "full", "note": note }));
        let node = &read["canvas"]["nodes"][0];
        (node["background"].clone(), node["gradient"].clone())
    };
    bench.ok(
        "edit_canvas",
        json!({ "detail": "full", "note": note, "update_nodes": [{ "id": id, "background": "green" }] }),
    );
    assert_eq!(
        background(&mut bench),
        (
            json!("green"),
            json!({ "to": "purple", "direction": "right" })
        )
    );
    // gradient: null takes it off.
    bench.ok(
        "edit_canvas",
        json!({ "detail": "full", "note": note, "update_nodes": [{ "id": id, "background": "blue", "gradient": null }] }),
    );
    assert_eq!(background(&mut bench), (json!("blue"), Value::Null));
}

#[test]
fn a_box_keeps_the_height_it_is_given_as_a_read_gives_it_back() {
    let mut bench = Bench::new();
    let made = bench.ok(
        "create_canvas",
        json!({ "detail": "full",
            "title": "Tall",
            "canvas": { "nodes": [{ "id": "a", "text": "Short", "x": 0, "y": 0, "height": 200 }] }
        }),
    );
    let id = ids(&made)["a"].clone();
    let note = made["id"].clone();
    let height = |bench: &mut Bench| {
        let read = bench.ok("read", json!({ "detail": "full", "note": note }));
        read["canvas"]["nodes"][0]["height"].as_i64().unwrap()
    };
    assert_eq!(
        height(&mut bench),
        200,
        "its frame is as tall as it was given"
    );
    bench.ok(
        "edit_canvas",
        json!({ "detail": "full", "note": note, "update_nodes": [{ "id": id, "height": 320 }] }),
    );
    assert_eq!(height(&mut bench), 320);
    // A height a read gave, sent back, changes nothing.
    bench.ok(
        "edit_canvas",
        json!({ "detail": "full", "note": note, "update_nodes": [{ "id": id, "height": 320 }] }),
    );
    assert_eq!(height(&mut bench), 320);
    // null lets its text set it again.
    bench.ok(
        "edit_canvas",
        json!({ "detail": "full", "note": note, "update_nodes": [{ "id": id, "height": null }] }),
    );
    assert!(height(&mut bench) < 100, "one line of text");
    let err = bench.err(
        "edit_canvas",
        json!({ "detail": "full", "note": note, "update_nodes": [{ "id": id, "height": -5 }] }),
    );
    assert!(err.contains("height"), "{err}");
}

#[test]
fn a_read_height_sent_back_leaves_a_box_free_to_shrink() {
    let mut bench = Bench::new();
    let made = bench.ok(
        "create_canvas",
        json!({ "detail": "full",
            "title": "Copied back",
            "canvas": { "nodes": [{ "id": "a", "text": "## Plan\nOne line\nTwo lines\nThree lines", "x": 0, "y": 0 }] }
        }),
    );
    let id = ids(&made)["a"].clone();
    let note = made["id"].clone();
    let height = |bench: &mut Bench| {
        let read = bench.ok("read", json!({ "detail": "full", "note": note }));
        read["canvas"]["nodes"][0]["height"].as_i64().unwrap()
    };
    let tall = height(&mut bench);
    // A node copied back with its read height, rounded up as a read gives it.
    bench.ok(
        "edit_canvas",
        json!({ "detail": "full", "note": note, "update_nodes": [{ "id": id, "height": tall }] }),
    );
    assert_eq!(height(&mut bench), tall, "nothing changed");
    // The same height with shorter text: the box keeps no least height.
    bench.ok(
        "edit_canvas",
        json!({ "detail": "full", "note": note, "update_nodes": [{ "id": id, "text": "Short", "height": tall }] }),
    );
    assert!(
        height(&mut bench) < tall / 2,
        "the box shrank to its one line"
    );
    // A height a box with no least height never had sets one.
    bench.ok(
        "edit_canvas",
        json!({ "detail": "full", "note": note, "update_nodes": [{ "id": id, "height": tall + 40 }] }),
    );
    assert_eq!(height(&mut bench), tall + 40);
}

/// From the review of #95: calls that must move nothing they don't name.
#[test]
fn an_empty_list_an_id_in_capitals_and_a_named_frame_move_nothing_unasked() {
    let mut bench = Bench::new();
    let (note, ids) = by_hand(&mut bench);
    let before = corners(&mut bench, note);

    // An empty pinned list asks for nothing; with an add, only the add is
    // placed.
    let err = bench.err(
        "edit_canvas",
        json!({ "detail": "full", "note": note.to_string(), "pinned": [] }),
    );
    assert!(err.starts_with("nothing to change"), "{err}");
    bench.ok(
        "edit_canvas",
        json!({ "detail": "full", "note": note.to_string(), "pinned": [], "relayout": [], "add_nodes": [node("z", "New")] }),
    );
    let after = corners(&mut bench, note);
    for (id, at) in &before {
        assert_eq!(
            after[id], *at,
            "an empty list laid out a box placed by hand"
        );
    }

    // An update's id in capitals is the same box: its place is kept
    // through a relayout, and its below is followed.
    let all: Vec<String> = ids.values().cloned().collect();
    let a = BoxId::parse_str(&ids["a"]).unwrap();
    bench.ok(
        "edit_canvas",
        json!({ "detail": "full",
            "note": note.to_string(),
            "relayout": all,
            "update_nodes": [{ "id": ids["a"].to_uppercase(), "x": 5000, "y": 5000 }]
        }),
    );
    assert_eq!(corners(&mut bench, note)[&a], [5000., 5000.]);
    let c = BoxId::parse_str(&ids["c"]).unwrap();
    bench.ok(
        "edit_canvas",
        json!({ "detail": "full",
            "note": note.to_string(),
            "update_nodes": [{ "id": ids["c"].to_uppercase(), "below": ids["a"] }]
        }),
    );
    let after = corners(&mut bench, note);
    assert!(
        (after[&c][0] - 5000.).abs() < 1. && after[&c][1] > 5000.,
        "{:?}",
        after[&c]
    );

    // A frame named in relayout stays with what it holds, and says so.
    let made = bench.ok(
        "create_canvas",
        json!({ "detail": "full",
            "title": "Framed",
            "canvas": {
                "nodes": [{ "id": "in", "text": "Inside", "x": 40, "y": 60 }],
                "shapes": [{ "id": "f", "kind": "frame", "x": 0, "y": 0, "width": 500, "height": 300, "title": "Area" }]
            }
        }),
    );
    let frame = ids_of_frame(&made);
    let edited = bench.ok(
        "edit_canvas",
        json!({ "detail": "full", "note": made["id"], "relayout": [frame] }),
    );
    assert!(
        edited["warnings"]
            .to_string()
            .contains("is a frame, so it stayed where it is"),
        "{edited}"
    );
    let read = bench.ok("read", json!({ "detail": "full", "note": made["id"] }));
    let shape = &read["canvas"]["shapes"][0];
    assert_eq!((&shape["x"], &shape["y"]), (&json!(0), &json!(0)));
}

fn ids_of_frame(made: &Value) -> String {
    made["shapes"][0]["id"].as_str().unwrap().to_owned()
}

// Crossings: diagrams with a label on every line, laid out in each of the
// four directions through `create_canvas`, as an agent would make them.

/// A line with a label. An end written `*key` is a shape.
fn named(from: &str, to: &str, label: &str) -> Value {
    let end = |key: &str, id: &str| match id.strip_prefix('*') {
        Some(shape) => (format!("{key}Shape"), shape.to_owned()),
        None => (format!("{key}Node"), id.to_owned()),
    };
    let (from_key, from) = end("from", from);
    let (to_key, to) = end("to", to);
    let mut line = json!({ from_key: from, to_key: to });
    if !label.is_empty() {
        line["label"] = json!(label);
    }
    line
}

/// The 12-box architecture with a cycle, every line labelled.
fn architecture() -> Value {
    let boxes = [
        ("client", "## Client\nThe desktop app"),
        ("gateway", "## Gateway\nChecks every request"),
        ("auth", "## Auth\nSign-in and tokens"),
        ("api", "## API\nThe main service"),
        ("cache", "## Cache\nHot reads"),
        ("db", "## Database\nPostgres"),
        ("queue", "## Queue\nJobs waiting"),
        ("worker", "## Worker\nRuns jobs\nRetries on failure"),
        ("search", "## Search\nFull text"),
        ("index", "## Index\nBuilt by workers"),
        ("metrics", "## Metrics\nCounts and timings"),
        ("alerts", "## Alerts\nPages someone"),
    ];
    let lines = [
        ("client", "gateway", "requests"),
        ("gateway", "auth", "checks"),
        ("gateway", "api", "calls"),
        ("api", "cache", "reads"),
        ("api", "db", "writes"),
        ("api", "queue", "jobs"),
        ("queue", "worker", "takes"),
        ("worker", "db", "results"),
        ("worker", "index", "builds"),
        ("api", "search", "queries"),
        ("search", "index", "looks up"),
        ("worker", "metrics", "counts"),
        ("metrics", "alerts", "pages"),
        ("worker", "api", "retry"),
    ];
    json!({
        "nodes": boxes.iter().map(|(k, t)| node(k, t)).collect::<Vec<_>>(),
        "edges": lines.iter().map(|(a, b, l)| named(a, b, l)).collect::<Vec<_>>(),
    })
}

/// An order flow: six boxes, four shapes (two of them decisions), and a
/// line that loops back.
fn order_flow() -> Value {
    json!({
        "nodes": [
            node("cart", "## Cart\nItems picked"),
            node("checkout", "## Checkout\nAddress and delivery"),
            node("payment", "## Payment\nCard or invoice"),
            node("pack", "## Pack\nIn the warehouse"),
            node("ship", "## Ship\nHanded to the carrier"),
            node("waitlist", "## Waitlist\nTold when it is back"),
        ],
        "shapes": [
            { "id": "start", "kind": "ellipse", "label": "Start" },
            { "id": "stock", "kind": "diamond", "label": "In stock?", "width": 220 },
            { "id": "paid", "kind": "diamond", "label": "Paid?", "width": 200 },
            { "id": "done", "kind": "ellipse", "label": "Done" },
        ],
        "edges": [
            named("*start", "cart", ""),
            named("cart", "*stock", "checks"),
            named("*stock", "checkout", "yes"),
            named("*stock", "waitlist", "no"),
            named("checkout", "payment", "pays"),
            named("payment", "*paid", ""),
            named("*paid", "pack", "yes"),
            named("*paid", "checkout", "try again"),
            named("pack", "ship", "label printed"),
            named("ship", "*done", ""),
        ],
    })
}

/// A publishing pipeline with three notes placed below its steps.
fn pipeline() -> Value {
    json!({
        "nodes": [
            node("draft", "## Draft\nWritten in Flumen"),
            node("review", "## Review\nTwo readers"),
            node("edit", "## Edit\nFix what they found"),
            node("publish", "## Publish\nTo the site"),
            node("share", "## Share\nNewsletter and feed"),
            { "id": "n1", "text": "Readers get three days", "below": "review" },
            { "id": "n2", "text": "Images are resized here", "below": "publish" },
            { "id": "n3", "text": "Sent on Tuesdays", "below": "share" },
        ],
        "edges": [
            named("draft", "review", "sent"),
            named("review", "edit", "notes"),
            named("edit", "review", "again"),
            named("edit", "publish", "approved"),
            named("publish", "share", "link"),
        ],
    })
}

/// The module's own architecture: two clients, a gateway, four services,
/// a queue, and a worker that writes back to orders.
fn services() -> Value {
    let keys = [
        "web", "mobile", "gateway", "auth", "users", "orders", "payments", "queue", "worker", "db",
        "cache", "email",
    ];
    let lines = [
        ("web", "gateway", "https"),
        ("mobile", "gateway", "https"),
        ("gateway", "auth", "who"),
        ("gateway", "users", "profile"),
        ("gateway", "orders", "buy"),
        ("gateway", "payments", "pay"),
        ("auth", "cache", "sessions"),
        ("users", "db", "rows"),
        ("orders", "db", "rows"),
        ("orders", "queue", "placed"),
        ("queue", "worker", "next"),
        ("worker", "orders", "status"),
        ("worker", "email", "receipt"),
        ("payments", "queue", "paid"),
        ("auth", "users", "lookup"),
    ];
    json!({
        "nodes": keys.iter().map(|k| node(k, &format!("## {k}\nA service"))).collect::<Vec<_>>(),
        "edges": lines.iter().map(|(a, b, l)| named(a, b, l)).collect::<Vec<_>>(),
    })
}

/// A state machine: lines both ways between states, and long lines back.
fn states() -> Value {
    let keys = ["idle", "loading", "ready", "failed", "editing", "saving"];
    let lines = [
        ("idle", "loading", "open"),
        ("loading", "ready", "loaded"),
        ("loading", "failed", "error"),
        ("failed", "loading", "retry"),
        ("ready", "editing", "type"),
        ("editing", "saving", "save"),
        ("saving", "ready", "saved"),
        ("saving", "failed", "error"),
        ("ready", "idle", "close"),
    ];
    json!({
        "nodes": keys.iter().map(|k| node(k, &format!("## {k}"))).collect::<Vec<_>>(),
        "edges": lines.iter().map(|(a, b, l)| named(a, b, l)).collect::<Vec<_>>(),
    })
}

/// A line that skips three layers, beside the chain it skips.
fn long_line() -> Value {
    let keys = ["start", "one", "two", "three", "end", "side"];
    let lines = [
        ("start", "one", "first"),
        ("one", "two", "then"),
        ("two", "three", "then"),
        ("three", "end", "last"),
        ("start", "end", "skip all"),
        ("one", "side", "aside"),
        ("side", "end", "back in"),
    ];
    json!({
        "nodes": keys.iter().map(|k| node(k, &format!("## {k}\nA step"))).collect::<Vec<_>>(),
        "edges": lines.iter().map(|(a, b, l)| named(a, b, l)).collect::<Vec<_>>(),
    })
}

/// Lays `canvas` out in each direction, and gives each one's crossings
/// that aren't minor, and how many are. With `FLUMEN_LAYOUT_PNG` set to a
/// folder, each picture is written there to look at.
fn crossings_each_way(name: &str, canvas: &Value) -> Vec<(String, Vec<Value>, usize)> {
    use base64::Engine;
    let mut bench = Bench::new();
    let folder = std::env::var_os("FLUMEN_LAYOUT_PNG").map(std::path::PathBuf::from);
    let mut out = Vec::new();
    for direction in ["down", "right", "up", "left"] {
        let (parts, failed) = bench.call_parts(
            "create_canvas",
            json!({ "detail": "full",
                "title": format!("{name} {direction}"),
                "direction": direction,
                "render": folder.is_some(),
                "canvas": canvas,
            }),
        );
        assert!(!failed, "{name} {direction}: {parts:?}");
        let made: Value = serde_json::from_str(parts[0]["text"].as_str().unwrap()).unwrap();
        if let (Some(folder), Some(picture)) = (&folder, parts.get(1)) {
            let png = base64::engine::general_purpose::STANDARD
                .decode(picture["data"].as_str().unwrap())
                .unwrap();
            std::fs::create_dir_all(folder).unwrap();
            std::fs::write(folder.join(format!("{name}-{direction}.png")), png).unwrap();
        }
        assert_eq!(made["overlaps"], json!([]), "{name} {direction}");
        assert_eq!(made["hidden"], json!([]), "{name} {direction}");
        let all = made["crossings"].as_array().unwrap();
        let major: Vec<Value> = all
            .iter()
            .filter(|c| c["minor"] != json!(true))
            .cloned()
            .collect();
        let minor = all.len() - major.len();
        eprintln!(
            "CROSSINGS {name} {direction}: {} major, {minor} minor",
            major.len()
        );
        for c in all {
            eprintln!(
                "    {}{} / {}: {}",
                if c["minor"] == json!(true) {
                    "(minor) "
                } else {
                    ""
                },
                c["edge_name"].as_str().unwrap_or("-"),
                c["other_edge_name"]
                    .as_str()
                    .or(c["node_name"].as_str())
                    .or(c["shape_name"].as_str())
                    .unwrap_or("-"),
                c["problem"].as_str().unwrap_or("")
            );
        }
        out.push((format!("{name} {direction}"), major, minor));
    }
    out
}

/// Checks `canvas` has no crossing that isn't minor in any direction, and
/// gives how many minor ones the four have in all.
fn no_major_any_way(name: &str, canvas: &Value) -> usize {
    let found = crossings_each_way(name, canvas);
    let bad: Vec<String> = found
        .iter()
        .filter(|(_, major, _)| !major.is_empty())
        .map(|(which, major, _)| format!("{which}: {}", json!(major)))
        .collect();
    assert!(bad.is_empty(), "major crossings:\n{}", bad.join("\n"));
    found.iter().map(|(_, _, minor)| *minor).sum()
}

// The minor crossings allowed below are over all four directions: pairs of
// lines that cross, where the diagram has no drawing without them or the
// layout didn't find it.

#[test]
fn the_labelled_architecture_has_no_major_crossing_in_any_direction() {
    let minor = no_major_any_way("architecture", &architecture());
    assert!(minor <= 2, "{minor} minor crossings");
}

#[test]
fn an_order_flow_with_decisions_and_a_loop_back_has_no_major_crossing() {
    let minor = no_major_any_way("order-flow", &order_flow());
    assert!(minor <= 1, "{minor} minor crossings");
}

#[test]
fn a_pipeline_with_notes_below_has_no_major_crossing() {
    let minor = no_major_any_way("pipeline", &pipeline());
    assert!(minor <= 1, "{minor} minor crossings");
}

#[test]
fn labelled_services_states_and_a_long_line_have_no_major_crossing() {
    let minor = no_major_any_way("services", &services());
    assert!(minor <= 1, "services: {minor} minor crossings");
    let minor = no_major_any_way("states", &states());
    assert!(minor <= 3, "states: {minor} minor crossings");
    let minor = no_major_any_way("long-line", &long_line());
    assert!(minor <= 1, "long-line: {minor} minor crossings");
}

/// The crossings of a reply that aren't minor.
fn major_of(reply: &Value) -> Vec<Value> {
    reply["crossings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["minor"] != json!(true))
        .cloned()
        .collect()
}

#[test]
fn the_labelled_architecture_laid_out_again_and_added_to_stays_clear() {
    let mut bench = Bench::new();
    let made = bench.ok(
        "create_canvas",
        json!({ "detail": "full", "title": "Architecture", "canvas": architecture() }),
    );
    assert_eq!(major_of(&made), Vec::<Value>::new());
    let note = note_of(&made);
    let ids = ids(&made);
    // The whole drawing again, to the right.
    let all: Vec<&String> = ids.values().collect();
    let again = bench.ok(
        "edit_canvas",
        json!({ "detail": "full", "note": made["id"], "relayout": all, "direction": "right" }),
    );
    assert_eq!(again["overlaps"], json!([]), "{again}");
    assert_eq!(major_of(&again), Vec::<Value>::new());
    // A box added with a line to the client: nothing else moves, and the
    // lines that stay are kept clear.
    let before = corners(&mut bench, note);
    let added = bench.ok(
        "edit_canvas",
        json!({ "detail": "full",
            "note": made["id"],
            "add_nodes": [node("cdn", "## CDN\nStatic files")],
            "add_edges": [{ "fromNode": "cdn", "toNode": ids["client"], "label": "assets" }],
        }),
    );
    assert_eq!(added["overlaps"], json!([]), "{added}");
    assert_eq!(major_of(&added), Vec::<Value>::new());
    let after = corners(&mut bench, note);
    for (id, at) in &before {
        assert_eq!(after[id], *at, "a box that was there moved");
    }
    // Only three of the twelve laid out again, the rest pinned.
    let some: Vec<&String> = ["queue", "worker", "metrics"]
        .iter()
        .map(|k| &ids[*k])
        .collect();
    let before = corners(&mut bench, note);
    let partly = bench.ok(
        "edit_canvas",
        json!({ "detail": "full", "note": made["id"], "relayout": some }),
    );
    assert_eq!(partly["overlaps"], json!([]), "{partly}");
    let after = corners(&mut bench, note);
    let moved: Vec<BoxId> = some
        .iter()
        .map(|id| BoxId::parse_str(id).unwrap())
        .collect();
    for (id, at) in &before {
        if !moved.contains(id) {
            assert_eq!(after[id], *at, "a pinned box moved");
        }
    }
}

#[test]
fn the_same_labelled_call_is_laid_out_the_same_way_twice() {
    let mut bench = Bench::new();
    let mut places = Vec::new();
    for title in ["One", "Two"] {
        let made = bench.ok(
            "create_canvas",
            json!({ "detail": "full", "title": title, "direction": "right", "canvas": architecture() }),
        );
        let mut at: Vec<(String, [i64; 4])> = rects(&made).into_iter().collect();
        at.sort();
        let read = bench.ok("read", json!({ "detail": "full", "note": made["id"] }));
        let sides: Vec<(Value, Value)> = read["canvas"]["edges"]
            .as_array()
            .unwrap()
            .iter()
            .map(|line| (line["fromSide"].clone(), line["toSide"].clone()))
            .collect();
        places.push((at, sides));
    }
    assert_eq!(places[0], places[1]);
}

#[test]
fn a_box_added_to_a_note_with_many_lines_changes_no_line_that_stays() {
    // More lines than the layout checks against each other: the ones that
    // stay are left out of the layout, and must come through untouched.
    let mut bench = Bench::new();
    let count = 110;
    let nodes: Vec<Value> = (0..count)
        .map(|i| {
            json!({
                "id": format!("n{i}"),
                "text": format!("Box {i}"),
                "x": (i % 10) * 440,
                "y": (i / 10) * 300,
            })
        })
        .collect();
    let mut edges: Vec<Value> = (1..count)
        .map(|i| json!({ "fromNode": format!("n{}", i - 1), "toNode": format!("n{i}"), "label": "next" }))
        .collect();
    for i in 0..count - 10 {
        edges.push(json!({
            "fromNode": format!("n{i}"),
            "toNode": format!("n{}", i + 10),
            "fromSide": "bottom",
            "toSide": "top",
        }));
    }
    assert!(edges.len() > flumen_model::CHECKED_LINES);
    let made = bench.ok(
        "create_canvas",
        json!({ "detail": "full", "title": "Grid", "canvas": { "nodes": nodes, "edges": edges } }),
    );
    let note = note_of(&made);
    let ids = ids(&made);
    let sides = |bench: &mut Bench| -> HashMap<String, (Value, Value)> {
        let read = bench.ok("read", json!({ "detail": "full", "note": made["id"] }));
        read["canvas"]["edges"]
            .as_array()
            .unwrap()
            .iter()
            .map(|line| {
                (
                    line["id"].as_str().unwrap().to_owned(),
                    (line["fromSide"].clone(), line["toSide"].clone()),
                )
            })
            .collect()
    };
    let (corners_before, sides_before) = (corners(&mut bench, note), sides(&mut bench));
    let added = bench.ok(
        "edit_canvas",
        json!({ "detail": "full",
            "note": made["id"],
            "add_nodes": [node("extra", "## Extra\nAdded later")],
            "add_edges": [{ "fromNode": ids["n0"], "toNode": "extra", "label": "also" }],
        }),
    );
    assert_eq!(added["overlaps"], json!([]), "{added}");
    let (corners_after, sides_after) = (corners(&mut bench, note), sides(&mut bench));
    for (id, at) in &corners_before {
        assert_eq!(corners_after[id], *at, "a box that was there moved");
    }
    assert_eq!(sides_after.len(), sides_before.len() + 1);
    for (id, was) in &sides_before {
        assert_eq!(&sides_after[id], was, "a line that stayed changed sides");
    }
}

// Round 2 of M31's testers: three agents drew the same architecture from
// the user's words, and in every direction the line from the HTTP API to
// the search index ran through the auth service's box.

/// The Orbit architecture as the tester's agent drew it by command: twelve
/// boxes and fourteen labelled lines, no places.
fn orbit_by_command() -> Value {
    let boxes = [
        ("cli", "## CLI\nCommand-line tool"),
        ("web", "## Web viewer\nBrowser UI"),
        ("api", "## HTTP API\nServes the viewer"),
        ("auth", "## Auth service\nChecks API requests"),
        ("sync", "## Sync engine\nCore of the app"),
        ("store", "## SQLite store\nDurable records"),
        ("changelog", "## Change log\nOrdered record of changes"),
        ("queue", "## Job queue\nPending work"),
        ("worker", "## Worker\nRuns jobs"),
        ("bus", "## Event bus\nPublished events"),
        ("search", "## Search index\nBuilt from changes"),
        ("metrics", "## Metrics service\nListens to events"),
    ];
    let lines = [
        ("cli", "sync", "commands"),
        ("web", "api", "HTTP requests"),
        ("api", "auth", "checks each request"),
        ("api", "sync", "calls"),
        ("api", "search", "queries"),
        ("sync", "store", "writes records"),
        ("sync", "changelog", "appends changes"),
        ("sync", "queue", "pushes jobs"),
        ("sync", "bus", "sends events"),
        ("queue", "worker", "takes jobs"),
        ("worker", "store", "writes records"),
        ("worker", "queue", "retries failed jobs"),
        ("changelog", "search", "feeds index"),
        ("bus", "metrics", "event stream"),
    ];
    json!({
        "nodes": boxes.iter().map(|(k, t)| node(k, t)).collect::<Vec<_>>(),
        "edges": lines.iter().map(|(a, b, l)| named(a, b, l)).collect::<Vec<_>>(),
    })
}

/// The same architecture as the tester's agent drew it over MCP: the
/// boxes in another order, other words.
fn orbit_by_mcp() -> Value {
    let boxes = [
        ("cli", "## CLI\nCommand-line tool"),
        ("viewer", "## Web viewer\nBrowser UI"),
        ("api", "## HTTP API\nServes the viewer's requests"),
        ("auth", "## Auth service\nChecks each API request"),
        ("sync", "## Sync engine\nRuns syncs"),
        ("store", "## SQLite store\nNotes on disk"),
        ("changelog", "## Change log\nOrdered record of changes"),
        ("queue", "## Job queue\nHolds pending jobs"),
        ("bus", "## Event bus\nCarries sync events"),
        ("worker", "## Worker\nRuns jobs"),
        ("search", "## Search index\nBuilt from the change log"),
        ("metrics", "## Metrics service\nCounts sync events"),
    ];
    let lines = [
        ("cli", "sync", "sync commands"),
        ("viewer", "api", "reads over HTTP"),
        ("api", "auth", "checks each request"),
        ("api", "sync", "calls"),
        ("api", "search", "queries"),
        ("sync", "store", "writes notes"),
        ("sync", "changelog", "appends changes"),
        ("sync", "queue", "pushes jobs"),
        ("sync", "bus", "sends events"),
        ("queue", "worker", "delivers jobs"),
        ("worker", "store", "writes results"),
        ("worker", "queue", "requeues failed jobs"),
        ("changelog", "search", "builds index from"),
        ("bus", "metrics", "events"),
    ];
    json!({
        "nodes": boxes.iter().map(|(k, t)| node(k, t)).collect::<Vec<_>>(),
        "edges": lines.iter().map(|(a, b, l)| named(a, b, l)).collect::<Vec<_>>(),
    })
}

/// The same architecture as a third tester's agent drew it: the search
/// index listed before the stores.
fn orbit_third() -> Value {
    let boxes = [
        ("cli", "## CLI\nCommand-line client"),
        ("web", "## Web viewer\nBrowser UI"),
        ("api", "## HTTP API\nServes the web viewer"),
        ("auth", "## Auth service\nChecks API requests"),
        ("sync", "## Sync engine\nCore of Orbit"),
        ("search", "## Search index\nBuilt from the change log"),
        ("store", "## SQLite store\nData on disk"),
        ("log", "## Change log\nOrdered changes"),
        ("queue", "## Job queue\nPending jobs"),
        ("bus", "## Event bus\nSync events"),
        ("worker", "## Worker\nRuns queued jobs"),
        ("metrics", "## Metrics service\nListens to events"),
    ];
    let lines = [
        ("cli", "sync", "commands"),
        ("web", "api", "read requests"),
        ("api", "auth", "auth checks"),
        ("api", "sync", "sync calls"),
        ("api", "search", "search queries"),
        ("sync", "store", "record writes"),
        ("sync", "log", "change entries"),
        ("sync", "queue", "jobs"),
        ("sync", "bus", "events"),
        ("queue", "worker", "jobs"),
        ("worker", "store", "job results"),
        ("worker", "queue", "failed-job retries"),
        ("log", "search", "changes to index"),
        ("bus", "metrics", "events"),
    ];
    json!({
        "nodes": boxes.iter().map(|(k, t)| node(k, t)).collect::<Vec<_>>(),
        "edges": lines.iter().map(|(a, b, l)| named(a, b, l)).collect::<Vec<_>>(),
    })
}

/// `canvas` with no label on any line.
fn unlabelled(mut canvas: Value) -> Value {
    for line in canvas["edges"].as_array_mut().unwrap() {
        line.as_object_mut().unwrap().remove("label");
    }
    canvas
}

/// `canvas` with the auth service's line turned round: auth checks the
/// API, as the user said it, instead of the API asking auth.
fn auth_turned(mut canvas: Value) -> Value {
    for line in canvas["edges"].as_array_mut().unwrap() {
        if line["toNode"] == "auth" {
            line["toNode"] = json!("api");
            line["fromNode"] = json!("auth");
        }
    }
    canvas
}

/// `canvas` with a thirteenth box, joined by two more lines.
fn with_a_cache(mut canvas: Value) -> Value {
    canvas["nodes"]
        .as_array_mut()
        .unwrap()
        .push(node("cache", "## Cache\nHot reads"));
    let lines = canvas["edges"].as_array_mut().unwrap();
    lines.push(named("api", "cache", "reads"));
    lines.push(named("cache", "store", "fills from"));
    canvas
}

#[test]
fn the_orbit_architecture_keeps_every_line_out_of_the_boxes_it_passes() {
    let mut bad = Vec::new();
    for (name, canvas) in [
        ("orbit-command", orbit_by_command()),
        ("orbit-mcp", orbit_by_mcp()),
        ("orbit-third", orbit_third()),
    ] {
        let variants = [
            (name.to_owned(), canvas.clone()),
            (format!("{name}-bare"), unlabelled(canvas.clone())),
            (format!("{name}-turned"), auth_turned(canvas.clone())),
            (
                format!("{name}-turned-bare"),
                unlabelled(auth_turned(canvas.clone())),
            ),
            (format!("{name}-cache"), with_a_cache(canvas.clone())),
            (
                format!("{name}-cache-turned"),
                with_a_cache(auth_turned(canvas)),
            ),
        ];
        for (name, canvas) in variants {
            for (which, major, _) in crossings_each_way(&name, &canvas) {
                if !major.is_empty() {
                    bad.push(format!("{which}: {}", json!(major)));
                }
            }
        }
    }
    assert!(bad.is_empty(), "major crossings:\n{}", bad.join("\n"));
}

/// The rulebook's first remedy for a crossing is to lay the drawing out
/// again in another direction, which has to work on these too.
#[test]
fn the_orbit_architecture_laid_out_again_in_each_direction_stays_clear() {
    for (name, canvas) in [
        ("orbit-command", orbit_by_command()),
        ("orbit-mcp", orbit_by_mcp()),
        ("orbit-third", orbit_third()),
    ] {
        let mut bench = Bench::new();
        let made = bench.ok(
            "create_canvas",
            json!({ "detail": "full", "title": name, "direction": "down", "canvas": canvas }),
        );
        assert_eq!(major_of(&made), Vec::<Value>::new(), "{name}");
        let note = note_of(&made);
        let ids = ids(&made);
        let all: Vec<&String> = ids.values().collect();
        for direction in ["right", "down", "left", "up"] {
            let again = bench.ok(
                "edit_canvas",
                json!({ "detail": "full", "note": made["id"], "relayout": all, "direction": direction }),
            );
            assert_eq!(again["overlaps"], json!([]), "{name} {direction}: {again}");
            assert_eq!(major_of(&again), Vec::<Value>::new(), "{name} {direction}");
            assert_eq!(corners(&mut bench, note).len(), 12, "{name} {direction}");
        }
        // The same call again gives the same drawing.
        let twice = bench.ok(
            "create_canvas",
            json!({ "detail": "full", "title": format!("{name} again"), "direction": "down", "canvas": canvas }),
        );
        let mut first: Vec<(String, [i64; 4])> = rects(&made).into_iter().collect();
        let mut second: Vec<(String, [i64; 4])> = rects(&twice).into_iter().collect();
        first.sort();
        second.sort();
        assert_eq!(first, second, "{name}");
    }
}

#[test]
fn cards_are_sized_so_the_layout_places_them_apart() {
    let mut bench = Bench::new();
    let made = bench.ok(
        "create_canvas",
        json!({ "detail": "full",
            "title": "With cards",
            "canvas": {
                "nodes": [
                    node("a", "Start"),
                    { "id": "plan", "note": "Projects/Flumen/Plans/Sync plan" },
                    { "id": "docs", "url": "example.com/docs", "title": "Docs" },
                    node("b", "End")
                ],
                "edges": [edge("a", "plan"), edge("plan", "docs"), edge("docs", "b")]
            }
        }),
    );
    let r = rects(&made);
    no_two_meet(&r);
    assert_eq!(made["overlaps"], json!([]), "{made}");
    let height = |key: &str| r[key][3] - r[key][1];
    assert!(
        height("plan") >= flumen_model::NOTE_CARD_SIZE[1] as i64,
        "a note card keeps room for its note: {made}"
    );
    assert!(
        height("docs") > height("b"),
        "a link card's address takes a row: {made}"
    );
    let nodes = made["nodes"].as_array().unwrap();
    let docs = nodes.iter().find(|n| n["key"] == "docs").unwrap();
    assert_eq!(
        (docs["url"].clone(), docs["title"].clone()),
        (json!("https://example.com/docs"), json!("Docs"))
    );
}

#[test]
fn an_update_keeps_what_it_leaves_out_of_a_link_card() {
    let mut bench = Bench::new();
    let made = bench.ok(
        "create_canvas",
        json!({ "detail": "full",
            "title": "Links",
            "canvas": { "nodes": [
                { "id": "docs", "url": "example.com/docs", "title": "Docs" },
                { "id": "plan", "note": "Projects/Flumen/Plans/Sync plan" }
            ] }
        }),
    );
    let card = |reply: &Value| -> (Value, Value) {
        let nodes = reply["canvas"]["nodes"].as_array().unwrap();
        let docs = nodes.iter().find(|n| n["url"].is_string()).unwrap();
        (docs["url"].clone(), docs["title"].clone())
    };
    let note = made["id"].clone();
    bench.ok(
        "edit_canvas",
        json!({ "note": note, "update_nodes": [{ "id": "docs", "url": "example.com/guide" }] }),
    );
    let read = bench.ok("read", json!({ "note": note, "detail": "full" }));
    assert_eq!(
        card(&read),
        (json!("https://example.com/guide"), json!("Docs")),
        "a new address keeps the title"
    );
    bench.ok(
        "edit_canvas",
        json!({ "note": note, "update_nodes": [{ "id": "docs", "title": "Guide" }] }),
    );
    let read = bench.ok("read", json!({ "note": note, "detail": "full" }));
    assert_eq!(
        card(&read),
        (json!("https://example.com/guide"), json!("Guide")),
        "a new title keeps the address"
    );
    let err = bench.err(
        "edit_canvas",
        json!({ "note": note, "update_nodes": [{ "id": "plan", "title": "Nope" }] }),
    );
    assert!(err.contains("url and title are for link cards"), "{err}");
}
