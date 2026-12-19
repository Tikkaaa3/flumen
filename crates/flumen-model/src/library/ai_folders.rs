//! An AI app's changes to whole folders: moving one into another, renaming
//! one, and removing an empty one, each recorded as a [`FolderEdit`] that
//! puts it back. Only a folder shared with AI apps, itself or through a
//! folder above it, is changed, and sharing never changes: a folder that
//! leaves the folder that shares it is shared on its own, so every note in
//! it stays visible, and no note's tags change.
//!
//! The tools check the rest (what the app may see, the AI folder's own
//! layout, the ask rule); these verbs refuse only what would break the
//! library: into itself, beside a folder of its name, or a folder that
//! holds anything.

use super::{Change, Library, Persist, Refused, TrashedFolder};
use crate::folder::folder_name;
use crate::id::FolderId;
use crate::time::Timestamp;

/// What one AI folder change did.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FolderEditKind {
    Moved,
    Renamed,
    Removed,
}

/// Where a folder sat and what it was called: its parent, `None` at the top
/// level, its name, and whether it was shared on its own (not only through
/// a folder above it).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct FolderPlace {
    pub parent: Option<FolderId>,
    pub name: String,
    pub shared: bool,
}

/// One folder an AI app moved, renamed, or removed: how it was and how it
/// is, so Undo puts it back while it is still as the app left it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct FolderEdit {
    pub folder: FolderId,
    pub kind: FolderEditKind,
    pub before: FolderPlace,
    pub after: FolderPlace,
}

impl<P: Persist> Library<P> {
    /// Folder `id`'s place now.
    fn folder_place(&self, id: FolderId) -> Option<FolderPlace> {
        let folder = self.folders.get(&id)?;
        Some(FolderPlace {
            parent: folder.parent(),
            name: folder.name().to_owned(),
            shared: folder.shared_with_ai(),
        })
    }

    /// Whether folder `id` holds nothing at all: no folder that isn't
    /// deleted, and no note, active or in the Trash, at any depth, whoever
    /// may see it.
    pub fn folder_is_empty(&self, id: FolderId) -> bool {
        !self.folders().any(|folder| folder.parent() == Some(id))
            && !self
                .folders
                .values()
                .any(|folder| !folder.is_live() && folder.parent() == Some(id) && folder.id() != id)
            && !self
                .spaces
                .values()
                .any(|note| self.stored_within(note, id))
    }

    /// An AI app moves shared folder `id`, whole, into `into`, or to the top
    /// level. One that leaves the folder sharing it, for one that isn't
    /// shared, is shared on its own first, so what AI apps see stays the
    /// same. Refused for a folder that isn't shared, into itself or a
    /// folder inside it, or beside a folder of its name.
    pub fn ai_move_folder(
        &mut self,
        id: FolderId,
        into: Option<FolderId>,
        now: Timestamp,
    ) -> Result<FolderEdit, Refused> {
        if !self.folder_shared(id) {
            return Err(Refused);
        }
        let before = self.folder_place(id).ok_or(Refused)?;
        if before.parent == into {
            return Ok(FolderEdit {
                folder: id,
                kind: FolderEditKind::Moved,
                after: before.clone(),
                before,
            });
        }
        self.check_folder_move(id, into)?;
        let keeps_share = into.is_some_and(|into| self.folder_shared(into));
        if !before.shared && !keeps_share {
            // Only the flag: every note in it carries the tag already, and
            // one whose tag the user took off stays as they left it.
            if let Some(folder) = self.folders.get_mut(&id) {
                folder.set_shared_with_ai(true, now);
                let folder = folder.clone();
                self.commit(vec![Change::Folder(folder)]);
            }
        }
        self.move_folder(id, into, now)?;
        Ok(FolderEdit {
            folder: id,
            kind: FolderEditKind::Moved,
            before,
            after: self.folder_place(id).ok_or(Refused)?,
        })
    }

    /// An AI app renames shared folder `id`; a change of letter case alone
    /// is a rename too. Refused for a folder that isn't shared, an empty
    /// name, one with a slash, or one a folder beside it has.
    pub fn ai_rename_folder(
        &mut self,
        id: FolderId,
        name: &str,
        now: Timestamp,
    ) -> Result<FolderEdit, Refused> {
        if !self.folder_shared(id) || name.contains('/') {
            return Err(Refused);
        }
        let name = folder_name(name).ok_or(Refused)?;
        let before = self.folder_place(id).ok_or(Refused)?;
        self.rename_folder(id, &name, now)?;
        Ok(FolderEdit {
            folder: id,
            kind: FolderEditKind::Renamed,
            before,
            after: self.folder_place(id).ok_or(Refused)?,
        })
    }

    /// An AI app removes shared folder `id`, which must hold nothing at all
    /// ([`Library::folder_is_empty`]).
    pub fn ai_remove_folder(
        &mut self,
        id: FolderId,
        now: Timestamp,
    ) -> Result<FolderEdit, Refused> {
        if !self.folder_shared(id) || !self.folder_is_empty(id) {
            return Err(Refused);
        }
        let before = self.folder_place(id).ok_or(Refused)?;
        self.delete_folder(id, now)?;
        Ok(FolderEdit {
            folder: id,
            kind: FolderEditKind::Removed,
            after: before.clone(),
            before,
        })
    }

    /// Whether `edit` can be undone: the folder is as the app left it.
    pub fn ai_folder_edit_holds(&self, edit: &FolderEdit) -> bool {
        let Some(folder) = self.folders.get(&edit.folder) else {
            return false;
        };
        let removed = edit.kind == FolderEditKind::Removed;
        folder.is_live() != removed && self.folder_place(edit.folder).as_ref() == Some(&edit.after)
    }

    /// Puts back what `edit` did: the folder goes back into its parent with
    /// its name and its own sharing, or a removed one comes back. Refused,
    /// with nothing changed, when the folder changed since, or its old place
    /// can't take it now.
    pub fn undo_ai_folder_edit(
        &mut self,
        edit: &FolderEdit,
        now: Timestamp,
    ) -> Result<(), Refused> {
        if !self.ai_folder_edit_holds(edit) {
            return Err(Refused);
        }
        let id = edit.folder;
        match edit.kind {
            FolderEditKind::Moved => {
                self.check_folder_move(id, edit.before.parent)?;
                self.undo_move_folder(id, edit.before.parent, &Default::default(), now)?;
                // Back in the folder that shared it, the share of its own
                // goes: nothing in it leaves a shared folder.
                if let Some(folder) = self.folders.get_mut(&id)
                    && folder.shared_with_ai() != edit.before.shared
                {
                    folder.set_shared_with_ai(edit.before.shared, now);
                    let folder = folder.clone();
                    self.commit(vec![Change::Folder(folder)]);
                }
                Ok(())
            }
            FolderEditKind::Renamed => self.rename_folder(id, &edit.before.name, now),
            FolderEditKind::Removed => {
                let parent = edit.before.parent;
                if parent.is_some_and(|p| self.folder(p).is_none())
                    || self
                        .sibling_named(parent, &edit.before.name, Some(id))
                        .is_some()
                {
                    return Err(Refused);
                }
                self.restore_folder_tree(
                    &TrashedFolder {
                        folders: vec![id],
                        notes: vec![],
                    },
                    now,
                );
                Ok(())
            }
        }
    }
}
