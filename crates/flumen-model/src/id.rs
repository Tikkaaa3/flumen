use std::cmp::Ordering;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::marker::PhantomData;

use uuid::Uuid;

use crate::board::{Column, Label};
use crate::calendar::Calendar;
use crate::connection::Connection;
use crate::document::Block;
use crate::folder::Folder;
use crate::ink::Stroke;
use crate::link::Link;
use crate::repeat::Completion;
use crate::session::FocusSession;
use crate::shape::{Group, Shape};
use crate::space::Space;
use crate::tag::Tag;
use crate::task::Task;
use crate::textbox::TextBox;

/// A UUIDv7 typed by the kind of thing it names.
///
/// `Id<Space>` and `Id<Task>` are different types, so a task ID cannot be
/// passed where a Space ID belongs.
///
/// ```
/// use flumen_model::SpaceId;
/// fn open(_: SpaceId) {}
/// fn give(id: SpaceId) { open(id) }
/// ```
///
/// ```compile_fail
/// use flumen_model::{SpaceId, TaskId};
/// fn open(_: SpaceId) {}
/// fn give(id: TaskId) { open(id) }
/// ```
pub struct Id<K> {
    raw: Uuid,
    kind: PhantomData<fn() -> K>,
}

pub type SpaceId = Id<Space>;
pub type BlockId = Id<Block>;
pub type StrokeId = Id<Stroke>;
pub type BoxId = Id<TextBox>;
pub type ConnectionId = Id<Connection>;
pub type TagId = Id<Tag>;
pub type FolderId = Id<Folder>;
pub type TaskId = Id<Task>;
pub type SessionId = Id<FocusSession>;
pub type LinkId = Id<Link>;
pub type CompletionId = Id<Completion>;
pub type ShapeId = Id<Shape>;
pub type GroupId = Id<Group>;
pub type MarkupId = Id<crate::pdf::Markup>;
pub type CalendarId = Id<Calendar>;
pub type ColumnId = Id<Column>;
pub type LabelId = Id<Label>;

impl SpaceId {
    /// The Inbox, the one Space every file holds. Its bytes spell "INBOX"
    /// and then read as a UUIDv7's version and variant, and migration 6
    /// writes them out. Being the Inbox is this id and nothing else.
    pub const INBOX: SpaceId = Id {
        raw: Uuid::from_bytes([
            0x49, 0x4e, 0x42, 0x4f, 0x58, 0x00, 0x70, 0x00, 0x80, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x01,
        ]),
        kind: PhantomData,
    };
}

impl<K> Id<K> {
    pub(crate) fn generate() -> Self {
        Self::from_uuid(Uuid::now_v7())
    }

    /// Parses an ID read from storage. Anything that is not 16 bytes is `None`.
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        Uuid::from_slice(bytes).ok().map(Self::from_uuid)
    }

    /// Parses a hyphenated or 32-hex UUID string.
    pub fn parse_str(text: &str) -> Option<Self> {
        Uuid::parse_str(text.trim()).ok().map(Self::from_uuid)
    }

    pub fn to_bytes(self) -> [u8; 16] {
        self.raw.into_bytes()
    }

    fn from_uuid(raw: Uuid) -> Self {
        Id {
            raw,
            kind: PhantomData,
        }
    }
}

// Hand-written so that `K` needs no bounds of its own.
impl<K> Clone for Id<K> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<K> Copy for Id<K> {}

impl<K> PartialEq for Id<K> {
    fn eq(&self, other: &Self) -> bool {
        self.raw == other.raw
    }
}

impl<K> Eq for Id<K> {}

impl<K> PartialOrd for Id<K> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl<K> Ord for Id<K> {
    fn cmp(&self, other: &Self) -> Ordering {
        self.raw.cmp(&other.raw)
    }
}

impl<K> Hash for Id<K> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.raw.hash(state)
    }
}

impl<K> fmt::Debug for Id<K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.raw)
    }
}

impl<K> fmt::Display for Id<K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.raw)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_round_trip_and_reject_wrong_lengths() {
        let bytes = [7u8; 16];
        let id = SpaceId::from_bytes(&bytes).expect("16 bytes parse");
        assert_eq!(id.to_bytes(), bytes, "bytes come back unchanged");
        assert_eq!(
            id.to_string(),
            "07070707-0707-0707-0707-070707070707",
            "displays as a hyphenated UUID"
        );
        assert!(
            SpaceId::from_bytes(&[7u8; 15]).is_none(),
            "15 bytes rejected"
        );
        assert!(
            SpaceId::from_bytes(&[7u8; 17]).is_none(),
            "17 bytes rejected"
        );
    }
}
