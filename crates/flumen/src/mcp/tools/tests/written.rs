//! What a call gives comes out as it was given: no panic on an empty list,
//! a list sent as JSON text read as a list, Log lines that keep the
//! user's text and the tool's own words literal, plan steps and decision
//! fields that keep their state and can't add structure, and no argument
//! dropped without a word.

use flumen_model::SpaceId;
use serde_json::json;

use super::super::Host as _;
use super::Bench;

fn in_focus() -> Bench {
    let mut bench = Bench::new();
    bench.work_in("Flumen");
    bench
}

fn id_at(bench: &mut Bench, path: &str) -> SpaceId {
    let read = bench.ok("read", json!({ "note": path }));
    SpaceId::parse_str(read["id"].as_str().unwrap()).unwrap()
}

fn markdown(bench: &mut Bench, note: &str) -> String {
    bench.ok("read", json!({ "note": note }))["markdown"]
        .as_str()
        .unwrap()
        .to_owned()
}

/// The text of each block of a page, as stored.
fn block_texts(bench: &mut Bench, path: &str) -> Vec<String> {
    let id = id_at(bench, path);
    bench.host.lib(|lib| {
        lib.document(id)
            .unwrap()
            .iter()
            .map(|(block, _)| block.text().to_owned())
            .collect()
    })
}

/// The kinds of a page's blocks, as their debug names.
fn block_kinds(bench: &mut Bench, path: &str) -> Vec<String> {
    let id = id_at(bench, path);
    bench.host.lib(|lib| {
        lib.document(id)
            .unwrap()
            .iter()
            .map(|(block, _)| format!("{:?}", block.kind()))
            .collect()
    })
}

#[test]
fn read_refuses_an_empty_note_list_instead_of_panicking() {
    let mut bench = in_focus();
    for args in [
        json!({ "note": [], "render": true }),
        json!({ "note": [], "image": "1" }),
        json!({ "note": [] }),
        json!({ "note": " , ", "render": true }),
        json!({ "note": "[]" }),
    ] {
        let err = bench.err("read", args.clone());
        // The schema check or the tool says so, by the field.
        assert!(err.starts_with("note"), "{args}: {err}");
    }
    let err = bench.err("read", json!({ "note": " , " }));
    assert!(err.contains("flumen read note='["), "{err}");
    // The full schema, which every call is checked against; the short list
    // leaves limits to the descriptions.
    let tools = bench.request("tools/list", json!({ "detail": "full" }));
    let read = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == "read")
        .unwrap()
        .clone();
    assert_eq!(read["inputSchema"]["properties"]["note"]["minItems"], 1);
}

#[test]
fn read_takes_a_list_sent_as_json_text() {
    let mut bench = in_focus();
    let both = bench.ok(
        "read",
        json!({ "note": "[\"Projects/Flumen/Roadmap\", \"Projects/Flumen/Plans/Sync plan\"]" }),
    );
    let paths: Vec<&str> = both["notes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|note| note["path"].as_str().unwrap())
        .collect();
    assert_eq!(
        paths,
        ["Projects/Flumen/Roadmap", "Projects/Flumen/Plans/Sync plan"]
    );
    // A title that only starts with a bracket is still one note.
    let draft = bench.page(
        "[Draft] plan",
        "Text.",
        Some(bench.world.flumen),
        false,
        &[],
    );
    let one = bench.ok("read", json!({ "note": "Projects/Flumen/[Draft] plan" }));
    assert_eq!(one["id"], draft.to_string());
}

#[test]
fn a_log_line_takes_only_spaces_colons_dashes_and_bars_from_the_last_entry() {
    for (last, sep) in [
        ("- 2026-11-20: #42 merged", ": "),
        ("- 2026-11-20 .gitignore added", " "),
        ("- 2026-11-20 | Shipped", " | "),
        ("- 2026-11-20 - Shipped", " - "),
    ] {
        let mut bench = in_focus();
        bench.page("Log", last, Some(bench.world.flumen), false, &[]);
        let logged = bench.ok("log", json!({ "text": "Saved the plan." }));
        let entry = logged["entry"].as_str().unwrap();
        assert_eq!(
            &entry[10..],
            format!("{sep}Saved the plan. (Claude Code)"),
            "{last}"
        );
    }
}

#[test]
fn text_that_only_looks_dated_gets_a_date() {
    let mut bench = in_focus();
    let logged = bench.ok("log", json!({ "text": "Decreased 5 2048-byte pages." }));
    let entry = logged["entry"].as_str().unwrap();
    assert_eq!(
        &entry[10..],
        ": Decreased 5 2048-byte pages. (Claude Code)",
        "{entry}"
    );
}

#[test]
fn a_ticked_step_and_a_plan_title_are_logged_as_written() {
    let mut bench = in_focus();
    bench.ok(
        "edit_page",
        json!({ "note": "Projects/Flumen/Roadmap", "ops": [{ "op": "append", "markdown": "- [ ] Rename `__init__.py`" }] }),
    );
    bench.ok("tick", json!({ "step": "Rename __init__.py" }));
    let made = bench.ok(
        "create_page",
        json!({ "kind": "plan", "title": "Use [x] | y", "goal": "Pick one." }),
    );
    assert_eq!(made["logged"], true, "{made}");
    let log = block_texts(&mut bench, "Projects/Flumen/Log");
    assert!(
        log.iter()
            .any(|line| line.contains("Ticked Rename __init__.py in Roadmap.")),
        "{log:?}"
    );
    assert!(
        log.iter()
            .any(|line| line.contains("Saved the plan \"Use [x] | y\".")),
        "{log:?}"
    );
    assert!(
        log.iter()
            .all(|line| !line.contains('\\') && !line.contains("[[")),
        "{log:?}"
    );
    // A title Markdown can link still links.
    bench.ok(
        "create_page",
        json!({ "kind": "plan", "title": "Sync *now*", "goal": "Go." }),
    );
    let md = markdown(&mut bench, "Projects/Flumen/Log");
    assert!(md.contains("Saved the plan [[Sync *now*]]."), "{md}");
}

#[test]
fn tick_checks_the_project_it_is_given_before_ticking() {
    let mut bench = in_focus();
    let err = bench.err(
        "tick",
        json!({ "note": "Projects/Flumen/Roadmap", "step": "M1 Notes", "project": "Projects/Typo" }),
    );
    assert!(
        err.starts_with("project:") && err.contains("flumen tick"),
        "{err}"
    );
    assert_eq!(
        markdown(&mut bench, "Projects/Flumen/Roadmap").trim_end(),
        "- [ ] M1 Notes\n- [ ] M2 Sync"
    );
}

#[test]
fn a_decision_whose_context_starts_with_status_keeps_its_status() {
    let mut bench = in_focus();
    let made = bench.ok(
        "decide",
        json!({ "title": "Slim the status bar", "context": "Status bar takes too much room.", "decision": "Make it thinner.", "status": "proposed" }),
    );
    let md = markdown(&mut bench, made["path"].as_str().unwrap());
    assert!(md.contains("Status: proposed, "), "{md}");
    assert!(md.contains("Status bar takes too much room."), "{md}");
}

#[test]
fn plan_steps_keep_their_state_and_add_no_structure() {
    let mut bench = in_focus();
    bench.ok(
        "create_page",
        json!({ "kind": "plan", "title": "Steps plan", "steps": ["- [x] Already done", "Pick it\n## Not a heading\n- extra", "Next"] }),
    );
    let md = markdown(&mut bench, "Projects/Flumen/Plans/Steps plan");
    assert!(md.contains("- [x] Already done"), "{md}");
    assert!(md.contains("- [ ] Next"), "{md}");
    let kinds = block_kinds(&mut bench, "Projects/Flumen/Plans/Steps plan");
    let headings = kinds
        .iter()
        .filter(|kind| kind.starts_with("Heading"))
        .count();
    // Its Steps section, and nothing from a step.
    assert_eq!(headings, 1, "{kinds:?}\n{md}");
    let items = kinds
        .iter()
        .filter(|kind| kind.starts_with("Check"))
        .count();
    assert_eq!(items, 3, "{kinds:?}\n{md}");
    assert_eq!(kinds.len(), 4, "{kinds:?}\n{md}");
}

#[test]
#[cfg_attr(
    target_os = "macos",
    ignore = "AI apps can't reach Flumen on a Mac yet"
)]
fn create_page_drops_no_argument_without_a_word() {
    let mut bench = in_focus();
    // A plan from a file keeps its goal.
    let file = bench.host.dir.0.join("plan.md");
    std::fs::write(&file, "From the file.").unwrap();
    bench.ok(
        "create_page",
        json!({ "kind": "plan", "title": "File plan", "file": file.to_string_lossy(), "goal": "Ship it." }),
    );
    let md = markdown(&mut bench, "Projects/Flumen/Plans/File plan");
    assert!(
        md.contains("Ship it.") && md.contains("From the file."),
        "{md}"
    );
    // Appending to a note of that title puts the tags on it.
    let appended = bench.ok(
        "create_page",
        json!({ "title": "Sync plan", "folder": "Projects/Flumen/Plans", "markdown": "More.", "if_exists": "append", "tags": ["sync"] }),
    );
    assert_eq!(appended["appended"], 1, "{appended}");
    let read = bench.ok(
        "read",
        json!({ "note": "Projects/Flumen/Plans/Sync plan", "detail": "full" }),
    );
    assert!(
        read["tags"]
            .as_array()
            .unwrap()
            .iter()
            .any(|tag| tag == "sync"),
        "{read}"
    );
    // A project without a kind places the note there.
    let mut bench = Bench::new();
    let placed = bench.ok(
        "create_page",
        json!({ "title": "Loose", "markdown": "x", "project": "Flumen" }),
    );
    assert_eq!(placed["path"], "Projects/Flumen/Loose");
    let bad = bench.err(
        "create_page",
        json!({ "title": "Loose", "markdown": "x", "project": "Typo" }),
    );
    assert!(bad.starts_with("project:"), "{bad}");
}
