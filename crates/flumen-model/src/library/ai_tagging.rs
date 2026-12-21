//! The AI tag and shared folders: the tag alone lets an AI app see a
//! note, and a folder shared with AI apps is a way to put the tag on every
//! note in it.
//!
//! - Sharing a folder tags every note in it, at any depth, trashed ones
//!   too. A note made in it, or moved into it, is tagged.
//! - A note that leaves the shared folders, by a move of it or of a folder
//!   above it, or by the folder being unshared or deleted, loses the tag. A
//!   note tagged by hand outside shared folders keeps it.
//! - Trashing and restoring keep the tags.
//!
//! Each rule sits in the library verbs the app calls (`set_space_folder`,
//! `move_folder`, `delete_folder`, `set_folder_shared`), so every caller
//! follows it. Each of them records what it did to the tag
//! (`last_ai_tagging`), and its Undo (`undo_space_folder`,
//! `undo_move_folder`, `undo_folder_shared`) puts back exactly that,
//! without running the rules again.

use super::{Change, Library, Persist, Refused, parse_allowlist_tag};
use crate::id::{FolderId, SpaceId};
use crate::space::Space;
use crate::tag::{Tag, TagName};
use crate::time::Timestamp;

/// Which notes sat in a shared folder before a change, to compare with
/// after it.
pub(super) struct SharedBefore(Vec<(SpaceId, bool)>);

/// What one folder or sharing verb did to the AI tag, so its Undo puts back
/// exactly that and nothing else: a tag the user set or took off by hand
/// stays as the user left it.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct AiTagging {
    /// The notes that took the tag.
    tagged: Vec<SpaceId>,
    /// The notes that lost it.
    untagged: Vec<SpaceId>,
    /// The tag itself, when the verb removed it as no note carried it any
    /// more, so Undo brings it back with its id and colour.
    dropped: Option<Tag>,
}

impl AiTagging {
    /// The notes that took the tag.
    pub fn tagged(&self) -> &[SpaceId] {
        &self.tagged
    }

    /// The notes that lost it.
    pub fn untagged(&self) -> &[SpaceId] {
        &self.untagged
    }

    /// Whether the verb changed no tag.
    pub fn is_empty(&self) -> bool {
        self.tagged.is_empty() && self.untagged.is_empty() && self.dropped.is_none()
    }
}

impl<P: Persist> Library<P> {
    /// The tag that lets AI apps see a note.
    pub fn ai_tag(&self) -> &TagName {
        &self.ai_tag
    }

    /// Takes the AI tag from Settings, AI apps at start, changing no note.
    /// False for a name that isn't a tag name, which keeps the one held.
    pub fn set_ai_tag(&mut self, raw: &str) -> bool {
        match parse_allowlist_tag(raw) {
            Some(name) => {
                self.ai_tag = name;
                true
            }
            None => false,
        }
    }

    /// The user picked another AI tag in Settings: the tag moves. Every
    /// note that carried the old one carries the new one instead, trashed
    /// ones too, and the old one is gone; a note without the old tag,
    /// hidden by hand, stays hidden. When the new name is a tag other notes
    /// carry already, the two merge, so those notes are shared too
    /// (`notes_joining_ai_tag` counts them first). False for a name that
    /// isn't a tag name, which changes nothing.
    pub fn move_ai_tag(&mut self, raw: &str) -> bool {
        let Some(name) = parse_allowlist_tag(raw) else {
            return false;
        };
        if let Some(old) = self.tags.find(&self.ai_tag.key()) {
            let _ = self.rename_tag(old, &name);
        }
        self.ai_tag = name;
        true
    }

    /// How many notes carry the tag named `raw` and not the AI tag: the
    /// ones moving the AI tag to that name would share. Zero for the AI
    /// tag itself or a name that isn't a tag name.
    pub fn notes_joining_ai_tag(&self, raw: &str) -> usize {
        let Some(name) = parse_allowlist_tag(raw) else {
            return 0;
        };
        if name.key() == self.ai_tag.key() {
            return 0;
        }
        let Some(joining) = self.tags.find(&name.key()) else {
            return 0;
        };
        let ai = self.tags.find(&self.ai_tag.key());
        self.spaces
            .values()
            .filter(|note| {
                !note.is_inbox()
                    && note.tags().contains(&joining)
                    && !ai.is_some_and(|ai| note.tags().contains(&ai))
            })
            .count()
    }

    /// What the last of `set_space_folder`, `move_folder`, `delete_folder`,
    /// and `set_folder_shared` did to the AI tag, for its Undo.
    pub fn last_ai_tagging(&self) -> AiTagging {
        self.ai_tagging.clone()
    }

    /// Starts a verb's record of what it does to the AI tag.
    pub(super) fn start_ai_tagging(&mut self) {
        self.ai_tagging = AiTagging::default();
    }

    /// Whether `note` sits in a folder shared with AI apps, at any depth,
    /// through folders in the Trash too, so a note in a trashed folder
    /// still follows the folders it sits in.
    fn in_shared_folder(&self, note: &Space) -> bool {
        !note.is_inbox() && self.stored_shared(note)
    }

    /// Puts the AI tag on every note in a shared folder, trashed ones too,
    /// once, on the first start of a build that has this pass. How many
    /// notes took it.
    pub fn tag_shared_notes(&mut self, now: Timestamp) -> usize {
        self.start_ai_tagging();
        let notes: Vec<SpaceId> = self
            .spaces
            .values()
            .filter(|note| self.in_shared_folder(note))
            .map(Space::id)
            .collect();
        let mut batch = vec![];
        let tagged = notes
            .into_iter()
            .filter(|id| self.put_ai_tag(*id, now, &mut batch))
            .count();
        self.commit(batch);
        tagged
    }

    /// The notes in `folder` or below it, trashed ones too, never the Inbox.
    /// A note in a folder in the Trash counts by the folders it sits in as
    /// stored, as `space_folder` skips a deleted folder.
    fn notes_below(&self, folder: FolderId) -> Vec<SpaceId> {
        self.spaces
            .values()
            .filter(|note| !note.is_inbox() && self.stored_within(note, folder))
            .map(Space::id)
            .collect()
    }

    /// Whether each of `notes` sits in a shared folder now.
    pub(super) fn shared_before(&self, notes: impl IntoIterator<Item = SpaceId>) -> SharedBefore {
        SharedBefore(
            notes
                .into_iter()
                .filter_map(|id| Some((id, self.in_shared_folder(self.spaces.get(&id)?))))
                .collect(),
        )
    }

    /// `shared_before` for every note in `folder` or below it.
    pub(super) fn shared_below(&self, folder: FolderId) -> SharedBefore {
        self.shared_before(self.notes_below(folder))
    }

    /// After a change: a note that came into a shared folder takes the AI
    /// tag, and one that left the shared folders loses it.
    pub(super) fn follow_shared(
        &mut self,
        before: SharedBefore,
        now: Timestamp,
        batch: &mut Vec<Change>,
    ) {
        let mut untagged = false;
        for (id, was) in before.0 {
            let Some(note) = self.spaces.get(&id) else {
                continue;
            };
            match (was, self.in_shared_folder(note)) {
                (false, true) => {
                    self.put_ai_tag(id, now, batch);
                }
                (true, false) => untagged |= self.take_ai_tag(id, batch),
                _ => {}
            }
        }
        if untagged {
            self.drop_ai_tag_if_unused(batch);
        }
    }

    /// Puts the AI tag on `space`, making the tag when there is none, and
    /// records it. True when the note didn't carry it.
    pub(super) fn put_ai_tag(
        &mut self,
        space: SpaceId,
        now: Timestamp,
        batch: &mut Vec<Change>,
    ) -> bool {
        let tag = self.held_ai_tag(now, batch);
        let before = batch.len();
        self.change(space, batch, |note| note.add_tag(tag));
        let tagged = batch.len() > before;
        if tagged {
            self.ai_tagging.tagged.push(space);
        }
        tagged
    }

    /// The AI tag's id, making the tag when there is none.
    fn held_ai_tag(&mut self, now: Timestamp, batch: &mut Vec<Change>) -> crate::id::TagId {
        match self.tags.find(&self.ai_tag.key()) {
            Some(tag) => tag,
            None => {
                let tag = Tag::new(self.ai_tag.clone(), now);
                self.tags.insert(tag.clone());
                batch.push(Change::Tag(tag.clone()));
                tag.id()
            }
        }
    }

    /// Takes the AI tag off `space`, and records it. True when it carried
    /// it.
    fn take_ai_tag(&mut self, space: SpaceId, batch: &mut Vec<Change>) -> bool {
        let Some(tag) = self.tags.find(&self.ai_tag.key()) else {
            return false;
        };
        let before = batch.len();
        self.change(space, batch, |note| note.remove_tag(tag));
        let untagged = batch.len() > before;
        if untagged {
            self.ai_tagging.untagged.push(space);
        }
        untagged
    }

    /// Removes the AI tag itself once no note carries it, as `untag_space`
    /// does for any tag, keeping it in the record for Undo.
    fn drop_ai_tag_if_unused(&mut self, batch: &mut Vec<Change>) {
        let Some(tag) = self.tags.find(&self.ai_tag.key()) else {
            return;
        };
        if !self.spaces.values().any(|note| note.tags().contains(&tag)) {
            self.ai_tagging.dropped = self.tags.get(tag).cloned();
            self.tags.remove(tag);
            batch.push(Change::TagRemoved { id: tag });
        }
    }

    /// Shares `folder` and tags every note in it, at any depth, trashed
    /// ones too, or stops sharing it and takes the tag off every note in it
    /// that no longer sits in a shared folder.
    pub(super) fn share_and_tag(
        &mut self,
        folder: FolderId,
        shared: bool,
        now: Timestamp,
        batch: &mut Vec<Change>,
    ) {
        let below = self.notes_below(folder);
        let before = self.shared_before(below.iter().copied());
        if let Some(record) = self.folders.get_mut(&folder) {
            record.set_shared_with_ai(shared, now);
            batch.push(Change::Folder(record.clone()));
        }
        if shared {
            // Sharing is asked for by name, so every note in it takes the
            // tag, even one in it already that had it taken off.
            for id in below {
                self.put_ai_tag(id, now, batch);
            }
        } else {
            self.follow_shared(before, now, batch);
        }
    }

    /// Puts back what `tagging` did to the AI tag: the tag comes off the
    /// notes that took it and goes back on the ones that lost it, and a
    /// tag it removed comes back with its id and colour. Nothing else.
    fn reverse_ai_tagging(&mut self, tagging: &AiTagging, now: Timestamp, batch: &mut Vec<Change>) {
        if let Some(tag) = &tagging.dropped
            && self.tags.find(&tag.name().key()).is_none()
        {
            self.tags.insert(tag.clone());
            batch.push(Change::Tag(tag.clone()));
        }
        let taken: Vec<SpaceId> = tagging
            .tagged
            .iter()
            .copied()
            .filter(|id| !tagging.untagged.contains(id))
            .collect();
        for id in &taken {
            self.take_ai_tag(*id, batch);
        }
        for id in &tagging.untagged {
            if !tagging.tagged.contains(id) {
                self.put_ai_tag(*id, now, batch);
            }
        }
        if !taken.is_empty() {
            self.drop_ai_tag_if_unused(batch);
        }
    }

    /// Undoes a `set_space_folder`: the note goes back to `before`, and the
    /// AI tag as it was before the move, as `tagging` recorded it. The
    /// sharing rules don't run, so a tag set or taken off by hand stays.
    pub fn undo_space_folder(
        &mut self,
        space: SpaceId,
        before: Option<FolderId>,
        tagging: &AiTagging,
    ) -> Result<(), Refused> {
        self.check_note_folder(space, before)?;
        self.start_ai_tagging();
        let mut batch = Vec::new();
        self.change(space, &mut batch, |note| note.set_folder(before));
        let now = self.note_time(space);
        self.reverse_ai_tagging(tagging, now, &mut batch);
        self.commit(batch);
        Ok(())
    }

    /// Undoes a `move_folder`: the folder goes back into `before`, and the
    /// AI tag as it was, as `tagging` recorded it, without the rules.
    pub fn undo_move_folder(
        &mut self,
        id: FolderId,
        before: Option<FolderId>,
        tagging: &AiTagging,
        now: Timestamp,
    ) -> Result<(), Refused> {
        self.check_folder_move(id, before)?;
        self.start_ai_tagging();
        let folder = self.folders.get_mut(&id).ok_or(Refused)?;
        let mut batch = vec![];
        if folder.parent() != before {
            folder.set_parent(before, now);
            batch.push(Change::Folder(folder.clone()));
        }
        self.reverse_ai_tagging(tagging, now, &mut batch);
        self.commit(batch);
        Ok(())
    }

    /// Undoes a `set_folder_shared`: the folder is shared again as it was
    /// (`shared`), and the AI tag as it was, as `tagging` recorded it,
    /// without the rules.
    pub fn undo_folder_shared(
        &mut self,
        id: FolderId,
        shared: bool,
        tagging: &AiTagging,
        now: Timestamp,
    ) -> Result<(), Refused> {
        self.folder(id).ok_or(Refused)?;
        self.start_ai_tagging();
        let mut batch = vec![];
        if let Some(folder) = self.folders.get_mut(&id)
            && folder.shared_with_ai() != shared
        {
            folder.set_shared_with_ai(shared, now);
            batch.push(Change::Folder(folder.clone()));
        }
        self.reverse_ai_tagging(tagging, now, &mut batch);
        self.commit(batch);
        Ok(())
    }

    /// The time a tag the AI tag makes for `space` takes, for verbs given
    /// none: the note's last change.
    pub(super) fn note_time(&self, space: SpaceId) -> Timestamp {
        self.spaces
            .get(&space)
            .map_or(Timestamp::from_millis(0), Space::updated_at)
    }
}
