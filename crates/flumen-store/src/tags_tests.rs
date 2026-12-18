use std::path::Path;

use flumen_model::{
    Cover, Layout, Library, Renamed, Snapshot, Space, SpaceFilter, SpaceId, SpacesView, Tag,
    TagName, Timestamp,
};
use rusqlite::{Connection, params};

use crate::{OpenError, Writer};

fn t(millis: i64) -> Timestamp {
    Timestamp::from_millis(millis)
}

fn name(text: &str) -> TagName {
    TagName::parse(text).unwrap()
}

fn open(path: &Path) -> (Writer, Snapshot) {
    crate::start(path.to_owned()).wait().unwrap()
}

/// What a person can see of tags and stars: each tag by key, and each
/// Space with its star and tag names.
type Seen = (Vec<String>, Vec<(SpaceId, bool, Vec<String>)>);

fn seen<P: flumen_model::Persist>(library: &Library<P>, spaces: &[SpaceId]) -> Seen {
    let tag_name = |tag: &Tag| tag.name().as_str().to_owned();
    (
        library.tags().map(tag_name).collect(),
        spaces
            .iter()
            .map(|id| {
                let space = library.space(*id).unwrap();
                let mut names: Vec<String> = space
                    .tags()
                    .iter()
                    .map(|tag| tag_name(library.tag(*tag).unwrap()))
                    .collect();
                names.sort();
                (*id, space.is_favorite(), names)
            })
            .collect(),
    )
}

/// Migration 44: a page's cover is set, read back after a restart with its
/// focal point, kept off canvases, counted as a used image, and cleared.
#[test]
fn a_cover_comes_back_after_a_restart_and_clears() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let used = |path: &Path, image: flumen_model::ImageHash| {
        let conn = Connection::open(path).unwrap();
        crate::backup::used_images_set(&conn)
            .unwrap()
            .contains(&image.to_hex())
    };
    let (writer, snapshot) = open(&path);
    let mut library = Library::open(snapshot, writer.clone(), t(1000));

    let page = library.create_space(Layout::Pages, t(1000));
    let canvas = library.create_space(Layout::Canvas, t(1001));
    let image = flumen_model::ImageHash::from_bytes([7; 32]);
    let cover = Cover::new(image, 0.25);
    library.set_cover(page, Some(cover)).unwrap();
    assert!(library.set_cover(canvas, Some(cover)).is_err());
    assert!(library.set_cover(SpaceId::INBOX, Some(cover)).is_err());
    let updated = library.space(page).unwrap().updated_at();
    drop((library, writer));
    assert!(used(&path, image), "a backup keeps the cover's image file");

    let (writer, snapshot) = open(&path);
    let mut library = Library::open(snapshot, writer.clone(), t(2000));
    let read = library.space(page).unwrap().cover().unwrap();
    assert_eq!(read, cover);
    assert_eq!(read.focus(), 0.25);
    assert_eq!(library.space(page).unwrap().updated_at(), updated);
    assert_eq!(library.space(canvas).unwrap().cover(), None);

    library
        .set_cover(page, Some(Cover::new(image, 1.)))
        .unwrap();
    library.set_cover(page, None).unwrap();
    drop((library, writer));
    assert!(!used(&path, image), "a cleared cover's image is free to go");

    let (writer, snapshot) = open(&path);
    let library = Library::open(snapshot, writer, t(3000));
    assert_eq!(library.space(page).unwrap().cover(), None);
}

#[test]
fn tags_and_stars_come_back_the_same_after_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let (writer, snapshot) = open(&path);
    let mut library = Library::open(snapshot, writer.clone(), t(1000));

    let a = library.create_space(Layout::Pages, t(1000));
    let b = library.create_space(Layout::Canvas, t(1001));
    let c = library.create_space(Layout::Pages, t(1002));
    let work = library.tag_space(a, &name("Work"), t(1100)).unwrap();
    assert_eq!(library.tag_space(b, &name("work"), t(1101)), Ok(work));
    let reading = library.tag_space(a, &name("Reading"), t(1102)).unwrap();
    let job = library.tag_space(c, &name("Job"), t(1103)).unwrap();
    let temp = library.tag_space(c, &name("Temp"), t(1104)).unwrap();
    let solo = library.tag_space(b, &name("Solo"), t(1105)).unwrap();
    library.set_favorite(a, true).unwrap();
    library.set_favorite(b, true).unwrap();
    library.set_favorite(b, false).unwrap();

    assert_eq!(
        library.rename_tag(reading, &name("Books")),
        Ok(Renamed::InPlace)
    );
    assert_eq!(
        library.rename_tag(job, &name("WORK")),
        Ok(Renamed::Merged { into: work })
    );
    library.delete_tag(temp).unwrap();
    library.untag_space(b, solo).unwrap();
    library.trash_space(b, t(1200));

    let spaces = [a, b, c];
    let before = seen(&library, &spaces);
    assert_eq!(
        before,
        (
            vec!["Books".into(), "WORK".into()],
            vec![
                (a, true, vec!["Books".into(), "WORK".into()]),
                (b, false, vec!["WORK".into()]),
                (c, false, vec!["WORK".into()]),
            ]
        ),
        "the merge kept Work's id under the typed name, and the deleted and untagged tags are gone"
    );
    drop((library, writer));

    let (writer, snapshot) = open(&path);
    let library = Library::open(snapshot, writer, t(2000));

    assert_eq!(seen(&library, &spaces), before, "the same after a restart");
    let favorites = SpaceFilter {
        view: SpacesView::Favorites,
        tags: [work].into(),
    };
    assert_eq!(
        library
            .spaces(&favorites, t(2000))
            .into_iter()
            .map(Space::id)
            .collect::<Vec<_>>(),
        vec![a]
    );
    drop(library);
    let rows: i64 = Connection::open(&path)
        .unwrap()
        .query_row("SELECT count(*) FROM space_tag", [], |row| row.get(0))
        .unwrap();
    assert_eq!(rows, 4, "a: Books and WORK, b: WORK, c: WORK");
}

#[test]
fn tags_whose_names_fold_to_one_key_become_one_tag_on_open() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let (writer, snapshot) = open(&path);
    let mut library = Library::open(snapshot, writer.clone(), t(1000));
    let a = library.create_space(Layout::Pages, t(1000));
    let b = library.create_space(Layout::Pages, t(1001));
    let street = library.tag_space(a, &name("Straße"), t(1100)).unwrap();
    library.tag_space(a, &name("Shop"), t(1101)).unwrap();
    library.tag_space(b, &name("Shop"), t(1102)).unwrap();
    drop((library, writer));
    // A file from when keys were only lower case could hold both names.
    let conn = Connection::open(&path).unwrap();
    conn.execute(
        "UPDATE tag SET name = 'STRASSE', color = 'teal' WHERE name = 'Shop'",
        [],
    )
    .unwrap();
    let merged: Vec<u8> = conn
        .query_row("SELECT id FROM tag WHERE name = 'STRASSE'", [], |row| {
            row.get(0)
        })
        .unwrap();
    drop(conn);
    // A saved filter names the tag that merges away.
    let merged = flumen_model::TagId::from_bytes(&merged)
        .unwrap()
        .to_string();
    let tabs = dir.path().join("tabs.json");
    std::fs::write(
        &tabs,
        format!(r#"{{"saved_filters":[{{"name":"Street","kind":null,"tags":["{merged}"]}}]}}"#),
    )
    .unwrap();

    let (writer, snapshot) = open(&path);
    let library = Library::open(snapshot, writer, t(2000));
    assert_eq!(
        seen(&library, &[a, b]),
        (
            vec!["Straße".into()],
            vec![
                (a, false, vec!["Straße".into()]),
                (b, false, vec!["Straße".into()]),
            ]
        ),
        "the oldest tag kept its name and took the other's Spaces"
    );
    let kept = library.tag(street).unwrap();
    assert_eq!(kept.picked_color(), Some(flumen_model::TagColor::Teal));
    let tabs = std::fs::read_to_string(&tabs).unwrap();
    assert!(
        tabs.contains(&street.to_string()) && !tabs.contains(&merged),
        "the saved filter names the kept tag: {tabs}"
    );
    drop(library);
    assert_eq!(space_tag_rows(&path), 2);
}

fn space_tag_rows(path: &Path) -> i64 {
    Connection::open(path)
        .unwrap()
        .query_row("SELECT count(*) FROM space_tag", [], |row| row.get(0))
        .unwrap()
}

#[test]
fn untagging_one_of_two_carriers_drops_its_stored_row() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let (writer, snapshot) = open(&path);
    let mut library = Library::open(snapshot, writer.clone(), t(1000));
    let a = library.create_space(Layout::Pages, t(1000));
    let b = library.create_space(Layout::Pages, t(1001));
    let work = library.tag_space(a, &name("Work"), t(1100)).unwrap();
    library.tag_space(b, &name("Work"), t(1101)).unwrap();
    drop((library, writer));

    let (writer, snapshot) = open(&path);
    let mut library = Library::open(snapshot, writer.clone(), t(2000));
    library.untag_space(a, work).unwrap();
    drop((library, writer));

    let (writer, snapshot) = open(&path);
    let library = Library::open(snapshot, writer, t(3000));
    assert_eq!(
        seen(&library, &[a, b]),
        (
            vec!["Work".into()],
            vec![(a, false, vec![]), (b, false, vec!["Work".into()])]
        ),
        "a's row from the first session is gone, and b keeps Work"
    );
    drop(library);
    assert_eq!(space_tag_rows(&path), 1);
}

#[test]
fn removals_and_new_carriers_in_one_autosave_window_reach_the_file_whole() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let (writer, snapshot) = open(&path);
    let mut library = Library::open(snapshot, writer.clone(), t(1000));
    let a = library.create_space(Layout::Pages, t(1000));
    let b = library.create_space(Layout::Pages, t(1001));
    let old = library.tag_space(a, &name("Draft"), t(1100)).unwrap();
    let gone = library.tag_space(b, &name("Gone"), t(1101)).unwrap();
    library.trash_space(b, t(1102));
    drop((library, writer));

    let (writer, snapshot) = open(&path);
    let mut library = Library::open(snapshot, writer.clone(), t(2000));
    library.untag_space(a, old).unwrap();
    let new = library.tag_space(a, &name("draft"), t(2001)).unwrap();
    assert_ne!(new, old, "the last carrier's untag removed the tag");
    library.delete_tag(gone).unwrap();
    library.restore_space(b, t(2002));
    drop((library, writer));

    let (writer, snapshot) = open(&path);
    let library = Library::open(snapshot, writer, t(3000));
    assert_eq!(
        seen(&library, &[a, b]),
        (
            vec!["draft".into()],
            vec![(a, false, vec!["draft".into()]), (b, false, vec![])]
        ),
        "the re-made tag kept a's row, and the restored Space came back without the deleted tag"
    );
    assert_eq!(library.tag(new).map(Tag::id), Some(new));
    drop(library);
    assert_eq!(space_tag_rows(&path), 1);
}

#[test]
fn two_tags_whose_names_differ_only_in_case_open_as_one() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    drop(open(&path));
    let conn = Connection::open(&path).unwrap();
    let insert = |n: u8, name: &str| {
        conn.execute(
            "INSERT INTO tag (id, name, created_at) VALUES (?1, ?2, 0)",
            params![[n; 16], name],
        )
        .unwrap();
    };
    insert(1, "Études");
    insert(2, "éTUDES");
    drop(conn);

    // Load would refuse two tags with one key, so open first makes them
    // one: the older, here by id, keeps its name.
    let (_writer, snapshot) = open(&path);
    let names: Vec<&str> = snapshot
        .tags
        .iter()
        .map(|tag| tag.name().as_str())
        .collect();
    assert_eq!(names, ["Études"]);
}

#[test]
fn a_stored_tag_name_must_be_one_the_model_would_make() {
    for stored in [" padded", "two\nlines"] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("flumen.db");
        drop(open(&path));
        Connection::open(&path)
            .unwrap()
            .execute(
                "INSERT INTO tag (id, name, created_at) VALUES (?1, ?2, 0)",
                params![[1u8; 16], stored],
            )
            .unwrap();

        assert!(
            matches!(crate::start(path).wait(), Err(OpenError::Corrupt { .. })),
            "{stored:?} is rejected"
        );
    }
}

#[test]
fn a_file_with_runs_of_spaces_in_a_title_and_a_tag_name_still_opens() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let (writer, snapshot) = open(&path);
    let mut library = Library::open(snapshot, writer.clone(), t(1000));
    let space = library.create_space(Layout::Pages, t(1000));
    library
        .tag_space(space, &name("Deep Work"), t(1001))
        .unwrap();
    drop((library, writer));
    let conn = Connection::open(&path).unwrap();
    conn.execute(
        "UPDATE space SET title = 'Q3  plan', auto_title = 0 WHERE id = ?1",
        params![space.to_bytes()],
    )
    .unwrap();
    conn.execute("UPDATE tag SET name = 'Deep  Work'", [])
        .unwrap();
    drop(conn);

    let (writer, snapshot) = open(&path);
    let library = Library::open(snapshot, writer, t(2000));
    assert_eq!(
        library.space(space).unwrap().title().map(|t| t.as_str()),
        Some("Q3  plan"),
        "a title stored before runs were collapsed opens as stored"
    );
    assert_eq!(
        seen(&library, &[space]).0,
        vec!["Deep  Work".to_owned()],
        "and so does a tag name"
    );
}

#[test]
fn other_names_and_details_come_back_in_order_and_leave_the_edited_time() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let (writer, snapshot) = open(&path);
    let mut library = Library::open(snapshot, writer.clone(), t(1000));
    let a = library.create_space(Layout::Pages, t(1000));
    library.rename_space(a, "Trip plan", t(1001));
    let edited = library.space(a).unwrap().updated_at();
    library
        .set_space_names(
            a,
            &["Holiday", " holiday ", "trip PLAN", "", "Summer  trip"],
        )
        .unwrap();
    library
        .set_space_details(
            a,
            &[
                ("status", "draft"),
                (" ", "dropped"),
                ("due", " 2026-12-01 "),
            ],
        )
        .unwrap();
    assert_eq!(
        library.space(a).unwrap().updated_at(),
        edited,
        "as a tag, a name or a detail doesn't move the edited time"
    );
    assert!(library.set_space_names(SpaceId::INBOX, &["x"]).is_err());
    drop((library, writer));

    let (writer, snapshot) = open(&path);
    let mut library = Library::open(snapshot, writer.clone(), t(2000));
    let space = library.space(a).unwrap();
    let names: Vec<&str> = space.names().iter().map(|n| n.as_str()).collect();
    assert_eq!(
        names,
        ["Holiday", "Summer trip"],
        "a twin, the title, and a blank one left out"
    );
    let details: Vec<(&str, &str)> = space
        .details()
        .iter()
        .map(|d| (d.key(), d.value()))
        .collect();
    assert_eq!(details, [("status", "draft"), ("due", "2026-12-01")]);
    library.set_space_names(a, &[]).unwrap();
    drop((library, writer));
    let (_writer, snapshot) = open(&path);
    let library = Library::open(snapshot, _writer, t(3000));
    assert!(library.space(a).unwrap().names().is_empty());
    assert_eq!(library.space(a).unwrap().details().len(), 2);
}
