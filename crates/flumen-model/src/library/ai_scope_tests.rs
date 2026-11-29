//! What AI apps see (M31): the visibility rule, the trimmed tree, paths,
//! agent folders, `Index` notes, and the context. Every private folder and
//! note here has "secret" or "hidden" in its name, so a check can tell that
//! none comes out.

use super::*;
use crate::markdown_import::parse_markdown;
use crate::tag::TagName;

type Lib = Library<Vec<Vec<Change>>>;

const TAG: &str = "ai";

fn t(millis: i64) -> Timestamp {
    Timestamp::from_millis(millis)
}

fn open() -> Lib {
    let mut lib = Library::open(
        Snapshot {
            ui: UiState::new(Page::Spaces, None),
            ..Snapshot::default()
        },
        vec![],
        t(0),
    );
    lib.sink.clear();
    lib
}

fn scope() -> AiScope {
    AiScope::new(TAG)
}

/// A page titled `title` holding `markdown`, in `folder`, carrying the
/// allowlist tag when `tagged` or when `folder` is shared, which tags it.
fn page(
    lib: &mut Lib,
    title: &str,
    markdown: &str,
    folder: Option<FolderId>,
    tagged: bool,
) -> SpaceId {
    let (id, _) = lib
        .create_ai_page(Some(title), parse_markdown(markdown), TAG, &[], t(10))
        .unwrap();
    if !tagged {
        let tag = lib.ai_tag_id(TAG).unwrap();
        lib.untag_space(id, tag).unwrap();
    }
    lib.set_space_folder(id, folder).unwrap();
    id
}

fn folder(lib: &mut Lib, name: &str, parent: Option<FolderId>, shared: bool) -> FolderId {
    let id = lib.create_folder(name, parent, t(2)).unwrap();
    if shared {
        lib.set_folder_shared(id, true, t(3)).unwrap();
    }
    id
}

/// No private name in `text`.
fn clean(text: &str) {
    let lower = text.to_lowercase();
    assert!(
        !lower.contains("secret") && !lower.contains("hidden"),
        "a private name came out: {text}"
    );
}

/// The library most tests share:
///
/// - `Projects` (not shared) / `Flumen` (shared) / `Plans` (not shared,
///   shared by `Flumen`), with `Sync plan` in `Plans` and `Roadmap` in
///   `Flumen`.
/// - `Projects/Secret stuff` (private) holding `Hidden idea`, and an
///   untagged `Hidden draft` directly in `Projects`.
/// - `Diary` (private) holding the tagged `Tagged day` and the untagged
///   `Hidden day`.
/// - `Secret` (private) / `Secret inner` (private), holding `Hidden plan`.
/// - At the top level the tagged `Loose note` and the untagged `Hidden
///   loose`.
struct World {
    lib: Lib,
    projects: FolderId,
    flumen: FolderId,
    plans: FolderId,
    secret_stuff: FolderId,
    diary: FolderId,
    secret: FolderId,
    secret_inner: FolderId,
    sync_plan: SpaceId,
    roadmap: SpaceId,
    hidden_idea: SpaceId,
    hidden_draft: SpaceId,
    tagged_day: SpaceId,
    hidden_day: SpaceId,
    hidden_plan: SpaceId,
    loose: SpaceId,
    hidden_loose: SpaceId,
}

fn world() -> World {
    let mut lib = open();
    let projects = folder(&mut lib, "Projects", None, false);
    let flumen = folder(&mut lib, "Flumen", Some(projects), true);
    let plans = folder(&mut lib, "Plans", Some(flumen), false);
    let secret_stuff = folder(&mut lib, "Secret stuff", Some(projects), false);
    let diary = folder(&mut lib, "Diary", None, false);
    let secret = folder(&mut lib, "Secret", None, false);
    let secret_inner = folder(&mut lib, "Secret inner", Some(secret), false);
    let sync_plan = page(
        &mut lib,
        "Sync plan",
        "Sync every hour.",
        Some(plans),
        false,
    );
    let roadmap = page(&mut lib, "Roadmap", "- one", Some(flumen), false);
    let hidden_idea = page(&mut lib, "Hidden idea", "x", Some(secret_stuff), false);
    let hidden_draft = page(&mut lib, "Hidden draft", "x", Some(projects), false);
    let tagged_day = page(&mut lib, "Tagged day", "x", Some(diary), true);
    let hidden_day = page(&mut lib, "Hidden day", "x", Some(diary), false);
    let hidden_plan = page(&mut lib, "Hidden plan", "x", Some(secret_inner), false);
    let loose = page(&mut lib, "Loose note", "x", None, true);
    let hidden_loose = page(&mut lib, "Hidden loose", "x", None, false);
    World {
        lib,
        projects,
        flumen,
        plans,
        secret_stuff,
        diary,
        secret,
        secret_inner,
        sync_plan,
        roadmap,
        hidden_idea,
        hidden_draft,
        tagged_day,
        hidden_day,
        hidden_plan,
        loose,
        hidden_loose,
    }
}

fn paths(lib: &Lib, folders: &[FolderId]) -> Vec<String> {
    folders.iter().map(|id| lib.folder_path(*id)).collect()
}

fn titles(notes: &[&Space]) -> Vec<String> {
    let mut titles: Vec<String> = notes.iter().map(|s| link_title(s)).collect();
    titles.sort();
    titles
}

#[test]
fn a_note_shows_by_its_tag_or_a_shared_folder_at_any_depth() {
    let w = world();
    let s = scope();
    let lib = &w.lib;
    assert!(lib.ai_visible(w.roadmap, &s), "in a shared folder");
    assert!(
        lib.ai_visible(w.sync_plan, &s),
        "in a folder a shared one holds"
    );
    assert!(
        lib.ai_visible(w.tagged_day, &s),
        "by its tag in a private folder"
    );
    assert!(lib.ai_visible(w.loose, &s), "by its tag at the top level");
    for hidden in [
        w.hidden_idea,
        w.hidden_draft,
        w.hidden_day,
        w.hidden_plan,
        w.hidden_loose,
        SpaceId::INBOX,
    ] {
        assert!(!lib.ai_visible(hidden, &s));
        assert!(lib.ai_note_path(hidden, &s).is_none());
    }
    assert_eq!(
        titles(&lib.ai_visible_notes(&s)),
        ["Loose note", "Roadmap", "Sync plan", "Tagged day"]
    );
    assert!(lib.folder_shared(w.plans) && lib.folder_shared(w.flumen));
    assert!(!lib.folder_shared(w.projects) && !lib.folder_shared(w.diary));
    assert_eq!(
        lib.ai_note_path(w.sync_plan, &s).as_deref(),
        Some("Projects/Flumen/Plans/Sync plan")
    );
    assert_eq!(lib.ai_note_path(w.loose, &s).as_deref(), Some("Loose note"));
}

#[test]
fn the_trash_follows_the_same_rule() {
    let mut w = world();
    let s = scope();
    w.lib.trash_space(w.roadmap, t(20));
    w.lib.trash_space(w.hidden_day, t(21));
    assert!(!w.lib.ai_visible(w.roadmap, &s));
    assert!(w.lib.ai_visible_trashed(w.roadmap, &s).is_some());
    assert!(w.lib.ai_visible_trashed(w.hidden_day, &s).is_none());
    let trashed: Vec<SpaceId> = w
        .lib
        .ai_trashed_notes(&s)
        .iter()
        .map(|(n, _)| n.id())
        .collect();
    assert_eq!(trashed, [w.roadmap]);
    assert_eq!(
        w.lib.ai_resolve_trashed("Projects/Flumen/Roadmap", &s),
        Ok(w.roadmap)
    );
    assert!(
        w.lib
            .ai_resolve_note("Projects/Flumen/Roadmap", &s)
            .is_err()
    );
    let hidden = w.lib.ai_resolve_trashed(&w.hidden_day.to_string(), &s);
    assert_eq!(
        hidden,
        Err(PathError::NoNote {
            path: w.hidden_day.to_string(),
            folder: None
        })
    );
}

#[test]
fn the_trimmed_tree_shows_shared_folders_their_parents_and_folders_of_tagged_notes() {
    let w = world();
    let lib = &w.lib;
    let tree = lib.ai_visible_folders(&scope());
    assert_eq!(
        paths(lib, &tree),
        [
            "Diary",
            "Projects",
            "Projects/Flumen",
            "Projects/Flumen/Plans"
        ]
    );
    for private in [w.secret, w.secret_inner, w.secret_stuff] {
        assert!(!lib.ai_folder_shows(private, &scope()));
        assert!(lib.ai_folder_path(private, &scope()).is_none());
    }
    // An empty folder inside a shared one is shared, so it shows.
    let mut lib = w.lib;
    let empty = lib.create_folder("Empty", Some(w.plans), t(30)).unwrap();
    assert!(lib.ai_folder_shows(empty, &scope()));
}

#[test]
fn strict_sees_only_its_project_and_a_private_project_sees_nothing() {
    let w = world();
    let lib = &w.lib;
    let strict = scope().with_project(Some(w.flumen), true);
    assert_eq!(
        titles(&lib.ai_visible_notes(&strict)),
        ["Roadmap", "Sync plan"]
    );
    assert!(!lib.ai_visible(w.loose, &strict));
    assert!(!lib.ai_visible(w.tagged_day, &strict));
    assert_eq!(
        paths(lib, &lib.ai_visible_folders(&strict)),
        ["Projects/Flumen", "Projects/Flumen/Plans"]
    );
    assert_eq!(
        lib.ai_resolve_note("Projects/Flumen/Plans/Sync plan", &strict),
        Ok(w.sync_plan)
    );
    let outside = lib.ai_resolve_folder("Diary", &strict).unwrap_err();
    assert_eq!(
        outside.to_string(),
        "\"Diary\" is outside the project folder \"Projects/Flumen\", and this connection is \
         strict; use a path inside it"
    );
    assert!(matches!(
        lib.ai_resolve_folder("/", &strict),
        Err(PathError::OutsideProject { .. })
    ));
    assert_eq!(
        lib.ai_resolve_folder("projects/flumen", &strict),
        Ok(Some(w.flumen))
    );
    assert!(matches!(
        lib.ai_resolve_note("Loose note", &strict),
        Err(PathError::NoNote { .. })
    ));
    // Not strict, the same project only says where to start.
    let loose = scope().with_project(Some(w.flumen), false);
    assert!(lib.ai_visible(w.loose, &loose));
    assert_eq!(lib.ai_project(&loose), Some(w.flumen));

    // A project folder that doesn't show counts as none, and names nothing.
    for private in [w.secret, w.secret_inner] {
        let strict = scope().with_project(Some(private), true);
        assert!(lib.ai_project(&strict).is_none());
        assert!(lib.ai_visible_notes(&strict).is_empty());
        assert!(lib.ai_visible_folders(&strict).is_empty());
        let error = lib.ai_resolve_folder("Secret", &strict).unwrap_err();
        assert_eq!(error, PathError::NoProject);
        clean(&error.to_string());
        clean(&format!("{:?}", lib.ai_context(&strict)));
    }
    // Strict with no project sees nothing either.
    let none = scope().with_project(None, true);
    assert!(lib.ai_visible_notes(&none).is_empty());
}

#[test]
fn no_function_and_no_error_names_a_private_folder_or_note() {
    let mut w = world();
    let scopes = [
        scope(),
        scope().with_project(Some(w.flumen), true),
        scope().with_project(Some(w.secret), false),
        scope().with_project(Some(w.secret), true),
    ];
    // Paths an agent might try, none naming a private thing itself.
    let asks = [
        "Projects/Nope",
        "Projects/Flumen/Nope",
        "Projects",
        "Nope/Deeper/Note",
        "",
        "/",
        "Untitled",
    ];
    for s in &scopes {
        let lib = &w.lib;
        for folder in lib.ai_visible_folders(s) {
            clean(&lib.folder_path(folder));
        }
        for note in lib.ai_visible_notes(s) {
            clean(&lib.ai_note_path(note.id(), s).unwrap());
        }
        for (note, _) in lib.ai_trashed_notes(s) {
            clean(&lib.ai_note_path(note.id(), s).unwrap());
        }
        for ask in asks {
            if let Err(error) = lib.ai_resolve_note(ask, s) {
                clean(&error.to_string());
                clean(&format!("{error:?}"));
            }
            if let Err(error) = lib.ai_resolve_folder(ask, s) {
                clean(&error.to_string());
                clean(&format!("{error:?}"));
            }
        }
        clean(&format!("{:?}", lib.ai_context(s)));
        assert!(lib.project_for_cwd("Secret inner", s).is_none());
        assert!(lib.project_for_cwd("Secret stuff", s).is_none());
    }
    // The count of notes a folder holds counts only visible ones: Projects
    // holds `Hidden draft` directly, which isn't counted.
    let error = w
        .lib
        .ai_resolve_note("Projects/Nope", &scope())
        .unwrap_err();
    assert_eq!(
        error,
        PathError::NoNote {
            path: "Projects/Nope".into(),
            folder: Some(("Projects".into(), 0)),
        }
    );
    assert_eq!(
        error.to_string(),
        "no visible note \"Projects/Nope\"; Projects holds 0 notes, browse it"
    );
    // An agent's own folder walk stops at a private name without naming
    // more than it typed.
    for s in &scopes[..2] {
        if let Err(error) = w
            .lib
            .ai_ensure_folder("Projects/Flumen/New/Deeper", s, t(40))
        {
            clean(&error.to_string());
        }
    }
}

#[test]
fn an_invisible_note_gives_the_error_a_missing_one_gives() {
    let w = world();
    let s = scope();
    let lib = &w.lib;
    for (hidden, path) in [
        (w.hidden_plan, "Secret/Secret inner/Hidden plan"),
        (w.hidden_idea, "Projects/Secret stuff/Hidden idea"),
        (w.hidden_loose, "Hidden loose"),
    ] {
        let by_path = lib.ai_resolve_note(path, &s).unwrap_err();
        let missing = lib
            .ai_resolve_note(&path.replace("Hidden", "Gone"), &s)
            .unwrap_err();
        let shape = |e: &PathError| match e {
            PathError::NoNote { folder, .. } => folder.clone(),
            other => panic!("not a missing note: {other:?}"),
        };
        assert_eq!(shape(&by_path), shape(&missing), "{path}");
        let by_id = lib.ai_resolve_note(&hidden.to_string(), &s).unwrap_err();
        let random = SpaceId::generate().to_string();
        let unknown = lib.ai_resolve_note(&random, &s).unwrap_err();
        assert_eq!(
            by_id.to_string().replace(&hidden.to_string(), "<id>"),
            unknown.to_string().replace(&random, "<id>")
        );
    }
    // The deepest visible folder is named, so the agent can browse it.
    assert_eq!(
        lib.ai_resolve_note("Projects/Secret stuff/Hidden idea", &s),
        Err(PathError::NoNote {
            path: "Projects/Secret stuff/Hidden idea".into(),
            folder: Some(("Projects".into(), 0)),
        })
    );
}

#[test]
fn paths_match_ignoring_case_and_spaces_and_name_both_of_two_notes() {
    let mut w = world();
    let s = scope();
    assert_eq!(
        w.lib
            .ai_resolve_note("  projects / FLUMEN /plans/ sync   PLAN ", &s),
        Ok(w.sync_plan)
    );
    assert_eq!(
        w.lib.ai_resolve_note(&w.roadmap.to_string(), &s),
        Ok(w.roadmap)
    );
    assert_eq!(w.lib.ai_resolve_note("loose note", &s), Ok(w.loose));
    assert_eq!(
        w.lib.ai_resolve_folder("projects/flumen/", &s),
        Ok(Some(w.flumen))
    );
    assert_eq!(w.lib.ai_resolve_folder("", &s), Ok(None));

    // A second visible note with the same title: both ids, oldest first.
    let twin = page(&mut w.lib, "sync plan", "x", Some(w.plans), false);
    let error = w
        .lib
        .ai_resolve_note("Projects/Flumen/Plans/Sync plan", &s)
        .unwrap_err();
    assert_eq!(
        error,
        PathError::Several {
            path: "Projects/Flumen/Plans/Sync plan".into(),
            ids: vec![w.sync_plan, twin],
        }
    );
    assert!(error.to_string().contains(&twin.to_string()));

    // A private note with a visible note's path never makes it ambiguous.
    let mut w = world();
    let tagged = page(&mut w.lib, "Hidden loose", "x", None, true);
    assert_eq!(w.lib.ai_resolve_note("Hidden loose", &s), Ok(tagged));
    assert_ne!(tagged, w.hidden_loose);

    // A missing note in a visible folder names that folder and its count.
    assert_eq!(
        w.lib
            .ai_resolve_note("Projects/Flumen/Nope", &s)
            .unwrap_err()
            .to_string(),
        "no visible note \"Projects/Flumen/Nope\"; Projects/Flumen holds 1 note, browse it"
    );
    assert_eq!(
        w.lib.ai_resolve_folder("Projects/Flumen/Plans/Nope", &s),
        Err(PathError::NoFolder {
            path: "Projects/Flumen/Plans/Nope".into(),
            folder: Some(("Projects/Flumen/Plans".into(), 1)),
        })
    );
}

#[test]
fn an_agent_makes_shared_folders_and_stops_at_a_private_one() {
    let mut w = world();
    let s = scope();
    let made = w
        .lib
        .ai_ensure_folder("Topics/Rust/Async", &s, t(50))
        .unwrap()
        .unwrap();
    assert_eq!(w.lib.folder_path(made), "Topics/Rust/Async");
    let topics = w.lib.folder(made).unwrap().parent().unwrap();
    let topics = w.lib.folder(topics).unwrap().parent().unwrap();
    for id in [made, topics] {
        assert!(w.lib.folder(id).unwrap().shared_with_ai(), "made shared");
    }
    // Using visible folders makes nothing, and shares none of the user's.
    let before = w.lib.folders().count();
    let research = w
        .lib
        .ai_ensure_folder("projects/flumen/Research", &s, t(51))
        .unwrap()
        .unwrap();
    assert_eq!(w.lib.folder_path(research), "Projects/Flumen/Research");
    assert_eq!(w.lib.folders().count(), before + 1);
    let ideas = w
        .lib
        .ai_ensure_folder("Projects/Ideas", &s, t(52))
        .unwrap()
        .unwrap();
    assert!(w.lib.folder(ideas).unwrap().shared_with_ai());
    assert!(!w.lib.folder(w.projects).unwrap().shared_with_ai());
    assert_eq!(
        w.lib.ai_ensure_folder("Projects/Flumen", &s, t(53)),
        Ok(Some(w.flumen))
    );
    assert_eq!(w.lib.ai_ensure_folder(" / ", &s, t(53)), Ok(None));

    // A private folder of that name stops it, and nothing is made.
    let before = w.lib.folders().count();
    w.lib.sink.clear();
    for (ask, stop) in [
        ("Secret/Notes", "Secret"),
        ("secret/secret inner/x", "secret"),
        ("Projects/SECRET STUFF/x", "Projects/SECRET STUFF"),
    ] {
        let error = w.lib.ai_ensure_folder(ask, &s, t(54)).unwrap_err();
        assert_eq!(error, PathError::PrivateFolder { path: stop.into() });
        assert_eq!(
            error.to_string(),
            format!(
                "You have a private folder named \"{stop}\" here. Ask the user to share it \
                 in Flumen (right-click it, Share with AI), or pick another name."
            )
        );
    }
    assert_eq!(w.lib.folders().count(), before);
    assert!(w.lib.sink.is_empty(), "nothing saved");
    assert!(!w.lib.folder_shared(w.secret) && !w.lib.folder_shared(w.secret_stuff));
    // Diary shows by its tagged note, so an agent may use it, and it stays
    // unshared.
    let inside = w
        .lib
        .ai_ensure_folder("Diary/Agent", &s, t(55))
        .unwrap()
        .unwrap();
    assert!(w.lib.folder(inside).unwrap().shared_with_ai());
    assert!(!w.lib.folder(w.diary).unwrap().shared_with_ai());

    // A path deeper than the cap makes nothing and names no private part.
    let before = w.lib.folders().count();
    let deep = vec!["a"; AI_PATH_DEPTH_MAX + 1].join("/");
    let error = w.lib.ai_ensure_folder(&deep, &s, t(55)).unwrap_err();
    assert!(matches!(error, PathError::TooDeep { .. }));
    let huge = vec!["a"; 50_000].join("/");
    assert!(matches!(
        w.lib.ai_ensure_folder(&huge, &s, t(55)),
        Err(PathError::TooDeep { .. })
    ));
    assert_eq!(w.lib.folders().count(), before);
    let deepest = vec!["b"; AI_PATH_DEPTH_MAX].join("/");
    assert!(
        w.lib
            .ai_ensure_folder(&deepest, &s, t(55))
            .unwrap()
            .is_some()
    );

    // Strict: only inside the project.
    let strict = scope().with_project(Some(w.flumen), true);
    assert!(matches!(
        w.lib.ai_ensure_folder("Topics/Other", &strict, t(56)),
        Err(PathError::OutsideProject { .. })
    ));
    assert!(matches!(
        w.lib.ai_ensure_folder("", &strict, t(56)),
        Err(PathError::OutsideProject { .. })
    ));
    let decisions = w
        .lib
        .ai_ensure_folder("Projects/Flumen/Decisions", &strict, t(57))
        .unwrap()
        .unwrap();
    assert!(w.lib.ai_folder_shows(decisions, &strict));
}

#[test]
fn a_new_or_moved_note_from_an_agent_is_always_tagged() {
    let mut w = world();
    let s = scope();
    let tag = w.lib.ai_tag_id(TAG).unwrap();
    let extra = [TagName::parse("plan").unwrap()];
    let (in_shared, _) = w
        .lib
        .create_ai_page_in(Some("Shared one"), vec![], Some(w.plans), &s, &extra, t(60))
        .unwrap();
    let note = w.lib.space(in_shared).unwrap();
    assert!(
        note.tags().contains(&tag),
        "the tag decides, in a shared folder too"
    );
    assert_eq!(note.tags().len(), 2, "the extra tag is on");
    assert_eq!(w.lib.space_folder(in_shared), Some(w.plans));
    assert!(w.lib.ai_visible(in_shared, &s));

    let (in_projects, _) = w
        .lib
        .create_ai_page_in(Some("Tagged one"), vec![], Some(w.projects), &s, &[], t(61))
        .unwrap();
    assert!(w.lib.space(in_projects).unwrap().tags().contains(&tag));
    assert!(w.lib.ai_visible(in_projects, &s));

    // Not into a private folder, nor the top level under strict.
    assert_eq!(
        w.lib
            .create_ai_page_in(Some("No"), vec![], Some(w.secret), &s, &[], t(62)),
        Err(AiNoteError::NotFound)
    );
    let strict = scope().with_project(Some(w.flumen), true);
    assert_eq!(
        w.lib
            .create_ai_page_in(Some("No"), vec![], None, &strict, &[], t(62)),
        Err(AiNoteError::NotFound)
    );
    let canvas = w
        .lib
        .create_ai_canvas_in(
            Some("Diagram"),
            CanvasSpec::default(),
            Some(w.flumen),
            &strict,
            &[],
            &|_, _| [40., 20.],
            t(63),
        )
        .unwrap();
    assert!(w.lib.ai_visible(canvas.space_id, &strict));

    // An agent's move out of the shared folder keeps the tag, so the note
    // stays visible to it.
    w.lib
        .ai_move_note(in_shared, Some(w.diary), &s, t(64))
        .unwrap();
    assert!(w.lib.space(in_shared).unwrap().tags().contains(&tag));
    assert!(w.lib.ai_visible(in_shared, &s));
    // A note it can't see doesn't move, and none moves into a private folder.
    assert_eq!(
        w.lib.ai_move_note(w.hidden_day, Some(w.flumen), &s, t(65)),
        Err(AiNoteError::NotFound)
    );
    assert_eq!(
        w.lib.ai_move_note(w.roadmap, Some(w.secret), &s, t(65)),
        Err(AiNoteError::NotFound)
    );
    assert_eq!(w.lib.space_folder(w.roadmap), Some(w.flumen));
}

#[test]
fn scoped_edits_reach_shared_notes_and_never_private_ones() {
    let mut w = world();
    let s = scope();
    let block = w.lib.ai_find_block(w.roadmap, &s, "one").unwrap();
    let ops = vec![PageOp::ReplaceText {
        block_id: Some(block),
        find: "one".into(),
        replace: "two".into(),
        all: false,
    }];
    w.lib
        .ai_apply_page_ops(w.roadmap, &s, None, ops, t(70))
        .unwrap();
    let text: Vec<String> = w
        .lib
        .document(w.roadmap)
        .unwrap()
        .iter()
        .map(|(b, _)| b.text().to_string())
        .collect();
    assert_eq!(text, ["two"]);
    assert_eq!(
        w.lib.ai_find_block(w.hidden_day, &s, "x"),
        Err(AiNoteError::NotFound)
    );
    let ops = vec![PageOp::AppendMarkdown {
        markdown: "more".into(),
    }];
    assert_eq!(
        w.lib.ai_apply_page_ops(w.hidden_day, &s, None, ops, t(71)),
        Err(AiNoteError::NotFound)
    );
    let strict = scope().with_project(Some(w.flumen), true);
    assert_eq!(
        w.lib.ai_find_block(w.tagged_day, &strict, "x"),
        Err(AiNoteError::NotFound)
    );
}

#[test]
fn sharing_a_folder_is_saved_and_stopping_hides_its_notes_again() {
    // Sharing tags the notes and unsharing takes the tag off; more cases
    // are in `ai_tagging_tests.rs`.
    let mut w = world();
    let s = scope();
    w.lib.sink.clear();
    w.lib.set_folder_shared(w.secret, true, t(80)).unwrap();
    let saved = w.lib.sink.concat();
    assert!(
        saved
            .iter()
            .any(|c| matches!(c, Change::Folder(f) if f.id() == w.secret && f.shared_with_ai()))
    );
    assert!(w.lib.ai_visible(w.hidden_plan, &s), "shared at any depth");
    w.lib.sink.clear();
    w.lib.set_folder_shared(w.secret, true, t(81)).unwrap();
    assert!(w.lib.sink.is_empty(), "no change, nothing saved");
    w.lib.set_folder_shared(w.secret, false, t(82)).unwrap();
    assert!(!w.lib.ai_visible(w.hidden_plan, &s));
    assert!(
        w.lib
            .set_folder_shared(FolderId::generate(), true, t(83))
            .is_err()
    );
}

#[test]
fn a_long_index_line_ends_at_a_word_with_an_ellipsis() {
    let mut w = world();
    let s = scope();
    let long = concat!(
        "Plans for the Orbit app: offline sync between devices, merge rules, ",
        "conflict resolution strategies, and sharing with other people.",
    );
    assert!(long.chars().count() > INDEX_LINE_MAX);
    let index = page(&mut w.lib, "Index", long, Some(w.flumen), false);
    let line = w.lib.index_line(index, &s).unwrap();
    assert!(line.chars().count() <= INDEX_LINE_MAX, "{line}");
    let kept = line
        .strip_suffix('…')
        .expect("a cut line ends with an ellipsis");
    assert!(long.starts_with(kept), "{line}");
    assert!(
        long[kept.len()..].starts_with(' '),
        "cut at a word boundary, not inside a word: {line}"
    );
    assert!(kept.ends_with("sharing with"), "{line}");

    // A line of exactly the limit stays whole, with no ellipsis.
    let mut w = world();
    let fits = "x ".repeat(58) + "ends";
    assert_eq!(fits.chars().count(), INDEX_LINE_MAX);
    let index = page(&mut w.lib, "Index", &fits, Some(w.flumen), false);
    assert_eq!(w.lib.index_line(index, &s).unwrap(), fits);

    // One word longer than the limit is cut inside it.
    let mut w = world();
    let word = "a".repeat(200);
    let index = page(&mut w.lib, "Index", &word, Some(w.flumen), false);
    let line = w.lib.index_line(index, &s).unwrap();
    assert_eq!(line.chars().count(), INDEX_LINE_MAX);
    assert!(line.ends_with("a…"));
}

#[test]
fn an_index_note_is_found_by_title_and_gives_its_first_line() {
    let mut w = world();
    let s = scope();
    let long = "word ".repeat(40);
    let index = page(
        &mut w.lib,
        "index",
        &format!("# Flumen\n\n\n{long}\n\nSecond line"),
        Some(w.flumen),
        false,
    );
    let _later = page(&mut w.lib, "Index", "Later", Some(w.flumen), false);
    assert_eq!(
        w.lib.folder_index(Some(w.flumen)),
        Some(index),
        "the oldest"
    );
    assert_eq!(w.lib.ai_folder_index(Some(w.flumen), &s), Some(index));
    let line = w.lib.index_line(index, &s).unwrap();
    assert_eq!(line.chars().count(), INDEX_LINE_MAX);
    assert!(line.starts_with("word word"));
    assert!(line.ends_with("word…"), "{line}");
    // A private folder's Index is Flumen's to read, not an agent's.
    let hidden = page(&mut w.lib, "Index", "Hidden rules", Some(w.secret), false);
    assert_eq!(w.lib.folder_index(Some(w.secret)), Some(hidden));
    assert_eq!(w.lib.ai_folder_index(Some(w.secret), &s), None);
    assert_eq!(
        w.lib.index_line(hidden, &s),
        None,
        "its line never comes out"
    );
    // Nor the line of a private Index in a folder that shows only by name.
    let by_name = page(
        &mut w.lib,
        "Index",
        "Hidden salary notes",
        Some(w.projects),
        false,
    );
    assert_eq!(w.lib.ai_folder_index(Some(w.projects), &s), None);
    assert_eq!(w.lib.index_line(by_name, &s), None);
    assert_eq!(w.lib.ai_folder_index(None, &s), None, "no root Index yet");
}

#[test]
fn the_context_gives_ten_always_lines_the_topics_and_the_project_index() {
    let mut w = world();
    let s = scope().with_project(Some(w.flumen), false);
    assert!(!w.lib.ai_context(&s).setup_done);
    let prefs = w
        .lib
        .ai_ensure_folder("Preferences", &s, t(90))
        .unwrap()
        .unwrap();
    let lines: String = (1..=12).map(|n| format!("- Rule {n}\n")).collect();
    let prefs_index = page(
        &mut w.lib,
        "Index",
        &format!("# Always\n\n{lines}"),
        Some(prefs),
        false,
    );
    let rust = page(
        &mut w.lib,
        "Rust",
        "- Use anyhow for errors.\n- No unwrap in library code.",
        Some(prefs),
        false,
    );
    let lines_3d: String = (1..=11).map(|n| format!("- Print {n}\n")).collect();
    let three_d = page(&mut w.lib, "3D", &lines_3d, Some(prefs), false);
    let index = page(
        &mut w.lib,
        "Index",
        "Flumen is a notes app.\n\n- Plans go in Plans/",
        Some(w.flumen),
        false,
    );
    // A private top-level note titled Index is no setup, and never reaches
    // an agent.
    let private_root = page(&mut w.lib, "Index", "My private list", None, false);
    assert!(!w.lib.ai_context(&s).setup_done);
    assert_eq!(w.lib.ai_context(&s).root_index, None);
    assert!(!w.lib.ai_context_notes(&s).contains(&private_root));
    let root = page(
        &mut w.lib,
        "Index",
        "Flumen setup 1, 2026-11-26",
        None,
        true,
    );
    let mut wanted = w.lib.ai_context_notes(&s);
    wanted.sort();
    let mut all = vec![root, prefs_index, rust, three_d, index];
    all.sort();
    assert_eq!(wanted, all);

    let context = w.lib.ai_context(&s);
    assert!(context.setup_done);
    assert_eq!(
        context.root_index.as_deref(),
        Some("Flumen setup 1, 2026-11-26")
    );
    assert_eq!(context.always.len(), ALWAYS_MAX);
    assert_eq!(context.always[0], "Rule 1");
    assert_eq!(context.always[9], "Rule 10");
    assert!(context.always_truncated);
    assert_eq!(context.topics, ["3D", "Rust"]);
    // Each topic's lines come as the Always lines do, in the same order.
    assert_eq!(
        context.topic_lines[1],
        AiTopic {
            title: "Rust".into(),
            lines: vec![
                "Use anyhow for errors.".into(),
                "No unwrap in library code.".into()
            ],
            truncated: false,
        }
    );
    assert_eq!(context.topic_lines[0].lines.len(), ALWAYS_MAX);
    assert!(context.topic_lines[0].truncated);
    assert_eq!(context.project.as_deref(), Some("Projects/Flumen"));
    assert_eq!(
        context.project_index.as_deref(),
        Some("Flumen is a notes app.\n\n- Plans go in Plans/")
    );
    assert!(!context.strict);

    // Strict: the user's instructions still come, the topics don't.
    let strict = scope().with_project(Some(w.flumen), true);
    let context = w.lib.ai_context(&strict);
    assert!(context.strict && context.setup_done);
    assert_eq!(context.root_index, None, "it sits outside the project");
    assert_eq!(context.always.len(), ALWAYS_MAX);
    assert!(context.topics.is_empty() && context.topic_lines.is_empty());
    assert!(context.project_index.is_some());
    let strict_notes = w.lib.ai_context_notes(&strict);
    assert!(!strict_notes.contains(&rust) && !strict_notes.contains(&three_d));

    // A long project Index is cut.
    let mut w = world();
    let s = scope().with_project(Some(w.flumen), false);
    page(
        &mut w.lib,
        "Index",
        &"x".repeat(5_000),
        Some(w.flumen),
        false,
    );
    let context = w.lib.ai_context(&s);
    assert_eq!(
        context.project_index.unwrap().chars().count(),
        PROJECT_INDEX_MAX
    );
    assert!(context.always.is_empty() && !context.always_truncated);
}

#[test]
fn the_project_for_a_repo_is_its_one_visible_folder_inside_a_top_level_one() {
    let mut w = world();
    let s = scope();
    assert_eq!(w.lib.project_for_cwd("flumen", &s), Some(w.flumen));
    assert_eq!(w.lib.project_for_cwd("  FLUMEN ", &s), Some(w.flumen));
    assert_eq!(w.lib.project_for_cwd("Plans", &s), None, "too deep");
    assert_eq!(w.lib.project_for_cwd("Diary", &s), None, "top level");
    assert_eq!(w.lib.project_for_cwd("", &s), None);
    // A second visible one leaves it to Settings.
    let archive = folder(&mut w.lib, "Archive", None, false);
    folder(&mut w.lib, "Flumen", Some(archive), true);
    assert_eq!(w.lib.project_for_cwd("Flumen", &s), None);
    // A private one of the name doesn't count.
    let mut w = world();
    let other = folder(&mut w.lib, "Flumen", Some(w.diary), false);
    assert!(!w.lib.ai_folder_shows(other, &s));
    assert_eq!(w.lib.project_for_cwd("Flumen", &s), Some(w.flumen));
    // Setup that keeps agents' notes under AI/ puts projects in
    // AI/Projects, which counts at any depth.
    let ai = folder(&mut w.lib, "AI", None, true);
    let ai_projects = folder(&mut w.lib, "projects", Some(ai), false);
    let atlas = folder(&mut w.lib, "Atlas", Some(ai_projects), false);
    assert_eq!(w.lib.project_for_cwd("atlas", &s), Some(atlas));
    folder(&mut w.lib, "Flumen", Some(ai_projects), false);
    assert_eq!(w.lib.project_for_cwd("Flumen", &s), None, "two now");
}

#[test]
fn a_path_of_any_length_is_answered_at_once_and_repeated_short() {
    let w = world();
    let s = scope();
    // A million parts used to cost their square in copying, on the UI
    // thread; now a path costs the folders there are.
    let long = "projects/flumen/plans/".to_owned() + &"a/".repeat(1_000_000);
    let started = std::time::Instant::now();
    let error = w.lib.ai_resolve_note(&long, &s).unwrap_err();
    let PathError::NoNote { path, folder } = &error else {
        panic!("{error:?}");
    };
    assert_eq!(path.chars().count(), 200);
    assert_eq!(folder, &Some(("Projects/Flumen/Plans".to_owned(), 1)));
    let error = w.lib.ai_resolve_folder(&long, &s).unwrap_err();
    assert!(matches!(&error, PathError::NoFolder { path, .. } if path.chars().count() == 200));
    assert!(error.to_string().len() < 400);
    assert!(
        started.elapsed() < std::time::Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
    // The deepest folder is still the one whose whole name the path has.
    let error = w.lib.ai_resolve_note("Projects/Flumen/Plansx/Sync", &s);
    assert_eq!(
        error,
        Err(PathError::NoNote {
            path: "Projects/Flumen/Plansx/Sync".into(),
            folder: Some(("Projects/Flumen".to_owned(), 1)),
        })
    );
}

/// The notes each block of `id` links to, in order.
fn links_in(lib: &Lib, id: SpaceId) -> Vec<SpaceId> {
    lib.document(id)
        .unwrap()
        .iter()
        .flat_map(|(block, _)| {
            block
                .marks()
                .links()
                .iter()
                .filter_map(|link| link.target.note())
                .collect::<Vec<_>>()
        })
        .collect()
}

#[test]
fn a_title_link_an_app_writes_names_the_nearest_visible_note() {
    let mut lib = open();
    let projects = folder(&mut lib, "Projects", None, true);
    let flumen = folder(&mut lib, "Flumen", Some(projects), true);
    let orbit = folder(&mut lib, "Orbit", Some(projects), true);
    let plans = folder(&mut lib, "Plans", Some(orbit), true);
    let diary = folder(&mut lib, "Diary", None, false);
    // A page made at `millis`, so which is older is known.
    let made = |lib: &mut Lib, title: &str, folder: Option<FolderId>, millis, tagged: bool| {
        let (id, _) = lib
            .create_ai_page(Some(title), vec![], TAG, &[], t(millis))
            .unwrap();
        if !tagged {
            let tag = lib.ai_tag_id(TAG).unwrap();
            lib.untag_space(id, tag).unwrap();
        }
        // A shared folder tags it.
        lib.set_space_folder(id, folder).unwrap();
        id
    };
    // Flumen's Roadmap is the oldest, as setup makes the first project.
    let flumen_map = made(&mut lib, "Roadmap", Some(flumen), 10, false);
    let orbit_map = made(&mut lib, "Roadmap", Some(orbit), 20, false);
    let top_overview = made(&mut lib, "Overview", None, 30, true);
    let projects_overview = made(&mut lib, "Overview", Some(projects), 40, false);
    made(&mut lib, "Diary entry", Some(diary), 41, true);
    made(&mut lib, "Plan B hidden", Some(diary), 42, false);
    let s = scope();
    let write = |lib: &mut Lib, folder: Option<FolderId>, markdown: &str, millis| {
        lib.create_ai_page_in(
            Some("Log"),
            parse_markdown(markdown),
            folder,
            &s,
            &[],
            t(millis),
        )
        .unwrap()
        .0
    };

    // The same folder first, not the oldest note with that title.
    let log = write(&mut lib, Some(orbit), "- Updated [[Roadmap]].", 50);
    assert_eq!(links_in(&lib, log), vec![orbit_map]);
    // Then the closest folder above.
    let plan = write(
        &mut lib,
        Some(plans),
        "See [[Roadmap]] and [[Overview]].",
        51,
    );
    assert_eq!(links_in(&lib, plan), vec![orbit_map, projects_overview]);
    let top = write(&mut lib, None, "[[Overview]] and [[Roadmap]]", 52);
    // At the top level its own; of two elsewhere, as near, the older.
    assert_eq!(links_in(&lib, top), vec![top_overview, flumen_map]);

    // A path names its note: from the note's folder, from the top, or the
    // nearest that ends with it.
    let paths = write(
        &mut lib,
        Some(orbit),
        "[[Projects/Flumen/Roadmap]], [[Flumen/Roadmap]], [[Plans/Log]], [[projects/orbit/roadmap]]",
        53,
    );
    assert_eq!(
        links_in(&lib, paths),
        vec![flumen_map, flumen_map, plan, orbit_map]
    );

    // An edit through the scope follows the same rule.
    lib.ai_apply_page_ops(
        log,
        &s,
        None,
        vec![PageOp::InsertBlocks {
            at: InsertAt::End,
            blocks: parse_markdown("- And [[Roadmap]] again"),
        }],
        t(60),
    )
    .unwrap();
    assert_eq!(links_in(&lib, log), vec![orbit_map, orbit_map]);

    // A note the app can't see is never linked, even in the same folder.
    let diary_log = write(
        &mut lib,
        Some(diary),
        "[[Plan B hidden]] and [[Diary entry]]",
        61,
    );
    assert_eq!(links_in(&lib, diary_log).len(), 1);
    assert_ne!(
        lib.space(links_in(&lib, diary_log)[0])
            .map(link_title)
            .as_deref(),
        Some("Plan B hidden")
    );
}
