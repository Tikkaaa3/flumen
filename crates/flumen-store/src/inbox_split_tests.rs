//! Migration 41: every capture in 1.0's Inbox comes out as a scratch note,
//! from the last schema 1.0 shipped (v11) and from the one before 41 (v40).

use std::path::Path;

use flumen_model::{BlockKind, InkAnchor, Layout, SpaceId, TagId};
use rusqlite::{Connection, params};

use crate::inbox_split::{DRAFT_NOTE, SCRATCH_TAG, title_of};
use crate::migrate::{MIGRATIONS, migrate};

/// 1.0 shipped migrations 1 to 11.
const V1_SCHEMA: usize = 11;

const IMAGE: &str = "919297fff5c8b79844d4e888db05983b1dba339fb4485112b6dbd65fa4e18223";
const LONG: &str =
    "A first line much longer than any note name may be, so the name stops at a word";

fn id(kind: u8, n: u8) -> Vec<u8> {
    let mut bytes = [0u8; 16];
    bytes[0] = 0x01;
    bytes[1] = 0x90;
    bytes[14] = kind;
    bytes[15] = n;
    bytes.to_vec()
}

fn sid(kind: u8, n: u8) -> SpaceId {
    SpaceId::from_bytes(&id(kind, n)).unwrap()
}

fn inbox() -> Vec<u8> {
    SpaceId::INBOX.to_bytes().to_vec()
}

fn user_version(conn: &Connection) -> u32 {
    conn.pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap()
}

fn count(conn: &Connection, sql: &str) -> i64 {
    conn.query_row(sql, [], |row| row.get(0)).unwrap()
}

/// A file at version `v` as Focus 1.0 or a later build left it, holding:
/// a note with a capture moved there before, and an Inbox with a one-line
/// capture, a two-line capture whose second line is a tracked task, a
/// capture with ink on its text and an image under it with ink of its own,
/// an empty capture, a capture with a long first line, and a draft.
fn seed(conn: &Connection, v: usize, draft: &str) {
    let note = id(0x00, 0x01);
    conn.execute(
        "INSERT INTO space (id, layout, title, created_at, updated_at) VALUES (?1, 'pages', 'Kept', 100, 900)",
        params![note],
    )
    .unwrap();
    conn.execute(
        "UPDATE space SET updated_at = 6000 WHERE id = ?1",
        params![inbox()],
    )
    .unwrap();
    conn.execute("UPDATE ui_state SET capture_draft = ?1", params![draft])
        .unwrap();
    let block = |n: u8, space: &[u8], ord: &[u8], kind: &str, text: &str, at: Option<i64>| {
        conn.execute(
            "INSERT INTO block (id, space, ord, kind, done, text, marks, created_at)
             VALUES (?1, ?2, ?3, ?4, 0, ?5, '', ?6)",
            params![id(0xb0, n), space, ord, kind, text, at],
        )
        .unwrap();
    };
    // Moved out of the Inbox by 1.0, so it is a block of the note.
    block(0x01, &note, &[0x80], "p", "Moved in 1.0", Some(500));

    let inbox = inbox();
    block(0x10, &inbox, &[0x80], "p", "Buy stamps", Some(2000));
    block(0x11, &inbox, &[0x81], "p", "Trip plan", Some(3000));
    block(0x12, &inbox, &[0x82], "check", "pack bags", Some(3000));
    block(0x13, &inbox, &[0x83], "p", "Sketch", Some(4000));
    conn.execute(
        "INSERT INTO block (id, space, ord, kind, done, text, marks, created_at, image, image_w, image_h, width)
         VALUES (?1, ?2, X'84', 'image', 0, '', '', 4000, ?3, 1920, 1080, 642)",
        params![id(0xb0, 0x14), inbox, IMAGE],
    )
    .unwrap();
    block(0x15, &inbox, &[0x85], "p", "", Some(4500));
    block(0x16, &inbox, &[0x86], "p", LONG, Some(5000));

    let stroke = |n: u8, block: u8, at: i64, seq: i64| {
        conn.execute(
            "INSERT INTO stroke (id, space, block, anchor, at, width, color, seq, points)
             VALUES (?1, ?2, ?3, 'text', ?4, 'fine', 'red', ?5, X'0000C03F000000C0')",
            params![id(0xc0, n), inbox, id(0xb0, block), at, seq],
        )
        .unwrap();
    };
    stroke(1, 0x13, 2, 0);
    stroke(2, 0x14, 0, 1);

    conn.execute(
        "INSERT INTO task (id, title, done_at, due, line_space, line_block, joined, created_at, updated_at, deleted_at)
         VALUES (?1, 'pack bags', NULL, NULL, ?2, ?3, 1, 3000, 3000, NULL)",
        params![id(0xe0, 1), inbox, id(0xb0, 0x12)],
    )
    .unwrap();
    if v >= 40 {
        // A file from after Focus 1.0 has scratch notes already, and so the tag.
        conn.execute(
            "INSERT INTO tag (id, name, created_at) VALUES (?1, 'scratch', 10)",
            params![id(0x70, 1)],
        )
        .unwrap();
    }
}

fn build(path: &Path, v: usize, draft: &str) {
    let mut conn = Connection::open(path).unwrap();
    conn.pragma_update(None, "foreign_keys", "ON").unwrap();
    migrate(&mut conn, &MIGRATIONS[..v]).unwrap();
    seed(&conn, v, draft);
}

#[test]
fn every_capture_becomes_a_scratch_note_with_its_time_ink_and_image() {
    for v in [V1_SCHEMA, 40] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("flumen.db");
        build(&path, v, "");

        let (writer, snapshot) = crate::start(path.clone())
            .wait()
            .unwrap_or_else(|e| panic!("v{v}: the file did not open: {e:?}"));
        drop(writer);

        let scratch = if v >= 40 {
            TagId::from_bytes(&id(0x70, 1)).unwrap()
        } else {
            TagId::from_bytes(&SCRATCH_TAG).unwrap()
        };
        let tag = snapshot
            .tags
            .iter()
            .find(|tag| tag.id() == scratch)
            .unwrap_or_else(|| panic!("v{v}: the scratch tag exists"));
        assert_eq!(tag.name().as_str(), "scratch");
        assert_eq!(
            snapshot.tags.len(),
            1,
            "v{v}: a file with a scratch tag gets no second one"
        );
        if v < 40 {
            assert_eq!(
                tag.created_at().as_millis(),
                2000,
                "the first capture's time"
            );
        }

        let conn = Connection::open(&path).unwrap();
        let load =
            |space: SpaceId| crate::rows::load_document(&conn, space, Layout::Pages).unwrap();
        let notes = [
            (0x10, "Buy stamps", 2000, 2000, vec!["Buy stamps"]),
            (
                0x11,
                "Trip plan",
                3000,
                3000,
                vec!["Trip plan", "pack bags"],
            ),
            (0x13, "Sketch", 4000, 4000, vec!["Sketch", ""]),
            (
                0x16,
                "A first line much longer than any note name may be, so the",
                5000,
                5000,
                vec![LONG],
            ),
        ];
        for (first, title, created, updated, texts) in &notes {
            let note = sid(0xb0, *first);
            let space = snapshot
                .spaces
                .iter()
                .find(|space| space.id() == note)
                .unwrap_or_else(|| panic!("v{v}: the capture {title:?} is a note"));
            assert_eq!(space.layout(), Layout::Pages);
            assert_eq!(space.title().map(|t| t.as_str()), Some(*title), "v{v}");
            assert!(space.auto_title(), "v{v}: {title:?} follows its first line");
            assert!(space.is_active(), "v{v}: {title:?}");
            assert_eq!(space.created_at().as_millis(), *created, "v{v}: {title:?}");
            assert_eq!(space.updated_at().as_millis(), *updated, "v{v}: {title:?}");
            assert_eq!(
                space.tags().iter().copied().collect::<Vec<_>>(),
                vec![scratch],
                "v{v}: {title:?} is tagged scratch"
            );
            let document = load(note);
            let got: Vec<&str> = document.iter().map(|(b, _)| b.text()).collect();
            assert_eq!(&got, texts, "v{v}: {title:?} holds its capture");
            for (block, _) in document.iter() {
                if !block.text().is_empty() {
                    assert_eq!(
                        block.created_at().map(|t| t.as_millis()),
                        Some(*created),
                        "v{v}: {title:?} keeps its time"
                    );
                }
            }
        }
        assert_eq!(
            snapshot.spaces.len(),
            2 + notes.len(),
            "v{v}: the note, the Inbox, and one note per capture; the empty capture makes none"
        );

        let sketch = load(sid(0xb0, 0x13));
        assert!(
            matches!(
                sketch.get(1).map(|b| b.kind()),
                Some(BlockKind::Image { image, .. }) if image.hash.to_hex() == IMAGE
            ),
            "v{v}: the image under the capture goes with it"
        );
        let anchored: Vec<_> = sketch
            .strokes()
            .map(|s| match s.anchor() {
                InkAnchor::Text { block, at } => (block.to_bytes().to_vec(), at),
                other => panic!("v{v}: {other:?}"),
            })
            .collect();
        assert_eq!(
            anchored,
            vec![(id(0xb0, 0x13), 2), (id(0xb0, 0x14), 0)],
            "v{v}: the ink on the capture and on its image comes along"
        );

        let task = snapshot
            .tasks
            .iter()
            .find(|task| task.id().to_bytes().to_vec() == id(0xe0, 1))
            .unwrap();
        let line = task.line().unwrap();
        assert_eq!(
            (
                line.space(),
                line.block().to_bytes().to_vec(),
                line.joined()
            ),
            (sid(0xb0, 0x11), id(0xb0, 0x12), true),
            "v{v}: the tracked line's task follows it into its note"
        );

        let inbox = load(SpaceId::INBOX);
        assert_eq!(
            inbox
                .iter()
                .map(|(b, _)| b.text().to_owned())
                .collect::<Vec<_>>(),
            vec![String::new()],
            "v{v}: the Inbox is left empty"
        );
        assert_eq!(
            count(
                &conn,
                "SELECT count(*) FROM block WHERE id = X'0190000000000000000000000000b015'"
            ),
            0,
            "v{v}: the empty capture is gone"
        );

        let kept = snapshot
            .spaces
            .iter()
            .find(|space| space.id() == sid(0x00, 0x01))
            .unwrap();
        assert_eq!(
            (
                kept.title().map(|t| t.as_str()),
                kept.created_at().as_millis(),
                kept.updated_at().as_millis(),
                kept.tags().len(),
            ),
            (Some("Kept"), 100, 900, 0),
            "v{v}: every other note is unchanged"
        );
        let kept_doc = load(sid(0x00, 0x01));
        assert_eq!(
            kept_doc.iter().map(|(b, _)| b.text()).collect::<Vec<_>>(),
            vec!["Moved in 1.0"],
            "v{v}: and so is its text"
        );
        assert_eq!(
            count(&conn, "SELECT count(*) FROM pragma_foreign_key_check"),
            0
        );
        let hits: i64 = conn
            .query_row(
                "SELECT count(*) FROM space_fts WHERE space_fts MATCH 'stamps'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(hits, 1, "v{v}: search finds a note by its new name");
    }
}

#[test]
fn the_unsent_draft_becomes_a_note_and_a_blank_one_does_not() {
    for (draft, lines) in [
        (
            "half a thought\n\non two lines  ",
            vec!["half a thought", "on two lines"],
        ),
        ("  \n\t\n", vec![]),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("flumen.db");
        build(&path, V1_SCHEMA, draft);
        let (writer, snapshot) = crate::start(path.clone()).wait().unwrap();
        drop(writer);
        let note = SpaceId::from_bytes(&DRAFT_NOTE).unwrap();
        let space = snapshot.spaces.iter().find(|space| space.id() == note);
        if lines.is_empty() {
            assert!(space.is_none(), "a blank draft makes no note");
            assert_eq!(snapshot.capture_draft, draft, "and stays as it was");
            continue;
        }
        let space = space.expect("the draft is a note");
        assert_eq!(space.title().map(|t| t.as_str()), Some("half a thought"));
        assert_eq!(
            space.created_at().as_millis(),
            6000,
            "the Inbox's last change"
        );
        assert_eq!(space.tags().len(), 1);
        assert_eq!(snapshot.capture_draft, "", "the draft is cleared");
        let conn = Connection::open(&path).unwrap();
        let document = crate::rows::load_document(&conn, note, Layout::Pages).unwrap();
        let got: Vec<&str> = document.iter().map(|(b, _)| b.text()).collect();
        assert_eq!(got, lines);
    }
}

#[test]
fn an_inbox_with_only_an_image_keeps_it_in_one_note() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    {
        let mut conn = Connection::open(&path).unwrap();
        migrate(&mut conn, &MIGRATIONS[..V1_SCHEMA]).unwrap();
        conn.execute(
            "INSERT INTO block (id, space, ord, kind, done, text, marks, created_at, image, image_w, image_h, width)
             VALUES (?1, ?2, X'80', 'image', 0, '', '', 700, ?3, 10, 10, 16)",
            params![id(0xb0, 1), inbox(), IMAGE],
        )
        .unwrap();
    }
    let (writer, snapshot) = crate::start(path.clone()).wait().unwrap();
    drop(writer);
    let note = snapshot
        .spaces
        .iter()
        .find(|space| space.id() == sid(0xb0, 1))
        .expect("the image is in a note");
    assert_eq!(note.title(), None, "nothing names it yet");
    assert_eq!(note.created_at().as_millis(), 700);
    let conn = Connection::open(&path).unwrap();
    let document = crate::rows::load_document(&conn, sid(0xb0, 1), Layout::Pages).unwrap();
    assert!(
        matches!(
            document.get(0).map(|b| b.kind()),
            Some(BlockKind::Image { image, .. }) if image.hash.to_hex() == IMAGE
        ),
        "the note holds the image"
    );
    assert_eq!(
        count(
            &conn,
            &format!(
                "SELECT count(*) FROM block WHERE hex(space) = '{}'",
                hex(&inbox())
            )
        ),
        0,
        "the Inbox is empty"
    );
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02X}")).collect()
}

/// 1.0 counts a line of only spaces as no text, so it starts no capture of
/// its own and names no note: it and the image under it stay with "Sketch".
#[test]
fn a_line_of_spaces_starts_no_capture() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    {
        let mut conn = Connection::open(&path).unwrap();
        migrate(&mut conn, &MIGRATIONS[..V1_SCHEMA]).unwrap();
        let inbox = inbox();
        for (n, ord, text, at) in [
            (1u8, [0x80u8], "   ", Some(3000i64)),
            (2, [0x81], "Sketch", Some(4000)),
            (3, [0x82], " \t ", None),
        ] {
            conn.execute(
                "INSERT INTO block (id, space, ord, kind, done, text, marks, created_at)
                 VALUES (?1, ?2, ?3, 'p', 0, ?4, '', ?5)",
                params![id(0xb0, n), inbox, ord.to_vec(), text, at],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO block (id, space, ord, kind, done, text, marks, created_at, image, image_w, image_h, width)
             VALUES (?1, ?2, X'83', 'image', 0, '', '', 4000, ?3, 10, 10, 16)",
            params![id(0xb0, 4), inbox, IMAGE],
        )
        .unwrap();
    }
    let (writer, snapshot) = crate::start(path.clone()).wait().unwrap();
    drop(writer);
    let notes: Vec<_> = snapshot
        .spaces
        .iter()
        .filter(|space| space.id() != SpaceId::INBOX)
        .collect();
    assert_eq!(notes.len(), 1, "one capture, one note");
    // Named for its first block, the line of spaces above Sketch.
    assert_eq!(notes[0].id(), sid(0xb0, 1));
    assert_eq!(notes[0].title().map(|t| t.as_str()), Some("Sketch"));
    assert_eq!(notes[0].created_at().as_millis(), 4000);
    let conn = Connection::open(&path).unwrap();
    let document = crate::rows::load_document(&conn, sid(0xb0, 1), Layout::Pages).unwrap();
    let kinds: Vec<bool> = document
        .iter()
        .map(|(b, _)| matches!(b.kind(), BlockKind::Image { .. }))
        .collect();
    assert_eq!(
        kinds.last(),
        Some(&true),
        "the image stays with Sketch: {kinds:?}"
    );
    assert_eq!(
        document.iter().count(),
        4,
        "the lines of spaces are kept, not dropped"
    );
}

#[test]
fn a_migration_killed_part_way_leaves_version_40_and_the_inbox() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    build(&path, 40, "draft");
    let mut conn = Connection::open(&path).unwrap();
    let inbox_blocks =
        "SELECT count(*) FROM block WHERE space = X'494e424f580070008000000000000001'";
    assert_eq!(count(&conn, inbox_blocks), 7);

    // The step's SQL fails after every write but its last, as a kill or a
    // full disk would stop it.
    let broken = format!("{}\nINSERT INTO no_such_table VALUES (1);", MIGRATIONS[40]);
    let mut steps: Vec<&str> = MIGRATIONS[..40].to_vec();
    steps.push(&broken);
    assert!(migrate(&mut conn, &steps).is_err());
    assert_eq!(user_version(&conn), 40, "the version is not moved");
    assert_eq!(
        count(&conn, inbox_blocks),
        7,
        "the Inbox keeps its captures"
    );
    assert_eq!(count(&conn, "SELECT count(*) FROM space"), 2);
    assert_eq!(
        count(
            &conn,
            "SELECT count(*) FROM ui_state WHERE capture_draft = 'draft'"
        ),
        1
    );
    assert_eq!(
        count(&conn, "SELECT count(*) FROM sqlite_temp_schema"),
        0,
        "the plan's tables went with the transaction"
    );

    migrate(&mut conn, MIGRATIONS).unwrap();
    assert_eq!(user_version(&conn), MIGRATIONS.len() as u32);
    assert_eq!(count(&conn, inbox_blocks), 0);
    assert_eq!(count(&conn, "SELECT count(*) FROM space"), 2 + 5);
    // Running the migrator again does nothing: the version says 41 is done.
    migrate(&mut conn, MIGRATIONS).unwrap();
    assert_eq!(count(&conn, "SELECT count(*) FROM space"), 2 + 5);
}

#[test]
fn a_note_already_holding_the_wanted_id_gets_a_fresh_one() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let mut conn = Connection::open(&path).unwrap();
    migrate(&mut conn, &MIGRATIONS[..40]).unwrap();
    conn.execute(
        "INSERT INTO space (id, layout, title, created_at, updated_at) VALUES (?1, 'pages', 'Taken', 1, 1)",
        params![id(0xb0, 1)],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO block (id, space, ord, kind, done, text, marks, created_at)
         VALUES (?1, ?2, X'80', 'p', 0, 'Mine', '', 50)",
        params![id(0xb0, 1), inbox()],
    )
    .unwrap();
    migrate(&mut conn, MIGRATIONS).unwrap();
    assert_eq!(
        count(
            &conn,
            "SELECT count(*) FROM space WHERE title = 'Taken' AND id = X'0190000000000000000000000000b001'"
        ),
        1,
        "the note that had the id keeps it"
    );
    let moved: Vec<u8> = conn
        .query_row(
            "SELECT space FROM block WHERE id = X'0190000000000000000000000000b001'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_ne!(moved, id(0xb0, 1));
    assert_ne!(moved, inbox());
    let title: String = conn
        .query_row(
            "SELECT title FROM space WHERE id = ?1",
            params![moved],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(title, "Mine");
}

#[test]
fn titles_follow_the_first_line_as_two_point_oh_names_notes() {
    assert_eq!(title_of("Plain"), Some("Plain".into()));
    assert_eq!(title_of("\n  \nSecond line"), Some("Second line".into()));
    assert_eq!(title_of("a\tb\tc"), Some("a b c".into()));
    assert_eq!(
        title_of("  lots   of   space  "),
        Some("lots of space".into())
    );
    assert_eq!(title_of("   "), None);
    let word = "x".repeat(80);
    assert_eq!(
        title_of(&word),
        Some("x".repeat(60)),
        "one long word is cut"
    );
    assert_eq!(
        title_of(LONG),
        Some("A first line much longer than any note name may be, so the".into())
    );
}
