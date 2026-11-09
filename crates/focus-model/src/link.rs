use crate::id::{LinkId, SessionId, SpaceId, TaskId};

/// What points at the Space.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum LinkFrom {
    Task(TaskId),
    Session(SessionId),
}

/// A reference from a task or a focus session to a Space, never a copy, so
/// a rename shows everywhere at once. A task or session links to a Space at
/// most once.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Link {
    id: LinkId,
    from: LinkFrom,
    space: SpaceId,
}

impl Link {
    pub fn from_stored(id: LinkId, from: LinkFrom, space: SpaceId) -> Link {
        Link { id, from, space }
    }

    pub fn id(&self) -> LinkId {
        self.id
    }

    pub fn from(&self) -> LinkFrom {
        self.from
    }

    pub fn space(&self) -> SpaceId {
        self.space
    }

    pub(crate) fn new(from: LinkFrom, space: SpaceId) -> Link {
        Link {
            id: LinkId::generate(),
            from,
            space,
        }
    }
}
