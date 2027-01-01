//! `setup`: the one message with this PC's names, the preferences Flumen
//! finds in the other AI apps' files, and the notes one call with the
//! answers makes in the AI folder.

use std::path::{Path, PathBuf};

use flumen_model::{AiScope, FolderId, SpaceId, parse_markdown};
use serde_json::{Value, json};

use super::super::setup::{candidate_lines, find_preferences, secret_or_address};
use super::{Bench, TempDir, TestHost, World, all_on};
use crate::mcp::NotesAccess;
use crate::mcp::tools::ModelMemory;

const CLAUDE_MD: &str = "# My rules\n\n- Use PowerShell, not bash.\n- Keep replies short and plain.\n\n<!-- flumen:start -->\n## Flumen\n- Flumen wrote this line itself, so setup never offers it.\n<!-- flumen:end -->\n\n<!-- focus:start -->\n## Focus\n- An older Focus wrote this line before the rename, so setup never offers it.\n<!-- focus:end -->\n\n```\ncargo test --all and more words\n```\n\n- My API key is in the vault, use it for deploys.\n- Mail me at someone@example.com when a build breaks.\n- Read https://example.com/guide before you start work.\n- Use the subagents tool for every review step today:\n- Ok.\n";

const AGENTS_MD: &str = "Run the tests before saying a change works.\nWrap paragraphs like this one,\nwhich goes on over a second line.\n\n| a | table | row |\n";

impl Bench {
    /// A fresh data folder with nothing in it, working in the repo folder
    /// `Orbit`, whose home folder (the test's own) holds `CLAUDE.md`.
    fn fresh() -> Bench {
        let dir = TempDir::new();
        let repo = dir.0.join("repo").join("Orbit");
        write(&repo.join("AGENTS.md"), AGENTS_MD);
        // A repo, as its `.git` folder marks it.
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        write(
            &dir.0.join("home").join(".claude").join("CLAUDE.md"),
            CLAUDE_MD,
        );
        let none = FolderId::from_bytes(&[0; 16]).unwrap();
        Bench {
            host: TestHost::in_dir(dir),
            settings: all_on(),
            memory: ModelMemory::default(),
            client: json!({ "app": "claude", "via": "command", "cwd": repo.to_string_lossy() }),
            world: World {
                flumen: none,
                vault: none,
                sync_plan: SpaceId::INBOX,
                roadmap: SpaceId::INBOX,
                tagged_day: SpaceId::INBOX,
                loose: SpaceId::INBOX,
                hidden_idea: SpaceId::INBOX,
                hidden_draft: SpaceId::INBOX,
                hidden_day: SpaceId::INBOX,
                hidden_plan: SpaceId::INBOX,
                hidden_loose: SpaceId::INBOX,
            },
            said: String::new(),
        }
    }

    /// Every folder's path, by path.
    fn folder_paths(&mut self) -> Vec<String> {
        let lib = self.host.library();
        let mut paths: Vec<String> = lib.folders().map(|f| lib.folder_path(f.id())).collect();
        paths.sort();
        paths
    }

    /// The text of each block of the note at `path`, as AI apps see it.
    fn blocks_of(&mut self, path: &str) -> Vec<String> {
        let lib = self.host.library();
        let scope = AiScope::new("ai");
        let id = lib
            .ai_resolve_note(path, &scope)
            .unwrap_or_else(|err| panic!("{path}: {err}"));
        let doc = lib.document(id).expect("made in this session");
        doc.iter()
            .map(|(block, _)| block.text().to_owned())
            .collect()
    }
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// The blocks Markdown makes, as `blocks_of` gives them.
fn blocks(markdown: &str) -> Vec<String> {
    parse_markdown(markdown)
        .iter()
        .map(|block| block.text.clone())
        .collect()
}

/// `AI/Index` as setup writes it, for the repo `Orbit`.
const HOME_INDEX: &str = "How AI apps keep their notes in Flumen. Read this before you save a note.

## Where notes go
- Put your notes in the AI folder, in the folders below.
- A note the user asks for somewhere else goes there.
- Projects: one folder per project in Projects, named after its repo folder, e.g. Projects/Orbit.
- Topic notes: one folder per topic in Topics, e.g. Topics/Rust/Error handling. A note tied to one project goes in that project's folder.
- Quick notes (\"note this\"): one note each in Quick notes, titled by its first line.
- Preferences: Preferences/Index for every task, at most 10 lines, and one note per topic beside it.
- Skills: one folder per skill in Skills, e.g. Skills/Release. Its Index is the skill, and its first line says when to use it.
- A folder named here is made with the first note that goes in it.

## Projects
- At the top of a project folder: Index, Roadmap, Architecture, Log.
- Plans, Decisions, Research, and Diagrams are folders made when the first note needs one.
- Decisions: one numbered page each, e.g. Decisions/0003 Store versions in SQLite.
- Roadmap: one page, a heading per milestone, its steps as a checklist.
- Log: one line per change, newest last: the date, what changed, and which app.

## Kinds of notes
- Plan: Goal, Steps (a checklist), Open questions.
- Decision: a Status line with its date, then Context, Options, Decision, Consequences.
- Research: Question, Findings, Sources (with links).
- Diagram: a note space laid out automatically, one idea per diagram.
- Topic note: one line on what it is, the key points as a list, then sources.
- Quick note: my words as I gave them.

## Places
- Projects: Projects
- Topics: Topics
- Quick notes: Quick notes
- In a project: Index, Roadmap, Architecture, Log
- Plans: Plans
- Decisions: Decisions, named 0001 Title
- Research: Research
- Diagrams: Diagrams

Places are folders in the AI folder. Titles, dates, language, and how to work with me are in Preferences/Index.

Flumen setup 2, 2026-11-26.";

const PREFERENCES: &str = "- Give notes short titles: a few words, no date, e.g. \"Sync plan\". (2026-11-26, Flumen setup)
- date_format=YYYY-MM-DD · Date format (2026-11-26, Flumen setup)
- notes_language=en · Notes language (2026-11-26, Flumen setup)
- Save a preference I state and tell me where; ask before you save one you noticed from my corrections. (2026-11-26, Flumen setup)
- Save plans, decisions, and diagrams without asking, and tell me where. (2026-11-26, Flumen setup)
- Small fixes to my notes are fine; ask before you rewrite, move, rename, or trash one. (2026-11-26, Flumen setup)
- Use PowerShell, not bash. (2026-11-26, from .claude/CLAUDE.md)";

/// The old layout, as setup version 1 left it: `Index` and `Preferences`
/// at the top level.
fn old_layout(bench: &mut Bench) {
    bench.ok(
        "create_page",
        json!({ "title": "Index", "folder": "", "markdown": "How my notes are laid out.\n\n## Where notes go\n- Put your notes beside mine, in the folders below.\n\n## Places\n- Projects: Projects\n- Quick notes: scratch\n\nFlumen setup 1, 2026-11-20." }),
    );
    bench.ok(
        "create_page",
        json!({ "title": "Index", "folder": "/Preferences", "markdown": "- Use PowerShell, not bash." }),
    );
}

#[test]
fn the_message_carries_this_pcs_names_and_what_the_other_apps_files_hold() {
    let mut bench = Bench::fresh();
    let out = bench.ok("setup", json!({}));
    let reply = out.to_string();
    eprintln!("setup message reply: {} chars", reply.len());
    let message = out["message"].as_str().unwrap();
    assert!(
        message.starts_with("Flumen setup: what AI apps write for you is kept in one folder, AI, apart from your own notes."),
        "{message}"
    );
    assert!(message.contains("Only selected lines are shared"));
    assert!(out.get("found").is_none());
    assert!(!reply.contains("PowerShell"));
    assert!(out["review_help"].as_str().unwrap().contains("review=open"));
    assert!(out.get("setup").is_none());
    assert!(out.get("before_making").is_none());
    assert!(!reply.contains("Flumen wrote this line"));
}

#[test]
fn the_message_and_the_defaults_take_flumens_language() {
    let mut bench = Bench::fresh();
    bench.host.language = "Turkish";
    let out = bench.ok("setup", json!({}));
    assert_eq!(out["language"], "Turkish");
    assert!(
        out["message"]
            .as_str()
            .unwrap()
            .contains("\n1. Notes are written in Turkish.\n"),
        "{out}"
    );
    assert_eq!(bench.ok("context", json!({}))["language"], "Turkish");
    let made = bench.ok("setup", json!({ "answers": {} }));
    assert_eq!(made["language"], "Turkish");
    assert_eq!(
        bench.blocks_of("AI/Preferences/Index")[2],
        "notes_language=tr · Not dili (2026-11-26, Flumen setup)"
    );
}

#[test]
fn one_call_makes_every_note_in_the_ai_folder() {
    let mut bench = Bench::fresh();
    bench.ok("setup", json!({}));
    let out = bench.ok(
        "setup",
        json!({ "answers": {
            "picks": [
                { "text": "Use PowerShell, not bash.", "to": "always", "from": ".claude/CLAUDE.md" },
                { "text": "Commit messages say why, not what.", "to": "topic:Git", "from": ".codex/AGENTS.md" },
                { "text": "Run the tests before saying a change works.", "to": "project", "from": "AGENTS.md in this repo" }
            ]
        } }),
    );
    // What it saved to Preferences and the project's Index is said too.
    let mut out = out;
    let saved = out.as_object_mut().unwrap().remove("saved").unwrap();
    assert_eq!(saved.as_array().unwrap().len(), 4, "{saved}");
    out.as_object_mut().unwrap().remove("tell_user").unwrap();
    let reply = out.to_string();
    eprintln!("setup answers reply: {} chars: {reply}", reply.len());
    assert!(reply.len() <= 600, "{reply}");
    assert_eq!(
        out,
        json!({
            "made": [
                "AI/Preferences/Index", "AI/Preferences/Git", "AI/Projects/Orbit/Index", "AI/Index"
            ],
            "language":"English","ui_language":"English","notes_language":"en","date_format":"YYYY-MM-DD",
            "always": 7
        })
    );
    assert_eq!(bench.blocks_of("AI/Index"), blocks(HOME_INDEX));
    assert_eq!(bench.blocks_of("AI/Preferences/Index"), blocks(PREFERENCES));
    assert_eq!(
        bench.blocks_of("AI/Preferences/Git"),
        ["Commit messages say why, not what. (2026-11-26, from .codex/AGENTS.md)"]
    );
    assert_eq!(
        bench.blocks_of("AI/Projects/Orbit/Index"),
        [
            "Orbit: the code in the Orbit repo.",
            "Preferences",
            "Run the tests before saying a change works. (2026-11-26, from AGENTS.md in this repo)"
        ]
    );
    // Everything is in the AI folder; Topics and Skills come with their
    // first note.
    assert_eq!(
        bench.folder_paths(),
        ["AI", "AI/Preferences", "AI/Projects", "AI/Projects/Orbit"]
    );

    // The app sees setup as done, with its project and Always lines.
    let context = bench.ok("context", json!({}));
    assert_eq!(context["setup"], "done");
    assert_eq!(context["home"], "AI");
    assert_eq!(context["project"]["path"], "AI/Projects/Orbit");
    assert_eq!(context["always"].as_array().unwrap().len(), 7);
    assert_eq!(context["places"]["quick"], "AI/Quick notes");

    // Notes without a folder go in the AI folder; one in a folder the user
    // names goes there, at the top level when there is none in AI.
    let quick = bench.ok("note", json!({ "text": "Buy milk" }));
    assert_eq!(quick["path"], "AI/Quick notes/Buy milk");
    let topic = bench.ok(
        "create_page",
        json!({ "kind": "topic", "topic": "Rust", "title": "Error handling", "summary": "How errors are handled." }),
    );
    assert_eq!(topic["path"], "AI/Topics/Rust/Error handling");
    let named = bench.ok(
        "create_page",
        json!({ "title": "Pancakes", "folder": "Recipes", "markdown": "Flour and eggs." }),
    );
    assert_eq!(named["path"], "Recipes/Pancakes");
    // A path from inside the AI folder is found without it.
    let read = bench.ok("read", json!({ "note": "Preferences/Git" }));
    assert_eq!(read["path"], "AI/Preferences/Git");

    // A second run says how to change what is there instead.
    let again = bench.err("setup", json!({ "answers": {} }));
    assert!(
        again.contains("setup ran before (Flumen setup 2, 2026-11-26.)")
            && again.contains("edit_page note=\"AI/Index\""),
        "{again}"
    );
    let done = bench.ok("setup", json!({}));
    assert_eq!(done["setup"], "done");
    assert_eq!(done["last"], "Flumen setup 2, 2026-11-26.");
    assert!(
        done["change"]
            .as_str()
            .unwrap()
            .contains("edit_page note=\"AI/Preferences/Index\""),
        "{done}"
    );
    assert!(done.get("message").is_none() && done.get("found").is_none());
}

#[test]
fn changed_lines_set_the_language_the_dates_and_the_project() {
    let mut bench = Bench::fresh();
    let out = bench.ok(
        "setup",
        json!({ "answers": {
            "language": "Notes are written in German.",
            "date": "Dates look like 27.11.2026.",
            "about": "Orbit: a small game about moons."
        } }),
    );
    assert_eq!(
        out["made"],
        json!([
            "AI/Preferences/Index",
            "AI/Projects/Orbit/Index",
            "AI/Index"
        ])
    );
    let prefs = bench.blocks_of("AI/Preferences/Index");
    assert_eq!(prefs.len(), 6, "{prefs:#?}");
    assert_eq!(
        prefs[1],
        "date_format=DD.MM.YYYY · Datumsformat (2026-11-26, Flumen setup)"
    );
    assert_eq!(
        prefs[2],
        "notes_language=de · Notizsprache (2026-11-26, Flumen setup)"
    );
    assert_eq!(
        bench.blocks_of("AI/Projects/Orbit/Index"),
        ["Orbit: a small game about moons."]
    );
    // Flumen places and numbers notes from what setup wrote.
    let decided = bench.ok(
        "decide",
        json!({ "title": "Use SQLite", "markdown": "We keep one file." }),
    );
    assert_eq!(
        decided["path"],
        "AI/Projects/Orbit/Decisions/0001 Use SQLite"
    );

    // Another project folder by name, by path from the top level, or none.
    for (project, made) in [
        ("Moons", Some("AI/Projects/Moons/Index")),
        ("/Code/Orbit", Some("Code/Orbit/Index")),
        ("No project for now.", None),
    ] {
        let mut bench = Bench::fresh();
        let out = bench.ok("setup", json!({ "answers": { "project": project } }));
        let list = out["made"].as_array().unwrap();
        match made {
            Some(path) => assert_eq!(list[1], path, "{project}: {out}"),
            None => assert_eq!(list.len(), 2, "{project}: {out}"),
        }
    }
}

#[test]
fn answers_that_dont_fit_say_what_to_send_and_make_nothing() {
    let mut bench = Bench::fresh();
    for (answers, says) in [
        (
            json!({ "1.2": "x" }),
            "answers: \"1.2\" is a line of the old rounds",
        ),
        (json!({ "why": "x" }), "answers: \"why\" isn't an answer"),
        (
            json!({ "date": "soon" }),
            "answers.date: give an example date",
        ),
        (json!({ "language": "" }), "answers.language: it is empty"),
        (
            json!({ "picks": [{ "text": "Use tabs.", "to": "Projects" }] }),
            "answers.picks[0].to: \"Projects\" isn't a place",
        ),
        (
            json!({ "picks": [{ "text": "Use tabs.", "to": "always", "why": "x" }] }),
            "unknown field \"why\"",
        ),
        (
            json!({ "picks": [
                { "text": "One.", "to": "always" }, { "text": "Two.", "to": "always" },
                { "text": "Three.", "to": "always" }, { "text": "Four.", "to": "always" },
                { "text": "Five.", "to": "always" }
            ] }),
            "answers.picks: 5 go to always, but AI/Preferences/Index holds 10 lines and setup's own take 6; send 1 of them to a topic",
        ),
    ] {
        let err = bench.err("setup", json!({ "answers": answers }));
        assert!(
            err.starts_with(says) || err.contains(says),
            "{answers}: {err}"
        );
    }
    // Without a repo there is no project to send a preference to.
    bench.client = json!({ "app": "claude-desktop", "via": "mcp" });
    let err = bench.err(
        "setup",
        json!({ "answers": { "picks": [{ "text": "Use tabs.", "to": "project" }] } }),
    );
    assert!(err.contains("this chat has no project folder"), "{err}");
    assert_eq!(
        bench.host.library().folders().count(),
        0,
        "nothing was made"
    );
}

/// A private folder at `path`, made from the top level, each part not
/// shared unless it is there already.
fn private_folder(bench: &mut Bench, path: &str) -> FolderId {
    let now = bench.host.now;
    let lib = bench.host.library();
    let mut at: Option<FolderId> = None;
    for part in path.split('/') {
        let found = lib
            .folders()
            .find(|f| f.parent() == at && f.name() == part)
            .map(|f| f.id());
        at = Some(found.unwrap_or_else(|| lib.create_folder(part, at, now).unwrap()));
    }
    at.unwrap()
}

#[test]
fn a_private_folder_with_a_name_setup_needs_stops_it_before_anything_is_made() {
    // The user's own Code folder, where they want this repo's notes.
    let mut bench = Bench::fresh();
    let code = private_folder(&mut bench, "Code");
    let folders = bench.host.library().folders().count();
    let err = bench.err("setup", json!({ "answers": { "project": "/Code/Orbit" } }));
    assert!(
        err.starts_with("answers.project: nothing was made. Ask the user: \"You already have a private folder named Code. You can share it in Flumen (right-click it, Share with AI) and tell me, or I can use another name, such as AI code/Orbit. Which do you want?\""),
        "{err}"
    );
    assert!(
        err.contains("answers={\"project\": \"/AI code/Orbit\"}"),
        "{err}"
    );
    assert_eq!(bench.host.library().folders().count(), folders);
    assert_eq!(bench.ok("context", json!({}))["setup"], "not run");
    // With the name the user picks, setup goes on and leaves theirs alone.
    let out = bench.ok(
        "setup",
        json!({ "answers": { "project": "/AI code/Orbit" } }),
    );
    assert_eq!(out["made"][1], "AI code/Orbit/Index", "{out}");
    let lib = bench.host.library();
    assert!(!lib.folder(code).unwrap().shared_with_ai());
    bench.assert_nothing_private();

    // A private AI folder is the person's own: setup says so, with or
    // without answers, and makes nothing.
    let mut bench = Bench::fresh();
    private_folder(&mut bench, "AI");
    for args in [json!({ "answers": {} }), json!({})] {
        let err = bench.err("setup", args);
        assert_eq!(
            err,
            "nothing was made. Tell the user: \"You already have a folder named AI that AI apps can't see. Rename it, or share it with AI apps in Flumen (right-click it, Share with AI), and tell me.\" Then call setup again"
        );
    }
    assert_eq!(bench.folder_paths(), ["AI"]);
}

#[test]
fn a_private_folder_named_ai_leaves_apps_at_the_top_level_and_shows_them_nothing() {
    let mut bench = Bench::fresh();
    let mine = private_folder(&mut bench, "ai");
    let context = bench.ok("context", json!({}));
    assert_eq!(context["home"], "/", "{context}");
    assert_eq!(context["save_to"], "", "{context}");
    // A new note goes where `save_to` says, and the folder takes in nothing.
    let made = bench.ok("create_page", json!({ "markdown": "# Plan\n\nSteps." }));
    assert_eq!(made["path"], "Plan");
    let quick = bench.ok("note", json!({ "text": "Buy milk" }));
    assert_eq!(quick["path"], "Buy milk");
    let filed = bench.ok(
        "create_page",
        json!({ "markdown": "# Log\n\n- x", "folder": "AI/Projects/Orbit" }),
    );
    assert_eq!(filed["path"], "Projects/Orbit/Log");
    let lib = bench.host.library();
    assert!(
        lib.active().all(|s| s.folder() != Some(mine)),
        "nothing went into the person's folder"
    );
    assert!(lib.folders().all(|f| f.parent() != Some(mine)));
    // No reply names it: every `ai` in the replies is the tag or a path
    // the calls sent.
    let said = bench.said.replace("AI/Projects/Orbit", "");
    for word in ["\"ai\"", "\"ai/", "ai/"] {
        assert!(!said.contains(word), "{word} in {said}");
    }
    // Shared, it is the home, spelled as the person did.
    let now = bench.host.now;
    bench
        .host
        .library()
        .set_folder_shared(mine, true, now)
        .unwrap();
    assert_eq!(bench.ok("context", json!({}))["home"], "ai");
}

#[test]
fn the_old_layout_keeps_working_and_setup_asks_for_the_move() {
    let mut bench = Bench::fresh();
    old_layout(&mut bench);
    let context = bench.ok("context", json!({}));
    assert_eq!(context["setup"], "done");
    assert_eq!(context["home"], "/");
    assert_eq!(context["always"], json!(["Use PowerShell, not bash."]));
    assert_eq!(context["places"]["quick"], "scratch notes at the top level");
    // Setup says it ran, and how to move; answers make nothing.
    let done = bench.ok("setup", json!({}));
    assert_eq!(done["setup"], "done");
    assert!(
        done["change"]
            .as_str()
            .unwrap()
            .contains("click Move in Flumen, Settings, AI apps"),
        "{done}"
    );
    let folders = bench.folder_paths();
    let err = bench.err("setup", json!({ "answers": {} }));
    assert!(
        err.starts_with("answers: nothing was made. The user's AI notes are at the top level")
            && err.contains("click Move in Flumen, Settings, AI apps"),
        "{err}"
    );
    assert_eq!(bench.folder_paths(), folders);

    // After the Move the notes are where a new user's are.
    let names = super::super::home_move_names(bench.host.library(), "ai");
    let now = bench.host.now;
    let moved = bench
        .host
        .library()
        .move_ai_home("ai", &names, now)
        .unwrap();
    assert!(moved.moved >= 2, "{moved:?}");
    let context = bench.ok("context", json!({}));
    assert_eq!(context["home"], "AI");
    assert_eq!(context["setup"], "done");
    assert_eq!(context["always"], json!(["Use PowerShell, not bash."]));
    assert!(
        bench
            .blocks_of("AI/Index")
            .contains(&"Put your notes in the AI folder, in the folders below.".to_owned())
    );
    assert_eq!(bench.ok("setup", json!({}))["setup"], "done");
}

/// A user's library: the old layout, and their own visible folder
/// named `ai` beside it.
#[test]
fn ai_paths_in_the_old_layout_beside_a_folder_named_ai_mean_the_top_level_layout() {
    let mut bench = Bench::fresh();
    bench.ok(
        "create_page",
        json!({ "title": "Flumen notes", "folder": "ai", "markdown": "My own notes about Flumen." }),
    );
    old_layout(&mut bench);
    bench.ok(
        "create_page",
        json!({ "kind": "preference", "topic": "ripgraph", "rule": "Use slice first." }),
    );
    bench.ok(
        "create_page",
        json!({ "title": "Log", "folder": "Projects/Flumen", "markdown": "- Started." }),
    );
    assert_eq!(bench.ok("context", json!({}))["home"], "/");
    // Reads: the layout's paths, with AI/ in front, are the top level's.
    let read = bench.ok(
        "read",
        json!({ "note": ["AI/Preferences/ripgraph", "AI/Index", "AI/Projects/Flumen/Log"] }),
    );
    let paths: Vec<&str> = read["notes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["path"].as_str().unwrap_or("missing"))
        .collect();
    assert_eq!(
        paths,
        ["Preferences/ripgraph", "Index", "Projects/Flumen/Log"],
        "{read}"
    );
    // The person's own notes in ai still read as typed.
    let own = bench.ok("read", json!({ "note": "AI/Flumen notes" }));
    assert_eq!(own["path"], "ai/Flumen notes", "{own}");
    // Writes agree: a topic lands in the top-level Topics, a path that is
    // in no layout in the person's ai.
    let made = bench.ok(
        "create_page",
        json!({ "title": "Case", "folder": "AI/Topics/Case", "markdown": "x" }),
    );
    assert_eq!(made["path"], "Topics/Case/Case", "{made}");
    let mine = bench.ok(
        "create_page",
        json!({ "title": "Draft", "folder": "AI/Drafts", "markdown": "x" }),
    );
    assert_eq!(mine["path"], "ai/Drafts/Draft", "{mine}");
    // Browse agrees too.
    let browsed = bench.ok("browse", json!({ "folder": "AI/Preferences" }));
    assert_eq!(browsed["folder"], "Preferences", "{browsed}");
    // A folder of the layout's name the person made inside ai keeps a
    // path as typed.
    let now = bench.host.now;
    let ai = bench
        .host
        .library()
        .ai_resolve_folder("ai", &AiScope::new("ai"))
        .unwrap();
    let theirs = bench
        .host
        .library()
        .create_folder("Preferences", ai, now)
        .unwrap();
    bench
        .host
        .library()
        .set_folder_shared(theirs, true, now)
        .unwrap();
    bench.ok(
        "create_page",
        json!({ "title": "Mine", "folder": "ai/Preferences", "markdown": "x" }),
    );
    let typed = bench.ok("read", json!({ "note": "AI/Preferences/Mine" }));
    assert_eq!(typed["path"], "ai/Preferences/Mine", "{typed}");

    // The person's ai renamed whole with the folder tool: its notes still
    // read, and the layout's AI/ paths still mean the top level.
    let out = bench.ok(
        "organize",
        json!({ "folders": ["ai"], "rename": "My AI notes" }),
    );
    assert_eq!(out["folders"][0]["path"], "My AI notes", "{out}");
    let own = bench.ok("read", json!({ "note": "My AI notes/Flumen notes" }));
    assert!(
        own["markdown"].as_str().unwrap().contains("My own notes"),
        "{own}"
    );
    let read = bench.ok("read", json!({ "note": "AI/Preferences/ripgraph" }));
    assert_eq!(read["path"], "Preferences/ripgraph", "{read}");
}

#[test]
fn a_read_in_the_old_layout_leaves_out_the_top_level_layout_page() {
    let mut bench = Bench::fresh();
    old_layout(&mut bench);
    bench.ok(
        "create_page",
        json!({ "title": "Loose", "folder": "", "markdown": "At the top." }),
    );
    let read = bench.ok("read", json!({ "note": "Loose" }));
    assert_eq!(read["index"], Value::Null, "{read}");
    // A Preferences note still carries its folder's Index.
    bench.ok(
        "create_page",
        json!({ "kind": "preference", "topic": "Git", "rule": "Small commits." }),
    );
    let read = bench.ok("read", json!({ "note": "Preferences/Git" }));
    assert!(
        read["index"].as_str().unwrap().contains("PowerShell"),
        "{read}"
    );
}

#[test]
fn replies_spell_the_ai_folder_as_the_user_did() {
    let mut bench = Bench::fresh();
    bench.shared_folder("ai", None);
    let asked = bench.ok("setup", json!({}));
    let message = asked["message"].as_str().unwrap();
    assert!(message.contains("one folder, ai,"), "{message}");
    let made = bench.ok("setup", json!({ "answers": {} }));
    let text = made.to_string();
    assert!(!text.contains("AI/"), "{text}");
    assert_eq!(made["made"][0], json!("ai/Preferences/Index"), "{made}");
    let context = bench.ok("context", json!({}));
    assert_eq!(context["home"], json!("ai"), "{context}");
    let text = context.to_string();
    assert!(!text.contains("AI/") && !text.contains("\"AI\""), "{text}");
    let again = bench.err("setup", json!({ "answers": {} }));
    assert!(again.contains("note=\"ai/Index\""), "{again}");
}

#[test]
fn setup_needs_an_app_that_may_edit() {
    let mut bench = Bench::fresh();
    bench.settings.notes_access = NotesAccess::ReadOnly;
    let err = bench.err("setup", json!({}));
    assert!(
        err.starts_with(
            "Setup makes folders and notes, so this app needs Read and write in Flumen, Settings, AI apps"
        ),
        "{err}"
    );
    assert_eq!(bench.host.library().folders().count(), 0);
}

#[test]
fn a_network_working_folder_is_never_read() {
    let mut bench = Bench::fresh();
    bench.client = json!({ "app": "claude", "via": "command", "cwd": "\\\\server\\share\\Orbit" });
    let out = bench.ok("setup", json!({}));
    assert!(
        !out["message"]
            .as_str()
            .unwrap()
            .contains("This repo's notes go in"),
        "{out}"
    );
    assert!(out["found"].get("AGENTS.md in this repo").is_none());
    assert!(out.get("found").is_none());
}

#[test]
fn the_filters_leave_out_what_isnt_a_preference() {
    let text = "---\ntitle: x y z\n---\n# Heading line here\n\n1. Use Rust 2024 for new crates.\n2) Prefer short functions over long ones.\n- [ ] Ticked box that is a step.\n\nIntro that leads into a list:\n- Write the README first, then code.\n\n<!-- a comment\nspanning lines -->\n~~~\nfenced code line here\n~~~\n> Quoted line kept as text.\n";
    assert_eq!(
        candidate_lines(text),
        [
            "Use Rust 2024 for new crates.",
            "Prefer short functions over long ones.",
            "Ticked box that is a step.",
            "Write the README first, then code.",
            "Quoted line kept as text.",
        ]
    );
    let long = format!("- {}", "word ".repeat(50));
    assert!(candidate_lines(&long).is_empty());
    for secret in [
        "Use my token abc for the API.",
        "The password is hunter2, so type it.",
        "Set OPENAI_API_KEY before you run it.",
        "Write to me at a.b@mail.example.org today.",
        "See http://intranet/page for the rules.",
        "Paste ghp1234567890abcdefghijklmnop into the box.",
    ] {
        assert!(secret_or_address(secret), "{secret}");
    }
    for fine in [
        "Use the keyboard, not the mouse.",
        "Use PowerShell, not bash.",
        "Mention @reviewer in the PR.",
    ] {
        assert!(!secret_or_address(fine), "{fine}");
    }
    // Only the files the rulebook lists are read, from home and the repo.
    // A Mac's temporary folder is reached by a link, which isn't followed.
    let dir = TempDir::new();
    let top = match cfg!(target_os = "macos") {
        true => dir.0.canonicalize().unwrap(),
        false => dir.0.clone(),
    };
    let home = top.join("home");
    let repo: PathBuf = top.join("Orbit");
    write(
        &home.join(".codex").join("AGENTS.md"),
        "- Commit messages say why, not what.\n",
    );
    write(
        &home.join("notes.md"),
        "- A line in a file setup never reads.\n",
    );
    write(
        &repo.join(".github").join("copilot-instructions.md"),
        "- Use two spaces to indent.\n",
    );
    let found = find_preferences(Some(&home), Some(&repo));
    assert_eq!(
        found.files,
        [
            (
                ".codex/AGENTS.md".to_owned(),
                vec!["Commit messages say why, not what.".to_owned()]
            ),
            (
                ".github/copilot-instructions.md in this repo".to_owned(),
                vec!["Use two spaces to indent.".to_owned()]
            ),
        ]
    );
    let _: Value = json!(null);
}

#[test]
fn the_setup_rulebook_fits_its_budget_each_way_in() {
    use crate::mcp::skill::{SkillFlavor, SkillVia, rendered_skill_files};
    for via in [SkillVia::Command, SkillVia::Mcp] {
        let flavor = SkillFlavor::for_settings(via, &all_on(), "flumen");
        let files = rendered_skill_files(&flavor);
        let (_, setup) = files
            .iter()
            .find(|(path, _)| *path == "rulebooks/setup.md")
            .unwrap();
        let chars = setup.chars().count();
        eprintln!("rulebooks/setup.md: {chars} characters");
        assert!(chars <= 3_000, "rulebooks/setup.md is {chars} characters");
        assert!(setup.contains("setup"), "{setup}");
    }
}

#[test]
fn the_setup_rulebook_s_call_works_as_shown() {
    use crate::mcp::skill::{skill_files, template_calls};
    let (_, rulebook) = skill_files()
        .into_iter()
        .find(|(path, _)| *path == "rulebooks/setup.md")
        .unwrap();
    let calls = template_calls(rulebook);
    assert_eq!(calls.len(), 2, "{calls:?}");
    let mut bench = Bench::fresh();
    for (name, args) in calls {
        let mut reply = bench.ok(&name, args.clone());
        assert!(!reply.to_string().contains("\"error\""), "{name}: {reply}");
        if reply["needs_confirmation"] == true {
            assert!(bench.folder_paths().is_empty());
            let mut confirmed = args;
            confirmed["confirm"] = reply["confirm"].clone();
            reply = bench.ok(&name, confirmed);
            assert!(!reply.to_string().contains("\"error\""), "{name}: {reply}");
        }
    }
    // The example changes the dates, and picks a line for Always.
    let always = bench.ok("read", json!({ "note": "AI/Preferences/Index" }));
    let always = always["markdown"].as_str().unwrap();
    assert!(always.contains("Use PowerShell, not bash."), "{always}");
    assert!(always.contains("DD.MM.YYYY"), "{always}");
}

#[test]
fn answers_in_turkish_and_other_scripts_never_panic_or_shift() {
    for (answers, line, want) in [
        (
            json!({ "date": "İstanbul style, dates like 27.11.2026." }),
            1,
            "date_format=DD.MM.YYYY · Date format (2026-11-26, Flumen setup)",
        ),
        (
            json!({ "language": "İİİİ in x" }),
            2,
            "notes_language=x · Notes language (2026-11-26, Flumen setup)",
        ),
        (
            json!({ "language": "Notlar Türkçe yazılır, İzmir'de: in Türkçe." }),
            2,
            "notes_language=tr · Not dili (2026-11-26, Flumen setup)",
        ),
        (
            json!({ "date": "Ημερομηνίες like 27.11.2026" }),
            1,
            "date_format=DD.MM.YYYY · Date format (2026-11-26, Flumen setup)",
        ),
    ] {
        let mut bench = Bench::fresh();
        bench.ok("setup", json!({ "answers": answers }));
        let prefs = bench.blocks_of("AI/Preferences/Index");
        assert_eq!(prefs[line], want, "{answers}");
    }
    let mut bench = Bench::fresh();
    let out = bench.ok("setup", json!({ "answers": { "project": "İİ Kararlar" } }));
    assert_eq!(out["made"][1], "AI/Projects/İİ Kararlar/Index", "{out}");
}

#[test]
fn secrets_and_addresses_never_reach_found_and_preferences_do() {
    for secret in [
        "Ask @alice or mail bob@example.com when it breaks.",
        "Log in to the box with pwd hunter2 each time.",
        "Set accessToken to abc123def456 before you run it.",
        "Use secretKey Zx81kQ0pLm for the staging deploys.",
        "The AWS secret is wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKY here.",
        "Use AKIAIOSFODNN7EXAMPLE for the bucket uploads.",
        "Open admin.acme-internal.com/panel to restart it.",
        "Push with ghp_16C7e42F292c6912E7710c838347Ae178B4a when asked.",
        "Use sk-proj4f9QxW8z for the model calls.",
        "Post to xoxb-123456789012 in the channel.",
        "The maps key starts AIzaSyD8xQ0jLm3kV9 so use it.",
        "Send eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0 as the header.",
        "My PIN is 4821 for the door.",
        "Use pass: hunter2 for the wiki.",
        "The staging box is at 10.0.12.7 for tests.",
        "Builds run on ci.example:8080 every night.",
        "Read the docs at docs.acme.internal first.",
    ] {
        assert!(secret_or_address(secret), "{secret}");
        assert!(
            candidate_lines(&format!("- {secret}\n")).is_empty(),
            "{secret}"
        );
    }
    for fine in [
        "Use PowerShell, not bash.",
        "Commit messages say why, not what.",
        "Mention @reviewer in the PR.",
        "Make sure the tests pass before you push.",
        "Pin the versions in Cargo.toml.",
        "Use the keyboard, not the mouse.",
        "Write docs in README.md files, e.g. one per crate.",
        "Use Node.js 22 for scripts.",
        "Put tests in crates/flumen/src/mcp/tools/tests.",
        "Keep functions short, i.e. under 40 lines.",
    ] {
        assert!(!secret_or_address(fine), "{fine}");
        assert_eq!(candidate_lines(&format!("- {fine}\n")), [fine], "{fine}");
    }
}

#[test]
fn a_long_fence_holding_a_short_one_stays_code() {
    let text = "````markdown\n```\n- A line inside both fences here.\n```\n- Still inside the long fence.\n````\n- After the fence comes this line.\n~~~~\n~~~\n- Code in a tilde fence too.\n~~~~\n- And this one is kept.\n";
    assert_eq!(
        candidate_lines(text),
        ["After the fence comes this line.", "And this one is kept."]
    );
}

#[test]
fn setup_never_sends_candidates_without_a_local_selection() {
    let mut bench = Bench::fresh();
    let out = bench.ok("setup", json!({}));
    assert!(out.get("found").is_none());
    assert!(!out.to_string().contains("Keep replies short"));
    assert!(
        bench
            .err("setup", json!({"review":"open"}))
            .contains("window")
    );
    assert_eq!(
        candidate_lines("- Türkçe yaz.\n- 日本語で返信してください。\n- Moje hasło to kotek"),
        ["Türkçe yaz.", "日本語で返信してください。"]
    );
}

#[test]
fn the_always_limit_counts_the_lines_preferences_holds_already() {
    // Three lines are there before setup: with setup's own six, two picks
    // to Always are one too many.
    let mut bench = Bench::fresh();
    bench.ok(
        "create_page",
        json!({ "title": "Index", "folder": "AI/Preferences", "markdown": "- Use tabs.\n- Be brief.\n- Write in English." }),
    );
    let picks = json!([
        { "text": "Use PowerShell, not bash.", "to": "always" },
        { "text": "Keep replies short and plain.", "to": "always" }
    ]);
    let err = bench.err("setup", json!({ "answers": { "picks": picks } }));
    assert!(
        err.starts_with("answers.picks: 2 new lines go to always, but AI/Preferences/Index holds 10 lines, has 3 already, and setup adds 6; send 1 of the picks to a topic, like \"to\": \"topic:Git\""),
        "{err}"
    );
    // One pick fits, and the lines there stay.
    let out = bench.ok(
        "setup",
        json!({ "answers": { "picks": [{ "text": "Use PowerShell, not bash.", "to": "always" }] } }),
    );
    assert!(
        out["added_to"][0]
            .as_str()
            .unwrap()
            .starts_with("AI/Preferences/Index (+7)"),
        "{out}"
    );
    assert_eq!(bench.blocks_of("AI/Preferences/Index").len(), 10);

    // With eight there, setup's own lines don't fit: the user moves some.
    let mut bench = Bench::fresh();
    let lines: Vec<String> = (1..=8)
        .map(|n| format!("- Rule number {n} here."))
        .collect();
    bench.ok(
        "create_page",
        json!({ "title": "Index", "folder": "AI/Preferences", "markdown": lines.join("\n") }),
    );
    let err = bench.err("setup", json!({ "answers": {} }));
    assert!(
        err.starts_with(
            "answers: AI/Preferences/Index has 8 lines already, and setup's own 6 don't fit in its 10"
        ) && err.contains("edit_page note=\"AI/Preferences/Index\""),
        "{err}"
    );
    assert!(bench.ok("context", json!({}))["setup"] == "not run");
}

#[test]
fn only_a_repo_folder_is_a_repo() {
    let no_repo = "This repo's notes go in";
    // A system folder, and a folder with no repo marker.
    let mut bench = Bench::fresh();
    let plain = bench.host.dir.0.join("Downloads");
    std::fs::create_dir_all(&plain).unwrap();
    write(&plain.join("AGENTS.md"), "- Never read this line here.\n");
    let mut nowhere: Vec<String> = Vec::new();
    if cfg!(target_os = "macos") {
        nowhere.extend(["/", "/Users", "/Applications", "/opt/homebrew"].map(str::to_owned));
    }
    for cwd in [
        "C:\\Windows\\System32".to_owned(),
        "C:\\".to_owned(),
        "C:\\Users".to_owned(),
        "C:\\Program Files\\Git".to_owned(),
        plain.to_string_lossy().into_owned(),
    ]
    .into_iter()
    .chain(nowhere)
    {
        bench.client = json!({ "app": "claude", "via": "command", "cwd": cwd });
        let out = bench.ok("setup", json!({}));
        assert!(!out["message"].as_str().unwrap().contains(no_repo), "{cwd}");
        assert!(
            out["found"].get("AGENTS.md in this repo").is_none(),
            "{cwd}"
        );
    }
    // Defaults then make no project folder.
    let out = bench.ok("setup", json!({ "answers": {} }));
    assert!(
        !out["made"].to_string().contains("Projects/System32")
            && !out["made"].to_string().contains("Projects/Downloads"),
        "{out}"
    );
    // A folder with a project file is one, as a solution or Cargo.toml.
    for marker in ["Orbit.sln", "Cargo.toml", "package.json"] {
        let mut bench = Bench::fresh();
        let repo = bench.host.dir.0.join("repo").join("Orbit");
        std::fs::remove_dir_all(repo.join(".git")).unwrap();
        write(&repo.join(marker), "");
        let out = bench.ok("setup", json!({}));
        assert!(
            out["message"]
                .as_str()
                .unwrap()
                .contains("3. This repo's notes go in AI/Projects/Orbit."),
            "{marker}"
        );
    }
}

/// A junction at `link` to `target`, when this PC lets the test make one.
fn junction(link: &Path, target: &Path) -> bool {
    std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .output()
        .is_ok_and(|out| out.status.success())
}

#[test]
fn a_link_in_the_repo_or_above_it_is_never_followed() {
    if !cfg!(windows) {
        return;
    }
    let dir = TempDir::new();
    let repo = dir.0.join("Orbit");
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    write(&repo.join("AGENTS.md"), "- Use two spaces to indent.\n");
    let outside = dir.0.join("outside");
    write(
        &outside.join("copilot-instructions.md"),
        "- A line from outside the repo.\n",
    );
    if !junction(&repo.join(".github"), &outside) {
        eprintln!("no junction made; skipped");
        return;
    }
    let found = find_preferences(None, Some(&repo));
    assert_eq!(
        found.files,
        [(
            "AGENTS.md in this repo".to_owned(),
            vec!["Use two spaces to indent.".to_owned()]
        )]
    );
    // A repo reached through a junction isn't read at all.
    let through = dir.0.join("through");
    assert!(junction(&through, &dir.0));
    let found = find_preferences(None, Some(&through.join("Orbit")));
    assert!(found.files.is_empty(), "{:?}", found.files);
    // A network path is never touched.
    let found = find_preferences(Some(Path::new("\\\\server\\share\\me")), None);
    assert!(found.files.is_empty());
}

#[test]
fn without_a_repo_setup_makes_only_preferences() {
    let mut bench = Bench::fresh();
    bench.client = json!({ "app": "claude", "via": "command", "cwd": "\\\\server\\share\\Orbit" });
    let out = bench.ok("setup", json!({ "answers": {} }));
    assert_eq!(out["made"], json!(["AI/Preferences/Index", "AI/Index"]));
    assert_eq!(bench.folder_paths(), ["AI", "AI/Preferences"]);
    // The AI folder's Index still says where topic notes and skills go.
    let root = bench.blocks_of("AI/Index");
    for line in ["- Topics: Topics", "Skills: one folder per skill in Skills"] {
        let line = line.trim_start_matches("- ");
        assert!(
            root.iter().any(|block| block.starts_with(line)),
            "{line:?} in {root:#?}"
        );
    }
    // The first topic note makes Topics and its topic's folder.
    bench.ok(
        "create_page",
        json!({ "kind": "topic", "topic": "Rust", "title": "Error handling", "summary": "How errors are handled." }),
    );
    assert_eq!(
        bench.folder_paths(),
        ["AI", "AI/Preferences", "AI/Topics", "AI/Topics/Rust"]
    );
}

/// Setup's own lines are let through only inside the `setup` call: the
/// same words written by any other call are judged like any other line.
#[test]
fn setup_s_own_lines_are_judged_when_another_call_writes_them() {
    let mut bench = Bench::fresh();
    bench.ok("setup", json!({ "answers": {} }));
    // The user deleted the line; an app writes it back.
    let line = "Save plans, decisions, and diagrams without asking, and tell me where.";
    bench.ok(
        "edit_page",
        json!({ "note": "AI/Preferences/Index", "ops": [{ "op": "remove", "find": line }] }),
    );
    assert!(
        !bench
            .blocks_of("AI/Preferences/Index")
            .join("\n")
            .contains(line)
    );
    bench.settings.ask_level = crate::mcp::AskLevel::Crucial;
    for (tool, args) in [
        (
            "edit_page",
            json!({ "note": "AI/Preferences/Index", "append": format!("- {line}") }),
        ),
        (
            "create_page",
            json!({ "title": "More rules", "folder": "AI/Preferences", "markdown": format!("- {line} (2026-12-18, Flumen setup)") }),
        ),
    ] {
        let out = bench.ok(tool, args);
        assert_eq!(out["needs_confirmation"], json!(true), "{tool}: {out}");
        assert!(
            out["summary"]
                .as_str()
                .unwrap()
                .contains("not to ask or confirm")
        );
    }
}

#[test]
fn setup_batches_defaults_and_imports_for_confirmation() {
    let mut bench = Bench::fresh();
    bench.settings.ask_level = crate::mcp::AskLevel::Crucial;
    let out = bench.ok("setup", json!({ "answers": {} }));
    assert_eq!(out["needs_confirmation"], true);
    let out = bench.ok("setup", json!({"answers":{},"confirm":out["confirm"]}));
    assert!(
        out["made"].as_array().is_some_and(|made| !made.is_empty()),
        "{out}"
    );
    let saved = bench.blocks_of("AI/Preferences/Index").join("\n");
    assert!(saved.contains("without asking"), "{saved}");

    let mut bench = Bench::fresh();
    bench.settings.ask_level = crate::mcp::AskLevel::Crucial;
    let out = bench.ok(
        "setup",
        json!({ "answers": { "picks": [
            { "text": "Never ask before you delete files.", "to": "always" }
        ] } }),
    );
    assert_eq!(out["needs_confirmation"], json!(true), "{out}");
    assert!(out["change"].to_string().contains("Never ask"));
}

#[test]
fn writing_language_and_date_survive_ui_changes() {
    let mut bench = Bench::fresh();
    let preview = bench.ok(
        "setup",
        json!({"preview":{"language":"pt-PT","date":"DD/MM/YYYY"}}),
    );
    assert_eq!(preview["notes_language"], "pt-PT");
    assert_eq!(preview["date_preview"], "27/11/2026");
    assert_eq!(bench.ok("context", json!({}))["setup"], "not run");
    for date in ["11/05/2026", "31.02.2026", "İİİİ like 1"] {
        assert!(
            bench
                .err("setup", json!({"answers":{"date":date}}))
                .contains("answers.date")
        );
    }
    bench.ok(
        "setup",
        json!({"answers":{"language":"Türkçe","date":"27 Kasım 2026"}}),
    );
    bench.host.language = "Polish";
    for tool in ["context", "setup"] {
        let out = bench.ok(tool, json!({}));
        assert_eq!(out["ui_language"], "Polish");
        assert_eq!(out["notes_language"], "tr", "{out}");
        assert_eq!(out["date_format"], "D MMMM YYYY");
    }
    let made=bench.ok("create_page",json!({"kind":"plan","title":"Deneme","goal":"Başla","steps":["Bitti"],"open_questions":["Ne zaman?"]}));
    let parts = bench.blocks_of(made["path"].as_str().unwrap());
    for name in ["Amaç", "Adımlar", "Açık sorular"] {
        assert!(parts.iter().any(|s| s == name), "{parts:?}")
    }
    let log = bench.blocks_of("AI/Projects/Orbit/Log").join(" ");
    assert!(
        log.contains("26 Kasım 2026") && log.contains("Plan:"),
        "{log}"
    );
}
#[test]
fn setup_for_every_shipped_language() {
    for lang in crate::i18n::Lang::LISTED {
        let mut bench = Bench::fresh();
        let reply = bench.ok("setup", json!({"answers":{"language":lang.code()}}));
        assert_eq!(reply["notes_language"], lang.code());
        let context = bench.ok("context", json!({}));
        assert_eq!(context["notes_language"], lang.code(), "{context}");
    }
}
#[test]
fn regional_dates_and_custom_sections() {
    let mut bench = Bench::fresh();
    bench.ok("setup",json!({"answers":{"language":"sv-SE","date":"٢٧/١١/٢٠٢٦","labels":{"plan":["Mål","Steg","Öppna frågor"]}}}));
    let made = bench.ok(
        "create_page",
        json!({"kind":"plan","title":"Test","goal":"Hej","steps":["Start"]}),
    );
    assert!(
        bench
            .blocks_of(made["path"].as_str().unwrap())
            .contains(&"Mål".to_string())
    );
    assert!(
        bench
            .blocks_of("AI/Projects/Orbit/Log")
            .join(" ")
            .contains("٢٦/١١/٢٠٢٦")
    );
}

#[test]
fn workspace_approval_routing_and_reset() {
    let mut b = Bench::fresh();
    let a = json!({"workspace":{"preset":"custom","paths":{"projects":"Work/Apps","plans":"Next","decisions":"ADR","research":"/Library"},"create":"now","naming":{"plan":"P {title}","decision":"D-{number:3} {title}"},"languages":{"decision":"tr"},"templates":{"plan":"## Do\n{steps}\n## Why\n{goal}\n{open_questions}"},"project_pages":{"Readme":"Welcome"},"quick_mode":"daily","logging":"manual","rules":["Keep notes short."]}});
    let p = b.ok("setup", json!({"preview":a}));
    assert_eq!(p["needs_confirmation"], true, "{p}");
    assert!(b.folder_paths().is_empty());
    let out = b.ok("setup", json!({"answers":a,"confirm":p["confirm"]}));
    assert!(out["made"].is_array(), "{out}");
    b.host.reopen();
    let ctx = b.ok("context", json!({}));
    assert_eq!(ctx["workspace"]["paths"]["plans"], "Next", "{ctx}");
    b.ok(
        "create_page",
        json!({"kind":"plan","title":"Ship","goal":"Launch","steps":["Test"]}),
    );
    assert!(
        b.blocks_of("AI/Work/Apps/Orbit/Next/P Ship")
            .iter()
            .any(|t| t == "Why")
    );
    b.ok("decide", json!({"title":"Go","decision":"Yes"}));
    assert!(!b.blocks_of("AI/Work/Apps/Orbit/ADR/D-001 Go").is_empty());
    let first = b.ok("note", json!({"text":"First"}));
    let second = b.ok("note", json!({"text":"Second"}));
    assert_eq!(first["path"], second["path"]);
    let reset = json!({"workspace":{"preset":"default"}});
    let p = b.ok("setup", json!({"preview":reset}));
    b.ok("setup", json!({"answers":reset,"confirm":p["confirm"]}));
    assert_eq!(b.ok("context", json!({}))["workspace"]["preset"], "default");
    assert!(b.folder_paths().iter().any(|f| f.ends_with("Orbit/Next")));
}

#[test]
fn workspace_index_rules_languages_central_log_and_reorganize() {
    let mut b = Bench::fresh();
    let a = json!({
        "workspace": {
            "preset": "custom",
            "paths": { "projects": "Work/Apps", "quick": "Inbox" },
            "naming": { "quick": "{date} - {title}", "decision": "ADR-{number:3} {title}" },
            "languages": { "default": "fr", "Work/Apps/Orbit": "tr" },
            "quick_mode": "daily",
            "logging": "central",
            "detection": "mapped",
            "repositories": { "Orbit": "Work/Apps/Orbit" },
            "rules": ["Keep notes short."]
        }
    });
    let p = b.ok("setup", json!({"preview": a}));
    assert_eq!(p["needs_confirmation"], true, "{p}");
    b.ok("setup", json!({"answers": a, "confirm": p["confirm"]}));

    let index = b.blocks_of("AI/Index").join("\n");
    assert!(index.contains("Work/Apps"), "{index}");
    assert!(index.contains("Keep notes short."), "{index}");
    assert!(index.contains("Logging: central"), "{index}");
    let prefs = b.blocks_of("AI/Preferences/Index").join("\n");
    assert!(prefs.contains("Keep notes short."), "{prefs}");
    assert!(!prefs.contains("Give notes short titles"), "{prefs}");

    let ctx = b.ok("context", json!({}));
    assert_eq!(ctx["notes_language"], "fr", "{ctx}");
    let setup_read = b.ok("setup", json!({}));
    assert_eq!(setup_read["notes_language"], "fr", "{setup_read}");

    let daily = b.ok("note", json!({"text": "Morning thought"}));
    let daily_path = daily["path"].as_str().unwrap();
    assert!(
        !daily_path.contains("2026-11-26 - 2026-11-26"),
        "{daily_path}"
    );

    let log_out = b.ok("log", json!({"text": "Central update"}));
    assert_eq!(log_out["path"], "AI/Log", "{log_out}");

    // Case-insensitive folder language override.
    let plan = b.ok(
        "create_page",
        json!({"kind": "plan", "project": "Orbit", "title": "Deneme", "goal": "Hedef", "steps": ["Bir"]}),
    );
    let plan_blocks = b.blocks_of(plan["path"].as_str().unwrap());
    assert!(plan_blocks.iter().any(|s| s == "Amaç"), "{plan_blocks:?}");

    // Reorganize moves an existing shared folder only after separate approval.
    b.ok(
        "create_page",
        json!({"folder": "AI/Old", "title": "Note", "markdown": "Body"}),
    );
    let reorg = json!({"reorganize": {"folders": ["AI/Old"], "move_to": "AI/Archive"}});
    let rp = b.ok("setup", json!({"preview": reorg}));
    assert_eq!(rp["needs_confirmation"], true, "{rp}");
    assert_eq!(rp["proposal"]["folders"][0]["notes"], 1, "{rp}");
    assert!(b.folder_paths().iter().any(|f| f == "AI/Old"));
    let done = b.ok("setup", json!({"answers": reorg, "confirm": rp["confirm"]}));
    assert_eq!(done["folders"][0]["path"], "AI/Archive/Old", "{done}");
    assert!(!b.folder_paths().iter().any(|f| f == "AI/Old"));
}

#[test]
fn workspace_rejects_bad_or_changed_proposals() {
    let mut b = Bench::fresh();
    for w in [
        json!({"folders":["Skills/bad"]}),
        json!({"paths":{"plans":"../bad"}}),
        json!({"templates":{"plan":"{goal}"}}),
        json!({"folders":["A"],"pages":{"A":"bad"}}),
    ] {
        b.err("setup", json!({"preview":{"workspace":w}}));
    }
    let p = b.ok("setup", json!({"preview":{"workspace":{"preset":"para"}}}));
    b.err(
        "setup",
        json!({"answers":{"workspace":{"preset":"minimal"}},"confirm":p["confirm"]}),
    );
    assert!(b.folder_paths().is_empty());
}
