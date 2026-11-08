//! Types that later milestones give tables and behavior. They exist now so
//! that every ID kind is fixed. They have private fields and no constructors.
#![expect(
    dead_code,
    reason = "M2 to M8 add the behavior that reads these fields"
)]

use crate::id::{LinkId, SessionId, SpaceId, TagId, TaskId};
use crate::time::Timestamp;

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
