//! The pure domain of Focus. No GPUI and no SQLite.

mod document;
mod edit;
mod history;
mod id;
mod ink;
mod later;
mod library;
mod marks;
mod order;
mod space;
mod time;
mod ui;

pub use document::{
    Block, BlockError, BlockKind, Document, DocumentError, HeadingLevel, Marker, Point, Rev,
    Selection, TextRange,
};
pub use edit::{DeleteBy, Edit, InsertBy, StrokePlacement};
pub use id::{BlockId, Id, LinkId, SessionId, SpaceId, StrokeId, TagId, TaskId};
pub use ink::{InkAnchor, InkColor, InkWidth, Stroke, StrokeError};
pub use later::{FocusSession, Link, Tag, Task};
pub use library::{Change, Library, Persist, Snapshot};
pub use marks::{Mark, MarkSet, MarkSpan, Marks, MarksError};
pub use order::OrderKey;
pub use space::{Layout, Lifecycle, Space, Title};
pub use time::Timestamp;
pub use ui::{Page, UiState};
