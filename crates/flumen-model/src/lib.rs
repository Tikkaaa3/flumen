//! The pure domain of Flumen. No GPUI and no SQLite.

mod board;
mod calendar;
mod callout;
mod card_image;
mod cards_tsv;
mod cloze;
mod code_lang;
mod companion;
mod connection;
mod day;
mod document;
mod edit;
mod estimate;
pub mod export;
mod folder;
mod fsrs;
mod history;
mod id;
mod image;
mod ink;
pub mod layout;
mod library;
mod link;
mod markdown_import;
mod marks;
mod order;
mod pdf;
pub mod plain;
mod prefs;
mod repeat;
mod review;
mod session;
mod shape;
mod space;
mod table;
mod tag;
mod task;
mod textbox;
mod time;
mod timer;
mod ui;
mod vault;
mod viewport;

pub use board::{
    COLUMN_TITLE_MAX, Card, Column, ColumnError, DESCRIPTION_MAX, DeletedColumn, LABEL_TITLE_MAX,
    Label, STARTING_COLUMNS, STEP_TEXT_MAX, STEPS_MAX, Step, clean_description, decode_steps,
    encode_steps,
};
pub use calendar::{
    Calendar, CalendarEntry, CalendarRead, CalendarSource, EventState, GoogleAccount, IcsRefused,
    ListedCalendar, Synced, TaskEvent, TaskFields, TaskSync, clean_ics_link,
};
pub use callout::{
    Callout, CalloutCard, CalloutLook, CalloutName, callout_cards, callout_cards_of, callout_parts,
    parsed_callout_cards,
};
pub use card_image::{CardDisplay, card_display, image_token, image_tokens};
pub use cards_tsv::{
    CsvCardsError, cards_tsv_file_name, export_cards_tsv, group_cards_tsv_file_name,
    parse_cards_csv, parse_cards_tsv,
};
pub use cloze::{
    ClozeFace, ClozeSpan, NoteFace, RenderedCloze, cloze_indices, has_clozes,
    normalize_clozes_for_anki, note_face, parse_clozes, render_cloze_card, render_cloze_slice,
    slice_marks,
};
pub use code_lang::CodeLang;
pub use companion::{
    Companion, Hotkey, HotkeyKey, IconOffset, IconPlace, KeyKind, Mods, MonitorKey,
};
pub use connection::{
    BoxSide, Connection, ConnectionChange, End, EndAt, Head, LABEL_MAX, LineStyle, Tint,
    clean_label,
};
pub use day::{Day, Weekday};
pub use document::{
    ALT_MAX, Block, BlockError, BlockKind, CardParts, Document, DocumentError, HeadingLevel,
    HiddenLink, MAX_DEPTH, Marker, Point, Rev, Selected, Selection, TextRange, clean_alt,
};
pub use edit::{
    BoxPlacement, DeleteBy, Edit, Fragment, ImageAt, InsertBy, LayerItem, LinePlacement,
    LookChange, NewCard, NewImage, NewLine, NewShape, ObjectIds, Paste, PastedBox, PastedLine,
    PastedShape, PastedStroke, Reorder, ShapePlacement, StrokeCut, StrokeOrigin, StrokePlacement,
};
pub use estimate::Estimate;
pub use export::{
    Asset, AssetSource, Cards, Drawing, HiddenNotes, NotePaths, NoteTitles, PRIVATE_LINK,
    ai_markdown, box_markdown, canvas_file_name, canvas_files_dir_name, file_name, file_stem,
    files_dir_name, hide_links, is_asset_name, json_canvas, markdown, markdown_hiding,
    markdown_with, png_file_name, sanitize_file_stem, sniff_ext, svg_file_name, vault_canvas,
    vault_markdown,
};
pub use folder::{FOLDER_NAME_MAX, Folder, FolderError, folder_name};
pub use fsrs::{CardSchedule, format_interval, format_minutes};
pub use id::{
    BlockId, BoxId, CalendarId, ColumnId, CompletionId, ConnectionId, FolderId, GroupId, Id,
    LabelId, LinkId, MarkupId, SessionId, ShapeId, SpaceId, StrokeId, TagId, TaskId,
};
pub use image::{Image, ImageFit, ImageHash, ImageWidth, PixelSize};
pub use ink::{
    InkAnchor, InkColor, InkWidth, OPACITY, PenKind, Stroke, StrokeError, StrokeLook, cut, hex,
    parse_hex,
};
pub use layout::{
    Beside, CHECKED_LINES, Direction, GAP_ACROSS, GAP_LAYERS, LayoutEdge, LayoutNode,
    LayoutRequest, LayoutResult, RELATIVE_GAP, Relative, lay_out,
};
pub use library::TrashedFolder;
pub use library::{
    AI_FOLDER, AI_PATH_DEPTH_MAX, ALWAYS_MAX, Added, AddedCards, AiAuthor, AiContext, AiHome,
    AiNoteError, AiPreference, AiScope, AiTagging, AiTopic, Blocked, CanvasEdgeEndSpec,
    CanvasEdgeSpec, CanvasEdgeUpdate, CanvasLayer, CanvasLookPatch, CanvasNodeSpec,
    CanvasNodeUpdate, CanvasOps, CanvasShapeSpec, CanvasShapeUpdate, CanvasSpec, CaptureFrom,
    Captured, CardStatus, Change, Chime, CopiedBlocks, CreatedCanvas, DEFAULT_AI_TAG,
    FIRST_LINE_MAX, FolderEdit, FolderEditKind, FolderPlace, GradeStep, HomeMove, INDEX_LINE_MAX,
    INDEX_TITLE, InsertAt, KnownTitles, LINK_CARD_WIDTH, LabelAt, Library, LinkedFrom, MeasureBox,
    MoveError, NOTE_CARD_SIZE, NeedsDocument, NodeCard, NoteFilter, NoteLinkState, NoteSort,
    PREFERENCES_FOLDER, PROJECT_INDEX_MAX, PROJECTS_FOLDER, PageEdits, PageOp, PathError, Persist,
    Purged, Quick, QuickRefused, QuickTo, RECENT_WINDOW_MS, Refused, Removed, Renamed, SCRATCH_TAG,
    SKILLS_FOLDER, ShapeLabel, Snapshot, SpaceFilter, SpacesView, StoredNoteLink,
    TRASH_RETENTION_DAYS, TRASH_RETENTION_MS, TagMatch, ToTask, UpdatedCanvas, VaultBody,
    VaultBuild, VaultFile, VaultImported, VersionCard, code_text, file_title, first_line,
    is_setup_line, label_shape, link_title, parse_allowlist_tag, shape_label, shape_labels,
};
pub use link::{Link, LinkFrom};
pub use markdown_import::{
    ImportNote, ParsedBlock, WEB_IMAGE_BECAME, link_note_titles, parse_canvas_markdown,
    parse_code_lang, parse_inline_markdown, parse_markdown, parse_markdown_report,
};
pub use marks::{LinkSpan, LinkTarget, Mark, MarkSet, MarkSpan, Marks, MarksError, WebUrl};
pub use order::OrderKey;
pub use pdf::{
    KeptCopy, Located, Markup, MarkupKind, PdfFile, PdfMarks, PdfSeen, UNUSED_COPY_DAYS,
    foreign_key, foreign_key_nth, same_path,
};
pub use prefs::{Prefs, ReminderMode};
pub use repeat::{Completion, MOST_EVERY, MonthDay, Repeat, RepeatFrom, Rule, Unit, Weekdays};
pub use review::{
    AGAIN_STEP_MINUTES, CardRef, Face, Grade, GradedCard, LEARN_STEP_MINUTES, Outcome, Review,
    Side, Sight, StudyItems,
};
pub use session::{Ending, FocusSession, Mode};
pub use shape::{
    Dash, FRAME_TITLE, Fill, Gradient, GradientDir, Group, Look, Rough, Shape, ShapeError,
    ShapeKind, clean_frame_title, second_color,
};
pub use space::{
    Cover, DETAILS_MAX, Detail, KEY_CHARS_MAX, Layout, Lifecycle, NAME_CHARS_MAX, NAMES_MAX, Space,
    Title, VALUE_CHARS_MAX,
};
pub use table::{
    ColAlign, Table, TableOp, caret_cell, cell_at, tab_separated, table_cells, table_text,
    typed_row, widest_row,
};
pub use tag::{TAG_NAME_MAX, Tag, TagColor, TagKey, TagName, TagNameError};
pub use task::{Line, NoRepeat, Reminder, Task, TaskError, UNTITLED_TASK};
pub use textbox::{
    BoxFill, BoxFillChange, BoxFrame, BoxHolds, BoxLookChange, BoxText, CARD_PAD, PLAIN_PAD,
    TextAlign, TextBox, TextBoxError, TextSize, box_pad,
};
pub use time::Timestamp;
pub use timer::{Interval, Phase, Picks, Run, SHORTEST_SESSION_MS, State, Timer};
pub use ui::{Page, TasksView, UiState};
pub use vault::{
    FrontMatter, RESERVED_KEYS, front_matter, hash_tags, is_front_matter, read_front_matter,
    split_front_matter, wiki_target,
};
pub use viewport::Viewport;
