use rusqlite::{Connection, TransactionBehavior};

use crate::OpenError;
use crate::open::sql_error;

/// Append only. Version `N` means the first `N` entries have run. The
/// version lives in `PRAGMA user_version`.
pub(crate) const MIGRATIONS: &[&str] = &[
    include_str!("../migrations/0001_init.sql"),
    include_str!("../migrations/0002_blocks.sql"),
    include_str!("../migrations/0003_strokes.sql"),
    include_str!("../migrations/0004_canvas.sql"),
    include_str!("../migrations/0005_tasks.sql"),
    include_str!("../migrations/0006_inbox.sql"),
    include_str!("../migrations/0007_companion.sql"),
    include_str!("../migrations/0008_tags.sql"),
    include_str!("../migrations/0009_search.sql"),
    include_str!("../migrations/0010_cards.sql"),
    include_str!("../migrations/0011_images.sql"),
    include_str!("../migrations/0012_notes.sql"),
    include_str!("../migrations/0013_connections.sql"),
    include_str!("../migrations/0014_repeats.sql"),
    include_str!("../migrations/0015_sessions.sql"),
    include_str!("../migrations/0016_drawing.sql"),
    include_str!("../migrations/0017_pdfs.sql"),
    include_str!("../migrations/0018_calendars.sql"),
    include_str!("../migrations/0019_pdf_marks.sql"),
    include_str!("../migrations/0020_reminders.sql"),
    include_str!("../migrations/0021_due_reminders.sql"),
    include_str!("../migrations/0022_card_schedule.sql"),
    include_str!("../migrations/0023_one_paint_order.sql"),
    include_str!("../migrations/0024_image_alt.sql"),
    include_str!("../migrations/0025_card_study.sql"),
    include_str!("../migrations/0026_card_color.sql"),
    include_str!("../migrations/0027_canvas_style.sql"),
    include_str!("../migrations/0028_locked.sql"),
    include_str!("../migrations/0029_move_reminder.sql"),
    include_str!("../migrations/0030_board.sql"),
    include_str!("../migrations/0031_card_details.sql"),
    include_str!("../migrations/0032_folders.sql"),
    include_str!("../migrations/0033_move_sound.sql"),
    include_str!("../migrations/0034_line_bend.sql"),
    include_str!("../migrations/0035_box_text.sql"),
    include_str!("../migrations/0036_richer_pages.sql"),
    include_str!("../migrations/0037_note_links.sql"),
    include_str!("../migrations/0038_note_history.sql"),
    include_str!("../migrations/0039_local_ai.sql"),
    include_str!("../migrations/0040_canvas_blocks.sql"),
    include_str!("../migrations/0041_inbox_to_notes.sql"),
    include_str!("../migrations/0042_exact_border.sql"),
    include_str!("../migrations/0043_box_width.sql"),
    include_str!("../migrations/0044_cover.sql"),
    include_str!("../migrations/0045_card_grade.sql"),
    include_str!("../migrations/0046_playlist.sql"),
];

/// Rust that runs in a migration's transaction just before its SQL, for a step
/// SQL alone can't plan. Frozen with its migration, as the SQL is.
fn before_sql(version: u32) -> Option<fn(&Connection) -> rusqlite::Result<()>> {
    match version {
        41 => Some(crate::inbox_split::plan),
        _ => None,
    }
}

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
        if let Some(plan) = before_sql(version) {
            plan(&tx).map_err(sql_error)?;
        }
        tx.execute_batch(sql).map_err(sql_error)?;
        tx.pragma_update(None, "user_version", version)
            .map_err(sql_error)?;
        tx.commit().map_err(sql_error)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::num::NonZeroU32;
    use std::path::{Path, PathBuf};

    use flumen_model::{
        BlockKind, CodeLang, Companion, Day, Document, Ending, FocusSession, HeadingLevel,
        IconOffset, IconPlace, Image, ImageFit, ImageHash, ImageWidth, InkAnchor, InkColor,
        InkWidth, Interval, Layout, Lifecycle, Line, Link, LinkFrom, Mark, MarkSpan, Mode,
        MonitorKey, Page, Picks, PixelSize, Prefs, Snapshot, Space, SpaceId, State, Tag, TagName,
        Task, TasksView, Timer, Timestamp, Title, UiState,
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
            None,
            false,
            BTreeSet::new(),
        )
        .unwrap()
        // Migration 12 has every untitled note follow its first line.
        .with_auto_title(title.is_none())
    }

    fn opened(space: Space, at: i64) -> Space {
        Space::from_stored(
            space.id(),
            space.layout(),
            space.title().cloned(),
            space.lifecycle(),
            space.created_at(),
            space.updated_at(),
            Some(Timestamp::from_millis(at)),
            space.is_favorite(),
            space.tags().clone(),
        )
        .unwrap()
        .with_auto_title(space.auto_title())
    }

    /// The Inbox as migration 6 inserts it, last changed at `updated`.
    fn inbox(updated: i64) -> Space {
        space(
            SpaceId::INBOX,
            Layout::Pages,
            None,
            Lifecycle::Active,
            0,
            updated,
        )
    }

    /// The fixtures' two Spaces. The Inbox sorts after them.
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

    /// What each fixture holds once it is opened: each block's kind, text,
    /// marks, and the time its text began.
    type DocumentRows = Vec<(BlockKind, String, Vec<MarkSpan>, Option<i64>)>;

    fn document_rows(document: &Document) -> DocumentRows {
        document
            .iter()
            .map(|(b, _)| {
                (
                    b.kind(),
                    b.text().to_owned(),
                    b.marks().spans(),
                    b.created_at().map(Timestamp::as_millis),
                )
            })
            .collect()
    }

    fn span(mark: Mark, start: u32, end: u32) -> MarkSpan {
        MarkSpan { start, end, mark }
    }

    const PAGES_IMAGE: &str = "919297fff5c8b79844d4e888db05983b1dba339fb4485112b6dbd65fa4e18223";

    fn image(hash: &str, w: u32, h: u32, width: Option<u16>) -> BlockKind {
        BlockKind::Image {
            image: Image {
                hash: ImageHash::parse(hash).unwrap(),
                size: PixelSize {
                    width: NonZeroU32::new(w).unwrap(),
                    height: NonZeroU32::new(h).unwrap(),
                },
            },
            fit: match width {
                None => ImageFit::Box,
                Some(units) => ImageFit::Own(ImageWidth::from_stored(units).unwrap()),
            },
        }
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
                let (kind, block, at) = match s.anchor() {
                    InkAnchor::Text { block, at } => ("text", block, at),
                    InkAnchor::Margin { block, at } => ("margin", block, at),
                    InkAnchor::Canvas { .. } => unreachable!("every fixture opens a Pages Space"),
                };
                let block = document.index_of(block).unwrap();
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
            11..=46 => {
                let mut rows = expected_strokes(10);
                rows.push((
                    4,
                    "text",
                    0,
                    InkWidth::Medium,
                    InkColor::Red,
                    2,
                    vec![[0.5, 0.25], [100.0, 50.0]],
                ));
                rows
            }
            3..=10 => vec![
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
    /// Every block was stored before migration 6 gave blocks a time, so
    /// each loads with none.
    fn expected_document(version: usize) -> Option<DocumentRows> {
        match version {
            0 => None,
            1 => Some(vec![(BlockKind::Paragraph, String::new(), vec![], None)]),
            2..=9 => Some(vec![
                (
                    BlockKind::Heading(HeadingLevel::One),
                    "Café notes".into(),
                    vec![span(Mark::Italic, 0, 5)],
                    None,
                ),
                (
                    BlockKind::Paragraph,
                    "Bold, then 漢字 😀".into(),
                    vec![span(Mark::Bold, 0, 4), span(Mark::Code, 11, 17)],
                    None,
                ),
                (
                    BlockKind::Check { done: true },
                    "Buy milk".into(),
                    vec![],
                    None,
                ),
                (
                    BlockKind::Code(CodeLang::Plain),
                    "fn main() {
}"
                    .into(),
                    vec![],
                    None,
                ),
            ]),
            10 => {
                let mut rows = expected_document(9).unwrap();
                rows.push((
                    BlockKind::Card,
                    "Capital of France?\nParis".into(),
                    vec![span(Mark::Bold, 10, 24)],
                    None,
                ));
                rows.push((
                    BlockKind::Code(CodeLang::Rust),
                    "let answer = 42;".into(),
                    vec![],
                    None,
                ));
                Some(rows)
            }
            11..=46 => {
                let mut rows = expected_document(10).unwrap();
                rows.insert(
                    4,
                    (
                        image(PAGES_IMAGE, 1920, 1080, Some(642)),
                        String::new(),
                        vec![],
                        None,
                    ),
                );
                Some(rows)
            }
            _ => panic!("add the expected document for fixture v{version}"),
        }
    }

    /// The Inbox's blocks each fixture loads at startup. Migration 41 moves
    /// every capture out, so each loads empty.
    fn expected_inbox(version: usize) -> DocumentRows {
        match version {
            0..=46 => vec![(BlockKind::Paragraph, String::new(), vec![], None)],
            _ => panic!("add the expected Inbox for fixture v{version}"),
        }
    }

    /// The scratch notes migration 41 makes of a fixture's Inbox, with the
    /// blocks each holds: from v6 on, its three captures and the capture
    /// box's draft. The line from before blocks had a time keeps none, and
    /// its note takes the Inbox's last change.
    fn expected_notes(version: usize) -> Vec<(SpaceId, &'static str, i64, DocumentRows)> {
        if version < 6 {
            return vec![];
        }
        let draft = SpaceId::from_bytes(&crate::inbox_split::DRAFT_NOTE).unwrap();
        vec![
            (
                row(0xb2, 0x01),
                "Call the plumber",
                4000,
                vec![(
                    BlockKind::Paragraph,
                    "Call the plumber".into(),
                    vec![],
                    Some(4000),
                )],
            ),
            (
                row(0xb2, 0x02),
                "Ideas for the talk",
                4500,
                vec![
                    (
                        BlockKind::Paragraph,
                        "Ideas for the talk".into(),
                        vec![],
                        Some(4500),
                    ),
                    (
                        BlockKind::Bulleted,
                        "start with the demo".into(),
                        vec![span(Mark::Bold, 11, 19)],
                        Some(4500),
                    ),
                ],
            ),
            (
                row(0xb2, 0x04),
                "an older line",
                5000,
                vec![(
                    BlockKind::Check { done: false },
                    "an older line".into(),
                    vec![],
                    None,
                )],
            ),
            (
                draft,
                "half a thought",
                5000,
                vec![
                    (
                        BlockKind::Paragraph,
                        "half a thought".into(),
                        vec![],
                        Some(5000),
                    ),
                    (
                        BlockKind::Paragraph,
                        "on two lines".into(),
                        vec![],
                        Some(5000),
                    ),
                ],
            ),
        ]
    }

    /// `snapshot` with what migration 41 adds to a fixture: its scratch
    /// notes, the scratch tag they carry, and the draft cleared.
    fn emptied_inbox(mut snapshot: Snapshot, version: usize) -> Snapshot {
        let notes = expected_notes(version);
        if notes.is_empty() {
            return snapshot;
        }
        let scratch: flumen_model::TagId =
            flumen_model::Id::from_bytes(&crate::inbox_split::SCRATCH_TAG).unwrap();
        for (id, title, at, _) in notes {
            snapshot.spaces.push(
                Space::from_stored(
                    id,
                    Layout::Pages,
                    Some(Title::parse(title).unwrap()),
                    Lifecycle::Active,
                    t(at),
                    t(at),
                    None,
                    false,
                    BTreeSet::from([scratch]),
                )
                .unwrap()
                .with_auto_title(true),
            );
        }
        snapshot.spaces.sort_by_key(Space::id);
        snapshot.tags.push(Tag::from_stored(
            scratch,
            TagName::parse("scratch").unwrap(),
            t(4000),
        ));
        snapshot.capture_draft = String::new();
        snapshot
    }

    /// The id of row `n` of the kind whose fixture ids end in `kind`, such
    /// as `0xe0` for tasks.
    fn row<K>(kind: u8, n: u8) -> flumen_model::Id<K> {
        let mut bytes = [0u8; 16];
        bytes[0] = 0x01;
        bytes[1] = 0x90;
        bytes[14] = kind;
        bytes[15] = n;
        flumen_model::Id::from_bytes(&bytes).unwrap()
    }

    fn t(millis: i64) -> Timestamp {
        Timestamp::from_millis(millis)
    }

    type TaskRow<'a> = (
        u8,
        &'a str,
        Option<i64>,
        Option<Day>,
        Option<Line>,
        [i64; 2],
        Option<i64>,
    );

    /// The tasks, sessions, links, timer, and prefs fixtures v5 and v6 hold.
    fn fixture_v5(snapshot: Snapshot) -> Snapshot {
        let task = |(n, title, done, due, line, [created, updated], deleted): TaskRow| {
            Task::from_stored(
                row(0xe0, n),
                title.into(),
                done.map(t),
                due,
                line,
                t(created),
                t(updated),
                deleted.map(t),
            )
            .unwrap()
        };
        let session = |n, mode, task: Option<u8>, started, ended: Option<(i64, Ending)>, worked| {
            FocusSession::from_stored(
                row(0xf0, n),
                mode,
                task.map(|n| row(0xe0, n)),
                t(started),
                ended.map(|(at, ending)| (t(at), ending)),
                worked,
            )
            .unwrap()
        };
        let link = |n, from, space| Link::from_stored(row(0xa0, n), from, id(space));
        let milk = Line::new(id(0x0a), row(0xb0, 0x03), true);
        let note = Line::new(id(0x0b), row(0xb1, 0x01), false);
        let due = Day::from_civil(2026, 11, 9);
        Snapshot {
            ui: snapshot.ui.with_tasks_view(TasksView::Today),
            tasks: vec![
                task((
                    1,
                    "Buy milk",
                    Some(2500),
                    None,
                    Some(milk),
                    [2400, 2500],
                    None,
                )),
                task((2, "Call the bank", None, due, None, [2600, 2600], None)),
                task((3, "Old idea", None, None, None, [2700, 2800], Some(2800))),
                task((4, "Canvas note", None, None, Some(note), [2900, 2900], None)),
            ],
            sessions: vec![
                session(
                    1,
                    Mode::Pomodoro,
                    Some(2),
                    3000,
                    Some((1_503_000, Ending::Completed)),
                    1_500_000,
                ),
                session(
                    2,
                    Mode::Stopwatch,
                    None,
                    2_000_000,
                    Some((2_090_000, Ending::Stopped)),
                    90_000,
                ),
                session(3, Mode::Pomodoro, Some(1), 3_000_000, None, 60_000),
            ],
            links: vec![
                link(1, LinkFrom::Task(row(0xe0, 1)), 0x0a),
                link(2, LinkFrom::Task(row(0xe0, 2)), 0x0a),
                link(3, LinkFrom::Task(row(0xe0, 2)), 0x0b),
                link(4, LinkFrom::Session(row(0xf0, 1)), 0x0a),
                link(5, LinkFrom::Session(row(0xf0, 3)), 0x0a),
            ],
            timer: Timer::from_stored(
                State::Paused {
                    interval: Interval::Focus(row(0xf0, 3)),
                    banked_ms: 60_000,
                    length_ms: Some(1_500_000),
                },
                Mode::Pomodoro,
                Picks::new(Some(row(0xe0, 1)), [id(0x0a)].into()),
                1,
                t(3_100_000),
            )
            .unwrap(),
            prefs: Prefs::new(30, 5, 20, 3, 15, false, true).unwrap(),
            ..snapshot
        }
    }

    /// What each fixture holds once it is opened, apart from its document.
    fn expected(version: usize) -> Snapshot {
        let rows = |page, open, inbox_updated| Snapshot {
            spaces: fixture_spaces()
                .into_iter()
                .chain([inbox(inbox_updated)])
                .collect(),
            ui: UiState::new(page, open),
            ..Snapshot::default()
        };
        match version {
            // A file with no Space of its own opens on Home, which now reads as the tabs.
            0 => Snapshot {
                spaces: vec![inbox(0)],
                ui: UiState::new(Page::Spaces, None),
                ..Snapshot::default()
            },
            1 => rows(Page::Tasks, Some(id(0x0a)), 0),
            2..=4 => rows(Page::Spaces, Some(id(0x0a)), 0),
            5 => fixture_v5(rows(Page::Tasks, Some(id(0x0a)), 0)),
            6 => {
                let mut snapshot = fixture_v5(rows(Page::Tasks, Some(id(0x0a)), 5000));
                snapshot.spaces[0] = opened(snapshot.spaces[0].clone(), 2100);
                snapshot.capture_draft = "half a thought\non two lines".into();
                snapshot
            }
            7 => {
                let place = |monitor: &str, x, y, at| {
                    IconPlace::from_stored(
                        MonitorKey::new(monitor).unwrap(),
                        IconOffset::new(x, y).unwrap(),
                        t(at),
                    )
                };
                Snapshot {
                    companion: Companion::from_stored(false, false, "Ctrl+Shift+K").unwrap(),
                    icon_places: vec![
                        place(r"\\.\DISPLAY1", 120, 840, 6000),
                        place(r"\\.\DISPLAY2", 1500, 20, 7000),
                    ],
                    ..expected(6)
                }
            }
            12..=13 => {
                let mut snapshot = expected(11);
                snapshot.tags[1] = snapshot.tags[1]
                    .clone()
                    .with_color(Some(flumen_model::TagColor::Teal));
                snapshot
            }
            // Migration 9 adds the search indexes and no rows, and migrations 10
            // and 11 none.
            8..=11 => {
                let mut snapshot = expected(7);
                let starred = |space: &Space, tags: &[u8]| {
                    Space::from_stored(
                        space.id(),
                        space.layout(),
                        space.title().cloned(),
                        space.lifecycle(),
                        space.created_at(),
                        space.updated_at(),
                        space.opened_at(),
                        true,
                        tags.iter().map(|n| row(0x70, *n)).collect(),
                    )
                    .unwrap()
                    .with_auto_title(space.auto_title())
                };
                snapshot.spaces[0] = starred(&snapshot.spaces[0], &[1, 2]);
                snapshot.spaces[1] = starred(&snapshot.spaces[1], &[1]);
                let tag = |n, text, at| {
                    Tag::from_stored(row(0x70, n), TagName::parse(text).unwrap(), t(at))
                };
                snapshot.tags = vec![tag(1, "Work", 8000), tag(2, "Études", 8100)];
                snapshot
            }
            14 => {
                let mut snapshot = expected(13);
                let rule = flumen_model::Repeat::from_stored("FREQ=WEEKLY;BYDAY=MO", "due");
                snapshot.tasks[1] = snapshot.tasks[1]
                    .clone()
                    .with_estimate(flumen_model::Estimate::from_minutes(40))
                    .with_repeat(rule);
                snapshot.completions = vec![flumen_model::Completion::from_stored(
                    row(0xc0, 1),
                    row(0xe0, 2),
                    t(9000),
                    Day::from_days(20759),
                    Day::from_days(20759),
                )];
                snapshot
            }
            // Migration 15 moves each session's task and the timer's pick to
            // their own tables, and nothing reads differently.
            15 => expected(14),
            // Migration 16 adds drawing columns and tables, and no rows.
            16 => expected(15),
            // Migration 17 adds the PDF tables, and no rows.
            17 => expected(16),
            // Migration 18 adds calendars.
            18 => {
                use flumen_model::{
                    Calendar, CalendarEntry, CalendarSource, EventState, GoogleAccount, Synced,
                    TaskEvent,
                };
                let mut snapshot = expected(17);
                snapshot.calendars = vec![
                    Calendar {
                        id: row(0xca, 1),
                        source: CalendarSource::Ics {
                            url: "https://example.com/team.ics".into(),
                        },
                        name: "Team".into(),
                        shown: true,
                        tasks: false,
                        token: Some("\"etag-1\"".into()),
                        read_at: Some(t(9500)),
                        created_at: t(9400),
                    },
                    Calendar {
                        id: row(0xca, 2),
                        source: CalendarSource::Google {
                            id: "focus-cal@group.calendar.google.com".into(),
                        },
                        name: "Focus".into(),
                        shown: true,
                        tasks: true,
                        token: Some("sync-1".into()),
                        read_at: Some(t(9600)),
                        created_at: t(9450),
                    },
                ];
                snapshot.calendar_entries = vec![CalendarEntry {
                    calendar: row(0xca, 1),
                    key: String::new(),
                    body: "BEGIN:VCALENDAR\nEND:VCALENDAR\n".into(),
                }];
                snapshot.task_events = vec![TaskEvent {
                    task: row(0xe0, 2),
                    event: "focus0190000000000000000000000000e002".into(),
                    state: EventState::Synced,
                    synced: Synced {
                        title: "Call the bank".into(),
                        due: Day::from_days(20766),
                        done: false,
                        rule: Some("FREQ=WEEKLY;BYDAY=MO".into()),
                    },
                    remote_at: t(9700),
                }];
                snapshot.google = Some(GoogleAccount {
                    email: "me@example.com".into(),
                });
                snapshot
            }
            // Migration 19 adds the PDF marks tables, and no rows.
            19 => expected(18),
            // Migration 20 adds task reminders and reminder preferences.
            20 => {
                let mut snapshot = expected(19);
                snapshot.tasks[1] = snapshot.tasks[1]
                    .clone()
                    .with_reminder(Some(flumen_model::Reminder::at(t(20_000))), Some(t(20_050)));
                snapshot.prefs = snapshot
                    .prefs
                    .with_reminder_mode(flumen_model::ReminderMode::Chime)
                    .with_hold_reminders_in_focus(false);
                snapshot
            }
            // Migration 21 adds due-anchored task reminders.
            21 => {
                let mut snapshot = expected(20);
                snapshot.tasks[1] = snapshot.tasks[1]
                    .clone()
                    .with_reminder(flumen_model::Reminder::on_due(0, 9, 0), Some(t(20_050)));
                snapshot
            }
            // Migration 22 adds per-card FSRS scheduling state.
            22 => {
                let mut snapshot = expected(21);
                snapshot.card_schedules = vec![
                    flumen_model::CardSchedule::from_stored(
                        row(0xb0, 5),
                        id(0x0a),
                        0,
                        Day::from_days(20770),
                        Some(Day::from_days(20767)),
                        3.125,
                        7.25,
                        1,
                        0,
                    )
                    .unwrap(),
                ];
                snapshot
            }
            // Migration 23 renumbers the trashed canvas's strokes, which no
            // snapshot holds.
            23 => expected(22),
            // Migration 24 adds alt text to images, which no seeded image has.
            24 => expected(23),
            // Migration 26 adds card colours, which no seeded card has.
            26 => expected(25),
            // Migration 27 adds box backgrounds, gradients, and frames, which
            // no seeded note has.
            27 => expected(26),
            // Migration 28 adds locks, which no seeded object has.
            28 => expected(27),
            // Migration 29 adds the movement reminder, off in every
            // seeded database.
            29 => expected(28),
            // Migration 30 adds the board, which no seeded database has.
            30 => expected(29),
            // Migration 31 adds what a card holds, and no seeded task is a
            // card.
            31 => expected(30),
            // Migration 32 adds folders, and no seeded note is in one.
            32 => expected(31),
            // Migration 33 adds the movement reminder's sound, off in every
            // seeded database.
            33 => expected(32),
            // Migration 34 adds a line's bend, and no seeded note has a line.
            34 => expected(33),
            // Migration 35 adds the look of a box's text, and every box
            // keeps Pages' text.
            35 => expected(34),
            // Migration 36 adds list depth and quotes, which no seeded note has.
            36 => expected(35),
            // Migration 37 adds the index of links between notes, and no
            // seeded note links another.
            37 => expected(36),
            // Migration 38 adds note history, and no seeded note has a version.
            38 => expected(37),
            // Migration 39 shares folders with AI apps and names the app on
            // a version, and no seeded folder or version has either.
            39 => expected(38),
            // Migration 40 adds box frames and least heights, the new kinds
            // of block, and a note's other names and details, and no seeded
            // note has any but the default frame.
            40 => expected(39),
            // Migration 41 empties the Inbox, which `emptied_inbox` adds.
            41 => expected(40),
            // Migration 42 adds an exact border, and no seeded box has a
            // border.
            42 | 43 => expected(41),
            // Migration 44 adds a page's cover, and no seeded note has one.
            44 => expected(43),
            // Migration 45 adds a card's last grade, on one of the two seeded.
            45 => {
                let mut snapshot = expected(44);
                let schedule = &mut snapshot.card_schedules[1];
                *schedule = schedule.with_last_grade(Some(flumen_model::Grade::Hard));
                snapshot
            }
            // Migration 46 adds the playlist.
            46 => {
                let mut snapshot = expected(45);
                let link = flumen_model::Playlist::address("https://example.com/study");
                snapshot.playlist = flumen_model::Playlist::new(link, true);
                snapshot
            }
            // Migration 25 keys schedules by cloze, the old one becoming
            // cloze 0, and adds suspended cards.
            25 => {
                let mut snapshot = expected(24);
                snapshot.card_schedules.push(
                    flumen_model::CardSchedule::from_stored(
                        row(0xb0, 5),
                        id(0x0a),
                        2,
                        Day::from_days(20780),
                        Some(Day::from_days(20770)),
                        9.5,
                        5.5,
                        2,
                        1,
                    )
                    .unwrap(),
                );
                snapshot.card_suspended = vec![(id(0x0a), row(0xb0, 5))];
                snapshot
            }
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
        let mut wanted: Vec<String> = (1..=MIGRATIONS.len())
            .map(|v| format!("v{v}.sql"))
            .collect();
        wanted.sort();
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
            let frozen = dir.path().join("flumen.db");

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
            let inbox = snapshot.inbox_document.take().expect("the Inbox loads");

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
                (inbox.space(), document_rows(&inbox)),
                (SpaceId::INBOX, expected_inbox(version)),
                "fixture v{version} loads its Inbox beside the open document"
            );
            assert_eq!(
                inbox.captures(),
                0,
                "fixture v{version} keeps no capture in the Inbox"
            );
            assert_eq!(
                snapshot,
                emptied_inbox(expected(version), version),
                "fixture v{version} loads its rows"
            );
            let conn = Connection::open(&frozen).unwrap();
            for (id, title, _, rows) in expected_notes(version) {
                let note = crate::rows::load_document(&conn, id, Layout::Pages).unwrap();
                assert_eq!(
                    document_rows(&note),
                    rows,
                    "fixture v{version}: the note {title:?} holds its capture"
                );
            }
            drop(conn);
            assert_eq!(
                user_version(&frozen),
                MIGRATIONS.len() as u32,
                "fixture v{version} is upgraded to the latest version"
            );
        }
    }

    type StoredStroke = (
        Vec<u8>,
        Vec<u8>,
        Option<Vec<u8>>,
        String,
        Option<i64>,
        i64,
        Vec<u8>,
    );

    fn stored_strokes(conn: &Connection) -> Vec<StoredStroke> {
        conn.prepare("SELECT id, space, block, anchor, at, seq, points FROM stroke ORDER BY id")
            .unwrap()
            .query_map([], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                ))
            })
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }

    #[test]
    fn migration_4_rebuilds_the_stroke_table_keeping_every_stroke() {
        let dir = tempfile::tempdir().unwrap();
        let mut conn = Connection::open(dir.path().join("flumen.db")).unwrap();
        conn.pragma_update(None, "foreign_keys", "ON").unwrap();
        conn.execute_batch(&std::fs::read_to_string(fixture_path(3)).unwrap())
            .unwrap();
        let before = stored_strokes(&conn);

        migrate(&mut conn, MIGRATIONS).unwrap();

        assert_eq!(before.len(), 2, "fixture v3 holds two strokes");
        assert_eq!(
            stored_strokes(&conn),
            before,
            "every stroke row comes through the rebuild unchanged"
        );
        let origins: Vec<(Option<f64>, Option<f64>)> = conn
            .prepare("SELECT x, y FROM stroke")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(
            origins,
            vec![(None, None), (None, None)],
            "text and margin strokes have no canvas origin"
        );
        let problems: i64 = conn
            .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(problems, 0, "every stroke still names its block");
    }

    #[test]
    fn migration_4_keeps_boxes_in_their_space_and_canvas_strokes_off_blocks() {
        let dir = tempfile::tempdir().unwrap();
        let mut conn = Connection::open(dir.path().join("flumen.db")).unwrap();
        conn.pragma_update(None, "foreign_keys", "ON").unwrap();
        migrate(&mut conn, MIGRATIONS).unwrap();
        conn.execute_batch(
            "INSERT INTO space (id, layout, created_at, updated_at) VALUES
                 (X'000000000000000000000000000000a1', 'canvas', 1, 1),
                 (X'000000000000000000000000000000a2', 'canvas', 1, 1);
             INSERT INTO textbox (id, space, x, y, width, seq) VALUES
                 (X'000000000000000000000000000000d1', X'000000000000000000000000000000a1', 0, 0, 320, 0),
                 (X'000000000000000000000000000000d2', X'000000000000000000000000000000a1', 9, 9, 320, 1);
             INSERT INTO block (id, space, ord, kind, done, text, marks, textbox) VALUES
                 (X'000000000000000000000000000000b1', X'000000000000000000000000000000a1', X'80', 'p', 0, 'x', '',
                  X'000000000000000000000000000000d1');",
        )
        .unwrap();
        let fails = |sql: &str| conn.execute_batch(sql).unwrap_err().to_string();

        assert_eq!(
            fails(
                "INSERT INTO block (id, space, ord, kind, done, text, marks, textbox) VALUES
                     (X'000000000000000000000000000000b2', X'000000000000000000000000000000a2', X'80', 'p', 0, '', '',
                      X'000000000000000000000000000000d1')"
            ),
            "block.textbox belongs to another space",
            "a block can't join a box of another Space"
        );
        assert_eq!(
            fails(
                "UPDATE block SET textbox = X'000000000000000000000000000000d2'
                 WHERE id = X'000000000000000000000000000000b1'"
            ),
            "block.textbox is fixed at creation",
            "a block can't change box"
        );
        let canvas = |block: &str, at: &str, x: &str| {
            format!(
                "INSERT INTO stroke (id, space, block, anchor, at, x, y, width, color, seq, points) VALUES
                     (X'000000000000000000000000000000c1', X'000000000000000000000000000000a1', {block}, 'canvas',
                      {at}, {x}, 2.5, 'fine', 'ink', 0, X'0000000000000000')"
            )
        };
        let check = "CHECK constraint failed: CASE anchor\n        WHEN 'canvas' THEN block IS NULL AND at IS NULL AND x IS NOT NULL AND y IS NOT NULL\n        ELSE block IS NOT NULL AND at IS NOT NULL AND x IS NULL AND y IS NULL\n    END";
        assert_eq!(
            fails(&canvas("X'000000000000000000000000000000b1'", "0", "1.5")),
            check,
            "a canvas stroke names no block"
        );
        assert_eq!(
            fails(&canvas("NULL", "NULL", "NULL")),
            check,
            "a canvas stroke has an origin"
        );
        conn.execute_batch(&canvas("NULL", "NULL", "1.5")).unwrap();
        let origin: (f64, f64) = conn
            .query_row("SELECT x, y FROM stroke", [], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .unwrap();
        assert_eq!(origin, (1.5, 2.5), "a canvas stroke stores its origin");
    }

    #[test]
    fn fixture_v4_loads_its_canvas_with_boxes_ink_and_both_anchors() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("flumen.db");
        let mut conn = Connection::open(&path).unwrap();
        conn.execute_batch(&std::fs::read_to_string(fixture_path(4)).unwrap())
            .unwrap();
        migrate(&mut conn, MIGRATIONS).unwrap();
        drop(conn);

        let document =
            crate::rows::load_document(&Connection::open(&path).unwrap(), id(0x0b), Layout::Canvas)
                .unwrap();

        let boxes: Vec<([f32; 2], f32, u64)> = document
            .boxes()
            .map(|b| (b.origin(), b.width(), b.seq()))
            .collect();
        assert_eq!(
            boxes,
            vec![([-120.5, 40.0], 320.0, 0), ([600.0, -80.25], 200.0, 1)],
            "both boxes, field by field"
        );
        let blocks: Vec<(Option<u64>, BlockKind, &str)> = document
            .iter()
            .map(|(b, _)| {
                let seq = b
                    .textbox()
                    .and_then(|id| document.textbox(id))
                    .map(|t| t.seq());
                (seq, b.kind(), b.text())
            })
            .collect();
        assert_eq!(
            blocks,
            vec![
                (Some(0), BlockKind::Paragraph, "Canvas note"),
                (Some(0), BlockKind::Bulleted, "item"),
                (Some(1), BlockKind::Heading(HeadingLevel::Two), "Second box"),
            ],
            "each block in its box"
        );
        let ink: Vec<(InkAnchor, InkColor, Vec<[f32; 2]>)> = document
            .strokes()
            .map(|s| (s.anchor(), s.color(), s.points().to_vec()))
            .collect();
        let first = document.get(0).unwrap().id();
        assert_eq!(
            ink,
            vec![
                (
                    InkAnchor::Text {
                        block: first,
                        at: 7
                    },
                    InkColor::Blue,
                    vec![[2.0, 2.0]]
                ),
                (
                    InkAnchor::Canvas {
                        origin: [900.5, -12.0]
                    },
                    InkColor::Green,
                    vec![[0.0, 0.0], [3.5, -1.0]]
                ),
            ],
            "a text stroke and a canvas stroke"
        );
        assert_eq!(
            document.view().map(|v| (v.corner(), v.zoom())),
            Some(([-40.0, -40.0], 1.25)),
            "the saved view"
        );
    }

    #[test]
    fn migration_5_keeps_one_owner_per_line_one_open_session_and_one_link_per_pair() {
        let dir = tempfile::tempdir().unwrap();
        let mut conn = Connection::open(dir.path().join("flumen.db")).unwrap();
        migrate(&mut conn, MIGRATIONS).unwrap();
        let space = "X'000000000000000000000000000000a1'";
        let block = "X'000000000000000000000000000000b1'";
        conn.execute_batch(&format!(
            "INSERT INTO space (id, layout, created_at, updated_at) VALUES ({space}, 'pages', 1, 1);
             INSERT INTO task (id, title, line_space, line_block, joined, created_at, updated_at, deleted_at) VALUES
                 (X'000000000000000000000000000000e1', '', {space}, {block}, 1, 1, 1, NULL),
                 (X'000000000000000000000000000000e2', 'old', {space}, {block}, 0, 1, 2, 2);
             INSERT INTO session (id, mode, started_at, worked_ms) VALUES
                 (X'000000000000000000000000000000f1', 'stopwatch', 5, 0);
             INSERT INTO link (id, task, space) VALUES
                 (X'000000000000000000000000000000c1', X'000000000000000000000000000000e1', {space});
             INSERT INTO link (id, session, space) VALUES
                 (X'000000000000000000000000000000c2', X'000000000000000000000000000000f1', {space});"
        ))
        .unwrap();
        let fails = |sql: String| conn.execute_batch(&sql).unwrap_err().to_string();

        assert_eq!(
            fails(format!(
                "INSERT INTO task (id, title, line_space, line_block, joined, created_at, updated_at)
                 VALUES (X'000000000000000000000000000000e3', 'two', {space}, {block}, 0, 1, 1)"
            )),
            "UNIQUE constraint failed: task.line_block",
            "a second live owner of a line, beside a deleted one"
        );
        assert_eq!(
            fails(
                "INSERT INTO task (id, title, joined, created_at, updated_at)
                 VALUES (X'000000000000000000000000000000e3', ' ', 0, 1, 1)"
                    .into()
            ),
            "CHECK constraint failed: line_block IS NOT NULL OR length(trim(title)) > 0",
            "a blank title needs a line"
        );
        assert_eq!(
            fails(
                "INSERT INTO session (id, mode, started_at, worked_ms)
                 VALUES (X'000000000000000000000000000000f2', 'pomodoro', 6, 0)"
                    .into()
            ),
            "UNIQUE constraint failed: index 'session_one_open'",
            "a second open session"
        );
        assert_eq!(
            fails(format!(
                "INSERT INTO link (id, task, space)
                 VALUES (X'000000000000000000000000000000c3', X'000000000000000000000000000000e1', {space})"
            )),
            "UNIQUE constraint failed: link.task, link.space",
            "a task links a Space once"
        );
        conn.execute_batch(&format!(
            "INSERT INTO link (id, task, space) VALUES
                 (X'000000000000000000000000000000c4', X'000000000000000000000000000000e2', {space})"
        ))
        .unwrap();
        assert_eq!(
            fails(
                "UPDATE timer SET state = 'running', phase = 'focus', since = 5, length_ms = 10"
                    .into()
            ),
            "CHECK constraint failed: (session IS NOT NULL) = (state IN ('running', 'paused') AND phase = 'focus')",
            "a focus phase names its session"
        );
        assert_eq!(
            fails("UPDATE prefs SET long_every = 13".into()),
            "CHECK constraint failed: long_every BETWEEN 2 AND 12"
        );
        assert_eq!(
            fails("UPDATE ui_state SET tasks_view = 'inbox'".into()),
            "CHECK constraint failed: tasks_view IN ('today', 'upcoming', 'all')"
        );
        let defaults: (String, String, i64, i64, i64) = conn
            .query_row(
                "SELECT t.state, u.tasks_view, p.focus_min, p.sound, p.notify
                 FROM timer t, ui_state u, prefs p",
                [],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(
            defaults,
            ("idle".into(), "all".into(), 25, 1, 0),
            "the timer, the view, and the prefs start at their defaults"
        );
    }

    #[test]
    fn migration_6_adds_the_inbox_and_refuses_to_trash_rename_or_delete_it() {
        let dir = tempfile::tempdir().unwrap();
        let mut conn = Connection::open(dir.path().join("flumen.db")).unwrap();
        migrate(&mut conn, MIGRATIONS).unwrap();
        let inbox = "X'494e424f580070008000000000000001'";
        let other = "X'000000000000000000000000000000a1'";
        type Row = (Vec<u8>, String, Option<String>, i64, i64, Option<i64>);
        let spaces = |conn: &Connection| -> Vec<Row> {
            conn.prepare(
                "SELECT id, layout, title, created_at, updated_at, trashed_at FROM space ORDER BY id",
            )
            .unwrap()
            .query_map([], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                ))
            })
            .unwrap()
            .map(Result::unwrap)
            .collect()
        };
        let inbox_id = SpaceId::INBOX.to_bytes().to_vec();

        assert_eq!(
            spaces(&conn),
            vec![(inbox_id.clone(), "pages".into(), None, 0, 0, None)],
            "a new file holds the Inbox under the id the code knows"
        );
        let page: String = conn
            .query_row("SELECT page FROM ui_state", [], |row| row.get(0))
            .unwrap();
        assert_eq!(page, "home", "and opens on Home");

        conn.execute_batch(&format!(
            "INSERT INTO space (id, layout, created_at, updated_at) VALUES ({other}, 'pages', 1, 1)"
        ))
        .unwrap();
        let fails = |sql: String| conn.execute_batch(&sql).unwrap_err().to_string();
        assert_eq!(
            fails(format!(
                "UPDATE space SET trashed_at = 9 WHERE id = {inbox}"
            )),
            "the Inbox cannot be trashed or renamed"
        );
        assert_eq!(
            fails(format!(
                "UPDATE space SET title = 'Mine' WHERE id = {inbox}"
            )),
            "the Inbox cannot be trashed or renamed"
        );
        assert_eq!(
            fails(format!("DELETE FROM space WHERE id = {inbox}")),
            "the Inbox cannot be deleted"
        );
        assert_eq!(
            fails("DELETE FROM space".into()),
            "the Inbox cannot be deleted",
            "also in a delete of every row"
        );

        conn.execute_batch(&format!(
            "UPDATE space SET updated_at = 7, title = NULL, trashed_at = NULL WHERE id = {inbox};
             UPDATE space SET title = 'Kept', trashed_at = 5 WHERE id = {other};"
        ))
        .unwrap();
        assert_eq!(
            spaces(&conn),
            vec![
                (
                    vec![0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xa1],
                    "pages".into(),
                    Some("Kept".into()),
                    1,
                    1,
                    Some(5)
                ),
                (inbox_id.clone(), "pages".into(), None, 0, 7, None),
            ],
            "the Inbox's other columns change, and so does any other Space"
        );
        conn.execute_batch(&format!("DELETE FROM space WHERE id = {other}"))
            .unwrap();
        assert_eq!(
            spaces(&conn),
            vec![(inbox_id, "pages".into(), None, 0, 7, None)],
            "another Space can be deleted"
        );
    }

    #[test]
    fn migration_6_keeps_the_page_of_a_file_that_holds_a_space() {
        let dir = tempfile::tempdir().unwrap();
        let mut conn = Connection::open(dir.path().join("flumen.db")).unwrap();
        migrate(&mut conn, &MIGRATIONS[..5]).unwrap();
        conn.execute_batch(
            "INSERT INTO space (id, layout, created_at, updated_at, trashed_at) VALUES
                 (X'000000000000000000000000000000a1', 'canvas', 1, 2, 2);",
        )
        .unwrap();

        migrate(&mut conn, MIGRATIONS).unwrap();

        let page: String = conn
            .query_row("SELECT page FROM ui_state", [], |row| row.get(0))
            .unwrap();
        assert_eq!(
            page, "spaces",
            "even a trashed Space means the file was used"
        );
    }

    #[test]
    fn migration_7_turns_the_companion_on_for_existing_data() {
        let dir = tempfile::tempdir().unwrap();
        let mut conn = Connection::open(dir.path().join("flumen.db")).unwrap();
        conn.execute_batch(&std::fs::read_to_string(fixture_path(6)).unwrap())
            .unwrap();
        migrate(&mut conn, MIGRATIONS).unwrap();

        let row: (i64, i64, i64, String) = conn
            .query_row(
                "SELECT id, enabled, icon_shown, hotkey FROM companion",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap();
        assert_eq!(row, (1, 1, 1, "Ctrl+Alt+N".into()), "the one row is on");
        let places: i64 = conn
            .query_row("SELECT count(*) FROM icon_place", [], |row| row.get(0))
            .unwrap();
        assert_eq!(places, 0, "the icon was never dragged");
    }

    #[test]
    fn migration_7_refuses_a_second_companion_row_and_values_out_of_range() {
        let dir = tempfile::tempdir().unwrap();
        let mut conn = Connection::open(dir.path().join("flumen.db")).unwrap();
        migrate(&mut conn, MIGRATIONS).unwrap();
        conn.execute_batch(
            "INSERT INTO icon_place (monitor, x, y, placed_at) VALUES ('m', 0, 32767, 1)",
        )
        .unwrap();
        let fails = |sql: &str| conn.execute_batch(sql).unwrap_err().to_string();

        let refused = [
            (
                "INSERT INTO companion (id, enabled, icon_shown, hotkey) VALUES (2, 1, 1, 'Alt+A')",
                "CHECK constraint failed: id = 1",
            ),
            (
                "UPDATE companion SET enabled = 2",
                "CHECK constraint failed: enabled IN (0, 1)",
            ),
            (
                "UPDATE companion SET icon_shown = -1",
                "CHECK constraint failed: icon_shown IN (0, 1)",
            ),
            (
                "UPDATE companion SET hotkey = ''",
                "CHECK constraint failed: hotkey <> ''",
            ),
            (
                "INSERT INTO icon_place (monitor, x, y, placed_at) VALUES ('', 0, 0, 1)",
                "CHECK constraint failed: length(monitor) BETWEEN 1 AND 128",
            ),
            (
                &format!(
                    "INSERT INTO icon_place (monitor, x, y, placed_at) VALUES ('{}', 0, 0, 1)",
                    "é".repeat(129)
                ),
                "CHECK constraint failed: length(monitor) BETWEEN 1 AND 128",
            ),
            (
                "UPDATE icon_place SET x = -1",
                "CHECK constraint failed: x BETWEEN 0 AND 32767",
            ),
            (
                "UPDATE icon_place SET y = 32768",
                "CHECK constraint failed: y BETWEEN 0 AND 32767",
            ),
            (
                "INSERT INTO icon_place (monitor, x, y, placed_at) VALUES ('m', 1, 1, 2)",
                "UNIQUE constraint failed: icon_place.monitor",
            ),
            (
                "INSERT INTO icon_place (monitor, x, y, placed_at) VALUES ('n', 1, 1, NULL)",
                "NOT NULL constraint failed: icon_place.placed_at",
            ),
        ];
        for (sql, error) in refused {
            assert_eq!(fails(sql), error, "{sql}");
        }
        assert!(
            conn.execute_batch(&format!(
                "INSERT INTO icon_place (monitor, x, y, placed_at) VALUES ('{}', 0, 0, 1)",
                "é".repeat(128)
            ))
            .is_ok(),
            "128 characters fit, counted as characters"
        );
    }

    #[test]
    fn migration_8_unstars_existing_spaces_and_keeps_the_inbox_plain() {
        let dir = tempfile::tempdir().unwrap();
        let mut conn = Connection::open(dir.path().join("flumen.db")).unwrap();
        migrate(&mut conn, &MIGRATIONS[..7]).unwrap();
        conn.execute_batch(
            "INSERT INTO space (id, layout, created_at, updated_at)
             VALUES (X'0190000000000000000000000000000a', 'pages', 1, 1)",
        )
        .unwrap();
        migrate(&mut conn, MIGRATIONS).unwrap();
        let starred: i64 = conn
            .query_row(
                "SELECT count(*) FROM space WHERE favorite <> 0",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(starred, 0, "a Space from before migration 8 has no star");
        conn.execute_batch(
            "INSERT INTO tag (id, name, created_at) VALUES (X'01900000000000000000000000007001', 'a', 1);
             INSERT INTO space_tag (space, tag)
             VALUES (X'0190000000000000000000000000000a', X'01900000000000000000000000007001');",
        )
        .unwrap();
        let fails = |sql: &str| conn.execute_batch(sql).unwrap_err().to_string();

        let refused = [
            (
                "UPDATE space SET favorite = 1 WHERE id = X'494e424f580070008000000000000001'"
                    .to_owned(),
                "the Inbox cannot be starred",
            ),
            (
                "INSERT INTO space_tag (space, tag)
                 VALUES (X'494e424f580070008000000000000001', X'01900000000000000000000000007001')"
                    .to_owned(),
                "the Inbox cannot be tagged",
            ),
            (
                "UPDATE space_tag SET space = X'494e424f580070008000000000000001'".to_owned(),
                "the Inbox cannot be tagged",
            ),
            (
                "UPDATE space SET favorite = 2 WHERE id = X'0190000000000000000000000000000a'"
                    .to_owned(),
                "CHECK constraint failed: favorite IN (0, 1)",
            ),
            (
                "UPDATE tag SET name = ''".to_owned(),
                "CHECK constraint failed: length(name) BETWEEN 1 AND 40",
            ),
            (
                format!("UPDATE tag SET name = '{}'", "é".repeat(41)),
                "CHECK constraint failed: length(name) BETWEEN 1 AND 40",
            ),
            (
                "INSERT INTO space_tag (space, tag)
                 VALUES (X'0190000000000000000000000000000a', X'01900000000000000000000000007001')"
                    .to_owned(),
                "UNIQUE constraint failed: space_tag.space, space_tag.tag",
            ),
        ];
        for (sql, error) in refused {
            assert_eq!(fails(&sql), error, "{sql}");
        }

        conn.execute_batch("PRAGMA foreign_keys = ON; DELETE FROM tag")
            .unwrap();
        let rows: i64 = conn
            .query_row("SELECT count(*) FROM space_tag", [], |row| row.get(0))
            .unwrap();
        assert_eq!(rows, 0, "removing a tag takes it off every Space");
    }

    #[test]
    fn a_newer_file_is_left_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("flumen.db");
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
                supported: MIGRATIONS.len() as u32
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
        let path = dir.path().join("flumen.db");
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
        let mut conn = Connection::open(dir.path().join("flumen.db")).unwrap();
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

    #[test]
    fn migration_20_defaults_reminder_prefs_calm_and_checks_constraints() {
        let dir = tempfile::tempdir().unwrap();
        let mut conn = Connection::open(dir.path().join("flumen.db")).unwrap();
        migrate(&mut conn, MIGRATIONS).unwrap();

        let (mode, hold): (String, i64) = conn
            .query_row(
                "SELECT reminder_mode, hold_reminders_in_focus FROM prefs WHERE id = 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!((mode.as_str(), hold), ("toast", 1));

        assert!(
            conn.execute_batch("UPDATE prefs SET reminder_mode = 'siren'")
                .is_err(),
            "unknown reminder mode is refused"
        );
        assert!(
            conn.execute_batch("UPDATE prefs SET hold_reminders_in_focus = 2")
                .is_err(),
            "non-boolean hold flag is refused"
        );
    }
}
