//! The one place where SQL rows meet domain types, in both directions.

use focus_model::{
    Block, BlockId, BlockKind, BoxId, Change, Document, HeadingLevel, InkAnchor, InkColor,
    InkWidth, Layout, Lifecycle, Mark, MarkSpan, Marks, OrderKey, Page, Snapshot, Space, SpaceId,
    Stroke, StrokeId, TextBox, Timestamp, Title, UiState, Viewport,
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

/// The stored `kind` and `done` columns.
fn kind_key(kind: BlockKind) -> (&'static str, bool) {
    match kind {
        BlockKind::Paragraph => ("p", false),
        BlockKind::Heading(HeadingLevel::One) => ("h1", false),
        BlockKind::Heading(HeadingLevel::Two) => ("h2", false),
        BlockKind::Heading(HeadingLevel::Three) => ("h3", false),
        BlockKind::Bulleted => ("bullet", false),
        BlockKind::Numbered => ("number", false),
        BlockKind::Check { done } => ("check", done),
        BlockKind::Code => ("code", false),
    }
}

fn kind_from_key(key: &str, done: bool) -> Option<BlockKind> {
    let kind = match key {
        "p" => BlockKind::Paragraph,
        "h1" => BlockKind::Heading(HeadingLevel::One),
        "h2" => BlockKind::Heading(HeadingLevel::Two),
        "h3" => BlockKind::Heading(HeadingLevel::Three),
        "bullet" => BlockKind::Bulleted,
        "number" => BlockKind::Numbered,
        "check" => return Some(BlockKind::Check { done }),
        "code" => BlockKind::Code,
        _ => return None,
    };
    (!done).then_some(kind)
}

fn mark_key(mark: Mark) -> char {
    match mark {
        Mark::Bold => 'b',
        Mark::Italic => 'i',
        Mark::Code => 'c',
    }
}

/// Parses what `marks_text` writes. `None` for anything else.
fn spans_from_text(text: &str) -> Option<Vec<MarkSpan>> {
    if text.is_empty() {
        return Some(vec![]);
    }
    text.split(' ')
        .map(|token| {
            let mut chars = token.chars();
            let first = chars.next();
            let mark = Mark::ALL
                .into_iter()
                .find(|mark| Some(mark_key(*mark)) == first)?;
            let (start, end) = chars.as_str().split_once('-')?;
            Some(MarkSpan {
                start: start.parse().ok()?,
                end: end.parse().ok()?,
                mark,
            })
        })
        .collect()
}

/// Canonical spans as tokens such as `b0-5 i3-9`, readable in the sqlite3
/// shell. An empty string means no marks.
fn marks_text(marks: &Marks) -> String {
    let tokens: Vec<String> = marks
        .spans()
        .iter()
        .map(|span| format!("{}{}-{}", mark_key(span.mark), span.start, span.end))
        .collect();
    tokens.join(" ")
}

/// The stored `anchor`, `block`, `at`, `x`, and `y` columns. `block` and
/// `at` are null exactly when `x` and `y` aren't.
type AnchorColumns = (
    &'static str,
    Option<[u8; 16]>,
    Option<u32>,
    Option<f64>,
    Option<f64>,
);

fn anchor_key(anchor: InkAnchor) -> AnchorColumns {
    match anchor {
        InkAnchor::Text { block, at } => ("text", Some(block.to_bytes()), Some(at), None, None),
        InkAnchor::Margin { block, at } => ("margin", Some(block.to_bytes()), Some(at), None, None),
        InkAnchor::Canvas { origin: [x, y] } => {
            ("canvas", None, None, Some(f64::from(x)), Some(f64::from(y)))
        }
    }
}

/// Parses what `anchor_key` writes. `Err` names what doesn't fit.
fn anchor_from_key(
    key: &str,
    block: Option<Vec<u8>>,
    at: Option<i64>,
    origin: (Option<f64>, Option<f64>),
) -> Result<InkAnchor, String> {
    let in_text = |block: Option<Vec<u8>>, at: Option<i64>| {
        let raw = block.ok_or("block is null")?;
        let block = BlockId::from_bytes(&raw).ok_or(format!("block {raw:02x?} is not 16 bytes"))?;
        let at = at.ok_or("at is null")?;
        let at = u32::try_from(at).map_err(|_| format!("at {at} is out of range"))?;
        Ok::<_, String>((block, at))
    };
    match (key, origin) {
        ("text", _) => in_text(block, at).map(|(block, at)| InkAnchor::Text { block, at }),
        ("margin", _) => in_text(block, at).map(|(block, at)| InkAnchor::Margin { block, at }),
        ("canvas", (Some(x), Some(y))) => Ok(InkAnchor::Canvas {
            origin: [x as f32, y as f32],
        }),
        ("canvas", _) => Err("a canvas anchor has no origin".into()),
        _ => Err(format!("unknown anchor {key:?}")),
    }
}

fn width_key(width: InkWidth) -> &'static str {
    match width {
        InkWidth::Fine => "fine",
        InkWidth::Medium => "medium",
        InkWidth::Bold => "bold",
    }
}

fn width_from_key(key: &str) -> Option<InkWidth> {
    InkWidth::ALL.into_iter().find(|w| width_key(*w) == key)
}

fn color_key(color: InkColor) -> &'static str {
    match color {
        InkColor::Ink => "ink",
        InkColor::Red => "red",
        InkColor::Blue => "blue",
        InkColor::Green => "green",
    }
}

fn color_from_key(key: &str) -> Option<InkColor> {
    InkColor::ALL.into_iter().find(|c| color_key(*c) == key)
}

/// Little-endian `f32` pairs, 8 bytes a point.
fn points_blob(points: &[[f32; 2]]) -> Vec<u8> {
    points
        .iter()
        .flatten()
        .flat_map(|v| v.to_le_bytes())
        .collect()
}

/// Parses what `points_blob` writes. `None` for a length that isn't whole
/// points.
fn points_from_blob(blob: &[u8]) -> Option<Vec<[f32; 2]>> {
    if !blob.len().is_multiple_of(8) {
        return None;
    }
    let value = |bytes: &[u8]| f32::from_le_bytes(bytes.try_into().expect("4 bytes"));
    Some(
        blob.chunks_exact(8)
            .map(|point| [value(&point[..4]), value(&point[4..])])
            .collect(),
    )
}

/// Writes one full record. `layout`, `created_at`, a block's `space` and
/// `textbox`, and a box's `space` are in the insert and never in the update. `INSERT OR REPLACE` would delete the old row and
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
        Change::Block(block) => {
            let (kind, done) = kind_key(block.kind());
            conn.prepare_cached(
                "INSERT INTO block (id, space, ord, kind, done, text, marks, textbox)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                 ON CONFLICT (id) DO UPDATE SET
                     ord = excluded.ord,
                     kind = excluded.kind,
                     done = excluded.done,
                     text = excluded.text,
                     marks = excluded.marks",
            )?
            .execute(params![
                block.id().to_bytes(),
                block.space().to_bytes(),
                block.order().as_bytes(),
                kind,
                done,
                block.text(),
                marks_text(block.marks()),
                block.textbox().map(BoxId::to_bytes),
            ])?;
        }
        Change::BlockRemoved { id, .. } => {
            conn.prepare_cached("DELETE FROM block WHERE id = ?1")?
                .execute(params![id.to_bytes()])?;
        }
        Change::Stroke(stroke) => {
            let (anchor, block, at, x, y) = anchor_key(stroke.anchor());
            conn.prepare_cached(
                "INSERT INTO stroke (id, space, block, anchor, at, x, y, width, color, seq, points)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
                 ON CONFLICT (id) DO UPDATE SET
                     block = excluded.block,
                     anchor = excluded.anchor,
                     at = excluded.at,
                     x = excluded.x,
                     y = excluded.y,
                     width = excluded.width,
                     color = excluded.color,
                     seq = excluded.seq,
                     points = excluded.points",
            )?
            .execute(params![
                stroke.id().to_bytes(),
                stroke.space().to_bytes(),
                block,
                anchor,
                at,
                x,
                y,
                width_key(stroke.width()),
                color_key(stroke.color()),
                stroke.seq() as i64,
                points_blob(stroke.points()),
            ])?;
        }
        Change::StrokeRemoved { id, .. } => {
            conn.prepare_cached("DELETE FROM stroke WHERE id = ?1")?
                .execute(params![id.to_bytes()])?;
        }
        Change::TextBox(textbox) => {
            let [x, y] = textbox.origin();
            conn.prepare_cached(
                "INSERT INTO textbox (id, space, x, y, width, seq)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT (id) DO UPDATE SET
                     x = excluded.x,
                     y = excluded.y,
                     width = excluded.width,
                     seq = excluded.seq",
            )?
            .execute(params![
                textbox.id().to_bytes(),
                textbox.space().to_bytes(),
                f64::from(x),
                f64::from(y),
                f64::from(textbox.width()),
                textbox.seq() as i64,
            ])?;
        }
        Change::TextBoxRemoved { id, .. } => {
            conn.prepare_cached("DELETE FROM textbox WHERE id = ?1")?
                .execute(params![id.to_bytes()])?;
        }
        Change::View { space, view } => {
            let [x, y] = view.corner();
            conn.prepare_cached(
                "INSERT INTO canvas_view (space, x, y, zoom) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (space) DO UPDATE SET
                     x = excluded.x,
                     y = excluded.y,
                     zoom = excluded.zoom",
            )?
            .execute(params![
                space.to_bytes(),
                f64::from(x),
                f64::from(y),
                f64::from(view.zoom()),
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
        open_document: None,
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

/// Reads one Space's blocks, strokes, and on a canvas its boxes and view,
/// into a document built for `layout`. An error names the table and the id of what
/// doesn't parse.
pub(crate) fn load_document(
    conn: &Connection,
    space: SpaceId,
    layout: Layout,
) -> Result<Document, String> {
    let sql = |e: rusqlite::Error| format!("block: {e}");
    let mut stmt = conn
        .prepare_cached(
            "SELECT id, ord, kind, done, text, marks, textbox FROM block
             WHERE space = ?1 ORDER BY ord, id",
        )
        .map_err(sql)?;
    let mut rows = stmt.query(params![space.to_bytes()]).map_err(sql)?;
    let mut blocks = vec![];
    while let Some(row) = rows.next().map_err(sql)? {
        blocks.push(block_from_row(row, space)?);
    }

    let sql = |e: rusqlite::Error| format!("stroke: {e}");
    let mut stmt = conn
        .prepare_cached(
            "SELECT id, block, anchor, at, x, y, width, color, seq, points FROM stroke
             WHERE space = ?1 ORDER BY seq, id",
        )
        .map_err(sql)?;
    let mut rows = stmt.query(params![space.to_bytes()]).map_err(sql)?;
    let mut strokes = vec![];
    while let Some(row) = rows.next().map_err(sql)? {
        strokes.push(stroke_from_row(row, space)?);
    }
    let document = match layout {
        Layout::Pages => Document::pages(space, blocks, strokes),
        Layout::Canvas => Document::canvas(
            space,
            load_view(conn, space)?,
            load_boxes(conn, space)?,
            blocks,
            strokes,
        ),
    };
    document.map_err(|e| format!("document {space}: {e:?}"))
}

fn load_view(conn: &Connection, space: SpaceId) -> Result<Option<Viewport>, String> {
    let stored: Option<(f64, f64, f64)> = conn
        .prepare_cached("SELECT x, y, zoom FROM canvas_view WHERE space = ?1")
        .and_then(|mut stmt| {
            stmt.query_row(params![space.to_bytes()], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .optional()
        })
        .map_err(|e| format!("canvas_view {space}: {e}"))?;
    stored
        .map(|(x, y, zoom)| {
            Viewport::new([x as f32, y as f32], zoom as f32)
                .ok_or_else(|| format!("canvas_view {space}: ({x}, {y}) at {zoom} isn't a view"))
        })
        .transpose()
}

fn load_boxes(conn: &Connection, space: SpaceId) -> Result<Vec<TextBox>, String> {
    let sql = |e: rusqlite::Error| format!("textbox: {e}");
    let mut stmt = conn
        .prepare_cached(
            "SELECT id, x, y, width, seq FROM textbox WHERE space = ?1 ORDER BY seq, id",
        )
        .map_err(sql)?;
    let mut rows = stmt.query(params![space.to_bytes()]).map_err(sql)?;
    let mut boxes = vec![];
    while let Some(row) = rows.next().map_err(sql)? {
        boxes.push(box_from_row(row, space)?);
    }
    Ok(boxes)
}

fn box_from_row(row: &Row, space: SpaceId) -> Result<TextBox, String> {
    let raw_id: Vec<u8> = row.get(0).map_err(|e| format!("textbox: {e}"))?;
    let id = BoxId::from_bytes(&raw_id)
        .ok_or_else(|| format!("textbox: id {raw_id:02x?} is not 16 bytes"))?;
    let bad = |what: String| format!("textbox {id}: {what}");
    let column = |e: rusqlite::Error| bad(e.to_string());

    let x: f64 = row.get(1).map_err(column)?;
    let y: f64 = row.get(2).map_err(column)?;
    let width: f64 = row.get(3).map_err(column)?;
    let seq: i64 = row.get(4).map_err(column)?;
    let seq = u64::try_from(seq).map_err(|_| bad(format!("seq {seq} is negative")))?;
    TextBox::from_stored(id, space, [x as f32, y as f32], width as f32, seq)
        .map_err(|e| bad(format!("{e:?}")))
}

fn block_from_row(row: &Row, space: SpaceId) -> Result<Block, String> {
    let raw_id: Vec<u8> = row.get(0).map_err(|e| format!("block: {e}"))?;
    let id = BlockId::from_bytes(&raw_id)
        .ok_or_else(|| format!("block: id {raw_id:02x?} is not 16 bytes"))?;
    let bad = |what: String| format!("block {id}: {what}");
    let column = |e: rusqlite::Error| bad(e.to_string());

    let order = OrderKey::from_bytes(row.get(1).map_err(column)?)
        .ok_or_else(|| bad("ord is empty or ends in a zero byte".into()))?;
    let key: String = row.get(2).map_err(column)?;
    let done = match row.get::<_, i64>(3).map_err(column)? {
        0 => false,
        1 => true,
        other => return Err(bad(format!("done is {other}"))),
    };
    let kind = kind_from_key(&key, done)
        .ok_or_else(|| bad(format!("unknown kind {key:?} with done {done}")))?;
    let text: String = row.get(4).map_err(column)?;
    let marks: String = row.get(5).map_err(column)?;
    let spans =
        spans_from_text(&marks).ok_or_else(|| bad(format!("marks {marks:?} don't parse")))?;
    let marks = Marks::from_spans(&text, &spans).map_err(|e| bad(format!("marks: {e:?}")))?;
    let textbox = match row.get::<_, Option<Vec<u8>>>(6).map_err(column)? {
        None => None,
        Some(raw) => Some(
            BoxId::from_bytes(&raw)
                .ok_or_else(|| bad(format!("textbox {raw:02x?} is not 16 bytes")))?,
        ),
    };
    Block::from_stored(id, space, textbox, order, kind, text, marks)
        .map_err(|e| bad(format!("{e:?}")))
}

fn stroke_from_row(row: &Row, space: SpaceId) -> Result<Stroke, String> {
    let raw_id: Vec<u8> = row.get(0).map_err(|e| format!("stroke: {e}"))?;
    let id = StrokeId::from_bytes(&raw_id)
        .ok_or_else(|| format!("stroke: id {raw_id:02x?} is not 16 bytes"))?;
    let bad = |what: String| format!("stroke {id}: {what}");
    let column = |e: rusqlite::Error| bad(e.to_string());

    let block: Option<Vec<u8>> = row.get(1).map_err(column)?;
    let key: String = row.get(2).map_err(column)?;
    let at: Option<i64> = row.get(3).map_err(column)?;
    let origin = (row.get(4).map_err(column)?, row.get(5).map_err(column)?);
    let anchor = anchor_from_key(&key, block, at, origin).map_err(bad)?;
    let width: String = row.get(6).map_err(column)?;
    let width = width_from_key(&width).ok_or_else(|| bad(format!("unknown width {width:?}")))?;
    let color: String = row.get(7).map_err(column)?;
    let color = color_from_key(&color).ok_or_else(|| bad(format!("unknown color {color:?}")))?;
    let seq: i64 = row.get(8).map_err(column)?;
    let seq = u64::try_from(seq).map_err(|_| bad(format!("seq {seq} is negative")))?;
    let blob: Vec<u8> = row.get(9).map_err(column)?;
    let points = points_from_blob(&blob)
        .ok_or_else(|| bad(format!("points are {} bytes, not whole points", blob.len())))?;
    Stroke::from_stored(id, space, anchor, width, color, seq, points)
        .map_err(|e| bad(format!("{e:?}")))
}

fn corrupt(reason: String) -> OpenError {
    OpenError::Corrupt { reason }
}
