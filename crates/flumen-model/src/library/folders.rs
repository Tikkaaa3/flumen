//! The notes bar's folders: making, renaming, moving, and deleting them, and
//! putting a note in one.

use super::{Change, Library, Persist, Refused};
use crate::folder::{FOLDER_NAME_MAX, Folder, folder_name};
use crate::id::{FolderId, SpaceId};
use crate::time::Timestamp;

/// The folder MCP notes go to when the tool names none.
pub const AI_FOLDER: &str = "AI";

impl<P: Persist> Library<P> {
    /// The folders that aren't deleted.
    pub fn folders(&self) -> impl Iterator<Item = &Folder> {
        self.folders.values().filter(|folder| folder.is_live())
    }

    /// A folder that isn't deleted.
    pub fn folder(&self, id: FolderId) -> Option<&Folder> {
        self.folders.get(&id).filter(|folder| folder.is_live())
    }

    /// The folders inside `parent`, or at the top level, by name.
    pub fn child_folders(&self, parent: Option<FolderId>) -> Vec<&Folder> {
        let mut folders: Vec<&Folder> = self
            .folders()
            .filter(|folder| folder.parent() == parent)
            .collect();
        folders.sort_by(|a, b| {
            a.name()
                .to_lowercase()
                .cmp(&b.name().to_lowercase())
                .then(a.id().cmp(&b.id()))
        });
        folders
    }

    /// The names from the top level down to `id`, as `Projects/Flumen`.
    pub fn folder_path(&self, id: FolderId) -> String {
        let mut names = Vec::new();
        let mut at = self.folder(id);
        while let Some(folder) = at {
            names.push(folder.name());
            // A stored loop stops at the folder it started from.
            at = folder
                .parent()
                .filter(|p| *p != id)
                .and_then(|p| self.folder(p));
            if names.len() > self.folders.len() {
                break;
            }
        }
        names.reverse();
        names.join("/")
    }

    /// The folder a note sits in, while that folder isn't deleted.
    pub fn space_folder(&self, space: SpaceId) -> Option<FolderId> {
        self.spaces
            .get(&space)
            .and_then(|space| space.folder())
            .filter(|id| self.folder(*id).is_some())
    }

    pub(super) fn sibling_named(
        &self,
        parent: Option<FolderId>,
        name: &str,
        not: Option<FolderId>,
    ) -> Option<FolderId> {
        let name = name.to_lowercase();
        self.folders()
            .find(|folder| {
                folder.parent() == parent
                    && Some(folder.id()) != not
                    && folder.name().to_lowercase() == name
            })
            .map(Folder::id)
    }

    /// Whether `id` is `of` or sits somewhere inside it.
    pub fn folder_within(&self, id: FolderId, of: FolderId) -> bool {
        let mut at = Some(id);
        let mut steps = 0;
        while let Some(folder) = at {
            if folder == of {
                return true;
            }
            steps += 1;
            if steps > self.folders.len() {
                return false;
            }
            at = self.folder(folder).and_then(Folder::parent);
        }
        false
    }

    /// A name for a new folder in `parent`: `name`, or `name 2`, `name 3`,
    /// ... when a folder there already has it. A long name is cut short
    /// before its number, so it never grows past [`FOLDER_NAME_MAX`], which
    /// the store would refuse to load.
    pub fn free_folder_name(&self, parent: Option<FolderId>, name: &str) -> String {
        if self.sibling_named(parent, name, None).is_none() {
            return name.to_owned();
        }
        (2..)
            .map(|n| {
                let number = format!(" {n}");
                let room = FOLDER_NAME_MAX.saturating_sub(number.chars().count());
                let base: String = name.chars().take(room).collect();
                format!("{}{number}", base.trim_end())
            })
            .find(|name| self.sibling_named(parent, name, None).is_none())
            .expect("some number is free")
    }

    /// Makes a folder in `parent`, or at the top level. Refused for an empty
    /// name, a parent that is gone, or a name a folder beside it has.
    pub fn create_folder(
        &mut self,
        name: &str,
        parent: Option<FolderId>,
        now: Timestamp,
    ) -> Result<FolderId, Refused> {
        let name = folder_name(name).ok_or(Refused)?;
        if parent.is_some_and(|p| self.folder(p).is_none())
            || self.sibling_named(parent, &name, None).is_some()
        {
            return Err(Refused);
        }
        let folder = Folder::new(name, parent, now);
        let id = folder.id();
        self.folders.insert(id, folder.clone());
        self.commit(vec![Change::Folder(folder)]);
        Ok(id)
    }

    /// The user names a folder: as [`Library::rename_folder`], and a
    /// folder that holds a note Connect copies into AI apps
    /// (`set_plain_notes`) takes the name's plain text only, as renaming
    /// that note does, since its name is in the note's path there.
    pub fn rename_folder_typed(
        &mut self,
        id: FolderId,
        name: &str,
        now: Timestamp,
    ) -> Result<(), Refused> {
        let shared = self.plain_notes.iter().any(|note| {
            self.spaces
                .get(note)
                .is_some_and(|note| self.stored_within(note, id))
        });
        match shared {
            true => self.rename_folder(id, &crate::plain::plain_only(name), now),
            false => self.rename_folder(id, name, now),
        }
    }

    /// Renames a folder. Refused for an empty name or one a folder beside
    /// it has.
    pub fn rename_folder(
        &mut self,
        id: FolderId,
        name: &str,
        now: Timestamp,
    ) -> Result<(), Refused> {
        let name = folder_name(name).ok_or(Refused)?;
        let parent = self.folder(id).ok_or(Refused)?.parent();
        if self.sibling_named(parent, &name, Some(id)).is_some() {
            return Err(Refused);
        }
        let folder = self.folders.get_mut(&id).ok_or(Refused)?;
        if folder.name() != name {
            folder.rename(name, now);
            let folder = folder.clone();
            self.commit(vec![Change::Folder(folder)]);
        }
        Ok(())
    }

    /// Moves a folder into `parent`, or to the top level. Refused into
    /// itself or a folder inside it, or beside a folder of its name. Each
    /// note below it that comes into a shared folder takes the AI tag, and
    /// each one that leaves the shared folders loses it; `last_ai_tagging`
    /// says which, for `undo_move_folder`.
    pub fn move_folder(
        &mut self,
        id: FolderId,
        parent: Option<FolderId>,
        now: Timestamp,
    ) -> Result<(), Refused> {
        self.start_ai_tagging();
        if self.folder(id).ok_or(Refused)?.parent() == parent {
            return Ok(());
        }
        self.check_folder_move(id, parent)?;
        let before = self.shared_below(id);
        let folder = self.folders.get_mut(&id).ok_or(Refused)?;
        folder.set_parent(parent, now);
        let mut batch = vec![Change::Folder(folder.clone())];
        self.follow_shared(before, now, &mut batch);
        self.commit(batch);
        Ok(())
    }

    /// Refuses moving folder `id` into `parent`: into itself or a folder
    /// inside it, into a folder that is gone, or beside a folder of its
    /// name.
    pub(super) fn check_folder_move(
        &self,
        id: FolderId,
        parent: Option<FolderId>,
    ) -> Result<(), Refused> {
        let name = self.folder(id).ok_or(Refused)?.name().to_owned();
        if parent.is_some_and(|p| self.folder(p).is_none() || self.folder_within(p, id))
            || self.sibling_named(parent, &name, Some(id)).is_some()
        {
            return Err(Refused);
        }
        Ok(())
    }

    /// Deletes a folder. What it holds, notes and folders, moves up into
    /// its parent; a folder that would clash with a name there keeps its
    /// own with a number. No note is deleted. A note that no longer sits in
    /// a shared folder loses the AI tag.
    pub fn delete_folder(&mut self, id: FolderId, now: Timestamp) -> Result<(), Refused> {
        self.start_ai_tagging();
        let parent = self.folder(id).ok_or(Refused)?.parent();
        let before = self.shared_below(id);
        let mut batch = Vec::new();
        let children: Vec<FolderId> = self
            .folders()
            .filter(|folder| folder.parent() == Some(id))
            .map(Folder::id)
            .collect();
        if let Some(folder) = self.folders.get_mut(&id) {
            folder.delete(now);
            batch.push(Change::Folder(folder.clone()));
        }
        for child in children {
            let name = self.folders[&child].name().to_owned();
            let free = self.free_folder_name(parent, &name);
            if let Some(folder) = self.folders.get_mut(&child) {
                if free != name {
                    folder.rename(free, now);
                }
                folder.set_parent(parent, now);
                batch.push(Change::Folder(folder.clone()));
            }
        }
        // A folder in the Trash it held moves up too, keeping its name, so a
        // deleted folder never stays the parent of one: the Trash then
        // tells a trashed folder from a deleted one by what points to it.
        let trashed: Vec<FolderId> = self
            .folders
            .values()
            .filter(|folder| !folder.is_live() && folder.parent() == Some(id) && folder.id() != id)
            .map(Folder::id)
            .collect();
        for child in trashed {
            if let Some(folder) = self.folders.get_mut(&child) {
                folder.set_parent(parent, now);
                batch.push(Change::Folder(folder.clone()));
            }
        }
        let notes: Vec<SpaceId> = self
            .spaces
            .values()
            .filter(|space| space.folder() == Some(id))
            .map(|space| space.id())
            .collect();
        for note in notes {
            self.change(note, &mut batch, |space| space.set_folder(parent));
        }
        self.follow_shared(before, now, &mut batch);
        self.commit(batch);
        Ok(())
    }

    /// Puts a note in `folder`, or at the top level. Refused for the Inbox,
    /// a note in the Trash, or a folder that is gone. Into a shared folder
    /// from outside the shared folders, the note takes the AI tag; from a
    /// shared folder to one that isn't, it loses it; `last_ai_tagging` says
    /// which, for `undo_space_folder`.
    pub fn set_space_folder(
        &mut self,
        space: SpaceId,
        folder: Option<FolderId>,
    ) -> Result<(), Refused> {
        self.start_ai_tagging();
        self.check_note_folder(space, folder)?;
        let before = self.shared_before([space]);
        let mut batch = Vec::new();
        self.change(space, &mut batch, |space| space.set_folder(folder));
        // A tag the AI tag makes takes the note's time, as this verb is
        // given none.
        let now = self.note_time(space);
        self.follow_shared(before, now, &mut batch);
        self.commit(batch);
        Ok(())
    }

    /// Refuses putting `space` in `folder`: the Inbox, a note in the Trash,
    /// or a folder that is gone.
    pub(super) fn check_note_folder(
        &self,
        space: SpaceId,
        folder: Option<FolderId>,
    ) -> Result<(), Refused> {
        match self.spaces.get(&space) {
            Some(note) if note.is_active() && !note.is_inbox() => {}
            _ => return Err(Refused),
        }
        if folder.is_some_and(|f| self.folder(f).is_none()) {
            return Err(Refused);
        }
        Ok(())
    }

    /// The folder at `path`, as `Projects/Flumen`, each part found by name
    /// ignoring case or made when there is none. `None` for an empty path,
    /// which is the top level.
    pub fn ensure_folder_path(
        &mut self,
        path: &str,
        now: Timestamp,
    ) -> Result<Option<FolderId>, Refused> {
        let mut at: Option<FolderId> = None;
        for part in path.split('/') {
            let Some(name) = folder_name(part) else {
                continue;
            };
            at = Some(match self.sibling_named(at, &name, None) {
                Some(found) => found,
                None => self.create_folder(&name, at, now)?,
            });
        }
        Ok(at)
    }
}
