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
mod textbox;
mod time;
mod ui;
mod viewport;

pub use document::{
    Block, BlockError, BlockKind, Document, DocumentError, HeadingLevel, Marker, Point, Rev,
    Selected, Selection, TextRange,
};
pub use edit::{DeleteBy, Edit, InsertBy, StrokeCut, StrokeOrigin, StrokePlacement};
pub use id::{BlockId, BoxId, Id, LinkId, SessionId, SpaceId, StrokeId, TagId, TaskId};
pub use ink::{InkAnchor, InkColor, InkWidth, Stroke, StrokeError, cut};
pub use later::{FocusSession, Link, Tag, Task};
pub use library::{Change, Library, Persist, Snapshot};
pub use marks::{Mark, MarkSet, MarkSpan, Marks, MarksError};
pub use order::OrderKey;
pub use space::{Layout, Lifecycle, Space, Title};
pub use textbox::{TextBox, TextBoxError};
pub use time::Timestamp;
pub use ui::{Page, UiState};
pub use viewport::Viewport;
