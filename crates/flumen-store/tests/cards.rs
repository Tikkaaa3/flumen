#![allow(clippy::unwrap_used)]

#[path = "support/block_on.rs"]
mod block_on;

use std::path::Path;
use std::time::Duration;

use flumen_model::{
    Block, BlockKind, CodeLang, Document, Edit, InsertBy, Layout, Library, Mark, MarkSet, MarkSpan,
    Point, Selected, Selection, SpaceId, TagColor, Timestamp,
};
use flumen_store::{Hit, HitAt, LoadError, start};
use rusqlite::Connection;

use block_on::block_on;

fn blocks_of(document: &Document) -> Vec<Block> {
    document.iter().map(|(block, _)| block.clone()).collect()
}

fn edit(library: &mut Library<flumen_store::Writer>, space: SpaceId, at: Point, edit: Edit) {
    let caret = Selected::Text(Selection::caret(at));
    library.edit(space, caret, edit, Timestamp::now());
}

fn point(library: &Library<flumen_store::Writer>, space: SpaceId, ix: usize, end: bool) -> Point {
    let block = library.document(space).unwrap().get(ix).unwrap();
    Point {
        block: block.id(),
        offset: if end { block.text().len() as u32 } else { 0 },
    }
}

#[test]
fn a_card_and_a_code_block_of_every_language_survive_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let (writer, snapshot) = start(path.clone()).wait().unwrap();
    let mut library = Library::open(snapshot, writer.clone(), Timestamp::now());
    let space = library.create_space(Layout::Pages, Timestamp::now());

    let lines: Vec<String> = std::iter::once("Capital of France?".to_owned())
        .chain(
            CodeLang::ALL
                .iter()
                .map(|(_, key, _)| format!("code in {key}")),
        )
        .collect();
    let start_at = point(&library, space, 0, false);
    let range = library
        .document(space)
        .unwrap()
        .range(start_at, start_at)
        .unwrap();
    edit(
        &mut library,
        space,
        start_at,
        Edit::Insert {
            range,
            text: lines.join("\n"),
            marks: MarkSet::EMPTY,
            by: InsertBy::Paste,
        },
    );
    for ix in 0..lines.len() {
        let kind = match ix {
            0 => BlockKind::Card,
            n => BlockKind::Code(CodeLang::ALL[n - 1].0),
        };
        let at = point(&library, space, ix, false);
        let range = library.document(space).unwrap().range(at, at).unwrap();
        edit(&mut library, space, at, Edit::SetKind { range, kind });
    }
    let end = point(&library, space, 0, true);
    let range = library.document(space).unwrap().range(end, end).unwrap();
    edit(
        &mut library,
        space,
        end,
        Edit::Insert {
            range,
            // A card has its answer line from the start.
            text: "Paris".into(),
            marks: MarkSet::EMPTY.with(Mark::Bold, true),
            by: InsertBy::Paste,
        },
    );
    let card = end.block;
    edit(
        &mut library,
        space,
        end,
        Edit::SetColor {
            block: card,
            color: Some(TagColor::Teal),
        },
    );
    writer.flush(Duration::from_secs(5)).unwrap();
    let written = blocks_of(library.document(space).unwrap());
    drop((library, writer));
    assert_eq!(
        written[0].color(),
        Some(TagColor::Teal),
        "the card's colour"
    );

    assert_eq!(
        (
            written[0].kind(),
            written[0].text(),
            written[0].marks().spans()
        ),
        (
            BlockKind::Card,
            "Capital of France?\nParis",
            vec![MarkSpan {
                start: 19,
                end: 24,
                mark: Mark::Bold
            }]
        ),
        "the card holds its answer, bold"
    );
    let langs: Vec<BlockKind> = written[1..].iter().map(Block::kind).collect();
    let every: Vec<BlockKind> = CodeLang::ALL
        .iter()
        .map(|(lang, _, _)| BlockKind::Code(*lang))
        .collect();
    assert_eq!(langs, every, "one code block per language");

    let stored: Vec<Option<String>> = Connection::open(&path)
        .unwrap()
        .prepare("SELECT lang FROM block ORDER BY ord")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    let keys: Vec<Option<String>> = std::iter::once(None)
        .chain(
            CodeLang::ALL
                .iter()
                .map(|(_, key, _)| Some((*key).to_owned())),
        )
        .collect();
    assert_eq!(stored, keys, "each code row stores its key, the card none");

    let (writer, reopened) = start(path).wait().unwrap();
    assert_eq!(
        reopened.open_document.as_ref().map(blocks_of),
        Some(written.clone()),
        "the open document comes back field by field"
    );
    let loaded = block_on(writer.load_document(space, Layout::Pages)).unwrap();
    assert_eq!(blocks_of(&loaded), written, "and so does a load");
}

/// The Pages Space the version 9 fixture opens, which holds its code block.
const NOTES: [u8; 16] = [0x01, 0x90, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x0a];

/// A file at version 9, from its fixture, opened once so the store
/// migrates it, and closed.
fn migrated_v9(path: &Path) {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/v9.sql");
    Connection::open(path)
        .unwrap()
        .execute_batch(&std::fs::read_to_string(fixture).unwrap())
        .unwrap();
    let (writer, _) = start(path.to_owned()).wait().unwrap();
    drop(writer);
}

#[test]
fn a_version_9_code_block_comes_out_plain_with_its_ink_and_its_search_hit() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    migrated_v9(&path);

    let conn = Connection::open(&path).unwrap();
    let integrity: Result<usize, _> = conn.execute(
        "INSERT INTO block_fts (block_fts) VALUES ('integrity-check')",
        [],
    );
    assert!(
        integrity.is_ok(),
        "the index matches the table: {integrity:?}"
    );
    let leftovers: Vec<String> = conn
        .prepare(
            "SELECT name FROM sqlite_schema
             WHERE sql LIKE '%\"%' OR sql LIKE '%_v9%' OR name LIKE '%_v9'",
        )
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(
        leftovers,
        Vec::<String>::new(),
        "no quoted name or old table is left in the schema"
    );
    drop(conn);

    let notes = SpaceId::from_bytes(&NOTES).unwrap();
    let (writer, snapshot) = start(path).wait().unwrap();
    let document = snapshot.open_document.expect("the notes are open");
    assert_eq!(document.space(), notes, "the fixture opens its notes");
    let code = document
        .iter()
        .map(|(block, _)| block)
        .find(|block| block.text().starts_with("fn main"))
        .unwrap();
    assert_eq!(
        code.kind(),
        BlockKind::Code(CodeLang::Plain),
        "an old code block is plain"
    );
    assert_eq!(
        document
            .strokes()
            .filter(|s| s.anchor().point().map(|p| p.block) == Some(code.id()))
            .count(),
        1,
        "its margin stroke still names it"
    );

    let hits = block_on(writer.search("main", 20)).unwrap();
    assert!(
        hits.iter().any(|hit| matches!(
            hit,
            Hit::Space { space, at: HitAt::Block(block), .. }
                if *space == notes && *block == code.id()
        )),
        "the search finds the word in the code block: {hits:?}"
    );
}

#[test]
fn a_language_only_goes_on_code() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    migrated_v9(&path);
    let conn = Connection::open(&path).unwrap();
    let insert = |n: u8, kind: &str, lang: Option<&str>| {
        let mut id = [0xf0u8; 16];
        id[15] = n;
        conn.execute(
            "INSERT INTO block (id, space, ord, kind, lang, done, text, marks)
             VALUES (?1, ?2, ?1, ?3, ?4, 0, 'x', '')",
            rusqlite::params![id, NOTES, kind, lang],
        )
        .map_err(|e| e.to_string())
    };

    assert!(insert(1, "code", None).is_err(), "code needs a language");
    assert!(
        insert(2, "card", Some("rust")).is_err(),
        "a card takes none"
    );
    assert!(insert(3, "p", Some("plain")).is_err(), "nor a paragraph");
    assert_eq!(insert(4, "card", None), Ok(1), "a card is a kind");
    assert_eq!(insert(5, "code", Some("rust")), Ok(1), "code with a key");
}

#[test]
fn an_unknown_language_or_kind_is_corrupt() {
    for (kind, lang, why) in [
        ("code", Some("cobol"), "an unknown language"),
        ("quiz", None, "an unknown kind"),
        ("p", Some("rust"), "a language off code"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("flumen.db");
        migrated_v9(&path);
        let conn = Connection::open(&path).unwrap();
        conn.pragma_update(None, "ignore_check_constraints", "ON")
            .unwrap();
        conn.execute(
            "INSERT INTO block (id, space, ord, kind, lang, done, text, marks)
             VALUES (X'000000000000000000000000000000b9', ?1, X'f0', ?2, ?3, 0, 'x', '')",
            rusqlite::params![NOTES, kind, lang],
        )
        .unwrap();
        drop(conn);

        // The open Space's bad row doesn't stop the launch: its document
        // isn't loaded then, and loading it says why it can't.
        let (writer, snapshot) = start(path).wait().unwrap();
        let notes = SpaceId::from_bytes(&NOTES).unwrap();
        assert_eq!(snapshot.ui.open_space(), Some(notes));
        assert!(snapshot.open_document.is_none(), "{why}");
        let loaded = block_on(writer.load_document(notes, Layout::Pages));
        assert!(
            matches!(
                &loaded,
                Err(LoadError::Corrupt { reason }) if reason.contains("unknown kind")
            ),
            "{why} in the open Space is corrupt: {loaded:?}"
        );
    }
}
