use std::path::Path;

use flumen_model::{Layout, Library, Snapshot, TagColor, TagName, Timestamp};
use rusqlite::Connection;

use crate::Writer;

fn t(millis: i64) -> Timestamp {
    Timestamp::from_millis(millis)
}

fn open(path: &Path) -> (Writer, Snapshot) {
    crate::start(path.to_owned()).wait().unwrap()
}

fn count(path: &Path, sql: &str) -> i64 {
    Connection::open(path)
        .unwrap()
        .query_row(sql, [], |row| row.get(0))
        .unwrap()
}

#[test]
fn tag_colours_names_and_removed_scratch_notes_come_back_the_same_after_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let (writer, snapshot) = open(&path);
    let mut library = Library::open(snapshot, writer.clone(), t(1000));

    let named = library.create_space(Layout::Pages, t(1000));
    library.rename_space(named, "Plan", t(1001));
    let picked = library
        .tag_space(named, &TagName::parse("Work").unwrap(), t(1002))
        .unwrap();
    library.set_tag_color(picked, Some(TagColor::Teal)).unwrap();
    let auto = library
        .tag_space(named, &TagName::parse("Home").unwrap(), t(1003))
        .unwrap();
    let saved = library.save_scratch("call Ann\nback", t(1004)).unwrap();
    let empty = library.create_scratch(t(1005));
    assert!(library.discard_empty_scratch(empty));
    drop((library, writer));

    let (writer, snapshot) = open(&path);
    let library = Library::open(snapshot, writer, t(2000));
    assert_eq!(
        library.tag(picked).unwrap().picked_color(),
        Some(TagColor::Teal)
    );
    assert_eq!(library.tag(auto).unwrap().picked_color(), None);
    let fixed = library.space(named).unwrap();
    assert!(!fixed.auto_title());
    assert_eq!(fixed.title().unwrap().as_str(), "Plan");
    let scratch = library.space(saved).unwrap();
    assert!(
        scratch.auto_title(),
        "a saved scratch note still follows its line"
    );
    assert_eq!(scratch.title().unwrap().as_str(), "call Ann");
    assert!(library.is_scratch(saved));
    assert!(
        library.space(empty).is_none(),
        "the removed note stays removed"
    );
    drop(library);
    assert_eq!(
        count(
            &path,
            "SELECT count(*) FROM space WHERE id <> X'494e424f580070008000000000000001'"
        ),
        2
    );
    assert_eq!(
        count(&path, "SELECT count(*) FROM block"),
        2,
        "the scratch note's two lines"
    );
}

#[test]
fn a_card_note_from_before_a_restart_loads_within_the_wait_and_takes_cards_after_its_own() {
    use flumen_model::{Quick, QuickTo};
    use std::time::Duration;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let note = {
        let (writer, snapshot) = open(&path);
        let mut library = Library::open(snapshot, writer.clone(), t(1000));
        let note = library
            .save_quick(&Quick::Note("Anatomy".into()), QuickTo::NewNote, t(1001))
            .unwrap()
            .unwrap();
        library
            .save_quick(
                &Quick::Cards(vec![("first".into(), "one".into())]),
                QuickTo::End(note),
                t(1002),
            )
            .unwrap();
        writer.flush(Duration::from_secs(5)).unwrap();
        note
    };
    let (writer, snapshot) = open(&path);
    let mut library = Library::open(snapshot, writer.clone(), t(2000));
    let card = Quick::Cards(vec![("second".into(), "two".into())]);
    assert_eq!(
        library.save_quick(&card, QuickTo::End(note), t(2001)),
        Err(flumen_model::QuickRefused::NeedsDocument(note)),
        "after a restart the note is not in memory"
    );
    let loaded = writer
        .load_document_within(note, Layout::Pages, Duration::from_secs(5))
        .expect("it loads within the wait")
        .unwrap();
    library.attach_document(loaded, t(2002));
    assert_eq!(
        library.save_quick(&card, QuickTo::End(note), t(2003)),
        Ok(Some(note))
    );
    assert_eq!(
        library.card_count(note),
        Some(2),
        "the old card and the new one"
    );
}

#[test]
fn purging_trashed_notes_with_tasks_links_and_blocks_commits_cleanly_in_sqlite() {
    use std::collections::BTreeSet;
    use std::time::Duration;

    use flumen_model::{BlockKind, Edit, Point, Selected, Selection, TRASH_RETENTION_MS};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let (writer, snapshot) = open(&path);
    let mut library = Library::open(snapshot, writer.clone(), t(1000));

    let doomed = library
        .save_scratch("Old checklist item\nSecond item", t(1000))
        .unwrap();
    library.rename_space(doomed, "Old checklist", t(1001));
    library
        .tag_space(doomed, &TagName::parse("TempTag").unwrap(), t(1002))
        .unwrap();
    // Convert both lines to checklists and promote both to tracked tasks,
    // deleting the second task so both live and deleted `task.line_space`
    // foreign-key rows exist before permanent deletion.
    let first_block = library.document(doomed).unwrap().get(0).unwrap().id();
    let second_block = library.document(doomed).unwrap().get(1).unwrap().id();
    for (block, at) in [(first_block, 1003), (second_block, 1004)] {
        let pt = Point { block, offset: 0 };
        let range = library.document(doomed).unwrap().range(pt, pt).unwrap();
        let _ = library.edit(
            doomed,
            Selected::Text(Selection::caret(pt)),
            Edit::SetKind {
                range,
                kind: BlockKind::Check { done: false },
            },
            t(at),
        );
    }
    let tracked = library.promote_line(doomed, first_block, t(1005)).unwrap();
    let deleted_task = library.promote_line(doomed, second_block, t(1006)).unwrap();
    library.delete_task(deleted_task, t(1007));
    let _ = library.set_picks(BTreeSet::from([tracked]), BTreeSet::from([doomed]), t(1008));
    library.trash_space(doomed, t(2000));
    writer.flush(Duration::from_secs(5)).unwrap();

    // Purge via expiry and flush to SQLite: every FK must stay satisfied.
    let purged = library.purge_expired_trash(t(2000 + TRASH_RETENTION_MS));
    assert_eq!(purged.spaces, 1);
    writer.flush(Duration::from_secs(5)).unwrap();
    drop((library, writer));

    let (writer, snapshot) = open(&path);
    let library = Library::open(snapshot, writer, t(3000 + TRASH_RETENTION_MS));
    assert!(library.space(doomed).is_none());
    assert!(library.task(tracked).unwrap().line().is_none());
    assert!(library.task(deleted_task).unwrap().line().is_none());
    assert!(library.timer().picks().spaces().is_empty());
    assert!(library.tags().next().is_none());
}

#[test]
fn orbit_update_preserves_previous_database_in_a_single_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let mut connection = Connection::open(&path).unwrap();
    connection
        .pragma_update(None, "journal_mode", "WAL")
        .unwrap();
    crate::migrate::migrate(&mut connection, &crate::migrate::MIGRATIONS[..42]).unwrap();
    connection
        .execute_batch("CREATE TABLE sample (n INTEGER); INSERT INTO sample VALUES (42);")
        .unwrap();
    drop(connection);
    let (conn, _) = crate::open::open_and_load(&path).unwrap();
    drop(conn);
    let snapshots = || {
        std::fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|s| s == "sqlite3"))
            .collect::<Vec<_>>()
    };
    let files = snapshots();
    assert_eq!(files.len(), 1);
    assert_eq!(count(&files[0], "PRAGMA user_version"), 42);
    assert_eq!(count(&files[0], "SELECT n FROM sample"), 42);
    assert_eq!(count(&path, "SELECT n FROM sample"), 42);
    assert_eq!(
        count(
            &path,
            "SELECT count(*) FROM pragma_table_info('textbox') WHERE name='fixed_width'"
        ),
        1
    );
    drop(crate::open::open_and_load(&path).unwrap());
    assert_eq!(snapshots(), files);
}

#[test]
fn deleting_a_folder_trashes_every_note_and_folder_in_it_and_nothing_else_across_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let (writer, snapshot) = open(&path);
    let mut library = Library::open(snapshot, writer.clone(), t(1000));

    // Work/Plans/Old, each with a note, beside Home with one, and a note
    // at the top level.
    let work = library.create_folder("Work", None, t(1001)).unwrap();
    let plans = library.create_folder("Plans", Some(work), t(1002)).unwrap();
    let old = library.create_folder("Old", Some(plans), t(1003)).unwrap();
    let home = library.create_folder("Home", None, t(1004)).unwrap();
    let note = |library: &mut Library<Writer>, folder| {
        let id = library.new_note(Layout::Pages, t(1005)).unwrap();
        library.set_space_folder(id, folder).unwrap();
        id
    };
    let in_work = note(&mut library, Some(work));
    let in_plans = note(&mut library, Some(plans));
    let in_old = note(&mut library, Some(old));
    let in_home = note(&mut library, Some(home));
    let loose = note(&mut library, None);

    let trashed = library.trash_folder_tree(work, t(2000)).unwrap();
    assert_eq!(trashed.folders, vec![work, plans, old]);
    let mut went = trashed.notes.clone();
    went.sort();
    let mut want = vec![in_work, in_plans, in_old];
    want.sort();
    assert_eq!(went, want);
    drop((library, writer));

    let (writer, snapshot) = open(&path);
    let mut library = Library::open(snapshot, writer.clone(), t(3000));
    for gone in [work, plans, old] {
        assert!(library.folder(gone).is_none(), "the folder is deleted");
    }
    for id in [in_work, in_plans, in_old] {
        let space = library.space(id).expect("a trashed note is kept");
        assert!(!space.is_active(), "a note in the folder is in the Trash");
    }
    assert!(library.folder(home).is_some(), "a folder beside it stays");
    for id in [in_home, loose] {
        assert!(
            library.space(id).unwrap().is_active(),
            "a note outside stays"
        );
    }
    assert_eq!(library.space_folder(in_home), Some(home));
    assert_eq!(library.trash_folder_of(in_old), Some(work));

    // Undo brings it all back where it was, and that is kept too.
    library.restore_folder_tree(&trashed, t(3001));
    drop((library, writer));
    let (writer, snapshot) = open(&path);
    let library = Library::open(snapshot, writer, t(4000));
    for id in [in_work, in_plans, in_old, in_home, loose] {
        assert!(library.space(id).unwrap().is_active());
    }
    assert_eq!(library.space_folder(in_old), Some(old));
    assert_eq!(library.folder(old).and_then(|f| f.parent()), Some(plans));
    assert_eq!(library.folder(plans).and_then(|f| f.parent()), Some(work));
}

#[test]
fn a_bad_row_in_the_note_left_open_does_not_stop_the_launch() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let (writer, snapshot) = open(&path);
    let mut library = Library::open(snapshot, writer.clone(), t(1000));
    let note = library.save_scratch("first line\nsecond", t(1001)).unwrap();
    library.open_space(note, t(1002));
    drop((library, writer));

    let conn = Connection::open(&path).unwrap();
    conn.pragma_update(None, "ignore_check_constraints", true)
        .unwrap();
    conn.execute(
        "UPDATE block SET kind = 'no-such-kind' WHERE space = ?1",
        [note.to_bytes().to_vec()],
    )
    .unwrap();
    drop(conn);

    // The app starts with the note's document not loaded; loading it later
    // fails with the reason, which its page shows.
    let (writer, snapshot) = open(&path);
    assert_eq!(snapshot.ui.open_space(), Some(note));
    assert!(snapshot.open_document.is_none());
    drop(writer);
    let conn = Connection::open(&path).unwrap();
    assert!(crate::rows::load_document(&conn, note, Layout::Pages).is_err());
}
