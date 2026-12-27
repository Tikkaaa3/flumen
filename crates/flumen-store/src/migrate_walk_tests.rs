//! Walks every schema version Flumen has ever written, from the first one, up
//! to the latest. Each test builds a database at an old version, fills every
//! table that version has with representative rows, and then upgrades it the
//! way a launch does, checking that nothing was lost on the way.

use std::collections::BTreeMap;
use std::path::Path;

use flumen_model::{Layout, SpaceId, Timestamp};
use rusqlite::types::Value;
use rusqlite::{Connection, params};

use crate::backup::{DbCopy, write_backup_zip};
use crate::inbox_split::{DRAFT_NOTE, SCRATCH_TAG};
use crate::migrate::{MIGRATIONS, migrate};

const CAPTURE: &str = "half a thought\non two lines";
const PAGES_IMAGE: &str = "919297fff5c8b79844d4e888db05983b1dba339fb4485112b6dbd65fa4e18223";
const CANVAS_IMAGE: &str = "c149e3c35d17ae001493c013d466a287f416211e3cd77cd45f031bc38acde41d";

/// Every id in these tests is 16 bytes with a recognizable kind and number.
fn id(kind: u8, n: u8) -> Vec<u8> {
    let mut bytes = [0u8; 16];
    bytes[0] = 0x01;
    bytes[1] = 0x90;
    bytes[14] = kind;
    bytes[15] = n;
    bytes.to_vec()
}

fn vi(n: i64) -> Value {
    Value::Integer(n)
}

fn vf(f: f64) -> Value {
    Value::Real(f)
}

fn vt(s: &str) -> Value {
    Value::Text(s.to_owned())
}

fn vb(bytes: &[u8]) -> Value {
    Value::Blob(bytes.to_vec())
}

fn vn() -> Value {
    Value::Null
}

fn user_version(conn: &Connection) -> u32 {
    conn.pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap()
}

fn file_version(path: &Path) -> u32 {
    let conn = Connection::open(path).unwrap();
    user_version(&conn)
}

fn exec(conn: &Connection, v: usize, sql: &str, params: impl rusqlite::Params) {
    conn.execute(sql, params)
        .unwrap_or_else(|e| panic!("v{v}: seeding failed: {e}\n{sql}"));
}

/// Builds a database that holds only the first `v` migrations, exactly as an
/// old build of Flumen would have left it.
fn build(conn: &mut Connection, v: usize) {
    migrate(conn, &MIGRATIONS[..v])
        .unwrap_or_else(|e| panic!("v{v}: building the old schema failed: {e:?}"));
}

/// The integrity every version must keep: SQLite's own checks and no broken
/// references.
fn check_whole(conn: &Connection, v: usize, when: &str) {
    let integrity: String = conn
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .unwrap();
    assert_eq!(integrity, "ok", "v{v}: integrity_check is not ok {when}");
    let broken: i64 = conn
        .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(broken, 0, "v{v}: foreign_key_check found rows {when}");
}

/// Every table's rows, as stored, in a stable order. FTS indexes are checked
/// separately because their shadow tables aren't part of the app's schema.
fn dump(conn: &Connection, table: &str) -> Vec<Vec<Value>> {
    let mut stmt = conn
        .prepare(&format!("SELECT * FROM \"{table}\""))
        .unwrap_or_else(|e| panic!("reading {table} failed: {e}"));
    let columns = stmt.column_count();
    let mut rows: Vec<Vec<Value>> = stmt
        .query_map([], |row| {
            let mut values = Vec::with_capacity(columns);
            for i in 0..columns {
                values.push(row.get(i)?);
            }
            Ok(values)
        })
        .unwrap()
        .map(Result::unwrap)
        .collect();
    rows.sort_by_key(|row| format!("{row:?}"));
    rows
}

fn count(conn: &Connection, table: &str) -> i64 {
    conn.query_row(&format!("SELECT count(*) FROM \"{table}\""), [], |row| {
        row.get(0)
    })
    .unwrap()
}

/// The search indexes are rebuilt by migrations 9 to 11 and kept by triggers,
/// so they must hold exactly the rows of the tables they follow.
fn check_fts(conn: &Connection, v: usize) {
    for (index, content) in [
        ("block_fts", "block"),
        ("task_fts", "task"),
        ("space_fts", "space"),
    ] {
        assert_eq!(
            count(conn, index),
            count(conn, content),
            "v{v}: {index} indexes every {content} row"
        );
    }
    if count(conn, "block") > 0 {
        let hits: i64 = conn
            .query_row(
                "SELECT count(*) FROM block_fts WHERE block_fts MATCH 'notes'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(hits > 0, "v{v}: block_fts finds the seeded heading");
    }
    if count(conn, "task") > 0 {
        let hits: i64 = conn
            .query_row(
                "SELECT count(*) FROM task_fts WHERE task_fts MATCH 'bank'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(hits > 0, "v{v}: task_fts finds the seeded task");
    }
    let hits: i64 = conn
        .query_row(
            "SELECT count(*) FROM space_fts WHERE space_fts MATCH 'notes'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(hits > 0, "v{v}: space_fts finds the seeded Space");
}

fn created(v: usize, millis: i64) -> Value {
    if v >= 6 { vi(millis) } else { vn() }
}

#[allow(clippy::too_many_arguments)]
fn block_row(
    id: &[u8],
    space: &[u8],
    ord: &[u8],
    kind: &str,
    lang: Option<&str>,
    done: i64,
    text: &str,
    marks: &str,
    textbox: Option<&[u8]>,
    created: Value,
    image: Option<(&str, i64, i64, Option<i64>)>,
) -> Vec<Value> {
    let (image, image_w, image_h, width) = match image {
        Some((hash, w, h, units)) => (vt(hash), vi(w), vi(h), units.map(vi).unwrap_or(vn())),
        None => (vn(), vn(), vn(), vn()),
    };
    vec![
        vb(id),
        vb(space),
        vb(ord),
        vt(kind),
        lang.map(vt).unwrap_or(vn()),
        vi(done),
        vt(text),
        vt(marks),
        textbox.map(vb).unwrap_or(vn()),
        created,
        image,
        image_w,
        image_h,
        width,
    ]
}

#[allow(clippy::too_many_arguments)]
fn stroke_row(
    id: &[u8],
    space: &[u8],
    block: Option<&[u8]>,
    anchor: &str,
    at: Option<i64>,
    xy: Option<(f64, f64)>,
    width: &str,
    color: &str,
    seq: i64,
    points: &[u8],
) -> Vec<Value> {
    vec![
        vb(id),
        vb(space),
        block.map(vb).unwrap_or(vn()),
        vt(anchor),
        at.map(vi).unwrap_or(vn()),
        xy.map(|(x, _)| vf(x)).unwrap_or(vn()),
        xy.map(|(_, y)| vf(y)).unwrap_or(vn()),
        vt(width),
        vt(color),
        vi(seq),
        vb(points),
        vt("pen"),
        vi(100),
        vn(),
        vn(),
    ]
}

/// Fills every table that exists at version `v` with rows whose meaning the
/// checks below can verify after the upgrade.
fn seed(conn: &Connection, v: usize) {
    let pages = id(0x00, 0x0a);
    let canvas = id(0x00, 0x0b);
    let inbox = SpaceId::INBOX.to_bytes().to_vec();

    // Migration 1: the two layouts, one titled and one trashed.
    exec(
        conn,
        v,
        "INSERT INTO space (id, layout, title, created_at, updated_at, trashed_at)
         VALUES (?1, 'pages', ?2, 1000, 2000, NULL)",
        params![pages, "Café notes ✓"],
    );
    exec(
        conn,
        v,
        "INSERT INTO space (id, layout, title, created_at, updated_at, trashed_at)
         VALUES (?1, 'canvas', NULL, 1500, 3000, 3000)",
        params![canvas],
    );
    exec(
        conn,
        v,
        "UPDATE ui_state SET page = 'focus', open_space = ?1",
        params![pages],
    );
    if v >= 5 {
        exec(
            conn,
            v,
            "UPDATE ui_state SET tasks_view = 'today'",
            params![],
        );
    }
    if v >= 6 {
        exec(
            conn,
            v,
            "UPDATE ui_state SET capture_draft = ?1",
            params![CAPTURE],
        );
        exec(
            conn,
            v,
            "UPDATE space SET opened_at = 2100 WHERE id = ?1",
            params![pages],
        );
    }
    if v >= 8 {
        // The Inbox may not be starred; only the two seeded Spaces are.
        exec(
            conn,
            v,
            "UPDATE space SET favorite = 1 WHERE id = ?1 OR id = ?2",
            params![pages, canvas],
        );
    }

    // Migration 2: every block kind that exists at v.
    if v >= 2 {
        if v >= 10 {
            exec(
                conn,
                v,
                "INSERT INTO block (id, space, ord, kind, lang, done, text, marks)
                 VALUES (?1, ?2, X'80', 'h1', NULL, 0, ?3, 'i0-5')",
                params![id(0xb0, 1), pages, "Café notes"],
            );
            exec(
                conn,
                v,
                "INSERT INTO block (id, space, ord, kind, lang, done, text, marks)
                 VALUES (?1, ?2, X'81', 'p', NULL, 0, ?3, 'b0-4 c11-17')",
                params![id(0xb0, 2), pages, "Bold, then 漢字 😀"],
            );
            exec(
                conn,
                v,
                "INSERT INTO block (id, space, ord, kind, lang, done, text, marks)
                 VALUES (?1, ?2, X'8180', 'check', NULL, 1, ?3, '')",
                params![id(0xb0, 3), pages, "Buy milk"],
            );
            exec(
                conn,
                v,
                "INSERT INTO block (id, space, ord, kind, lang, done, text, marks)
                 VALUES (?1, ?2, X'82', 'code', 'plain', 0, ?3, '')",
                params![id(0xb0, 4), pages, "fn main() {}"],
            );
            exec(
                conn,
                v,
                "INSERT INTO block (id, space, ord, kind, lang, done, text, marks)
                 VALUES (?1, ?2, X'9A', 'number', NULL, 0, ?3, '')",
                params![id(0xb0, 8), pages, "First item"],
            );
            exec(
                conn,
                v,
                "INSERT INTO block (id, space, ord, kind, lang, done, text, marks)
                 VALUES (?1, ?2, X'9B', 'h3', NULL, 0, ?3, '')",
                params![id(0xb0, 9), pages, "Small head"],
            );
        } else {
            exec(
                conn,
                v,
                "INSERT INTO block (id, space, ord, kind, done, text, marks)
                 VALUES (?1, ?2, X'80', 'h1', 0, ?3, 'i0-5')",
                params![id(0xb0, 1), pages, "Café notes"],
            );
            exec(
                conn,
                v,
                "INSERT INTO block (id, space, ord, kind, done, text, marks)
                 VALUES (?1, ?2, X'81', 'p', 0, ?3, 'b0-4 c11-17')",
                params![id(0xb0, 2), pages, "Bold, then 漢字 😀"],
            );
            exec(
                conn,
                v,
                "INSERT INTO block (id, space, ord, kind, done, text, marks)
                 VALUES (?1, ?2, X'8180', 'check', 1, ?3, '')",
                params![id(0xb0, 3), pages, "Buy milk"],
            );
            exec(
                conn,
                v,
                "INSERT INTO block (id, space, ord, kind, done, text, marks)
                 VALUES (?1, ?2, X'82', 'code', 0, ?3, '')",
                params![id(0xb0, 4), pages, "fn main() {}"],
            );
            exec(
                conn,
                v,
                "INSERT INTO block (id, space, ord, kind, done, text, marks)
                 VALUES (?1, ?2, X'9A', 'number', 0, ?3, '')",
                params![id(0xb0, 8), pages, "First item"],
            );
            exec(
                conn,
                v,
                "INSERT INTO block (id, space, ord, kind, done, text, marks)
                 VALUES (?1, ?2, X'9B', 'h3', 0, ?3, '')",
                params![id(0xb0, 9), pages, "Small head"],
            );
        }
        if v >= 6 {
            for (block, at) in [
                (id(0xb0, 1), 4000),
                (id(0xb0, 2), 4100),
                (id(0xb0, 3), 4200),
                (id(0xb0, 4), 4300),
                (id(0xb0, 8), 4310),
                (id(0xb0, 9), 4320),
            ] {
                exec(
                    conn,
                    v,
                    "UPDATE block SET created_at = ?1 WHERE id = ?2",
                    params![at, block],
                );
            }
        }
        if v >= 10 {
            exec(
                conn,
                v,
                "INSERT INTO block (id, space, ord, kind, lang, done, text, marks, created_at)
                 VALUES (?1, ?2, X'83', 'card', NULL, 0,
                         'Capital of France?' || char(10) || 'Paris', 'b10-24', 4400)",
                params![id(0xb0, 5), pages],
            );
            exec(
                conn,
                v,
                "INSERT INTO block (id, space, ord, kind, lang, done, text, marks, created_at)
                 VALUES (?1, ?2, X'84', 'code', 'rust', 0, 'let answer = 42;', '', 4500)",
                params![id(0xb0, 6), pages],
            );
        }
        if v >= 11 {
            // A Pages image keeps its own width.
            exec(
                conn,
                v,
                "INSERT INTO block (id, space, ord, kind, done, text, marks, created_at,
                                    image, image_w, image_h, width)
                 VALUES (?1, ?2, X'85', 'image', 0, '', '', 4600, ?3, 1920, 1080, 642)",
                params![id(0xb0, 7), pages, PAGES_IMAGE],
            );
        }
    }

    // Migration 3: ink on text and in the margin.
    if v >= 3 {
        exec(
            conn,
            v,
            "INSERT INTO stroke (id, space, block, anchor, at, width, color, seq, points)
             VALUES (?1, ?2, ?3, 'text', 11, 'bold', 'red', 0,
                     X'0000C03F000000C00000204100008840')",
            params![id(0xc0, 1), pages, id(0xb0, 2)],
        );
        exec(
            conn,
            v,
            "INSERT INTO stroke (id, space, block, anchor, at, width, color, seq, points)
             VALUES (?1, ?2, ?3, 'margin', 0, 'fine', 'ink', 1,
                     X'0000F0C10000003F')",
            params![id(0xc0, 2), pages, id(0xb0, 4)],
        );
    }

    // Migration 4: boxes, canvas blocks, a canvas stroke, and a saved view.
    if v >= 4 {
        exec(
            conn,
            v,
            "INSERT INTO textbox (id, space, x, y, width, seq)
             VALUES (?1, ?2, -120.5, 40.0, 320.0, 0)",
            params![id(0xd0, 1), canvas],
        );
        exec(
            conn,
            v,
            "INSERT INTO textbox (id, space, x, y, width, seq)
             VALUES (?1, ?2, 600.0, -80.25, 200.0, 1)",
            params![id(0xd0, 2), canvas],
        );
        exec(
            conn,
            v,
            "INSERT INTO block (id, space, ord, kind, done, text, marks, textbox)
             VALUES (?1, ?2, X'80', 'p', 0, 'Canvas note', 'b0-6', ?3)",
            params![id(0xb1, 1), canvas, id(0xd0, 1)],
        );
        exec(
            conn,
            v,
            "INSERT INTO block (id, space, ord, kind, done, text, marks, textbox)
             VALUES (?1, ?2, X'81', 'bullet', 0, 'item', '', ?3)",
            params![id(0xb1, 2), canvas, id(0xd0, 1)],
        );
        exec(
            conn,
            v,
            "INSERT INTO block (id, space, ord, kind, done, text, marks, textbox)
             VALUES (?1, ?2, X'82', 'h2', 0, 'Second box', '', ?3)",
            params![id(0xb1, 3), canvas, id(0xd0, 2)],
        );
        if v >= 6 {
            for (block, at) in [
                (id(0xb1, 1), 5100),
                (id(0xb1, 2), 5200),
                (id(0xb1, 3), 5300),
            ] {
                exec(
                    conn,
                    v,
                    "UPDATE block SET created_at = ?1 WHERE id = ?2",
                    params![at, block],
                );
            }
        }
        exec(
            conn,
            v,
            "INSERT INTO stroke (id, space, block, anchor, at, width, color, seq, points)
             VALUES (?1, ?2, ?3, 'text', 7, 'medium', 'blue', 0,
                     X'0000004000000040')",
            params![id(0xc1, 1), canvas, id(0xb1, 1)],
        );
        exec(
            conn,
            v,
            "INSERT INTO stroke (id, space, block, anchor, at, x, y, width, color, seq, points)
             VALUES (?1, ?2, NULL, 'canvas', NULL, 900.5, -12.0, 'fine', 'green', 1,
                     X'000000000000000000006040000080BF')",
            params![id(0xc1, 2), canvas],
        );
        exec(
            conn,
            v,
            "INSERT INTO canvas_view (space, x, y, zoom) VALUES (?1, -40.0, -40.0, 1.25)",
            params![canvas],
        );
    }

    // Migration 5: tasks of every state, sessions, links, and settings.
    if v >= 5 {
        exec(
            conn,
            v,
            "INSERT INTO task (id, title, done_at, due, line_space, line_block,
                               joined, created_at, updated_at, deleted_at)
             VALUES (?1, 'Buy milk', 2500, NULL, ?2, ?3, 1, 2400, 2500, NULL)",
            params![id(0xe0, 1), pages, id(0xb0, 3)],
        );
        exec(
            conn,
            v,
            "INSERT INTO task (id, title, done_at, due, line_space, line_block,
                               joined, created_at, updated_at, deleted_at)
             VALUES (?1, 'Call the bank', NULL, 20766, NULL, NULL, 0, 2600, 2600, NULL)",
            params![id(0xe0, 2)],
        );
        exec(
            conn,
            v,
            "INSERT INTO task (id, title, done_at, due, line_space, line_block,
                               joined, created_at, updated_at, deleted_at)
             VALUES (?1, 'Old idea', NULL, NULL, NULL, NULL, 0, 2700, 2800, 2800)",
            params![id(0xe0, 3)],
        );
        exec(
            conn,
            v,
            "INSERT INTO task (id, title, done_at, due, line_space, line_block,
                               joined, created_at, updated_at, deleted_at)
             VALUES (?1, 'Canvas note', NULL, NULL, ?2, ?3, 0, 2900, 2900, NULL)",
            params![id(0xe0, 4), canvas, id(0xb1, 1)],
        );
        exec(
            conn,
            v,
            "INSERT INTO session (id, mode, task, started_at, ended_at, worked_ms, ending)
             VALUES (?1, 'pomodoro', ?2, 3000, 1503000, 1500000, 'completed')",
            params![id(0xf0, 1), id(0xe0, 2)],
        );
        exec(
            conn,
            v,
            "INSERT INTO session (id, mode, task, started_at, ended_at, worked_ms, ending)
             VALUES (?1, 'stopwatch', NULL, 2000000, 2090000, 90000, 'stopped')",
            params![id(0xf0, 2)],
        );
        exec(
            conn,
            v,
            "INSERT INTO session (id, mode, task, started_at, ended_at, worked_ms, ending)
             VALUES (?1, 'pomodoro', ?2, 3000000, NULL, 60000, NULL)",
            params![id(0xf0, 3), id(0xe0, 1)],
        );
        exec(
            conn,
            v,
            "INSERT INTO link (id, task, session, space) VALUES (?1, ?2, NULL, ?3)",
            params![id(0xa0, 1), id(0xe0, 1), pages],
        );
        exec(
            conn,
            v,
            "INSERT INTO link (id, task, session, space) VALUES (?1, ?2, NULL, ?3)",
            params![id(0xa0, 2), id(0xe0, 2), pages],
        );
        exec(
            conn,
            v,
            "INSERT INTO link (id, task, session, space) VALUES (?1, ?2, NULL, ?3)",
            params![id(0xa0, 3), id(0xe0, 2), canvas],
        );
        exec(
            conn,
            v,
            "INSERT INTO link (id, task, session, space) VALUES (?1, NULL, ?2, ?3)",
            params![id(0xa0, 4), id(0xf0, 1), pages],
        );
        exec(
            conn,
            v,
            "INSERT INTO link (id, task, session, space) VALUES (?1, NULL, ?2, ?3)",
            params![id(0xa0, 5), id(0xf0, 3), pages],
        );
        exec(
            conn,
            v,
            "UPDATE timer SET state = 'paused', mode = 'pomodoro', phase = 'focus',
                              session = ?1, since = NULL, banked_ms = 60000,
                              length_ms = 1500000, pick_task = ?2, done_in_cycle = 1,
                              high_water = 3100000",
            params![id(0xf0, 3), id(0xe0, 1)],
        );
        exec(
            conn,
            v,
            "INSERT INTO timer_pick (space) VALUES (?1)",
            params![pages],
        );
        if v >= 15 {
            // From version 15 a session's tasks and the timer's picked task
            // have their own tables, and the old columns stay empty.
            exec(conn, v, "UPDATE session SET task = NULL", params![]);
            exec(
                conn,
                v,
                "INSERT INTO session_task (session, task, worked_ms)
                 VALUES (?1, ?2, 1500000), (?3, ?4, 60000)",
                params![id(0xf0, 1), id(0xe0, 2), id(0xf0, 3), id(0xe0, 1)],
            );
            exec(
                conn,
                v,
                "UPDATE timer SET pick_task = NULL, run_started_at = 3100000",
                params![],
            );
            exec(
                conn,
                v,
                "INSERT INTO timer_pick_task (task) VALUES (?1)",
                params![id(0xe0, 1)],
            );
        }
        exec(
            conn,
            v,
            "UPDATE prefs SET focus_min = 30, short_min = 5, long_min = 20,
                              long_every = 3, countdown_min = 15, sound = 0, notify = 1",
            params![],
        );
    }

    // Migration 6: the Inbox's own captures.
    if v >= 6 {
        exec(
            conn,
            v,
            "INSERT INTO block (id, space, ord, kind, done, text, marks, created_at)
             VALUES (?1, ?2, X'80', 'p', 0, 'Call the plumber', '', 4000)",
            params![id(0xb2, 1), inbox],
        );
        exec(
            conn,
            v,
            "INSERT INTO block (id, space, ord, kind, done, text, marks, created_at)
             VALUES (?1, ?2, X'81', 'bullet', 0, 'start with the demo', 'b11-19', 4500)",
            params![id(0xb2, 2), inbox],
        );
    }

    // Migration 7: the companion and the icon's monitors.
    if v >= 7 {
        exec(
            conn,
            v,
            "UPDATE companion SET enabled = 0, icon_shown = 0, hotkey = 'Ctrl+Shift+K'",
            params![],
        );
        exec(
            conn,
            v,
            "INSERT INTO icon_place (monitor, x, y, placed_at)
             VALUES ('\\\\.\\DISPLAY2', 1500, 20, 7000)",
            params![],
        );
        exec(
            conn,
            v,
            "INSERT INTO icon_place (monitor, x, y, placed_at)
             VALUES ('\\\\.\\DISPLAY1', 120, 840, 6000)",
            params![],
        );
    }

    // Migration 8: tags and which Spaces carry them.
    if v >= 8 {
        exec(
            conn,
            v,
            "INSERT INTO tag (id, name, created_at) VALUES (?1, 'Work', 8000)",
            params![id(0x70, 1)],
        );
        exec(
            conn,
            v,
            "INSERT INTO tag (id, name, created_at) VALUES (?1, 'Études', 8100)",
            params![id(0x70, 2)],
        );
        exec(
            conn,
            v,
            "INSERT INTO space_tag (space, tag) VALUES (?1, ?2)",
            params![pages, id(0x70, 1)],
        );
        exec(
            conn,
            v,
            "INSERT INTO space_tag (space, tag) VALUES (?1, ?2)",
            params![pages, id(0x70, 2)],
        );
        exec(
            conn,
            v,
            "INSERT INTO space_tag (space, tag) VALUES (?1, ?2)",
            params![canvas, id(0x70, 1)],
        );
    }

    // Migration 11: an image in a canvas box.
    if v >= 11 {
        exec(
            conn,
            v,
            "INSERT INTO textbox (id, space, x, y, width, seq)
             VALUES (?1, ?2, 220.0, 40.0, 240.0, 2)",
            params![id(0xd0, 3), canvas],
        );
        exec(
            conn,
            v,
            "INSERT INTO block (id, space, ord, kind, done, text, marks, textbox,
                                created_at, image, image_w, image_h)
             VALUES (?1, ?2, X'83', 'image', 0, '', '', ?3, 4900, ?4, 640, 480)",
            params![id(0xb1, 4), canvas, id(0xd0, 3), CANVAS_IMAGE],
        );
        exec(
            conn,
            v,
            "INSERT INTO stroke (id, space, block, anchor, at, width, color, seq, points)
             VALUES (?1, ?2, ?3, 'text', 0, 'fine', 'blue', 2,
                     X'000080C000000041')",
            params![id(0xc1, 3), canvas, id(0xb1, 4)],
        );
    }
}

/// What every seeded row must look like in the latest schema.
fn expected(v: usize) -> BTreeMap<&'static str, Vec<Vec<Value>>> {
    let pages = id(0x00, 0x0a);
    let canvas = id(0x00, 0x0b);
    let inbox = SpaceId::INBOX.to_bytes().to_vec();
    // Migration 41 empties the Inbox of what a file from before it holds.
    // A file seeded at 41 or later keeps its Inbox rows as they are.
    let split = (6..41).contains(&v);
    let mut tables: BTreeMap<&'static str, Vec<Vec<Value>>> = BTreeMap::new();

    let favorite = if v >= 8 { vi(1) } else { vi(0) };
    tables.insert(
        "space",
        vec![
            vec![
                vb(&pages),
                vt("pages"),
                vt("Café notes ✓"),
                vi(1000),
                vi(2000),
                vn(),
                if v >= 6 { vi(2100) } else { vn() },
                favorite.clone(),
                // Migration 12: a titled note keeps its name.
                vi(0),
                // Migration 32: no note is in a folder yet.
                vn(),
                // Migration 44: no note has a cover.
                vn(),
                vn(),
            ],
            vec![
                vb(&canvas),
                vt("canvas"),
                vn(),
                vi(1500),
                vi(3000),
                vi(3000),
                vn(),
                favorite,
                // Migration 12: an untitled note follows its first line. A file
                // already at 12 keeps what it holds.
                if v < 12 { vi(1) } else { vi(0) },
                vn(),
                vn(),
                vn(),
            ],
            vec![
                vb(&inbox),
                vt("pages"),
                vn(),
                vi(0),
                vi(0),
                vn(),
                vn(),
                vi(0),
                vi(0),
                vn(),
                vn(),
                vn(),
            ],
        ],
    );
    // Migration 41: each capture and the draft are scratch notes, named
    // after their first lines. The draft takes the Inbox's last change.
    if split {
        let note = |id: &[u8], title: &str, at: i64| {
            vec![
                vb(id),
                vt("pages"),
                vt(title),
                vi(at),
                vi(at),
                vn(),
                vn(),
                vi(0),
                vi(1),
                vn(),
                vn(),
                vn(),
            ]
        };
        let spaces = tables.get_mut("space").unwrap();
        spaces.push(note(&id(0xb2, 1), "Call the plumber", 4000));
        spaces.push(note(&id(0xb2, 2), "start with the demo", 4500));
        spaces.push(note(&DRAFT_NOTE, "half a thought", 0));
    }

    tables.insert(
        "ui_state",
        vec![vec![
            vi(1),
            vt("focus"),
            vb(&pages),
            vt(if v >= 5 { "today" } else { "all" }),
            // Migration 41 makes the draft a note.
            vt(if v >= 41 { CAPTURE } else { "" }),
            vi(0),
        ]],
    );

    let mut blocks = Vec::new();
    if v >= 2 {
        blocks.push(block_row(
            &id(0xb0, 1),
            &pages,
            &[0x80],
            "h1",
            None,
            0,
            "Café notes",
            "i0-5",
            None,
            created(v, 4000),
            None,
        ));
        blocks.push(block_row(
            &id(0xb0, 2),
            &pages,
            &[0x81],
            "p",
            None,
            0,
            "Bold, then 漢字 😀",
            "b0-4 c11-17",
            None,
            created(v, 4100),
            None,
        ));
        blocks.push(block_row(
            &id(0xb0, 3),
            &pages,
            &[0x81, 0x80],
            "check",
            None,
            1,
            "Buy milk",
            "",
            None,
            created(v, 4200),
            None,
        ));
        blocks.push(block_row(
            &id(0xb0, 4),
            &pages,
            &[0x82],
            "code",
            Some("plain"),
            0,
            "fn main() {}",
            "",
            None,
            created(v, 4300),
            None,
        ));
        blocks.push(block_row(
            &id(0xb0, 8),
            &pages,
            &[0x9a],
            "number",
            None,
            0,
            "First item",
            "",
            None,
            created(v, 4310),
            None,
        ));
        blocks.push(block_row(
            &id(0xb0, 9),
            &pages,
            &[0x9b],
            "h3",
            None,
            0,
            "Small head",
            "",
            None,
            created(v, 4320),
            None,
        ));
    }
    if v >= 10 {
        blocks.push(block_row(
            &id(0xb0, 5),
            &pages,
            &[0x83],
            "card",
            None,
            0,
            "Capital of France?\nParis",
            "b10-24",
            None,
            vi(4400),
            None,
        ));
        blocks.push(block_row(
            &id(0xb0, 6),
            &pages,
            &[0x84],
            "code",
            Some("rust"),
            0,
            "let answer = 42;",
            "",
            None,
            vi(4500),
            None,
        ));
    }
    if v >= 11 {
        blocks.push(block_row(
            &id(0xb0, 7),
            &pages,
            &[0x85],
            "image",
            None,
            0,
            "",
            "",
            None,
            vi(4600),
            Some((PAGES_IMAGE, 1920, 1080, Some(642))),
        ));
    }
    if v >= 4 {
        blocks.push(block_row(
            &id(0xb1, 1),
            &canvas,
            &[0x80],
            "p",
            None,
            0,
            "Canvas note",
            "b0-6",
            Some(&id(0xd0, 1)),
            created(v, 5100),
            None,
        ));
        blocks.push(block_row(
            &id(0xb1, 2),
            &canvas,
            &[0x81],
            "bullet",
            None,
            0,
            "item",
            "",
            Some(&id(0xd0, 1)),
            created(v, 5200),
            None,
        ));
        blocks.push(block_row(
            &id(0xb1, 3),
            &canvas,
            &[0x82],
            "h2",
            None,
            0,
            "Second box",
            "",
            Some(&id(0xd0, 2)),
            created(v, 5300),
            None,
        ));
    }
    if v >= 6 {
        let note_of = |own: Vec<u8>| if split { own } else { inbox.clone() };
        blocks.push(block_row(
            &id(0xb2, 1),
            &note_of(id(0xb2, 1)),
            &[0x80],
            "p",
            None,
            0,
            "Call the plumber",
            "",
            None,
            vi(4000),
            None,
        ));
        blocks.push(block_row(
            &id(0xb2, 2),
            &note_of(id(0xb2, 2)),
            &[0x81],
            "bullet",
            None,
            0,
            "start with the demo",
            "b11-19",
            None,
            vi(4500),
            None,
        ));
        let draft: &[(u8, &str)] = if split {
            &[(0, "half a thought"), (1, "on two lines")]
        } else {
            &[]
        };
        for &(n, text) in draft {
            let mut block = DRAFT_NOTE;
            block[0] = b'd';
            block[12..].copy_from_slice(&u32::from(n).to_be_bytes());
            blocks.push(block_row(
                &block,
                &DRAFT_NOTE,
                &[0x80, 0x00, 0x00, 0x00, n, 0x01],
                "p",
                None,
                0,
                text,
                "",
                None,
                vi(0),
                None,
            ));
        }
    }
    if v >= 11 {
        blocks.push(block_row(
            &id(0xb1, 4),
            &canvas,
            &[0x83],
            "image",
            None,
            0,
            "",
            "",
            Some(&id(0xd0, 3)),
            vi(4900),
            Some((CANVAS_IMAGE, 640, 480, None)),
        ));
    }
    tables.insert("block", blocks);

    let mut strokes = Vec::new();
    if v >= 3 {
        strokes.push(stroke_row(
            &id(0xc0, 1),
            &pages,
            Some(&id(0xb0, 2)),
            "text",
            Some(11),
            None,
            "bold",
            "red",
            0,
            &[
                0x00, 0x00, 0xc0, 0x3f, 0x00, 0x00, 0x00, 0xc0, 0x00, 0x00, 0x20, 0x41, 0x00, 0x00,
                0x88, 0x40,
            ],
        ));
        strokes.push(stroke_row(
            &id(0xc0, 2),
            &pages,
            Some(&id(0xb0, 4)),
            "margin",
            Some(0),
            None,
            "fine",
            "ink",
            1,
            &[0x00, 0x00, 0xf0, 0xc1, 0x00, 0x00, 0x00, 0x3f],
        ));
    }
    // Migration 23 lifts a canvas's strokes above its highest box. A file
    // seeded at version 23 or later was never lifted.
    let lift = match v {
        23.. => 0,
        11.. => 3,
        _ => 2,
    };
    if v >= 4 {
        strokes.push(stroke_row(
            &id(0xc1, 1),
            &canvas,
            Some(&id(0xb1, 1)),
            "text",
            Some(7),
            None,
            "medium",
            "blue",
            lift,
            &[0x00, 0x00, 0x00, 0x40, 0x00, 0x00, 0x00, 0x40],
        ));
        strokes.push(stroke_row(
            &id(0xc1, 2),
            &canvas,
            None,
            "canvas",
            None,
            Some((900.5, -12.0)),
            "fine",
            "green",
            1 + lift,
            &[
                0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x60, 0x40, 0x00, 0x00,
                0x80, 0xbf,
            ],
        ));
    }
    if v >= 11 {
        strokes.push(stroke_row(
            &id(0xc1, 3),
            &canvas,
            Some(&id(0xb1, 4)),
            "text",
            Some(0),
            None,
            "fine",
            "blue",
            2 + lift,
            &[0x00, 0x00, 0x80, 0xc0, 0x00, 0x00, 0x00, 0x41],
        ));
    }
    tables.insert("stroke", strokes);

    let mut textboxes = Vec::new();
    if v >= 4 {
        textboxes.push(vec![
            vb(&id(0xd0, 1)),
            vb(&canvas),
            vf(-120.5),
            vf(40.0),
            vf(320.0),
            vi(0),
            vn(),
            vn(),
            // Migration 35 gives every box Pages' text.
            vt("text"),
            vt("m"),
            vt("left"),
            // Migration 40 gives every box the card frame and no least
            // height.
            vt("card"),
            vn(),
            // Migration 42 gives every box no exact border.
            vn(),
            // Migration 43 keeps legacy sizing.
            vn(),
        ]);
        textboxes.push(vec![
            vb(&id(0xd0, 2)),
            vb(&canvas),
            vf(600.0),
            vf(-80.25),
            vf(200.0),
            vi(1),
            vn(),
            vn(),
            // Migration 35 gives every box Pages' text.
            vt("text"),
            vt("m"),
            vt("left"),
            // Migration 40 gives every box the card frame and no least
            // height.
            vt("card"),
            vn(),
            // Migration 42 gives every box no exact border.
            vn(),
            // Migration 43 keeps legacy sizing.
            vn(),
        ]);
    }
    if v >= 11 {
        textboxes.push(vec![
            vb(&id(0xd0, 3)),
            vb(&canvas),
            vf(220.0),
            vf(40.0),
            vf(240.0),
            vi(2),
            vn(),
            vn(),
            // Migration 35 gives every box Pages' text.
            vt("text"),
            vt("m"),
            vt("left"),
            // Migration 40 gives every box the card frame and no least
            // height.
            vt("card"),
            vn(),
            // Migration 42 gives every box no exact border.
            vn(),
            // Migration 43 keeps legacy sizing.
            vn(),
        ]);
    }
    tables.insert("textbox", textboxes);
    // Migration 13 adds connections, and no older file holds one.
    tables.insert("connection", Vec::new());
    // Migration 16 adds shapes, and no older file holds one.
    tables.insert("shape", Vec::new());
    // Migration 18 adds calendars, and no older file holds one.
    for table in ["calendar", "calendar_entry", "task_event", "google_account"] {
        tables.insert(table, Vec::new());
    }
    // Migration 17 adds PDF notes and their text, and no older file holds one.
    tables.insert("pdf", Vec::new());
    tables.insert("pdf_page", Vec::new());
    // Migration 19 adds a PDF note's marks, and no older file holds one.
    tables.insert("pdf_marks", Vec::new());
    tables.insert("pdf_markup", Vec::new());

    let mut views = Vec::new();
    if v >= 4 {
        views.push(vec![vb(&canvas), vf(-40.0), vf(-40.0), vf(1.25)]);
    }
    tables.insert("canvas_view", views);

    let mut tasks = Vec::new();
    if v >= 5 {
        tasks = vec![
            vec![
                vb(&id(0xe0, 1)),
                vt("Buy milk"),
                vi(2500),
                vn(),
                vb(&pages),
                vb(&id(0xb0, 3)),
                vi(1),
                vi(2400),
                vi(2500),
                vn(),
            ],
            vec![
                vb(&id(0xe0, 2)),
                vt("Call the bank"),
                vn(),
                vi(20766),
                vn(),
                vn(),
                vi(0),
                vi(2600),
                vi(2600),
                vn(),
            ],
            vec![
                vb(&id(0xe0, 3)),
                vt("Old idea"),
                vn(),
                vn(),
                vn(),
                vn(),
                vi(0),
                vi(2700),
                vi(2800),
                vi(2800),
            ],
            vec![
                vb(&id(0xe0, 4)),
                vt("Canvas note"),
                vn(),
                vn(),
                vb(&canvas),
                vb(&id(0xb1, 1)),
                vi(0),
                vi(2900),
                vi(2900),
                vn(),
            ],
        ];
    }
    // Migration 14: no task has an estimate or a repeat yet.
    // Migration 20: no task has a reminder yet.
    // Migration 30: no task is a card yet.
    // Migration 31: so none has a card's details.
    for task in &mut tasks {
        task.extend([vn(), vn(), vn(), vn(), vn(), vn(), vn(), vn(), vn()]);
        task.extend([vn(), vt(""), vt(""), vb(&[]), vn()]);
    }
    tables.insert("task", tasks);
    tables.insert("completion", Vec::new());

    let mut sessions = Vec::new();
    if v >= 5 {
        sessions = vec![
            vec![
                vb(&id(0xf0, 1)),
                vt("pomodoro"),
                vn(),
                vi(3000),
                vi(1503000),
                vi(1500000),
                vt("completed"),
            ],
            vec![
                vb(&id(0xf0, 2)),
                vt("stopwatch"),
                vn(),
                vi(2000000),
                vi(2090000),
                vi(90000),
                vt("stopped"),
            ],
            vec![
                vb(&id(0xf0, 3)),
                vt("pomodoro"),
                vn(),
                vi(3000000),
                vn(),
                vi(60000),
                vn(),
            ],
        ];
    }
    tables.insert("session", sessions);

    // Migration 15: each one-task session keeps its whole time on that task.
    let session_tasks = if v >= 5 {
        vec![
            vec![vb(&id(0xf0, 1)), vb(&id(0xe0, 2)), vi(1500000)],
            vec![vb(&id(0xf0, 3)), vb(&id(0xe0, 1)), vi(60000)],
        ]
    } else {
        Vec::new()
    };
    tables.insert("session_task", session_tasks);

    let mut links = Vec::new();
    if v >= 5 {
        links = vec![
            vec![vb(&id(0xa0, 1)), vb(&id(0xe0, 1)), vn(), vb(&pages)],
            vec![vb(&id(0xa0, 2)), vb(&id(0xe0, 2)), vn(), vb(&pages)],
            vec![vb(&id(0xa0, 3)), vb(&id(0xe0, 2)), vn(), vb(&canvas)],
            vec![vb(&id(0xa0, 4)), vn(), vb(&id(0xf0, 1)), vb(&pages)],
            vec![vb(&id(0xa0, 5)), vn(), vb(&id(0xf0, 3)), vb(&pages)],
        ];
    }
    tables.insert("link", links);

    let timer = if v >= 5 {
        vec![vec![
            vi(1),
            vt("paused"),
            vt("pomodoro"),
            vt("focus"),
            vb(&id(0xf0, 3)),
            vn(),
            vi(60000),
            vi(1500000),
            vn(),
            vi(1),
            vi(3100000),
            vi(3100000),
            vi(0),
            vi(0),
        ]]
    } else {
        vec![vec![
            vi(1),
            vt("idle"),
            vt("pomodoro"),
            vn(),
            vn(),
            vn(),
            vi(0),
            vn(),
            vn(),
            vi(0),
            vi(0),
            vn(),
            vi(0),
            vi(0),
        ]]
    };
    tables.insert("timer", timer);

    let pick_tasks = if v >= 5 {
        vec![vec![vb(&id(0xe0, 1))]]
    } else {
        Vec::new()
    };
    tables.insert("timer_pick_task", pick_tasks);

    let picks = if v >= 5 {
        vec![vec![vb(&pages)]]
    } else {
        Vec::new()
    };
    tables.insert("timer_pick", picks);

    let prefs = if v >= 5 {
        vec![vec![
            vi(1),
            vi(30),
            vi(5),
            vi(20),
            vi(3),
            vi(15),
            vi(0),
            vi(1),
            vt("toast"),
            vi(1),
            vi(0),
            vi(0),
            // Migration 46: no playlist.
            vn(),
            vi(0),
        ]]
    } else {
        vec![vec![
            vi(1),
            vi(25),
            vi(5),
            vi(15),
            vi(4),
            vi(10),
            vi(1),
            vi(0),
            vt("toast"),
            vi(1),
            vi(0),
            vi(0),
            // Migration 46: no playlist.
            vn(),
            vi(0),
        ]]
    };
    tables.insert("prefs", prefs);

    let companion = if v >= 7 {
        vec![vec![vi(1), vi(0), vi(0), vt("Ctrl+Shift+K")]]
    } else {
        vec![vec![vi(1), vi(1), vi(1), vt("Ctrl+Alt+N")]]
    };
    tables.insert("companion", companion);

    let mut places = Vec::new();
    if v >= 7 {
        places.push(vec![vt("\\\\.\\DISPLAY2"), vi(1500), vi(20), vi(7000)]);
        places.push(vec![vt("\\\\.\\DISPLAY1"), vi(120), vi(840), vi(6000)]);
    }
    tables.insert("icon_place", places);

    let (tags, space_tags) = if v >= 8 {
        (
            vec![
                vec![vb(&id(0x70, 1)), vt("Work"), vi(8000), vn()],
                vec![vb(&id(0x70, 2)), vt("Études"), vi(8100), vn()],
            ],
            vec![
                vec![vb(&pages), vb(&id(0x70, 1))],
                vec![vb(&pages), vb(&id(0x70, 2))],
                vec![vb(&canvas), vb(&id(0x70, 1))],
            ],
        )
    } else {
        (Vec::new(), Vec::new())
    };
    let (mut tags, mut space_tags) = (tags, space_tags);
    if split {
        tags.push(vec![vb(&SCRATCH_TAG), vt("scratch"), vi(0), vn()]);
        for note in [id(0xb2, 1), id(0xb2, 2), DRAFT_NOTE.to_vec()] {
            space_tags.push(vec![vb(&note), vb(&SCRATCH_TAG)]);
        }
    }
    tables.insert("tag", tags);
    tables.insert("space_tag", space_tags);
    // Migration 25 moves schedules to one per cloze and adds suspended
    // cards; the walk seeds no card rows.
    tables.insert("card_cloze_schedule", Vec::new());
    tables.insert("card_suspended", Vec::new());
    // Migration 24's alt text, which no seeded image has.
    tables.insert("block_alt", Vec::new());
    // Migration 26's card colours, which no seeded card has.
    tables.insert("block_color", Vec::new());
    // Migration 27's box backgrounds, which no seeded box has.
    tables.insert("textbox_fill", Vec::new());
    // Migration 28's locks, which no seeded object has.
    tables.insert("locked", Vec::new());
    // Migration 30's board, which no seeded database has.
    tables.insert("board_column", Vec::new());
    // Migration 31's labels, which no seeded database has.
    tables.insert("board_label", Vec::new());
    // Migration 32's folders, which no seeded database has.
    tables.insert("folder", Vec::new());
    // Migration 36's list depth and quotes, which no seeded block has.
    tables.insert("block_depth", Vec::new());
    tables.insert("block_quote", Vec::new());
    // Migration 37's index of links between notes, and no seeded block
    // links a note.
    tables.insert("note_link", Vec::new());
    // Migration 38's note history, and no seeded note has a version.
    tables.insert("note_version", Vec::new());
    tables.insert("note_version_image", Vec::new());
    // Migration 40's dividers, callouts, tables, note cards, and link
    // cards, which no seeded block is, and other names and details, which
    // no seeded note has.
    for table in [
        "block_rule",
        "block_callout",
        "block_table",
        "block_embed",
        "block_link",
        "space_name",
        "space_detail",
    ] {
        tables.insert(table, Vec::new());
    }

    tables
}

/// The walk must not leave a table unchecked: every non-FTS table in the
/// latest schema has an expected row list.
fn check_tables_covered(
    conn: &Connection,
    v: usize,
    expected: &BTreeMap<&'static str, Vec<Vec<Value>>>,
) {
    let mut stmt = conn
        .prepare(
            "SELECT name FROM sqlite_schema
             WHERE type = 'table' AND name NOT LIKE 'sqlite_%'
             ORDER BY name",
        )
        .unwrap();
    let names: Vec<String> = stmt
        .query_map([], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    for name in &names {
        if name.contains("_fts") {
            continue;
        }
        assert!(
            expected.contains_key(name.as_str()),
            "v{v}: table {name} has no expected rows in the walk test"
        );
    }
    for table in expected.keys() {
        assert!(
            names.iter().any(|name| name == table),
            "v{v}: table {table} is missing after the upgrade"
        );
    }
}

#[test]
fn every_old_schema_upgrades_to_latest_keeping_every_row() {
    let latest = MIGRATIONS.len() as u32;
    for v in 1..MIGRATIONS.len() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", "ON").unwrap();
        build(&mut conn, v);
        seed(&conn, v);
        check_whole(&conn, v, "after seeding");

        migrate(&mut conn, MIGRATIONS)
            .unwrap_or_else(|e| panic!("v{v}: upgrading to the latest schema failed: {e:?}"));

        assert_eq!(
            user_version(&conn),
            latest,
            "v{v}: the file ends at the latest version"
        );
        check_whole(&conn, v, "after the full upgrade");

        let expected = expected(v);
        for (table, rows) in &expected {
            let mut want = rows.clone();
            want.sort_by_key(|row| format!("{row:?}"));
            assert_eq!(
                dump(&conn, table),
                want,
                "v{v}: every {table} row must survive with its meaning kept"
            );
        }
        check_tables_covered(&conn, v, &expected);
        check_fts(&conn, v);
    }
}

#[test]
fn every_single_step_keeps_the_database_whole() {
    for v in 1..MIGRATIONS.len() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", "ON").unwrap();
        build(&mut conn, v);
        seed(&conn, v);

        migrate(&mut conn, &MIGRATIONS[..=v])
            .unwrap_or_else(|e| panic!("v{v}: stepping to v{} failed: {e:?}", v + 1));

        assert_eq!(
            user_version(&conn),
            (v + 1) as u32,
            "v{v}: the step ends at v{}",
            v + 1
        );
        check_whole(&conn, v, &format!("after the step from v{v} to v{}", v + 1));
    }
}

fn pages_space(snapshot: &flumen_model::Snapshot) -> &flumen_model::Space {
    let id = SpaceId::from_bytes(&id(0x00, 0x0a)).unwrap();
    snapshot
        .spaces
        .iter()
        .find(|space| space.id() == id)
        .expect("the seeded Pages Space is loaded")
}

#[test]
fn the_app_open_path_upgrades_the_oldest_and_middle_versions() {
    for v in [1, 6, 10] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("flumen.db");
        {
            let mut conn = Connection::open(&path).unwrap();
            conn.pragma_update(None, "foreign_keys", "ON").unwrap();
            build(&mut conn, v);
            seed(&conn, v);
        }

        let (writer, snapshot) = crate::start(path.clone())
            .wait()
            .unwrap_or_else(|e| panic!("v{v}: the app could not open the old file: {e:?}"));

        let pages = pages_space(&snapshot);
        assert_eq!(
            pages.title().map(|title| title.as_str()),
            Some("Café notes ✓"),
            "v{v}: the app reads the oldest Space back"
        );
        assert_eq!(pages.layout(), Layout::Pages, "v{v}: its layout is kept");
        let canvas = snapshot
            .spaces
            .iter()
            .find(|space| space.id() == SpaceId::from_bytes(&id(0x00, 0x0b)).unwrap())
            .expect("the seeded Canvas Space is loaded");
        assert_eq!(canvas.layout(), Layout::Canvas, "v{v}: so is the other");
        assert_eq!(
            snapshot.ui.open_space(),
            Some(SpaceId::from_bytes(&id(0x00, 0x0a)).unwrap()),
            "v{v}: the saved open Space is kept"
        );

        if v >= 2 {
            let document = snapshot
                .open_document
                .as_ref()
                .expect("the open Space's document is loaded");
            let texts: Vec<&str> = document.iter().map(|(block, _)| block.text()).collect();
            assert!(
                texts.contains(&"Café notes"),
                "v{v}: the app reads the seeded blocks back: {texts:?}"
            );
        }
        if v >= 6 {
            let inbox = snapshot
                .inbox_document
                .as_ref()
                .expect("the Inbox's document is loaded");
            assert_eq!(
                inbox.iter().next().map(|(block, _)| block.text()),
                Some(""),
                "v{v}: migration 41 empties the Inbox"
            );
            let note = SpaceId::from_bytes(&id(0xb2, 1)).unwrap();
            assert_eq!(
                snapshot
                    .spaces
                    .iter()
                    .find(|space| space.id() == note)
                    .and_then(|space| space.title())
                    .map(|title| title.as_str()),
                Some("Call the plumber"),
                "v{v}: each capture is a note"
            );
        }
        if v >= 10 {
            let document = snapshot.open_document.as_ref().unwrap();
            let texts: Vec<&str> = document.iter().map(|(block, _)| block.text()).collect();
            assert!(
                texts.contains(&"Capital of France?\nParis"),
                "v{v}: the card survives: {texts:?}"
            );
            assert!(
                texts.contains(&"let answer = 42;"),
                "v{v}: the code block survives: {texts:?}"
            );
        }

        drop(writer);
        assert_eq!(
            file_version(&path),
            MIGRATIONS.len() as u32,
            "v{v}: the opened file is at the latest version"
        );
    }
}

#[test]
fn an_old_schema_backup_restores_and_upgrades() {
    // Restore preparation shares one process-wide job slot with the backup
    // tests, so this test must not run beside them.
    let _exclusive = crate::test_lock::exclusive();
    for v in [1, 6] {
        let temp = tempfile::tempdir().unwrap();
        let db_path = temp.path().join("flumen.db");
        {
            let mut conn = Connection::open(&db_path).unwrap();
            conn.pragma_update(None, "foreign_keys", "ON").unwrap();
            build(&mut conn, v);
            seed(&conn, v);
        }

        let data_dir = temp.path().join("BackupSource");
        let zip_path = temp.path().join(format!("old-v{v}.zip"));
        write_backup_zip(
            db_path,
            DbCopy {
                schema: v as u32,
                spaces: 2,
                images: Vec::new(),
                pdfs: Vec::new(),
            },
            &data_dir,
            &zip_path,
            Timestamp::from_millis(9000),
            None,
        )
        .unwrap_or_else(|e| panic!("v{v}: writing the old backup failed: {e:?}"));

        let info = crate::read_backup_info(&zip_path).unwrap();
        assert_eq!(info.schema, v as u32, "v{v}: the backup names its schema");

        let restored = temp.path().join("Restored");
        let prepared = crate::prepare_restore(&zip_path, &restored)
            .unwrap_or_else(|e| panic!("v{v}: restore refused an older schema: {e:?}"));
        assert_eq!(prepared.schema, v as u32);
        assert!(
            crate::finish_pending_restore(&restored).unwrap().is_some(),
            "v{v}: the restored folder is swapped into place"
        );

        let (writer, snapshot) = crate::start(restored.join("flumen.db"))
            .wait()
            .unwrap_or_else(|e| panic!("v{v}: the restored file did not open: {e:?}"));
        let pages = pages_space(&snapshot);
        assert_eq!(
            pages.title().map(|title| title.as_str()),
            Some("Café notes ✓"),
            "v{v}: the restored Space is read back"
        );
        if v >= 6 {
            let inbox = snapshot
                .inbox_document
                .as_ref()
                .expect("the restored Inbox is loaded");
            assert_eq!(
                inbox.iter().next().map(|(block, _)| block.text()),
                Some(""),
                "v{v}: migration 41 empties the Inbox"
            );
            let note = SpaceId::from_bytes(&id(0xb2, 1)).unwrap();
            assert_eq!(
                snapshot
                    .spaces
                    .iter()
                    .find(|space| space.id() == note)
                    .and_then(|space| space.title())
                    .map(|title| title.as_str()),
                Some("Call the plumber"),
                "v{v}: each restored capture is a note"
            );
        }
        drop(writer);

        assert_eq!(
            file_version(&restored.join("flumen.db")),
            MIGRATIONS.len() as u32,
            "v{v}: the restored file ends at the latest version"
        );
    }
}
