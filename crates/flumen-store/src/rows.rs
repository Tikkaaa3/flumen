//! The one place where SQL rows meet domain types, in both directions.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::num::NonZeroU32;

use flumen_model::{
    Block, BlockId, BlockKind, BoxFill, BoxFrame, BoxId, BoxSide, CardSchedule, Change, CodeLang,
    Companion, ConnectionId, Dash, Day, Document, End, EndAt, Ending, Fill, FocusSession, Grade,
    Gradient, GradientDir, GroupId, Head, HeadingLevel, IconOffset, IconPlace, Image, ImageFit,
    ImageHash, ImageWidth, InkAnchor, InkColor, InkWidth, Interval, Layout, Lifecycle, Line,
    LineStyle, Link, LinkFrom, LinkId, Look, Mark, MarkSpan, Marks, Mode, MonitorKey, OrderKey,
    Page, PdfFile, PenKind, Phase, Picks, PixelSize, Playlist, Prefs, Reminder, ReminderMode,
    Rough, Run, SessionId, Shape, ShapeId, ShapeKind, Snapshot, Space, SpaceId, State, Stroke,
    StrokeId, StrokeLook, Tag, TagColor, TagId, TagName, Task, TaskId, TasksView, TextBox, Timer,
    Timestamp, Tint, Title, UiState, Viewport,
};
use flumen_model::{BoxText, Callout, CalloutLook, CalloutName, Table, TextAlign, TextSize};
use flumen_model::{
    Calendar, CalendarEntry, CalendarId, CalendarSource, EventState, GoogleAccount, Synced,
    TaskEvent,
};
use flumen_model::{Card, Column, ColumnId, Label, LabelId, decode_steps, encode_steps};
use flumen_model::{Completion, CompletionId, Estimate, Markup, MarkupKind, PdfMarks, Repeat};
use flumen_model::{Cover, Detail, Folder, FolderId};
use flumen_model::{LinkSpan, LinkTarget, MAX_DEPTH, StoredNoteLink, WebUrl};
use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::OpenError;
use crate::open::sql_error;

/// What `space.layout` holds. A PDF note's row says `pages`, and its `pdf`
/// row makes it a PDF (see migration 17).
fn layout_key(layout: Layout) -> &'static str {
    match layout {
        Layout::Pages | Layout::Pdf => "pages",
        Layout::Canvas => "canvas",
    }
}

/// The layout a space row and whether it has a `pdf` row give.
fn layout_from_key(key: &str, pdf: bool) -> Option<Layout> {
    match (key, pdf) {
        ("pages", true) => Some(Layout::Pdf),
        ("pages", false) => Some(Layout::Pages),
        ("canvas", false) => Some(Layout::Canvas),
        _ => None,
    }
}

/// The stored `kind`, `lang`, and `done` columns. A quote is a paragraph
/// with a `block_quote` row, a divider one with a `block_rule` row, a
/// callout one with a `block_callout` row, a table one with a
/// `block_table` row, a note card one with a `block_embed` row, and a link
/// card one with a `block_link` row.
fn kind_key(kind: BlockKind) -> (&'static str, Option<&'static str>, bool) {
    match kind {
        BlockKind::Paragraph
        | BlockKind::Quote
        | BlockKind::Divider
        | BlockKind::Callout(_)
        | BlockKind::Table(_)
        | BlockKind::NoteCard { .. }
        | BlockKind::LinkCard => ("p", None, false),
        BlockKind::Heading(HeadingLevel::One) => ("h1", None, false),
        BlockKind::Heading(HeadingLevel::Two) => ("h2", None, false),
        BlockKind::Heading(HeadingLevel::Three) => ("h3", None, false),
        BlockKind::Bulleted => ("bullet", None, false),
        BlockKind::Numbered => ("number", None, false),
        BlockKind::Check { done } => ("check", None, done),
        BlockKind::Code(lang) => ("code", Some(lang.key()), false),
        BlockKind::Card => ("card", None, false),
        BlockKind::Image { .. } => ("image", None, false),
    }
}

/// The stored `image`, `image_w`, `image_h`, and `width` columns. All are
/// null but on an image, and `width` is null on a canvas image too.
type ImageColumns = (Option<String>, Option<i64>, Option<i64>, Option<i64>);

const NO_IMAGE: ImageColumns = (None, None, None, None);

fn image_key(kind: BlockKind) -> ImageColumns {
    let BlockKind::Image { image, fit } = kind else {
        return NO_IMAGE;
    };
    let width = match fit {
        ImageFit::Box => None,
        ImageFit::Own(width) => Some(i64::from(width.units())),
    };
    (
        Some(image.hash.to_hex()),
        Some(i64::from(image.size.width.get())),
        Some(i64::from(image.size.height.get())),
        width,
    )
}

fn image_from_key((hash, w, h, width): ImageColumns) -> Option<BlockKind> {
    let pixels = |n: Option<i64>| NonZeroU32::new(u32::try_from(n?).ok()?);
    let size = PixelSize {
        width: pixels(w)?,
        height: pixels(h)?,
    };
    let fit = match width {
        None => ImageFit::Box,
        Some(units) => ImageFit::Own(ImageWidth::from_stored(u16::try_from(units).ok()?)?),
    };
    let hash = ImageHash::parse(&hash?)?;
    Some(BlockKind::Image {
        image: Image { hash, size },
        fit,
    })
}

fn kind_from_key(
    key: &str,
    lang: Option<&str>,
    done: bool,
    image: ImageColumns,
) -> Option<BlockKind> {
    if key == "image" {
        return (lang.is_none() && !done)
            .then(|| image_from_key(image))
            .flatten();
    }
    if image != NO_IMAGE {
        return None;
    }
    let kind = match (key, lang) {
        ("p", None) => BlockKind::Paragraph,
        ("h1", None) => BlockKind::Heading(HeadingLevel::One),
        ("h2", None) => BlockKind::Heading(HeadingLevel::Two),
        ("h3", None) => BlockKind::Heading(HeadingLevel::Three),
        ("bullet", None) => BlockKind::Bulleted,
        ("number", None) => BlockKind::Numbered,
        ("check", None) => return Some(BlockKind::Check { done }),
        ("code", Some(lang)) => BlockKind::Code(CodeLang::parse(lang)?),
        ("card", None) => BlockKind::Card,
        _ => return None,
    };
    (!done).then_some(kind)
}

fn mark_key(mark: Mark) -> char {
    match mark {
        Mark::Bold => 'b',
        Mark::Italic => 'i',
        Mark::Code => 'c',
        Mark::Highlight => 'h',
        Mark::Strike => 's',
    }
}

/// Parses what `marks_text` writes: its mark spans and its links. `None`
/// for anything else.
fn spans_from_text(text: &str) -> Option<(Vec<MarkSpan>, Vec<LinkSpan>)> {
    if text.is_empty() {
        return Some((vec![], vec![]));
    }
    let (links, spans): (Vec<&str>, Vec<&str>) = text
        .split(' ')
        .partition(|token| token.starts_with('l') || token.starts_with('n'));
    let links = links
        .into_iter()
        .map(|token| {
            let (range, to) = token[1..].split_once(':')?;
            let (start, end) = range.split_once('-')?;
            let target = match token.as_bytes()[0] {
                b'n' => LinkTarget::Note(note_from_key(to)?),
                _ => LinkTarget::Web(WebUrl::parse(to).filter(|u| u.as_str() == to)?),
            };
            Some(LinkSpan {
                start: start.parse().ok()?,
                end: end.parse().ok()?,
                target,
            })
        })
        .collect::<Option<Vec<_>>>()?;
    let spans = spans
        .into_iter()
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
        .collect::<Option<Vec<_>>>()?;
    Some((spans, links))
}

/// Canonical spans as tokens such as `b0-5 i3-9`, then each link in order:
/// a web link as `l0-5:https://...` and a note link as `n0-5:` and the
/// note's id in 32 lowercase hex digits, readable in the sqlite3 shell. An
/// address holds no space, so each stays one token, and the first letter
/// tells the two apart, so neither can read as the other. An empty string
/// means no marks.
pub(crate) fn marks_text(marks: &Marks) -> String {
    let tokens: Vec<String> = marks
        .spans()
        .iter()
        .map(|span| format!("{}{}-{}", mark_key(span.mark), span.start, span.end))
        .chain(marks.links().iter().map(|link| match &link.target {
            LinkTarget::Web(url) => format!("l{}-{}:{}", link.start, link.end, url.as_str()),
            LinkTarget::Note(space) => {
                format!("n{}-{}:{}", link.start, link.end, note_key(*space))
            }
        }))
        .collect();
    tokens.join(" ")
}

/// A note link's target as its token writes it: 32 lowercase hex digits.
pub(crate) fn note_key(space: SpaceId) -> String {
    space
        .to_bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Parses what `note_key` writes, and nothing else.
fn note_from_key(key: &str) -> Option<SpaceId> {
    if key.len() != 32 || !key.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return None;
    }
    let bytes: Vec<u8> = (0..16)
        .map(|ix| u8::from_str_radix(&key[ix * 2..ix * 2 + 2], 16).ok())
        .collect::<Option<_>>()?;
    SpaceId::from_bytes(&bytes)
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

/// A speed-varied stroke's widths, little-endian `f32`s, or `NULL` for a
/// stroke of one width.
fn pace_blob(pace: &[f32]) -> Option<Vec<u8>> {
    (!pace.is_empty()).then(|| pace.iter().flat_map(|v| v.to_le_bytes()).collect())
}

/// Parses what `pace_blob` writes. A length that isn't whole widths reads as
/// one width all along, which costs the stroke its varied width and no more.
fn pace_from_blob(blob: Option<Vec<u8>>) -> Vec<f32> {
    let Some(blob) = blob.filter(|blob| blob.len().is_multiple_of(4)) else {
        return vec![];
    };
    blob.chunks_exact(4)
        .map(|bytes| f32::from_le_bytes(bytes.try_into().expect("4 bytes")))
        .collect()
}

/// What a line's end writes: its box, its shape, its side, and its free place.
type EndColumns = (
    Option<[u8; 16]>,
    Option<[u8; 16]>,
    Option<&'static str>,
    Option<f64>,
    Option<f64>,
);

fn end_columns(at: EndAt) -> EndColumns {
    match at {
        EndAt::Box { textbox, side } => {
            (Some(textbox.to_bytes()), None, Some(side.key()), None, None)
        }
        EndAt::Shape { shape, side } => {
            (None, Some(shape.to_bytes()), Some(side.key()), None, None)
        }
        EndAt::Free { at: [x, y] } => (None, None, None, Some(f64::from(x)), Some(f64::from(y))),
    }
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

fn mode_key(mode: Mode) -> &'static str {
    match mode {
        Mode::Pomodoro => "pomodoro",
        Mode::Stopwatch => "stopwatch",
        Mode::Countdown => "countdown",
    }
}

fn mode_from_key(key: &str) -> Option<Mode> {
    Mode::ALL.into_iter().find(|mode| mode_key(*mode) == key)
}

fn ending_key(ending: Ending) -> &'static str {
    match ending {
        Ending::Completed => "completed",
        Ending::Stopped => "stopped",
    }
}

fn ending_from_key(key: &str) -> Option<Ending> {
    [Ending::Completed, Ending::Stopped]
        .into_iter()
        .find(|ending| ending_key(*ending) == key)
}

fn phase_key(phase: Phase) -> &'static str {
    match phase {
        Phase::Focus => "focus",
        Phase::ShortBreak => "short",
        Phase::LongBreak => "long",
    }
}

fn phase_from_key(key: &str) -> Option<Phase> {
    [Phase::Focus, Phase::ShortBreak, Phase::LongBreak]
        .into_iter()
        .find(|phase| phase_key(*phase) == key)
}

/// The stored `state`, `phase`, `session`, `since`, `banked_ms`, and
/// `length_ms` columns.
type TimerColumns = (
    &'static str,
    Option<&'static str>,
    Option<[u8; 16]>,
    Option<i64>,
    i64,
    Option<i64>,
);

fn timer_columns(state: State) -> TimerColumns {
    let interval = |interval: Interval| {
        (
            Some(phase_key(interval.phase())),
            interval.session().map(SessionId::to_bytes),
        )
    };
    match state {
        State::Idle => ("idle", None, None, None, 0, None),
        State::Running {
            interval: run,
            since,
            banked_ms,
            length_ms,
        } => {
            let (phase, session) = interval(run);
            let since = Some(since.as_millis());
            ("running", phase, session, since, banked_ms, length_ms)
        }
        State::Paused {
            interval: run,
            banked_ms,
            length_ms,
        } => {
            let (phase, session) = interval(run);
            ("paused", phase, session, None, banked_ms, length_ms)
        }
        State::Waiting { next } => ("waiting", Some(phase_key(next)), None, None, 0, None),
    }
}

/// Names each statement `apply` runs and lists them all in
/// `COMMIT_STATEMENTS`, so `warm` can't miss one.
macro_rules! commit_statements {
    ($($name:ident = $sql:literal;)*) => {
        $(const $name: &str = $sql;)*
        const COMMIT_STATEMENTS: &[&str] = &[$($name),*];
    };
}

/// Compiles every statement a commit runs into the connection's cache, so
/// the first save after the file opens doesn't pay for it. The search
/// triggers compile into the block, task, and Space writes, which made a
/// cold first capture slower than a kill a millisecond after `Enter`.
pub(crate) fn warm(conn: &Connection) -> rusqlite::Result<()> {
    for sql in COMMIT_STATEMENTS {
        conn.prepare_cached(sql)?;
    }
    Ok(())
}

commit_statements! {
    SPACE_UPSERT = "INSERT INTO space (id, layout, title, created_at, updated_at, trashed_at, opened_at,
                                    favorite, auto_title, folder, cover, cover_y)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
                 ON CONFLICT (id) DO UPDATE SET
                     title = excluded.title,
                     updated_at = excluded.updated_at,
                     trashed_at = excluded.trashed_at,
                     opened_at = excluded.opened_at,
                     favorite = excluded.favorite,
                     auto_title = excluded.auto_title,
                     folder = excluded.folder,
                     cover = excluded.cover,
                     cover_y = excluded.cover_y";
    FOLDER_UPSERT = "INSERT INTO folder (id, name, parent, created_at, updated_at, deleted_at,
                         shared_with_ai)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT (id) DO UPDATE SET
                     name = excluded.name,
                     parent = excluded.parent,
                     updated_at = excluded.updated_at,
                     deleted_at = excluded.deleted_at,
                     shared_with_ai = excluded.shared_with_ai";
    SPACE_DELETE = "DELETE FROM space WHERE id = ?1";
    SPACE_TAGS_CLEAR = "DELETE FROM space_tag WHERE space = ?1";
    SPACE_TAG_INSERT = "INSERT INTO space_tag (space, tag) VALUES (?1, ?2)";
    SPACE_NAMES_CLEAR = "DELETE FROM space_name WHERE space = ?1";
    SPACE_NAME_INSERT = "INSERT INTO space_name (space, ord, name) VALUES (?1, ?2, ?3)";
    SPACE_DETAILS_CLEAR = "DELETE FROM space_detail WHERE space = ?1";
    SPACE_DETAIL_INSERT = "INSERT INTO space_detail (space, ord, key, value) VALUES (?1, ?2, ?3, ?4)";
    UI_UPSERT = "INSERT INTO ui_state (id, page, open_space, tasks_view, tasks_board)
                 VALUES (1, ?1, ?2, ?3, ?4)
                 ON CONFLICT (id) DO UPDATE SET
                     page = excluded.page,
                     open_space = excluded.open_space,
                     tasks_view = excluded.tasks_view,
                     tasks_board = excluded.tasks_board";
    BLOCK_UPSERT = "INSERT INTO block (id, space, ord, kind, lang, done, text, marks, textbox, created_at,
                     image, image_w, image_h, width)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)
                 ON CONFLICT (id) DO UPDATE SET
                     ord = excluded.ord,
                     kind = excluded.kind,
                     lang = excluded.lang,
                     done = excluded.done,
                     text = excluded.text,
                     marks = excluded.marks,
                     created_at = excluded.created_at,
                     image = excluded.image,
                     image_w = excluded.image_w,
                     image_h = excluded.image_h,
                     width = excluded.width";
    BLOCK_DELETE = "DELETE FROM block WHERE id = ?1";
    BLOCK_ALT_UPSERT = "INSERT INTO block_alt (block, alt) VALUES (?1, ?2)
                 ON CONFLICT (block) DO UPDATE SET alt = excluded.alt";
    BLOCK_ALT_DELETE = "DELETE FROM block_alt WHERE block = ?1";
    BLOCK_COLOR_UPSERT = "INSERT INTO block_color (block, color) VALUES (?1, ?2)
                 ON CONFLICT (block) DO UPDATE SET color = excluded.color";
    BLOCK_COLOR_DELETE = "DELETE FROM block_color WHERE block = ?1";
    BLOCK_DEPTH_UPSERT = "INSERT INTO block_depth (block, depth) VALUES (?1, ?2)
                 ON CONFLICT (block) DO UPDATE SET depth = excluded.depth";
    BLOCK_DEPTH_DELETE = "DELETE FROM block_depth WHERE block = ?1";
    BLOCK_QUOTE_INSERT = "INSERT INTO block_quote (block) VALUES (?1) ON CONFLICT (block) DO NOTHING";
    BLOCK_QUOTE_DELETE = "DELETE FROM block_quote WHERE block = ?1";
    BLOCK_RULE_INSERT = "INSERT INTO block_rule (block) VALUES (?1) ON CONFLICT (block) DO NOTHING";
    BLOCK_RULE_DELETE = "DELETE FROM block_rule WHERE block = ?1";
    BLOCK_EMBED_UPSERT = "INSERT INTO block_embed (block, target, title) VALUES (?1, ?2, ?3)
                 ON CONFLICT (block) DO UPDATE SET target = excluded.target, title = excluded.title";
    BLOCK_EMBED_DELETE = "DELETE FROM block_embed WHERE block = ?1";
    BLOCK_LINK_UPSERT = "INSERT INTO block_link (block, url) VALUES (?1, ?2)
                 ON CONFLICT (block) DO UPDATE SET url = excluded.url";
    BLOCK_LINK_DELETE = "DELETE FROM block_link WHERE block = ?1";
    BLOCK_CALLOUT_UPSERT = "INSERT INTO block_callout (block, look, name, folded) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (block) DO UPDATE SET look = excluded.look, name = excluded.name,
                 folded = excluded.folded";
    BLOCK_CALLOUT_DELETE = "DELETE FROM block_callout WHERE block = ?1";
    BLOCK_TABLE_UPSERT = "INSERT INTO block_table (block, cols, header, align) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (block) DO UPDATE SET cols = excluded.cols, header = excluded.header,
                 align = excluded.align";
    BLOCK_TABLE_DELETE = "DELETE FROM block_table WHERE block = ?1";
    NOTE_LINK_CLEAR = "DELETE FROM note_link WHERE block = ?1";
    NOTE_LINK_INSERT = "INSERT INTO note_link (block, target) VALUES (?1, ?2)
                 ON CONFLICT (block, target) DO NOTHING";
    LOCKED_UPSERT = "INSERT INTO locked (id, space) VALUES (?1, ?2) ON CONFLICT (id) DO NOTHING";
    LOCKED_DELETE = "DELETE FROM locked WHERE id = ?1";
    STROKE_UPSERT = "INSERT INTO stroke (id, space, block, anchor, at, x, y, width, color, seq, points,
                     pen, opacity, pace, grp)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)
                 ON CONFLICT (id) DO UPDATE SET
                     block = excluded.block,
                     anchor = excluded.anchor,
                     at = excluded.at,
                     x = excluded.x,
                     y = excluded.y,
                     width = excluded.width,
                     color = excluded.color,
                     seq = excluded.seq,
                     points = excluded.points,
                     pen = excluded.pen,
                     opacity = excluded.opacity,
                     pace = excluded.pace,
                     grp = excluded.grp";
    STROKE_DELETE = "DELETE FROM stroke WHERE id = ?1";
    TEXTBOX_UPSERT = "INSERT INTO textbox (id, space, x, y, width, seq, border, grp, text_color,
                     text_size, text_align, frame, min_height, border_hex, fixed_width)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)
                 ON CONFLICT (id) DO UPDATE SET
                     x = excluded.x,
                     y = excluded.y,
                     width = excluded.width,
                     seq = excluded.seq,
                     border = excluded.border,
                     grp = excluded.grp,
                     text_color = excluded.text_color,
                     text_size = excluded.text_size,
                     text_align = excluded.text_align,
                     frame = excluded.frame,
                     min_height = excluded.min_height,
                     border_hex = excluded.border_hex, fixed_width = excluded.fixed_width";
    TEXTBOX_DELETE = "DELETE FROM textbox WHERE id = ?1";
    TEXTBOX_FILL_UPSERT = "INSERT INTO textbox_fill (textbox, color, gradient, gradient_to)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (textbox) DO UPDATE SET
                     color = excluded.color,
                     gradient = excluded.gradient,
                     gradient_to = excluded.gradient_to";
    TEXTBOX_FILL_DELETE = "DELETE FROM textbox_fill WHERE textbox = ?1";
    CONNECTION_UPSERT = "INSERT INTO connection (id, space, from_box, from_shape, from_side, from_x,
                     from_y, from_head, to_box, to_shape, to_side, to_x, to_y, to_head, color, label,
                     line, seq, width, dash, rough, opacity, anchor, block, at, x, y, grp,
                     bend_x, bend_y)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17,
                     ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28, ?29, ?30)
                 ON CONFLICT (id) DO UPDATE SET
                     from_box = excluded.from_box,
                     from_shape = excluded.from_shape,
                     from_side = excluded.from_side,
                     from_x = excluded.from_x,
                     from_y = excluded.from_y,
                     from_head = excluded.from_head,
                     to_box = excluded.to_box,
                     to_shape = excluded.to_shape,
                     to_side = excluded.to_side,
                     to_x = excluded.to_x,
                     to_y = excluded.to_y,
                     to_head = excluded.to_head,
                     color = excluded.color,
                     label = excluded.label,
                     line = excluded.line,
                     seq = excluded.seq,
                     width = excluded.width,
                     dash = excluded.dash,
                     rough = excluded.rough,
                     opacity = excluded.opacity,
                     anchor = excluded.anchor,
                     block = excluded.block,
                     at = excluded.at,
                     x = excluded.x,
                     y = excluded.y,
                     grp = excluded.grp,
                     bend_x = excluded.bend_x,
                     bend_y = excluded.bend_y";
    CONNECTION_DELETE = "DELETE FROM connection WHERE id = ?1";
    SHAPE_UPSERT = "INSERT INTO shape (id, space, kind, block, anchor, at, x, y, box_x, box_y, box_w,
                     box_h, angle, stroke, fill, fill_color, width, dash, rough, round, opacity, seq,
                     grp, gradient, gradient_to, title)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17,
                     ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26)
                 ON CONFLICT (id) DO UPDATE SET
                     kind = excluded.kind,
                     block = excluded.block,
                     anchor = excluded.anchor,
                     at = excluded.at,
                     x = excluded.x,
                     y = excluded.y,
                     box_x = excluded.box_x,
                     box_y = excluded.box_y,
                     box_w = excluded.box_w,
                     box_h = excluded.box_h,
                     angle = excluded.angle,
                     stroke = excluded.stroke,
                     fill = excluded.fill,
                     fill_color = excluded.fill_color,
                     width = excluded.width,
                     dash = excluded.dash,
                     rough = excluded.rough,
                     round = excluded.round,
                     opacity = excluded.opacity,
                     seq = excluded.seq,
                     grp = excluded.grp,
                     gradient = excluded.gradient,
                     gradient_to = excluded.gradient_to,
                     title = excluded.title";
    SHAPE_DELETE = "DELETE FROM shape WHERE id = ?1";
    VIEW_UPSERT = "INSERT INTO canvas_view (space, x, y, zoom) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (space) DO UPDATE SET
                     x = excluded.x,
                     y = excluded.y,
                     zoom = excluded.zoom";
    TASK_UPSERT = "INSERT INTO task (id, title, done_at, due, line_space, line_block, joined,
                                   created_at, updated_at, deleted_at, estimate_min, repeat_from,
                                   repeat_rule, remind_at, remind_days, remind_min, reminded_at,
                                   card_column, card_ord, card_since, card_description,
                                   card_steps, card_labels, card_cover)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17,
                         ?18, ?19, ?20, ?21, ?22, ?23, ?24)
                 ON CONFLICT (id) DO UPDATE SET
                     title = excluded.title,
                     done_at = excluded.done_at,
                     due = excluded.due,
                     line_space = excluded.line_space,
                     line_block = excluded.line_block,
                     joined = excluded.joined,
                     updated_at = excluded.updated_at,
                     deleted_at = excluded.deleted_at,
                     estimate_min = excluded.estimate_min,
                     repeat_from = excluded.repeat_from,
                     repeat_rule = excluded.repeat_rule,
                     remind_at = excluded.remind_at,
                     remind_days = excluded.remind_days,
                     remind_min = excluded.remind_min,
                     reminded_at = excluded.reminded_at,
                     card_column = excluded.card_column,
                     card_ord = excluded.card_ord,
                     card_since = excluded.card_since,
                     card_description = excluded.card_description,
                     card_steps = excluded.card_steps,
                     card_labels = excluded.card_labels,
                     card_cover = excluded.card_cover";
    LABEL_UPSERT = "INSERT INTO board_label (id, title, color, ord, created_at, updated_at, deleted_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT (id) DO UPDATE SET
                     title = excluded.title,
                     color = excluded.color,
                     ord = excluded.ord,
                     updated_at = excluded.updated_at,
                     deleted_at = excluded.deleted_at";
    COLUMN_UPSERT = "INSERT INTO board_column (id, title, ord, done, created_at, updated_at, deleted_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT (id) DO UPDATE SET
                     title = excluded.title,
                     ord = excluded.ord,
                     done = excluded.done,
                     updated_at = excluded.updated_at,
                     deleted_at = excluded.deleted_at";
    COMPLETION_INSERT = "INSERT OR REPLACE INTO completion (id, task, done_at, day, due)
                 VALUES (?1, ?2, ?3, ?4, ?5)";
    COMPLETION_DELETE = "DELETE FROM completion WHERE id = ?1";
    SESSION_UPSERT = "INSERT INTO session (id, mode, started_at, ended_at, worked_ms, ending)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT (id) DO UPDATE SET
                     mode = excluded.mode,
                     started_at = excluded.started_at,
                     ended_at = excluded.ended_at,
                     worked_ms = excluded.worked_ms,
                     ending = excluded.ending";
    SESSION_DELETE = "DELETE FROM session WHERE id = ?1";
    SESSION_TASKS_CLEAR = "DELETE FROM session_task WHERE session = ?1";
    SESSION_TASK_INSERT = "INSERT INTO session_task (session, task, worked_ms) VALUES (?1, ?2, ?3)";
    LINK_UPSERT = "INSERT INTO link (id, task, session, space) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (id) DO UPDATE SET
                     task = excluded.task,
                     session = excluded.session,
                     space = excluded.space";
    LINK_DELETE = "DELETE FROM link WHERE id = ?1";
    TIMER_UPSERT = "INSERT INTO timer (id, state, mode, phase, session, since, banked_ms, length_ms,
                                    done_in_cycle, high_water, run_started_at, run_restricted,
                                    no_mode)
                 VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
                 ON CONFLICT (id) DO UPDATE SET
                     state = excluded.state,
                     mode = excluded.mode,
                     phase = excluded.phase,
                     session = excluded.session,
                     since = excluded.since,
                     banked_ms = excluded.banked_ms,
                     length_ms = excluded.length_ms,
                     done_in_cycle = excluded.done_in_cycle,
                     high_water = excluded.high_water,
                     run_started_at = excluded.run_started_at,
                     run_restricted = excluded.run_restricted,
                     no_mode = excluded.no_mode";
    TIMER_PICKS_CLEAR = "DELETE FROM timer_pick";
    TIMER_PICK_INSERT = "INSERT INTO timer_pick (space) VALUES (?1)";
    TIMER_PICK_TASKS_CLEAR = "DELETE FROM timer_pick_task";
    TIMER_PICK_TASK_INSERT = "INSERT INTO timer_pick_task (task) VALUES (?1)";
    // The row is there from the first migration that made it.
    PLAYLIST_UPDATE = "UPDATE prefs SET playlist = ?1, playlist_with_sessions = ?2 WHERE id = 1";
    PREFS_UPSERT = "INSERT INTO prefs (id, focus_min, short_min, long_min, long_every, countdown_min,
                                    sound, notify, reminder_mode, hold_reminders_in_focus,
                                    move_every_min, move_sound)
                 VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
                 ON CONFLICT (id) DO UPDATE SET
                     focus_min = excluded.focus_min,
                     short_min = excluded.short_min,
                     long_min = excluded.long_min,
                     long_every = excluded.long_every,
                     countdown_min = excluded.countdown_min,
                     sound = excluded.sound,
                     notify = excluded.notify,
                     reminder_mode = excluded.reminder_mode,
                     hold_reminders_in_focus = excluded.hold_reminders_in_focus,
                     move_every_min = excluded.move_every_min,
                     move_sound = excluded.move_sound";
    DRAFT_UPDATE = "UPDATE ui_state SET capture_draft = ?1 WHERE id = 1";
    COMPANION_UPSERT = "INSERT INTO companion (id, enabled, icon_shown, hotkey) VALUES (1, ?1, ?2, ?3)
                 ON CONFLICT (id) DO UPDATE SET
                     enabled = excluded.enabled,
                     icon_shown = excluded.icon_shown,
                     hotkey = excluded.hotkey";
    ICON_PLACE_UPSERT = "INSERT INTO icon_place (monitor, x, y, placed_at) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (monitor) DO UPDATE SET
                     x = excluded.x,
                     y = excluded.y,
                     placed_at = excluded.placed_at";
    TAG_UPSERT = "INSERT INTO tag (id, name, created_at, color) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (id) DO UPDATE SET name = excluded.name, color = excluded.color";
    TAG_DELETE = "DELETE FROM tag WHERE id = ?1";
    CALENDAR_UPSERT = "INSERT INTO calendar (id, kind, source, name, shown, tasks, token, read_at,
                                    created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                 ON CONFLICT (id) DO UPDATE SET
                     name = excluded.name,
                     shown = excluded.shown,
                     tasks = excluded.tasks,
                     token = excluded.token,
                     read_at = excluded.read_at";
    CALENDAR_DELETE = "DELETE FROM calendar WHERE id = ?1";
    CALENDAR_ENTRY_UPSERT = "INSERT INTO calendar_entry (calendar, key, body) VALUES (?1, ?2, ?3)
                 ON CONFLICT (calendar, key) DO UPDATE SET body = excluded.body";
    CALENDAR_ENTRY_DELETE = "DELETE FROM calendar_entry WHERE calendar = ?1 AND key = ?2";
    TASK_EVENT_UPSERT = "INSERT INTO task_event (task, event, state, title, due, done, rule, remote_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                 ON CONFLICT (task) DO UPDATE SET
                     event = excluded.event,
                     state = excluded.state,
                     title = excluded.title,
                     due = excluded.due,
                     done = excluded.done,
                     rule = excluded.rule,
                     remote_at = excluded.remote_at";
    TASK_EVENT_DELETE = "DELETE FROM task_event WHERE task = ?1";
    GOOGLE_UPSERT = "INSERT INTO google_account (id, email) VALUES (1, ?1)
                 ON CONFLICT (id) DO UPDATE SET email = excluded.email";
    GOOGLE_DELETE = "DELETE FROM google_account";
    PDF_UPSERT = "INSERT INTO pdf (space, path, hash, size, modified, pages, kept)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT (space) DO UPDATE SET
                     path = excluded.path,
                     hash = excluded.hash,
                     size = excluded.size,
                     modified = excluded.modified,
                     pages = excluded.pages,
                     kept = excluded.kept";
    PDF_PAGES_CLEAR = "DELETE FROM pdf_page WHERE space = ?1";
    PDF_PAGE_INSERT = "INSERT INTO pdf_page (space, page, text) VALUES (?1, ?2, ?3)";
    PDF_MARKS_UPSERT = "INSERT INTO pdf_marks (space, behind, base, dropped) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (space) DO UPDATE SET
                     behind = excluded.behind,
                     base = excluded.base,
                     dropped = excluded.dropped";
    PDF_MARKUPS_CLEAR = "DELETE FROM pdf_markup WHERE space = ?1";
    // An upsert, so a markup id another note's row already holds moves the
    // row to this note instead of failing the whole batch: markups have no
    // layout trigger, and the note that held it rewrites its own rows.
    PDF_MARKUP_INSERT = "INSERT INTO pdf_markup (id, space, page, kind, color, rects, text, seq)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                 ON CONFLICT (id) DO UPDATE SET
                     space = excluded.space,
                     page = excluded.page,
                     kind = excluded.kind,
                     color = excluded.color,
                     rects = excluded.rects,
                     text = excluded.text,
                     seq = excluded.seq";
    CARD_SCHEDULE_UPSERT = "INSERT INTO card_cloze_schedule (block, cloze, due_day, last_day,
                                                       stability, difficulty, reps, lapses,
                                                       last_grade)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                 ON CONFLICT (block, cloze) DO UPDATE SET
                     due_day = excluded.due_day,
                     last_day = excluded.last_day,
                     stability = excluded.stability,
                     difficulty = excluded.difficulty,
                     reps = excluded.reps,
                     lapses = excluded.lapses,
                     last_grade = excluded.last_grade";
    CARD_SCHEDULE_DELETE = "DELETE FROM card_cloze_schedule WHERE block = ?1 AND cloze = ?2";
    CARD_SUSPENDED_INSERT = "INSERT OR IGNORE INTO card_suspended (block) VALUES (?1)";
    CARD_SUSPENDED_DELETE = "DELETE FROM card_suspended WHERE block = ?1";
}

/// Writes one full record, and with a Space its tag rows. A Space's `layout`
/// and `created_at`, a block's `space` and `textbox`, and a box's `space` are
/// in the insert and never in the update. A block's `created_at` is in both, since a block that goes
/// from empty to text takes a new one. `INSERT OR REPLACE` would delete the
/// old row and slip past the layout trigger, so it is never used.
pub(crate) fn apply(conn: &Connection, change: &Change) -> rusqlite::Result<()> {
    match change {
        Change::Space(space) => {
            let trashed_at = match space.lifecycle() {
                Lifecycle::Active => None,
                Lifecycle::Trashed { at } => Some(at.as_millis()),
            };
            conn.prepare_cached(SPACE_UPSERT)?.execute(params![
                space.id().to_bytes(),
                layout_key(space.layout()),
                space.title().map(Title::as_str),
                space.created_at().as_millis(),
                space.updated_at().as_millis(),
                trashed_at,
                space.opened_at().map(Timestamp::as_millis),
                space.is_favorite(),
                space.auto_title(),
                space.folder().map(FolderId::to_bytes),
                space.cover().map(|cover| cover.image.to_hex()),
                space.cover().map(Cover::focus_units),
            ])?;
            conn.prepare_cached(SPACE_TAGS_CLEAR)?
                .execute(params![space.id().to_bytes()])?;
            let mut carry = conn.prepare_cached(SPACE_TAG_INSERT)?;
            for tag in space.tags() {
                carry.execute(params![space.id().to_bytes(), tag.to_bytes()])?;
            }
            // Its other names and details, rewritten with it, as its tags.
            conn.prepare_cached(SPACE_NAMES_CLEAR)?
                .execute(params![space.id().to_bytes()])?;
            let mut name = conn.prepare_cached(SPACE_NAME_INSERT)?;
            for (ord, title) in space.names().iter().enumerate() {
                name.execute(params![space.id().to_bytes(), ord as i64, title.as_str()])?;
            }
            conn.prepare_cached(SPACE_DETAILS_CLEAR)?
                .execute(params![space.id().to_bytes()])?;
            let mut detail = conn.prepare_cached(SPACE_DETAIL_INSERT)?;
            for (ord, held) in space.details().iter().enumerate() {
                detail.execute(params![
                    space.id().to_bytes(),
                    ord as i64,
                    held.key(),
                    held.value()
                ])?;
            }
        }
        Change::Ui(ui) => {
            conn.prepare_cached(UI_UPSERT)?.execute(params![
                ui.page().key(),
                ui.open_space().map(SpaceId::to_bytes),
                ui.tasks_view().key(),
                ui.tasks_board(),
            ])?;
        }
        Change::Block(block) => {
            let (kind, lang, done) = kind_key(block.kind());
            let (image, image_w, image_h, width) = image_key(block.kind());
            conn.prepare_cached(BLOCK_UPSERT)?.execute(params![
                block.id().to_bytes(),
                block.space().to_bytes(),
                block.order().as_bytes(),
                kind,
                lang,
                done,
                block.text(),
                marks_text(block.marks()),
                block.textbox().map(BoxId::to_bytes),
                block.created_at().map(Timestamp::as_millis),
                image,
                image_w,
                image_h,
                width,
            ])?;
            match block.alt() {
                "" => conn
                    .prepare_cached(BLOCK_ALT_DELETE)?
                    .execute(params![block.id().to_bytes()])?,
                alt => conn
                    .prepare_cached(BLOCK_ALT_UPSERT)?
                    .execute(params![block.id().to_bytes(), alt])?,
            };
            match block.color() {
                None => conn
                    .prepare_cached(BLOCK_COLOR_DELETE)?
                    .execute(params![block.id().to_bytes()])?,
                Some(color) => conn
                    .prepare_cached(BLOCK_COLOR_UPSERT)?
                    .execute(params![block.id().to_bytes(), color.key()])?,
            };
            match block.depth() {
                0 => conn
                    .prepare_cached(BLOCK_DEPTH_DELETE)?
                    .execute(params![block.id().to_bytes()])?,
                depth => conn
                    .prepare_cached(BLOCK_DEPTH_UPSERT)?
                    .execute(params![block.id().to_bytes(), depth])?,
            };
            match block.kind() {
                BlockKind::Quote => conn
                    .prepare_cached(BLOCK_QUOTE_INSERT)?
                    .execute(params![block.id().to_bytes()])?,
                _ => conn
                    .prepare_cached(BLOCK_QUOTE_DELETE)?
                    .execute(params![block.id().to_bytes()])?,
            };
            match block.kind() {
                BlockKind::Divider => conn
                    .prepare_cached(BLOCK_RULE_INSERT)?
                    .execute(params![block.id().to_bytes()])?,
                _ => conn
                    .prepare_cached(BLOCK_RULE_DELETE)?
                    .execute(params![block.id().to_bytes()])?,
            };
            match block.kind() {
                BlockKind::Callout(callout) => {
                    conn.prepare_cached(BLOCK_CALLOUT_UPSERT)?.execute(params![
                        block.id().to_bytes(),
                        callout.look.key(),
                        callout.name.as_ref().map(|name| name.as_str()),
                        callout.folded
                    ])?
                }
                _ => conn
                    .prepare_cached(BLOCK_CALLOUT_DELETE)?
                    .execute(params![block.id().to_bytes()])?,
            };
            match block.kind() {
                BlockKind::Table(table) => {
                    conn.prepare_cached(BLOCK_TABLE_UPSERT)?.execute(params![
                        block.id().to_bytes(),
                        table.cols() as i64,
                        table.header,
                        table.align_key()
                    ])?
                }
                _ => conn
                    .prepare_cached(BLOCK_TABLE_DELETE)?
                    .execute(params![block.id().to_bytes()])?,
            };
            match block.kind() {
                // The store's CHECK wants a title; one the card never had
                // stays a word, so the row always fits.
                BlockKind::NoteCard { target } => {
                    let title = match block.aside() {
                        "" => "Untitled",
                        title => title,
                    };
                    conn.prepare_cached(BLOCK_EMBED_UPSERT)?.execute(params![
                        block.id().to_bytes(),
                        target.to_bytes(),
                        title
                    ])?
                }
                _ => conn
                    .prepare_cached(BLOCK_EMBED_DELETE)?
                    .execute(params![block.id().to_bytes()])?,
            };
            match (block.kind(), block.url()) {
                (BlockKind::LinkCard, Some(url)) if !url.is_empty() => conn
                    .prepare_cached(BLOCK_LINK_UPSERT)?
                    .execute(params![block.id().to_bytes(), url])?,
                _ => conn
                    .prepare_cached(BLOCK_LINK_DELETE)?
                    .execute(params![block.id().to_bytes()])?,
            };
            conn.prepare_cached(NOTE_LINK_CLEAR)?
                .execute(params![block.id().to_bytes()])?;
            let mut link = conn.prepare_cached(NOTE_LINK_INSERT)?;
            // A note card counts as a link to the note it shows.
            let card = block.kind().card_target();
            for target in block
                .marks()
                .links()
                .iter()
                .filter_map(|l| l.target.note())
                .chain(card)
            {
                link.execute(params![block.id().to_bytes(), target.to_bytes()])?;
            }
        }
        Change::BlockRemoved { id, .. } => {
            conn.prepare_cached(BLOCK_ALT_DELETE)?
                .execute(params![id.to_bytes()])?;
            conn.prepare_cached(BLOCK_COLOR_DELETE)?
                .execute(params![id.to_bytes()])?;
            conn.prepare_cached(BLOCK_DEPTH_DELETE)?
                .execute(params![id.to_bytes()])?;
            conn.prepare_cached(BLOCK_QUOTE_DELETE)?
                .execute(params![id.to_bytes()])?;
            conn.prepare_cached(BLOCK_RULE_DELETE)?
                .execute(params![id.to_bytes()])?;
            conn.prepare_cached(BLOCK_CALLOUT_DELETE)?
                .execute(params![id.to_bytes()])?;
            conn.prepare_cached(BLOCK_TABLE_DELETE)?
                .execute(params![id.to_bytes()])?;
            conn.prepare_cached(BLOCK_EMBED_DELETE)?
                .execute(params![id.to_bytes()])?;
            conn.prepare_cached(BLOCK_LINK_DELETE)?
                .execute(params![id.to_bytes()])?;
            conn.prepare_cached(NOTE_LINK_CLEAR)?
                .execute(params![id.to_bytes()])?;
            conn.prepare_cached(BLOCK_DELETE)?
                .execute(params![id.to_bytes()])?;
        }
        Change::Stroke(stroke) => {
            let (anchor, block, at, x, y) = anchor_key(stroke.anchor());
            conn.prepare_cached(STROKE_UPSERT)?.execute(params![
                stroke.id().to_bytes(),
                stroke.space().to_bytes(),
                block,
                anchor,
                at,
                x,
                y,
                stroke.width().key(),
                stroke.color().key(),
                stroke.seq() as i64,
                points_blob(stroke.points()),
                stroke.pen().key(),
                i64::from(stroke.opacity()),
                pace_blob(&stroke.look().pace),
                stroke.group().map(|id| id.to_bytes()),
            ])?;
            write_lock(
                conn,
                stroke.id().to_bytes(),
                stroke.space(),
                stroke.locked(),
            )?;
        }
        Change::StrokeRemoved { id, .. } => {
            conn.prepare_cached(LOCKED_DELETE)?
                .execute(params![id.to_bytes()])?;
            conn.prepare_cached(STROKE_DELETE)?
                .execute(params![id.to_bytes()])?;
        }
        Change::TextBox(textbox) => {
            let [x, y] = textbox.origin();
            conn.prepare_cached(TEXTBOX_UPSERT)?.execute(params![
                textbox.id().to_bytes(),
                textbox.space().to_bytes(),
                f64::from(x),
                f64::from(y),
                f64::from(textbox.width()),
                textbox.seq() as i64,
                // An exact border keeps the palette colour nearest it in
                // `border`, and itself in `border_hex`.
                textbox.border().map(Tint::palette_key),
                textbox.group().map(|id| id.to_bytes()),
                textbox.text().color.palette_key(),
                textbox.text().size.key(),
                textbox.text().align.key(),
                textbox.frame().key(),
                textbox.min_height().map(f64::from),
                match textbox.border() {
                    Some(Tint::Hex(rgb)) => Some(flumen_model::hex(rgb)),
                    _ => None,
                },
                textbox.fixed_width(),
            ])?;
            write_lock(
                conn,
                textbox.id().to_bytes(),
                textbox.space(),
                textbox.locked(),
            )?;
            match textbox.fill() {
                None => conn
                    .prepare_cached(TEXTBOX_FILL_DELETE)?
                    .execute(params![textbox.id().to_bytes()])?,
                Some(fill) => conn.prepare_cached(TEXTBOX_FILL_UPSERT)?.execute(params![
                    textbox.id().to_bytes(),
                    fill.color.palette_key(),
                    fill.gradient.map(|(_, dir)| dir.key()),
                    fill.gradient.map(|(to, _)| to.palette_key()),
                ])?,
            };
        }
        Change::TextBoxRemoved { id, .. } => {
            conn.prepare_cached(LOCKED_DELETE)?
                .execute(params![id.to_bytes()])?;
            conn.prepare_cached(TEXTBOX_FILL_DELETE)?
                .execute(params![id.to_bytes()])?;
            conn.prepare_cached(TEXTBOX_DELETE)?
                .execute(params![id.to_bytes()])?;
        }
        Change::Connection(connection) => {
            let (from, to) = (connection.from(), connection.to());
            let (from_box, from_shape, from_side, from_x, from_y) = end_columns(from.at);
            let (to_box, to_shape, to_side, to_x, to_y) = end_columns(to.at);
            let look = connection.look();
            let (anchor, block, at, x, y) = anchor_key(connection.anchor());
            conn.prepare_cached(CONNECTION_UPSERT)?.execute(params![
                connection.id().to_bytes(),
                connection.space().to_bytes(),
                from_box,
                from_shape,
                from_side,
                from_x,
                from_y,
                from.head.key(),
                to_box,
                to_shape,
                to_side,
                to_x,
                to_y,
                to.head.key(),
                look.stroke.key(),
                connection.label(),
                connection.line().key(),
                connection.seq() as i64,
                look.width.key(),
                look.dash.key(),
                look.rough.key(),
                i64::from(look.opacity),
                anchor,
                block,
                at,
                x,
                y,
                connection.group().map(|id| id.to_bytes()),
                connection.bend().map(|[x, _]| f64::from(x)),
                connection.bend().map(|[_, y]| f64::from(y)),
            ])?;
            let id = connection.id().to_bytes();
            write_lock(conn, id, connection.space(), connection.locked())?;
        }
        Change::ConnectionRemoved { id, .. } => {
            conn.prepare_cached(LOCKED_DELETE)?
                .execute(params![id.to_bytes()])?;
            conn.prepare_cached(CONNECTION_DELETE)?
                .execute(params![id.to_bytes()])?;
        }
        Change::Shape(shape) => {
            let (anchor, block, at, x, y) = anchor_key(shape.anchor());
            let look = shape.look();
            let ([box_x, box_y], [box_w, box_h]) = (shape.at(), shape.size());
            conn.prepare_cached(SHAPE_UPSERT)?.execute(params![
                shape.id().to_bytes(),
                shape.space().to_bytes(),
                shape.kind().key(),
                block,
                anchor,
                at,
                x,
                y,
                f64::from(box_x),
                f64::from(box_y),
                f64::from(box_w),
                f64::from(box_h),
                f64::from(shape.angle()),
                look.stroke.key(),
                look.fill.key(),
                look.fill_color.key(),
                look.width.key(),
                look.dash.key(),
                look.rough.key(),
                i64::from(look.round),
                i64::from(look.opacity),
                shape.seq() as i64,
                shape.group().map(|id| id.to_bytes()),
                look.gradient.map(|gradient| gradient.dir.key()),
                look.gradient.map(|gradient| gradient.to.key()),
                shape.title(),
            ])?;
            write_lock(conn, shape.id().to_bytes(), shape.space(), shape.locked())?;
        }
        Change::ShapeRemoved { id, .. } => {
            conn.prepare_cached(LOCKED_DELETE)?
                .execute(params![id.to_bytes()])?;
            conn.prepare_cached(SHAPE_DELETE)?
                .execute(params![id.to_bytes()])?;
        }
        Change::View { space, view } => {
            let [x, y] = view.corner();
            conn.prepare_cached(VIEW_UPSERT)?.execute(params![
                space.to_bytes(),
                f64::from(x),
                f64::from(y),
                f64::from(view.zoom()),
            ])?;
        }
        Change::Task(task) => {
            let line = task.line();
            let (remind_at, remind_days, remind_min) = match task.reminder() {
                None => (None, None, None),
                Some(Reminder::At(ts)) => (Some(ts.as_millis()), None, None),
                Some(Reminder::OnDue {
                    offset_days,
                    hour,
                    minute,
                }) => (
                    None,
                    Some(i64::from(offset_days)),
                    Some(i64::from(hour) * 60 + i64::from(minute)),
                ),
            };
            conn.prepare_cached(TASK_UPSERT)?.execute(params![
                task.id().to_bytes(),
                task.title(),
                task.done_at().map(Timestamp::as_millis),
                task.due().map(Day::days),
                line.map(|l| l.space().to_bytes()),
                line.map(|l| l.block().to_bytes()),
                line.is_some_and(|l| l.joined()),
                task.created_at().as_millis(),
                task.updated_at().as_millis(),
                task.deleted_at().map(Timestamp::as_millis),
                task.estimate().map(Estimate::minutes),
                task.repeat().map(|repeat| repeat.from().key()),
                task.repeat().map(|repeat| repeat.rule().rrule()),
                remind_at,
                remind_days,
                remind_min,
                task.reminded_at().map(Timestamp::as_millis),
                task.card().map(|card| card.column().to_bytes()),
                task.card().map(|card| card.ord().as_bytes().to_vec()),
                task.card().and_then(Card::since).map(Timestamp::as_millis),
                task.description(),
                encode_steps(task.steps()),
                task.labels()
                    .iter()
                    .flat_map(|label| label.to_bytes())
                    .collect::<Vec<u8>>(),
                task.cover().map(TagColor::key),
            ])?;
        }
        Change::Folder(folder) => {
            conn.prepare_cached(FOLDER_UPSERT)?.execute(params![
                folder.id().to_bytes(),
                folder.name(),
                folder.parent().map(FolderId::to_bytes),
                folder.created_at().as_millis(),
                folder.updated_at().as_millis(),
                folder.deleted_at().map(Timestamp::as_millis),
                folder.shared_with_ai(),
            ])?;
        }
        Change::Label(label) => {
            conn.prepare_cached(LABEL_UPSERT)?.execute(params![
                label.id().to_bytes(),
                label.title(),
                label.color().key(),
                label.ord().as_bytes(),
                label.created_at().as_millis(),
                label.updated_at().as_millis(),
                label.deleted_at().map(Timestamp::as_millis),
            ])?;
        }
        Change::Column(column) => {
            conn.prepare_cached(COLUMN_UPSERT)?.execute(params![
                column.id().to_bytes(),
                column.title(),
                column.ord().as_bytes(),
                column.is_done(),
                column.created_at().as_millis(),
                column.updated_at().as_millis(),
                column.deleted_at().map(Timestamp::as_millis),
            ])?;
        }
        Change::Completion(completion) => {
            conn.prepare_cached(COMPLETION_INSERT)?.execute(params![
                completion.id().to_bytes(),
                completion.task().to_bytes(),
                completion.done_at().as_millis(),
                completion.day().days(),
                completion.due().days(),
            ])?;
        }
        Change::CompletionRemoved { id } => {
            conn.prepare_cached(COMPLETION_DELETE)?
                .execute(params![id.to_bytes()])?;
        }
        Change::Session(session) => {
            conn.prepare_cached(SESSION_UPSERT)?.execute(params![
                session.id().to_bytes(),
                mode_key(session.mode()),
                session.started_at().as_millis(),
                session.ended_at().map(Timestamp::as_millis),
                session.worked_ms(),
                session.ending().map(ending_key),
            ])?;
            conn.prepare_cached(SESSION_TASKS_CLEAR)?
                .execute(params![session.id().to_bytes()])?;
            let mut share = conn.prepare_cached(SESSION_TASK_INSERT)?;
            for (task, worked_ms) in session.shares() {
                share.execute(params![session.id().to_bytes(), task.to_bytes(), worked_ms])?;
            }
        }
        Change::SessionRemoved { id } => {
            conn.prepare_cached(SESSION_TASKS_CLEAR)?
                .execute(params![id.to_bytes()])?;
            conn.prepare_cached(SESSION_DELETE)?
                .execute(params![id.to_bytes()])?;
        }
        Change::Link(link) => {
            let (task, session) = match link.from() {
                LinkFrom::Task(task) => (Some(task.to_bytes()), None),
                LinkFrom::Session(session) => (None, Some(session.to_bytes())),
            };
            conn.prepare_cached(LINK_UPSERT)?.execute(params![
                link.id().to_bytes(),
                task,
                session,
                link.space().to_bytes()
            ])?;
        }
        Change::LinkRemoved { id } => {
            conn.prepare_cached(LINK_DELETE)?
                .execute(params![id.to_bytes()])?;
        }
        Change::Timer(timer) => {
            let (state, phase, session, since, banked_ms, length_ms) = timer_columns(timer.state());
            conn.prepare_cached(TIMER_UPSERT)?.execute(params![
                state,
                mode_key(timer.mode()),
                phase,
                session,
                since,
                banked_ms,
                length_ms,
                timer.done_in_cycle(),
                timer.high_water().as_millis(),
                timer.run().map(|run| run.started_at().as_millis()),
                timer.run().is_some_and(Run::restricted),
                timer.picked_mode().is_none(),
            ])?;
            conn.prepare_cached(TIMER_PICKS_CLEAR)?.execute([])?;
            let mut pick = conn.prepare_cached(TIMER_PICK_INSERT)?;
            for space in timer.picks().spaces() {
                pick.execute(params![space.to_bytes()])?;
            }
            conn.prepare_cached(TIMER_PICK_TASKS_CLEAR)?.execute([])?;
            let mut pick = conn.prepare_cached(TIMER_PICK_TASK_INSERT)?;
            for task in timer.picks().tasks() {
                pick.execute(params![task.to_bytes()])?;
            }
        }
        Change::Prefs(prefs) => {
            conn.prepare_cached(PREFS_UPSERT)?.execute(params![
                prefs.focus_min(),
                prefs.short_break_min(),
                prefs.long_break_min(),
                prefs.long_every(),
                prefs.countdown_min(),
                prefs.sound(),
                prefs.notify(),
                prefs.reminder_mode().key(),
                prefs.hold_reminders_in_focus(),
                prefs.move_every_min(),
                prefs.move_sound(),
            ])?;
        }
        Change::Playlist(playlist) => {
            conn.prepare_cached(PLAYLIST_UPDATE)?.execute(params![
                playlist.link().map(WebUrl::as_str),
                playlist.with_sessions(),
            ])?;
        }
        Change::CaptureDraft(text) => {
            conn.prepare_cached(DRAFT_UPDATE)?.execute(params![text])?;
        }
        Change::Companion(companion) => {
            conn.prepare_cached(COMPANION_UPSERT)?.execute(params![
                companion.enabled(),
                companion.icon_shown(),
                companion.hotkey().to_string(),
            ])?;
        }
        Change::IconPlace(place) => {
            let offset = place.offset();
            conn.prepare_cached(ICON_PLACE_UPSERT)?.execute(params![
                place.monitor().as_str(),
                offset.x(),
                offset.y(),
                place.placed_at().as_millis(),
            ])?;
        }
        Change::Tag(tag) => {
            conn.prepare_cached(TAG_UPSERT)?.execute(params![
                tag.id().to_bytes(),
                tag.name().as_str(),
                tag.created_at().as_millis(),
                tag.picked_color().map(TagColor::key),
            ])?;
        }
        Change::TagRemoved { id } => {
            conn.prepare_cached(TAG_DELETE)?
                .execute(params![id.to_bytes()])?;
        }
        Change::SpaceRemoved { id } => {
            // Its blocks, strokes, boxes, tags, PDF rows, and search rows go
            // by cascade and trigger.
            conn.prepare_cached(SPACE_DELETE)?
                .execute(params![id.to_bytes()])?;
        }
        Change::Pdf(pdf) => {
            conn.prepare_cached(PDF_UPSERT)?.execute(params![
                pdf.space().to_bytes(),
                pdf.path(),
                pdf.hash().to_hex(),
                i64::try_from(pdf.size()).unwrap_or(i64::MAX),
                pdf.modified(),
                i64::from(pdf.pages()),
                pdf.is_kept(),
            ])?;
        }
        Change::PdfText { space, pages } => {
            conn.prepare_cached(PDF_PAGES_CLEAR)?
                .execute(params![space.to_bytes()])?;
            let mut insert = conn.prepare_cached(PDF_PAGE_INSERT)?;
            for (page, text) in pages.iter().enumerate() {
                insert.execute(params![space.to_bytes(), page as i64, text])?;
            }
        }
        Change::PdfMarks(marks) => {
            let space = marks.space().to_bytes();
            let dropped: Vec<&str> = marks.dropped().iter().map(String::as_str).collect();
            conn.prepare_cached(PDF_MARKS_UPSERT)?.execute(params![
                space,
                marks.is_behind(),
                marks.base().map(|hash| hash.to_hex()),
                dropped.join("\n"),
            ])?;
            conn.prepare_cached(PDF_MARKUPS_CLEAR)?
                .execute(params![space])?;
            let mut insert = conn.prepare_cached(PDF_MARKUP_INSERT)?;
            for (seq, markup) in marks.markups().iter().enumerate() {
                let rects: Vec<u8> = markup
                    .rects()
                    .iter()
                    .flatten()
                    .flat_map(|v| v.to_le_bytes())
                    .collect();
                insert.execute(params![
                    markup.id().to_bytes(),
                    space,
                    i64::from(markup.page()),
                    markup.kind().key(),
                    flumen_model::hex(markup.color()),
                    rects,
                    markup.text(),
                    seq as i64,
                ])?;
            }
        }
        Change::CardSchedule(schedule) => {
            conn.prepare_cached(CARD_SCHEDULE_UPSERT)?.execute(params![
                schedule.block.to_bytes(),
                i64::from(schedule.cloze),
                schedule.due_day.days(),
                schedule.last_day.map(Day::days),
                f64::from(schedule.stability),
                f64::from(schedule.difficulty),
                i64::from(schedule.reps),
                i64::from(schedule.lapses),
                schedule.last_grade.map(grade_to_column),
            ])?;
        }
        Change::CardScheduleRemoved { block, cloze, .. } => {
            conn.prepare_cached(CARD_SCHEDULE_DELETE)?
                .execute(params![block.to_bytes(), i64::from(*cloze)])?;
        }
        Change::CardSuspended { block, on, .. } => {
            let sql = if *on {
                CARD_SUSPENDED_INSERT
            } else {
                CARD_SUSPENDED_DELETE
            };
            conn.prepare_cached(sql)?
                .execute(params![block.to_bytes()])?;
        }
        Change::Calendar(_)
        | Change::CalendarRemoved { .. }
        | Change::CalendarEntry(_)
        | Change::CalendarEntryRemoved { .. }
        | Change::TaskEvent(_)
        | Change::TaskEventRemoved { .. }
        | Change::Google(_) => apply_calendar(conn, change)?,
    }
    Ok(())
}

/// The calendar rows of `apply`.
fn apply_calendar(conn: &Connection, change: &Change) -> rusqlite::Result<()> {
    match change {
        Change::Calendar(calendar) => {
            let (kind, source) = match &calendar.source {
                CalendarSource::Ics { url } => ("ics", url.as_str()),
                CalendarSource::Google { id } => ("google", id.as_str()),
            };
            conn.prepare_cached(CALENDAR_UPSERT)?.execute(params![
                calendar.id.to_bytes(),
                kind,
                source,
                calendar.name,
                calendar.shown,
                calendar.tasks,
                calendar.token,
                calendar.read_at.map(Timestamp::as_millis),
                calendar.created_at.as_millis(),
            ])?;
        }
        Change::CalendarRemoved { id } => {
            conn.prepare_cached(CALENDAR_DELETE)?
                .execute(params![id.to_bytes()])?;
        }
        Change::CalendarEntry(entry) => {
            conn.prepare_cached(CALENDAR_ENTRY_UPSERT)?
                .execute(params![entry.calendar.to_bytes(), entry.key, entry.body])?;
        }
        Change::CalendarEntryRemoved { calendar, key } => {
            conn.prepare_cached(CALENDAR_ENTRY_DELETE)?
                .execute(params![calendar.to_bytes(), key])?;
        }
        Change::TaskEvent(link) => {
            conn.prepare_cached(TASK_EVENT_UPSERT)?.execute(params![
                link.task.to_bytes(),
                link.event,
                link.state.key(),
                link.synced.title,
                link.synced.due.days(),
                link.synced.done,
                link.synced.rule,
                link.remote_at.as_millis(),
            ])?;
        }
        Change::TaskEventRemoved { task } => {
            conn.prepare_cached(TASK_EVENT_DELETE)?
                .execute(params![task.to_bytes()])?;
        }
        Change::Google(Some(account)) => {
            conn.prepare_cached(GOOGLE_UPSERT)?
                .execute(params![account.email])?;
        }
        Change::Google(None) => {
            conn.prepare_cached(GOOGLE_DELETE)?.execute([])?;
        }
        _ => {}
    }
    Ok(())
}

/// Parses every row into domain types. A row that doesn't parse is
/// `Corrupt`, with its table and ID in the reason.
pub(crate) fn load(conn: &Connection) -> Result<Snapshot, OpenError> {
    let tags = load_tags(conn)?;
    let mut carried = load_space_tags(conn, &tags)?;
    let mut stmt = conn
        .prepare(
            "SELECT id, layout, title, created_at, updated_at, trashed_at, opened_at, favorite,
                    auto_title, EXISTS (SELECT 1 FROM pdf WHERE pdf.space = space.id), folder,
                    cover, cover_y
             FROM space",
        )
        .map_err(sql_error)?;
    let mut rows = stmt.query([]).map_err(sql_error)?;
    let mut spaces = vec![];
    let (mut names, mut details) = load_space_names(conn)?;
    while let Some(row) = rows.next().map_err(sql_error)? {
        let space = space_from_row(row, &mut carried)?;
        let id = space.id();
        spaces.push(space.with_names(
            names.remove(&id).unwrap_or_default(),
            details.remove(&id).unwrap_or_default(),
        ));
    }
    if !spaces.iter().any(Space::is_inbox) {
        return Err(corrupt("space: the Inbox has no row".into()));
    }
    if let Some(space) = carried.keys().next() {
        return Err(corrupt(format!("space_tag: space {space} has no row")));
    }

    let (page, open_space, tasks_view, capture_draft, tasks_board) = conn
        .query_row(
            "SELECT page, open_space, tasks_view, capture_draft, tasks_board
             FROM ui_state WHERE id = 1",
            [],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<Vec<u8>>>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, bool>(4)?,
                ))
            },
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
    let tasks_view = TasksView::from_key(&tasks_view)
        .ok_or_else(|| corrupt(format!("ui_state: unknown tasks_view {tasks_view:?}")))?;

    Ok(Snapshot {
        spaces,
        ui: UiState::new(page, open_space)
            .with_tasks_view(tasks_view)
            .with_tasks_board(tasks_board),
        open_document: None,
        inbox_document: None,
        tasks: rows_of(
            conn,
            "SELECT id, title, done_at, due, line_space, line_block, joined, created_at,
                    updated_at, deleted_at, estimate_min, repeat_from, repeat_rule,
                    remind_at, remind_days, remind_min, reminded_at, card_column, card_ord,
                    card_since, card_description, card_steps, card_labels, card_cover
             FROM task ORDER BY created_at, id",
            task_from_row,
        )?,
        labels: rows_of(
            conn,
            "SELECT id, title, color, ord, created_at, updated_at, deleted_at
             FROM board_label ORDER BY ord, id",
            label_from_row,
        )?,
        folders: rows_of(
            conn,
            "SELECT id, name, parent, created_at, updated_at, deleted_at, shared_with_ai
             FROM folder ORDER BY id",
            folder_from_row,
        )?,
        columns: rows_of(
            conn,
            "SELECT id, title, ord, done, created_at, updated_at, deleted_at
             FROM board_column ORDER BY ord, id",
            column_from_row,
        )?,
        completions: rows_of(
            conn,
            "SELECT id, task, done_at, day, due FROM completion ORDER BY done_at, id",
            completion_from_row,
        )?,
        sessions: load_sessions(conn)?,
        links: rows_of(
            conn,
            "SELECT id, task, session, space FROM link ORDER BY id",
            link_from_row,
        )?,
        timer: load_timer(conn)?,
        prefs: load_prefs(conn)?,
        playlist: load_playlist(conn)?,
        capture_draft,
        companion: load_companion(conn)?,
        icon_places: rows_of(
            conn,
            "SELECT monitor, x, y, placed_at FROM icon_place ORDER BY monitor",
            place_from_row,
        )?,
        tags: tags.into_values().collect(),
        calendars: load_calendars(conn)?,
        calendar_entries: load_calendar_entries(conn)?,
        task_events: load_task_events(conn)?,
        google: conn
            .query_row("SELECT email FROM google_account WHERE id = 1", [], |row| {
                Ok(GoogleAccount { email: row.get(0)? })
            })
            .optional()
            .map_err(sql_error)?,
        pdfs: rows_of(
            conn,
            "SELECT space, path, hash, size, modified, pages, kept FROM pdf ORDER BY space",
            pdf_from_row,
        )?,
        pdf_marks: load_pdf_marks(conn)?,
        card_schedules: load_card_schedules(conn)?,
        card_suspended: load_card_suspended(conn)?,
        note_links: load_note_links(conn)?,
    })
}

/// A grade as its column holds it: 1 for Again to 4 for Easy.
fn grade_to_column(grade: Grade) -> i64 {
    match grade {
        Grade::Again => 1,
        Grade::Hard => 2,
        Grade::Good => 3,
        Grade::Easy => 4,
    }
}

fn grade_from_column(raw: i64) -> Option<Grade> {
    match raw {
        1 => Some(Grade::Again),
        2 => Some(Grade::Hard),
        3 => Some(Grade::Good),
        4 => Some(Grade::Easy),
        _ => None,
    }
}

/// Every stored FSRS card schedule. A row that doesn't parse is left out so
/// one bad schedule never prevents opening the database.
fn load_card_schedules(conn: &Connection) -> Result<Vec<CardSchedule>, OpenError> {
    let mut stmt = conn
        .prepare(
            "SELECT c.block, b.space, c.cloze, c.due_day, c.last_day, c.stability, c.difficulty,
                    c.reps, c.lapses, c.last_grade
             FROM card_cloze_schedule c
             JOIN block b ON b.id = c.block
             ORDER BY c.block, c.cloze",
        )
        .map_err(sql_error)?;
    let rows = stmt
        .query_map([], |row| {
            let block_raw: Vec<u8> = row.get(0)?;
            let space_raw: Vec<u8> = row.get(1)?;
            let cloze: i64 = row.get(2)?;
            let due_day: i64 = row.get(3)?;
            let last_day: Option<i64> = row.get(4)?;
            let stability: f64 = row.get(5)?;
            let difficulty: f64 = row.get(6)?;
            let reps: i64 = row.get(7)?;
            let lapses: i64 = row.get(8)?;
            let last_grade: Option<i64> = row.get(9)?;
            let parsed = (|| {
                let block = BlockId::from_bytes(&block_raw)?;
                let space = SpaceId::from_bytes(&space_raw)?;
                let cloze = u16::try_from(cloze).ok()?;
                let due_day = Day::from_days(i32::try_from(due_day).ok()?);
                let last_day = match last_day {
                    Some(d) => Some(Day::from_days(i32::try_from(d).ok()?)),
                    None => None,
                };
                let reps = u32::try_from(reps).ok()?;
                let lapses = u32::try_from(lapses).ok()?;
                CardSchedule::from_stored(
                    block,
                    space,
                    cloze,
                    due_day,
                    last_day,
                    stability as f32,
                    difficulty as f32,
                    reps,
                    lapses,
                )
                .map(|schedule| schedule.with_last_grade(last_grade.and_then(grade_from_column)))
            })();
            Ok(parsed)
        })
        .map_err(sql_error)?;
    let mut out = Vec::new();
    for row in rows {
        if let Some(schedule) = row.map_err(sql_error)? {
            out.push(schedule);
        }
    }
    Ok(out)
}

/// Every line that links to a note, in each note's order, with the text it
/// holds, for "Linked from" before the linking note is read. A row whose ids
/// aren't 16 bytes is left out, as a suspended card's is.
fn load_note_links(conn: &Connection) -> Result<Vec<StoredNoteLink>, OpenError> {
    let mut stmt = conn
        .prepare(
            "SELECT n.target, b.space, b.id, b.text FROM note_link n
             JOIN block b ON b.id = n.block
             ORDER BY b.space, b.ord, n.target",
        )
        .map_err(sql_error)?;
    let rows = stmt
        .query_map([], |row| {
            let target: Vec<u8> = row.get(0)?;
            let space: Vec<u8> = row.get(1)?;
            let block: Vec<u8> = row.get(2)?;
            let line: String = row.get(3)?;
            Ok(SpaceId::from_bytes(&target)
                .zip(SpaceId::from_bytes(&space))
                .zip(BlockId::from_bytes(&block))
                .map(|((target, space), block)| StoredNoteLink {
                    target,
                    space,
                    block,
                    line,
                }))
        })
        .map_err(sql_error)?;
    let mut out = Vec::new();
    for row in rows {
        out.extend(row.map_err(sql_error)?);
    }
    Ok(out)
}

/// Every suspended card block with its Space. A row that doesn't parse is
/// left out.
fn load_card_suspended(conn: &Connection) -> Result<Vec<(SpaceId, BlockId)>, OpenError> {
    let mut stmt = conn
        .prepare(
            "SELECT b.space, c.block FROM card_suspended c
             JOIN block b ON b.id = c.block
             ORDER BY c.block",
        )
        .map_err(sql_error)?;
    let rows = stmt
        .query_map([], |row| {
            let space: Vec<u8> = row.get(0)?;
            let block: Vec<u8> = row.get(1)?;
            Ok(SpaceId::from_bytes(&space).zip(BlockId::from_bytes(&block)))
        })
        .map_err(sql_error)?;
    let mut out = Vec::new();
    for row in rows {
        if let Some(pair) = row.map_err(sql_error)? {
            out.push(pair);
        }
    }
    Ok(out)
}

/// Every PDF note's marks. A markup row that doesn't parse is left out, as
/// a shape's is, so one bad row never keeps the app from opening.
fn load_pdf_marks(conn: &Connection) -> Result<Vec<PdfMarks>, OpenError> {
    let sql = |e: rusqlite::Error| corrupt(format!("pdf_markup: {e}"));
    let mut markups: BTreeMap<SpaceId, Vec<Markup>> = BTreeMap::new();
    let mut stmt = conn
        .prepare(
            "SELECT id, space, page, kind, color, rects, text FROM pdf_markup ORDER BY space, seq",
        )
        .map_err(sql)?;
    let mut rows = stmt.query([]).map_err(sql)?;
    while let Some(row) = rows.next().map_err(sql)? {
        let parsed = (|| {
            let space = SpaceId::from_bytes(&row.get::<_, Vec<u8>>(1).ok()?)?;
            let raw: Vec<u8> = row.get(5).ok()?;
            let floats: Vec<f32> = raw
                .chunks_exact(4)
                .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
                .collect();
            let rects = floats
                .chunks_exact(4)
                .map(|r| [r[0], r[1], r[2], r[3]])
                .collect();
            let markup = Markup::from_stored(
                flumen_model::MarkupId::from_bytes(&row.get::<_, Vec<u8>>(0).ok()?)?,
                u32::try_from(row.get::<_, i64>(2).ok()?).ok()?,
                MarkupKind::from_key(&row.get::<_, String>(3).ok()?)?,
                flumen_model::parse_hex(&row.get::<_, String>(4).ok()?)?,
                rects,
                row.get(6).ok()?,
            )?;
            Some((space, markup))
        })();
        if let Some((space, markup)) = parsed {
            markups.entry(space).or_default().push(markup);
        }
    }
    let sql = |e: rusqlite::Error| corrupt(format!("pdf_marks: {e}"));
    let mut stmt = conn
        .prepare("SELECT space, behind, base, dropped FROM pdf_marks ORDER BY space")
        .map_err(sql)?;
    let mut rows = stmt.query([]).map_err(sql)?;
    let mut all = vec![];
    while let Some(row) = rows.next().map_err(sql)? {
        let raw: Vec<u8> = row.get(0).map_err(sql)?;
        let space: SpaceId = id_from(&raw, || "pdf_marks: space".into())?;
        let base: Option<String> = row.get(2).map_err(sql)?;
        let dropped: String = row.get(3).map_err(sql)?;
        all.push(PdfMarks::from_stored(
            space,
            markups.remove(&space).unwrap_or_default(),
            dropped
                .split('\n')
                .filter(|key| !key.is_empty())
                .map(str::to_owned)
                .collect(),
            row.get(1).map_err(sql)?,
            base.as_deref().and_then(ImageHash::parse),
        ));
    }
    // Markups whose note has no state row still count.
    for (space, markups) in markups {
        all.push(PdfMarks::from_stored(
            space,
            markups,
            Default::default(),
            true,
            None,
        ));
    }
    Ok(all)
}

/// Calendar rows are what a calendar sent, which the next read sends again,
/// so one that doesn't parse is left out rather than refusing the file.
fn load_calendars(conn: &Connection) -> Result<Vec<Calendar>, OpenError> {
    let mut stmt = conn
        .prepare(
            "SELECT id, kind, source, name, shown, tasks, token, read_at, created_at
             FROM calendar ORDER BY created_at, id",
        )
        .map_err(sql_error)?;
    let rows = stmt
        .query_map([], |row| {
            let id: Vec<u8> = row.get(0)?;
            let kind: String = row.get(1)?;
            let source: String = row.get(2)?;
            let source = match kind.as_str() {
                "ics" => Some(CalendarSource::Ics { url: source }),
                "google" => Some(CalendarSource::Google { id: source }),
                _ => None,
            };
            let read_at: Option<i64> = row.get(7)?;
            Ok(CalendarId::from_bytes(&id).zip(source).map(
                |(id, source)| -> rusqlite::Result<Calendar> {
                    Ok(Calendar {
                        id,
                        source,
                        name: row.get(3)?,
                        shown: row.get(4)?,
                        tasks: row.get(5)?,
                        token: row.get(6)?,
                        read_at: read_at.map(Timestamp::from_millis),
                        created_at: Timestamp::from_millis(row.get(8)?),
                    })
                },
            ))
        })
        .map_err(sql_error)?;
    let mut all = vec![];
    for row in rows {
        if let Some(Ok(calendar)) = row.map_err(sql_error)? {
            all.push(calendar);
        }
    }
    Ok(all)
}

fn load_calendar_entries(conn: &Connection) -> Result<Vec<CalendarEntry>, OpenError> {
    let mut stmt = conn
        .prepare("SELECT calendar, key, body FROM calendar_entry ORDER BY calendar, key")
        .map_err(sql_error)?;
    let rows = stmt
        .query_map([], |row| {
            let calendar: Vec<u8> = row.get(0)?;
            Ok(
                CalendarId::from_bytes(&calendar).map(|calendar| CalendarEntry {
                    calendar,
                    key: row.get(1).unwrap_or_default(),
                    body: row.get(2).unwrap_or_default(),
                }),
            )
        })
        .map_err(sql_error)?;
    let mut all = vec![];
    for row in rows {
        all.extend(row.map_err(sql_error)?);
    }
    Ok(all)
}

fn load_task_events(conn: &Connection) -> Result<Vec<TaskEvent>, OpenError> {
    let mut stmt = conn
        .prepare(
            "SELECT task, event, state, title, due, done, rule, remote_at
             FROM task_event ORDER BY task",
        )
        .map_err(sql_error)?;
    let rows = stmt
        .query_map([], |row| {
            let task: Vec<u8> = row.get(0)?;
            let state: String = row.get(2)?;
            let due: i64 = row.get(4)?;
            let parts = TaskId::from_bytes(&task)
                .zip(EventState::from_key(&state))
                .zip(i32::try_from(due).ok());
            Ok(match parts {
                Some(((task, state), due)) => Some(TaskEvent {
                    task,
                    event: row.get(1)?,
                    state,
                    synced: Synced {
                        title: row.get(3)?,
                        due: Day::from_days(due),
                        done: row.get(5)?,
                        rule: row.get(6)?,
                    },
                    remote_at: Timestamp::from_millis(row.get(7)?),
                }),
                None => None,
            })
        })
        .map_err(sql_error)?;
    let mut all = vec![];
    for row in rows {
        all.extend(row.map_err(sql_error)?);
    }
    Ok(all)
}

fn pdf_from_row(row: &Row) -> Result<PdfFile, OpenError> {
    let raw: Vec<u8> = row.get(0).map_err(|e| corrupt(format!("pdf: {e}")))?;
    let space: SpaceId = id_from(&raw, || "pdf: space".into())?;
    let bad = |what: String| corrupt(format!("pdf {space}: {what}"));
    let column = |e: rusqlite::Error| bad(e.to_string());
    let hash: String = row.get(2).map_err(column)?;
    let hash = ImageHash::parse(&hash).ok_or_else(|| bad(format!("hash {hash:?}")))?;
    let size: i64 = row.get(3).map_err(column)?;
    let pages: i64 = row.get(5).map_err(column)?;
    PdfFile::from_stored(
        space,
        row.get(1).map_err(column)?,
        hash,
        u64::try_from(size).map_err(|_| bad(format!("size {size}")))?,
        row.get(4).map_err(column)?,
        u32::try_from(pages).map_err(|_| bad(format!("pages {pages}")))?,
        row.get(6).map_err(column)?,
    )
    .ok_or_else(|| bad("a blank path".into()))
}

/// Every tag by id. Two whose names differ only in case are `Corrupt`, as
/// two blocks with one place in a document are, since no index stops them.
fn load_tags(conn: &Connection) -> Result<BTreeMap<TagId, Tag>, OpenError> {
    let tags = rows_of(
        conn,
        "SELECT id, name, created_at, color FROM tag ORDER BY id",
        tag_from_row,
    )?;
    let mut keys = BTreeMap::new();
    for tag in &tags {
        if let Some(other) = keys.insert(tag.key(), tag.id()) {
            return Err(corrupt(format!(
                "tag {}: its name {:?} is also tag {other}'s",
                tag.id(),
                tag.name().as_str()
            )));
        }
    }
    Ok(tags.into_iter().map(|tag| (tag.id(), tag)).collect())
}

fn tag_from_row(row: &Row) -> Result<Tag, OpenError> {
    let raw_id: Vec<u8> = row.get(0).map_err(|e| corrupt(format!("tag: {e}")))?;
    let id: TagId = id_from(&raw_id, || "tag: id".into())?;
    let bad = |what: String| corrupt(format!("tag {id}: {what}"));
    let column = |e: rusqlite::Error| bad(e.to_string());
    let text: String = row.get(1).map_err(column)?;
    let name = match TagName::from_stored(&text) {
        Ok(name) => name,
        _ => return Err(bad(format!("name {text:?} is not a tag name"))),
    };
    let created_at = Timestamp::from_millis(row.get(2).map_err(column)?);
    let color = match row.get::<_, Option<String>>(3).map_err(column)? {
        None => None,
        Some(key) => {
            Some(TagColor::from_key(&key).ok_or_else(|| bad(format!("unknown color {key:?}")))?)
        }
    };
    Ok(Tag::from_stored(id, name, created_at).with_color(color))
}

/// Each Space's tags. A row that names a missing tag is `Corrupt`.
fn load_space_tags(
    conn: &Connection,
    tags: &BTreeMap<TagId, Tag>,
) -> Result<BTreeMap<SpaceId, BTreeSet<TagId>>, OpenError> {
    let pairs = rows_of(conn, "SELECT space, tag FROM space_tag", |row| {
        let column = |e: rusqlite::Error| corrupt(format!("space_tag: {e}"));
        let space: SpaceId = id_from(&row.get::<_, Vec<u8>>(0).map_err(column)?, || {
            "space_tag: space".into()
        })?;
        let tag: TagId = id_from(&row.get::<_, Vec<u8>>(1).map_err(column)?, || {
            "space_tag: tag".into()
        })?;
        if !tags.contains_key(&tag) {
            return Err(corrupt(format!(
                "space_tag: space {space} names missing tag {tag}"
            )));
        }
        Ok((space, tag))
    })?;
    let mut carried: BTreeMap<SpaceId, BTreeSet<TagId>> = BTreeMap::new();
    for (space, tag) in pairs {
        carried.entry(space).or_default().insert(tag);
    }
    Ok(carried)
}

/// Each note's other names and details, in their order. A row that doesn't
/// parse is `Corrupt`.
#[expect(clippy::type_complexity, reason = "two maps, read together")]
fn load_space_names(
    conn: &Connection,
) -> Result<
    (
        BTreeMap<SpaceId, Vec<Title>>,
        BTreeMap<SpaceId, Vec<Detail>>,
    ),
    OpenError,
> {
    let space_of = |row: &Row, table: &str| -> Result<SpaceId, OpenError> {
        let raw: Vec<u8> = row.get(0).map_err(|e| corrupt(format!("{table}: {e}")))?;
        id_from(&raw, || format!("{table}: space"))
    };
    let named = rows_of(
        conn,
        "SELECT space, name FROM space_name ORDER BY space, ord",
        |row| {
            let space = space_of(row, "space_name")?;
            let text: String = row
                .get(1)
                .map_err(|e| corrupt(format!("space_name: {e}")))?;
            let name = Title::from_stored(&text).ok_or_else(|| {
                corrupt(format!(
                    "space_name: space {space}: {text:?} is not trimmed single-line text"
                ))
            })?;
            Ok((space, name))
        },
    )?;
    let held = rows_of(
        conn,
        "SELECT space, key, value FROM space_detail ORDER BY space, ord",
        |row| {
            let space = space_of(row, "space_detail")?;
            let column = |e: rusqlite::Error| corrupt(format!("space_detail: {e}"));
            let key: String = row.get(1).map_err(column)?;
            let value: String = row.get(2).map_err(column)?;
            let detail = Detail::from_stored(&key, &value).ok_or_else(|| {
                corrupt(format!(
                    "space_detail: space {space}: {key:?} is not a detail's key"
                ))
            })?;
            Ok((space, detail))
        },
    )?;
    let mut names: BTreeMap<SpaceId, Vec<Title>> = BTreeMap::new();
    for (space, name) in named {
        names.entry(space).or_default().push(name);
    }
    let mut details: BTreeMap<SpaceId, Vec<Detail>> = BTreeMap::new();
    for (space, detail) in held {
        details.entry(space).or_default().push(detail);
    }
    Ok((names, details))
}

fn rows_of<T>(
    conn: &Connection,
    sql: &str,
    parse: impl Fn(&Row) -> Result<T, OpenError>,
) -> Result<Vec<T>, OpenError> {
    let mut stmt = conn.prepare(sql).map_err(sql_error)?;
    let mut rows = stmt.query([]).map_err(sql_error)?;
    let mut parsed = vec![];
    while let Some(row) = rows.next().map_err(sql_error)? {
        parsed.push(parse(row)?);
    }
    Ok(parsed)
}

/// A 16-byte id, or `Corrupt` naming where it was read.
fn id_from<K>(
    raw: &[u8],
    place: impl FnOnce() -> String,
) -> Result<flumen_model::Id<K>, OpenError> {
    flumen_model::Id::from_bytes(raw)
        .ok_or_else(|| corrupt(format!("{}: {raw:02x?} is not 16 bytes", place())))
}

fn task_from_row(row: &Row) -> Result<Task, OpenError> {
    let raw_id: Vec<u8> = row.get(0).map_err(|e| corrupt(format!("task: {e}")))?;
    let id: TaskId = id_from(&raw_id, || "task: id".into())?;
    let bad = |what: String| corrupt(format!("task {id}: {what}"));
    let column = |e: rusqlite::Error| bad(e.to_string());

    let title: String = row.get(1).map_err(column)?;
    let done_at: Option<i64> = row.get(2).map_err(column)?;
    let due = match row.get::<_, Option<i64>>(3).map_err(column)? {
        None => None,
        Some(days) => Some(Day::from_days(
            i32::try_from(days).map_err(|_| bad(format!("due {days} is out of range")))?,
        )),
    };
    let joined: bool = row.get(6).map_err(column)?;
    let line = match (
        row.get::<_, Option<Vec<u8>>>(4).map_err(column)?,
        row.get::<_, Option<Vec<u8>>>(5).map_err(column)?,
    ) {
        (None, None) => None,
        (Some(space), Some(block)) => Some(Line::new(
            id_from(&space, || format!("task {id}: line_space"))?,
            id_from(&block, || format!("task {id}: line_block"))?,
            joined,
        )),
        _ => return Err(bad("line_space and line_block aren't both set".into())),
    };
    let time = |ix: usize| row.get::<_, i64>(ix).map(Timestamp::from_millis);
    let deleted_at: Option<i64> = row.get(9).map_err(column)?;
    // An estimate or a repeat Flumen can't read ends there, and the task loads.
    let estimate = row
        .get::<_, Option<i64>>(10)
        .map_err(column)?
        .and_then(|minutes| u32::try_from(minutes).ok())
        .and_then(Estimate::from_minutes);
    let repeat = match (
        row.get_ref(11).map_err(column)?.as_str_or_null(),
        row.get_ref(12).map_err(column)?.as_str_or_null(),
    ) {
        (Ok(Some(from)), Ok(Some(rule))) => Repeat::from_stored(rule, from),
        _ => None,
    };
    let remind_at: Option<i64> = row.get(13).map_err(column)?;
    let remind_days: Option<i64> = row.get(14).map_err(column)?;
    let remind_min: Option<i64> = row.get(15).map_err(column)?;
    let reminded_at: Option<i64> = row.get(16).map_err(column)?;
    // A place Flumen can't read puts the card on no column, and it loads
    // as a list task.
    let card = match (
        row.get::<_, Option<Vec<u8>>>(17).map_err(column)?,
        row.get::<_, Option<Vec<u8>>>(18).map_err(column)?,
    ) {
        (Some(on), Some(ord)) => ColumnId::from_bytes(&on)
            .zip(OrderKey::from_bytes(ord))
            .map(|(on, ord)| Card::new(on, ord)),
        _ => None,
    };
    let since: Option<i64> = row.get(19).map_err(column)?;
    let card = card.map(|card| card.with_since(since.map(Timestamp::from_millis)));
    let description: String = row.get(20).map_err(column)?;
    let steps: String = row.get(21).map_err(column)?;
    let labels: Vec<u8> = row.get(22).map_err(column)?;
    let labels: Vec<LabelId> = labels
        .chunks_exact(16)
        .filter_map(LabelId::from_bytes)
        .collect();
    // A colour Flumen can't read leaves the card without one.
    let cover = row
        .get::<_, Option<String>>(23)
        .map_err(column)?
        .and_then(|key| TagColor::from_key(&key));
    let reminder = match (remind_days, remind_min, remind_at) {
        (Some(days), Some(mins), _) => i16::try_from(days)
            .ok()
            .zip(u16::try_from(mins).ok())
            .and_then(|(d, m)| Reminder::on_due(d, (m / 60) as u8, (m % 60) as u8)),
        (_, _, Some(ts)) => Some(Reminder::at(Timestamp::from_millis(ts))),
        _ => None,
    };
    Task::from_stored(
        id,
        title,
        done_at.map(Timestamp::from_millis),
        due,
        line,
        time(7).map_err(column)?,
        time(8).map_err(column)?,
        deleted_at.map(Timestamp::from_millis),
    )
    .map(|task| {
        task.with_estimate(estimate)
            .with_repeat(repeat)
            .with_reminder(reminder, reminded_at.map(Timestamp::from_millis))
            .with_card(card)
            .with_card_details(&description, decode_steps(&steps), labels, cover)
    })
    .map_err(|e| bad(format!("{e:?}")))
}

fn folder_from_row(row: &Row) -> Result<Folder, OpenError> {
    let raw_id: Vec<u8> = row.get(0).map_err(|e| corrupt(format!("folder: {e}")))?;
    let id: FolderId = id_from(&raw_id, || "folder: id".into())?;
    let bad = |what: String| corrupt(format!("folder {id}: {what}"));
    let column = |e: rusqlite::Error| bad(e.to_string());
    let name: String = row.get(1).map_err(column)?;
    let parent = match row.get::<_, Option<Vec<u8>>>(2).map_err(column)? {
        None => None,
        Some(raw) => {
            Some(FolderId::from_bytes(&raw).ok_or_else(|| bad("parent is not 16 bytes".into()))?)
        }
    };
    let time = |ix: usize| row.get::<_, i64>(ix).map(Timestamp::from_millis);
    let deleted_at: Option<i64> = row.get(5).map_err(column)?;
    let shared_with_ai: bool = row.get(6).map_err(column)?;
    Folder::from_stored(
        id,
        name,
        parent,
        time(3).map_err(column)?,
        time(4).map_err(column)?,
        deleted_at.map(Timestamp::from_millis),
    )
    .map(|folder| folder.with_shared_with_ai(shared_with_ai))
    .map_err(|e| bad(format!("{e:?}")))
}

fn label_from_row(row: &Row) -> Result<Label, OpenError> {
    let raw_id: Vec<u8> = row
        .get(0)
        .map_err(|e| corrupt(format!("board_label: {e}")))?;
    let id: LabelId = id_from(&raw_id, || "board_label: id".into())?;
    let bad = |what: String| corrupt(format!("board_label {id}: {what}"));
    let column = |e: rusqlite::Error| bad(e.to_string());
    let title: String = row.get(1).map_err(column)?;
    let key: String = row.get(2).map_err(column)?;
    let color = TagColor::from_key(&key).ok_or_else(|| bad(format!("unknown color {key:?}")))?;
    let ord = OrderKey::from_bytes(row.get(3).map_err(column)?)
        .ok_or_else(|| bad("ord is empty or ends in a zero byte".into()))?;
    let time = |ix: usize| row.get::<_, i64>(ix).map(Timestamp::from_millis);
    let deleted_at: Option<i64> = row.get(6).map_err(column)?;
    Label::from_stored(
        id,
        title,
        color,
        ord,
        time(4).map_err(column)?,
        time(5).map_err(column)?,
        deleted_at.map(Timestamp::from_millis),
    )
    .map_err(|e| bad(format!("{e:?}")))
}

fn column_from_row(row: &Row) -> Result<Column, OpenError> {
    let raw_id: Vec<u8> = row
        .get(0)
        .map_err(|e| corrupt(format!("board_column: {e}")))?;
    let id: ColumnId = id_from(&raw_id, || "board_column: id".into())?;
    let bad = |what: String| corrupt(format!("board_column {id}: {what}"));
    let column = |e: rusqlite::Error| bad(e.to_string());
    let title: String = row.get(1).map_err(column)?;
    let ord = OrderKey::from_bytes(row.get(2).map_err(column)?)
        .ok_or_else(|| bad("ord is empty or ends in a zero byte".into()))?;
    let time = |ix: usize| row.get::<_, i64>(ix).map(Timestamp::from_millis);
    let deleted_at: Option<i64> = row.get(6).map_err(column)?;
    Column::from_stored(
        id,
        title,
        ord,
        row.get(3).map_err(column)?,
        time(4).map_err(column)?,
        time(5).map_err(column)?,
        deleted_at.map(Timestamp::from_millis),
    )
    .map_err(|e| bad(format!("{e:?}")))
}

fn completion_from_row(row: &Row) -> Result<Completion, OpenError> {
    let raw_id: Vec<u8> = row
        .get(0)
        .map_err(|e| corrupt(format!("completion: {e}")))?;
    let id: CompletionId = id_from(&raw_id, || "completion: id".into())?;
    let bad = |what: String| corrupt(format!("completion {id}: {what}"));
    let column = |e: rusqlite::Error| bad(e.to_string());
    let task: Vec<u8> = row.get(1).map_err(column)?;
    let task = id_from(&task, || format!("completion {id}: task"))?;
    let day = |ix: usize| -> Result<Day, OpenError> {
        let days: i64 = row.get(ix).map_err(column)?;
        i32::try_from(days)
            .map(Day::from_days)
            .map_err(|_| bad(format!("day {days} is out of range")))
    };
    Ok(Completion::from_stored(
        id,
        task,
        Timestamp::from_millis(row.get(2).map_err(column)?),
        day(3)?,
        day(4)?,
    ))
}

/// Every session with each task's share of its time.
fn load_sessions(conn: &Connection) -> Result<Vec<FocusSession>, OpenError> {
    let bad = |what: String| corrupt(format!("session_task: {what}"));
    let rows = rows_of(
        conn,
        "SELECT session, task, worked_ms FROM session_task ORDER BY session, task",
        |row| {
            let column = |e: rusqlite::Error| bad(e.to_string());
            let session: Vec<u8> = row.get(0).map_err(column)?;
            let task: Vec<u8> = row.get(1).map_err(column)?;
            let session: SessionId = id_from(&session, || "session_task: session".into())?;
            let task: TaskId = id_from(&task, || "session_task: task".into())?;
            let worked_ms: i64 = row.get(2).map_err(column)?;
            Ok((session, task, worked_ms))
        },
    )?;
    let mut shares: BTreeMap<SessionId, Vec<(TaskId, i64)>> = BTreeMap::new();
    for (session, task, worked_ms) in rows {
        shares.entry(session).or_default().push((task, worked_ms));
    }
    let sessions = rows_of(
        conn,
        "SELECT id, mode, started_at, ended_at, worked_ms, ending
         FROM session ORDER BY started_at, id",
        session_from_row,
    )?;
    Ok(sessions
        .into_iter()
        .map(|session| {
            let stored = shares.remove(&session.id()).unwrap_or_default();
            session.with_shares(stored)
        })
        .collect())
}

fn session_from_row(row: &Row) -> Result<FocusSession, OpenError> {
    let raw_id: Vec<u8> = row.get(0).map_err(|e| corrupt(format!("session: {e}")))?;
    let id: SessionId = id_from(&raw_id, || "session: id".into())?;
    let bad = |what: String| corrupt(format!("session {id}: {what}"));
    let column = |e: rusqlite::Error| bad(e.to_string());

    let mode: String = row.get(1).map_err(column)?;
    let mode = mode_from_key(&mode).ok_or_else(|| bad(format!("unknown mode {mode:?}")))?;
    let started_at = Timestamp::from_millis(row.get(2).map_err(column)?);
    let ended = match (
        row.get::<_, Option<i64>>(3).map_err(column)?,
        row.get::<_, Option<String>>(5).map_err(column)?,
    ) {
        (None, None) => None,
        (Some(at), Some(ending)) => Some((
            Timestamp::from_millis(at),
            ending_from_key(&ending).ok_or_else(|| bad(format!("unknown ending {ending:?}")))?,
        )),
        _ => return Err(bad("ended_at and ending aren't both set".into())),
    };
    let worked_ms: i64 = row.get(4).map_err(column)?;
    FocusSession::from_stored(id, mode, None, started_at, ended, worked_ms)
        .ok_or_else(|| bad("it ends before it starts or worked_ms is negative".into()))
}

fn link_from_row(row: &Row) -> Result<Link, OpenError> {
    let raw_id: Vec<u8> = row.get(0).map_err(|e| corrupt(format!("link: {e}")))?;
    let id: LinkId = id_from(&raw_id, || "link: id".into())?;
    let bad = |what: String| corrupt(format!("link {id}: {what}"));
    let column = |e: rusqlite::Error| bad(e.to_string());

    let from = match (
        row.get::<_, Option<Vec<u8>>>(1).map_err(column)?,
        row.get::<_, Option<Vec<u8>>>(2).map_err(column)?,
    ) {
        (Some(task), None) => LinkFrom::Task(id_from(&task, || format!("link {id}: task"))?),
        (None, Some(session)) => {
            LinkFrom::Session(id_from(&session, || format!("link {id}: session"))?)
        }
        _ => {
            return Err(bad(
                "it names both or neither of a task and a session".into()
            ));
        }
    };
    let space: Vec<u8> = row.get(3).map_err(column)?;
    let space = id_from(&space, || format!("link {id}: space"))?;
    Ok(Link::from_stored(id, from, space))
}

type TimerRow = (
    String,
    String,
    Option<String>,
    Option<Vec<u8>>,
    Option<i64>,
    i64,
    Option<i64>,
    i64,
    i64,
);

fn load_timer(conn: &Connection) -> Result<Timer, OpenError> {
    let bad = |what: String| corrupt(format!("timer: {what}"));
    let (state, mode, phase, session, since, banked_ms, length_ms, done, high_water): TimerRow =
        conn.query_row(
            "SELECT state, mode, phase, session, since, banked_ms, length_ms,
                    done_in_cycle, high_water
             FROM timer WHERE id = 1",
            [],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                    row.get(7)?,
                    row.get(8)?,
                ))
            },
        )
        .optional()
        .map_err(|e| bad(e.to_string()))?
        .ok_or_else(|| bad("there is no row".into()))?;
    let (run_started_at, run_restricted, no_mode): (Option<i64>, bool, bool) = conn
        .query_row(
            "SELECT run_started_at, run_restricted, no_mode FROM timer WHERE id = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .map_err(|e| bad(e.to_string()))?;

    let mode = mode_from_key(&mode).ok_or_else(|| bad(format!("unknown mode {mode:?}")))?;
    let phase = phase
        .map(|key| phase_from_key(&key).ok_or_else(|| bad(format!("unknown phase {key:?}"))))
        .transpose()?;
    let session: Option<SessionId> = session
        .map(|raw| id_from(&raw, || "timer: session".into()))
        .transpose()?;
    let interval = || match (phase, session) {
        (Some(Phase::Focus), Some(session)) => Ok(Interval::Focus(session)),
        (Some(Phase::ShortBreak), None) => Ok(Interval::ShortBreak),
        (Some(Phase::LongBreak), None) => Ok(Interval::LongBreak),
        _ => Err(bad(format!(
            "phase {phase:?} with session {session:?} isn't an interval"
        ))),
    };
    let state = match (state.as_str(), phase, since) {
        ("idle", None, None) => State::Idle,
        ("waiting", Some(next), None) => State::Waiting { next },
        ("running", _, Some(since)) => State::Running {
            interval: interval()?,
            since: Timestamp::from_millis(since),
            banked_ms,
            length_ms,
        },
        ("paused", _, None) => State::Paused {
            interval: interval()?,
            banked_ms,
            length_ms,
        },
        _ => {
            return Err(bad(format!(
                "{state:?} with phase {phase:?} and since {since:?}"
            )));
        }
    };
    let tasks: Vec<TaskId> = rows_of(
        conn,
        "SELECT task FROM timer_pick_task ORDER BY task",
        |row| {
            let raw: Vec<u8> = row.get(0).map_err(|e| bad(e.to_string()))?;
            id_from(&raw, || "timer_pick_task: task".into())
        },
    )?;
    let spaces = rows_of(conn, "SELECT space FROM timer_pick ORDER BY space", |row| {
        let raw: Vec<u8> = row.get(0).map_err(|e| bad(e.to_string()))?;
        id_from(&raw, || "timer_pick: space".into())
    })?;
    let done =
        u8::try_from(done).map_err(|_| bad(format!("done_in_cycle {done} is out of range")))?;
    let run = run_started_at.map(|at| Run::new(Timestamp::from_millis(at), run_restricted));
    Timer::from_stored(
        state,
        mode,
        Picks::new(tasks, spaces.into_iter().collect::<BTreeSet<_>>()),
        done,
        Timestamp::from_millis(high_water),
    )
    .map(|timer| timer.with_run(run).with_no_mode(no_mode))
    .ok_or_else(|| bad(format!("{state:?} can't happen in {mode:?}")))
}

fn load_prefs(conn: &Connection) -> Result<Prefs, OpenError> {
    let bad = |what: String| corrupt(format!("prefs: {what}"));
    let (
        focus,
        short,
        long,
        every,
        countdown,
        sound,
        notify,
        reminder_mode,
        hold_in_focus,
        move_every,
        move_sound,
    ): (u16, u16, u16, u8, u16, bool, bool, String, bool, u16, bool) = conn
        .query_row(
            "SELECT focus_min, short_min, long_min, long_every, countdown_min, sound, notify,
                    reminder_mode, hold_reminders_in_focus, move_every_min, move_sound
             FROM prefs WHERE id = 1",
            [],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                    row.get(7)?,
                    row.get(8)?,
                    row.get(9)?,
                    row.get(10)?,
                ))
            },
        )
        .optional()
        .map_err(|e| bad(e.to_string()))?
        .ok_or_else(|| bad("there is no row".into()))?;
    let reminder_mode = ReminderMode::from_key(&reminder_mode)
        .ok_or_else(|| bad(format!("unknown reminder_mode {reminder_mode:?}")))?;
    Prefs::new(focus, short, long, every, countdown, sound, notify)
        .map(|prefs| {
            prefs
                .with_reminder_mode(reminder_mode)
                .with_hold_reminders_in_focus(hold_in_focus)
                .with_move_every_min(move_every)
                .with_move_sound(move_sound)
        })
        .ok_or_else(|| bad("a value is out of its range".into()))
}

/// The playlist. An address no link may open reads as none, so it never
/// keeps the database from opening.
fn load_playlist(conn: &Connection) -> Result<Playlist, OpenError> {
    let (link, with_sessions): (Option<String>, bool) = conn
        .query_row(
            "SELECT playlist, playlist_with_sessions FROM prefs WHERE id = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(sql_error)?;
    let link = link.as_deref().and_then(WebUrl::parse);
    Ok(Playlist::new(link, with_sessions))
}

fn load_companion(conn: &Connection) -> Result<Companion, OpenError> {
    let bad = |what: String| corrupt(format!("companion: {what}"));
    let (enabled, icon_shown, hotkey): (bool, bool, String) = conn
        .query_row(
            "SELECT enabled, icon_shown, hotkey FROM companion WHERE id = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()
        .map_err(|e| bad(e.to_string()))?
        .ok_or_else(|| bad("there is no row".into()))?;
    Companion::from_stored(enabled, icon_shown, &hotkey)
        .ok_or_else(|| bad(format!("hotkey {hotkey:?} is not a hotkey")))
}

/// `ORDER BY monitor` compares bytes and `MonitorKey` compares a `String`,
/// which is the same order for UTF-8, so the rows arrive in key order.
fn place_from_row(row: &Row) -> Result<IconPlace, OpenError> {
    let monitor: String = row
        .get(0)
        .map_err(|e| corrupt(format!("icon_place: {e}")))?;
    let bad = |what: String| corrupt(format!("icon_place {monitor:?}: {what}"));
    let column = |e: rusqlite::Error| bad(e.to_string());
    let (x, y): (i64, i64) = (row.get(1).map_err(column)?, row.get(2).map_err(column)?);
    let placed_at: i64 = row.get(3).map_err(column)?;
    let key = MonitorKey::new(monitor.as_str())
        .ok_or_else(|| bad("the monitor is not a monitor key".into()))?;
    let offset = IconOffset::new(x, y).ok_or_else(|| bad(format!("{x},{y} is off the monitor")))?;
    Ok(IconPlace::from_stored(
        key,
        offset,
        Timestamp::from_millis(placed_at),
    ))
}

/// Takes the Space's tags out of `carried`, so what is left there names no
/// Space.
fn space_from_row(
    row: &Row,
    carried: &mut BTreeMap<SpaceId, BTreeSet<TagId>>,
) -> Result<Space, OpenError> {
    let raw_id: Vec<u8> = row.get(0).map_err(|e| corrupt(format!("space: {e}")))?;
    let id = SpaceId::from_bytes(&raw_id)
        .ok_or_else(|| corrupt(format!("space: id {raw_id:02x?} is not 16 bytes")))?;
    let bad = |what: String| corrupt(format!("space {id}: {what}"));
    let column = |e: rusqlite::Error| bad(e.to_string());

    let layout: String = row.get(1).map_err(column)?;
    let pdf: bool = row.get(9).map_err(column)?;
    let layout = layout_from_key(&layout, pdf)
        .ok_or_else(|| bad(format!("unknown layout {layout:?} (a PDF: {pdf})")))?;
    let title = match row.get::<_, Option<String>>(2).map_err(column)? {
        None => None,
        Some(text) => match Title::from_stored(&text) {
            Some(title) => Some(title),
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
    let opened_at = row
        .get::<_, Option<i64>>(6)
        .map_err(column)?
        .map(Timestamp::from_millis);
    let favorite: bool = row.get(7).map_err(column)?;
    let auto_title: bool = row.get(8).map_err(column)?;
    let folder = match row.get::<_, Option<Vec<u8>>>(10).map_err(column)? {
        None => None,
        Some(raw) => {
            Some(FolderId::from_bytes(&raw).ok_or_else(|| bad("folder is not 16 bytes".into()))?)
        }
    };
    let cover = match row.get::<_, Option<String>>(11).map_err(column)? {
        None => None,
        Some(hex) => {
            let image = ImageHash::parse(&hex)
                .ok_or_else(|| bad(format!("cover {hex:?} is not an image hash")))?;
            let focus: Option<u16> = row.get(12).map_err(column)?;
            let focus = focus.unwrap_or(Cover::FOCUS_MAX / 2);
            Some(
                Cover::from_stored(image, focus)
                    .ok_or_else(|| bad(format!("cover focus {focus} is past 1000")))?,
            )
        }
    };
    let tags = carried.remove(&id).unwrap_or_default();
    let inbox_fits = id != SpaceId::INBOX
        || (layout == Layout::Pages
            && lifecycle == Lifecycle::Active
            && !favorite
            && tags.is_empty());
    Space::from_stored(
        id, layout, title, lifecycle, created_at, updated_at, opened_at, favorite, tags,
    )
    .map(|space| {
        space
            .with_auto_title(auto_title)
            .with_folder(folder)
            .with_cover(cover)
    })
    .ok_or_else(|| {
        bad(if inbox_fits {
            "a time comes before created_at".into()
        } else {
            "the Inbox is trashed, a canvas, starred, or tagged".into()
        })
    })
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
            "SELECT id, ord, kind, lang, done, text, marks, textbox, created_at,
                 image, image_w, image_h, width,
                 (SELECT alt FROM block_alt WHERE block_alt.block = block.id),
                 (SELECT color FROM block_color WHERE block_color.block = block.id),
                 (SELECT depth FROM block_depth WHERE block_depth.block = block.id),
                 EXISTS (SELECT 1 FROM block_quote WHERE block_quote.block = block.id),
                 EXISTS (SELECT 1 FROM block_rule WHERE block_rule.block = block.id),
                 (SELECT look FROM block_callout WHERE block_callout.block = block.id),
                 (SELECT name FROM block_callout WHERE block_callout.block = block.id),
                 (SELECT folded FROM block_callout WHERE block_callout.block = block.id),
                 (SELECT target FROM block_embed WHERE block_embed.block = block.id),
                 (SELECT title FROM block_embed WHERE block_embed.block = block.id),
                 (SELECT url FROM block_link WHERE block_link.block = block.id),
                 (SELECT cols FROM block_table WHERE block_table.block = block.id),
                 (SELECT header FROM block_table WHERE block_table.block = block.id),
                 (SELECT align FROM block_table WHERE block_table.block = block.id)
             FROM block WHERE space = ?1 ORDER BY ord, id",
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
            "SELECT id, block, anchor, at, x, y, width, color, seq, points, pen, opacity, pace, grp
             FROM stroke WHERE space = ?1 ORDER BY seq, id",
        )
        .map_err(sql)?;
    let mut rows = stmt.query(params![space.to_bytes()]).map_err(sql)?;
    let mut strokes = vec![];
    while let Some(row) = rows.next().map_err(sql)? {
        strokes.push(stroke_from_row(row, space)?);
    }
    let document = match layout {
        Layout::Pages => Document::pages(space, blocks, strokes),
        // What is drawn on a PDF note's pages sits as on a note space.
        Layout::Pdf => Document::pdf(
            space,
            load_view(conn, space)?,
            load_boxes(conn, space)?,
            blocks,
            strokes,
        ),
        Layout::Canvas => Document::canvas(
            space,
            load_view(conn, space)?,
            load_boxes(conn, space)?,
            blocks,
            strokes,
        ),
    };
    let document = document.map_err(|e| format!("document {space}: {e:?}"))?;
    let locked = load_locked(conn, space)?;
    let is_locked = |id: [u8; 16]| locked.contains(&id);
    let shapes = load_shapes(conn, space)?
        .into_iter()
        .map(|shape| {
            let on = is_locked(shape.id().to_bytes());
            shape.with_locked(on)
        })
        .collect();
    let connections = load_connections(conn, space)?
        .into_iter()
        .map(|line| {
            let on = is_locked(line.id().to_bytes());
            line.with_locked(on)
        })
        .collect();
    Ok(document
        .with_locked(&is_locked)
        .with_shapes(shapes)
        .with_connections(connections))
}

/// Notes an object as locked, or not, in the `locked` table.
fn write_lock(
    conn: &Connection,
    id: [u8; 16],
    space: SpaceId,
    locked: bool,
) -> rusqlite::Result<()> {
    match locked {
        true => conn
            .prepare_cached(LOCKED_UPSERT)?
            .execute(params![id, space.to_bytes()])?,
        false => conn.prepare_cached(LOCKED_DELETE)?.execute(params![id])?,
    };
    Ok(())
}

/// The ids of a note's locked objects.
fn load_locked(conn: &Connection, space: SpaceId) -> Result<HashSet<[u8; 16]>, String> {
    let sql = |e: rusqlite::Error| format!("locked: {e}");
    let mut stmt = conn
        .prepare_cached("SELECT id FROM locked WHERE space = ?1")
        .map_err(sql)?;
    let ids = stmt
        .query_map(params![space.to_bytes()], |row| row.get::<_, Vec<u8>>(0))
        .map_err(sql)?
        .filter_map(|id| id.ok()?.try_into().ok())
        .collect();
    Ok(ids)
}

/// The note's shapes. A row that doesn't parse is left out, as a line's is,
/// so one bad shape never keeps a note from opening.
fn load_shapes(conn: &Connection, space: SpaceId) -> Result<Vec<Shape>, String> {
    let sql = |e: rusqlite::Error| format!("shape: {e}");
    let mut stmt = conn
        .prepare_cached(
            "SELECT id, kind, block, anchor, at, x, y, box_x, box_y, box_w, box_h, angle, stroke,
                 fill, fill_color, width, dash, rough, round, opacity, seq, grp, gradient,
                 gradient_to, title
             FROM shape WHERE space = ?1 ORDER BY seq, id",
        )
        .map_err(sql)?;
    let mut rows = stmt.query(params![space.to_bytes()]).map_err(sql)?;
    let mut shapes = vec![];
    while let Some(row) = rows.next().map_err(sql)? {
        shapes.extend(shape_from_row(row, space));
    }
    Ok(shapes)
}

fn group_from(raw: Option<Vec<u8>>) -> Option<GroupId> {
    GroupId::from_bytes(&raw?)
}

fn shape_from_row(row: &Row, space: SpaceId) -> Option<Shape> {
    let text = |ix: usize| row.get::<_, String>(ix).ok();
    let real = |ix: usize| row.get::<_, f64>(ix).ok().map(|v| v as f32);
    let anchor = anchor_from_key(
        &text(3)?,
        row.get(2).ok()?,
        row.get(4).ok()?,
        (row.get(5).ok()?, row.get(6).ok()?),
    )
    .ok()?;
    let look = Look {
        stroke: InkColor::from_key(&text(12)?)?,
        fill: Fill::from_key(&text(13)?)?,
        fill_color: InkColor::from_key(&text(14)?)?,
        width: InkWidth::from_key(&text(15)?)?,
        dash: Dash::from_key(&text(16)?)?,
        rough: Rough::from_key(&text(17)?)?,
        round: row.get::<_, i64>(18).ok()? != 0,
        opacity: u8::try_from(row.get::<_, i64>(19).ok()?).ok()?,
        gradient: match (
            row.get::<_, Option<String>>(22).ok()?,
            row.get::<_, Option<String>>(23).ok()?,
        ) {
            (Some(dir), Some(to)) => Some(Gradient {
                to: InkColor::from_key(&to)?,
                dir: GradientDir::from_key(&dir)?,
            }),
            _ => None,
        },
    };
    Shape::from_stored(
        ShapeId::from_bytes(&row.get::<_, Vec<u8>>(0).ok()?)?,
        space,
        ShapeKind::from_key(&text(1)?)?,
        anchor,
        [real(7)?, real(8)?],
        [real(9)?, real(10)?],
        real(11)?,
        look,
        u64::try_from(row.get::<_, i64>(20).ok()?).ok()?,
        group_from(row.get(21).ok()?),
    )
    .ok()
    .map(|shape| shape.with_title(&text(24).unwrap_or_default()))
}

/// The note space's connections. A row that doesn't parse is left out, as
/// `Document::with_connections` leaves out one whose box is gone, so one bad
/// line never keeps a note from opening.
fn load_connections(
    conn: &Connection,
    space: SpaceId,
) -> Result<Vec<flumen_model::Connection>, String> {
    let sql = |e: rusqlite::Error| format!("connection: {e}");
    let mut stmt = conn
        .prepare_cached(
            "SELECT id, from_box, from_shape, from_side, from_x, from_y, from_head,
                 to_box, to_shape, to_side, to_x, to_y, to_head,
                 color, label, line, seq, width, dash, rough, opacity,
                 anchor, block, at, x, y, grp, bend_x, bend_y
             FROM connection WHERE space = ?1 ORDER BY seq, id",
        )
        .map_err(sql)?;
    let mut rows = stmt.query(params![space.to_bytes()]).map_err(sql)?;
    let mut connections = vec![];
    while let Some(row) = rows.next().map_err(sql)? {
        connections.extend(connection_from_row(row, space));
    }
    Ok(connections)
}

fn connection_from_row(row: &Row, space: SpaceId) -> Option<flumen_model::Connection> {
    let text = |ix: usize| row.get::<_, String>(ix).ok();
    // The six columns of one end, from `at`: box, shape, side, x, y, head.
    let end = |at: usize| {
        let side = |ix: usize| BoxSide::from_key(&text(ix)?);
        let textbox: Option<Vec<u8>> = row.get(at).ok()?;
        let shape: Option<Vec<u8>> = row.get(at + 1).ok()?;
        let place = match (textbox, shape) {
            (Some(raw), _) => EndAt::Box {
                textbox: BoxId::from_bytes(&raw)?,
                side: side(at + 2)?,
            },
            (None, Some(raw)) => EndAt::Shape {
                shape: ShapeId::from_bytes(&raw)?,
                side: side(at + 2)?,
            },
            (None, None) => EndAt::Free {
                at: [
                    row.get::<_, f64>(at + 3).ok()? as f32,
                    row.get::<_, f64>(at + 4).ok()? as f32,
                ],
            },
        };
        Some(End {
            at: place,
            head: Head::from_key(&text(at + 5)?)?,
        })
    };
    let color = InkColor::from_key(&text(13)?)?;
    let look = Look {
        stroke: color,
        width: InkWidth::from_key(&text(17)?)?,
        dash: Dash::from_key(&text(18)?)?,
        rough: Rough::from_key(&text(19)?)?,
        opacity: u8::try_from(row.get::<_, i64>(20).ok()?).ok()?,
        ..Look::plain_line(color)
    };
    let anchor = anchor_from_key(
        &text(21)?,
        row.get(22).ok()?,
        row.get(23).ok()?,
        (row.get(24).ok()?, row.get(25).ok()?),
    )
    .ok()?;
    let line = flumen_model::Connection::from_stored(
        ConnectionId::from_bytes(&row.get::<_, Vec<u8>>(0).ok()?)?,
        space,
        end(1)?,
        end(7)?,
        Tint::Text,
        &text(14)?,
        LineStyle::from_key(&text(15)?)?,
        u64::try_from(row.get::<_, i64>(16).ok()?).ok()?,
    )?;
    let bend = match (
        row.get::<_, Option<f64>>(27).ok()?,
        row.get::<_, Option<f64>>(28).ok()?,
    ) {
        (Some(x), Some(y)) => Some([x as f32, y as f32]),
        _ => None,
    };
    let line = line.styled(look, anchor, group_from(row.get(26).ok()?));
    Some(line.with_bend(bend))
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
            "SELECT id, x, y, width, seq, border, grp, fill.color, fill.gradient,
                 fill.gradient_to, text_color, text_size, text_align, frame, min_height,
                 border_hex, fixed_width
             FROM textbox LEFT JOIN textbox_fill AS fill ON fill.textbox = textbox.id
             WHERE space = ?1 ORDER BY seq, id",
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
    let border: Option<String> = row.get(5).map_err(column)?;
    let border = match border {
        Some(key) => {
            Some(Tint::from_key(&key).ok_or_else(|| bad(format!("unknown border {key:?}")))?)
        }
        None => None,
    };
    // An exact border, which `border` holds the nearest palette colour of.
    let exact: Option<String> = row.get(15).map_err(column)?;
    let border = match exact {
        Some(raw) => Some(Tint::Hex(
            flumen_model::parse_hex(&raw).ok_or_else(|| bad(format!("unknown border {raw:?}")))?,
        )),
        None => border,
    };
    let group = group_from(row.get(6).map_err(column)?);
    let tint = |ix: usize| -> Result<Option<Tint>, String> {
        let key: Option<String> = row.get(ix).map_err(column)?;
        key.map(|key| Tint::from_key(&key).ok_or_else(|| bad(format!("unknown colour {key:?}"))))
            .transpose()
    };
    let dir: Option<String> = row.get(8).map_err(column)?;
    let dir = dir
        .map(|key| {
            GradientDir::from_key(&key).ok_or_else(|| bad(format!("unknown gradient {key:?}")))
        })
        .transpose()?;
    let fill = tint(7)?.map(|color| BoxFill {
        color,
        gradient: None,
    });
    let fill = match (fill, tint(9)?, dir) {
        (Some(fill), Some(to), Some(dir)) => Some(BoxFill {
            gradient: Some((to, dir)),
            ..fill
        }),
        (fill, ..) => fill,
    };
    let key = |ix: usize| -> Result<String, String> { row.get(ix).map_err(column) };
    let text = BoxText {
        color: tint(10)?.unwrap_or(Tint::Text),
        size: TextSize::from_key(&key(11)?).ok_or_else(|| bad("unknown text size".into()))?,
        align: TextAlign::from_key(&key(12)?)
            .ok_or_else(|| bad("unknown text alignment".into()))?,
    };
    let frame = BoxFrame::from_key(&key(13)?).ok_or_else(|| bad("unknown frame".into()))?;
    let min_height: Option<f64> = row.get(14).map_err(column)?;
    let fixed = row.get(16).map_err(column)?;
    TextBox::from_stored(id, space, [x as f32, y as f32], width as f32, seq)
        .map(|textbox| {
            textbox
                .with_border(border)
                .with_fill(fill)
                .with_text(text)
                .with_frame(frame)
                .with_min_height(min_height.map(|h| h as f32))
                .with_fixed_width(fixed)
                .with_group(group)
        })
        .map_err(|e| bad(format!("{e:?}")))
}

/// A `block_callout` row's look, name, and folded columns, `None` when the
/// block has no row.
fn callout_from_row(
    look: Option<String>,
    name: Option<String>,
    folded: Option<i64>,
) -> Result<Option<Callout>, String> {
    let Some(look) = look else {
        return Ok(None);
    };
    let look = CalloutLook::from_key(&look).ok_or_else(|| format!("callout look {look:?}"))?;
    let folded = match folded {
        Some(0) => false,
        Some(1) => true,
        other => return Err(format!("callout folded is {other:?}")),
    };
    let name = match name {
        None => None,
        Some(name) => {
            Some(CalloutName::new(&name).ok_or_else(|| format!("callout name {name:?}"))?)
        }
    };
    Ok(Some(Callout { look, folded, name }))
}

/// A `block_table` row's cols, header, and align columns, `None` when the
/// block has no row.
fn table_from_row(
    cols: Option<i64>,
    header: Option<i64>,
    align: Option<String>,
) -> Result<Option<Table>, String> {
    let Some(cols) = cols else {
        return Ok(None);
    };
    let header = match header {
        Some(0) => false,
        Some(1) => true,
        other => return Err(format!("table header is {other:?}")),
    };
    let align = align.unwrap_or_default();
    Table::from_stored(cols, header, &align)
        .map(Some)
        .ok_or_else(|| format!("table of {cols} columns aligned {align:?}"))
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
    let lang: Option<String> = row.get(3).map_err(column)?;
    let done = match row.get::<_, i64>(4).map_err(column)? {
        0 => false,
        1 => true,
        other => return Err(bad(format!("done is {other}"))),
    };
    let image: ImageColumns = (
        row.get(9).map_err(column)?,
        row.get(10).map_err(column)?,
        row.get(11).map_err(column)?,
        row.get(12).map_err(column)?,
    );
    let quote: bool = row.get(16).map_err(column)?;
    let rule: bool = row.get(17).map_err(column)?;
    let callout = callout_from_row(
        row.get(18).map_err(column)?,
        row.get(19).map_err(column)?,
        row.get(20).map_err(column)?,
    )
    .map_err(bad)?;
    // Columns 21 to 23 are a card's, read below.
    let table = table_from_row(
        row.get(24).map_err(column)?,
        row.get(25).map_err(column)?,
        row.get(26).map_err(column)?,
    )
    .map_err(bad)?;
    let depth: Option<u8> = row.get(15).map_err(column)?;
    let kind = kind_from_key(&key, lang.as_deref(), done, image.clone()).ok_or_else(|| {
        bad(if key == "image" || image != NO_IMAGE {
            format!(
                "kind {key:?} with lang {lang:?}, done {done}, and image columns {image:?} doesn't parse"
            )
        } else {
            format!("unknown kind {key:?} with lang {lang:?} and done {done}")
        })
    })?;
    let text: String = row.get(5).map_err(column)?;
    let kind = match (kind, quote, rule, callout, table) {
        (BlockKind::Paragraph, true, false, None, None) => BlockKind::Quote,
        (BlockKind::Paragraph, false, true, None, None) => BlockKind::Divider,
        (BlockKind::Paragraph, false, false, Some(callout), None) => BlockKind::Callout(callout),
        (BlockKind::Paragraph, false, false, None, Some(table)) => BlockKind::Table(table),
        (kind, false, false, None, None) => kind,
        (kind, true, _, _, _) => return Err(bad(format!("a quote row on a {kind:?}"))),
        (kind, false, true, _, _) => return Err(bad(format!("a divider row on a {kind:?}"))),
        (kind, false, false, Some(_), _) => {
            return Err(bad(format!("a callout row on a {kind:?}")));
        }
        (kind, false, false, None, Some(_)) => {
            return Err(bad(format!("a table row on a {kind:?}")));
        }
    };
    let embed: Option<Vec<u8>> = row.get(21).map_err(column)?;
    let embed_title: Option<String> = row.get(22).map_err(column)?;
    let url: Option<String> = row.get(23).map_err(column)?;
    let (kind, aside) = match (kind, embed, url) {
        (kind, None, None) => (kind, None),
        (BlockKind::Paragraph, Some(raw), None) => {
            let target = SpaceId::from_bytes(&raw)
                .ok_or_else(|| bad(format!("a card's note {raw:02x?} is not 16 bytes")))?;
            (BlockKind::NoteCard { target }, embed_title)
        }
        (BlockKind::Paragraph, None, Some(url)) => (BlockKind::LinkCard, Some(url)),
        (kind, _, _) => return Err(bad(format!("a card row on a {kind:?}"))),
    };
    let depth = match depth {
        Some(depth) if !kind.is_list() || !(1..=MAX_DEPTH).contains(&depth) => {
            return Err(bad(format!("depth {depth} on a {kind:?}")));
        }
        depth => depth.unwrap_or(0),
    };
    let marks: String = row.get(6).map_err(column)?;
    let (spans, links) =
        spans_from_text(&marks).ok_or_else(|| bad(format!("marks {marks:?} don't parse")))?;
    let marks = Marks::from_spans(&text, &spans)
        .and_then(|marks| marks.with_links(&text, links))
        .map_err(|e| bad(format!("marks: {e:?}")))?;
    let textbox = match row.get::<_, Option<Vec<u8>>>(7).map_err(column)? {
        None => None,
        Some(raw) => Some(
            BoxId::from_bytes(&raw)
                .ok_or_else(|| bad(format!("textbox {raw:02x?} is not 16 bytes")))?,
        ),
    };
    let created_at: Option<i64> = row.get(8).map_err(column)?;
    Block::from_stored(
        id,
        space,
        textbox,
        order,
        kind,
        text,
        marks,
        created_at.map(Timestamp::from_millis),
    )
    .map(|block| {
        let alt: Option<String> = row.get(13).ok().flatten();
        let color: Option<String> = row.get(14).ok().flatten();
        block
            .with_alt(alt.as_deref().unwrap_or(""))
            .with_color(color.as_deref().and_then(flumen_model::TagColor::from_key))
            .with_depth(depth)
            .with_aside(aside.as_deref().unwrap_or(""))
    })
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
    let width =
        InkWidth::from_key(&width).ok_or_else(|| bad(format!("unknown width {width:?}")))?;
    let color: String = row.get(7).map_err(column)?;
    let color =
        InkColor::from_key(&color).ok_or_else(|| bad(format!("unknown color {color:?}")))?;
    let seq: i64 = row.get(8).map_err(column)?;
    let seq = u64::try_from(seq).map_err(|_| bad(format!("seq {seq} is negative")))?;
    let blob: Vec<u8> = row.get(9).map_err(column)?;
    let points = points_from_blob(&blob)
        .ok_or_else(|| bad(format!("points are {} bytes, not whole points", blob.len())))?;
    let pen: String = row.get(10).map_err(column)?;
    let pen = PenKind::from_key(&pen).ok_or_else(|| bad(format!("unknown pen {pen:?}")))?;
    let opacity: i64 = row.get(11).map_err(column)?;
    let look = StrokeLook {
        pen,
        opacity: u8::try_from(opacity).map_err(|_| bad(format!("opacity {opacity}")))?,
        pace: pace_from_blob(row.get(12).map_err(column)?),
        group: group_from(row.get(13).map_err(column)?),
    };
    Stroke::from_stored(id, space, anchor, width, color, seq, points)
        .map(|stroke| stroke.with_look(look))
        .map_err(|e| bad(format!("{e:?}")))
}

fn corrupt(reason: String) -> OpenError {
    OpenError::Corrupt { reason }
}

#[cfg(test)]
mod mark_tokens {
    use super::*;

    #[test]
    fn highlight_and_strike_are_their_own_letters() {
        let text = "keep this, drop that";
        let spans = [
            MarkSpan {
                start: 5,
                end: 9,
                mark: Mark::Highlight,
            },
            MarkSpan {
                start: 11,
                end: 20,
                mark: Mark::Strike,
            },
        ];
        let marks = Marks::from_spans(text, &spans).unwrap();
        let stored = marks_text(&marks);
        assert_eq!(stored, "h5-9 s11-20");
        assert_eq!(spans_from_text(&stored), Some((spans.to_vec(), vec![])));
    }
}
