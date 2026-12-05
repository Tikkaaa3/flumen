//! The task tools (`note`, `log`, `decide`, `tick`) and `context`'s places,
//! through the same handler the pipe calls.

use flumen_model::SpaceId;
use serde_json::{Value, json};

use super::Bench;
use crate::mcp::NotesAccess;

/// The note a reply names by its path.
fn id_of(bench: &mut Bench, reply: &Value) -> SpaceId {
    let read = bench.ok("read", json!({ "note": reply["path"] }));
    SpaceId::parse_str(read["id"].as_str().unwrap()).unwrap()
}

fn markdown(bench: &mut Bench, note: &str) -> String {
    bench.ok("read", json!({ "note": note }))["markdown"]
        .as_str()
        .unwrap()
        .to_owned()
}

/// Setup's `## Places` section, as the setup rulebook writes it.
const PLACES: &str = "- Projects: Projects\n- Topics: Topics\n- Archive: Archive\n- Quick notes: scratch\n- In a project: Index, Roadmap, Architecture, Log\n- Plans: Plans\n- Decisions: Decisions, named D-0001 Title\n- Research: Research\n- Diagrams: Diagrams";

/// The top-level `Index`, with plain sentences above its Places section
/// and another section after it.
fn setup_index(bench: &mut Bench, places: &str) -> SpaceId {
    let text = format!(
        "How I keep notes.\n\n- Projects: one folder per project in Projects, e.g. Projects/Flumen.\n\n## Places\n\n{places}\n\n## After\n\n- Decisions: Elsewhere, named X-1 Title"
    );
    bench.page("Index", &text, None, true, &[])
}

/// A bench whose connection works in `Projects/Flumen`.
fn in_focus() -> Bench {
    let mut bench = Bench::new();
    bench.connect(Some("Projects/Flumen"), false);
    bench
}

#[test]
fn context_gives_every_place_and_the_next_decision() {
    let mut bench = in_focus();
    // Before setup: the defaults.
    let context = bench.ok("context", json!({}));
    assert_eq!(context["next_decision"], "0001");
    assert_eq!(
        context["places"],
        json!({
            "projects": "Projects", "topics": "Topics",
            "plans": "Projects/Flumen/Plans", "decisions": "Projects/Flumen/Decisions",
            "research": "Projects/Flumen/Research", "diagrams": "Projects/Flumen/Diagrams",
            "roadmap": "Projects/Flumen/Roadmap", "log": "Projects/Flumen/Log",
            "quick": "scratch notes at the top level"
        })
    );
    // Setup's section, with a renamed folder; the section after it and the
    // sentences above it don't count.
    setup_index(
        &mut bench,
        &PLACES.replace("Topics: Topics", "Topics: Notes"),
    );
    let context = bench.ok("context", json!({}));
    assert_eq!(context["next_decision"], "D-0001");
    assert_eq!(context["places"]["topics"], "Notes");
    assert_eq!(context["places"]["decisions"], "Projects/Flumen/Decisions");
    // The project's own Index wins inside the project.
    bench.ok(
        "create_page",
        json!({ "title": "Index", "folder": "Projects/Flumen", "markdown": "Flumen: the notes app.\n\n## Places\n\n- Decisions: ADR, named ADR-001 Title\n- Log: Changes\n- Topics: Not here" }),
    );
    let context = bench.ok("context", json!({}));
    assert_eq!(context["next_decision"], "ADR-001");
    assert_eq!(context["places"]["decisions"], "Projects/Flumen/ADR");
    assert_eq!(context["places"]["log"], "Projects/Flumen/Changes");
    assert_eq!(context["places"]["topics"], "Notes");
    // With no project: the top-level places only.
    bench.settings.connections.clear();
    let context = bench.ok("context", json!({}));
    assert!(context.get("next_decision").is_none());
    assert_eq!(
        context["places"],
        json!({ "projects": "Projects", "topics": "Notes", "quick": "scratch notes at the top level" })
    );
    bench.assert_nothing_private();
}

#[test]
fn context_takes_a_project_and_a_strict_connection_only_its_own() {
    let mut bench = in_focus();
    bench.ok(
        "create_page",
        json!({ "title": "Index", "folder": "Projects/Orbit", "markdown": "Orbit: a space game.\n\n## Places\n\n- Log: Changes" }),
    );
    // Another project answers with its own project and places.
    for named in ["Projects/Orbit", "Orbit", " projects/orbit "] {
        let context = bench.ok("context", json!({ "project": named }));
        assert_eq!(context["project"]["path"], "Projects/Orbit", "{named}");
        assert!(
            context["project"]["index"]
                .as_str()
                .unwrap()
                .contains("Orbit: a space game."),
            "{context}"
        );
        assert_eq!(context["places"]["log"], "Projects/Orbit/Changes");
        assert_eq!(context["save_to"], "Projects/Orbit");
    }
    // Its own, and none, answer as before.
    let own = bench.ok("context", json!({ "project": "Projects/Flumen" }));
    assert_eq!(own["project"]["path"], "Projects/Flumen");
    assert_eq!(own["places"]["log"], "Projects/Flumen/Log");
    assert_eq!(
        bench.ok("context", json!({}))["project"]["path"],
        "Projects/Flumen"
    );
    // A missing project, or a private one, answers as `log` does.
    let missing = bench.err("context", json!({ "project": "Projects/Wordcount" }));
    let logged = bench.err(
        "log",
        json!({ "text": "Did it.", "project": "Projects/Wordcount" }),
    );
    assert_eq!(missing, logged);
    assert!(
        missing.starts_with("project: no visible folder \"Projects/Wordcount\""),
        "{missing}"
    );
    assert!(
        missing.contains("this connection's project is \"Projects/Flumen\""),
        "{missing}"
    );
    let private = bench.err("context", json!({ "project": "Projects/Secret stuff" }));
    assert!(
        private.starts_with("project:") && !private.contains("Hidden"),
        "{private}"
    );
    // Strict: only its own project.
    bench.connect(Some("Projects/Flumen"), true);
    let own = bench.ok("context", json!({ "project": "Projects/Flumen" }));
    assert_eq!(own["project"]["path"], "Projects/Flumen");
    for other in ["Projects/Orbit", "Projects/Flumen/Plans"] {
        let refused = bench.err("context", json!({ "project": other }));
        assert!(refused.contains("strict"), "{other}: {refused}");
        assert!(!refused.contains("Orbit: a space game"), "{refused}");
    }
}

#[test]
fn decide_continues_the_series_and_ignores_pages_that_dont_fit() {
    let mut bench = in_focus();
    setup_index(&mut bench, PLACES);
    let now = bench.host.now;
    let decisions = bench
        .host
        .library()
        .create_folder("Decisions", Some(bench.world.flumen), now)
        .unwrap();
    for title in [
        "D-0002 Old",
        "D-0007 Later",
        "Notes about decisions",
        "0009 Old style",
        "D-12 Short",
    ] {
        bench.page(title, "Text.", Some(decisions), false, &[]);
    }
    let made = bench.ok(
        "decide",
        json!({ "title": "Store versions in SQLite", "markdown": "Status: accepted\n\n## Context\n\nRestores must be atomic." }),
    );
    assert_eq!(
        made["path"],
        "Projects/Flumen/Decisions/D-0008 Store versions in SQLite"
    );
    assert_eq!(made["number"], "D-0008");
    let note = id_of(&mut bench, &made);
    assert!(markdown(&mut bench, &note.to_string()).contains("Restores must be atomic."));
    let versions = bench.versions(note);
    assert!(
        versions
            .iter()
            .any(|v| v.ai_app.as_deref() == Some("Claude Code"))
    );
    // The next one follows it.
    let next = bench.ok(
        "decide",
        json!({ "title": "Keep a log", "markdown": "Yes." }),
    );
    assert_eq!(next["number"], "D-0009");
    assert_eq!(bench.ok("context", json!({}))["next_decision"], "D-0010");
    // A title that carries a number is used as given, and the reply says so.
    let given = bench.ok(
        "decide",
        json!({ "title": "D-0003 Use files", "markdown": "No." }),
    );
    assert_eq!(given["path"], "Projects/Flumen/Decisions/D-0003 Use files");
    assert!(
        given["numbered"]
            .as_str()
            .unwrap()
            .contains("used as given")
    );
    assert!(given.get("number").is_none());
    // Only the naming `## Places` gives is a number: a digit-dash or a
    // version in the words gets the next number.
    for (title, number) in [
        ("UTF-8 only input", "D-0010"),
        ("Use v2 of the API", "D-0011"),
        ("Version 3 rollout", "D-0012"),
        ("0001 Use files", "D-0013"),
    ] {
        let made = bench.ok("decide", json!({ "title": title, "markdown": "Yes." }));
        assert_eq!(made["number"], number, "{title}");
        assert_eq!(
            made["path"],
            format!("Projects/Flumen/Decisions/{number} {title}")
        );
        assert!(made.get("numbered").is_none(), "{title}");
    }
    // A private D-0014 there, which this connection can't see, takes its
    // number all the same: the next skips it, saying nothing of why.
    let private = bench.page("D-0014 Private", "Secret.", Some(decisions), false, &[]);
    {
        let lib = bench.host.library();
        if let Some(tag) = lib.ai_tag_id("ai") {
            let _ = lib.untag_space(private, tag);
        }
        assert!(!lib.is_ai_note(private, "ai"));
    }
    let after = bench.ok(
        "decide",
        json!({ "title": "After the gap", "markdown": "Yes." }),
    );
    assert_eq!(after["number"], "D-0015");
    assert!(!after.to_string().contains("Private"));
}

#[test]
fn decide_makes_the_folder_with_the_default_naming_and_every_example_numbers() {
    for (example, first, second) in [
        ("", "0001 Pick SQLite", "0002 Pick SQLite"),
        ("D-0001 Title", "D-0001 Pick SQLite", "D-0002 Pick SQLite"),
        ("0001 Title", "0001 Pick SQLite", "0002 Pick SQLite"),
        (
            "ADR-001 Title",
            "ADR-001 Pick SQLite",
            "ADR-002 Pick SQLite",
        ),
        ("D1 Title", "D1 Pick SQLite", "D2 Pick SQLite"),
    ] {
        let mut bench = in_focus();
        if !example.is_empty() {
            setup_index(
                &mut bench,
                &format!("- Decisions: Decisions, named {example}"),
            );
        }
        let made = bench.ok(
            "decide",
            json!({ "title": "Pick SQLite", "markdown": "Because." }),
        );
        assert_eq!(
            made["path"],
            format!("Projects/Flumen/Decisions/{first}"),
            "{example}"
        );
        let again = bench.ok(
            "decide",
            json!({ "title": "Pick SQLite", "markdown": "Again." }),
        );
        assert_eq!(
            again["path"],
            format!("Projects/Flumen/Decisions/{second}"),
            "{example}"
        );
    }
}

#[test]
fn log_makes_the_log_then_adds_at_the_end_or_at_the_top() {
    let mut bench = in_focus();
    let made = bench.ok(
        "log",
        json!({ "text": "2026-11-26: Saved the sync plan. (Claude Code)" }),
    );
    assert_eq!(made["path"], "Projects/Flumen/Log");
    assert_eq!(made["made"], true);
    assert_eq!(
        made["entry"],
        "2026-11-26: Saved the sync plan. (Claude Code)"
    );
    let log = id_of(&mut bench, &made);
    let added = bench.ok(
        "log",
        json!({ "text": "- 2026-11-27: Finished the sync prototype." }),
    );
    assert_eq!(added["path"], made["path"]);
    assert_eq!(added.get("made"), None);
    assert_eq!(
        added["entry"],
        "2026-11-27: Finished the sync prototype. (Claude Code)"
    );
    let md = markdown(&mut bench, &log.to_string());
    assert_eq!(
        md.trim_end(),
        "# Log\n\n- 2026-11-26: Saved the sync plan. (Claude Code)\n- 2026-11-27: Finished the sync prototype. (Claude Code)",
    );
    // Both writes are one version by the app: a burst folds into one.
    let kept = bench.versions(log);
    assert!(
        kept.iter()
            .all(|v| v.ai_app.as_deref() == Some("Claude Code")),
        "{kept:?}"
    );
    let lines = bench.version_lines(log, &kept[0]);
    assert_eq!(lines.len(), 3, "{lines:?}");

    // A Log whose entries run newest first gets the new one at the top,
    // in the project the call names.
    let mut bench = Bench::new();
    let newest = bench.page(
        "Log",
        "# Log\n\n- 26 Nov 2026: Second.\n- 20 Nov 2026: First.\n\nKept at the end.",
        Some(bench.world.flumen),
        false,
        &[],
    );
    let top = bench.ok(
        "log",
        json!({ "text": "27 Nov 2026: Third.", "project": "Flumen" }),
    );
    assert_eq!(top["path"], "Projects/Flumen/Log");
    let md = markdown(&mut bench, &newest.to_string());
    assert!(
        md.contains("- 27 Nov 2026: Third. (Claude Code)\n- 26 Nov 2026: Second.\n- 20 Nov 2026: First.\n\nKept at the end."),
        "{md}"
    );
    // Oldest first, with text after the list: after the last entry.
    let plans = bench
        .host
        .library()
        .space_folder(bench.world.sync_plan)
        .unwrap();
    let oldest = bench.page(
        "Log",
        "- 2026-11-20: First.\n- 2026-11-26: Second.\n\nKept at the end.",
        Some(plans),
        false,
        &[],
    );
    let end = bench.ok(
        "log",
        json!({ "text": "2026-11-27: Third.", "project": "Projects/Flumen/Plans" }),
    );
    assert_eq!(end.get("made"), None);
    let md = markdown(&mut bench, &oldest.to_string());
    assert!(
        md.contains(
            "- 2026-11-26: Second.\n- 2026-11-27: Third. (Claude Code)\n\nKept at the end."
        ),
        "{md}"
    );
}

#[test]
fn tick_finds_the_step_and_adds_beside_it_as_one_undo_step() {
    let mut bench = in_focus();
    let roadmap = bench.world.roadmap.to_string();
    // Exact text, with its marks taken off.
    let ticked = bench.ok("tick", json!({ "step": "- [ ] M1 Notes" }));
    assert_eq!(ticked["path"], "Projects/Flumen/Roadmap");
    assert_eq!(
        ticked["item"],
        json!({ "text": "M1 Notes", "done": true, "was_done": false })
    );
    // Ignoring case, then a unique part, with steps added after and before.
    let both = bench.ok(
        "tick",
        json!({ "step": "sync", "add_after": "M3 Search", "add_before": "- [ ] M1.5 Import" }),
    );
    assert_eq!(both["item"]["text"], "M2 Sync");
    assert_eq!(
        both["added"],
        json!([
            { "text": "M3 Search", "done": false, "at": "after" },
            { "text": "M1.5 Import", "done": false, "at": "before" }
        ])
    );
    assert_eq!(
        markdown(&mut bench, &roadmap).trim_end(),
        "- [x] M1 Notes\n- [ ] M1.5 Import\n- [x] M2 Sync\n- [ ] M3 Search"
    );
    // One call, one undo.
    let now = bench.host.now;
    bench.host.library().undo(bench.world.roadmap, now);
    assert_eq!(
        markdown(&mut bench, &roadmap).trim_end(),
        "- [x] M1 Notes\n- [ ] M2 Sync"
    );
    // done: false unticks; m1 matches by case.
    let unticked = bench.ok("tick", json!({ "step": "m1 notes", "done": false }));
    assert_eq!(
        unticked["item"],
        json!({ "text": "M1 Notes", "done": false, "was_done": true })
    );
    // Several matches and none are errors that list the items.
    let several = bench.err("tick", json!({ "step": "M" }));
    assert!(
        several.starts_with("step: 2 checklist items") && several.contains("\"M2 Sync\""),
        "{several}"
    );
    let none = bench.err("tick", json!({ "step": "Ship it" }));
    assert!(
        none.starts_with("step: no checklist item") && none.contains("\"M1 Notes\", \"M2 Sync\""),
        "{none}"
    );
    // Another page by path; a page with no checklist; a bad new step.
    let plan = bench.ok(
        "tick",
        json!({ "step": "Upload changes", "note": "Projects/Flumen/Plans/Sync plan" }),
    );
    assert_eq!(plan["item"]["done"], true);
    let flat = bench.err("tick", json!({ "step": "x", "note": "Loose note" }));
    assert!(flat.contains("has no checklist items"), "{flat}");
    let bad = bench.err(
        "tick",
        json!({ "step": "M2 Sync", "add_after": "one\ntwo" }),
    );
    assert!(bad.starts_with("add_after:"), "{bad}");
    assert!(bench.versions(bench.world.roadmap).len() >= 2);
    // A project without a Roadmap says so and names note.
    bench.connect(Some("Projects/Flumen/Plans"), false);
    let missing = bench.err("tick", json!({ "step": "M2 Sync" }));
    assert!(
        missing.contains("no Roadmap page") && missing.contains("give note"),
        "{missing}"
    );
    bench.assert_nothing_private();
}

#[test]
fn note_is_a_scratch_note_or_goes_where_places_say() {
    let mut bench = in_focus();
    let made = bench.ok(
        "note",
        json!({ "text": "Buy milk\n\nAnd eggs.", "tags": ["home"] }),
    );
    assert_eq!(made["path"], "Buy milk");
    assert_eq!(made["tags"], json!(["home", "scratch"]));
    let titled = bench.ok("note", json!({ "text": "A thought.", "title": "Idea" }));
    assert_eq!(titled["path"], "Idea");
    setup_index(&mut bench, "- Quick notes: Inbox");
    let filed = bench.ok("note", json!({ "text": "Call the bank." }));
    assert_eq!(filed["path"], "Inbox/Call the bank.");
    assert!(filed.get("tags").is_none(), "{filed}");
    // A strict connection keeps them in its project.
    bench.connect(Some("Projects/Flumen"), true);
    let strict = bench.ok("note", json!({ "text": "Strict thought." }));
    assert_eq!(strict["path"], "Projects/Flumen/Strict thought.");
    let context = bench.ok("context", json!({}));
    assert!(context["places"].get("topics").is_none());
    assert_eq!(context["places"]["quick"], "Projects/Flumen");
    let empty = bench.err("note", json!({ "text": "  " }));
    assert!(empty.starts_with("text: it is empty"), "{empty}");
    bench.assert_nothing_private();
}

#[test]
fn the_task_tools_need_a_project_and_edit_access() {
    let mut bench = Bench::new();
    for (tool, args) in [
        ("log", json!({ "text": "2026-11-27: x" })),
        ("decide", json!({ "title": "x", "markdown": "y" })),
        ("tick", json!({ "step": "M1 Notes" })),
    ] {
        let err = bench.err(tool, args);
        assert!(
            err.starts_with("project: this connection has no project folder; give project"),
            "{tool}: {err}"
        );
    }
    // By name in the projects folder, by path, and not at all.
    assert_eq!(
        bench.ok("tick", json!({ "step": "M1 Notes", "project": "flumen" }))["item"]["done"],
        true
    );
    assert_eq!(
        bench.ok(
            "tick",
            json!({ "step": "M2 Sync", "project": "Projects/Flumen" })
        )["item"]["done"],
        true
    );
    let nope = bench.err("log", json!({ "text": "x", "project": "Orbit" }));
    assert!(nope.starts_with("project: "), "{nope}");
    let top = bench.err("log", json!({ "text": "x", "project": "/" }));
    assert!(top.contains("not the top level"), "{top}");
    // Read-only access lists none of them and refuses each.
    bench.settings.notes_access = NotesAccess::ReadOnly;
    for (tool, args) in [
        ("note", json!({ "text": "x" })),
        ("log", json!({ "text": "x", "project": "Flumen" })),
        (
            "decide",
            json!({ "title": "x", "markdown": "y", "project": "Flumen" }),
        ),
        ("tick", json!({ "step": "M1 Notes", "project": "Flumen" })),
    ] {
        let err = bench.err(tool, args);
        assert!(err.contains("may only read notes"), "{tool}: {err}");
    }
    bench.assert_nothing_private();
}

#[test]
fn a_private_folder_or_page_of_the_same_name_is_never_used() {
    let mut bench = Bench::new();
    let now = bench.host.now;
    // Projects/Orbit shows only through its tagged Index; its Decisions
    // folder, Log, and Roadmap are private.
    let (orbit, decisions) = {
        let lib = bench.host.library();
        let projects = lib.folders().find(|f| f.name() == "Projects").unwrap().id();
        let orbit = lib.create_folder("Orbit", Some(projects), now).unwrap();
        let decisions = lib.create_folder("Decisions", Some(orbit), now).unwrap();
        (orbit, decisions)
    };
    bench.page("Index", "Orbit: the code.", Some(orbit), true, &[]);
    bench.page("Hidden choice", "xylophone", Some(decisions), false, &[]);
    let private_log = bench.page("Log", "- Hidden plan xylophone", Some(orbit), false, &[]);
    bench.page(
        "Roadmap",
        "- [ ] Hidden step xylophone",
        Some(orbit),
        false,
        &[],
    );
    bench.connect(Some("Projects/Orbit"), false);
    let err = bench.err(
        "decide",
        json!({ "title": "Use SQLite", "markdown": "Yes." }),
    );
    assert!(
        err.contains("You have a private folder named \"Projects/Orbit/Decisions\""),
        "{err}"
    );
    // The private Log stays as it was, and a Log the app may see is made.
    let made = bench.ok("log", json!({ "text": "2026-11-27: Started." }));
    assert_eq!(made["made"], true);
    assert_ne!(id_of(&mut bench, &made), private_log);
    assert!(
        bench.versions(private_log).is_empty(),
        "the private Log is untouched"
    );
    let roadmap = bench.err("tick", json!({ "step": "Hidden step" }));
    assert!(roadmap.contains("no Roadmap page"), "{roadmap}");
    assert_eq!(bench.ok("context", json!({}))["next_decision"], "0001");
    bench.assert_nothing_private();
}

#[test]
fn strict_reads_only_its_projects_places_and_two_logs_or_an_empty_step_are_errors() {
    let mut bench = in_focus();
    setup_index(&mut bench, PLACES);
    bench.connect(Some("Projects/Flumen"), true);
    // The top-level Index is outside a strict project, so its naming isn't used.
    assert_eq!(bench.ok("context", json!({}))["next_decision"], "0001");
    bench.ok(
        "create_page",
        json!({ "title": "Index", "folder": "Projects/Flumen", "markdown": "Flumen.

## Places

- Decisions: Decisions, named F-01 Title" }),
    );
    let made = bench.ok(
        "decide",
        json!({ "title": "Pick SQLite", "markdown": "Yes." }),
    );
    assert_eq!(made["path"], "Projects/Flumen/Decisions/F-01 Pick SQLite");
    // Two visible Logs: the error lists them, and no third is made.
    bench.connect(Some("Projects/Flumen"), false);
    let flumen = bench.world.flumen;
    bench.page("Log", "- One.", Some(flumen), false, &[]);
    bench.page("log", "- Two.", Some(flumen), false, &[]);
    let two = bench.err("log", json!({ "text": "2026-11-27: Three." }));
    assert!(two.starts_with("project: "), "{two}");
    let logs = bench.ok("search", json!({ "query": "Three" }));
    assert_eq!(logs["total"], 0);
    let empty = bench.err("tick", json!({ "step": "- [ ] " }));
    assert!(empty.starts_with("step: "), "{empty}");
    let marks = bench.err("tick", json!({ "step": "**" }));
    assert!(marks.contains("only Markdown marks"), "{marks}");
    bench.assert_nothing_private();
}

#[test]
fn decide_takes_the_naming_from_the_decision_pages_when_no_index_it_reads_gives_it() {
    // Strict: setup's Index names D-0001, which a strict call can't read;
    // the decision already there shows the naming, and its number goes on.
    let mut bench = in_focus();
    setup_index(&mut bench, PLACES);
    let first = bench.ok(
        "decide",
        json!({ "title": "Store versions in SQLite", "markdown": "Yes." }),
    );
    assert_eq!(first["number"], "D-0001");
    bench.connect(Some("Projects/Flumen"), true);
    assert_eq!(bench.ok("context", json!({}))["next_decision"], "D-0002");
    let strict = bench.ok(
        "decide",
        json!({ "title": "Sync over HTTPS", "markdown": "It passes firewalls." }),
    );
    assert_eq!(
        strict["path"],
        "Projects/Flumen/Decisions/D-0002 Sync over HTTPS"
    );
    assert_eq!(strict["number"], "D-0002");
    bench.assert_nothing_private();

    // Normal, with no Index: the form most pages there share, past pages
    // in other forms and pages that aren't numbered.
    let mut bench = in_focus();
    let now = bench.host.now;
    let decisions = bench
        .host
        .library()
        .create_folder("Decisions", Some(bench.world.flumen), now)
        .unwrap();
    for title in [
        "ADR-003 Use Rust",
        "adr-001 Use GPUI",
        "0007 Odd one",
        "Decision notes",
        "3D printing",
        "Q3 plan",
    ] {
        bench.page(title, "Text.", Some(decisions), false, &[]);
    }
    assert_eq!(bench.ok("context", json!({}))["next_decision"], "ADR-004");
    let made = bench.ok(
        "decide",
        json!({ "title": "Keep a log", "markdown": "Yes." }),
    );
    assert_eq!(made["path"], "Projects/Flumen/Decisions/ADR-004 Keep a log");
    // An Index that names it still wins.
    setup_index(&mut bench, PLACES);
    assert_eq!(bench.ok("context", json!({}))["next_decision"], "D-0001");
    // No numbered page: the default.
    let mut bench = in_focus();
    let now = bench.host.now;
    let decisions = bench
        .host
        .library()
        .create_folder("Decisions", Some(bench.world.flumen), now)
        .unwrap();
    bench.page("Decision notes", "Text.", Some(decisions), false, &[]);
    assert_eq!(bench.ok("context", json!({}))["next_decision"], "0001");
    bench.assert_nothing_private();
}

/// The block ids an error lists, as `(block <id>)`.
fn listed_ids(err: &str) -> Vec<String> {
    err.split("(block ")
        .skip(1)
        .filter_map(|part| part.split(')').next())
        .map(str::to_owned)
        .collect()
}

#[test]
fn tick_refuses_its_own_step_as_a_new_one_and_ticks_a_twin_by_its_block_id() {
    let mut bench = in_focus();
    let roadmap = bench.world.roadmap.to_string();
    // Round 3's call: the step itself as add_after made a copy of it.
    for field in ["add_after", "add_before"] {
        let same = bench.err("tick", json!({ "step": "M2 Sync", field: "- [ ] m2 sync" }));
        assert!(
            same.starts_with(&format!("{field}: it is the ticked step's own text"))
                && same.contains("the text of a new step"),
            "{same}"
        );
    }
    assert_eq!(
        markdown(&mut bench, &roadmap).trim_end(),
        "- [ ] M1 Notes\n- [ ] M2 Sync"
    );
    // Two items with the same text: the error lists their ids, and tick
    // takes one.
    let plan = bench.page(
        "Plan",
        "## M1\n\n- [x] Write tests\n\n## M2\n\n- [ ] Write tests",
        Some(bench.world.flumen),
        true,
        &[],
    );
    let note = plan.to_string();
    let twins = bench.err("tick", json!({ "step": "Write tests", "note": note }));
    assert!(
        twins.contains("give block, the id of the one to tick"),
        "{twins}"
    );
    let ids = listed_ids(&twins);
    assert_eq!(ids.len(), 2, "{twins}");
    let ticked = bench.ok(
        "tick",
        json!({ "block": ids[1], "note": note, "add_after": "Ship it" }),
    );
    assert_eq!(
        ticked["item"],
        json!({ "text": "Write tests", "done": true, "was_done": false })
    );
    assert_eq!(ticked["added"]["text"], "Ship it");
    assert!(
        markdown(&mut bench, &note).contains("## M2\n\n- [x] Write tests\n- [ ] Ship it"),
        "{}",
        markdown(&mut bench, &note)
    );
    // Both, a wrong id, and a heading's id are errors.
    let both = bench.err(
        "tick",
        json!({ "step": "Write tests", "block": ids[0], "note": note }),
    );
    assert!(both.contains("not both"), "{both}");
    let wrong = bench.err("tick", json!({ "block": "nope", "note": note }));
    assert!(wrong.starts_with("block: no checklist item"), "{wrong}");
    let blocks = bench.ok("read", json!({ "note": note, "blocks": true }))["blocks"].clone();
    let heading = blocks[0]["id"].as_str().unwrap().to_owned();
    let not_item = bench.err("tick", json!({ "block": heading, "note": note }));
    assert!(
        not_item.starts_with("block: no checklist item"),
        "{not_item}"
    );
    let neither = bench.err("tick", json!({ "note": note }));
    assert!(neither.starts_with("step: it is empty"), "{neither}");
    bench.assert_nothing_private();
}

#[test]
fn a_log_whose_newest_date_reads_both_ways_takes_its_form_from_older_lines_or_always() {
    // November 20 settles it: month first, so today is 11/26/2026.
    let mut bench = in_focus();
    bench.page(
        "Log",
        "- 11/20/2026: Started.\n- 11/05/2026: Shipped.",
        Some(bench.world.flumen),
        true,
        &[],
    );
    let added = bench.ok("log", json!({ "text": "Fixed the sync bug." }));
    assert_eq!(
        added["entry"], "11/26/2026: Fixed the sync bug. (Claude Code)",
        "{added}"
    );

    // Nothing in the Log settles it: the Always line does, else ISO.
    let mut bench = in_focus();
    bench.page(
        "Log",
        "- 11/05/2026: Shipped.",
        Some(bench.world.flumen),
        true,
        &[],
    );
    let added = bench.ok("log", json!({ "text": "Fixed the sync bug." }));
    assert_eq!(
        added["entry"], "2026-11-26: Fixed the sync bug. (Claude Code)",
        "{added}"
    );
    let mut bench = in_focus();
    bench.page(
        "Log",
        "- 11/05/2026: Shipped.",
        Some(bench.world.flumen),
        true,
        &[],
    );
    bench.ok(
        "create_page",
        json!({ "title": "Index", "folder": "Preferences", "markdown": "- Write dates like 11/05/2026, US style." }),
    );
    let added = bench.ok("log", json!({ "text": "Shipped the fix." }));
    assert_eq!(
        added["entry"], "11/26/2026: Shipped the fix. (Claude Code)",
        "{added}"
    );
    // Without "US style" the same line is day first.
    let mut bench = in_focus();
    bench.page(
        "Log",
        "- 11/05/2026: Shipped.",
        Some(bench.world.flumen),
        true,
        &[],
    );
    bench.ok(
        "create_page",
        json!({ "title": "Index", "folder": "Preferences", "markdown": "- Write dates like 11/05/2026." }),
    );
    let added = bench.ok("log", json!({ "text": "Shipped the fix." }));
    assert_eq!(
        added["entry"], "26/11/2026: Shipped the fix. (Claude Code)",
        "{added}"
    );
}

#[test]
fn a_roadmap_milestone_is_made_added_to_and_ticked_in_one_call() {
    let mut bench = in_focus();
    let roadmap = bench.world.roadmap.to_string();
    // A new milestone at the end, its steps ticked as given.
    let made = bench.ok(
        "create_page",
        json!({ "kind": "roadmap", "milestone": "Release", "steps": ["[x] Write the README", "Publish to crates.io"] }),
    );
    assert_eq!(made["path"], "Projects/Flumen/Roadmap", "{made}");
    assert_eq!(made["added"], 2, "{made}");
    assert_eq!(made["logged"], true, "{made}");
    assert!(made.get("made").is_none(), "{made}");
    let text = markdown(&mut bench, &roadmap);
    assert!(text.starts_with("- [ ] M1 Notes\n- [ ] M2 Sync"), "{text}");
    assert!(
        text.trim_end()
            .ends_with("## Release\n\n- [x] Write the README\n- [ ] Publish to crates.io"),
        "{text}"
    );
    // More for it, by any case: a new step is added, one it holds given
    // done is ticked, and none is added twice.
    let more = bench.ok(
        "create_page",
        json!({ "kind": "roadmap", "milestone": "release", "steps": ["[x] Publish to crates.io", "Announce it", "Announce it"] }),
    );
    assert_eq!(
        (more["added"].clone(), more["ticked"].clone()),
        (json!(1), json!(1)),
        "{more}"
    );
    let same = bench.ok(
        "create_page",
        json!({ "kind": "roadmap", "milestone": "Release", "steps": ["Announce it"] }),
    );
    assert_eq!(
        (same["added"].clone(), same["already"].clone()),
        (json!(0), json!(1)),
        "{same}"
    );
    assert!(
        same.get("logged").is_none(),
        "nothing new, no Log line: {same}"
    );
    // Steps for a milestone before another go at the end of its section.
    bench.ok(
        "create_page",
        json!({ "kind": "roadmap", "milestone": "Later", "steps": ["Plugins"] }),
    );
    bench.ok(
        "create_page",
        json!({ "kind": "roadmap", "milestone": "Release", "steps": ["Tag v1"] }),
    );
    let text = markdown(&mut bench, &roadmap);
    assert!(
        text.contains("- [x] Publish to crates.io\n- [ ] Announce it\n- [ ] Tag v1\n\n## Later\n\n- [ ] Plugins"),
        "{text}"
    );
    let log = markdown(&mut bench, "Projects/Flumen/Log");
    assert!(
        log.contains("Added the milestone Release (2 steps) to [[Roadmap]].")
            && log.contains("Added 1 step to Release in [[Roadmap]]."),
        "{log}"
    );
    // A project with no Roadmap gets one.
    bench.connect(Some("Projects/Flumen/Plans"), false);
    let fresh = bench.ok(
        "create_page",
        json!({ "kind": "roadmap", "milestone": "M1", "steps": ["One"] }),
    );
    assert_eq!(fresh["path"], "Projects/Flumen/Plans/Roadmap", "{fresh}");
    assert_eq!(fresh["made"], true, "{fresh}");
    // Slips name the field and show the call.
    let unnamed = bench.err("create_page", json!({ "kind": "roadmap", "steps": ["x"] }));
    assert!(
        unnamed.starts_with("milestone:") && unnamed.contains("kind=\"roadmap\" milestone="),
        "{unnamed}"
    );
    let other = bench.err(
        "create_page",
        json!({ "kind": "roadmap", "milestone": "M", "goal": "x" }),
    );
    assert!(other.starts_with("goal:"), "{other}");
    let loose = bench.err("create_page", json!({ "title": "x", "milestone": "M" }));
    assert!(loose.contains("kind=\"roadmap\""), "{loose}");
    bench.assert_nothing_private();
}
