//! The pure domain of Focus. No GPUI and no SQLite.

mod code_lang;
mod companion;
mod connection;
mod day;
mod document;
mod edit;
mod estimate;
pub mod export;
mod history;
mod id;
mod image;
mod ink;
mod library;
mod link;
mod marks;
mod order;
mod prefs;
mod repeat;
mod review;
mod session;
mod space;
mod tag;
mod task;
mod textbox;
mod time;
mod timer;
mod ui;
mod viewport;

pub use code_lang::CodeLang;
pub use companion::{
    Companion, Hotkey, HotkeyKey, IconOffset, IconPlace, KeyKind, Mods, MonitorKey,
};
pub use connection::{
    BoxSide, Connection, ConnectionChange, End, Head, LABEL_MAX, LineStyle, Tint, clean_label,
};
pub use day::{Day, Weekday};
pub use document::{
    Block, BlockError, BlockKind, CardParts, Document, DocumentError, HeadingLevel, Marker, Point,
    Rev, Selected, Selection, TextRange,
};
pub use edit::{
    DeleteBy, Edit, ImageAt, InsertBy, NewImage, StrokeCut, StrokeOrigin, StrokePlacement,
};
pub use estimate::Estimate;
pub use export::{
    Asset, AssetSource, Drawing, canvas_file_name, canvas_files_dir_name, file_name, file_stem,
    files_dir_name, is_asset_name, json_canvas, markdown, sanitize_file_stem, sniff_ext,
};
pub use id::{
    BlockId, BoxId, CompletionId, ConnectionId, Id, LinkId, SessionId, SpaceId, StrokeId, TagId,
    TaskId,
};
pub use image::{Image, ImageFit, ImageHash, ImageWidth, PixelSize};
pub use ink::{InkAnchor, InkColor, InkWidth, Stroke, StrokeError, cut};
pub use library::{
    Blocked, CaptureFrom, Captured, Change, Chime, FIRST_LINE_MAX, Library, MoveError,
    NeedsDocument, NoteFilter, NoteSort, Persist, RECENT_WINDOW_MS, Refused, Renamed, SCRATCH_TAG,
    Snapshot, SpaceFilter, SpacesView, ToTask, first_line,
};
pub use link::{Link, LinkFrom};
pub use marks::{Mark, MarkSet, MarkSpan, Marks, MarksError};
pub use order::OrderKey;
pub use prefs::Prefs;
pub use repeat::{Completion, MOST_EVERY, MonthDay, Repeat, RepeatFrom, Rule, Unit, Weekdays};
pub use review::{Face, Grade, Review, Side};
pub use session::{Ending, FocusSession, Mode};
pub use space::{Layout, Lifecycle, Space, Title};
pub use tag::{TAG_NAME_MAX, Tag, TagColor, TagKey, TagName, TagNameError};
pub use task::{Line, NoRepeat, Task, TaskError, UNTITLED_TASK};
pub use textbox::{TextBox, TextBoxError};
pub use time::Timestamp;
pub use timer::{Interval, Phase, Picks, Run, SHORTEST_SESSION_MS, State, Timer};
pub use ui::{Page, TasksView, UiState};
pub use viewport::Viewport;
