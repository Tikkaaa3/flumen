//! Note history: earlier versions of a note's document, kept by the storage
//! thread in `note_version` (migration 38).
//!
//! A version is the note's document rows as the file holds them, every
//! column of every table `load_document` reads, written as one deflated
//! blob. Reading one back fills an in-memory copy of those tables and runs
//! the same `load_document` over it, so a version comes back exactly as the
//! note would load, and a column a later migration adds takes its default.
//!
//! The blob holds the note's card too (its name, folder, tags, other names,
//! and details, see [`CARD_TABLES`]), so a rename, a move, or a tag change
//! is a change a version keeps, and restoring the version before it undoes
//! it. A version kept before Flumen kept cards has none, and restores the
//! document only; one kept before cards held other names and details
//! leaves the note's as they are.

use std::collections::{BTreeSet, HashSet};
use std::io::{Read, Write};

use flate2::Compression;
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use flumen_model::{
    AiAuthor, Document, FolderId, Layout, Space, SpaceId, TagId, Timestamp, VersionCard,
};
use rusqlite::types::{Value, ValueRef};
use rusqlite::{Connection, TransactionBehavior, params};
use sha2::{Digest, Sha256};

use crate::rows::load_document;

/// One earlier version of a note, as History lists it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct VersionInfo {
    pub id: VersionId,
    pub at: Timestamp,
    /// The version's stored size, compressed.
    pub size: u64,
    /// The AI app whose change this version holds, as "Claude Code", or
    /// `None` for your own.
    pub ai_app: Option<String>,
    /// The model the AI app said it runs, when it said one.
    pub ai_model: Option<String>,
}

/// An AI app's change made less than this after the first change the newest
/// version holds, by the same app and model, takes that version's place
/// instead of adding one, so a burst of edits is one version. The window
/// counts from the burst's first change and never moves, so at most this
/// much of one app's work folds into one version.
pub const AI_COALESCE_MS: i64 = 5 * 60 * 1000;

/// The most characters of an app's or a model's name a version keeps.
pub const AI_NAME_MAX: usize = 80;

/// An agent's name for itself, as a version keeps it: on one line, trimmed,
/// at most [`AI_NAME_MAX`] characters. `None` when nothing is left.
fn ai_name(raw: &str) -> Option<String> {
    let name: String = raw
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(AI_NAME_MAX)
        .collect();
    (!name.is_empty()).then_some(name)
}

/// `author` as a version keeps it; an app with no name is "AI app".
fn stored_author(author: &AiAuthor) -> AiAuthor {
    AiAuthor {
        app: ai_name(&author.app).unwrap_or_else(|| "AI app".to_owned()),
        model: author.model.as_deref().and_then(ai_name),
    }
}

/// A version's row in the file.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub struct VersionId(i64);

/// Each note's history keeps at most this many compressed bytes. The oldest
/// versions go first; the newest always stays.
pub const HISTORY_CAP: u64 = 10 * 1024 * 1024;

const HOUR: i64 = 3_600_000;
const DAY: i64 = 24 * HOUR;
const WEEK: i64 = 7 * DAY;
const MONTH: i64 = 30 * DAY;

/// Starts every body, so a blob that isn't one is never read as one.
const MAGIC: &[u8; 4] = b"FNV1";

/// The tables a version holds, each with the query that reads a note's
/// rows in a fixed order, so the same note always gives the same bytes.
///
/// A table or column added here changes every note's bytes, so each note
/// keeps one more version, once, at its next change. A version kept before
/// it holds no rows of a new table, and a new column takes its default when
/// it is read back, as migration 40's tables and box frame do.
const TABLES: &[(&str, &str)] = &[
    ("block", "SELECT * FROM block WHERE space = ?1 ORDER BY id"),
    (
        "block_alt",
        "SELECT t.* FROM block_alt AS t JOIN block ON block.id = t.block
         WHERE block.space = ?1 ORDER BY t.block",
    ),
    (
        "block_color",
        "SELECT t.* FROM block_color AS t JOIN block ON block.id = t.block
         WHERE block.space = ?1 ORDER BY t.block",
    ),
    (
        "block_depth",
        "SELECT t.* FROM block_depth AS t JOIN block ON block.id = t.block
         WHERE block.space = ?1 ORDER BY t.block",
    ),
    (
        "block_quote",
        "SELECT t.* FROM block_quote AS t JOIN block ON block.id = t.block
         WHERE block.space = ?1 ORDER BY t.block",
    ),
    (
        "block_rule",
        "SELECT t.* FROM block_rule AS t JOIN block ON block.id = t.block
         WHERE block.space = ?1 ORDER BY t.block",
    ),
    (
        "block_callout",
        "SELECT t.* FROM block_callout AS t JOIN block ON block.id = t.block
         WHERE block.space = ?1 ORDER BY t.block",
    ),
    (
        "block_table",
        "SELECT t.* FROM block_table AS t JOIN block ON block.id = t.block
         WHERE block.space = ?1 ORDER BY t.block",
    ),
    (
        "block_embed",
        "SELECT t.* FROM block_embed AS t JOIN block ON block.id = t.block
         WHERE block.space = ?1 ORDER BY t.block",
    ),
    (
        "block_link",
        "SELECT t.* FROM block_link AS t JOIN block ON block.id = t.block
         WHERE block.space = ?1 ORDER BY t.block",
    ),
    (
        "stroke",
        "SELECT * FROM stroke WHERE space = ?1 ORDER BY id",
    ),
    (
        "textbox",
        "SELECT * FROM textbox WHERE space = ?1 ORDER BY id",
    ),
    (
        "textbox_fill",
        "SELECT t.* FROM textbox_fill AS t JOIN textbox ON textbox.id = t.textbox
         WHERE textbox.space = ?1 ORDER BY t.textbox",
    ),
    ("shape", "SELECT * FROM shape WHERE space = ?1 ORDER BY id"),
    (
        "connection",
        "SELECT * FROM connection WHERE space = ?1 ORDER BY id",
    ),
    (
        "locked",
        "SELECT * FROM locked WHERE space = ?1 ORDER BY id",
    ),
];

/// The note's card, read like a table: its name, folder, the names of its
/// tags, and its other names and details, each in a fixed order. They are no document tables, so reading
/// a version back never fills them; [`card_of`] reads them instead. Tags go
/// by name, since a tag that no note carries any more is removed.
const CARD_TABLES: &[(&str, &str)] = &[
    (
        "note",
        "SELECT title, auto_title, folder FROM space WHERE id = ?1",
    ),
    (
        "note_tag",
        "SELECT tag.name FROM space_tag JOIN tag ON tag.id = space_tag.tag
         WHERE space_tag.space = ?1 ORDER BY tag.name, tag.id",
    ),
    (
        "note_name",
        "SELECT name FROM space_name WHERE space = ?1 ORDER BY ord",
    ),
    (
        "note_detail",
        "SELECT key, value FROM space_detail WHERE space = ?1 ORDER BY ord",
    ),
];

/// What of a note's card a version keeps, to tell when a change to the
/// note's row changed it: its name, whether that follows the first line,
/// its folder, its tags, and its other names and details.
pub(crate) type CardKey = (
    Option<String>,
    bool,
    Option<FolderId>,
    BTreeSet<TagId>,
    Vec<String>,
    Vec<(String, String)>,
);

pub(crate) fn card_key(space: &Space) -> CardKey {
    (
        space.title().map(|title| title.as_str().to_owned()),
        space.auto_title(),
        space.folder(),
        space.tags().clone(),
        space
            .names()
            .iter()
            .map(|name| name.as_str().to_owned())
            .collect(),
        space
            .details()
            .iter()
            .map(|detail| (detail.key().to_owned(), detail.value().to_owned()))
            .collect(),
    )
}

/// `space`'s card as the file holds it, `None` when it holds no such note.
pub(crate) fn stored_card_key(
    conn: &Connection,
    space: SpaceId,
) -> rusqlite::Result<Option<CardKey>> {
    let mut stmt =
        conn.prepare_cached("SELECT title, auto_title, folder FROM space WHERE id = ?1")?;
    let mut rows = stmt.query(params![space.to_bytes()])?;
    let Some(row) = rows.next()? else {
        return Ok(None);
    };
    let title: Option<String> = row.get(0)?;
    let auto_title: bool = row.get(1)?;
    let folder = row
        .get::<_, Option<Vec<u8>>>(2)?
        .and_then(|id| FolderId::from_bytes(&id));
    let mut stmt = conn.prepare_cached("SELECT tag FROM space_tag WHERE space = ?1")?;
    let tags = stmt
        .query_map(params![space.to_bytes()], |row| row.get::<_, Vec<u8>>(0))?
        .filter_map(|id| id.ok().and_then(|id| TagId::from_bytes(&id)))
        .collect();
    let mut stmt =
        conn.prepare_cached("SELECT name FROM space_name WHERE space = ?1 ORDER BY ord")?;
    let names = stmt
        .query_map(params![space.to_bytes()], |row| row.get::<_, String>(0))?
        .filter_map(Result::ok)
        .collect();
    let mut stmt =
        conn.prepare_cached("SELECT key, value FROM space_detail WHERE space = ?1 ORDER BY ord")?;
    let details = stmt
        .query_map(params![space.to_bytes()], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?
        .filter_map(Result::ok)
        .collect();
    Ok(Some((title, auto_title, folder, tags, names, details)))
}

/// `load_document` reads a canvas's view too. A version holds none, so its
/// copy of the table stays empty.
const EMPTY_TABLES: &[&str] = &["canvas_view"];

/// A note's rows, read and encoded, before compression.
pub(crate) struct Dump {
    bytes: Vec<u8>,
    hash: [u8; 32],
    rows: usize,
    images: BTreeSet<String>,
}

impl Dump {
    pub(crate) fn is_empty(&self) -> bool {
        self.rows == 0
    }
}

/// Reads `space`'s document rows and card from the file.
pub(crate) fn dump(conn: &Connection, space: SpaceId) -> rusqlite::Result<Dump> {
    let mut bytes = MAGIC.to_vec();
    let mut rows = 0;
    let mut images = BTreeSet::new();
    put_u32(&mut bytes, (TABLES.len() + CARD_TABLES.len()) as u32);
    for (table, sql) in TABLES.iter().chain(CARD_TABLES) {
        let mut stmt = conn.prepare_cached(sql)?;
        let names: Vec<String> = stmt.column_names().iter().map(|n| n.to_string()).collect();
        put_str(&mut bytes, table);
        put_u32(&mut bytes, names.len() as u32);
        for name in &names {
            put_str(&mut bytes, name);
        }
        let image = (*table == "block").then(|| names.iter().position(|n| n == "image"));
        let kind = names.iter().position(|n| n == "kind");
        let text = names.iter().position(|n| n == "text");
        let mut body = vec![];
        let mut count = 0u32;
        let mut query = stmt.query(params![space.to_bytes()])?;
        while let Some(row) = query.next()? {
            count += 1;
            for ix in 0..names.len() {
                put_value(&mut body, row.get_ref(ix)?);
            }
            if let Some(Some(ix)) = image
                && let ValueRef::Text(hash) = row.get_ref(ix)?
            {
                images.insert(String::from_utf8_lossy(hash).into_owned());
            }
            if *table == "block"
                && let (Some(kind), Some(text)) = (kind, text)
                && let ValueRef::Text(b"card") = row.get_ref(kind)?
                && let ValueRef::Text(text) = row.get_ref(text)?
            {
                crate::backup::card_text_images(&String::from_utf8_lossy(text), &mut images);
            }
        }
        put_u32(&mut bytes, count);
        bytes.extend(body);
        // A note with no document rows holds nothing yet, unless it held
        // something before: `keep` decides.
        if TABLES.iter().any(|(known, _)| known == table) {
            rows += count as usize;
        }
    }
    let hash = Sha256::digest(&bytes).into();
    Ok(Dump {
        bytes,
        hash,
        rows,
        images,
    })
}

/// `space`'s newest version, as `keep` compares it.
struct Newest {
    version: i64,
    at: i64,
    hash: Option<[u8; 32]>,
    ai_app: Option<String>,
    ai_model: Option<String>,
    /// When the burst this version holds began: its first change.
    ai_since: Option<i64>,
}

fn newest(conn: &Connection, space: SpaceId) -> rusqlite::Result<Option<Newest>> {
    let mut stmt = conn.prepare_cached(
        "SELECT version, at, hash, ai_app, ai_model, ai_since FROM note_version WHERE space = ?1
         ORDER BY at DESC, version DESC LIMIT 1",
    )?;
    let mut rows = stmt.query(params![space.to_bytes()])?;
    Ok(match rows.next()? {
        Some(row) => Some(Newest {
            version: row.get(0)?,
            at: row.get(1)?,
            hash: row.get::<_, Vec<u8>>(2)?.try_into().ok(),
            ai_app: row.get(3)?,
            ai_model: row.get(4)?,
            ai_since: row.get(5)?,
        }),
        None => None,
    })
}

/// Stores `dump` as `space`'s version at `at`, unless it is the newest
/// version already or holds nothing and the note has no history yet, then
/// thins `space`'s history. Returns
/// whether a version was stored. One transaction, so a kill keeps both or
/// neither.
///
/// `author` names the AI app whose change the dump holds. When the newest
/// version is that app's, with the same model, and its first change was
/// kept less than [`AI_COALESCE_MS`] ago, the dump takes its place, with `at`
/// as its time, instead of adding a version. The burst keeps its start, so
/// later changes never stretch it. The version before the app's first change
/// of the burst stays, so restoring it still undoes the whole burst.
pub(crate) fn keep(
    conn: &mut Connection,
    space: SpaceId,
    dump: Dump,
    at: Timestamp,
    author: Option<&AiAuthor>,
) -> rusqlite::Result<bool> {
    let author = author.map(stored_author);
    let author = author.as_ref();
    let newest = newest(conn, space)?;
    // A note that never held anything keeps no history. One emptied, such
    // as a canvas cleared of every box, keeps its empty state like any
    // other, so a restore past it can be undone back to it.
    if dump.is_empty() && newest.is_none() {
        return Ok(false);
    }
    if newest.as_ref().and_then(|n| n.hash) == Some(dump.hash) {
        return Ok(false);
    }
    let replaces = match (&newest, author) {
        (Some(newest), Some(author))
            if newest.ai_app.as_deref() == Some(author.app.as_str())
                && newest.ai_model == author.model
                && (0..AI_COALESCE_MS)
                    .contains(&(at.as_millis() - newest.ai_since.unwrap_or(newest.at))) =>
        {
            Some(newest.version)
        }
        _ => None,
    };
    let schema: u32 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
    let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
    encoder
        .write_all(&dump.bytes)
        .and_then(|()| encoder.flush())
        .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
    let body = encoder
        .finish()
        .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let exists: bool = tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM space WHERE id = ?1)",
        params![space.to_bytes()],
        |row| row.get(0),
    )?;
    if !exists {
        return Ok(false);
    }
    let version = match replaces {
        Some(version) => {
            tx.execute(
                "UPDATE note_version SET at = ?2, schema = ?3, hash = ?4, size = ?5, body = ?6
                 WHERE version = ?1",
                params![
                    version,
                    at.as_millis(),
                    schema,
                    dump.hash.to_vec(),
                    body.len() as i64,
                    body
                ],
            )?;
            tx.execute(
                "DELETE FROM note_version_image WHERE version = ?1",
                params![version],
            )?;
            version
        }
        None => {
            tx.execute(
                "INSERT INTO note_version
                     (space, at, schema, hash, size, body, ai_app, ai_model, ai_since)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    space.to_bytes(),
                    at.as_millis(),
                    schema,
                    dump.hash.to_vec(),
                    body.len() as i64,
                    body,
                    author.map(|a| a.app.as_str()),
                    author.and_then(|a| a.model.as_deref()),
                    author.map(|_| at.as_millis()),
                ],
            )?;
            tx.last_insert_rowid()
        }
    };
    for image in &dump.images {
        tx.execute(
            "INSERT OR IGNORE INTO note_version_image (version, image) VALUES (?1, ?2)",
            params![version, image],
        )?;
    }
    thin_space(&tx, space, at)?;
    tx.commit()?;
    Ok(true)
}

/// `space`'s versions, newest first.
pub(crate) fn list(conn: &Connection, space: SpaceId) -> rusqlite::Result<Vec<VersionInfo>> {
    let mut stmt = conn.prepare_cached(
        "SELECT version, at, size, ai_app, ai_model FROM note_version WHERE space = ?1
         ORDER BY at DESC, version DESC",
    )?;
    let rows = stmt.query_map(params![space.to_bytes()], |row| {
        Ok(VersionInfo {
            id: VersionId(row.get(0)?),
            at: Timestamp::from_millis(row.get(1)?),
            size: row.get::<_, i64>(2)?.max(0) as u64,
            ai_app: row.get(3)?,
            ai_model: row.get(4)?,
        })
    })?;
    rows.collect()
}

/// The notes with a version an AI app's change kept, for the Filter panel's
/// **Changed by AI**. A note whose AI versions thinning removed drops out.
pub(crate) fn changed_by_ai(conn: &Connection) -> rusqlite::Result<Vec<SpaceId>> {
    let mut stmt = conn.prepare_cached(
        "SELECT DISTINCT space FROM note_version WHERE ai_app IS NOT NULL ORDER BY space",
    )?;
    let rows = stmt.query_map([], |row| row.get::<_, Vec<u8>>(0))?;
    let mut spaces = vec![];
    for raw in rows {
        if let Some(space) = SpaceId::from_bytes(&raw?) {
            spaces.push(space);
        }
    }
    Ok(spaces)
}

/// Reads version `id` of `space` back as a document built for `layout`,
/// with the card it holds, `None` for a version kept before cards were.
/// `scratch` holds the in-memory copy of the document tables between reads.
pub(crate) fn read(
    conn: &Connection,
    scratch: &mut Option<Connection>,
    space: SpaceId,
    id: VersionId,
    layout: Layout,
) -> Result<(Document, Option<VersionCard>), String> {
    let sql = |e: rusqlite::Error| format!("note_version: {e}");
    let (of, schema, body): (Vec<u8>, u32, Vec<u8>) = conn
        .query_row(
            "SELECT space, schema, body FROM note_version WHERE version = ?1",
            params![id.0],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .map_err(sql)?;
    if of != space.to_bytes() {
        return Err(format!("version {} is not of note {space}", id.0));
    }
    read_body(
        conn,
        scratch,
        space,
        schema,
        &body,
        layout,
        &format!("version {}", id.0),
    )
}

/// A version's deflated `body`, kept at `schema`, read back as `read`
/// does. `what` names it in an error.
fn read_body(
    conn: &Connection,
    scratch: &mut Option<Connection>,
    space: SpaceId,
    schema: u32,
    body: &[u8],
    layout: Layout,
    what: &str,
) -> Result<(Document, Option<VersionCard>), String> {
    let sql = |e: rusqlite::Error| format!("note_version: {e}");
    let current: u32 = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(sql)?;
    if schema > current {
        return Err(format!("{what} was kept by a newer Flumen"));
    }
    let mut bytes = vec![];
    DeflateDecoder::new(body)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("{what}: {e}"))?;
    let tables = decode(&bytes).ok_or_else(|| format!("{what} does not parse"))?;
    if scratch.is_none() {
        *scratch = Some(scratch_tables(conn).map_err(sql)?);
    }
    let mem = scratch.as_mut().expect("made above");
    fill(mem, &tables).map_err(|e| format!("{what}: {e}"))?;
    let card = card_of(&tables).ok_or_else(|| format!("{what}: its card does not parse"))?;
    Ok((load_document(mem, space, layout)?, card))
}

/// Starts every pinned version, so a file that isn't one is never read as
/// one.
const PIN_MAGIC: &[u8; 4] = b"FPV1";

/// A pinned version of `space`: what the file holds of its document and
/// card now, as a file of its own that no thinning or burst of edits ever
/// changes, with the schema it was kept at and the images it shows. Its
/// name comes from what it holds, so pinning the same note twice gives
/// the same file. `None` when the note holds nothing.
pub(crate) fn pin(
    conn: &Connection,
    space: SpaceId,
) -> rusqlite::Result<Option<(String, Vec<u8>)>> {
    let dump = dump(conn, space)?;
    if dump.is_empty() {
        return Ok(None);
    }
    let schema: u32 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
    let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
    encoder
        .write_all(&dump.bytes)
        .and_then(|()| encoder.flush())
        .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
    let body = encoder
        .finish()
        .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
    let mut out = PIN_MAGIC.to_vec();
    put_u32(&mut out, schema);
    put_u32(&mut out, dump.images.len() as u32);
    for image in &dump.images {
        put_str(&mut out, image);
    }
    out.extend(body);
    let hash: String = dump.hash[..8].iter().map(|b| format!("{b:02x}")).collect();
    Ok(Some((format!("{space}-{hash}.version"), out)))
}

/// A pinned version's schema, images, and deflated body.
fn pin_parts(bytes: &[u8]) -> Option<(u32, Vec<String>, &[u8])> {
    let mut reader = Reader(bytes);
    if reader.take(4)? != PIN_MAGIC {
        return None;
    }
    let schema = reader.u32()?;
    let count = reader.u32()?;
    let images = (0..count)
        .map(|_| reader.str())
        .collect::<Option<Vec<_>>>()?;
    Some((schema, images, reader.0))
}

/// The images a pinned version shows, so cleaning up images keeps them.
pub(crate) fn pin_images(bytes: &[u8]) -> Option<Vec<String>> {
    pin_parts(bytes).map(|(_, images, _)| images)
}

/// A pinned version of `space` read back as `read` reads a version.
pub(crate) fn read_pin(
    conn: &Connection,
    scratch: &mut Option<Connection>,
    space: SpaceId,
    bytes: &[u8],
    layout: Layout,
) -> Result<(Document, Option<VersionCard>), String> {
    let (schema, _, body) =
        pin_parts(bytes).ok_or_else(|| "the pinned version does not parse".to_owned())?;
    read_body(
        conn,
        scratch,
        space,
        schema,
        body,
        layout,
        "the pinned version",
    )
}

/// The card the decoded `tables` hold: `Some(None)` when they hold none,
/// `None` when it doesn't parse.
fn card_of(tables: &[Table]) -> Option<Option<VersionCard>> {
    let rows = |name: &str| {
        tables
            .iter()
            .find(|(table, _, _)| table == name)
            .map(|(_, _, rows)| rows)
    };
    let Some(note) = rows("note") else {
        return Some(None);
    };
    let [title, auto_title, folder] = note.first()?.as_slice() else {
        return None;
    };
    let title = match title {
        Value::Null => None,
        Value::Text(title) => Some(title.clone()),
        _ => return None,
    };
    let auto_title = match auto_title {
        Value::Integer(flag) => *flag != 0,
        _ => return None,
    };
    let folder = match folder {
        Value::Null => None,
        Value::Blob(id) => Some(FolderId::from_bytes(id)?),
        _ => return None,
    };
    let mut tags = vec![];
    for row in rows("note_tag").into_iter().flatten() {
        match row.as_slice() {
            [Value::Text(name)] => tags.push(name.clone()),
            _ => return None,
        }
    }
    // A version kept before cards held other names and details has
    // neither table.
    let names = match rows("note_name") {
        None => None,
        Some(rows) => {
            let mut names = vec![];
            for row in rows {
                match row.as_slice() {
                    [Value::Text(name)] => names.push(name.clone()),
                    _ => return None,
                }
            }
            Some(names)
        }
    };
    let details = match rows("note_detail") {
        None => None,
        Some(rows) => {
            let mut details = vec![];
            for row in rows {
                match row.as_slice() {
                    [Value::Text(key), Value::Text(value)] => {
                        details.push((key.clone(), value.clone()))
                    }
                    _ => return None,
                }
            }
            Some(details)
        }
    };
    Some(Some(VersionCard {
        title,
        auto_title,
        folder,
        tags,
        names,
        details,
    }))
}

/// An in-memory database with the document tables, as the file defines them
/// now, and none of their triggers, which only keep the file's other tables
/// in step.
fn scratch_tables(conn: &Connection) -> rusqlite::Result<Connection> {
    let mem = Connection::open_in_memory()?;
    // The tables name the note and its other tables, which aren't here.
    mem.pragma_update(None, "foreign_keys", false)?;
    let names = TABLES
        .iter()
        .map(|(name, _)| *name)
        .chain(EMPTY_TABLES.iter().copied());
    for name in names {
        let create: String = conn.query_row(
            "SELECT sql FROM sqlite_schema WHERE type = 'table' AND name = ?1",
            params![name],
            |row| row.get(0),
        )?;
        mem.execute_batch(&create)?;
    }
    Ok(mem)
}

type Table = (String, Vec<String>, Vec<Vec<Value>>);

fn fill(mem: &mut Connection, tables: &[Table]) -> rusqlite::Result<()> {
    let tx = mem.transaction()?;
    for (name, _) in TABLES {
        tx.execute(&format!("DELETE FROM {name}"), [])?;
    }
    for (name, columns, rows) in tables {
        if !TABLES.iter().any(|(known, _)| known == name) || rows.is_empty() {
            continue;
        }
        let quoted: Vec<String> = columns
            .iter()
            .map(|c| format!("\"{}\"", c.replace('"', "\"\"")))
            .collect();
        let marks: Vec<String> = (1..=columns.len()).map(|n| format!("?{n}")).collect();
        let sql = format!(
            "INSERT INTO {name} ({}) VALUES ({})",
            quoted.join(", "),
            marks.join(", ")
        );
        let mut stmt = tx.prepare(&sql)?;
        for row in rows {
            stmt.execute(rusqlite::params_from_iter(row.iter()))?;
        }
    }
    tx.commit()
}

/// Thins `space`'s history as of `now`. Runs inside the caller's
/// transaction.
fn thin_space(conn: &Connection, space: SpaceId, now: Timestamp) -> rusqlite::Result<usize> {
    let mut stmt =
        conn.prepare_cached("SELECT version, at, size FROM note_version WHERE space = ?1")?;
    let kept: Vec<Kept> = stmt
        .query_map(params![space.to_bytes()], |row| {
            Ok(Kept {
                id: row.get(0)?,
                at: row.get(1)?,
                size: row.get::<_, i64>(2)?.max(0) as u64,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    let doomed = doomed(kept, now.as_millis(), HISTORY_CAP);
    for id in &doomed {
        conn.execute("DELETE FROM note_version WHERE version = ?1", params![id])?;
    }
    Ok(doomed.len())
}

/// Thins every note's history as of `now`, in one transaction.
pub(crate) fn thin_all(conn: &mut Connection, now: Timestamp) -> rusqlite::Result<usize> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let spaces: Vec<Vec<u8>> = {
        let mut stmt = tx.prepare("SELECT DISTINCT space FROM note_version")?;
        stmt.query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?
    };
    let mut removed = 0;
    for raw in spaces {
        let Some(space) = SpaceId::from_bytes(&raw) else {
            continue;
        };
        removed += thin_space(&tx, space, now)?;
    }
    tx.commit()?;
    Ok(removed)
}

/// A version as thinning sees it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Kept {
    pub(crate) id: i64,
    pub(crate) at: i64,
    pub(crate) size: u64,
}

/// The versions thinning removes as of `now`: it keeps every version from
/// the last day, then the newest of each hour for a week, then the newest of
/// each day for 30 days, and none older. Then, while what is kept is over
/// `cap` bytes, the oldest go. The newest version always stays.
pub(crate) fn doomed(mut versions: Vec<Kept>, now: i64, cap: u64) -> Vec<i64> {
    versions.sort_by(|a, b| b.at.cmp(&a.at).then(b.id.cmp(&a.id)));
    let mut hours = HashSet::new();
    let mut days = HashSet::new();
    let mut kept = vec![];
    let mut doomed = vec![];
    for (ix, version) in versions.into_iter().enumerate() {
        let age = now - version.at;
        let hour = hours.insert(version.at.div_euclid(HOUR));
        let day = days.insert(version.at.div_euclid(DAY));
        let keep = ix == 0
            || match age {
                age if age < DAY => true,
                age if age < WEEK => hour,
                age if age < MONTH => day,
                _ => false,
            };
        match keep {
            true => kept.push(version),
            false => doomed.push(version.id),
        }
    }
    let mut total: u64 = kept.iter().map(|v| v.size).sum();
    while total > cap && kept.len() > 1 {
        let oldest = kept.pop().expect("more than one is kept");
        total -= oldest.size;
        doomed.push(oldest.id);
    }
    doomed
}

fn put_u32(out: &mut Vec<u8>, value: u32) {
    out.extend(value.to_le_bytes());
}

fn put_str(out: &mut Vec<u8>, text: &str) {
    put_u32(out, text.len() as u32);
    out.extend(text.as_bytes());
}

fn put_value(out: &mut Vec<u8>, value: ValueRef) {
    match value {
        ValueRef::Null => out.push(0),
        ValueRef::Integer(n) => {
            out.push(1);
            out.extend(n.to_le_bytes());
        }
        ValueRef::Real(x) => {
            out.push(2);
            out.extend(x.to_bits().to_le_bytes());
        }
        ValueRef::Text(text) => {
            out.push(3);
            put_u32(out, text.len() as u32);
            out.extend(text);
        }
        ValueRef::Blob(blob) => {
            out.push(4);
            put_u32(out, blob.len() as u32);
            out.extend(blob);
        }
    }
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        if self.0.len() < n {
            return None;
        }
        let (head, rest) = self.0.split_at(n);
        self.0 = rest;
        Some(head)
    }

    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }

    fn u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }

    fn str(&mut self) -> Option<String> {
        let n = self.u32()? as usize;
        String::from_utf8(self.take(n)?.to_vec()).ok()
    }

    fn value(&mut self) -> Option<Value> {
        Some(match self.take(1)?[0] {
            0 => Value::Null,
            1 => Value::Integer(self.u64()? as i64),
            2 => Value::Real(f64::from_bits(self.u64()?)),
            3 => Value::Text(self.str()?),
            4 => {
                let n = self.u32()? as usize;
                Value::Blob(self.take(n)?.to_vec())
            }
            _ => return None,
        })
    }
}

fn decode(bytes: &[u8]) -> Option<Vec<Table>> {
    let mut reader = Reader(bytes);
    if reader.take(4)? != MAGIC {
        return None;
    }
    let count = reader.u32()?;
    let mut tables = vec![];
    for _ in 0..count {
        let name = reader.str()?;
        let width = reader.u32()? as usize;
        let columns = (0..width)
            .map(|_| reader.str())
            .collect::<Option<Vec<_>>>()?;
        let rows = reader.u32()?;
        let mut all = vec![];
        for _ in 0..rows {
            all.push(
                (0..width)
                    .map(|_| reader.value())
                    .collect::<Option<Vec<_>>>()?,
            );
        }
        tables.push((name, columns, all));
    }
    reader.0.is_empty().then_some(tables)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(id: i64, at: i64, size: u64) -> Kept {
        Kept { id, at, size }
    }

    fn sorted(mut ids: Vec<i64>) -> Vec<i64> {
        ids.sort();
        ids
    }

    #[test]
    fn a_version_from_before_cards_reads_with_none_and_a_broken_card_fails() {
        let doc = ("block".to_owned(), vec!["id".to_owned()], vec![]);
        assert_eq!(card_of(std::slice::from_ref(&doc)), Some(None));
        let note = |row: Vec<Value>| {
            (
                "note".to_owned(),
                vec!["title".into(), "auto_title".into(), "folder".into()],
                vec![row],
            )
        };
        let tags = (
            "note_tag".to_owned(),
            vec!["name".to_owned()],
            vec![vec![Value::Text("plan".into())]],
        );
        let card = card_of(&[
            doc.clone(),
            note(vec![
                Value::Text("Roadmap".into()),
                Value::Integer(0),
                Value::Null,
            ]),
            tags,
        ]);
        assert_eq!(
            card,
            Some(Some(VersionCard {
                title: Some("Roadmap".into()),
                auto_title: false,
                folder: None,
                tags: vec!["plan".into()],
                names: None,
                details: None,
            })),
            "a card kept before other names and details holds neither"
        );
        let names = (
            "note_name".to_owned(),
            vec!["name".to_owned()],
            vec![vec![Value::Text("Plan".into())]],
        );
        let details = (
            "note_detail".to_owned(),
            vec!["key".to_owned(), "value".to_owned()],
            vec![vec![
                Value::Text("status".into()),
                Value::Text("draft".into()),
            ]],
        );
        let named = note(vec![Value::Null, Value::Integer(1), Value::Null]);
        let card = card_of(&[doc.clone(), named.clone(), names, details]).flatten();
        assert_eq!(
            card.as_ref().and_then(|c| c.names.clone()),
            Some(vec!["Plan".into()])
        );
        assert_eq!(
            card.and_then(|c| c.details),
            Some(vec![("status".into(), "draft".into())])
        );
        let bad = (
            "note_detail".to_owned(),
            vec!["key".to_owned()],
            vec![vec![Value::Integer(1)]],
        );
        assert_eq!(card_of(&[doc.clone(), named, bad]), None);
        let broken = note(vec![Value::Integer(3), Value::Integer(0), Value::Null]);
        assert_eq!(card_of(&[doc, broken]), None);
    }

    #[test]
    fn the_last_day_stays_whole() {
        let now = 100 * DAY;
        let versions = (0..50).map(|n| v(n, now - n * 60_000, 10)).collect();
        assert!(doomed(versions, now, HISTORY_CAP).is_empty());
    }

    #[test]
    fn a_week_keeps_one_an_hour_and_a_month_one_a_day() {
        let now = 100 * DAY;
        let versions = vec![
            // Two days ago, in one hour: the newer one stays.
            v(1, now - 2 * DAY + 30 * 60_000, 10),
            v(2, now - 2 * DAY + 10 * 60_000, 10),
            // Ten days ago, in one day: the newer one stays.
            v(3, now - 10 * DAY + 2 * HOUR, 10),
            v(4, now - 10 * DAY + HOUR, 10),
            // Past 30 days, gone.
            v(5, now - 40 * DAY, 10),
        ];
        assert_eq!(sorted(doomed(versions, now, HISTORY_CAP)), vec![2, 4, 5]);
    }

    #[test]
    fn the_newest_version_always_stays() {
        let now = 100 * DAY;
        // Older than a month, and over the cap alone.
        let versions = vec![v(7, now - 90 * DAY, 50), v(6, now - 91 * DAY, 50)];
        assert_eq!(doomed(versions, now, 10), vec![6]);
    }

    #[test]
    fn the_cap_drops_the_oldest_first() {
        let now = 100 * DAY;
        let versions = (0..5).map(|n| v(n, now - n * 60_000, 4)).collect();
        // 5 x 4 bytes against a cap of 12: the two oldest go.
        assert_eq!(sorted(doomed(versions, now, 12)), vec![3, 4]);
    }

    #[test]
    fn a_body_round_trips_and_rejects_trailing_bytes() {
        let mut bytes = MAGIC.to_vec();
        put_u32(&mut bytes, 1);
        put_str(&mut bytes, "block");
        put_u32(&mut bytes, 2);
        put_str(&mut bytes, "id");
        put_str(&mut bytes, "text");
        put_u32(&mut bytes, 1);
        put_value(&mut bytes, ValueRef::Blob(&[1, 2, 3]));
        put_value(&mut bytes, ValueRef::Text(b"hi"));
        let tables = decode(&bytes).unwrap();
        assert_eq!(tables[0].0, "block");
        assert_eq!(
            tables[0].2,
            vec![vec![Value::Blob(vec![1, 2, 3]), Value::Text("hi".into())]]
        );
        bytes.push(0);
        assert!(decode(&bytes).is_none());
    }

    /// Migration 40's tables, which a version kept before it never holds.
    const SINCE_40: &[&str] = &[
        "block_rule",
        "block_callout",
        "block_table",
        "block_embed",
        "block_link",
    ];

    fn encode(tables: &[Table]) -> Vec<u8> {
        let mut bytes = MAGIC.to_vec();
        put_u32(&mut bytes, tables.len() as u32);
        for (name, columns, rows) in tables {
            put_str(&mut bytes, name);
            put_u32(&mut bytes, columns.len() as u32);
            for column in columns {
                put_str(&mut bytes, column);
            }
            put_u32(&mut bytes, rows.len() as u32);
            for row in rows {
                for value in row {
                    put_value(&mut bytes, ValueRef::from(value));
                }
            }
        }
        bytes
    }

    /// A file at the latest version holding one note space with one box.
    fn one_box() -> (Connection, SpaceId) {
        let mut conn = Connection::open_in_memory().unwrap();
        crate::migrate::migrate(&mut conn, crate::migrate::MIGRATIONS).unwrap();
        let mut bytes = [0u8; 16];
        bytes[0] = 0x01;
        bytes[1] = 0x90;
        bytes[15] = 0x0b;
        let space = SpaceId::from_bytes(&bytes).unwrap();
        let mut textbox = bytes;
        textbox[14] = 0xd0;
        let mut block = bytes;
        block[14] = 0xb0;
        conn.execute_batch("PRAGMA foreign_keys = ON").unwrap();
        conn.execute(
            "INSERT INTO space (id, layout, title, created_at, updated_at)
             VALUES (?1, 'canvas', 'Plan', 1000, 2000)",
            params![space.to_bytes()],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO textbox (id, space, x, y, width, seq) VALUES (?1, ?2, 10.0, 20.0, 300.0, 0)",
            params![textbox.to_vec(), space.to_bytes()],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO block (id, space, ord, kind, done, text, marks, textbox)
             VALUES (?1, ?2, X'80', 'p', 0, 'Ship it', '', ?3)",
            params![block.to_vec(), space.to_bytes(), textbox.to_vec()],
        )
        .unwrap();
        (conn, space)
    }

    #[test]
    fn an_emptied_note_keeps_a_version_and_one_never_filled_keeps_none() {
        let (mut conn, space) = one_box();
        // Before its box, the note held nothing: no version.
        conn.execute("DELETE FROM block", []).unwrap();
        conn.execute("DELETE FROM textbox", []).unwrap();
        let empty = dump(&conn, space).unwrap();
        assert!(empty.is_empty());
        assert!(!keep(&mut conn, space, empty, Timestamp::from_millis(1000), None).unwrap());
        assert!(list(&conn, space).unwrap().is_empty());
        drop(conn);

        let (mut conn, space) = one_box();
        let full = dump(&conn, space).unwrap();
        assert!(keep(&mut conn, space, full, Timestamp::from_millis(1000), None).unwrap());
        // Cleared of every box, it keeps that empty state too, so a restore
        // past it can come back to it.
        conn.execute("DELETE FROM block", []).unwrap();
        conn.execute("DELETE FROM textbox", []).unwrap();
        let emptied = dump(&conn, space).unwrap();
        assert!(emptied.is_empty());
        assert!(
            keep(
                &mut conn,
                space,
                emptied,
                Timestamp::from_millis(2000),
                None
            )
            .unwrap()
        );
        assert_eq!(list(&conn, space).unwrap().len(), 2);
    }

    #[test]
    fn a_version_holds_the_new_block_tables_and_a_box_frame() {
        let (conn, space) = one_box();
        let kept = decode(&dump(&conn, space).unwrap().bytes).unwrap();
        for table in SINCE_40 {
            assert!(
                kept.iter().any(|(name, _, _)| name == table),
                "a version holds {table}"
            );
        }
        let (_, columns, rows) = kept.iter().find(|(name, _, _)| name == "textbox").unwrap();
        let at = |column: &str| columns.iter().position(|c| c == column).unwrap();
        assert_eq!(rows[0][at("frame")], Value::Text("card".into()));
        assert_eq!(rows[0][at("min_height")], Value::Null);
    }

    #[test]
    fn a_version_kept_before_migration_40_reads_back_with_its_defaults() {
        let (conn, space) = one_box();
        // The version as Flumen kept it at schema 39: none of migration 40's
        // tables, and a box with no frame or least height.
        let mut tables = decode(&dump(&conn, space).unwrap().bytes).unwrap();
        tables.retain(|(name, _, _)| !SINCE_40.contains(&name.as_str()));
        for (name, columns, rows) in &mut tables {
            if name != "textbox" {
                continue;
            }
            let keep: Vec<bool> = columns
                .iter()
                .map(|c| c != "frame" && c != "min_height")
                .collect();
            columns.retain(|c| c != "frame" && c != "min_height");
            for row in rows.iter_mut() {
                let mut flags = keep.iter();
                row.retain(|_| *flags.next().unwrap());
            }
        }
        let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(&encode(&tables)).unwrap();
        let body = encoder.finish().unwrap();
        conn.execute(
            "INSERT INTO note_version (space, at, schema, hash, size, body)
             VALUES (?1, 1500, 39, ?2, ?3, ?4)",
            params![space.to_bytes(), vec![7u8; 32], body.len() as i64, body],
        )
        .unwrap();
        let version = VersionId(conn.last_insert_rowid());

        let mut scratch = None;
        let (document, card) = read(&conn, &mut scratch, space, version, Layout::Canvas).unwrap();
        assert_eq!(document.boxes().count(), 1, "the box comes back");
        assert_eq!(
            document.iter().map(|(b, _)| b.text()).collect::<Vec<_>>(),
            vec!["Ship it"]
        );
        assert_eq!(card.and_then(|card| card.title).as_deref(), Some("Plan"));
        let mem = scratch.as_ref().unwrap();
        let (frame, min_height): (String, Option<f64>) = mem
            .query_row("SELECT frame, min_height FROM textbox", [], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .unwrap();
        assert_eq!(
            (frame.as_str(), min_height),
            ("card", None),
            "an old box takes the card frame and no least height"
        );
        for table in SINCE_40 {
            let rows: i64 = mem
                .query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
                    row.get(0)
                })
                .unwrap();
            assert_eq!(rows, 0, "an old version holds no {table} rows");
        }
    }
}
