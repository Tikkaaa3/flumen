//! Types that later milestones give tables and behavior. They exist now so
//! that every ID kind is fixed. They have private fields and no constructors.
#![expect(
    dead_code,
    reason = "M2 to M8 add the behavior that reads these fields"
)]

use crate::id::{BlockId, LinkId, SessionId, SpaceId, StrokeId, TagId, TaskId};
use crate::time::Timestamp;

/// A paragraph-level unit of text in a Space, with its inline marks.
pub struct Block {
    id: BlockId,
    space: SpaceId,
    text: String,
    marks: Vec<MarkSpan>,
}

/// A mark over the byte range `start..end` of a block's text.
pub struct MarkSpan {
    start: u32,
    end: u32,
    mark: Mark,
}

pub enum Mark {
    Bold,
    Italic,
    Code,
}

/// One pen stroke. Points are relative to its anchor.
pub struct Stroke {
    id: StrokeId,
    space: SpaceId,
    anchor: InkAnchor,
    width: f32,
    points: Vec<[f32; 2]>,
}

/// Where a stroke is attached, per the M0 anchoring decision. Ink over text
/// follows a character. Ink in margins or blank space follows its block.
/// Ink on a canvas has an absolute position.
pub enum InkAnchor {
    Character {
        block: BlockId,
        at: u32,
        offset: [f32; 2],
    },
    Block {
        block: BlockId,
        offset: [f32; 2],
    },
    Canvas {
        origin: [f32; 2],
    },
}

pub struct Tag {
    id: TagId,
    name: String,
}

pub struct Task {
    id: TaskId,
    title: String,
    done_at: Option<Timestamp>,
}

pub struct FocusSession {
    id: SessionId,
    task: Option<TaskId>,
    started_at: Timestamp,
    ended_at: Option<Timestamp>,
}

/// A reference from a task or a focus session to a Space, never a copy.
pub struct Link {
    id: LinkId,
    from: LinkFrom,
    space: SpaceId,
}

enum LinkFrom {
    Task(TaskId),
    Session(SessionId),
}
