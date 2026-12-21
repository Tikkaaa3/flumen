//! The Rust half of migration 41, which turns each capture left in 1.0's
//! Inbox into a scratch note of its own. SQL can't title a note the way the
//! app does, or tell captures apart by the app's rule, so this reads the
//! Inbox and writes the plan into temporary tables; the migration's SQL then
//! does every write from them. Both run in the migration's one transaction,
//! so a kill at any point leaves version 40 and the Inbox as they were.
//!
//! This reads the schema as version 40 left it. It is frozen with the
//! migration: a later change to the app's rules must not change it.

use flumen_model::{SpaceId, Title};
use rusqlite::{Connection, params};

/// `FIRST_LINE_MAX` as migration 41 shipped.
const TITLE_CHARS_MAX: usize = 60;

/// The id of the note the capture box's unsent text becomes. Its bytes
/// spell "DRAFT" and then read as a UUIDv7's version and variant, as the
/// Inbox's id does.
pub(crate) const DRAFT_NOTE: [u8; 16] = [
    0x44, 0x52, 0x41, 0x46, 0x54, 0x00, 0x70, 0x00, 0x80, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01,
];

/// The id migration 41's SQL gives the scratch tag when the file has none.
/// Its bytes spell "SCRAT", the same way.
#[cfg(test)]
pub(crate) const SCRATCH_TAG: [u8; 16] = [
    0x53, 0x43, 0x52, 0x41, 0x54, 0x00, 0x70, 0x00, 0x80, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01,
];

/// One Inbox block as the plan needs it.
struct Row {
    id: [u8; 16],
    text: String,
    created_at: Option<i64>,
    /// An empty paragraph with nothing drawn on it and no kind of its own,
    /// which no note needs.
    blank: bool,
}

impl Row {
    /// 1.0's `Block::has_text`: a line of only spaces or control characters
    /// has none.
    fn has_text(&self) -> bool {
        self.text
            .chars()
            .any(|c| !c.is_control() && !c.is_whitespace())
    }
}

/// One note the plan makes.
struct Note {
    blocks: Vec<[u8; 16]>,
    /// The first block with text, which names the note.
    first_text: Option<String>,
    /// The capture's time, when it has one.
    created_at: Option<i64>,
    /// The latest time of any block in it.
    latest: Option<i64>,
}

impl Note {
    fn new() -> Note {
        Note {
            blocks: vec![],
            first_text: None,
            created_at: None,
            latest: None,
        }
    }

    fn take(&mut self, row: Row) {
        if row.has_text() && self.first_text.is_none() {
            self.first_text = Some(row.text);
            self.created_at = row.created_at;
        }
        self.latest = self.latest.max(row.created_at);
        self.blocks.push(row.id);
    }
}

/// Fills `temp.inbox_note`, `temp.inbox_move`, `temp.inbox_drop`, and
/// `temp.inbox_draft` for migration 41's SQL.
pub(crate) fn plan(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "DROP TABLE IF EXISTS temp.inbox_note;
         DROP TABLE IF EXISTS temp.inbox_move;
         DROP TABLE IF EXISTS temp.inbox_drop;
         DROP TABLE IF EXISTS temp.inbox_draft;
         CREATE TEMP TABLE inbox_note (
             id          BLOB    PRIMARY KEY,
             title       TEXT,
             created_at  INTEGER NOT NULL,
             updated_at  INTEGER NOT NULL
         );
         CREATE TEMP TABLE inbox_move (block BLOB PRIMARY KEY, note BLOB NOT NULL);
         CREATE TEMP TABLE inbox_drop (block BLOB PRIMARY KEY);
         CREATE TEMP TABLE inbox_draft (
             id          BLOB    PRIMARY KEY,
             note        BLOB    NOT NULL,
             ord         BLOB    NOT NULL,
             text        TEXT    NOT NULL,
             created_at  INTEGER NOT NULL
         );",
    )?;
    let inbox = SpaceId::INBOX.to_bytes();
    // A file without the Inbox has nothing to move; the load reports it.
    let Some(inbox_updated) = conn
        .query_row(
            "SELECT updated_at FROM space WHERE id = ?1",
            params![inbox],
            |row| row.get::<_, i64>(0),
        )
        .map(Some)
        .or_else(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => Ok(None),
            e => Err(e),
        })?
    else {
        return Ok(());
    };

    let rows = inbox_rows(conn, &inbox)?;
    let mut notes: Vec<Note> = vec![];
    let mut before_first: Vec<Row> = vec![];
    let mut dropped: Vec<[u8; 16]> = vec![];
    let mut previous: Option<(bool, Option<i64>)> = None;
    for row in rows {
        // `Document::capture_at`: neighbouring blocks with text that share
        // one time are one capture, and a block with no time is one alone.
        let starts = row.has_text()
            && !matches!(
                (previous, row.created_at),
                (Some((true, Some(before))), Some(at)) if before == at
            );
        previous = Some((row.has_text(), row.created_at));
        if starts {
            let mut note = Note::new();
            // Images and the like above the first capture go with it.
            for row in before_first.drain(..) {
                note.take(row);
            }
            note.take(row);
            notes.push(note);
        } else if row.blank {
            dropped.push(row.id);
        } else {
            match notes.last_mut() {
                // Whatever has no text of its own, as an image, stays with
                // the capture above it.
                Some(note) => note.take(row),
                None => before_first.push(row),
            }
        }
    }
    if !before_first.is_empty() {
        // An Inbox holding no capture, only images: one note keeps them.
        let mut note = Note::new();
        for row in before_first {
            note.take(row);
        }
        notes.push(note);
    }

    for note in &notes {
        let created = note.created_at.or(note.latest).unwrap_or(inbox_updated);
        let updated = note.latest.unwrap_or(created).max(created);
        let id = free_id(conn, &note.blocks[0])?;
        let title = note.first_text.as_deref().and_then(title_of);
        conn.execute(
            "INSERT INTO temp.inbox_note (id, title, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4)",
            params![id, title, created, updated],
        )?;
        for block in &note.blocks {
            conn.execute(
                "INSERT INTO temp.inbox_move (block, note) VALUES (?1, ?2)",
                params![block, id],
            )?;
        }
    }
    for block in dropped {
        conn.execute(
            "INSERT INTO temp.inbox_drop (block) VALUES (?1)",
            params![block],
        )?;
    }
    plan_draft(conn, inbox_updated)
}

/// The capture box's unsent text, which Flumen never shows, becomes a scratch
/// note of its own: a paragraph per line that isn't blank, as a capture of
/// it would have been.
fn plan_draft(conn: &Connection, at: i64) -> rusqlite::Result<()> {
    let draft: String = conn
        .query_row(
            "SELECT capture_draft FROM ui_state WHERE id = 1",
            [],
            |row| row.get(0),
        )
        .or_else(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => Ok(String::new()),
            e => Err(e),
        })?;
    let lines = capture_lines(&draft);
    let Some(first) = lines.first() else {
        return Ok(());
    };
    let note = free_id(conn, &DRAFT_NOTE)?;
    conn.execute(
        "INSERT INTO temp.inbox_note (id, title, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?3)",
        params![note, title_of(first), at],
    )?;
    for (n, line) in lines.iter().enumerate() {
        // A draft can't reach 2^32 lines: the text would be over 4 GB.
        let n = u32::try_from(n).unwrap_or(u32::MAX).to_be_bytes();
        let mut id = DRAFT_NOTE;
        id[0] = b'd';
        id[12..].copy_from_slice(&n);
        // Order keys 80 nn nn nn nn 01: in line order, never ending in 00.
        let ord = [0x80, n[0], n[1], n[2], n[3], 0x01];
        conn.execute(
            "INSERT INTO temp.inbox_draft (id, note, ord, text, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![id, note, ord, line, at],
        )?;
    }
    Ok(())
}

fn inbox_rows(conn: &Connection, inbox: &[u8; 16]) -> rusqlite::Result<Vec<Row>> {
    let mut stmt = conn.prepare(
        "SELECT id, text, created_at,
             kind = 'p'
                 AND NOT EXISTS (SELECT 1 FROM stroke WHERE stroke.block = block.id)
                 AND NOT EXISTS (SELECT 1 FROM block_rule WHERE block_rule.block = block.id)
                 AND NOT EXISTS (SELECT 1 FROM block_embed WHERE block_embed.block = block.id)
                 AND NOT EXISTS (SELECT 1 FROM task WHERE task.line_block = block.id)
         FROM block WHERE space = ?1 ORDER BY ord, id",
    )?;
    stmt.query_map(params![inbox], |row| {
        let mut row = Row {
            id: row.get(0)?,
            text: row.get(1)?,
            created_at: row.get(2)?,
            // A bare paragraph so far. Blank only if it is empty: a line of
            // spaces names no note, but it stays with its capture.
            blank: row.get(3)?,
        };
        row.blank = row.blank && row.text.is_empty();
        Ok(row)
    })?
    .collect()
}

/// `wanted` as a new note's id unless a note has it already. Then the
/// first free id that differs from it only in its two bytes before last,
/// so the same file always gets the same ids.
fn free_id(conn: &Connection, wanted: &[u8; 16]) -> rusqlite::Result<Vec<u8>> {
    let taken = |id: &[u8]| -> rusqlite::Result<bool> {
        conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM space WHERE id = ?1)
                 OR EXISTS (SELECT 1 FROM temp.inbox_note WHERE id = ?1)",
            params![id],
            |row| row.get(0),
        )
    };
    let mut id = *wanted;
    let start = u16::from_be_bytes([wanted[12], wanted[13]]);
    for step in 0..=u16::MAX {
        let [hi, lo] = start.wrapping_add(step).to_be_bytes();
        id[12] = hi;
        id[13] = lo;
        if !taken(&id)? {
            return Ok(id.to_vec());
        }
    }
    // 65,536 notes holding every neighbour of one block's id can't happen;
    // failing keeps the file at version 40.
    Err(rusqlite::Error::InvalidQuery)
}

/// A note's name from its first text, as the app named a note after its
/// first line when migration 41 shipped.
pub(crate) fn title_of(text: &str) -> Option<String> {
    let line = text
        .split(['\n', '\r', '\u{2028}', '\u{2029}'])
        .find(|line| line.chars().any(|c| !c.is_whitespace() && !c.is_control()))?;
    Title::parse(&cut(&line.replace('\t', " "))).map(|title| title.as_str().to_owned())
}

/// `line` cut to `TITLE_CHARS_MAX` characters at the last word that fits,
/// or mid-word when one word is longer.
fn cut(line: &str) -> String {
    let line = line.trim();
    if line.chars().count() <= TITLE_CHARS_MAX {
        return line.to_owned();
    }
    let head: String = line.chars().take(TITLE_CHARS_MAX).collect();
    let next = line.chars().nth(TITLE_CHARS_MAX);
    if next.is_some_and(char::is_whitespace) {
        return head;
    }
    match head.rfind(char::is_whitespace) {
        Some(at) if at > 0 => head[..at].to_owned(),
        _ => head,
    }
}

/// The lines a capture keeps, as 1.0's capture box split them.
fn capture_lines(text: &str) -> Vec<String> {
    text.split(['\n', '\r'])
        .map(|line| {
            let flat: String = line
                .chars()
                .map(|c| if c.is_control() { ' ' } else { c })
                .collect();
            flat.trim_end().to_owned()
        })
        .filter(|line| !line.trim().is_empty())
        .collect()
}
