//! The home folder AI apps keep what they make in, the paths that find
//! their way into it, and the one-time move of the older top-level layout.

use super::*;
use crate::markdown_import::parse_markdown;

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

fn page(lib: &mut Lib, title: &str, markdown: &str, folder: Option<FolderId>) -> SpaceId {
    let (id, _) = lib
        .create_ai_page(Some(title), parse_markdown(markdown), TAG, &[], t(10))
        .unwrap();
    lib.set_space_folder(id, folder).unwrap();
    id
}

fn shared(lib: &mut Lib, name: &str, parent: Option<FolderId>) -> FolderId {
    let id = lib.create_folder(name, parent, t(2)).unwrap();
    lib.set_folder_shared(id, true, t(3)).unwrap();
    id
}

const OLD_INDEX: &str = "How my notes are laid out for AI apps.\n\n## Where notes go\n- Put your notes beside mine, in the folders below.\n\n## Places\n- Projects: Projects\n- Topics: Topics\n\nFlumen setup 1, 2026-11-26.";

/// The layout setup made before the home folder: a top-level `Index`,
/// `Preferences`, `Skills`, `Projects/Flumen`, `Topics/Rust`, a quick note
/// at the top level, and the user's own shared folder `Recipes`.
fn old_layout(lib: &mut Lib) -> (SpaceId, FolderId, FolderId) {
    let index = page(lib, "Index", OLD_INDEX, None);
    let prefs = shared(lib, "Preferences", None);
    page(lib, "Index", "- Write dates like 2026-11-26.", Some(prefs));
    page(lib, "Git", "- Commit messages say why.", Some(prefs));
    let skills = shared(lib, "Skills", None);
    let release = shared(lib, "Release", Some(skills));
    page(lib, "Index", "Use when releasing.", Some(release));
    let projects = shared(lib, "Projects", None);
    let flumen = shared(lib, "Flumen", Some(projects));
    page(lib, "Log", "- 2026-11-26: Started.", Some(flumen));
    let topics = shared(lib, "Topics", None);
    let rust = shared(lib, "Rust", Some(topics));
    page(lib, "Errors", "Use thiserror.", Some(rust));
    page(lib, "Quick thought", "Buy milk.", None);
    let recipes = shared(lib, "Recipes", None);
    page(lib, "Soup", "Leeks.", Some(recipes));
    (index, prefs, projects)
}

fn names() -> Vec<String> {
    ["Preferences", "Skills", "Projects", "Topics"]
        .map(str::to_owned)
        .to_vec()
}

fn paths(lib: &Lib) -> Vec<String> {
    let mut out: Vec<String> = lib
        .ai_visible_notes(&scope())
        .iter()
        .map(|note| lib.ai_note_path(note.id(), &scope()).unwrap())
        .collect();
    out.sort();
    out
}

#[test]
fn the_home_is_ai_unless_setup_laid_notes_out_at_the_top_level() {
    let mut lib = open();
    assert_eq!(lib.ai_home(&scope()), AiHome::Folder(None));
    assert_eq!(lib.ai_context(&scope()).home, "AI");
    // A top-level Index setup didn't write leaves the home in AI.
    page(&mut lib, "Index", "My own index of things.", None);
    assert_eq!(lib.ai_home(&scope()), AiHome::Folder(None));
    assert!(!lib.ai_context(&scope()).setup_done);

    let mut old = open();
    old_layout(&mut old);
    assert_eq!(old.ai_home(&scope()), AiHome::Top);
    let context = old.ai_context(&scope());
    assert!(context.setup_done);
    assert_eq!(context.home, "");
    assert_eq!(context.always, ["Write dates like 2026-11-26."]);
    assert_eq!(context.topics, ["Git"]);

    // AI with its own Index wins over the older layout.
    let ai = shared(&mut old, "ai", None);
    assert_eq!(old.ai_home(&scope()), AiHome::Top);
    page(&mut old, "Index", "Flumen setup 2, 2026-12-18.", Some(ai));
    assert_eq!(old.ai_home(&scope()), AiHome::Folder(Some(ai)));
    assert!(old.ai_context(&scope()).always.is_empty());

    assert!(is_setup_line("Flumen setup 1, 2026-11-26."));
    assert!(is_setup_line("flumen setup 12, 27.11.2026"));
    // The line setup wrote under the app's earlier name.
    assert!(is_setup_line("Focus setup 1, 2026-11-27."));
    for line in ["Flumen setup, 2026", "Flumen setup x, 1", "Flumen setup 1"] {
        assert!(!is_setup_line(line), "{line}");
    }
}

#[test]
fn sharing_your_own_ai_folder_keeps_a_layout_setup_made_under_the_earlier_name() {
    let mut lib = open();
    let layout = OLD_INDEX.replace("Flumen setup 1", "Focus setup 1");
    let index = page(&mut lib, "Index", &layout, None);
    let prefs = shared(&mut lib, "Preferences", None);
    page(
        &mut lib,
        "Index",
        "- Write dates like 2026-11-26.",
        Some(prefs),
    );
    // The person's own folder, private: the name is taken.
    let mine = lib.create_folder("ai", None, t(2)).unwrap();
    page(&mut lib, "My thoughts", "Mine.", Some(mine));
    assert_eq!(lib.ai_home(&scope()), AiHome::Taken);
    // Shared, it is still not AI apps' home: their layout is at the top
    // level, set up and with its preferences, and Move is on offer.
    lib.set_folder_shared(mine, true, t(3)).unwrap();
    let home = lib.ai_home(&scope());
    assert_eq!(home, AiHome::Top);
    assert_eq!(lib.ai_home_index(home, &scope()), Some(index));
    assert_eq!(lib.ai_home_move_index(TAG), Some(index));
    let context = lib.ai_context(&scope());
    assert!(context.setup_done);
    assert_eq!(context.home, "");
    assert_eq!(context.always, ["Write dates like 2026-11-26."]);
}

#[test]
fn a_shared_ai_folder_holds_no_index_until_setup_or_move_puts_one_there() {
    // The notes bar keeps the folder in the main tree until then.
    let mut lib = open();
    let mine = shared(&mut lib, "ai", None);
    page(&mut lib, "My thoughts", "Mine.", Some(mine));
    let home = lib.ai_home(&scope());
    assert_eq!(home, AiHome::Folder(Some(mine)));
    assert_eq!(lib.ai_home_index(home, &scope()), None);
    let index = page(&mut lib, "Index", "Flumen setup 2, 2026-12-18.", Some(mine));
    assert_eq!(
        lib.ai_home_index(lib.ai_home(&scope()), &scope()),
        Some(index)
    );
}

#[test]
fn places_values_join_the_home_and_a_slash_starts_at_the_top() {
    let ai = AiHome::Folder(None);
    assert_eq!(ai.join("Projects"), "AI/Projects");
    assert_eq!(ai.join("/Projects"), "Projects");
    assert_eq!(ai.join("Topics/Rust/"), "AI/Topics/Rust");
    assert_eq!(ai.join("AI/Projects"), "AI/Projects");
    assert_eq!(ai.join(""), "AI");
    assert_eq!(AiHome::Top.join("Projects"), "Projects");
    assert_eq!(AiHome::Top.join("/Projects"), "Projects");
}

#[test]
fn a_path_without_its_home_finds_the_note_in_ai_and_a_top_level_folder_wins() {
    let mut lib = open();
    let ai = shared(&mut lib, "AI", None);
    page(&mut lib, "Index", "Flumen setup 2, 2026-12-18.", Some(ai));
    let projects = shared(&mut lib, "Projects", Some(ai));
    let flumen = shared(&mut lib, "Flumen", Some(projects));
    let log = page(&mut lib, "Log", "- Started.", Some(flumen));
    let s = scope();
    assert_eq!(lib.ai_resolve_note("Projects/Flumen/Log", &s), Ok(log));
    assert_eq!(lib.ai_resolve_note("AI/Projects/Flumen/Log", &s), Ok(log));
    assert_eq!(
        lib.ai_resolve_folder("Projects/Flumen", &s),
        Ok(Some(flumen))
    );
    let index = lib.ai_folder_index(Some(ai), &s).unwrap();
    assert_eq!(lib.ai_resolve_note("Index", &s), Ok(index));
    // A folder an agent names lands in the home's when only that one has
    // the name, and at the top level when none does.
    let plans = lib
        .ai_ensure_folder("Projects/Flumen/Plans", &s, t(20))
        .unwrap()
        .unwrap();
    assert_eq!(lib.folder_path(plans), "AI/Projects/Flumen/Plans");
    let elsewhere = lib.ai_ensure_folder("Work/Notes", &s, t(20)).unwrap();
    assert_eq!(lib.folder_path(elsewhere.unwrap()), "Work/Notes");
    // A top-level folder of that name wins.
    let top = shared(&mut lib, "Projects", None);
    let mine = lib
        .ai_ensure_folder("Projects/Mine", &s, t(20))
        .unwrap()
        .unwrap();
    assert_eq!(lib.folder(mine).unwrap().parent(), Some(top));
    assert!(lib.ai_resolve_note("Projects/Flumen/Log", &s).is_err());
    // A private top-level folder of that name hides nothing in the home
    // and is never named.
    let mut private = open();
    let ai = shared(&mut private, "AI", None);
    let topics = shared(&mut private, "Topics", Some(ai));
    let note = page(&mut private, "Errors", "x", Some(topics));
    private.create_folder("Topics", None, t(2)).unwrap();
    assert_eq!(private.ai_resolve_note("Topics/Errors", &s), Ok(note));
}

#[test]
fn the_move_takes_the_old_layout_into_ai_merges_and_undoes() {
    let mut lib = open();
    let (index, prefs, projects) = old_layout(&mut lib);
    // An AI folder already holds a Preferences note of the same title and
    // a Projects folder with another project.
    let ai = shared(&mut lib, "AI", None);
    let ai_prefs = shared(&mut lib, "Preferences", Some(ai));
    page(&mut lib, "Git", "- Rebase, never merge.", Some(ai_prefs));
    let ai_projects = shared(&mut lib, "Projects", Some(ai));
    let orbit = shared(&mut lib, "Orbit", Some(ai_projects));
    let before = paths(&lib);

    let record = lib.move_ai_home(TAG, &names(), t(50)).unwrap();
    assert_eq!(lib.ai_home(&scope()), AiHome::Folder(Some(ai)));
    let after = paths(&lib);
    assert_eq!(
        after,
        [
            "AI/Index",
            "AI/Preferences/Git",
            "AI/Preferences/Git",
            "AI/Preferences/Index",
            "AI/Projects/Flumen/Log",
            "AI/Skills/Release/Index",
            "AI/Topics/Rust/Errors",
            "Quick thought",
            "Recipes/Soup",
        ]
    );
    assert!(lib.folder(prefs).is_none(), "the merged folder is gone");
    assert!(lib.folder(projects).is_none());
    assert_eq!(lib.folder(orbit).unwrap().parent(), Some(ai_projects));
    let text: Vec<String> = lib
        .document(index)
        .unwrap()
        .iter()
        .map(|(block, _)| block.text().to_owned())
        .collect();
    assert!(
        text.contains(&"Put your notes in the AI folder, in the folders below.".to_owned()),
        "{text:?}"
    );
    let context = lib.ai_context(&scope());
    assert_eq!(context.home, "AI");
    assert!(context.setup_done);
    assert_eq!(context.always, ["Write dates like 2026-11-26."]);
    // The move runs once.
    assert_eq!(lib.move_ai_home(TAG, &names(), t(60)), Err(Refused));

    lib.undo_ai_home_move(&record, TAG, t(70));
    assert_eq!(paths(&lib), before);
    assert_eq!(lib.ai_home(&scope()), AiHome::Top);
    assert!(lib.folder(prefs).is_some());
    let text: Vec<String> = lib
        .document(index)
        .unwrap()
        .iter()
        .map(|(block, _)| block.text().to_owned())
        .collect();
    assert!(text.contains(&"Put your notes beside mine, in the folders below.".to_owned()));
}

#[test]
fn the_move_makes_ai_and_leaves_private_and_own_folders() {
    let mut lib = open();
    old_layout(&mut lib);
    let diary = lib.create_folder("Topics 2", None, t(2)).unwrap();
    let topics = lib.child_folders(None);
    assert!(topics.iter().all(|f| !f.name().eq_ignore_ascii_case("AI")));
    // Topics is private here: it stays.
    let topics = lib
        .child_folders(None)
        .iter()
        .find(|f| f.name() == "Topics")
        .map(|f| f.id())
        .unwrap();
    lib.set_folder_shared(topics, false, t(4)).unwrap();
    let record = lib.move_ai_home(TAG, &names(), t(50)).unwrap();
    let ai = match lib.ai_home(&scope()) {
        AiHome::Folder(Some(ai)) => ai,
        other => panic!("{other:?}"),
    };
    assert!(lib.folder(ai).unwrap().shared_with_ai());
    assert_eq!(lib.folder(topics).unwrap().parent(), None);
    assert_eq!(lib.folder(diary).unwrap().parent(), None);
    lib.undo_ai_home_move(&record, TAG, t(60));
    assert!(lib.folder(ai).is_none(), "the AI folder the move made goes");
    assert_eq!(lib.ai_home(&scope()), AiHome::Top);
}

#[test]
fn in_the_old_layout_a_path_in_ai_is_the_same_path_at_the_top_level() {
    let mut lib = open();
    let (_, prefs, _) = old_layout(&mut lib);
    let git = lib.ai_resolve_note("AI/Preferences/Git", &scope()).unwrap();
    assert_eq!(lib.space_folder(git), Some(prefs));
    assert_eq!(
        lib.ai_ensure_folder("AI/Preferences", &scope(), t(20)),
        Ok(Some(prefs))
    );
    let deploy = lib
        .ai_ensure_folder("AI/Skills/Deploy", &scope(), t(20))
        .unwrap()
        .unwrap();
    assert_eq!(lib.folder_path(deploy), "Skills/Deploy");
    // Beside a top-level AI folder that shows, a path whose next part is
    // the layout's, and not in that folder, is still the top level's; any
    // other is used as named.
    let ai = shared(&mut lib, "AI", None);
    let skills = lib
        .ai_ensure_folder("AI/Skills", &scope(), t(30))
        .unwrap()
        .unwrap();
    assert_eq!(lib.folder_path(skills), "Skills");
    let made = lib
        .ai_ensure_folder("AI/Drafts", &scope(), t(30))
        .unwrap()
        .unwrap();
    assert_eq!(lib.folder(made).unwrap().parent(), Some(ai));
    // Once the folder holds one of that name, it is used as named.
    let own = lib.create_folder("Skills", Some(ai), t(31)).unwrap();
    assert_eq!(
        lib.ai_ensure_folder("AI/Skills", &scope(), t(32)),
        Ok(Some(own))
    );
}

fn private_page(lib: &mut Lib, title: &str, folder: Option<FolderId>) -> SpaceId {
    let id = page(lib, title, "Mine.", None);
    let tag = lib.ai_tag_id(TAG).unwrap();
    lib.untag_space(id, tag).unwrap();
    lib.set_space_folder(id, folder).unwrap();
    id
}

#[test]
fn a_private_folder_named_ai_is_the_persons_own_and_the_home_is_the_top_level() {
    let mut lib = open();
    let mine = lib.create_folder("ai", None, t(2)).unwrap();
    private_page(&mut lib, "Diary", Some(mine));
    let s = scope();
    assert_eq!(lib.ai_home(&s), AiHome::Taken);
    assert!(lib.ai_home(&s).at_top() && !lib.ai_home(&s).is_top());
    assert_eq!(lib.ai_context(&s).home, "");
    // What an app writes into `AI/...` lands at the top level, and the
    // person's folder takes in nothing.
    let made = lib
        .ai_ensure_folder("AI/Projects/Orbit", &s, t(20))
        .unwrap()
        .unwrap();
    assert_eq!(lib.folder_path(made), "Projects/Orbit");
    assert!(!lib.folder_within(made, mine));
    assert_eq!(lib.ai_home_move_index(TAG), None);
    // Move is refused and changes nothing, in the older layout too.
    let mut old = open();
    old_layout(&mut old);
    let mine = old.create_folder("AI", None, t(2)).unwrap();
    let diary = private_page(&mut old, "Diary", Some(mine));
    assert_eq!(old.ai_home(&s), AiHome::Taken);
    let before = paths(&old);
    assert_eq!(old.move_ai_home(TAG, &names(), t(50)), Err(Refused));
    assert_eq!(paths(&old), before);
    assert_eq!(old.space_folder(diary), Some(mine));
    // Sharing it makes it the home: the older layout, then Move into it.
    old.set_folder_shared(mine, true, t(60)).unwrap();
    assert_eq!(old.ai_home(&s), AiHome::Top);
    assert!(old.move_ai_home(TAG, &names(), t(70)).is_ok());
    assert_eq!(old.ai_home(&s), AiHome::Folder(Some(mine)));
    // Renaming it gives the plain new layout.
    let mut renamed = open();
    let mine = renamed.create_folder("AI", None, t(2)).unwrap();
    renamed.rename_folder(mine, "Research", t(3)).unwrap();
    assert_eq!(renamed.ai_home(&s), AiHome::Folder(None));
}

#[test]
fn after_a_move_no_private_folder_shows_and_no_shared_one_loses_its_sharing() {
    let mut lib = open();
    old_layout(&mut lib);
    let ai = shared(&mut lib, "AI", None);
    // Inside a shared folder every folder is shared, so a merge target is
    // never private.
    let inner = lib.create_folder("Preferences", Some(ai), t(4)).unwrap();
    assert!(lib.folder_shared(inner));
    let private = lib.create_folder("Diary", None, t(4)).unwrap();
    let shared_before: Vec<FolderId> = lib
        .folders()
        .map(Folder::id)
        .filter(|id| lib.folder_shared(*id))
        .collect();
    let record = lib.move_ai_home(TAG, &names(), t(50)).unwrap();
    for id in shared_before {
        if lib.folder(id).is_some() {
            assert!(lib.folder_shared(id), "{}", lib.folder_path(id));
        }
    }
    assert!(!lib.ai_folder_shows(private, &scope()));
    assert_eq!(lib.folder(private).unwrap().parent(), None);
    lib.undo_ai_home_move(&record, TAG, t(60));
    assert_eq!(lib.ai_home(&scope()), AiHome::Top);
}
