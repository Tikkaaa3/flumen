use rusqlite::{Connection, TransactionBehavior};

use crate::OpenError;
use crate::open::sql_error;

/// Append only. Version `N` means the first `N` entries have run. The
/// version lives in `PRAGMA user_version`.
pub(crate) const MIGRATIONS: &[&str] = &[
    include_str!("../migrations/0001_init.sql"),
    include_str!("../migrations/0002_blocks.sql"),
    include_str!("../migrations/0003_strokes.sql"),
];

/// Brings the file up to `migrations.len()`. Each step commits together with
/// its new version, so a crash mid-step leaves the previous version intact.
pub(crate) fn migrate(conn: &mut Connection, migrations: &[&str]) -> Result<(), OpenError> {
    let found: u32 = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(sql_error)?;
    let supported = migrations.len() as u32;
    if found > supported {
        return Err(OpenError::TooNew { found, supported });
    }
    if found == 0 {
        let objects: i64 = conn
            .query_row("SELECT count(*) FROM sqlite_schema", [], |row| row.get(0))
            .map_err(sql_error)?;
        if objects > 0 {
            return Err(OpenError::Corrupt {
                reason: "the file has tables but no schema version".into(),
            });
        }
    }
    for (index, sql) in migrations.iter().enumerate().skip(found as usize) {
        let version = index as u32 + 1;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql_error)?;
        tx.execute_batch(sql).map_err(sql_error)?;
        tx.pragma_update(None, "user_version", version)
            .map_err(sql_error)?;
        tx.commit().map_err(sql_error)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use focus_model::{
        BlockKind, Document, HeadingLevel, InkAnchor, InkColor, InkWidth, Layout, Lifecycle, Mark,
        MarkSpan, Page, Snapshot, Space, SpaceId, Timestamp, Title, UiState,
    };

    use super::*;

    type Schema = Vec<(String, String, Option<String>)>;

    fn schema(conn: &Connection) -> Schema {
        let mut stmt = conn
            .prepare("SELECT type, name, sql FROM sqlite_schema ORDER BY type, name")
            .unwrap();
        stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }

    fn user_version(path: &Path) -> u32 {
        Connection::open(path)
            .unwrap()
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap()
    }

    fn fixture_path(version: usize) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("fixtures")
            .join(format!("v{version}.sql"))
    }

    fn id(last: u8) -> SpaceId {
        let mut bytes = [0u8; 16];
        bytes[0] = 0x01;
        bytes[1] = 0x90;
        bytes[15] = last;
        SpaceId::from_bytes(&bytes).unwrap()
    }

    fn space(
        id: SpaceId,
        layout: Layout,
        title: Option<&str>,
        lifecycle: Lifecycle,
        created: i64,
        updated: i64,
    ) -> Space {
        Space::from_stored(
            id,
            layout,
            title.map(|t| Title::parse(t).unwrap()),
            lifecycle,
            Timestamp::from_millis(created),
            Timestamp::from_millis(updated),
        )
        .unwrap()
    }

    fn fixture_spaces() -> Vec<Space> {
        vec![
            space(
                id(0x0a),
                Layout::Pages,
                Some("Café notes ✓"),
                Lifecycle::Active,
                1000,
                2000,
            ),
            space(
                id(0x0b),
                Layout::Canvas,
                None,
                Lifecycle::Trashed {
                    at: Timestamp::from_millis(3000),
                },
                1500,
                3000,
            ),
        ]
    }

    /// What each fixture holds once it is opened.
    type DocumentRows = Vec<(BlockKind, String, Vec<MarkSpan>)>;

    fn document_rows(document: &Document) -> DocumentRows {
        document
            .iter()
            .map(|(b, _)| (b.kind(), b.text().to_owned(), b.marks().spans()))
            .collect()
    }

    fn span(mark: Mark, start: u32, end: u32) -> MarkSpan {
        MarkSpan { start, end, mark }
    }

    /// Each stroke as the index of its block, its anchor kind and offset,
    /// width, colour, seq, and points.
    type StrokeRows = Vec<(
        usize,
        &'static str,
        u32,
        InkWidth,
        InkColor,
        u64,
        Vec<[f32; 2]>,
    )>;

    fn stroke_rows(document: &Document) -> StrokeRows {
        let mut strokes: Vec<_> = document.strokes().collect();
        strokes.sort_by_key(|s| s.seq());
        strokes
            .into_iter()
            .map(|s| {
                let (kind, at) = match s.anchor() {
                    InkAnchor::Text { at, .. } => ("text", at),
                    InkAnchor::Margin { at, .. } => ("margin", at),
                };
                let block = document.index_of(s.anchor().point().block).unwrap();
                (
                    block,
                    kind,
                    at,
                    s.width(),
                    s.color(),
                    s.seq(),
                    s.points().to_vec(),
                )
            })
            .collect()
    }

    fn expected_strokes(version: usize) -> StrokeRows {
        match version {
            0..=2 => vec![],
            3 => vec![
                (
                    1,
                    "text",
                    11,
                    InkWidth::Bold,
                    InkColor::Red,
                    0,
                    vec![[1.5, -2.0], [10.0, 4.25]],
                ),
                (
                    3,
                    "margin",
                    0,
                    InkWidth::Fine,
                    InkColor::Ink,
                    1,
                    vec![[-30.0, 0.5]],
                ),
            ],
            _ => panic!("add the expected strokes for fixture v{version}"),
        }
    }

    /// The open document each fixture loads at startup.
    fn expected_document(version: usize) -> Option<DocumentRows> {
        match version {
            0 => None,
            1 => Some(vec![(BlockKind::Paragraph, String::new(), vec![])]),
            2 | 3 => Some(vec![
                (
                    BlockKind::Heading(HeadingLevel::One),
                    "Café notes".into(),
                    vec![span(Mark::Italic, 0, 5)],
                ),
                (
                    BlockKind::Paragraph,
                    "Bold, then 漢字 😀".into(),
                    vec![span(Mark::Bold, 0, 4), span(Mark::Code, 11, 17)],
                ),
                (BlockKind::Check { done: true }, "Buy milk".into(), vec![]),
                (
                    BlockKind::Code,
                    "fn main() {
}"
                    .into(),
                    vec![],
                ),
            ]),
            _ => panic!("add the expected document for fixture v{version}"),
        }
    }

    /// What each fixture holds once it is opened, apart from its document.
    fn expected(version: usize) -> Snapshot {
        match version {
            0 => Snapshot {
                spaces: vec![],
                ui: UiState::new(Page::Spaces, None),
                open_document: None,
            },
            1 => Snapshot {
                spaces: fixture_spaces(),
                ui: UiState::new(Page::Tasks, Some(id(0x0a))),
                open_document: None,
            },
            2 | 3 => Snapshot {
                spaces: fixture_spaces(),
                ui: UiState::new(Page::Spaces, Some(id(0x0a))),
                open_document: None,
            },
            _ => panic!("add the expected snapshot for fixture v{version}"),
        }
    }

    #[test]
    fn every_version_has_one_fixture() {
        let mut found: Vec<String> =
            std::fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures"))
                .unwrap()
                .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                .collect();
        found.sort();
        let wanted: Vec<String> = (1..=MIGRATIONS.len())
            .map(|v| format!("v{v}.sql"))
            .collect();
        assert_eq!(
            found, wanted,
            "fixtures/ holds exactly v1 to the latest version"
        );
    }

    #[test]
    fn every_version_opens_and_upgrades() {
        for version in 0..=MIGRATIONS.len() {
            let dir = tempfile::tempdir().unwrap();
            let built = dir.path().join("built.db");
            let frozen = dir.path().join("focus.db");

            let mut conn = Connection::open(&built).unwrap();
            migrate(&mut conn, &MIGRATIONS[..version]).unwrap();
            let fixture = Connection::open(&frozen).unwrap();
            if version > 0 {
                fixture
                    .execute_batch(&std::fs::read_to_string(fixture_path(version)).unwrap())
                    .unwrap();
            }
            assert_eq!(
                schema(&fixture),
                schema(&conn),
                "fixture v{version} matches the schema MIGRATIONS[..{version}] builds"
            );
            drop((conn, fixture));

            let (writer, mut snapshot) = crate::start(frozen.clone()).wait().unwrap();
            drop(writer);
            snapshot.spaces.sort_by_key(Space::id);
            let document = snapshot.open_document.take();

            assert_eq!(
                document.as_ref().map(document_rows),
                expected_document(version),
                "fixture v{version} loads its open document"
            );
            assert_eq!(
                document.as_ref().map(stroke_rows).unwrap_or_default(),
                expected_strokes(version),
                "fixture v{version} loads its strokes"
            );

            assert_eq!(
                snapshot,
                expected(version),
                "fixture v{version} loads its rows"
            );
            assert_eq!(
                user_version(&frozen),
                MIGRATIONS.len() as u32,
                "fixture v{version} is upgraded to the latest version"
            );
        }
    }

    #[test]
    fn a_newer_file_is_left_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("focus.db");
        let conn = Connection::open(&path).unwrap();
        conn.pragma_update(None, "journal_mode", "WAL").unwrap();
        conn.execute_batch("CREATE TABLE from_the_future (x); PRAGMA user_version = 99;")
            .unwrap();
        drop(conn);
        let before = std::fs::read(&path).unwrap();

        let result = crate::start(path.clone()).wait().map(|_| ());

        assert_eq!(
            result,
            Err(OpenError::TooNew {
                found: 99,
                supported: 3
            }),
            "a newer version is refused"
        );
        assert_eq!(
            std::fs::read(&path).unwrap(),
            before,
            "the file bytes are unchanged"
        );
    }

    #[test]
    fn an_unversioned_file_with_tables_is_corrupt() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("focus.db");
        Connection::open(&path)
            .unwrap()
            .execute_batch("CREATE TABLE notes (x);")
            .unwrap();

        let result = crate::start(path).wait().map(|_| ());

        assert_eq!(
            result,
            Err(OpenError::Corrupt {
                reason: "the file has tables but no schema version".into()
            }),
            "version 0 with tables is not a blank install"
        );
    }

    #[test]
    fn a_failing_step_keeps_the_previous_version() {
        let dir = tempfile::tempdir().unwrap();
        let mut conn = Connection::open(dir.path().join("focus.db")).unwrap();
        migrate(&mut conn, &MIGRATIONS[..1]).unwrap();
        let before = schema(&conn);

        let result = migrate(
            &mut conn,
            &[
                MIGRATIONS[0],
                "CREATE TABLE extra (x INTEGER) STRICT; SELECT missing FROM nowhere;",
            ],
        );

        assert!(
            matches!(result, Err(OpenError::Corrupt { ref reason }) if reason.contains("no such table: nowhere")),
            "the failure names the bad statement, got {result:?}"
        );
        let version: u32 = conn
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(version, 1, "the version stays at 1");
        assert_eq!(
            schema(&conn),
            before,
            "the half-run step left no table behind"
        );
    }
}
