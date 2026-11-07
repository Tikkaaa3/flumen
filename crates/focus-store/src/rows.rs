//! The one place where SQL rows meet domain types, in both directions.

use focus_model::{
    Change, Layout, Lifecycle, Page, Snapshot, Space, SpaceId, Timestamp, Title, UiState,
};
use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::OpenError;
use crate::open::sql_error;

fn layout_key(layout: Layout) -> &'static str {
    match layout {
        Layout::Pages => "pages",
        Layout::Canvas => "canvas",
    }
}

fn layout_from_key(key: &str) -> Option<Layout> {
    [Layout::Pages, Layout::Canvas]
        .into_iter()
        .find(|layout| layout_key(*layout) == key)
}

/// Writes one full record. `layout` and `created_at` are in the insert and
/// never in the update. `INSERT OR REPLACE` would delete the old row and
/// slip past the layout trigger, so it is never used.
pub(crate) fn apply(conn: &Connection, change: &Change) -> rusqlite::Result<()> {
    match change {
        Change::Space(space) => {
            let trashed_at = match space.lifecycle() {
                Lifecycle::Active => None,
                Lifecycle::Trashed { at } => Some(at.as_millis()),
            };
            conn.prepare_cached(
                "INSERT INTO space (id, layout, title, created_at, updated_at, trashed_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT (id) DO UPDATE SET
                     title = excluded.title,
                     updated_at = excluded.updated_at,
                     trashed_at = excluded.trashed_at",
            )?
            .execute(params![
                space.id().to_bytes(),
                layout_key(space.layout()),
                space.title().map(Title::as_str),
                space.created_at().as_millis(),
                space.updated_at().as_millis(),
                trashed_at,
            ])?;
        }
        Change::Ui(ui) => {
            conn.prepare_cached(
                "INSERT INTO ui_state (id, page, open_space) VALUES (1, ?1, ?2)
                 ON CONFLICT (id) DO UPDATE SET
                     page = excluded.page,
                     open_space = excluded.open_space",
            )?
            .execute(params![
                ui.page().key(),
                ui.open_space().map(SpaceId::to_bytes),
            ])?;
        }
    }
    Ok(())
}

/// Parses every row into domain types. A row that doesn't parse is
/// `Corrupt`, with its table and ID in the reason.
pub(crate) fn load(conn: &Connection) -> Result<Snapshot, OpenError> {
    let mut stmt = conn
        .prepare("SELECT id, layout, title, created_at, updated_at, trashed_at FROM space")
        .map_err(sql_error)?;
    let mut rows = stmt.query([]).map_err(sql_error)?;
    let mut spaces = vec![];
    while let Some(row) = rows.next().map_err(sql_error)? {
        spaces.push(space_from_row(row)?);
    }

    let (page, open_space) = conn
        .query_row(
            "SELECT page, open_space FROM ui_state WHERE id = 1",
            [],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<Vec<u8>>>(1)?)),
        )
        .optional()
        .map_err(|e| corrupt(format!("ui_state: {e}")))?
        .ok_or_else(|| corrupt("ui_state has no row".into()))?;
    let page =
        Page::from_key(&page).ok_or_else(|| corrupt(format!("ui_state: unknown page {page:?}")))?;
    let open_space = open_space
        .map(|bytes| {
            SpaceId::from_bytes(&bytes)
                .ok_or_else(|| corrupt("ui_state: open_space is not 16 bytes".into()))
        })
        .transpose()?;

    Ok(Snapshot {
        spaces,
        ui: UiState::new(page, open_space),
    })
}

fn space_from_row(row: &Row) -> Result<Space, OpenError> {
    let raw_id: Vec<u8> = row.get(0).map_err(|e| corrupt(format!("space: {e}")))?;
    let id = SpaceId::from_bytes(&raw_id)
        .ok_or_else(|| corrupt(format!("space: id {raw_id:02x?} is not 16 bytes")))?;
    let bad = |what: String| corrupt(format!("space {id}: {what}"));
    let column = |e: rusqlite::Error| bad(e.to_string());

    let layout: String = row.get(1).map_err(column)?;
    let layout =
        layout_from_key(&layout).ok_or_else(|| bad(format!("unknown layout {layout:?}")))?;
    let title = match row.get::<_, Option<String>>(2).map_err(column)? {
        None => None,
        Some(text) => match Title::parse(&text) {
            Some(title) if title.as_str() == text => Some(title),
            _ => {
                return Err(bad(format!(
                    "title {text:?} is not trimmed single-line text"
                )));
            }
        },
    };
    let created_at = Timestamp::from_millis(row.get(3).map_err(column)?);
    let updated_at = Timestamp::from_millis(row.get(4).map_err(column)?);
    let lifecycle = match row.get::<_, Option<i64>>(5).map_err(column)? {
        None => Lifecycle::Active,
        Some(at) => Lifecycle::Trashed {
            at: Timestamp::from_millis(at),
        },
    };
    Space::from_stored(id, layout, title, lifecycle, created_at, updated_at)
        .ok_or_else(|| bad("a time comes before created_at".into()))
}

fn corrupt(reason: String) -> OpenError {
    OpenError::Corrupt { reason }
}
