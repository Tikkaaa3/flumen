use std::time::{Duration, Instant};

use focus_model::{Layout, Library, Lifecycle, Page, Space, Timestamp, UiState};
use focus_store::{OpenError, start};
use rusqlite::Connection;

fn summary(spaces: &[Space]) -> Vec<(Layout, Option<String>, bool)> {
    spaces
        .iter()
        .map(|s| {
            let title = s.title().map(|t| t.as_str().to_owned());
            (s.layout(), title, s.is_active())
        })
        .collect()
}

#[test]
fn spaces_and_session_survive_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Focus").join("focus.db");
    let (writer, snapshot) = start(path.clone()).wait().unwrap();
    let mut library = Library::open(snapshot, writer.clone());

    let t = Timestamp::from_millis;
    let notes = library.create_space(Layout::Pages, t(1_000));
    let board = library.create_space(Layout::Canvas, t(2_000));
    let draft = library.create_space(Layout::Pages, t(3_000));
    library.rename_space(notes, "Notes", t(4_000));
    library.trash_space(board, t(5_000));
    library.restore_space(board, t(6_000));
    library.trash_space(draft, t(7_000));
    library.open_space(notes);
    library.navigate(Page::Focus);
    writer.flush(Duration::from_secs(2)).unwrap();
    let mut before: Vec<Space> = library.active().chain(library.trashed()).cloned().collect();
    drop((library, writer));

    let (_, reopened) = start(path).wait().unwrap();

    let mut after = reopened.spaces.clone();
    before.sort_by_key(Space::id);
    after.sort_by_key(Space::id);
    assert_eq!(after, before, "every Space comes back field by field");
    assert_eq!(
        summary(&after),
        vec![
            (Layout::Pages, Some("Notes".to_owned()), true),
            (Layout::Canvas, None, true),
            (Layout::Pages, None, false),
        ],
        "layouts, titles, and Trash state are the ones written"
    );
    let draft_space = after.iter().find(|s| s.id() == draft).unwrap();
    assert_eq!(
        draft_space.lifecycle(),
        Lifecycle::Trashed { at: t(7_000) },
        "the trash time is kept"
    );
    assert_eq!(
        reopened.ui,
        UiState::new(Page::Focus, Some(notes)),
        "the page and open Space are restored"
    );
}

#[test]
fn a_second_instance_is_refused_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("focus.db");
    let (first, _) = start(path.clone()).wait().unwrap();

    let began = Instant::now();
    let second = start(path.clone()).wait().map(|_| ());
    let waited = began.elapsed();

    assert_eq!(second, Err(OpenError::InUse), "the second open is refused");
    assert!(
        waited < Duration::from_secs(1),
        "the refusal doesn't wait on a busy timeout, took {waited:?}"
    );
    drop(first);
    assert!(
        start(path).wait().is_ok(),
        "the file opens again once the first instance is gone"
    );
}

#[test]
fn the_database_refuses_a_layout_change() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("focus.db");
    let (writer, snapshot) = start(path.clone()).wait().unwrap();
    let mut library = Library::open(snapshot, writer.clone());
    library.create_space(Layout::Pages, Timestamp::now());
    writer.flush(Duration::from_secs(2)).unwrap();
    drop((library, writer));

    let conn = Connection::open(&path).unwrap();
    let error = conn
        .execute("UPDATE space SET layout = 'canvas'", [])
        .unwrap_err();

    assert_eq!(
        error.to_string(),
        "space.layout is fixed at creation",
        "the trigger aborts the update"
    );
    let layout: String = conn
        .query_row("SELECT layout FROM space", [], |row| row.get(0))
        .unwrap();
    assert_eq!(layout, "pages", "the stored layout is unchanged");
}
