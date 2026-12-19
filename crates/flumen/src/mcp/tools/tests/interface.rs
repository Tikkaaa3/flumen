//! M31b, the agent interface: what is asked, what is given back, and the
//! one-call jobs, through the same handler the pipe calls.

use serde_json::{Value, json};

use super::Bench;

/// The top-level `Index` setup writes, as the setup rulebook gives it.
const SETUP_INDEX: &str = "How my notes are laid out for AI apps. Read this before you save a note.\n\n## Where notes go\n- Put your notes beside mine, in the folders below.\n- Projects: one folder per project in Projects, named after its repo folder, e.g. Projects/Flumen.\n- Topic notes: one folder per topic in Topics, e.g. Topics/Rust/Error handling.\n- Quick notes (\"note this\"): a scratch note at the top level, tagged scratch, titled by its first line.\n- Preferences: Preferences/Index for every task, at most 10 lines, and one note per topic beside it.\n- Skills: one folder per skill in Skills, e.g. Skills/Release.\n- Finished projects: moved whole to Archive, e.g. Archive/Old site.\n\n## Projects\n- At the top of a project folder: Index, Roadmap, Architecture, Log.\n- Plans, Decisions, Research, and Diagrams are folders made when the first note needs one.\n- Decisions: one numbered page each, e.g. Decisions/D-0003 Store versions in SQLite.\n- Roadmap: one page, a heading per milestone, its steps as a checklist.\n- Log: one line per change, newest last: the date, what changed, and which app.\n\n## Kinds of notes\n- Plan: Goal, Steps (a checklist), Open questions.\n- Decision: a Status line with its date, then Context, Options, Decision, Consequences.\n- Research: Question, Findings, Sources (with links).\n- Diagram: a note space laid out automatically, one idea per diagram.\n- Topic note: one line on what it is, the key points as a list, then sources.\n- Quick note: my words as I gave them.\n\n## Places\n- Projects: Projects\n- Topics: Topics\n- Archive: Archive\n- Quick notes: scratch\n- In a project: Index, Roadmap, Architecture, Log\n- Plans: Plans\n- Decisions: Decisions, named D-0001 Title\n- Research: Research\n- Diagrams: Diagrams\n\nTitles, dates, language, and how to work with me are in Preferences/Index.\n\nFlumen setup 1, 2026-11-26.";

/// Setup's own Always lines, and two more the user picked.
const ALWAYS: &str = "# Always\n\n- Give notes short titles: a few words, no date, e.g. \"Sync plan\". (2026-11-26, Flumen setup)\n- Write dates like 27 Nov 2026. (2026-11-26, Flumen setup)\n- Write notes in English. (2026-11-26, Flumen setup)\n- Save a preference I state and tell me where; ask before you save one you noticed from my corrections. (2026-11-26, Flumen setup)\n- Save plans, decisions, and diagrams without asking, and tell me where. (2026-11-26, Flumen setup)\n- Small fixes to my notes are fine; ask before you rewrite, move, rename, or trash one. (2026-11-26, Flumen setup)\n- Use PowerShell, not bash. (2026-11-26, from CLAUDE.md)\n- Answer briefly. (2026-11-26, from CLAUDE.md)";

/// A folder set up as setup leaves it, with the connection in
/// `Projects/Flumen`.
fn set_up() -> Bench {
    let mut bench = Bench::new();
    bench.page("Index", SETUP_INDEX, None, true, &[]);
    for (title, folder, markdown) in [
        ("Index", "Preferences", ALWAYS),
        ("Git", "Preferences", "- Commit messages say why, not what."),
        ("Rust", "Preferences", "- Use thiserror for errors."),
        (
            "Index",
            "Projects/Flumen",
            "Flumen: the notes app in the Flumen repo, in Rust and GPUI.\n\n## Preferences\n- Run the tests with cargo test -p flumen mcp.\n- Keep .rs files CRLF.",
        ),
    ] {
        let made = bench.call_parts(
            "create_page",
            json!({ "title": title, "folder": folder, "markdown": markdown }),
        );
        assert!(!made.1, "{title}: {:?}", made.0);
    }
    bench.work_in("Flumen");
    bench
}

/// A tool's reply text, and how long it is.
/// A tool's reply, without what it saved to the shared notes, which
/// `shared_notes` checks: the receipts and the line for the user.
fn reply_text(bench: &mut Bench, tool: &str, args: Value) -> String {
    let (parts, failed) = bench.call_parts(tool, args);
    let text = parts[0]["text"].as_str().unwrap_or_default().to_owned();
    assert!(!failed, "{tool}: {text}");
    match serde_json::from_str::<Value>(&text) {
        Ok(Value::Object(mut fields)) if fields.contains_key("saved") => {
            fields.remove("saved");
            fields.remove("tell_user");
            Value::Object(fields).to_string()
        }
        _ => text,
    }
}

fn markdown(bench: &mut Bench, note: &str) -> String {
    bench.ok("read", json!({ "note": note }))["markdown"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[test]
fn context_fits_its_budget_and_gives_the_index_line_and_places() {
    let mut bench = set_up();
    // The worst case: a command app with no block, which gets the
    // preferences and the project's Index too.
    let text = reply_text(&mut bench, "context", json!({ "model": "Claude Opus 5.5" }));
    eprintln!("context {} chars: {text}", text.len());
    assert!(text.len() <= 1_500, "context is {} characters", text.len());
    let context: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        context["index"],
        "How my notes are laid out for AI apps. Read this before you save a note."
    );
    assert_eq!(context["places"]["plans"], "Projects/Flumen/Plans");
    assert_eq!(context["next_decision"], "D-0001");
    assert_eq!(context["always"].as_array().unwrap().len(), 8);
    // Over the MCP, whose instructions hold them, they are left out.
    bench.client = json!({ "app": "claude", "via": "mcp", "cwd": "C:\\Users\\me\\Workspace\\Flumen",
        "carries": ["preferences", "project_index"] });
    let over_mcp = reply_text(&mut bench, "context", json!({}));
    assert!(over_mcp.len() < 900, "{over_mcp}");
    let over_mcp: Value = serde_json::from_str(&over_mcp).unwrap();
    assert!(over_mcp.get("always").is_none(), "{over_mcp}");
    assert!(over_mcp["project"].get("index").is_none(), "{over_mcp}");
    // Instructions written while Flumen was closed held none of it, so the
    // connection gets it from context; an Index cut to fit comes too.
    bench.client =
        json!({ "app": "claude", "via": "mcp", "cwd": "C:\\Users\\me\\Workspace\\Flumen" });
    let closed = bench.ok("context", json!({}));
    assert_eq!(closed["always"].as_array().unwrap().len(), 8, "{closed}");
    assert!(closed["project"]["index"].is_string(), "{closed}");
    bench.client = json!({ "app": "claude", "via": "mcp", "cwd": "C:\\Users\\me\\Workspace\\Flumen",
        "carries": ["preferences"] });
    let cut = bench.ok("context", json!({}));
    assert!(cut.get("always").is_none(), "{cut}");
    assert!(cut["project"]["index"].is_string(), "{cut}");
    bench.assert_nothing_private();
}

#[test]
fn any_tool_takes_the_model_and_versions_name_it_until_midnight() {
    let mut bench = set_up();
    let made = bench.ok(
        "note",
        json!({ "text": "Call the bank.", "model": "Claude Opus 5.5" }),
    );
    let read = bench.ok("read", json!({ "note": made["path"] }));
    let note = flumen_model::SpaceId::parse_str(read["id"].as_str().unwrap()).unwrap();
    assert_eq!(
        bench.versions(note)[0].ai_model.as_deref(),
        Some("Claude Opus 5.5")
    );
    // A later call without it still names it, and context shows it.
    let page = bench.ok("create_page", json!({ "title": "Later", "markdown": "x" }));
    assert_eq!(page["path"], "Projects/Flumen/Later");
    let later = flumen_model::SpaceId::parse_str(page["id"].as_str().unwrap()).unwrap();
    assert_eq!(
        bench.versions(later)[0].ai_model.as_deref(),
        Some("Claude Opus 5.5")
    );
    assert_eq!(bench.ok("context", json!({}))["model"], "Claude Opus 5.5");
    // A read takes it too, though the list offers it on context only.
    bench.ok(
        "search",
        json!({ "query": "bank", "model": "Claude Opus 5.6" }),
    );
    assert_eq!(bench.ok("context", json!({}))["model"], "Claude Opus 5.6");
    // Past midnight it is gone.
    bench.host.now = flumen_model::Timestamp::from_millis(super::NOON + 12 * 60 * 60 * 1000);
    assert!(bench.ok("context", json!({})).get("model").is_none());
}

#[test]
fn a_log_line_gets_the_users_date_and_the_app_name() {
    // Before setup: ISO dates.
    let mut bench = Bench::new();
    bench.work_in("Flumen");
    let first = bench.ok("log", json!({ "text": "Saved the sync plan." }));
    assert_eq!(
        first["entry"],
        "2026-11-26: Saved the sync plan. (Claude Code)"
    );
    assert_eq!(first["made"], true);
    // A text with its own date and the app keeps them.
    let own = bench.ok(
        "log",
        json!({ "text": "2026-11-25: Older work (Claude Code)" }),
    );
    assert_eq!(own["entry"], "2026-11-25: Older work (Claude Code)");

    // After setup, as the Always line says: 27 Nov 2026.
    let mut bench = set_up();
    let line = bench.ok("log", json!({ "text": "Built the sync prototype." }));
    assert_eq!(
        line["entry"],
        "26 Nov 2026: Built the sync prototype. (Claude Code)"
    );
    assert!(
        markdown(&mut bench, "Projects/Flumen/Log")
            .contains("- 26 Nov 2026: Built the sync prototype. (Claude Code)"),
    );

    // The Log's own lines win over the Always line: their form and what
    // follows the date.
    let mut bench = set_up();
    let flumen = bench.world.flumen;
    bench.page(
        "Log",
        "# Log\n\n- 25.11.2026 - Started.",
        Some(flumen),
        false,
        &[],
    );
    let line = bench.ok("log", json!({ "text": "Went on." }));
    assert_eq!(line["entry"], "26.11.2026 - Went on. (Claude Code)");
    bench.assert_nothing_private();
}

#[test]
fn notes_made_by_kind_lay_out_place_and_log_themselves() {
    let mut bench = set_up();
    let plan = bench.ok(
        "create_page",
        json!({ "kind": "plan", "title": "Merge plan", "goal": "Keep notes the same on two PCs.", "steps": ["Pick a sync format", "Upload changes"], "open_questions": ["How are conflicts shown?"] }),
    );
    assert_eq!(plan["path"], "Projects/Flumen/Plans/Merge plan");
    assert_eq!(plan["logged"], true);
    assert_eq!(
        markdown(&mut bench, "Projects/Flumen/Plans/Merge plan").trim_end(),
        "## Goal\n\nKeep notes the same on two PCs.\n\n## Steps\n\n- [ ] Pick a sync format\n- [ ] Upload changes\n\n## Open questions\n\n- How are conflicts shown?"
    );
    let research = bench.ok(
        "create_page",
        json!({ "kind": "research", "title": "Sync options", "question": "Which sync?", "findings": "CRDTs merge on their own.", "sources": ["Automerge https://automerge.org"], "log": false }),
    );
    assert_eq!(research["path"], "Projects/Flumen/Research/Sync options");
    assert!(research.get("logged").is_none());
    assert!(
        markdown(&mut bench, "Projects/Flumen/Research/Sync options")
            .contains("[Automerge](https://automerge.org)")
    );
    let topic = bench.ok(
        "create_page",
        json!({ "kind": "topic", "topic": "Rust", "title": "Error handling", "summary": "How errors are handled.", "points": ["Use ?"] }),
    );
    assert_eq!(topic["path"], "Topics/Rust/Error handling");
    assert!(
        topic.get("logged").is_none(),
        "a topic note is in no project"
    );
    let log = markdown(&mut bench, "Projects/Flumen/Log");
    assert!(
        log.contains("- 26 Nov 2026: Saved the plan [[Merge plan]]. (Claude Code)")
            && log.contains("(Claude Code)"),
        "{log}"
    );
    assert!(!log.contains("Sync options"), "log: false: {log}");

    // The Index's own section names lay it out.
    let mut bench = set_up();
    let index = bench.ok("read", json!({ "note": "Index" }));
    let id = index["id"].as_str().unwrap().to_owned();
    bench.ok(
        "edit_page",
        json!({ "note": id, "ops": [{ "op": "replace", "find": "Plan: Goal, Steps (a checklist), Open questions.", "with": "Plan: Aim, Tasks (a checklist), Risks." }] }),
    );
    bench.ok("create_page", json!({ "kind": "plan", "title": "Ship plan", "goal": "Ship it.", "steps": ["Tag"], "open_questions": ["When?"] }));
    let md = markdown(&mut bench, "Projects/Flumen/Plans/Ship plan");
    assert!(
        md.contains("## Aim") && md.contains("## Tasks") && md.contains("## Risks"),
        "{md}"
    );

    // A plan needs a project: the refusal gives the call to make.
    bench.work_in("Nowhere");
    let err = bench.err(
        "create_page",
        json!({ "kind": "plan", "title": "Lost plan", "goal": "x" }),
    );
    assert!(
        err.starts_with("project: a plan goes in a project")
            && err.contains("project=\"Projects/Orbit\""),
        "{err}"
    );
    let err = bench.err("create_page", json!({ "title": "Mixed", "goal": "x" }));
    assert!(
        err.starts_with("goal: it is a part of a plan note"),
        "{err}"
    );
    bench.assert_nothing_private();
}

#[test]
fn a_decision_from_its_parts_starts_with_its_status_and_logs_itself() {
    let mut bench = set_up();
    let made = bench.ok(
        "decide",
        json!({ "title": "Keep versions in SQLite", "context": "Restores must be atomic.", "options": ["Files", "Rows in SQLite"], "decision": "Keep versions as rows in SQLite.", "consequences": ["Backups hold the history too."] }),
    );
    assert_eq!(
        made["path"],
        "Projects/Flumen/Decisions/D-0001 Keep versions in SQLite"
    );
    assert_eq!(made["logged"], true);
    let md = markdown(
        &mut bench,
        "Projects/Flumen/Decisions/D-0001 Keep versions in SQLite",
    );
    assert!(
        md.contains("Status: accepted, 26 Nov 2026.\n\n## Context\n\nRestores must be atomic.\n\n## Options\n\n- Files\n- Rows in SQLite\n\n## Decision\n\nKeep versions as rows in SQLite.\n\n## Consequences\n\n- Backups hold the history too."),
        "{md}"
    );
    let log = markdown(&mut bench, "Projects/Flumen/Log");
    assert!(
        log.contains("- 26 Nov 2026: Decided [[D-0001 Keep versions in SQLite]]. (Claude Code)"),
        "{log}"
    );
    // No parts and no markdown: the refusal shows a call.
    let err = bench.err("decide", json!({ "title": "Nothing" }));
    assert!(
        err.starts_with("decision: give what was decided") && err.contains("flumen decide"),
        "{err}"
    );
    let quiet = bench.ok(
        "decide",
        json!({ "title": "Quiet one", "decision": "Yes.", "status": "proposed", "log": false }),
    );
    assert!(quiet.get("logged").is_none());
    assert!(
        markdown(&mut bench, "Projects/Flumen/Decisions/D-0002 Quiet one")
            .contains("Status: proposed, 26 Nov 2026.")
    );
}

#[test]
fn a_ticked_step_logs_itself_and_a_same_title_is_caught() {
    let mut bench = set_up();
    let ticked = bench.ok(
        "tick",
        json!({ "step": "M1 Notes", "add_after": "M1.5 Import" }),
    );
    assert_eq!(ticked["logged"], true);
    let log = markdown(&mut bench, "Projects/Flumen/Log");
    assert!(
        log.contains("Ticked M1 Notes in [[Roadmap]]") && log.contains("; added M1.5 Import."),
        "{log}"
    );
    // Ticking what is ticked already is no news.
    let again = bench.ok("tick", json!({ "step": "M1 Notes" }));
    assert!(again.get("logged").is_none());

    // The same title in that folder: refused with the call to make.
    let err = bench.err(
        "create_page",
        json!({ "title": "roadmap", "markdown": "- [ ] M3" }),
    );
    assert!(
        err.starts_with("title: \"Projects/Flumen/Roadmap\" exists; change it with flumen edit_page note=\"Projects/Flumen/Roadmap\"")
            && err.contains("if_exists=\"append\""),
        "{err}"
    );
    let added = bench.ok(
        "create_page",
        json!({ "title": "Roadmap", "markdown": "- [ ] M3 Search", "if_exists": "append" }),
    );
    assert_eq!(
        added,
        json!({ "path": "Projects/Flumen/Roadmap", "appended": 1 })
    );
    assert!(
        markdown(&mut bench, "Projects/Flumen/Roadmap")
            .trim_end()
            .ends_with("- [ ] M3 Search")
    );
    // Over the MCP the call is shown as the MCP takes it.
    bench.client = json!({ "app": "claude", "via": "mcp" });
    let err = bench.err(
        "create_page",
        json!({ "title": "Roadmap", "folder": "Projects/Flumen", "markdown": "x" }),
    );
    assert!(
        err.contains("edit_page {\"note\":\"Projects/Flumen/Roadmap\""),
        "{err}"
    );
    bench.assert_nothing_private();
}

#[test]
fn browse_answers_a_missing_folder_and_lists_small_folders_by_themselves() {
    let mut bench = set_up();
    let missing = bench.ok("browse", json!({ "folder": "Projects/Flumen/Research" }));
    assert_eq!(missing["exists"], false);
    assert_eq!(missing["parent"], "Projects/Flumen");
    assert!(missing["saved"].as_str().unwrap().contains("first save"));
    assert!(
        missing["notes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["path"] == "Projects/Flumen/Roadmap"),
        "{missing}"
    );
    // The project's overview in one call: Plans holds one note, listed.
    let start = bench.ok("browse", json!({}));
    let plans = start["folders"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["path"] == "Projects/Flumen/Plans")
        .unwrap()
        .clone();
    assert_eq!(plans["notes"], json!(["Sync plan"]));
    assert!(
        !start.to_string().contains(&bench.world.roadmap.to_string()),
        "no ids"
    );
    let full = bench.ok("browse", json!({ "detail": "full" }));
    assert!(full.to_string().contains(&bench.world.roadmap.to_string()));
    // A path too deep is still refused.
    let deep = bench.err(
        "browse",
        json!({ "folder": "a/b/c/d/e/f/g/h/i/j/k/l/m/n/o/p/q/r/s/t/u" }),
    );
    assert!(deep.starts_with("folder: "), "{deep}");
    bench.assert_nothing_private();
}

#[test]
fn read_takes_several_notes_and_a_missing_one_gets_the_nearest() {
    let mut bench = set_up();
    let both = bench.ok(
        "read",
        json!({ "note": ["Projects/Flumen/Roadmap", "Projects/Flumen/Plans/Sync plan"] }),
    );
    let notes = both["notes"].as_array().unwrap();
    assert_eq!(notes.len(), 2);
    assert_eq!(notes[1]["path"], "Projects/Flumen/Plans/Sync plan");
    // Comma-separated, with one not there: it says so in its place.
    let some = bench.ok(
        "read",
        json!({ "note": "Projects/Flumen/Roadmap, Projects/Flumen/Sync plna" }),
    );
    let notes = some["notes"].as_array().unwrap();
    assert_eq!(notes[0]["path"], "Projects/Flumen/Roadmap");
    assert_eq!(notes[1]["exists"], json!(false), "{}", notes[1]);
    assert_eq!(notes[1]["nearest"][0], "Projects/Flumen/Plans/Sync plan");
    // A note not made yet is an answer, not a failure: agents read a
    // Preferences topic before they make it.
    let missing = bench.ok("read", json!({ "note": "Roadmapp" }));
    assert_eq!(missing["exists"], json!(false));
    assert_eq!(missing["saved"], "made on the first save");
    assert_eq!(missing["nearest"][0], "Projects/Flumen/Roadmap");
    let topic = bench.ok("read", json!({ "note": "Preferences/Python" }));
    assert_eq!(
        (topic["note"].clone(), topic["exists"].clone()),
        (json!("Preferences/Python"), json!(false))
    );
    // The edit tools still refuse a note that isn't there.
    for (tool, args) in [
        (
            "edit_page",
            json!({ "note": "Preferences/Python", "append": "- x" }),
        ),
        ("tick", json!({ "note": "Preferences/Python", "step": "x" })),
        (
            "edit_canvas",
            json!({ "note": "Preferences/Python", "remove": ["x"] }),
        ),
    ] {
        let err = bench.err(tool, args);
        assert!(err.starts_with("note: no visible note"), "{tool}: {err}");
    }
    let many: Vec<String> = (0..11).map(|n| format!("n{n}")).collect();
    assert!(
        bench
            .err("read", json!({ "note": many }))
            .contains("at most 10")
    );
    // view is read with render now.
    let view = bench.err("view", json!({ "note": "x" }));
    assert!(view.contains("render=true"), "{view}");
    bench.assert_nothing_private();
}

#[test]
fn the_timer_starts_for_a_task_with_a_length_in_one_call() {
    let mut bench = Bench::new();
    bench.ok("create_task", json!({ "title": "Renew my passport" }));
    let started = bench.ok(
        "timer",
        json!({ "action": "start", "minutes": 25, "task": "renew my passport" }),
    );
    assert_eq!(started["state"], "running");
    assert_eq!(started["mode"], "countdown");
    assert_eq!(started["remaining_seconds"], 25 * 60);
    assert_eq!(started["tasks"], json!(["Renew my passport"]));
    // While it runs, a length waits for a stop.
    let busy = bench.err("timer", json!({ "minutes": 10 }));
    assert!(
        busy.starts_with("minutes: the timer is running") && busy.contains("action=\"stop\""),
        "{busy}"
    );
    bench.ok("timer", json!({ "action": "stop" }));
    // A Pomodoro keeps the user's length.
    let pomodoro = bench.err(
        "timer",
        json!({ "action": "start", "mode": "pomodoro", "minutes": 25 }),
    );
    assert!(
        pomodoro.starts_with("minutes: a length runs as a countdown"),
        "{pomodoro}"
    );
    // A task that isn't there says how to make it.
    let none = bench.err("timer", json!({ "action": "start", "task": "Buy a boat" }));
    assert!(
        none.contains("flumen create_task title=\"Buy a boat\""),
        "{none}"
    );
    // Idle, with a length set, it says how long a countdown would run.
    let set = bench.ok("timer", json!({ "minutes": 40 }));
    assert_eq!(
        (set["state"].clone(), set["minutes"].clone()),
        (json!("idle"), json!(40))
    );
}

#[test]
fn every_write_answers_in_300_characters() {
    let mut bench = set_up();
    bench.ok("create_task", json!({ "title": "Renew my passport" }));
    let writes: Vec<(&str, Value)> = vec![
        (
            "create_page",
            json!({ "title": "Release notes", "markdown": "# Release\n\n- One\n- Two", "tags": ["release"] }),
        ),
        (
            "create_page",
            json!({ "kind": "plan", "title": "Import plan", "goal": "Bring notes in from Obsidian.", "steps": ["Read the vault", "Map the links"] }),
        ),
        (
            "edit_page",
            json!({ "note": "Projects/Flumen/Release notes", "ops": [{ "op": "append", "markdown": "- Three" }] }),
        ),
        (
            "edit_page",
            json!({ "note": "Projects/Flumen/Release notes", "append": "?? What is a lifetime?
How long a reference stays valid." }),
        ),
        (
            "edit_page",
            json!({ "note": "Projects/Flumen/Release notes", "ops": [{ "op": "cards", "cards": [{ "question": "What does Box hold?", "answer": "A value on the heap." }, { "question": "What is Rc?", "answer": "A shared pointer." }] }] }),
        ),
        (
            "edit_page",
            json!({ "note": "Projects/Flumen/Release notes", "ops": [{ "op": "change", "find": "Three", "markdown": "- Three, now with a much longer line than the one it had before it was changed" }, { "op": "replace", "find": "One", "with": "First" }, { "op": "remove", "find": "Two" }] }),
        ),
        (
            "create_page",
            json!({ "kind": "preference", "topic": "Rust", "rule": "Use anyhow for errors in binaries, and thiserror in libraries that others depend on." }),
        ),
        (
            "create_page",
            json!({ "kind": "preference", "rules": ["Answer in English.", "Use metric units."] }),
        ),
        ("note", json!({ "text": "Call the bank about the card." })),
        (
            "log",
            json!({ "text": "Built the sync prototype in [[Projects/Flumen/Plans/Sync plan]]." }),
        ),
        (
            "decide",
            json!({ "title": "Keep versions in SQLite", "context": "Restores must be atomic.", "decision": "Keep versions as rows." }),
        ),
        (
            "tick",
            json!({ "step": "M1 Notes", "add_after": "M1.5 Import" }),
        ),
        (
            "organize",
            json!({ "notes": ["Projects/Flumen/Release notes"], "move_to": "Archive/2026", "add_tags": ["old"] }),
        ),
        ("trash", json!({ "notes": ["Archive/2026/Release notes"] })),
        (
            "create_task",
            json!({ "title": "Pay the rent", "due": "2026-12-01", "estimate": "15m" }),
        ),
        (
            "update_task",
            json!({ "task": "Pay the rent", "done": true }),
        ),
        (
            "timer",
            json!({ "action": "start", "minutes": 25, "task": "Renew my passport" }),
        ),
    ];
    for (tool, args) in writes {
        let text = reply_text(&mut bench, tool, args);
        eprintln!("{tool} {}: {text}", text.len());
        assert!(
            text.len() <= 300,
            "{tool} answers in {} characters: {text}",
            text.len()
        );
    }
}

#[test]
fn refusals_name_the_field_and_the_call_to_make() {
    let mut bench = Bench::new();
    // No project: the call with project.
    let err = bench.err("log", json!({ "text": "x" }));
    assert!(
        err.starts_with("project: ") && err.contains("project=\"Projects/Orbit\""),
        "{err}"
    );
    let err = bench.err("decide", json!({ "title": "x", "decision": "y" }));
    assert!(
        err.starts_with("project: ") && err.contains("project=\"Projects/Orbit\""),
        "{err}"
    );
    // A kind without its title.
    let err = bench.err("create_page", json!({ "kind": "plan", "goal": "x" }));
    assert!(
        err.starts_with("title: ") && err.contains("flumen create_page"),
        "{err}"
    );
    // A topic without its topic.
    let err = bench.err(
        "create_page",
        json!({ "kind": "topic", "title": "x", "summary": "y" }),
    );
    assert!(
        err.starts_with("topic: ") && err.contains("topic=\"Rust\""),
        "{err}"
    );
    // A tick with no Roadmap names note and shows the call.
    bench.ok(
        "create_page",
        json!({ "title": "Index", "folder": "Projects/Atlas", "markdown": "Atlas." }),
    );
    bench.work_in("Atlas");
    let err = bench.err("tick", json!({ "step": "Upload changes" }));
    assert!(
        err.starts_with("note: ") && err.contains("flumen tick"),
        "{err}"
    );
}

#[test]
fn a_diagram_made_in_a_project_adds_its_log_line() {
    let mut bench = set_up();
    let canvas = json!({ "nodes": [{ "id": "edit", "text": "Edit" }, { "id": "upload", "text": "Upload" }], "edges": [{ "fromNode": "edit", "toNode": "upload" }] });
    let made = bench.ok(
        "create_canvas",
        json!({ "title": "Sync flow", "canvas": canvas }),
    );
    assert_eq!(made["path"], "Projects/Flumen/Diagrams/Sync flow");
    assert_eq!(made["logged"], true, "{made}");
    let log = markdown(&mut bench, "Projects/Flumen/Log");
    assert!(
        log.contains("- 26 Nov 2026: Made the diagram [[")
            && log.contains("Sync flow]]. (Claude Code)"),
        "{log}"
    );
    // log: false leaves it out, and a diagram outside the project has none.
    let quiet = bench.ok(
        "create_canvas",
        json!({ "title": "Quiet flow", "canvas": canvas, "log": false }),
    );
    assert!(quiet.get("logged").is_none(), "{quiet}");
    let elsewhere = bench.ok(
        "create_canvas",
        json!({ "title": "Borrow flow", "folder": "Topics/Rust", "canvas": canvas }),
    );
    assert!(elsewhere.get("logged").is_none(), "{elsewhere}");
    let log = markdown(&mut bench, "Projects/Flumen/Log");
    assert!(
        !log.contains("Quiet flow") && !log.contains("Borrow flow"),
        "{log}"
    );
    bench.assert_nothing_private();
}

#[test]
fn a_diagram_given_a_project_goes_to_its_diagrams_place() {
    let mut bench = set_up();
    bench.ok(
        "create_page",
        json!({ "title": "Index", "folder": "Projects/Orbit", "markdown": "Orbit: the game.\n\n## Places\n- Diagrams: Drawings" }),
    );
    let canvas = json!({ "nodes": [{ "id": "a", "text": "Launch" }, { "id": "b", "text": "Orbit" }], "edges": [{ "fromNode": "a", "toNode": "b" }] });
    // Another project than the app's own, by its name, with its own place.
    let made = bench.ok(
        "create_canvas",
        json!({ "title": "Flight", "project": "Orbit", "canvas": canvas }),
    );
    assert_eq!(made["path"], "Projects/Orbit/Drawings/Flight", "{made}");
    assert_eq!(made["logged"], true, "{made}");
    assert!(markdown(&mut bench, "Projects/Orbit/Log").contains("Flight]]. (Claude Code)"));
    // The app's own project gets no line: it has no Log yet.
    let read = bench.ok("read", json!({ "note": "Projects/Flumen/Log" }));
    assert_eq!(read["exists"], json!(false), "{read}");
    // A folder and a project are two places: refused.
    let err = bench.err(
        "create_canvas",
        json!({ "title": "Two", "project": "Orbit", "folder": "Topics", "canvas": canvas }),
    );
    assert!(
        err.starts_with("project: a diagram goes in folder or in project"),
        "{err}"
    );
    // A project that isn't there reads as one.
    let err = bench.err(
        "create_canvas",
        json!({ "title": "Gone", "project": "Projects/Nowhere", "canvas": canvas }),
    );
    assert!(err.starts_with("project: "), "{err}");
    bench.assert_nothing_private();
}

#[test]
fn edit_page_appends_markdown_and_cards_without_an_ops_list() {
    let mut bench = set_up();
    let page = "# Rust cards\n\n## Basics\n\n- Ownership\n\n## More\n\n- Traits";
    bench.ok(
        "create_page",
        json!({ "title": "Rust cards", "folder": "Topics/Rust", "markdown": page }),
    );
    let note = "Topics/Rust/Rust cards";
    // A card is `?? ` Markdown, added at the end.
    let text = reply_text(
        &mut bench,
        "edit_page",
        json!({ "note": note, "append": "?? What is a lifetime?\nHow long a reference stays valid." }),
    );
    assert!(text.len() <= 300, "{text}");
    let added: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(added["path"], note);
    assert!(
        added.get("id").is_none() && added.get("added_first").is_none(),
        "{text}"
    );
    let after = markdown(&mut bench, note);
    let traits = after.find("- Traits").unwrap();
    let card = after.find("What is a lifetime?").expect("the card");
    assert!(card > traits, "{after}");
    let read = bench.ok("read", json!({ "note": note }));
    assert_eq!(read["cards"]["count"], json!(1), "{read}");
    // Under a heading: at the end of its section.
    bench.ok(
        "edit_page",
        json!({ "note": note, "under": "Basics", "append": "- Borrowing" }),
    );
    let after = markdown(&mut bench, note);
    let (borrowing, more) = (
        after.find("- Borrowing").unwrap(),
        after.find("## More").unwrap(),
    );
    assert!(
        after.find("- Ownership").unwrap() < borrowing && borrowing < more,
        "{after}"
    );
    // With ops too, append comes last; detail full gives the ids.
    let full = bench.ok(
        "edit_page",
        json!({ "note": note, "ops": [{ "op": "replace", "find": "Traits", "with": "Traits and generics" }], "append": "- Macros", "detail": "full" }),
    );
    assert!(
        full["id"].is_string() && full["added_first"]["id"].is_string(),
        "{full}"
    );
    let end = markdown(&mut bench, note);
    assert!(end.trim_end().ends_with("- Macros"), "{end}");
    // A slip names the field and what to give.
    let err = bench.err("edit_page", json!({ "note": note, "under": "Basics" }));
    assert!(err.starts_with("under: it goes with append"), "{err}");
    let err = bench.err("edit_page", json!({ "note": note }));
    assert!(err.starts_with("append: give append"), "{err}");
    let err = bench.err(
        "edit_page",
        json!({ "note": note, "under": "Nowhere", "append": "- x" }),
    );
    assert!(err.starts_with("append.under: no heading"), "{err}");
    bench.assert_nothing_private();
}

#[test]
fn a_project_s_preference_goes_under_preferences_in_its_index_in_one_call() {
    let mut bench = set_up();
    // The Index has the heading: the line goes at the end of its section.
    let saved = bench.ok(
        "create_page",
        json!({ "kind": "preference", "project": "Projects/Flumen", "rule": "Run cargo fmt before a commit" }),
    );
    assert_eq!(
        (saved["path"].clone(), saved["added"].clone()),
        (json!("Projects/Flumen/Index"), json!(1)),
        "{saved}"
    );
    let index = markdown(&mut bench, "Projects/Flumen/Index");
    assert!(
        index.trim_end().ends_with(
            "- Keep .rs files CRLF.\n- Run cargo fmt before a commit. (26 Nov 2026, Claude Code)"
        ),
        "{index}"
    );
    // Again: no second line.
    let again = bench.ok(
        "create_page",
        json!({ "kind": "preference", "project": "Flumen", "rule": "run cargo fmt before a commit." }),
    );
    assert_eq!(again["already"], json!(1), "{again}");
    // An Index with no such heading gets one, after what it holds, and the
    // section ends before a heading that follows.
    bench.ok(
        "create_page",
        json!({ "title": "Index", "folder": "Projects/Orbit", "markdown": "Orbit: the game.\n\n## Notes\n- Ships in spring." }),
    );
    bench.ok(
        "create_page",
        json!({ "kind": "preference", "project": "Projects/Orbit", "rules": ["Use metric units.", "Name levels by number."] }),
    );
    let orbit = markdown(&mut bench, "Projects/Orbit/Index");
    assert!(
        orbit.trim_end().ends_with(
            "- Ships in spring.\n\n## Preferences\n\n- Use metric units. (26 Nov 2026, Claude Code)\n- Name levels by number. (26 Nov 2026, Claude Code)"
        ),
        "{orbit}"
    );
    bench.ok(
        "edit_page",
        json!({ "note": "Projects/Orbit/Index", "append": "## Later\n- Port to consoles." }),
    );
    bench.ok(
        "create_page",
        json!({ "kind": "preference", "project": "Projects/Orbit", "rule": "Keep saves small." }),
    );
    let orbit = markdown(&mut bench, "Projects/Orbit/Index");
    assert!(
        orbit.contains("- Name levels by number. (26 Nov 2026, Claude Code)\n- Keep saves small. (26 Nov 2026, Claude Code)\n\n## Later"),
        "{orbit}"
    );
    // A project with no Index gets one holding the section.
    bench.ok(
        "create_page",
        json!({ "title": "Plan", "folder": "Projects/Comet", "markdown": "A plan." }),
    );
    let made = bench.ok(
        "create_page",
        json!({ "kind": "preference", "project": "Projects/Comet", "rule": "Write in British English." }),
    );
    assert_eq!(made["made"], json!(true), "{made}");
    assert_eq!(
        markdown(&mut bench, "Projects/Comet/Index").trim_end(),
        "## Preferences\n\n- Write in British English. (26 Nov 2026, Claude Code)"
    );
    // A topic and a project are two places: refused.
    let err = bench.err(
        "create_page",
        json!({ "kind": "preference", "project": "Projects/Orbit", "topic": "Rust", "rule": "x" }),
    );
    assert!(err.starts_with("topic: a project's preference"), "{err}");
    bench.assert_nothing_private();
}

#[test]
fn a_preference_is_one_call_dated_signed_and_never_twice() {
    let mut bench = set_up();
    // A topic: its line, in the user's date form and with the app.
    let rule = "Use anyhow for errors in binaries";
    let text = reply_text(
        &mut bench,
        "create_page",
        json!({ "kind": "preference", "topic": "Rust", "rule": rule }),
    );
    assert!(text.len() <= 300, "{text}");
    let saved: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        (saved["path"].clone(), saved["added"].clone()),
        (json!("Preferences/Rust"), json!(1))
    );
    let rust = markdown(&mut bench, "Preferences/Rust");
    assert!(
        rust.contains("- Use thiserror for errors.")
            && rust.contains("- Use anyhow for errors in binaries. (26 Nov 2026, Claude Code)"),
        "{rust}"
    );
    // The same line again, in other words' case, isn't added twice.
    let again = bench.ok(
        "create_page",
        json!({ "kind": "preference", "topic": "rust", "rule": "use anyhow for errors in binaries." }),
    );
    assert_eq!(
        (again["added"].clone(), again["already"].clone()),
        (json!(0), json!(1))
    );
    assert_eq!(markdown(&mut bench, "Preferences/Rust"), rust);
    // A topic not there yet is made, and found by read after.
    let made = bench.ok(
        "create_page",
        json!({ "kind": "preference", "topic": "Preferences/Python", "rules": ["Use uv, not pip.", "- Type every function"] }),
    );
    assert_eq!(
        (
            made["path"].clone(),
            made["made"].clone(),
            made["added"].clone()
        ),
        (json!("Preferences/Python"), json!(true), json!(2))
    );
    assert!(
        markdown(&mut bench, "Preferences/Python")
            .contains("- Type every function. (26 Nov 2026, Claude Code)")
    );
    // No topic: Always, which holds 8 lines and takes 2 more.
    let always = bench.ok(
        "create_page",
        json!({ "kind": "preference", "rules": ["Answer in English.", "Use metric units."] }),
    );
    assert_eq!(
        (always["path"].clone(), always["added"].clone()),
        (json!("Preferences/Index"), json!(2))
    );
    // A line it holds is no news, even full.
    let held = bench.ok(
        "create_page",
        json!({ "kind": "preference", "rule": "Use PowerShell, not bash." }),
    );
    assert_eq!(held["already"], json!(1));
    // An eleventh is refused, with the topic call to make.
    let full = bench.err(
        "create_page",
        json!({ "kind": "preference", "rule": "Prefer ripgrep to grep." }),
    );
    assert!(
        full.starts_with("topic: Always (Preferences/Index) holds 10 of its 10 lines")
            && full.contains("flumen create_page kind=\"preference\" topic=\"Shell\" rule=\"Prefer ripgrep to grep.\""),
        "{full}"
    );
    // Slips name the field and the call.
    let err = bench.err(
        "create_page",
        json!({ "kind": "preference", "title": "Rust", "rule": "x" }),
    );
    assert!(err.starts_with("title: a preference takes rule"), "{err}");
    let err = bench.err("create_page", json!({ "title": "x", "rule": "y" }));
    assert!(err.starts_with("rule: it is a preference's"), "{err}");
    let err = bench.err(
        "create_page",
        json!({ "kind": "preference", "topic": "Rust" }),
    );
    assert!(err.starts_with("rule: give the preference"), "{err}");
    let err = bench.err(
        "create_page",
        json!({ "kind": "preference", "rule": "one\ntwo" }),
    );
    assert!(err.starts_with("rule: a preference is one line"), "{err}");
    bench.assert_nothing_private();
}

#[test]
fn the_timer_runs_for_the_open_task_of_a_title_and_never_a_done_one() {
    let mut bench = Bench::new();
    let done = bench.ok("create_task", json!({ "title": "Passport" }));
    let done_id = done["id"].as_str().unwrap().to_owned();
    bench.ok("update_task", json!({ "task": done_id, "done": true }));
    // Only the done one has the title: the timer says so, and how to go on.
    let err = bench.err("timer", json!({ "action": "start", "task": "Passport" }));
    assert!(
        err.starts_with("task: \"Passport\" is done; reopen it with")
            && err.contains(&done_id)
            && err.contains("create_task title=\"Passport\""),
        "{err}"
    );
    assert_eq!(bench.ok("timer", json!({}))["state"], "idle");
    // A done and an open task of one title: the open one, not ambiguous.
    let open = bench.ok("create_task", json!({ "title": "Passport" }));
    let started = bench.ok("timer", json!({ "action": "start", "task": "passport" }));
    assert_eq!(started["state"], "running", "{started}");
    assert_eq!(started["tasks"], json!(["Passport"]));
    bench.ok("timer", json!({ "action": "stop" }));
    // update_task by title takes the open one too.
    bench.ok(
        "update_task",
        json!({ "task": "Passport", "due": "2026-12-01" }),
    );
    let tasks = bench.ok("tasks", json!({}));
    assert!(
        tasks.to_string().contains(open["id"].as_str().unwrap()),
        "{tasks}"
    );
    // Two open ones are still ambiguous.
    bench.ok("create_task", json!({ "title": "Passport" }));
    let err = bench.err("timer", json!({ "action": "start", "task": "Passport" }));
    assert!(
        err.starts_with("task: 2 tasks are titled \"Passport\""),
        "{err}"
    );
}
