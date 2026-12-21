#![allow(clippy::unwrap_used)]

#[path = "support/block_on.rs"]
mod block_on;
#[path = "support/open_note.rs"]
mod open_note;

use std::collections::BTreeSet;
use std::num::NonZeroU32;
use std::path::Path;
use std::time::Duration;

use flumen_model::{
    Block, BlockId, BlockKind, BoxId, Change, Document, Image, ImageFit, ImageHash, ImageWidth,
    InkAnchor, InkColor, InkWidth, Layout, Lifecycle, Marks, OrderKey, Persist, PixelSize, Space,
    SpaceId, Stroke, TextBox, Timestamp,
};
use flumen_store::{OpenError, start};
use rusqlite::Connection;

use block_on::block_on;
use open_note::start_and_load_open_note;

const PAGES_HASH: &str = "919297fff5c8b79844d4e888db05983b1dba339fb4485112b6dbd65fa4e18223";
const CANVAS_HASH: &str = "c149e3c35d17ae001493c013d466a287f416211e3cd77cd45f031bc38acde41d";

fn id<K>(kind: u8, n: u8) -> flumen_model::Id<K> {
    let mut bytes = [0u8; 16];
    bytes[0] = 0x01;
    bytes[1] = 0x90;
    bytes[14] = kind;
    bytes[15] = n;
    flumen_model::Id::from_bytes(&bytes).unwrap()
}

fn image(hash: &str, w: u32, h: u32, fit: ImageFit) -> BlockKind {
    BlockKind::Image {
        image: Image {
            hash: ImageHash::parse(hash).unwrap(),
            size: PixelSize {
                width: NonZeroU32::new(w).unwrap(),
                height: NonZeroU32::new(h).unwrap(),
            },
        },
        fit,
    }
}

fn own(units: u16) -> ImageFit {
    ImageFit::Own(ImageWidth::from_stored(units).unwrap())
}

fn block(
    space: SpaceId,
    n: u8,
    textbox: Option<BoxId>,
    order: u8,
    kind: BlockKind,
    text: &str,
) -> Block {
    Block::from_stored(
        id(0xb0, n),
        space,
        textbox,
        OrderKey::from_bytes(vec![order]).unwrap(),
        kind,
        text.into(),
        Marks::from_spans(text, &[]).unwrap(),
        None,
    )
    .unwrap()
}

fn stroke(space: SpaceId, n: u8, block: BlockId, seq: u64) -> Stroke {
    Stroke::from_stored(
        id(0xc0, n),
        space,
        InkAnchor::Text { block, at: 0 },
        InkWidth::Medium,
        InkColor::Red,
        seq,
        vec![[2.5, -1.0], [40.0, 30.0]],
    )
    .unwrap()
}

fn space(n: u8, layout: Layout) -> Space {
    Space::from_stored(
        id(0, n),
        layout,
        None,
        Lifecycle::Active,
        Timestamp::from_millis(1000),
        Timestamp::from_millis(1000),
        None,
        false,
        BTreeSet::new(),
    )
    .unwrap()
}

#[test]
fn a_pages_image_and_a_canvas_image_box_come_back_from_the_writer() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let (mut writer, _) = start(path.clone()).wait().unwrap();
    let pages = space(1, Layout::Pages);
    let canvas = space(2, Layout::Canvas);
    let (p, c) = (pages.id(), canvas.id());

    let pages_blocks = vec![
        block(p, 1, None, 0x80, BlockKind::Paragraph, "above"),
        block(
            p,
            2,
            None,
            0x81,
            image(PAGES_HASH, 1920, 1080, own(642)),
            "",
        )
        .with_alt("A wide chart"),
        block(p, 3, None, 0x82, BlockKind::Paragraph, "below"),
    ];
    let pages_ink = vec![stroke(p, 1, pages_blocks[1].id(), 0)];
    let text_box = TextBox::from_stored(id(0xd0, 1), c, [-40.0, 10.0], 320.0, 0).unwrap();
    let image_box = TextBox::from_stored(id(0xd0, 2), c, [300.0, 10.0], 240.0, 1).unwrap();
    let canvas_blocks = vec![
        block(
            c,
            4,
            Some(text_box.id()),
            0x80,
            BlockKind::Paragraph,
            "beside",
        ),
        block(
            c,
            5,
            Some(image_box.id()),
            0x81,
            image(CANVAS_HASH, 640, 480, ImageFit::Box),
            "",
        ),
    ];
    let canvas_ink = vec![stroke(c, 2, canvas_blocks[1].id(), 0)];
    let written_pages = Document::pages(p, pages_blocks.clone(), pages_ink.clone()).unwrap();
    let written_canvas = Document::canvas(
        c,
        None,
        vec![text_box.clone(), image_box.clone()],
        canvas_blocks.clone(),
        canvas_ink.clone(),
    )
    .unwrap();

    let changes = [Change::Space(pages), Change::Space(canvas)]
        .into_iter()
        .chain(pages_blocks.into_iter().map(Change::Block))
        .chain(pages_ink.into_iter().map(Change::Stroke))
        .chain([text_box, image_box].map(Change::TextBox))
        .chain(canvas_blocks.into_iter().map(Change::Block))
        .chain(canvas_ink.into_iter().map(Change::Stroke))
        .collect();
    writer.persist(changes);
    assert_eq!(
        writer.flush(Duration::from_secs(5)),
        Ok(()),
        "the batch commits"
    );
    drop(writer);

    type Stored = (
        String,
        Option<String>,
        Option<i64>,
        Option<i64>,
        Option<i64>,
    );
    let stored: Vec<Stored> = Connection::open(&path)
        .unwrap()
        .prepare("SELECT kind, image, image_w, image_h, width FROM block ORDER BY id")
        .unwrap()
        .query_map([], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
            ))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect();
    let text = || ("p".to_owned(), None, None, None, None);
    assert_eq!(
        stored,
        vec![
            text(),
            (
                "image".into(),
                Some(PAGES_HASH.into()),
                Some(1920),
                Some(1080),
                Some(642)
            ),
            text(),
            text(),
            (
                "image".into(),
                Some(CANVAS_HASH.into()),
                Some(640),
                Some(480),
                None
            ),
        ],
        "an image row names its file and size, and only on Pages its width"
    );

    let alts = |path: &Path| -> Vec<String> {
        Connection::open(path)
            .unwrap()
            .prepare("SELECT alt FROM block_alt")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };
    assert_eq!(alts(&path), vec!["A wide chart".to_owned()]);

    let (mut writer, _) = start(path.clone()).wait().unwrap();
    assert_eq!(
        block_on(writer.load_document(p, Layout::Pages)),
        Ok(written_pages.clone()),
        "the Pages document comes back with its image between the lines, its alt text, and its ink"
    );
    assert_eq!(
        block_on(writer.load_document(c, Layout::Canvas)),
        Ok(written_canvas),
        "the canvas comes back with its image box beside the text box and its ink"
    );
    // Clearing the alt text drops its row.
    let image_block = written_pages
        .block(id(0xb0, 2))
        .unwrap()
        .clone()
        .with_alt("");
    writer.persist(vec![Change::Block(image_block)]);
    assert_eq!(writer.flush(Duration::from_secs(5)), Ok(()));
    drop(writer);
    assert!(alts(&path).is_empty());
}

fn from_fixture(path: &Path, version: u32) {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("fixtures/v{version}.sql"));
    Connection::open(path)
        .unwrap()
        .execute_batch(&std::fs::read_to_string(fixture).unwrap())
        .unwrap();
}

type Rows = Vec<Vec<rusqlite::types::Value>>;

fn rows(conn: &Connection, sql: &str) -> Rows {
    let mut stmt = conn.prepare(sql).unwrap();
    let width = stmt.column_count();
    stmt.query_map([], |row| (0..width).map(|i| row.get(i)).collect())
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

#[test]
fn a_version_10_file_keeps_every_block_with_its_rowid_and_every_stroke() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    from_fixture(&path, 10);
    let blocks = "SELECT rowid, id, space, ord, kind, lang, done, text, marks, textbox, created_at
                  FROM block ORDER BY rowid";
    // Migration 23 lifts a canvas's strokes over its boxes, so each stroke's
    // seq is checked apart from the rest of its row.
    let strokes = "SELECT id, space, block, anchor, at, x, y, width, color, points
                   FROM stroke ORDER BY id";
    let seqs = "SELECT seq FROM stroke ORDER BY id";
    let conn = Connection::open(&path).unwrap();
    let before = (rows(&conn, blocks), rows(&conn, strokes));
    let seqs_before = rows(&conn, seqs);
    drop(conn);

    let (writer, _) = start(path.clone()).wait().unwrap();
    drop(writer);

    let conn = Connection::open(&path).unwrap();
    assert_eq!(
        (before.0.len(), before.1.len()),
        (13, 4),
        "fixture v10 holds 13 blocks and 4 strokes"
    );
    // Migration 41 moves each Inbox capture into a note named by its first
    // block's id, and adds the capture box's draft after the fixture's rows.
    let inbox = rusqlite::types::Value::Blob(flumen_model::SpaceId::INBOX.to_bytes().to_vec());
    let mut moved = before.0.clone();
    let mut note = None;
    for row in &mut moved {
        if row[2] == inbox {
            let starts = !matches!(&row[10], rusqlite::types::Value::Integer(at)
                if note.as_ref().is_some_and(|(_, was)| was == at));
            if starts {
                let at = match &row[10] {
                    rusqlite::types::Value::Integer(at) => Some(*at),
                    _ => None,
                };
                note = Some((row[1].clone(), at.unwrap_or(i64::MIN)));
            }
            row[2] = note.as_ref().unwrap().0.clone();
        } else {
            note = None;
        }
    }
    let after = rows(&conn, blocks);
    assert_eq!(
        (after[..moved.len()].to_vec(), rows(&conn, strokes)),
        (moved, before.1.clone()),
        "every block keeps its rowid and columns, and every stroke its row"
    );
    let lifted: Vec<Vec<rusqlite::types::Value>> = seqs_before
        .iter()
        .zip([0, 0, 2, 2])
        .map(|(row, by)| match &row[0] {
            rusqlite::types::Value::Integer(seq) => vec![rusqlite::types::Value::Integer(seq + by)],
            other => vec![other.clone()],
        })
        .collect();
    assert_eq!(
        rows(&conn, seqs),
        lifted,
        "the page's strokes keep their seq, and the canvas's rise over its two boxes"
    );
    assert_eq!(
        rows(
            &conn,
            "SELECT count(*) FROM block
             WHERE image IS NOT NULL OR image_w IS NOT NULL OR image_h IS NOT NULL
                 OR width IS NOT NULL"
        ),
        vec![vec![0.into()]],
        "no old block is an image"
    );
    let integrity = conn.execute(
        "INSERT INTO block_fts (block_fts) VALUES ('integrity-check')",
        [],
    );
    assert!(
        integrity.is_ok(),
        "the index matches the table: {integrity:?}"
    );
    assert_eq!(
        rows(
            &conn,
            "SELECT name FROM sqlite_schema
             WHERE sql LIKE '%\"%' OR sql LIKE '%_v10%' OR name LIKE '%_v10'"
        ),
        Rows::new(),
        "no quoted name or old table is left in the schema"
    );
    assert_eq!(
        rows(&conn, "SELECT count(*) FROM pragma_foreign_key_check"),
        vec![vec![0.into()]],
        "every stroke still names its block"
    );
}

#[test]
fn fixture_v11_loads_its_canvas_image_box_beside_the_text_boxes_with_its_ink() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    from_fixture(&path, 11);
    let (writer, _) = start(path).wait().unwrap();
    let canvas: SpaceId = id(0, 0x0b);
    let document = block_on(writer.load_document(canvas, Layout::Canvas)).unwrap();

    let boxes: Vec<([f32; 2], f32, u64)> = document
        .boxes()
        .map(|b| (b.origin(), b.width(), b.seq()))
        .collect();
    assert_eq!(
        boxes,
        vec![
            ([-120.5, 40.0], 320.0, 0),
            ([600.0, -80.25], 200.0, 1),
            ([220.0, 40.0], 240.0, 2)
        ],
        "the two text boxes and the image box"
    );
    let blocks: Vec<(u64, BlockKind, &str)> = document
        .iter()
        .map(|(b, _)| {
            let seq = document.textbox(b.textbox().unwrap()).unwrap().seq();
            (seq, b.kind(), b.text())
        })
        .collect();
    assert_eq!(blocks.len(), 4, "three text blocks and the image");
    assert_eq!(
        blocks[3],
        (2, image(CANVAS_HASH, 640, 480, ImageFit::Box), ""),
        "the image is the only block of its box and fits it"
    );
    let picture = document.get(3).unwrap().id();
    let on_image: Vec<(InkColor, u64, Vec<[f32; 2]>)> = document
        .strokes()
        .filter(|s| {
            s.anchor()
                == InkAnchor::Text {
                    block: picture,
                    at: 0,
                }
        })
        .map(|s| (s.color(), s.seq(), s.points().to_vec()))
        .collect();
    assert_eq!(
        on_image,
        // Migration 23 lifts it over the canvas's three boxes.
        vec![(InkColor::Blue, 5, vec![[-4.0, 8.0]])],
        "the stroke drawn on the image"
    );
}

#[derive(Clone)]
struct ImageRow {
    kind: &'static str,
    lang: &'static str,
    text: &'static str,
    marks: &'static str,
    textbox: &'static str,
    image: String,
    w: &'static str,
    h: &'static str,
    width: &'static str,
}

impl ImageRow {
    fn pages() -> ImageRow {
        ImageRow {
            kind: "'image'",
            lang: "NULL",
            text: "''",
            marks: "''",
            textbox: "NULL",
            image: format!("'{PAGES_HASH}'"),
            w: "1920",
            h: "1080",
            width: "642",
        }
    }

    fn canvas() -> ImageRow {
        ImageRow {
            textbox: "X'0190000000000000000000000000d001'",
            width: "NULL",
            ..ImageRow::pages()
        }
    }

    fn insert(&self, conn: &Connection, n: u8) -> Result<usize, String> {
        let space = if self.textbox == "NULL" { "0a" } else { "0b" };
        let sql = format!(
            "INSERT INTO block (id, space, ord, kind, lang, done, text, marks, textbox,
                 image, image_w, image_h, width)
             VALUES (X'0190000000000000000000000000f0{n:02x}', X'019000000000000000000000000000{space}',
                 X'f0{n:02x}', {}, {}, 0, {}, {}, {}, {}, {}, {}, {})",
            self.kind,
            self.lang,
            self.text,
            self.marks,
            self.textbox,
            self.image,
            self.w,
            self.h,
            self.width
        );
        conn.execute(&sql, []).map_err(|e| e.to_string())
    }
}

fn hash(literal: String) -> ImageRow {
    ImageRow {
        image: literal,
        ..ImageRow::pages()
    }
}

#[test]
fn sql_alone_says_what_an_image_row_is() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    from_fixture(&path, 11);
    let conn = Connection::open(&path).unwrap();

    assert_eq!(ImageRow::pages().insert(&conn, 1), Ok(1), "a Pages image");
    assert_eq!(ImageRow::canvas().insert(&conn, 2), Ok(1), "a canvas image");
    let pages = ImageRow::pages;
    let refused = [
        (
            hash(format!("'{}'", PAGES_HASH.to_uppercase())),
            "an uppercase hash",
        ),
        (hash(format!("'{}'", &PAGES_HASH[1..])), "63 hex digits"),
        (hash(format!("'{PAGES_HASH}0'")), "65 hex digits"),
        (
            hash(format!("'g{}'", &PAGES_HASH[1..])),
            "a digit that isn't hex",
        ),
        (hash("NULL".into()), "no hash"),
        (ImageRow { w: "0", ..pages() }, "no pixel width"),
        (
            ImageRow {
                h: "NULL",
                ..pages()
            },
            "a missing pixel height",
        ),
        (
            ImageRow {
                w: "4294967296",
                ..pages()
            },
            "a pixel width past u32",
        ),
        (
            ImageRow {
                width: "NULL",
                ..pages()
            },
            "a Pages image with no width",
        ),
        (
            ImageRow {
                width: "15",
                ..pages()
            },
            "a width under 16",
        ),
        (
            ImageRow {
                width: "1601",
                ..pages()
            },
            "a width over 1600",
        ),
        (
            ImageRow {
                width: "240",
                ..ImageRow::canvas()
            },
            "a canvas image with a width of its own",
        ),
        (
            ImageRow {
                text: "'x'",
                ..pages()
            },
            "text in an image",
        ),
        (
            ImageRow {
                marks: "'b0-0'",
                ..pages()
            },
            "marks in an image",
        ),
        (
            ImageRow {
                lang: "'rust'",
                ..pages()
            },
            "a language on an image",
        ),
        (
            ImageRow {
                kind: "'p'",
                ..pages()
            },
            "image columns on a paragraph",
        ),
        (
            ImageRow {
                kind: "'p'",
                image: "NULL".into(),
                w: "NULL",
                h: "NULL",
                ..pages()
            },
            "a width on a paragraph",
        ),
    ];
    for (n, (row, why)) in refused.iter().enumerate() {
        let failed = row.insert(&conn, 3 + n as u8);
        assert!(
            matches!(&failed, Err(e) if e.starts_with("CHECK constraint failed")),
            "{why} is refused: {failed:?}"
        );
    }
    let done = conn.execute(
        "UPDATE block SET done = 1 WHERE id = X'0190000000000000000000000000f001'",
        [],
    );
    assert!(done.is_err(), "an image isn't checked off: {done:?}");
}

#[test]
fn an_image_row_that_does_not_parse_is_corrupt() {
    let pages = ImageRow::pages;
    let columns = "image columns";
    for (row, reason, why) in [
        (
            hash(format!("'{}'", PAGES_HASH.to_uppercase())),
            columns,
            "an uppercase hash",
        ),
        (ImageRow { w: "0", ..pages() }, columns, "no pixel width"),
        (
            ImageRow {
                w: "4294967296",
                ..pages()
            },
            columns,
            "a pixel width past u32",
        ),
        (
            ImageRow {
                width: "2000",
                ..pages()
            },
            columns,
            "a width over 1600",
        ),
        (
            ImageRow {
                kind: "'p'",
                ..pages()
            },
            columns,
            "image columns on a paragraph",
        ),
        (
            ImageRow {
                text: "'x'",
                marks: "'b0-1'",
                ..pages()
            },
            "TextInImage",
            "text in an image",
        ),
        (
            ImageRow {
                width: "NULL",
                ..pages()
            },
            "ImageFitWrongLayout",
            "a Pages image that fits a box",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("flumen.db");
        from_fixture(&path, 11);
        let conn = Connection::open(&path).unwrap();
        conn.pragma_update(None, "ignore_check_constraints", "ON")
            .unwrap();
        row.insert(&conn, 1).unwrap();
        drop(conn);

        let opened = start_and_load_open_note(path);
        assert!(
            matches!(&opened, Err(OpenError::Corrupt { reason: r }) if r.contains(reason)),
            "{why} in the open Space is corrupt, naming {reason}: {opened:?}"
        );
    }
}
