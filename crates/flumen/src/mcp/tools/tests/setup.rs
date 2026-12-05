//! `setup`: the rounds with this PC's names, the preferences Flumen finds
//! in the other AI apps' files, and the notes one call with the answers
//! makes, which are the notes the setup rulebook made by hand.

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

/// The top-level `Index` the setup rulebook shows, for the repo `Orbit`.
const ROOT_INDEX: &str = "How my notes are laid out for AI apps. Read this before you save a note.

## Where notes go
- Put your notes beside mine, in the folders below.
- Projects: one folder per project in Projects, named after its repo folder, e.g. Projects/Orbit.
- Topic notes: one folder per topic in Topics, e.g. Topics/Rust/Error handling. A note tied to one project goes in that project's folder.
- Quick notes (\"note this\"): a scratch note at the top level, tagged scratch, titled by its first line.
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
- Quick notes: scratch
- In a project: Index, Roadmap, Architecture, Log
- Plans: Plans
- Decisions: Decisions, named 0001 Title
- Research: Research
- Diagrams: Diagrams

Titles, dates, language, and how to work with me are in Preferences/Index.

Flumen setup 1, 2026-11-26.";

const PREFERENCES: &str = "- Give notes short titles: a few words, no date, e.g. \"Sync plan\". (2026-11-26, Flumen setup)
- Write dates like 2026-11-26. (2026-11-26, Flumen setup)
- Write notes in English. (2026-11-26, Flumen setup)
- Save a preference I state and tell me where; ask before you save one you noticed from my corrections. (2026-11-26, Flumen setup)
- Save plans, decisions, and diagrams without asking, and tell me where. (2026-11-26, Flumen setup)
- Small fixes to my notes are fine; ask before you rewrite, move, rename, or trash one. (2026-11-26, Flumen setup)
- Use PowerShell, not bash. (2026-11-26, from .claude/CLAUDE.md)";

#[test]
fn the_rounds_carry_this_pcs_names_and_what_the_other_apps_files_hold() {
    let mut bench = Bench::fresh();
    let out = bench.ok("setup", json!({}));
    let reply = out.to_string();
    eprintln!("setup rounds reply: {} chars", reply.len());
    let rounds: Vec<&str> = out["rounds"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r.as_str().unwrap())
        .collect();
    assert_eq!(rounds.len(), 4);
    for (n, round) in rounds.iter().enumerate() {
        assert!(
            round.starts_with(&format!("Flumen setup, round {} of 4: ", n + 1)),
            "{round}"
        );
        assert!(
            round.contains("Reply \"ok\", or change any line"),
            "{round}"
        );
    }
    assert!(rounds[1].contains("Projects/<repo folder name>. For this repo: Projects/Orbit.\n"));
    assert!(rounds[1].contains("\"- 2026-11-26: Saved the sync plan. (Claude Code)\""));
    assert!(!rounds.iter().any(|round| round.contains("Archive")));
    assert!(rounds[2].contains("not \"2026-11-26 sync plan v2\""));
    assert!(rounds[2].contains("2. Dates: 2026-11-26.\n"));
    assert!(
        rounds[2].contains("3. Notes are written in English, the language you write to me in.")
    );
    assert!(rounds[3].contains("\"5: 1, 3\" or \"5: all\":\n{found}"));
    assert!(rounds[3].ends_with("e.g. \"5: 1, 3\" or \"5: all, 2 to Always\"."));
    // Round 1 is the rulebook's, word for word.
    assert!(
        rounds[0]
            .contains("\n2. Top-level folders: Projects, Topics, Preferences, Skills. Setup makes Preferences and this repo's project folder; the others come with their first note.\n")
    );
    assert!(
        rounds[0]
            .ends_with("Reply \"ok\", or change any line, e.g. \"2: rename Topics to Notes\".")
    );

    // Flumen read the files itself and kept only the lines that pass.
    assert_eq!(
        out["found"],
        json!({
            ".claude/CLAUDE.md": ["Use PowerShell, not bash.", "Keep replies short and plain."],
            "AGENTS.md in this repo": [
                "Run the tests before saying a change works. Wrap paragraphs like this one, which goes on over a second line."
            ]
        })
    );
    assert!(out.get("setup").is_none());
    assert!(!reply.contains("Flumen wrote this line"));
}

#[test]
fn a_fresh_folder_gets_the_notes_the_rulebook_makes_in_one_call() {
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
    assert_eq!(saved.as_array().unwrap().len(), 3, "{saved}");
    out.as_object_mut().unwrap().remove("tell_user").unwrap();
    let reply = out.to_string();
    eprintln!("setup answers reply: {} chars: {reply}", reply.len());
    assert!(reply.len() <= 600, "{reply}");
    assert_eq!(
        out,
        json!({
            "made": [
                "Preferences/Index", "Preferences/Git", "Projects/Orbit/Index", "Index"
            ],
            "always": 7
        })
    );
    assert_eq!(bench.blocks_of("Index"), blocks(ROOT_INDEX));
    assert_eq!(bench.blocks_of("Preferences/Index"), blocks(PREFERENCES));
    assert_eq!(
        bench.blocks_of("Preferences/Git"),
        ["Commit messages say why, not what. (2026-11-26, from .codex/AGENTS.md)"]
    );
    assert_eq!(
        bench.blocks_of("Projects/Orbit/Index"),
        [
            "Orbit: the code in the Orbit repo.",
            "Preferences",
            "Run the tests before saying a change works. (2026-11-26, from AGENTS.md in this repo)"
        ]
    );
    // Setup makes only Preferences and the project folder: Topics and
    // Skills come with their first note, and Archive is gone.
    assert_eq!(
        bench.folder_paths(),
        ["Preferences", "Projects", "Projects/Orbit"]
    );

    // The app sees setup as done, with its project and Always lines.
    let context = bench.ok("context", json!({}));
    assert_eq!(context["setup"], "done");
    assert_eq!(context["project"]["path"], "Projects/Orbit");
    assert_eq!(context["always"].as_array().unwrap().len(), 7);

    // A second run says how to change what is there instead.
    let again = bench.err("setup", json!({ "answers": {} }));
    assert!(
        again.contains("setup ran before (Flumen setup 1, 2026-11-26.)")
            && again.contains("edit_page note=\"Index\""),
        "{again}"
    );
    let rounds = bench.ok("setup", json!({}));
    assert_eq!(rounds["setup"], "done");
    assert_eq!(rounds["last"], "Flumen setup 1, 2026-11-26.");
    // What Preferences holds isn't offered again.
    assert_eq!(
        rounds["found"][".claude/CLAUDE.md"],
        json!(["Keep replies short and plain."])
    );
}

#[test]
fn changed_lines_rename_folders_and_set_the_formats_flumen_then_uses() {
    let mut bench = Bench::fresh();
    let out = bench.ok(
        "setup",
        json!({ "answers": {
            "1.1": "AI apps' notes go all under AI/, apart from Preferences and Skills.",
            "1.2": "rename Topics to Notes",
            "1.3": "Quick notes: one note each in Inbox/, titled by its first line.",
            "2.4": "Decisions: one numbered page each, e.g. Decisions/D-0003 Store versions in SQLite.",
            "3.2": "Dates: 27.11.2026.",
            "3.3": "Notes are written in German, the language you write to me in.",
            "3.9": "Quick note: my words, tidied into full sentences.",
            "4.2": "Never save a preference you noticed without asking me.",
            "about": "Orbit: a small game about moons."
        } }),
    );
    assert_eq!(
        out["made"],
        json!(["Preferences/Index", "AI/Projects/Orbit/Index", "Index"])
    );
    let root = bench.blocks_of("Index");
    for line in [
        "Put your notes under AI/, in AI/Projects and AI/Notes; Preferences and Skills stay at the top level.",
        "Topic notes: one folder per topic in AI/Notes, e.g. AI/Notes/Rust/Error handling. A note tied to one project goes in that project's folder.",
        "Quick notes (\"note this\"): one note each in Inbox, titled by its first line.",
        "Decisions: one numbered page each, e.g. Decisions/D-0003 Store versions in SQLite.",
        "Quick note: my words, tidied into full sentences.",
        "Projects: AI/Projects",
        "Topics: AI/Notes",
        "Quick notes: Inbox",
        "Decisions: Decisions, named D-0001 Title",
    ] {
        assert!(
            root.iter().any(|block| block == line),
            "{line:?} in {root:#?}"
        );
    }
    let prefs = bench.blocks_of("Preferences/Index");
    assert_eq!(prefs.len(), 7, "{prefs:#?}");
    assert_eq!(
        prefs[1],
        "Write dates like 27.11.2026. (2026-11-26, Flumen setup)"
    );
    assert_eq!(
        prefs[2],
        "Write notes in German. (2026-11-26, Flumen setup)"
    );
    assert_eq!(
        prefs[3],
        "Save a preference I state, and tell me where. (2026-11-26, Flumen setup)"
    );
    assert_eq!(
        prefs[4],
        "Never save a preference you noticed without asking me. (2026-11-26, Flumen setup)"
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
    assert_eq!(decided["number"], "D-0001", "{decided}");
    let path = decided["path"].as_str().unwrap();
    assert_eq!(path, "AI/Projects/Orbit/Decisions/D-0001 Use SQLite");
}

#[test]
fn answers_that_dont_fit_say_what_to_send_and_make_nothing() {
    let mut bench = Bench::fresh();
    for (answers, says) in [
        (json!({ "9.1": "x" }), "answers: \"9.1\" isn't a line"),
        (
            json!({ "4.5": "1, 3" }),
            "answers.4.5: the preferences the user picked go in picks",
        ),
        (
            json!({ "1.2": "Top-level folders: Projects." }),
            "answers.1.2: give the four top-level folders in order",
        ),
        (
            json!({ "1.2": "rename Preferences to Prefs" }),
            "Preferences and Skills keep their names",
        ),
        (
            json!({ "2.4": "Decisions: one page each, e.g. Decisions/Store versions." }),
            "answers.2.4: give an example with its number",
        ),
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
            "answers.picks: 5 go to always, but Preferences/Index holds 10 lines and setup's own take 6; send 1 of them to a topic",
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

#[test]
fn a_private_folder_with_a_name_setup_needs_stops_it_before_anything_is_made() {
    let mut bench = Bench::fresh();
    let now = bench.host.now;
    // The user's own Projects folder, not shared, with a private note.
    let lib = bench.host.library();
    let projects = lib.create_folder("Projects", None, now).unwrap();
    let (note, _) = lib
        .create_ai_page(
            Some("Hidden draft"),
            parse_markdown("The xylophone plan."),
            "ai",
            &[],
            now,
        )
        .unwrap();
    lib.set_space_folder(note, Some(projects)).unwrap();
    let tag = lib.ai_tag_id("ai").unwrap();
    lib.untag_space(note, tag).unwrap();
    let folders = bench.host.library().folders().count();

    let err = bench.err("setup", json!({ "answers": {} }));
    assert!(
        err.starts_with("answers.1.2: nothing was made. Ask the user: \"You already have a private folder named Projects. You can share it in Flumen (right-click it, Share with AI) and tell me, or I can use another name, such as AI projects. Which do you want?\""),
        "{err}"
    );
    assert!(
        err.contains(
            "answers={\"1.2\": \"Top-level folders: AI projects, Topics, Preferences, Skills.\"}"
        ),
        "{err}"
    );
    assert_eq!(bench.host.library().folders().count(), folders);
    assert_eq!(bench.ok("context", json!({}))["setup"], "not run");

    // With the name the user picks, setup goes on and leaves theirs alone.
    // An Archive an app still lists from before M31c is left out.
    let out = bench.ok(
        "setup",
        json!({ "answers": { "1.2": "Top-level folders: AI projects, Topics, Preferences, Skills, Archive." } }),
    );
    assert_eq!(out["made"][0], "Preferences/Index");
    assert!(
        out["made"]
            .as_array()
            .unwrap()
            .contains(&json!("AI projects/Orbit/Index"))
    );
    let lib = bench.host.library();
    assert!(!lib.folder(projects).unwrap().shared_with_ai());
    bench.assert_nothing_private();

    // A private Preferences folder can't be renamed around.
    let mut bench = Bench::fresh();
    let now = bench.host.now;
    bench
        .host
        .library()
        .create_folder("Preferences", None, now)
        .unwrap();
    let err = bench.err("setup", json!({ "answers": {} }));
    assert!(
        err.contains("private folder named Preferences") && err.contains("by that name"),
        "{err}"
    );
}

#[test]
fn setup_needs_an_open_connection_that_may_edit() {
    let mut bench = Bench::fresh();
    bench.connect(Some("Projects/Orbit"), true);
    for args in [json!({}), json!({ "answers": {} })] {
        let err = bench.err("setup", args);
        assert!(
            err.starts_with("Setup needs an AI app that isn't limited to one project"),
            "{err}"
        );
    }
    let mut bench = Bench::fresh();
    bench.settings.notes_access = NotesAccess::ReadOnly;
    let err = bench.err("setup", json!({}));
    assert!(
        err.starts_with(
            "Setup makes folders and notes, so this app needs Read & Edit in Flumen, Settings, Local AI"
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
    let rounds = out["rounds"].as_array().unwrap();
    assert!(
        rounds[1]
            .as_str()
            .unwrap()
            .contains("This chat has no repo, so I make no project folder now.")
    );
    assert!(out["found"].get("AGENTS.md in this repo").is_none());
    assert!(out["found"].get(".claude/CLAUDE.md").is_some());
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
    let dir = TempDir::new();
    let home = dir.0.join("home");
    let repo: PathBuf = dir.0.join("Orbit");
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
        let reply = bench.ok(&name, args);
        assert!(!reply.to_string().contains("\"error\""), "{name}: {reply}");
    }
    // The example renames Topics, and picks a line for Always.
    let always = bench.ok("read", json!({ "note": "Preferences/Index" }));
    assert!(
        always["markdown"]
            .as_str()
            .unwrap()
            .contains("Use PowerShell, not bash."),
        "{always}"
    );
    let index = bench.ok("read", json!({ "note": "Index" }));
    assert!(
        index["markdown"].as_str().unwrap().contains("Notes"),
        "{index}"
    );
}

#[test]
fn answers_in_turkish_and_other_scripts_never_panic_or_shift() {
    // Each answer once made a slice from offsets in the lowercased text,
    // where `İ` is longer than in the line itself.
    let mut bench = Bench::fresh();
    let err = bench.err("setup", json!({ "answers": { "2.4": "İİİİ e.g." } }));
    assert!(
        err.starts_with("answers.2.4: give an example with its number"),
        "{err}"
    );
    for (answers, line, want) in [
        (
            json!({ "3.2": "İstanbul style, dates like 27.11.2026." }),
            1,
            "Write dates like 27.11.2026. (2026-11-26, Flumen setup)",
        ),
        (
            json!({ "3.2": "İİİİ like 1" }),
            1,
            "Write dates like 1. (2026-11-26, Flumen setup)",
        ),
        (
            json!({ "3.3": "İİİİ in x" }),
            2,
            "Write notes in x. (2026-11-26, Flumen setup)",
        ),
        (
            json!({ "3.3": "Notlar Türkçe yazılır, İzmir'de: in Türkçe." }),
            2,
            "Write notes in Türkçe. (2026-11-26, Flumen setup)",
        ),
        (
            json!({ "3.2": "Ημερομηνίες like 27.11.2026" }),
            1,
            "Write dates like 27.11.2026. (2026-11-26, Flumen setup)",
        ),
    ] {
        let mut bench = Bench::fresh();
        bench.ok("setup", json!({ "answers": answers }));
        let prefs = bench.blocks_of("Preferences/Index");
        assert_eq!(prefs[line], want, "{answers}");
    }
    let mut bench = Bench::fresh();
    bench.ok(
        "setup",
        json!({ "answers": { "2.4": "İİ Kararlar, e.g. Decisions/K-0003 İstanbul'a taşın." } }),
    );
    let root = bench.blocks_of("Index");
    assert!(
        root.iter()
            .any(|line| line == "Decisions: Decisions, named K-0001 Title"),
        "{root:#?}"
    );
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
fn the_rounds_say_what_replaces_found_in_round_four() {
    let mut bench = Bench::fresh();
    let out = bench.ok("setup", json!({}));
    let how = out["found_into"].as_str().unwrap();
    assert!(how.contains("replace {found}"), "{how}");
    assert!(how.contains("-> Always (from .claude/CLAUDE.md)"), "{how}");
    // With nothing found, round 4 holds no {found} and there is no field.
    let mut bench = Bench::fresh();
    let home = bench.host.dir.0.join("home");
    std::fs::remove_dir_all(&home).unwrap();
    std::fs::remove_file(
        bench
            .host
            .dir
            .0
            .join("repo")
            .join("Orbit")
            .join("AGENTS.md"),
    )
    .unwrap();
    let out = bench.ok("setup", json!({}));
    assert!(out.get("found_into").is_none(), "{out}");
    assert!(!out["rounds"][3].as_str().unwrap().contains("{found}"));
}

#[test]
fn the_always_limit_counts_the_lines_preferences_holds_already() {
    // Three lines are there before setup: with setup's own six, two picks
    // to Always are one too many.
    let mut bench = Bench::fresh();
    bench.ok(
        "create_page",
        json!({ "title": "Index", "folder": "Preferences", "markdown": "- Use tabs.\n- Be brief.\n- Write in English." }),
    );
    let picks = json!([
        { "text": "Use PowerShell, not bash.", "to": "always" },
        { "text": "Keep replies short and plain.", "to": "always" }
    ]);
    let err = bench.err("setup", json!({ "answers": { "picks": picks } }));
    assert!(
        err.starts_with("answers.picks: 2 new lines go to always, but Preferences/Index holds 10 lines, has 3 already, and setup adds 6; send 1 of the picks to a topic, like \"to\": \"topic:Git\""),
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
            .starts_with("Preferences/Index (+7)"),
        "{out}"
    );
    assert_eq!(bench.blocks_of("Preferences/Index").len(), 10);

    // With eight there, setup's own lines don't fit: the user moves some.
    let mut bench = Bench::fresh();
    let lines: Vec<String> = (1..=8)
        .map(|n| format!("- Rule number {n} here."))
        .collect();
    bench.ok(
        "create_page",
        json!({ "title": "Index", "folder": "Preferences", "markdown": lines.join("\n") }),
    );
    let err = bench.err("setup", json!({ "answers": {} }));
    assert!(
        err.starts_with(
            "answers: Preferences/Index has 8 lines already, and setup's own 6 don't fit in its 10"
        ) && err.contains("edit_page note=\"Preferences/Index\""),
        "{err}"
    );
    assert!(bench.ok("context", json!({}))["setup"] == "not run");
}

#[test]
fn only_a_repo_folder_is_a_repo() {
    let no_repo = "This chat has no repo, so I make no project folder now.";
    // A system folder, and a folder with no repo marker.
    let mut bench = Bench::fresh();
    let plain = bench.host.dir.0.join("Downloads");
    std::fs::create_dir_all(&plain).unwrap();
    write(&plain.join("AGENTS.md"), "- Never read this line here.\n");
    for cwd in [
        "C:\\Windows\\System32".to_owned(),
        "C:\\".to_owned(),
        "C:\\Users".to_owned(),
        "C:\\Program Files\\Git".to_owned(),
        plain.to_string_lossy().into_owned(),
    ] {
        bench.client = json!({ "app": "claude", "via": "command", "cwd": cwd });
        let out = bench.ok("setup", json!({}));
        assert!(
            out["rounds"][1].as_str().unwrap().contains(no_repo),
            "{cwd}"
        );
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
            out["rounds"][1]
                .as_str()
                .unwrap()
                .contains("For this repo: Projects/Orbit."),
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
    assert_eq!(out["made"], json!(["Preferences/Index", "Index"]));
    assert_eq!(bench.folder_paths(), ["Preferences"]);
    // The top-level Index still says where topic notes and skills go.
    let root = bench.blocks_of("Index");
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
        ["Preferences", "Topics", "Topics/Rust"]
    );
}
