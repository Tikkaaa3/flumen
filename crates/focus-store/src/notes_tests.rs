use std::path::Path;

use focus_model::{Layout, Library, Snapshot, TagColor, TagName, Timestamp};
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
    let path = dir.path().join("focus.db");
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
