//! `organize` with `folders`: AI apps move a shared folder whole, rename
//! one, or remove an empty one; sharing never changes, the AI folder's own
//! layout stays the user's, and each change has its Undo.

use std::collections::BTreeSet;

use flumen_model::{FolderId, SpaceId};
use serde_json::{Value, json};

use super::Bench;

impl Bench {
    /// The folder at `path`, as the user sees it.
    fn folder_at(&mut self, path: &str) -> Option<FolderId> {
        let lib = self.host.library();
        lib.folders()
            .find(|f| lib.folder_path(f.id()).eq_ignore_ascii_case(path))
            .map(|f| f.id())
    }

    /// The ids of every note and folder AI apps see.
    fn seen(&mut self) -> (BTreeSet<SpaceId>, BTreeSet<FolderId>) {
        let scope = flumen_model::AiScope::new("ai");
        let lib = self.host.library();
        (
            lib.ai_visible_notes(&scope)
                .iter()
                .map(|n| n.id())
                .collect(),
            lib.ai_visible_folders(&scope).into_iter().collect(),
        )
    }

    /// The folder changes Recent AI changes lists, newest first.
    fn folder_rows(&mut self) -> Vec<crate::mcp::changes::Change> {
        self.host
            .changes
            .as_ref()
            .unwrap()
            .list()
            .filter(|c| c.folder.is_some())
            .cloned()
            .collect()
    }

    /// Runs a reply's `undo` as it is written, for an app on MCP:
    /// `organize {...}`.
    fn run_undo(&mut self, undo: &Value) -> Value {
        let call = undo.as_str().expect("one undo call");
        let args = call.strip_prefix("organize ").expect(call);
        self.ok("organize", serde_json::from_str(args).unwrap())
    }
}

/// A bench on MCP, so a reply's `undo` is a tool call to run, with
/// `AI/Topics/Rust` (two notes) and `AI/Archive` shared in the AI folder.
fn bench() -> (Bench, FolderId) {
    let mut bench = Bench::new();
    bench.client["via"] = json!("mcp");
    let ai = bench.ai_home();
    for (title, folder) in [
        ("Errors", "AI/Topics/Rust"),
        ("Traits", "AI/Topics/Rust"),
        ("Old", "AI/Archive"),
    ] {
        bench.ok(
            "create_page",
            json!({ "title": title, "folder": folder, "markdown": "Some words." }),
        );
    }
    (bench, ai)
}

#[test]
fn a_shared_folder_moves_whole_with_its_notes_and_its_undo_runs_as_written() {
    let (mut bench, _) = bench();
    let rust = bench.folder_at("AI/Topics/Rust").unwrap();
    let errors = bench
        .host
        .library()
        .ai_resolve_note("AI/Topics/Rust/Errors", &flumen_model::AiScope::new("ai"))
        .unwrap();
    // A link to a note in it, a star, and a tag: none of them change.
    bench.ok(
        "create_page",
        json!({ "title": "Reading", "folder": "AI/Archive", "markdown": "See [[Errors]]." }),
    );
    bench.ok(
        "organize",
        json!({ "notes": ["AI/Topics/Rust/Errors"], "star": true, "add_tags": ["lang"] }),
    );
    let reading = bench
        .host
        .library()
        .ai_resolve_note("AI/Archive/Reading", &flumen_model::AiScope::new("ai"))
        .unwrap();
    let links = |bench: &mut Bench| bench.host.library().linked_from(errors);
    let linked = links(&mut bench);
    assert_eq!(linked.len(), 1, "the link is there");
    assert_eq!(linked[0].space, reading);
    let before = bench.seen();

    let out = bench.ok(
        "organize",
        json!({ "folders": ["AI/Topics/Rust"], "move_to": "AI/Archive" }),
    );
    assert_eq!(
        out["folders"],
        json!([{ "path": "AI/Archive/Rust", "from": "AI/Topics/Rust", "notes": 2 }]),
        "{out}"
    );
    assert_eq!(bench.seen(), before, "the same notes and folders show");
    let lib = bench.host.library();
    assert_eq!(lib.folder_path(rust), "AI/Archive/Rust");
    assert_eq!(
        lib.space_folder(errors),
        Some(rust),
        "the note didn't move: its folder did"
    );
    assert!(lib.space(errors).unwrap().is_favorite());
    assert_eq!(links(&mut bench), linked, "links go by id");
    let lib = bench.host.library();
    let tags: Vec<String> = lib
        .space(errors)
        .unwrap()
        .tags()
        .iter()
        .filter_map(|t| lib.tag(*t))
        .map(|t| t.name().as_str().to_owned())
        .collect();
    assert!(tags.contains(&"lang".to_owned()), "{tags:?}");

    // One row in Recent AI changes, for the folder.
    let rows = bench.folder_rows();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].path, "AI/Archive/Rust");
    assert_eq!(rows[0].what, "moved the folder from AI/Topics/Rust");

    // The undo call puts it back.
    bench.run_undo(&out["undo"]);
    assert_eq!(bench.host.library().folder_path(rust), "AI/Topics/Rust");
    assert_eq!(bench.seen(), before);
}

#[test]
fn a_rename_takes_a_change_of_case_and_recent_ai_changes_undoes_it() {
    let (mut bench, _) = bench();
    let rust = bench.folder_at("AI/Topics/Rust").unwrap();
    let out = bench.ok(
        "organize",
        json!({ "folders": ["AI/Topics/Rust"], "rename": "RUST" }),
    );
    assert_eq!(out["folders"][0]["path"], json!("AI/Topics/RUST"), "{out}");
    assert_eq!(out["folders"][0]["notes"], json!(2));
    // The row outlives a restart.
    bench.host.reopen();
    let rows = bench.folder_rows();
    assert_eq!(rows[0].what, "renamed the folder from AI/Topics/Rust");
    super::block_on(crate::mcp::changes::undo(&mut bench.host, "ai", rows[0].id)).unwrap();
    assert_eq!(bench.host.library().folder_path(rust), "AI/Topics/Rust");
    assert!(bench.folder_rows()[0].undone);
    // Twice is refused, and so is one the folder changed after.
    assert!(super::block_on(crate::mcp::changes::undo(&mut bench.host, "ai", rows[0].id)).is_err());
    bench.ok(
        "organize",
        json!({ "folders": ["AI/Topics/Rust"], "rename": "Rusty" }),
    );
    let id = bench.folder_rows()[0].id;
    let now = bench.host.now;
    bench
        .host
        .library()
        .rename_folder(rust, "Mine", now)
        .unwrap();
    let err = super::block_on(crate::mcp::changes::undo(&mut bench.host, "ai", id)).unwrap_err();
    assert!(err.said().contains("changed after that"), "{}", err.said());
    assert_eq!(bench.host.library().folder_path(rust), "AI/Topics/Mine");
}

#[test]
fn only_a_folder_shared_with_ai_apps_moves_and_a_private_one_reads_as_missing() {
    let (mut bench, _) = bench();
    // Diary shows only for the tagged note in it.
    let err = bench.err(
        "organize",
        json!({ "folders": ["Diary"], "move_to": "AI/Archive" }),
    );
    assert!(
        err.contains("isn't shared with AI apps as a whole"),
        "{err}"
    );
    assert!(err.contains("nothing was changed"), "{err}");
    let missing = bench.err("organize", json!({ "folders": ["Nowhere"], "rename": "X" }));
    let vault = bench.err("organize", json!({ "folders": ["Vault"], "rename": "X" }));
    assert_eq!(
        vault.replace("Vault", "Nowhere"),
        missing,
        "a private folder reads as a missing one"
    );
    // The top level is no folder.
    assert!(
        bench
            .err("organize", json!({ "folders": [""], "rename": "X" }))
            .contains("top level")
    );
}

#[test]
fn sharing_never_changes_when_a_folder_leaves_the_folder_that_shares_it() {
    let mut bench = Bench::new();
    bench.client["via"] = json!("mcp");
    let plans = bench.folder_at("Projects/Flumen/Plans").unwrap();
    // A note in it whose tag the user took off stays theirs.
    let kept = bench.page("Kept", "Mine.", Some(plans), false, &[]);
    let tag = bench.host.library().ai_tag_id("ai").unwrap();
    bench.host.library().untag_space(kept, tag).unwrap();
    assert!(
        !bench
            .host
            .library()
            .ai_visible(kept, &flumen_model::AiScope::new("ai"))
    );
    let before = bench.seen();
    // Diary shows (a tagged note), but isn't shared: Plans gets a share of
    // its own.
    let out = bench.ok(
        "organize",
        json!({ "folders": ["Projects/Flumen/Plans"], "move_to": "Diary" }),
    );
    assert_eq!(out["folders"][0]["path"], json!("Diary/Plans"), "{out}");
    assert_eq!(out["folders"][0]["notes"], json!(1));
    assert_eq!(bench.seen(), before);
    let lib = bench.host.library();
    assert!(lib.folder(plans).unwrap().shared_with_ai());
    assert!(!lib.folder_shared(bench.world.flumen) || lib.folder_shared(plans));
    assert!(!lib.ai_visible(kept, &flumen_model::AiScope::new("ai")));
    assert!(!lib.ai_visible(bench.world.hidden_day, &flumen_model::AiScope::new("ai")));
    // Undo in Recent AI changes puts it back and takes its own share off.
    let row = bench.folder_rows()[0].id;
    super::block_on(crate::mcp::changes::undo(&mut bench.host, "ai", row)).unwrap();
    let lib = bench.host.library();
    assert_eq!(lib.folder_path(plans), "Projects/Flumen/Plans");
    assert!(!lib.folder(plans).unwrap().shared_with_ai());
    assert_eq!(bench.seen(), before);
    // The reply's undo call puts it back too; it stays shared on its own,
    // which shows the same.
    let out = bench.ok(
        "organize",
        json!({ "folders": ["Projects/Flumen/Plans"], "move_to": "Diary" }),
    );
    bench.run_undo(&out["undo"]);
    assert_eq!(
        bench.host.library().folder_path(plans),
        "Projects/Flumen/Plans"
    );
    assert_eq!(bench.seen(), before);

    // A folder AI apps see only through the moved one would go from their
    // view: refused, with nothing changed.
    let err = bench.err(
        "organize",
        json!({ "folders": ["Projects/Flumen"], "move_to": "Archive" }),
    );
    assert!(
        err.contains("no longer see the folder \"Projects\""),
        "{err}"
    );
    assert_eq!(bench.seen(), before);
    assert!(
        bench.folder_at("Archive").is_none(),
        "the folder it made went too"
    );
    // A destination the app can't see is refused as notes' move_to is.
    let notes = bench.err(
        "organize",
        json!({ "notes": ["Loose note"], "move_to": "Vault/Box" }),
    );
    let folders = bench.err(
        "organize",
        json!({ "folders": ["Projects/Flumen/Plans"], "move_to": "Vault/Box" }),
    );
    assert_eq!(
        folders.split(';').next(),
        notes.split(';').next(),
        "{folders} / {notes}"
    );
    assert_eq!(bench.seen(), before);
}

#[test]
fn the_ai_folder_s_layout_stays_the_user_s() {
    let (mut bench, _) = bench();
    bench.ok(
        "create_page",
        json!({ "kind": "preference", "rule": "Keep it short." }),
    );
    bench.ok(
        "create_page",
        json!({ "title": "Index", "folder": "AI/Projects/Orbit", "markdown": "The Orbit project." }),
    );
    bench.ok(
        "create_page",
        json!({ "title": "Index", "folder": "AI/Skills/deploy", "markdown": "How to deploy." }),
    );
    for path in [
        "AI",
        "AI/Preferences",
        "AI/Skills",
        "AI/Projects",
        "AI/Topics",
    ] {
        let err = bench.err("organize", json!({ "folders": [path], "rename": "Other" }));
        assert!(err.contains("part of the layout"), "{path}: {err}");
        assert!(err.contains("only the user"), "{path}: {err}");
    }
    let err = bench.err(
        "organize",
        json!({ "folders": ["AI/Topics"], "remove": true }),
    );
    assert!(err.contains("part of the layout"), "{err}");
    // One project's, topic's, or skill's folder is the app's to move.
    bench.ok(
        "organize",
        json!({ "folders": ["AI/Projects/Orbit"], "rename": "Orbiter" }),
    );
    bench.ok(
        "organize",
        json!({ "folders": ["AI/Skills/deploy"], "rename": "ship" }),
    );
    bench.ok(
        "organize",
        json!({ "folders": ["AI/Topics/Rust"], "move_to": "AI/Projects/Orbiter" }),
    );
    // No folder takes the AI folder's name at the top level.
    bench.ok(
        "organize",
        json!({ "folders": ["AI/Archive"], "rename": "ai" }),
    );
    let err = bench.err("organize", json!({ "folders": ["AI/ai"], "move_to": "" }));
    assert!(err.contains("folders don't merge"), "{err}");
}

#[test]
fn a_folder_holding_a_guarded_note_asks_first_and_runs_with_the_token() {
    let (mut bench, _) = bench();
    bench.ok(
        "create_page",
        json!({ "title": "Index", "folder": "AI/Projects/Orbit", "markdown": "The Orbit project." }),
    );
    bench.settings.ask_level = crate::mcp::AskLevel::Crucial;
    let listed = bench.host.changes.as_ref().unwrap().list().count();
    let args = json!({ "folders": ["AI/Projects/Orbit"], "rename": "Orbiter" });
    let out = bench.ok("organize", args.clone());
    assert_eq!(out["needs_confirmation"], json!(true), "{out}");
    assert!(
        out["summary"]
            .as_str()
            .unwrap()
            .contains("moves or renames"),
        "{out}"
    );
    assert!(
        bench.folder_at("AI/Projects/Orbit").is_some(),
        "nothing changed yet"
    );
    assert!(bench.folder_rows().is_empty());
    let mut args = args;
    args["confirm"] = out["confirm"].clone();
    let out = bench.ok("organize", args);
    assert_eq!(
        out["folders"][0]["path"],
        json!("AI/Projects/Orbiter"),
        "{out}"
    );
    let rows = bench.folder_rows();
    assert_eq!(rows.len(), 1);
    assert!(rows[0].confirmed);
    // The Index went with its folder: the folder's row is its change.
    let all: Vec<_> = bench
        .host
        .changes
        .as_ref()
        .unwrap()
        .list()
        .cloned()
        .collect();
    assert_eq!(all.len(), listed + 1, "{all:?}");
    // A folder without a guarded note doesn't ask.
    let out = bench.ok(
        "organize",
        json!({ "folders": ["AI/Topics/Rust"], "rename": "Rusty" }),
    );
    assert!(out.get("needs_confirmation").is_none(), "{out}");
}

#[test]
fn refused_shapes_change_nothing() {
    let (mut bench, _) = bench();
    bench.ok(
        "create_page",
        json!({ "title": "Errors", "folder": "AI/Archive/Rust", "markdown": "x" }),
    );
    let before = bench.seen();
    let cases = [
        (
            json!({ "folders": ["AI/Topics/Rust"], "move_to": "AI/Topics/Rust/Inner" }),
            "can't go into itself",
        ),
        (
            json!({ "folders": ["AI/Topics/Rust"], "move_to": "AI/Topics/Rust" }),
            "can't go into itself",
        ),
        (
            json!({ "folders": ["AI/Topics/Rust"], "move_to": "AI/Archive" }),
            "has a folder named \"Rust\" already",
        ),
        (
            json!({ "folders": ["AI/Topics/Rust"], "rename": "a/b" }),
            "can't hold a slash",
        ),
        (
            json!({ "folders": ["AI/Topics/Rust"], "rename": "  " }),
            "empty",
        ),
        (
            json!({ "folders": ["AI/Topics/Rust", "AI/Archive"], "rename": "X" }),
            "names one folder",
        ),
        (
            json!({ "folders": ["AI/Topics/Rust"], "notes": ["Loose note"], "move_to": "" }),
            "not both",
        ),
        (
            json!({ "folders": ["AI/Topics/Rust"], "move_to": "AI", "rename": "X" }),
            "one of move_to",
        ),
        (
            json!({ "folders": ["AI/Topics/Rust"], "star": true }),
            "it is for notes",
        ),
        (
            json!({ "notes": ["Loose note"], "remove": true }),
            "it is for folders",
        ),
    ];
    for (args, said) in cases {
        let err = bench.err("organize", args.clone());
        assert!(err.contains(said), "{args}: {err}");
    }
    assert_eq!(bench.seen(), before);
    assert!(bench.folder_at("AI/Topics/Rust/Inner").is_none());
    assert!(bench.folder_rows().is_empty());
}

#[test]
fn only_a_folder_that_holds_nothing_at_all_is_removed() {
    let (mut bench, ai) = bench();
    let now = bench.host.now;
    // Empty: removed, and Recent AI changes brings it back.
    let empty = bench
        .host
        .library()
        .create_folder("Empty", Some(ai), now)
        .unwrap();
    let out = bench.ok(
        "organize",
        json!({ "folders": ["AI/Empty"], "remove": true }),
    );
    assert_eq!(out["folders"], json!([{ "removed": "AI/Empty" }]), "{out}");
    assert!(
        out["undo"].as_str().unwrap().contains("Recent AI changes"),
        "{out}"
    );
    assert!(bench.host.library().folder(empty).is_none());
    let row = bench.folder_rows()[0].clone();
    assert_eq!(row.what, "removed the folder");
    super::block_on(crate::mcp::changes::undo(&mut bench.host, "ai", row.id)).unwrap();
    assert_eq!(bench.host.library().folder_path(empty), "AI/Empty");

    // A note in the Trash, or one the app can't see, keeps it; the
    // refusal reads the same either way.
    let trashed = bench
        .host
        .library()
        .create_folder("Trashed", Some(ai), now)
        .unwrap();
    let note = bench.page("Gone", "x", Some(trashed), true, &[]);
    bench.host.library().trash_space(note, now);
    let hidden = bench
        .host
        .library()
        .create_folder("Hidden", Some(ai), now)
        .unwrap();
    // Going into a shared folder tags a note, so the tag comes off after:
    // the user untagged this one, and the app must not see it.
    let mine = bench.page("Mine", "x", Some(hidden), false, &[]);
    {
        let lib = bench.host.library();
        let tag = lib.ai_tag_id("ai").unwrap();
        lib.untag_space(mine, tag).unwrap();
    }
    let seen = bench.ok("browse", json!({ "folder": "AI/Hidden" }));
    assert!(!seen.to_string().contains("Mine"), "{seen}");
    let one = bench.err(
        "organize",
        json!({ "folders": ["AI/Trashed"], "remove": true }),
    );
    let two = bench.err(
        "organize",
        json!({ "folders": ["AI/Hidden"], "remove": true }),
    );
    assert!(one.contains("isn't empty"), "{one}");
    assert_eq!(one.replace("Trashed", "Hidden"), two);
    // A folder in it, empty or not, keeps it too.
    let err = bench.err(
        "organize",
        json!({ "folders": ["AI/Topics/Rust"], "remove": true }),
    );
    assert!(err.contains("isn't empty"), "{err}");
    assert!(bench.folder_at("AI/Trashed").is_some() && bench.folder_at("AI/Hidden").is_some());
}

#[test]
fn text_in_a_command_line_is_quoted_so_a_shell_leaves_it_alone() {
    use super::super::shell_text;
    assert_eq!(shell_text("AI/Archive"), "\"AI/Archive\"");
    assert_eq!(shell_text("Sam's notes"), "\"Sam's notes\"");
    assert_eq!(shell_text("Costs in $"), "'Costs in $'");
    assert_eq!(shell_text("a \"b\" c"), "'a \"b\" c'");
    assert_eq!(shell_text("C:\\temp"), "'C:\\temp'");
    assert_eq!(shell_text("it's $5"), "\"it's \\$5\"");
}

#[test]
fn the_command_s_undo_line_holds_a_folder_named_with_an_apostrophe() {
    let mut bench = Bench::new();
    bench.ai_home();
    for (title, folder) in [("Old", "AI/Archive"), ("One", "AI/Sam's $notes")] {
        bench.ok(
            "create_page",
            json!({ "title": title, "folder": folder, "markdown": "Some words." }),
        );
    }
    let out = bench.ok(
        "organize",
        json!({ "folders": ["AI/Sam's $notes"], "move_to": "AI/Archive" }),
    );
    // In single quotes a shell reads nothing, and the apostrophe is JSON's
    // escape, so the quotes end where they should.
    assert_eq!(
        out["undo"],
        json!("flumen organize folders='[\"AI/Archive/Sam\\u0027s $notes\"]' move_to=\"AI\""),
        "{out}"
    );
}

#[test]
fn a_folder_name_of_dots_or_with_a_control_character_is_refused() {
    let (mut bench, _) = bench();
    for name in [".", "..", ". .", "a\u{0}b", "\u{7}bell"] {
        let err = bench.err(
            "organize",
            json!({ "folders": ["AI/Archive"], "rename": name }),
        );
        assert!(err.starts_with("rename:"), "{name:?}: {err}");
    }
    assert!(bench.folder_at("AI/Archive").is_some());
}
