//! Types that later milestones give tables and behavior. They exist now so
//! that every ID kind is fixed. They have private fields and no constructors.
#![expect(
    dead_code,
    reason = "a later milestone adds the behavior that reads these fields"
)]

use crate::id::TagId;

pub struct Tag {
    id: TagId,
    name: String,
}
