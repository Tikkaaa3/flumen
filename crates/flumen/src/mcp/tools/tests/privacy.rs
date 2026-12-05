//! Nothing private comes out: by id, by path, in counts, in listings, in
//! search lines, in links, in the context, or in an error; a strict
//! connection stays in its project; and access that is off stays off.

use flumen_model::{
    CanvasNodeSpec, CanvasSpec, LinkTarget, Marks, NodeCard, SpaceId, parse_markdown,
};
use serde_json::{Value, json};

use super::{Bench, all_on};
use crate::mcp::NotesAccess;
use crate::mcp::settings::{ConnectionSettings, McpSettings, WayIn};
use crate::mcp::tools::SavedFilter;

/// The names of a list of `{path, ..}` entries.
fn paths(list: &Value) -> Vec<String> {
    list.as_array()
        .into_iter()
        .flatten()
        .map(|item| match item {
            Value::String(path) => path.clone(),
            other => other["path"].as_str().unwrap_or_default().to_owned(),
        })
        .collect()
}

/// A shared note space in `Projects/Flumen` holding a note card to each
/// private note, each keeping that note's title as a card the user made
/// keeps it, and one to `Sync plan`, which the agent sees.
fn board_of_cards(bench: &mut Bench) -> SpaceId {
    let w = &bench.world;
    let shown = [
        (w.hidden_idea, "Hidden idea"),
        (w.hidden_draft, "Hidden draft"),
        (w.hidden_day, "Hidden day"),
        (w.hidden_plan, "Hidden plan"),
        (w.hidden_loose, "Hidden loose"),
        (w.sync_plan, "Sync plan"),
    ];
    let flumen = w.flumen;
    let now = bench.host.now;
    let lib = bench.host.library();
    let nodes = shown
        .iter()
        .enumerate()
        .map(|(n, (target, title))| CanvasNodeSpec {
            key: Some(format!("card{n}")),
            x: (n as f32) * 320.,
            y: 0.,
            width: 280.,
            height: None,
            border: None,
            markdown: String::new(),
            layer: None,
            image: None,
            alt: String::new(),
            fill: None,
            card: Some(NodeCard::Note {
                target: *target,
                title: (*title).to_owned(),
            }),
        })
        .collect();
    let spec = CanvasSpec {
        nodes,
        ..CanvasSpec::default()
    };
    let measure = |_: &flumen_model::Document, _| [0., 0.];
    let made = lib
        .create_ai_canvas(Some("Board"), spec, "ai", &[], &measure, now)
        .unwrap();
    lib.set_space_folder(made.space_id, Some(flumen)).unwrap();
    made.space_id
}

#[test]
fn a_note_card_to_a_private_note_says_note_card_and_nothing_more() {
    a_note_card_to_a_private_note_says_note_card_and_nothing_more_as(true);
    a_note_card_to_a_private_note_says_note_card_and_nothing_more_as(false);
}

/// For a caller whose code proves its app (`true`), or one that proves
/// nothing, which no connection is strict for here.
fn a_note_card_to_a_private_note_says_note_card_and_nothing_more_as(proven: bool) {
    let mut bench = Bench::caller(proven);
    let board = board_of_cards(&mut bench);
    let sync_plan = bench.world.sync_plan;
    bench.host.reopen();
    let path = "Projects/Flumen/Board";

    // read in every shape: the text, the JSON in full, and its blocks.
    let text = bench.ok("read", json!({ "note": path }));
    let boxes = text["boxes"].to_string();
    assert_eq!(boxes.matches("note card").count(), 6, "{boxes}");
    assert!(
        boxes.contains("note card Projects/Flumen/Plans/Sync plan"),
        "{boxes}"
    );
    assert_eq!(paths(&text["links"]), ["Projects/Flumen/Plans/Sync plan"]);
    let full = bench.ok("read", json!({ "note": path, "detail": "full" }));
    let nodes = full["canvas"]["nodes"].as_array().unwrap();
    let notes: Vec<&Value> = nodes.iter().filter_map(|node| node.get("note")).collect();
    assert_eq!(notes, [&json!("Projects/Flumen/Plans/Sync plan")]);
    assert!(
        nodes.iter().all(|node| node["card"] == "note card"),
        "{nodes:?}"
    );
    bench.ok("read", json!({ "note": path, "blocks": true }));
    bench.ok("read", json!({ "note": board.to_string(), "render": true }));
    // The picture's cards: only the note the agent sees is named.
    let scope = flumen_model::AiScope::new("ai");
    let shows: Vec<SpaceId> = {
        let lib = bench.host.library();
        let doc = lib.document(board).unwrap().clone();
        crate::mcp::tools::view::picture_cards(lib, &doc, &scope)
            .into_keys()
            .collect()
    };
    assert_eq!(shows, vec![sync_plan], "the picture names no private note");

    // search finds the board by nothing a card shows.
    for query in ["Hidden", "xylophone", "note card"] {
        let found = bench.ok("search", json!({ "query": query }));
        assert_eq!(found["total"], json!(0), "{query}: {found}");
    }

    // create_canvas and edit_canvas: a card to a private note is refused
    // as a missing note is, and the replies name none of the board's.
    let made = bench.ok(
        "create_canvas",
        json!({ "detail": "full", "title": "Second board", "canvas": { "nodes": [{ "id": "plan", "note": "Projects/Flumen/Plans/Sync plan" }] } }),
    );
    assert!(made.to_string().contains("note card"), "{made}");
    // A card by the key a read gave it, which says nothing of its note.
    let first = text["boxes"][0]
        .as_str()
        .unwrap()
        .split(':')
        .next()
        .unwrap()
        .to_owned();
    assert!(first.starts_with("note_card"), "{first}");
    let moved = bench.ok(
        "edit_canvas",
        json!({ "detail": "full", "note": path, "update_nodes": [{ "id": first, "x": 40, "y": 600 }] }),
    );
    assert!(moved.to_string().contains("note card"), "{moved}");
    let hidden = bench.err(
        "edit_canvas",
        json!({ "note": path, "add_nodes": [{ "id": "more", "note": "Projects/Secret stuff/Hidden idea" }] }),
    );
    let missing = bench.err(
        "edit_canvas",
        json!({ "note": path, "add_nodes": [{ "id": "more", "note": "Projects/Secret stuff/No such note" }] }),
    );
    assert_eq!(
        hidden.replace("Hidden idea", "X"),
        missing.replace("No such note", "X")
    );
    bench.err(
        "create_canvas",
        json!({ "title": "Third", "canvas": { "nodes": [{ "id": "a", "note": "Hidden loose" }] } }),
    );
    // What the calls sent comes back in their errors alone.
    bench.said = bench
        .said
        .replace("Projects/Secret stuff/Hidden idea", "")
        .replace("Hidden loose", "")
        .replace("Secret stuff", "");
    bench.assert_nothing_private();
}

#[test]
fn no_tool_gives_a_private_note_folder_or_name_by_id_or_by_path() {
    no_tool_gives_a_private_note_folder_or_name_by_id_or_by_path_as(true);
    no_tool_gives_a_private_note_folder_or_name_by_id_or_by_path_as(false);
}

/// For a caller whose code proves its app (`true`), or one that proves
/// nothing, which no connection is strict for here.
fn no_tool_gives_a_private_note_folder_or_name_by_id_or_by_path_as(proven: bool) {
    let mut bench = Bench::caller(proven);
    let w = &bench.world;
    let (hidden_idea, hidden_loose, hidden_day) = (
        w.hidden_idea.to_string(),
        w.hidden_loose.to_string(),
        w.hidden_day.to_string(),
    );
    let (sync_plan, vault) = (w.sync_plan, w.vault);
    // A visible note links to a private one, and a private one links to a
    // visible one; a task and the timer's pick name a private note too.
    let now = bench.host.now;
    let hidden_plan = bench.world.hidden_plan;
    let linking = bench.page(
        "Linking",
        "See the plan.",
        Some(bench.world.flumen),
        false,
        &[],
    );
    {
        let lib = bench.host.library();
        let link = |lib: &mut crate::shell::AppLibrary, from, to| {
            let text = "points over there";
            let marks = Marks::plain(text.len() as u32)
                .with_links(
                    text,
                    vec![flumen_model::LinkSpan {
                        start: 0,
                        end: 6,
                        target: LinkTarget::Note(to),
                    }],
                )
                .unwrap();
            lib.import_cards(from, vec![(text.to_owned(), marks)], now)
                .unwrap();
        };
        link(lib, linking, hidden_plan);
        link(lib, hidden_plan, sync_plan);
        let task = lib.add_task("Call the bank", None, now).unwrap();
        lib.link_task(task, hidden_plan);
        lib.link_task(task, sync_plan);
    }
    // A saved filter over private notes alone, and one that matches both.
    let (private_tag, plan_tag) = {
        let lib = bench.host.library();
        let id = |lib: &crate::shell::AppLibrary, name: &str| {
            lib.tags().find(|t| t.name().as_str() == name).unwrap().id()
        };
        (id(lib, "privatetag"), id(lib, "plan"))
    };
    bench.host.filters = vec![
        SavedFilter {
            name: "Hidden things".into(),
            kind: None,
            tags: vec![private_tag],
        },
        SavedFilter {
            name: "Plans".into(),
            kind: None,
            tags: vec![plan_tag],
        },
    ];
    // The notes' text is read from the database, as after a restart.
    bench.host.reopen();

    // browse: the trimmed tree, with counts of visible notes only.
    let top = bench.ok("browse", json!({ "folder": "", "depth": 4 }));
    assert_eq!(
        paths(&top["folders"]),
        [
            "Diary",
            "Projects",
            "Projects/Flumen",
            "Projects/Flumen/Plans"
        ]
    );
    let count = |path: &str, key: &str| {
        top["folders"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["path"] == path)
            .unwrap()[key]
            .clone()
    };
    assert_eq!(count("Projects", "notes"), json!(0), "its draft is private");
    assert_eq!(count("Projects", "folders"), json!(1));
    assert_eq!(count("Diary", "notes"), json!(1));
    assert_eq!(count("Projects/Flumen", "notes"), json!(2));
    let listed = paths(&top["notes"]);
    assert!(listed.contains(&"Loose note".to_owned()), "{listed:?}");
    assert!(
        listed.contains(&"Diary/Tagged day".to_owned()),
        "{listed:?}"
    );
    assert_eq!(listed.len(), 5, "{listed:?}");
    let start = bench.ok("browse", json!({}));
    assert_eq!(start["filters"], json!(["Plans"]));
    assert_eq!(start["tags"], json!([{ "tag": "plan", "notes": 1 }]));
    assert_eq!(paths(&start["recent"]).len(), 5);
    bench.ok("browse", json!({ "folder": "Diary" }));
    bench.ok("browse", json!({ "filter": "plans" }));
    // A private folder reads as one that isn't there: made on the first
    // save, with its visible parent listed.
    let private = bench
        .ok("browse", json!({ "folder": "Projects/Secret stuff" }))
        .to_string();
    let missing = bench.ok("browse", json!({ "folder": "Projects/No such folder" }));
    assert_eq!(
        private.replace("Secret stuff", "X"),
        missing.to_string().replace("No such folder", "X")
    );
    assert_eq!(
        (missing["exists"].clone(), missing["parent"].clone()),
        (json!(false), json!("Projects"))
    );
    let private = bench
        .ok("browse", json!({ "folder": "Vault/Inner" }))
        .to_string();
    let missing = bench
        .ok("browse", json!({ "folder": "Nowhere/Inner" }))
        .to_string();
    assert_eq!(
        private.replace("Vault", "X"),
        missing.replace("Nowhere", "X")
    );
    bench.said = bench
        .said
        .replace("Secret stuff", "")
        .replace("Vault/Inner", "");
    let filter = bench.err("browse", json!({ "filter": "Hidden things" }));
    assert_eq!(
        filter.replace("Hidden things", "X"),
        bench
            .err("browse", json!({ "filter": "No such" }))
            .replace("No such", "X")
    );
    bench.said.clear();

    // search: private text, private titles, private tags find nothing.
    for query in ["xylophone", "Hidden", "nobody may read"] {
        let found = bench.ok("search", json!({ "query": query }));
        assert_eq!(found["total"], json!(0), "{query}");
        assert_eq!(found["hits"], json!([]));
    }
    let tagged = bench.ok("search", json!({ "query": "plan", "tags": ["privatetag"] }));
    assert_eq!(tagged["total"], json!(0));
    let found = bench.ok("search", json!({ "query": "plan" }));
    assert!(!paths(&found["hits"]).is_empty());
    bench.err("search", json!({ "query": "plan", "folder": "Vault" }));
    bench.err(
        "search",
        json!({ "query": "plan", "filter": "Hidden things" }),
    );
    bench.said.clear();

    // read: a private note by id or by path is a note that isn't there.
    let made_up = "01a20000-0000-7000-8000-000000000000";
    let by_id = bench.err("read", json!({ "note": hidden_idea }));
    let no_id = bench.err("read", json!({ "note": made_up }));
    assert_eq!(
        by_id.replace(&hidden_idea, "X"),
        no_id.replace(made_up, "X")
    );
    // By path it answers as a note not made yet. The nearest titles come
    // from the name asked and the visible notes alone, so they are left
    // out of the comparison.
    let bare = |mut answer: Value| {
        answer.as_object_mut().unwrap().remove("nearest");
        answer.to_string()
    };
    let by_path = bench.ok(
        "read",
        json!({ "note": "Projects/Secret stuff/Hidden idea" }),
    );
    let no_path = bench.ok(
        "read",
        json!({ "note": "Projects/Secret stuff/No such note" }),
    );
    assert_eq!(by_path["exists"], json!(false), "{by_path}");
    assert_eq!(
        bare(by_path).replace("Hidden idea", "X"),
        bare(no_path).replace("No such note", "X")
    );
    // A private note is never offered as the nearest.
    let near = bench.ok("read", json!({ "note": "Hidden ide" }));
    assert!(
        !near.to_string().to_lowercase().contains("hidden idea"),
        "{near}"
    );
    let by_path = bench.ok("read", json!({ "note": "Hidden loose" }));
    assert_eq!(
        bare(by_path).replace("Hidden loose", "X"),
        bare(bench.ok("read", json!({ "note": "No such" }))).replace("No such", "X")
    );
    let day = bench.ok("read", json!({ "note": "Diary/Hidden day" }));
    assert_eq!(day["exists"], json!(false), "{day}");
    // In a read of several, each answers in its place, the same way.
    let both = bench.ok(
        "read",
        json!({ "note": ["Projects/Flumen/Plans/Sync plan", "Diary/Hidden day"] }),
    );
    assert_eq!(both["notes"][0]["path"], "Projects/Flumen/Plans/Sync plan");
    assert_eq!(both["notes"][1], day);
    // Links to and from private notes are left out.
    let linking_read = bench.ok(
        "read",
        json!({ "note": "Projects/Flumen/Linking", "blocks": true, "detail": "full" }),
    );
    assert_eq!(linking_read["links"], json!([]));
    let plan = bench.ok("read", json!({ "note": sync_plan.to_string() }));
    assert_eq!(plan["linked_from"], json!([]));
    assert_eq!(plan["path"], "Projects/Flumen/Plans/Sync plan");
    bench.said = bench
        .said
        .replace(&hidden_idea, "")
        .replace("Hidden idea", "");
    bench.said = bench
        .said
        .replace("Hidden loose", "")
        .replace("Hidden day", "");
    bench.said = bench.said.replace("Secret stuff", "");
    bench.assert_nothing_private();
    bench.said.clear();

    // Every other tool that takes a note refuses a private one the same way.
    for (tool, args) in [
        ("read", json!({ "note": hidden_idea, "render": true })),
        ("read", json!({ "note": "Hidden loose", "render": true })),
        (
            "edit_page",
            json!({ "note": hidden_loose, "ops": [{ "op": "append", "markdown": "x" }] }),
        ),
        (
            "edit_page",
            json!({ "note": "Diary/Hidden day", "ops": [{ "op": "replace", "find": "xylophone", "with": "x" }] }),
        ),
        (
            "edit_canvas",
            json!({ "detail": "full", "note": hidden_idea, "remove": ["x"] }),
        ),
        (
            "organize",
            json!({ "notes": [hidden_day], "add_tags": ["ai"] }),
        ),
        (
            "organize",
            json!({ "notes": ["Loose note", "Hidden loose"], "move_to": "Projects/Flumen" }),
        ),
        (
            "organize",
            json!({ "notes": ["Hidden loose"], "rename": "Mine now" }),
        ),
        ("trash", json!({ "notes": ["Loose note", hidden_idea] })),
        ("restore", json!({ "notes": [hidden_idea] })),
    ] {
        let err = bench.err(tool, args);
        assert!(err.contains("no visible note"), "{tool}: {err}");
    }
    // One bad note and nothing moved, was tagged, or went to the Trash.
    let lib = bench.host.library();
    assert!(lib.space(bench.world.loose).unwrap().is_active());
    assert_eq!(lib.space_folder(bench.world.loose), None);
    for hidden in [bench.world.hidden_day, bench.world.hidden_loose] {
        let note = lib.space(hidden).unwrap();
        assert!(note.is_active() && !lib.is_ai_note(hidden, "ai"));
        assert_ne!(note.title().unwrap().as_str(), "Mine now");
    }
    // A trashed private note stays out of the Trash's list and search.
    let now = bench.host.now;
    bench
        .host
        .library()
        .trash_space(bench.world.hidden_draft, now);
    assert_eq!(
        bench.ok("browse", json!({ "trash": true }))["notes"],
        json!([])
    );
    let in_trash = bench.ok("search", json!({ "query": "xylophone", "in_trash": true }));
    assert_eq!(in_trash["total"], json!(0));
    bench.err("restore", json!({ "notes": ["Projects/Hidden draft"] }));
    bench.err(
        "read",
        json!({ "note": bench.world.hidden_draft.to_string() }),
    );
    // Tasks and the timer name only notes this connection sees.
    let tasks = bench.ok("tasks", json!({ "detail": "full" }));
    assert_eq!(
        tasks["tasks"][0]["notes"],
        json!(["Projects/Flumen/Plans/Sync plan"])
    );
    let _ = bench.host.library().set_picks(
        Default::default(),
        [hidden_plan, sync_plan].into_iter().collect(),
        now,
    );
    let timer = bench.ok("timer", json!({}));
    assert_eq!(timer["notes"], json!(["Projects/Flumen/Plans/Sync plan"]));
    bench.ok("context", json!({ "model": "Test model" }));
    for said in ["Hidden loose", "Hidden draft", "Hidden day"] {
        bench.said = bench.said.replace(said, "");
    }
    bench.said = bench
        .said
        .replace(&hidden_idea, "")
        .replace(&hidden_loose, "");
    bench.said = bench.said.replace(&hidden_day, "");
    bench.said = bench
        .said
        .replace(&bench.world.hidden_draft.to_string(), "");
    bench.assert_nothing_private();

    // A folder an agent asks for that has the name of a private one: the
    // reply says so, as agreed, and nothing is made or shared.
    let err = bench.err(
        "create_page",
        json!({ "title": "New", "markdown": "x", "folder": "Vault/Sub" }),
    );
    assert_eq!(
        err,
        "folder: You have a private folder named \"Vault\" here. Ask the user to share it in Flumen (right-click it, Share with AI), or pick another name."
    );
    let err = bench.err(
        "organize",
        json!({ "notes": ["Loose note"], "move_to": "Vault" }),
    );
    assert!(
        err.starts_with("move_to: You have a private folder named \"Vault\""),
        "{err}"
    );
    let lib = bench.host.library();
    assert!(!lib.folder_shared(vault));
    assert_eq!(lib.space_folder(bench.world.loose), None);
    assert_eq!(lib.folders().filter(|f| f.name() == "Sub").count(), 0);
}

#[test]
fn no_tool_shares_a_folder_or_makes_a_private_note_visible() {
    no_tool_shares_a_folder_or_makes_a_private_note_visible_as(true);
    no_tool_shares_a_folder_or_makes_a_private_note_visible_as(false);
}

/// For a caller whose code proves its app (`true`), or one that proves
/// nothing, which no connection is strict for here.
fn no_tool_shares_a_folder_or_makes_a_private_note_visible_as(proven: bool) {
    let mut bench = Bench::caller(proven);
    let lib = bench.host.library();
    let shared_before: Vec<_> = lib
        .folders()
        .filter(|f| f.shared_with_ai())
        .map(|f| f.id())
        .collect();
    let scope = flumen_model::AiScope::new("ai");
    let visible_before: Vec<_> = lib
        .ai_visible_notes(&scope)
        .iter()
        .map(|n| n.id())
        .collect();
    // Writes of every kind, into folders that show by name only.
    bench.ok(
        "create_page",
        json!({ "title": "In diary", "markdown": "x", "folder": "Diary", "tags": ["privatetag"] }),
    );
    bench.ok(
        "create_page",
        json!({ "title": "In projects", "markdown": "x", "folder": "Projects" }),
    );
    bench.ok(
        "organize",
        json!({ "notes": ["Projects/Flumen/Roadmap"], "move_to": "Diary", "add_tags": ["privatetag"] }),
    );
    bench.ok(
        "organize",
        json!({ "notes": ["Loose note"], "move_to": "Projects/Flumen/New/Deep" }),
    );
    let lib = bench.host.library();
    // The folders that were private are private still; only folders the
    // agent made are shared.
    for folder in lib.folders() {
        let made_now = matches!(folder.name(), "New" | "Deep");
        assert_eq!(
            folder.shared_with_ai(),
            shared_before.contains(&folder.id()) || made_now,
            "{}",
            folder.name()
        );
    }
    // The notes it made and moved show; every note that was private is
    // private still, whatever tags it shares with them.
    let visible: Vec<_> = lib
        .ai_visible_notes(&scope)
        .iter()
        .map(|n| n.id())
        .collect();
    assert_eq!(visible.len(), visible_before.len() + 2);
    for hidden in [
        bench.world.hidden_idea,
        bench.world.hidden_draft,
        bench.world.hidden_day,
        bench.world.hidden_plan,
        bench.world.hidden_loose,
    ] {
        assert!(!visible.contains(&hidden));
    }
    // Out of a shared folder a note an agent moves keeps the tag, and one
    // in a shared folder carries it, as the tag alone shares a note.
    assert!(lib.is_ai_note(bench.world.roadmap, "ai"));
    assert!(lib.is_ai_note(bench.world.sync_plan, "ai"));
    // The tag that shares a note never comes off through a tool.
    let err = bench.err(
        "organize",
        json!({ "notes": ["Diary/Roadmap"], "remove_tags": ["ai"] }),
    );
    assert!(
        err.contains("#ai is what shares \"Diary/Roadmap\" with AI apps"),
        "{err}"
    );
    assert!(bench.host.library().is_ai_note(bench.world.roadmap, "ai"));
}

#[test]
fn with_the_trash_off_a_note_in_it_reads_as_gone() {
    let mut bench = Bench::new();
    let note = bench.page("Binned plan", "Text.", None, true, &[]);
    let now = bench.host.now;
    bench.host.library().trash_space(note, now);
    bench.settings.allow_trash = false;
    let err = bench.err("read", json!({ "note": "Binned plan" }));
    assert!(!err.to_lowercase().contains("trash"), "{err}");
    bench.settings.allow_trash = true;
    let err = bench.err("read", json!({ "note": "Binned plan" }));
    assert!(err.contains("Trash"), "with the Trash on it says so: {err}");
}

#[test]
fn a_strict_connection_is_not_left_by_naming_another_app() {
    let mut bench = Bench::new();
    bench.connect(Some("Projects/Flumen"), true);
    // Its own code: its project.
    let own = bench.ok("browse", json!({}));
    assert_eq!(own["folder"], "Projects/Flumen");
    // `flumen --app terminal`, or Codex's name, from the strict app's shell
    // with its code: still the strict app, whatever it names.
    let code = bench.settings.codes["claude"].clone();
    bench.client = json!({ "app": "terminal", "via": "command", "connection": code });
    let named = bench.ok("browse", json!({}));
    assert_eq!(named["folder"], "Projects/Flumen");
    // With no code, or a wrong one: the most restrictive scope, nothing,
    // even working in a folder named like a shared project.
    for client in [
        json!({ "app": "terminal", "via": "command", "connection": null, "cwd": r"C:\Work\Flumen" }),
        json!({ "app": "codex", "via": "command", "connection": "0".repeat(64), "cwd": r"D:\src\flumen" }),
        json!({ "app": "unknown", "via": "mcp", "cwd": r"C:\Work\Flumen" }),
    ] {
        bench.client = client.clone();
        let err = bench.err("browse", json!({}));
        assert!(err.contains("strict"), "{client}: {err}");
        let found = bench.ok("search", json!({ "query": "plan" }));
        assert_eq!(found["hits"], json!([]), "{client}");
    }
    bench.assert_nothing_private();
}

#[test]
fn a_strict_connection_sees_and_changes_only_its_project() {
    let mut bench = Bench::new();
    let prefs = {
        let now = bench.host.now;
        let lib = bench.host.library();
        let prefs = lib.create_folder("Preferences", None, now).unwrap();
        lib.set_folder_shared(prefs, true, now).unwrap();
        prefs
    };
    bench.page(
        "Index",
        "- Use PowerShell, not bash.",
        Some(prefs),
        false,
        &[],
    );
    bench.page("Rust", "- Use anyhow.", Some(prefs), false, &[]);
    bench.page(
        "Index",
        "Flumen is a notes app.",
        Some(bench.world.flumen),
        false,
        &[],
    );
    bench.connect(Some("Projects/Flumen"), true);

    let start = bench.ok("browse", json!({}));
    assert_eq!(start["folder"], "Projects/Flumen");
    assert_eq!(start["index"], "Flumen is a notes app.");
    assert_eq!(paths(&start["folders"]), ["Projects/Flumen/Plans"]);
    assert!(
        paths(&start["recent"])
            .iter()
            .all(|p| p.starts_with("Projects/Flumen/"))
    );
    let outside = bench.err("browse", json!({ "folder": "" }));
    assert!(outside.contains("this connection is strict"), "{outside}");
    bench.err("browse", json!({ "folder": "Diary" }));
    // Visible to other connections, and not there for this one.
    for note in ["Loose note", "Diary/Tagged day", "Preferences/Rust"] {
        let err = bench.err("read", json!({ "note": note }));
        assert!(err.starts_with("note: no visible note"), "{err}");
    }
    let by_id = bench.err("read", json!({ "note": bench.world.loose.to_string() }));
    assert!(by_id.starts_with("note: no visible note"), "{by_id}");
    let found = bench.ok("search", json!({ "query": "loose thought" }));
    assert_eq!(found["total"], json!(0));
    let found = bench.ok("search", json!({ "query": "sync" }));
    assert!(
        paths(&found["hits"])
            .iter()
            .all(|p| p.starts_with("Projects/Flumen/")),
        "{found}"
    );
    // New notes go to the project, and nowhere outside it.
    let made = bench.ok("create_page", json!({ "title": "Notes", "markdown": "x" }));
    assert_eq!(made["path"], "Projects/Flumen/Notes");
    for folder in ["", "Diary", "Topics/New"] {
        let err = bench.err(
            "create_page",
            json!({ "title": "Out", "markdown": "x", "folder": folder }),
        );
        assert!(err.starts_with("folder: "), "{err}");
    }
    let err = bench.err(
        "organize",
        json!({ "notes": ["Projects/Flumen/Notes"], "move_to": "Diary" }),
    );
    assert!(err.contains("outside the project folder"), "{err}");
    bench.err("trash", json!({ "notes": ["Loose note"] }));
    bench.err(
        "edit_page",
        json!({ "note": "Loose note", "ops": [{ "op": "append", "markdown": "x" }] }),
    );
    // The user's instructions still come; the topics, which it can't read,
    // don't.
    let context = bench.ok("context", json!({}));
    assert_eq!(context["project"]["path"], "Projects/Flumen");
    assert_eq!(context["project"]["strict"], true);
    assert_eq!(context["project"]["index"], "Flumen is a notes app.");
    assert_eq!(context["always"], json!(["Use PowerShell, not bash."]));
    assert!(context.get("topics").is_none(), "{context}");
    assert_eq!(context["save_to"], "Projects/Flumen");

    // Strict with a project that doesn't show, or with none, sees nothing.
    for project in [Some("Vault"), Some("No such"), None] {
        bench.connect(project, true);
        let err = bench.err("browse", json!({}));
        assert!(err.contains("strict and has no project folder"), "{err}");
        assert_eq!(bench.ok("search", json!({ "query": "sync" }))["total"], 0);
        bench.err("read", json!({ "note": "Projects/Flumen/Roadmap" }));
        bench.err("create_page", json!({ "title": "x", "markdown": "x" }));
    }
    let note = bench.ok("context", json!({}));
    assert!(note["note"].as_str().unwrap().contains("sees no notes"));
    bench.assert_nothing_private();

    // Without a connection in Settings, the project is the visible folder
    // named after the one the app works in, and nothing is held to it.
    bench.settings.connections.clear();
    bench.client = json!({ "app": "codex", "via": "mcp", "cwd": "D:\\src\\flumen\\" });
    let start = bench.ok("browse", json!({}));
    assert_eq!(start["folder"], "Projects/Flumen");
    bench.ok("read", json!({ "note": "Loose note" }));
    let found = bench.ok("search", json!({ "query": "note sync thought" }));
    assert_eq!(found["total"], 0);
    // The project's notes come first, and the rest still come.
    let found = bench.ok("search", json!({ "query": "the" }));
    assert!(
        paths(&found["hits"])[0].starts_with("Projects/Flumen/"),
        "{found}"
    );
}

#[test]
fn access_that_is_off_refuses_and_isnt_listed() {
    access_that_is_off_refuses_and_isnt_listed_as(true);
    access_that_is_off_refuses_and_isnt_listed_as(false);
}

/// For a caller whose code proves its app (`true`), or one that proves
/// nothing, which no connection is strict for here.
fn access_that_is_off_refuses_and_isnt_listed_as(proven: bool) {
    let mut bench = Bench::caller(proven);
    let listed = |bench: &mut Bench| -> Vec<String> {
        bench.request("tools/list", json!({}))["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| tool["name"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(listed(&mut bench).len(), 20);

    // Read only: every write is refused, and nothing changed.
    bench.settings = crate::mcp::McpSettings {
        notes_access: NotesAccess::ReadOnly,
        ..all_on()
    };
    let canvas = bench.host.now;
    let _ = canvas;
    for (tool, args) in [
        ("create_page", json!({ "title": "x", "markdown": "x" })),
        (
            "create_canvas",
            json!({ "detail": "full", "canvas": { "nodes": [{ "text": "x" }] } }),
        ),
        (
            "edit_page",
            json!({ "note": "Loose note", "ops": [{ "op": "append", "markdown": "x" }] }),
        ),
        (
            "edit_canvas",
            json!({ "detail": "full", "note": "Loose note", "remove": ["x"] }),
        ),
        (
            "organize",
            json!({ "notes": ["Loose note"], "rename": "x" }),
        ),
        ("trash", json!({ "notes": ["Loose note"] })),
        ("restore", json!({ "notes": ["Loose note"] })),
    ] {
        let err = bench.err(tool, args);
        assert!(err.contains("only read notes"), "{tool}: {err}");
        assert!(!listed(&mut bench).contains(&tool.to_owned()), "{tool}");
    }
    let loose = bench.ok("read", json!({ "note": "Loose note" }));
    assert_eq!(
        loose["markdown"].as_str().unwrap().trim(),
        "A loose thought."
    );
    assert_eq!(bench.ok("context", json!({}))["access"]["notes"], "read");
    // A task whose title is a note's checklist line can't change that note.
    let task = {
        let now = bench.host.now;
        let roadmap = bench.world.roadmap;
        let lib = bench.host.library();
        let block = lib.document(roadmap).unwrap().get(0).unwrap().id();
        lib.promote_line(roadmap, block, now).unwrap()
    };
    let err = bench.err(
        "update_task",
        json!({ "task": task.to_string(), "done": true }),
    );
    assert!(err.contains("a note this connection can't edit"), "{err}");
    bench.ok(
        "update_task",
        json!({ "task": task.to_string(), "due": "2026-12-01" }),
    );

    // Notes off: no note tool works, and context gives no note's text.
    bench.settings = crate::mcp::McpSettings {
        notes_access: NotesAccess::Off,
        ..all_on()
    };
    for (tool, args) in [
        ("browse", json!({})),
        ("search", json!({ "query": "sync" })),
        ("read", json!({ "note": "Loose note" })),
        ("read", json!({ "note": "Loose note", "render": true })),
    ] {
        let err = bench.err(tool, args);
        assert!(err.contains("notes are off"), "{tool}: {err}");
    }
    assert_eq!(
        listed(&mut bench),
        ["context", "tasks", "create_task", "update_task", "timer"]
    );
    let context = bench.ok("context", json!({}));
    assert_eq!(
        context["access"],
        json!({ "notes": "off", "tasks": true, "timer": true, "trash": false })
    );
    assert_eq!(context["always"], json!([]));
    assert_eq!(context["project"], Value::Null);
    // A task that is a note's checklist line is that note's text, so with
    // notes off it isn't listed.
    let tasks = bench.ok("tasks", json!({ "detail": "full" }));
    assert_eq!(tasks["tasks"], json!([]));

    // Tasks, the timer, and the Trash each off.
    bench.settings = crate::mcp::McpSettings {
        allow_tasks: false,
        allow_timer: false,
        allow_trash: false,
        ..all_on()
    };
    assert!(bench.err("tasks", json!({})).contains("tasks are off"));
    assert!(
        bench
            .err("create_task", json!({ "title": "x" }))
            .contains("tasks are off")
    );
    assert!(bench.err("timer", json!({})).contains("the timer is off"));
    assert!(
        bench
            .err("trash", json!({ "notes": ["Loose note"] }))
            .contains("the Trash is off")
    );
    assert!(
        bench
            .err("browse", json!({ "trash": true }))
            .contains("the Trash is off")
    );
    assert!(
        bench
            .err("search", json!({ "query": "x", "in_trash": true }))
            .contains("the Trash is off")
    );
    assert!(
        bench
            .host
            .library()
            .space(bench.world.loose)
            .unwrap()
            .is_active()
    );
    // Local AI off: nothing answers.
    bench.settings.enabled = false;
    let reply = bench.request("tools/list", json!({}));
    assert_eq!(reply["ok"], false);
    let reply = bench.request("tools/call", json!({ "name": "browse", "arguments": {} }));
    assert_eq!(reply["ok"], false);
    let _ = parse_markdown("");
}

#[test]
fn an_agent_finds_a_shared_note_in_the_trash_and_restores_it() {
    an_agent_finds_a_shared_note_in_the_trash_and_restores_it_as(true);
    an_agent_finds_a_shared_note_in_the_trash_and_restores_it_as(false);
}

/// For a caller whose code proves its app (`true`), or one that proves
/// nothing, which no connection is strict for here.
fn an_agent_finds_a_shared_note_in_the_trash_and_restores_it_as(proven: bool) {
    let mut bench = Bench::caller(proven);
    // `Roadmap` is in the shared `Projects/Flumen`, which tagged it.
    let trashed = bench.ok("trash", json!({ "notes": ["Projects/Flumen/Roadmap"] }));
    assert_eq!(trashed["trashed"][0]["path"], "Projects/Flumen/Roadmap");
    let trash = bench.ok("browse", json!({ "trash": true })).to_string();
    assert!(trash.contains("Roadmap"), "{trash}");
    bench.ok("restore", json!({ "notes": ["Projects/Flumen/Roadmap"] }));
    bench.ok("read", json!({ "note": "Projects/Flumen/Roadmap" }));
    // Trashed again and then unshared by the user, it drops out of sight
    // in the Trash too.
    bench.ok("trash", json!({ "notes": ["Projects/Flumen/Roadmap"] }));
    let now = bench.host.now;
    let flumen = bench.world.flumen;
    let lib = bench.host.library();
    assert!(lib.is_ai_note(bench.world.sync_plan, "ai"));
    lib.set_folder_shared(flumen, false, now).unwrap();
    assert!(!lib.is_ai_note(bench.world.sync_plan, "ai"));
    let trash = bench.ok("browse", json!({ "trash": true })).to_string();
    assert!(!trash.contains("Roadmap"), "{trash}");
    let err = bench.err("restore", json!({ "notes": ["Projects/Flumen/Roadmap"] }));
    assert!(err.contains("no visible note"), "{err}");
    bench.assert_nothing_private();
}

#[test]
fn a_caller_with_no_code_never_picks_a_project_by_its_folder() {
    let mut bench = Bench::new();
    bench.connect(Some("Projects/Flumen"), true);
    // Another app with no code, working in a folder named like the strict
    // app's project, or like the shared project: nothing.
    for client in [
        json!({ "app": "codex", "via": "command", "connection": null, "cwd": r"C:\Work\Flumen" }),
        json!({ "app": "claude", "via": "command", "connection": null, "cwd": r"C:\Work\Flumen" }),
        json!({ "app": "unknown", "via": "mcp", "cwd": r"C:\Work\Flumen" }),
    ] {
        bench.client = client.clone();
        let err = bench.err("browse", json!({}));
        assert!(err.contains("strict"), "{client}: {err}");
        let found = bench.ok("search", json!({ "query": "plan" }));
        assert_eq!(found["hits"], json!([]), "{client}");
        bench.err("read", json!({ "note": "Projects/Flumen/Roadmap" }));
        // The scope itself: strict, with no project.
        let caller = crate::mcp::tools::Client::from_request(Some(&client), &bench.settings);
        let scope = caller.scope(bench.host.library(), &bench.settings);
        assert!(scope.strict, "{client}");
        assert_eq!(scope.project, None, "{client}");
    }
    // With none strict, a caller that proves nothing sees what every
    // connection sees: the shared notes, and nothing private.
    bench.connect(Some("Projects/Flumen"), false);
    bench.client =
        json!({ "app": "codex", "via": "command", "connection": null, "cwd": r"C:\Work\Flumen" });
    let found = bench.ok("search", json!({ "query": "plan" }));
    assert!(!found["hits"].as_array().unwrap().is_empty());
    bench.ok("read", json!({ "note": "Projects/Flumen/Roadmap" }));
    bench.assert_nothing_private();
}

#[test]
fn a_strict_app_on_the_repo_folder_name_waits_for_the_user_to_allow_its_project() {
    let mut bench = Bench::new();
    let atlas = {
        let now = bench.host.now;
        let lib = bench.host.library();
        let projects = lib
            .folders()
            .find(|f| f.name() == "Projects")
            .map(|f| f.id())
            .unwrap();
        let atlas = lib.create_folder("Atlas", Some(projects), now).unwrap();
        lib.set_folder_shared(atlas, true, now).unwrap();
        atlas
    };
    bench.page("Atlas notes", "Atlas only.", Some(atlas), false, &[]);
    bench.connect(None, true);
    bench.client = json!({ "app": "claude", "via": "command", "cwd": r"C:\Work\Flumen" });
    // Even a list asks: what it asks for waits, and the app sees nothing.
    bench.request("tools/list", json!({}));
    assert_eq!(
        bench.settings.connections["claude"].asks.as_deref(),
        Some("Projects/Flumen"),
        "the ask waits in Settings"
    );
    assert_eq!(bench.settings.connections["claude"].project, None);
    let first = bench.err("browse", json!({}));
    assert!(first.contains("allow the project it asks for"), "{first}");
    let found = bench.ok("search", json!({ "query": "roadmap" }));
    assert_eq!(found["hits"], json!([]));
    // Another folder later doesn't change what it asked for.
    bench.client = json!({ "app": "claude", "via": "command", "cwd": r"C:\Work\Atlas" });
    bench.err("browse", json!({}));
    assert_eq!(
        bench.settings.connections["claude"].asks.as_deref(),
        Some("Projects/Flumen")
    );
    // The user allows it in Settings: that project, and no other.
    {
        let c = bench.settings.connections.get_mut("claude").unwrap();
        c.project = c.asks.take();
    }
    let later = bench.ok("browse", json!({}));
    assert_eq!(later["folder"], "Projects/Flumen");
    let found = bench.ok("search", json!({ "query": "atlas" }));
    assert_eq!(found["hits"], json!([]));
    // Saved and read back.
    let dir = bench.host.dir.0.clone();
    bench.settings.connections.get_mut("claude").unwrap().asks = Some("Projects/Atlas".into());
    bench.settings.save(&dir).unwrap();
    assert_eq!(
        McpSettings::load(&dir).connections["claude"]
            .asks
            .as_deref(),
        Some("Projects/Atlas")
    );
}

#[test]
fn a_code_another_app_inherits_gets_the_stricter_connection() {
    let mut bench = Bench::new();
    // Claude Code isn't strict; Codex is, to Projects/Flumen.
    bench.connect(None, false);
    bench.settings.connections.insert(
        "codex".into(),
        ConnectionSettings {
            project: Some("Projects/Flumen".into()),
            strict: true,
            ..ConnectionSettings::default()
        },
    );
    bench
        .settings
        .connected
        .insert("claude".into(), WayIn::Command);
    bench.settings.connected.insert("codex".into(), WayIn::Mcp);
    bench.ok("browse", json!({}));
    let code = bench.settings.codes["claude"].clone();
    // `codex exec` run from Claude Code's shell: the command it runs finds
    // Claude Code's markers first, so it runs as Claude Code with Claude
    // Code's code, and Codex's markers and process too. The client comes
    // from the command's own detection.
    let env_of = |pairs: &'static [(&'static str, &'static str)], code: String| {
        move |name: &str| match name {
            "FLUMEN_CONNECTION" => Some(code.clone()),
            _ => pairs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, v)| (*v).to_owned()),
        }
    };
    let env = env_of(
        &[
            ("AI_AGENT", "claude-code_2-1-332_agent"),
            ("CLAUDECODE", "1"),
            ("CODEX_THREAD_ID", "019a"),
        ],
        code.clone(),
    );
    let parents: Vec<String> = ["pwsh.exe", "codex.exe", "pwsh.exe", "claude.exe"]
        .map(str::to_owned)
        .into();
    bench.client = flumen_mcp::detect::command_client(
        flumen_mcp::detect::detect(&env, &parents),
        &flumen_mcp::detect::found(&env, &parents),
        Some(std::path::Path::new(r"C:\Work\Elsewhere")),
        env("FLUMEN_CONNECTION").as_deref(),
    );
    assert_eq!(bench.client["app"], "claude");
    let start = bench.ok("browse", json!({}));
    assert_eq!(start["folder"], "Projects/Flumen");
    let outside = bench.err("browse", json!({ "folder": "" }));
    assert!(outside.contains("strict"), "{outside}");
    let found = bench.ok("search", json!({ "query": "loose" }));
    assert_eq!(found["hits"], json!([]), "outside Codex's project");
    // Naming another app with `--app` doesn't hide Codex.
    bench.client["app"] = json!("terminal");
    bench.err("browse", json!({ "folder": "" }));
    // Claude Code itself, with its code and only its own markers, isn't
    // held.
    let own = env_of(&[("CLAUDECODE", "1")], code.clone());
    let parents_own: Vec<String> = ["pwsh.exe", "claude.exe"].map(str::to_owned).into();
    bench.client = flumen_mcp::detect::command_client(
        flumen_mcp::detect::detect(&own, &parents_own),
        &flumen_mcp::detect::found(&own, &parents_own),
        None,
        Some(&code),
    );
    bench.ok("browse", json!({ "folder": "" }));
}

#[test]
fn a_link_to_a_private_note_gives_its_title_nowhere() {
    let mut bench = Bench::new();
    let w = &bench.world;
    let (hidden, roadmap, flumen) = (w.hidden_idea, w.roadmap, w.flumen);
    let shared = bench.page("Shared plan", " and ", Some(flumen), false, &[]);
    // As the user links them: the private note by its title, then the
    // visible Roadmap, in one line.
    {
        let now = bench.host.now;
        let lib = bench.host.library();
        for (target, text) in [(roadmap, "Roadmap"), (hidden, "Hidden idea")] {
            let doc = lib.document(shared).unwrap();
            let start = doc.start().unwrap();
            let range = doc.range(start, start).unwrap();
            lib.edit(
                shared,
                flumen_model::Selected::Text(flumen_model::Selection::caret(start)),
                flumen_model::Edit::InsertLink {
                    range,
                    text: text.into(),
                    link: LinkTarget::Note(target),
                },
                now,
            )
            .unwrap();
        }
    }
    let read = bench.ok(
        "read",
        json!({ "note": "Projects/Flumen/Shared plan", "blocks": true }),
    );
    assert!(
        read["markdown"].as_str().unwrap().contains("private note"),
        "{read}"
    );
    // Linked from: the line that links to Roadmap names the private note
    // too.
    let roadmap_read = bench.ok("read", json!({ "note": "Projects/Flumen/Roadmap" }));
    let line = roadmap_read["linked_from"][0]["line"].as_str().unwrap();
    assert!(line.contains("private note"), "{roadmap_read}");
    // Search lines, and a picture of nothing: the words aren't there.
    let found = bench.ok("search", json!({ "query": "shared plan" }));
    assert!(
        !found.to_string().to_lowercase().contains("hidden idea"),
        "{found}"
    );
    bench.assert_nothing_private();
}

/// A visible note in Projects/Flumen whose one line links the private
/// `Hidden idea` by its title, between `before` and `after`, as the user
/// links it.
fn line_linking_hidden(bench: &mut Bench, title: &str, before: &str, after: &str) -> SpaceId {
    let flumen = bench.world.flumen;
    let hidden = bench.world.hidden_idea;
    let note = bench.page(title, after, Some(flumen), false, &[]);
    bench.user_link(note, hidden, "Hidden idea");
    if !before.is_empty() {
        let now = bench.host.now;
        let lib = bench.host.library();
        let doc = lib.document(note).unwrap();
        let start = doc.start().unwrap();
        let range = doc.range(start, start).unwrap();
        lib.edit(
            note,
            flumen_model::Selected::Text(flumen_model::Selection::caret(start)),
            flumen_model::Edit::Insert {
                range,
                text: before.into(),
                marks: flumen_model::MarkSet::EMPTY,
                by: flumen_model::InsertBy::Typing,
            },
            now,
        )
        .unwrap();
    }
    note
}

/// The private note's link in `note`'s first line: its words, if it is
/// still there.
fn hidden_link_words(bench: &mut Bench, note: SpaceId) -> Option<String> {
    let hidden = bench.world.hidden_idea;
    let lib = bench.host.library();
    let doc = lib.document(note).unwrap();
    doc.iter().find_map(|(block, _)| {
        block
            .marks()
            .links()
            .iter()
            .find(|link| link.target.note() == Some(hidden))
            .map(|link| block.text()[link.start as usize..link.end as usize].to_owned())
    })
}

#[test]
fn edit_page_matches_what_the_agent_read_and_keeps_a_private_link() {
    let mut bench = Bench::new();
    let note = line_linking_hidden(&mut bench, "Links", "the plan: ", ", which is the plan.");
    let path = "Projects/Flumen/Links";
    // The private title isn't in what the agent reads, so a find for its
    // words finds nothing, and changes nothing.
    for find in ["Hidden", "idea", "Hidden ide"] {
        let err = bench.err(
            "edit_page",
            json!({ "note": path, "ops": [{ "op": "replace", "find": find, "with": "x" }] }),
        );
        assert!(err.contains("isn't in"), "{find}: {err}");
    }
    // Two matches are quoted from what the agent read.
    let err = bench.err(
        "edit_page",
        json!({ "note": path, "ops": [{ "op": "replace", "find": "plan", "with": "aim" }] }),
    );
    assert!(err.contains(flumen_model::PRIVATE_LINK), "{err}");
    // What stands for the link can't be edited into.
    let err = bench.err(
        "edit_page",
        json!({ "note": path, "ops": [{ "op": "replace", "find": "private note, which", "with": "x, which" }] }),
    );
    assert!(
        err.contains("runs into a link to a note you can't see"),
        "{err}"
    );
    assert_eq!(
        hidden_link_words(&mut bench, note).as_deref(),
        Some("Hidden idea")
    );
    // A replace beside it works, and the link stays.
    bench.ok(
        "edit_page",
        json!({ "note": path, "ops": [{ "op": "replace", "find": "is the plan", "with": "is the aim" }] }),
    );
    assert_eq!(
        hidden_link_words(&mut bench, note).as_deref(),
        Some("Hidden idea")
    );
    // The block written back from what the agent read keeps the link.
    let read = bench.ok("read", json!({ "note": path, "blocks": true }));
    let block = read["blocks"][0]["id"].as_str().unwrap().to_owned();
    let md = read["markdown"]
        .as_str()
        .unwrap()
        .lines()
        .find(|line| line.contains(flumen_model::PRIVATE_LINK))
        .unwrap_or_else(|| panic!("{read}"))
        .to_owned();
    assert!(md.contains(flumen_model::PRIVATE_LINK), "{read}");
    bench.ok(
        "edit_page",
        json!({ "note": path, "ops": [{ "op": "change", "block": block, "markdown": format!("{md} Soon.") }] }),
    );
    assert_eq!(
        hidden_link_words(&mut bench, note).as_deref(),
        Some("Hidden idea"),
        "the user's link is kept"
    );
    let text = bench
        .host
        .library()
        .document(note)
        .unwrap()
        .get(0)
        .unwrap()
        .text()
        .to_owned();
    assert!(text.ends_with("Soon."), "{text}");
    assert!(!text.contains(flumen_model::PRIVATE_LINK), "{text}");
    bench.assert_nothing_private();
}

#[test]
fn edit_canvas_replies_name_no_private_note() {
    let mut bench = Bench::new();
    let board = board_of_cards(&mut bench);
    let board = board.to_string();
    let full = bench.ok("read", json!({ "note": board, "detail": "full" }));
    let nodes = full["canvas"]["nodes"].as_array().unwrap().clone();
    let id = |node: &Value| node["id"].as_str().unwrap().to_owned();
    let visible = nodes
        .iter()
        .find(|node| node.to_string().contains("Sync plan"))
        .map(id)
        .unwrap_or_else(|| panic!("{full}"));
    let hidden: Vec<String> = nodes
        .iter()
        .map(id)
        .filter(|node| *node != visible)
        .collect();
    bench.ok(
        "edit_canvas",
        json!({ "note": board, "update_nodes": [{ "id": hidden[1], "color": "red" }], "detail": "full" }),
    );
    // A card to a note the agent can't see stays, and the refusal names
    // nothing.
    let err = bench.err(
        "edit_canvas",
        json!({ "note": board, "remove": [hidden[0]], "detail": "full" }),
    );
    assert!(err.contains("link to a note you can't see"), "{err}");
    let removed = bench.ok(
        "edit_canvas",
        json!({ "note": board, "remove": [visible], "detail": "full" }),
    );
    assert!(removed.get("removed").is_some(), "{removed}");
    bench.assert_nothing_private();
}

#[test]
fn a_task_from_a_line_linking_a_private_note_names_it_nowhere() {
    let mut bench = Bench::new();
    let note = line_linking_hidden(&mut bench, "Todo", "", ", to ask about");
    let task = {
        let now = bench.host.now;
        let lib = bench.host.library();
        let block = lib.document(note).unwrap().get(0).unwrap().id();
        lib.apply_ai_page_ops(
            note,
            "ai",
            None,
            vec![flumen_model::PageOp::UpdateBlock {
                block_id: block,
                kind: Some(flumen_model::BlockKind::Check { done: false }),
                markdown: None,
                done: None,
                lang: None,
            }],
            now,
        )
        .unwrap();
        let task = lib.promote_line(note, block, now).unwrap();
        let _ = lib.set_picks([task].into_iter().collect(), Default::default(), now);
        task
    };
    let all = bench.ok("tasks", json!({ "include_done": true, "detail": "full" }));
    assert!(
        all.to_string().contains(flumen_model::PRIVATE_LINK),
        "{all}"
    );
    let timer = bench.ok("timer", json!({}));
    assert!(
        timer.to_string().contains(flumen_model::PRIVATE_LINK),
        "{timer}"
    );
    // Its note not in memory: the title still names no private note.
    bench.host.reopen();
    assert!(bench.host.library().task(task).is_some());
    bench.ok("tasks", json!({ "include_done": true }));
    bench.ok("timer", json!({}));
    bench.assert_nothing_private();
}

#[test]
fn a_private_links_words_find_no_visible_note() {
    let mut bench = Bench::new();
    line_linking_hidden(&mut bench, "Links", "the plan: ", ", which is the plan.");
    let found = bench.ok("search", json!({ "query": "hidden idea" }));
    assert_eq!(found["hits"], json!([]), "{found}");
    // Counted after the filter too: nothing says a hit was dropped.
    assert_eq!(found["total"], json!(0), "{found}");
    assert_eq!(found["truncated"], json!(false), "{found}");
    let found = bench.ok("search", json!({ "query": "plan links" }));
    assert!(!found["hits"].as_array().unwrap().is_empty(), "{found}");
    // Shown or not, a hit is counted only when it survives the filter.
    for limit in [1, 10] {
        let found = bench.ok("search", json!({ "query": "idea", "limit": limit }));
        let hits = found["hits"].as_array().unwrap().len();
        assert_eq!(found["total"], json!(hits), "{found}");
        assert_eq!(found["truncated"], json!(false), "{found}");
    }
    // In the Trash too.
    bench.ok("trash", json!({ "notes": ["Projects/Flumen/Links"] }));
    let found = bench.ok("search", json!({ "query": "hidden", "in_trash": true }));
    assert_eq!(found["hits"], json!([]), "{found}");
    bench.assert_nothing_private();
}

/// Every write that would change or drop a link to a note the agent
/// can't see is refused, whatever its way: a page `change` with Markdown
/// or with a kind alone, a removal, a canvas box's text, a relayout, and
/// a task's title. A write that leaves the link as it is goes through,
/// and the link stays where it was, its words and mark exactly.
#[test]
fn a_write_that_would_change_a_private_link_is_refused() {
    let mut bench = Bench::new();
    let note = line_linking_hidden(&mut bench, "Links", "the plan: ", ", which is the plan.");
    let path = "Projects/Flumen/Links";
    let read = bench.ok("read", json!({ "note": path, "blocks": true }));
    let block = read["blocks"][0]["id"].as_str().unwrap().to_owned();
    let md = read["markdown"]
        .as_str()
        .unwrap()
        .lines()
        .find(|line| line.contains(flumen_model::PRIVATE_LINK))
        .unwrap()
        .to_owned();
    let link_kept = |bench: &mut Bench| {
        assert_eq!(
            hidden_link_words(bench, note).as_deref(),
            Some("Hidden idea")
        );
    };
    // A kind of its own keeps the words and the mark.
    bench.ok(
        "edit_page",
        json!({ "note": path, "ops": [{ "op": "change", "block": block, "kind": "heading2" }] }),
    );
    link_kept(&mut bench);
    // The same text with a kind keeps them too.
    bench.ok(
        "edit_page",
        json!({ "note": path, "ops": [{ "op": "change", "block": block, "markdown": format!("> {md}") }] }),
    );
    link_kept(&mut bench);
    let refusals = [
        // Code holds no marks: the link would go.
        json!({ "op": "change", "block": block, "kind": "code" }),
        // Words changed on both sides of what stands for it.
        json!({ "op": "change", "block": block, "markdown": md.replace("the plan:", "the aim:").replace("which is", "that is") }),
        // Into it, and moved.
        json!({ "op": "change", "block": block, "markdown": md.replace(flumen_model::PRIVATE_LINK, "private notes") }),
        json!({ "op": "change", "block": block, "markdown": format!("{} {}", md.replace(flumen_model::PRIVATE_LINK, ""), flumen_model::PRIVATE_LINK) }),
        // Taken out.
        json!({ "op": "remove", "block": block }),
    ];
    for op in refusals {
        let err = bench.err("edit_page", json!({ "note": path, "ops": [op.clone()] }));
        assert!(err.contains("link to a note you can't see"), "{op}: {err}");
        link_kept(&mut bench);
    }
    // One side at a time goes through, by position.
    bench.ok(
        "edit_page",
        json!({ "note": path, "ops": [{ "op": "change", "block": block, "markdown": format!("{md} Soon.") }] }),
    );
    link_kept(&mut bench);
    let text = bench
        .host
        .library()
        .document(note)
        .unwrap()
        .get(0)
        .unwrap()
        .text()
        .to_owned();
    assert!(
        text.ends_with("Soon.") && text.contains("Hidden idea"),
        "{text}"
    );

    // A canvas box whose text links the private note.
    let canvas = {
        let now = bench.host.now;
        let flumen = bench.world.flumen;
        let hidden = bench.world.hidden_idea;
        let lib = bench.host.library();
        let spec = CanvasSpec {
            nodes: vec![CanvasNodeSpec {
                key: Some("a".into()),
                x: 0.,
                y: 0.,
                width: 280.,
                height: None,
                border: None,
                markdown: " is the plan".into(),
                layer: None,
                image: None,
                alt: String::new(),
                fill: None,
                card: None,
            }],
            ..CanvasSpec::default()
        };
        let measure = |_: &flumen_model::Document, _| [0., 0.];
        let made = lib
            .create_ai_canvas(Some("Sketch"), spec, "ai", &[], &measure, now)
            .unwrap();
        lib.set_space_folder(made.space_id, Some(flumen)).unwrap();
        bench.user_link(made.space_id, hidden, "Hidden idea");
        made.space_id
    };
    let sketch = canvas.to_string();
    let full = bench.ok("read", json!({ "note": sketch, "detail": "full" }));
    let node = full["canvas"]["nodes"][0].clone();
    let id = node["id"].as_str().unwrap().to_owned();
    let shown = node["text"].as_str().unwrap_or_default().to_owned();
    assert!(shown.contains(flumen_model::PRIVATE_LINK), "{full}");
    let err = bench.err(
        "edit_canvas",
        json!({ "note": sketch, "update_nodes": [{ "id": id, "text": shown }] }),
    );
    assert!(err.contains("link to a note you can't see"), "{err}");
    bench.ok(
        "edit_canvas",
        json!({ "note": sketch, "update_nodes": [{ "id": id, "color": "red" }] }),
    );
    bench.ok(
        "edit_canvas",
        json!({ "note": sketch, "relayout": [id], "detail": "full" }),
    );
    let still = bench.host.library().document(canvas).unwrap().clone();
    assert!(
        still.iter().any(|(b, _)| b
            .marks()
            .links()
            .iter()
            .any(|l| l.target == LinkTarget::Note(bench.world.hidden_idea))),
        "the box keeps its link"
    );

    // A task whose line links it: its title stays, and its private words
    // name no task.
    let todo = line_linking_hidden(&mut bench, "Todo", "", ", to ask about");
    {
        let now = bench.host.now;
        let lib = bench.host.library();
        let line = lib.document(todo).unwrap().get(0).unwrap().id();
        lib.apply_ai_page_ops(
            todo,
            "ai",
            None,
            vec![flumen_model::PageOp::UpdateBlock {
                block_id: line,
                kind: Some(flumen_model::BlockKind::Check { done: false }),
                markdown: None,
                done: None,
                lang: None,
            }],
            now,
        )
        .unwrap();
        lib.promote_line(todo, line, now).unwrap();
    }
    let masked = format!("{}, to ask about", flumen_model::PRIVATE_LINK);
    // The refusal repeats what the call sent, and nothing more.
    let said = bench.said.len();
    let err = bench.err(
        "update_task",
        json!({ "task": "Hidden idea, to ask about", "done": true }),
    );
    assert!(err.contains("no task has the id or title"), "{err}");
    bench.said.truncate(said);
    let err = bench.err(
        "update_task",
        json!({ "task": masked, "title": "Ask about the plan" }),
    );
    assert!(err.contains("links to a note you can't see"), "{err}");
    bench.ok("update_task", json!({ "task": masked, "title": masked }));
    let words = hidden_link_words(&mut bench, todo);
    assert_eq!(words.as_deref(), Some("Hidden idea"));
    bench.assert_nothing_private();
}
