//! Moving a folder to the Trash with what it holds, and bringing it back
//! whole: the notes bar's Delete on picked folders, undone in one step, and
//! the folder's one row in the Trash, which restores or deletes it all.
//!
//! A folder in the Trash is a deleted folder that still holds notes in the
//! Trash, trashed with it: **Delete folder** moves what a folder holds up a
//! level first, so a folder it deleted holds none. The notes and the folders
//! inside it went with it when they were trashed or deleted at its time or
//! later, so a note trashed on its own earlier stays a row of its own.

use super::{Change, Library, Persist, Purged, Refused};
use crate::folder::Folder;
use crate::id::{FolderId, SpaceId};
use crate::space::{Lifecycle, Space};
use crate::time::Timestamp;

/// A folder sent to the Trash: it and the folders inside it, outermost
/// first, and the notes in them that went to the Trash.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct TrashedFolder {
    pub folders: Vec<FolderId>,
    pub notes: Vec<SpaceId>,
}

/// The most folders a walk up a folder's parents takes, past any stored
/// loop.
const WALK_MAX: usize = 256;

impl<P: Persist> Library<P> {
    /// Folder `id` and the live folders inside it at any depth, outermost
    /// first.
    pub fn folder_tree(&self, id: FolderId) -> Vec<FolderId> {
        if self.folder(id).is_none() {
            return vec![];
        }
        let mut tree = vec![id];
        let mut at = 0;
        while at < tree.len() {
            let parent = tree[at];
            for folder in self.folders() {
                if folder.parent() == Some(parent) && !tree.contains(&folder.id()) {
                    tree.push(folder.id());
                }
            }
            at += 1;
        }
        tree
    }

    /// Moves every note in folder `id`, at any depth, to the Trash, one by
    /// one as `trash_space` does, and deletes the folder and the folders in
    /// it. Each note and folder keeps where it sat, so `restore_folder_tree`
    /// puts it all back as it was, and the Trash lists it as one row.
    pub fn trash_folder_tree(
        &mut self,
        id: FolderId,
        now: Timestamp,
    ) -> Result<TrashedFolder, Refused> {
        let folders = self.folder_tree(id);
        if folders.is_empty() {
            return Err(Refused);
        }
        let notes: Vec<SpaceId> = self
            .active()
            .filter(|note| note.folder().is_some_and(|f| folders.contains(&f)))
            .map(|note| note.id())
            .collect();
        for note in &notes {
            self.trash_space(*note, now);
        }
        let mut batch = Vec::new();
        for folder in &folders {
            if let Some(folder) = self.folders.get_mut(folder) {
                folder.delete(now);
                batch.push(Change::Folder(folder.clone()));
            }
        }
        self.commit(batch);
        Ok(TrashedFolder { folders, notes })
    }

    /// Brings back what `trash_folder_tree` sent to the Trash. A folder
    /// whose parent is gone comes back at the top level, and one whose name
    /// a folder beside it took since comes back with a number.
    pub fn restore_folder_tree(&mut self, trashed: &TrashedFolder, now: Timestamp) {
        let mut batch = Vec::new();
        for id in &trashed.folders {
            if let Some(change) = self.undelete_folder(*id, now) {
                batch.push(change);
            }
        }
        self.commit(batch);
        for note in &trashed.notes {
            self.restore_space(*note, now);
        }
    }

    /// Brings deleted folder `id` back beside its parent, or at the top
    /// level when its parent is gone, renamed with a number when a folder
    /// there took its name since. `None` when it isn't deleted.
    fn undelete_folder(&mut self, id: FolderId, now: Timestamp) -> Option<Change> {
        let folder = self.folders.get(&id).filter(|f| !f.is_live())?;
        let parent = folder.parent().filter(|p| self.folder(*p).is_some());
        let name = folder.name().to_owned();
        let free = match self.sibling_named(parent, &name, Some(id)) {
            Some(_) => self.free_folder_name(parent, &name),
            None => name.clone(),
        };
        let folder = self.folders.get_mut(&id)?;
        folder.undelete(now);
        if folder.parent() != parent {
            folder.set_parent(parent, now);
        }
        if free != name {
            folder.rename(free, now);
        }
        Some(Change::Folder(folder.clone()))
    }

    /// The deleted folders a note in the Trash went with, from its own up:
    /// each deleted at or before the note went to the Trash. A folder
    /// deleted later, with the note already in the Trash, isn't one of them.
    fn trashed_with(&self, folder: Option<FolderId>, trashed: Timestamp) -> Vec<FolderId> {
        let mut chain = Vec::new();
        let mut at = folder;
        while let Some(id) = at {
            let Some(folder) = self.folders.get(&id) else {
                break;
            };
            let with = folder
                .deleted_at()
                .is_some_and(|deleted| deleted <= trashed);
            if !with || chain.contains(&id) || chain.len() >= WALK_MAX {
                break;
            }
            chain.push(id);
            at = folder.parent();
        }
        chain
    }

    /// Brings back the deleted folders a note just restored on its own went
    /// to the Trash with, outermost first, so it lands where it was. A
    /// folder whose parent stays gone comes back at the top level.
    pub(super) fn revive_folder_chain(
        &mut self,
        folder: Option<FolderId>,
        trashed: Timestamp,
        now: Timestamp,
    ) {
        let chain = self.trashed_with(folder, trashed);
        let batch: Vec<Change> = chain
            .into_iter()
            .rev()
            .filter_map(|id| self.undelete_folder(id, now))
            .collect();
        self.commit(batch);
    }

    /// The folders from `folder` up as the store holds them, deleted ones
    /// too: where a note in a trashed folder still sits, for the sharing
    /// rules and a project's scope.
    pub(super) fn stored_chain(&self, folder: Option<FolderId>) -> Vec<FolderId> {
        let mut chain = Vec::new();
        let mut at = folder;
        while let Some(id) = at {
            let Some(folder) = self.folders.get(&id) else {
                break;
            };
            if chain.contains(&id) || chain.len() >= WALK_MAX {
                break;
            }
            chain.push(id);
            at = folder.parent();
        }
        chain
    }

    /// Whether `note` sits in a shared folder, through folders in the Trash
    /// too.
    pub(super) fn stored_shared(&self, note: &Space) -> bool {
        self.stored_chain(note.folder())
            .iter()
            .any(|id| self.folders.get(id).is_some_and(Folder::shared_with_ai))
    }

    /// Whether `note` sits in folder `of`, at any depth, through folders in
    /// the Trash too.
    pub(super) fn stored_within(&self, note: &Space, of: FolderId) -> bool {
        self.stored_chain(note.folder()).contains(&of)
    }

    /// The folder in the Trash a note in the Trash went with, the outermost
    /// folder trashed with it, or `None` for a note that went on its own.
    pub fn trash_folder_of(&self, space: SpaceId) -> Option<FolderId> {
        let note = self.spaces.get(&space)?;
        let Lifecycle::Trashed { at: trashed } = note.lifecycle() else {
            return None;
        };
        self.trashed_with(note.folder(), trashed).last().copied()
    }

    /// What the folder `id` in the Trash holds: it and the deleted folders
    /// inside it that went with it, outermost first, and its notes.
    pub fn trashed_folder(&self, id: FolderId) -> TrashedFolder {
        let Some(deleted) = self.folders.get(&id).and_then(|f| f.deleted_at()) else {
            return TrashedFolder::default();
        };
        let mut folders = vec![id];
        let mut at = 0;
        while at < folders.len() {
            let parent = folders[at];
            for folder in self.folders.values() {
                if folder.parent() == Some(parent)
                    && folder.deleted_at().is_some_and(|d| d >= deleted)
                    && !folders.contains(&folder.id())
                {
                    folders.push(folder.id());
                }
            }
            at += 1;
        }
        let notes = self
            .spaces
            .values()
            .filter(|note| note.folder().is_some_and(|f| folders.contains(&f)))
            .filter(|note| self.trash_folder_of(note.id()) == Some(id))
            .map(|note| note.id())
            .collect();
        TrashedFolder { folders, notes }
    }

    /// The folders the Trash lists, each a row for all it holds, the most
    /// recently trashed first.
    pub fn trashed_folders(&self) -> Vec<FolderId> {
        let mut roots: Vec<FolderId> = self
            .trashed()
            .filter_map(|note| self.trash_folder_of(note.id()))
            .collect();
        roots
            .sort_by_key(|id| std::cmp::Reverse(self.folders.get(id).and_then(|f| f.deleted_at())));
        roots.dedup();
        roots
    }

    /// Folder `id` while it is deleted, as the Trash shows it.
    pub fn deleted_folder(&self, id: FolderId) -> Option<&Folder> {
        self.folders.get(&id).filter(|folder| !folder.is_live())
    }

    /// Restores folder `id` from the Trash, with all it holds.
    pub fn restore_trashed_folder(&mut self, id: FolderId, now: Timestamp) -> TrashedFolder {
        let trashed = self.trashed_folder(id);
        self.restore_folder_tree(&trashed, now);
        trashed
    }

    /// Deletes folder `id` in the Trash for good: its notes, in one batch.
    /// The folders stay deleted, as **Delete folder** leaves them.
    pub fn purge_trashed_folder(&mut self, id: FolderId, now: Timestamp) -> Purged {
        let notes = self.trashed_folder(id).notes;
        self.purge_trashed(&notes, now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Layout, Page, Snapshot, UiState};

    type Lib = Library<Vec<Vec<Change>>>;

    fn t(millis: i64) -> Timestamp {
        Timestamp::from_millis(millis)
    }

    fn open() -> Lib {
        Library::open(
            Snapshot {
                ui: UiState::new(Page::Spaces, None),
                ..Snapshot::default()
            },
            vec![],
            t(0),
        )
    }

    fn note_in(lib: &mut Lib, folder: Option<FolderId>) -> SpaceId {
        let id = lib.create_space(Layout::Pages, t(1));
        lib.set_space_folder(id, folder).unwrap();
        id
    }

    #[test]
    fn a_folder_goes_to_the_trash_whole_and_comes_back_as_it_was() {
        let mut lib = open();
        let top = lib.create_folder("Top", None, t(2)).unwrap();
        let inner = lib.create_folder("Inner", Some(top), t(2)).unwrap();
        let a = note_in(&mut lib, Some(top));
        let b = note_in(&mut lib, Some(inner));
        let outside = note_in(&mut lib, None);
        let trashed = lib.trash_folder_tree(top, t(3)).unwrap();
        assert_eq!(trashed.folders, vec![top, inner]);
        assert_eq!(trashed.notes.len(), 2);
        assert!(lib.folder(top).is_none() && lib.folder(inner).is_none());
        assert!(!lib.is_active(a) && !lib.is_active(b));
        assert!(lib.is_active(outside));

        lib.restore_folder_tree(&trashed, t(4));
        assert_eq!(lib.folder(inner).and_then(|f| f.parent()), Some(top));
        assert_eq!(lib.space_folder(a), Some(top));
        assert_eq!(lib.space_folder(b), Some(inner));
        assert!(lib.is_active(a) && lib.is_active(b));
    }

    #[test]
    fn a_folder_back_beside_a_new_one_of_its_name_takes_a_number() {
        let mut lib = open();
        let old = lib.create_folder("Plans", None, t(2)).unwrap();
        let trashed = lib.trash_folder_tree(old, t(3)).unwrap();
        lib.create_folder("Plans", None, t(4)).unwrap();
        lib.restore_folder_tree(&trashed, t(5));
        assert_eq!(
            lib.folder(old).map(|f| f.name().to_owned()),
            Some("Plans 2".into())
        );
    }

    #[test]
    fn a_gone_folder_is_refused() {
        let mut lib = open();
        let id = lib.create_folder("Gone", None, t(2)).unwrap();
        lib.delete_folder(id, t(3)).unwrap();
        assert!(lib.trash_folder_tree(id, t(4)).is_err());
    }

    #[test]
    fn the_trash_lists_a_trashed_folder_once_and_restores_it_whole() {
        let mut lib = open();
        let top = lib.create_folder("Top", None, t(2)).unwrap();
        let inner = lib.create_folder("Inner", Some(top), t(2)).unwrap();
        let a = note_in(&mut lib, Some(top));
        let b = note_in(&mut lib, Some(inner));
        let loose = note_in(&mut lib, None);
        // A note trashed on its own before its folder stays its own row.
        let earlier = note_in(&mut lib, Some(top));
        lib.trash_space(earlier, t(3));
        lib.trash_space(loose, t(3));
        lib.trash_folder_tree(top, t(5)).unwrap();
        assert_eq!(lib.trashed_folders(), vec![top]);
        assert_eq!(lib.trash_folder_of(a), Some(top));
        assert_eq!(lib.trash_folder_of(b), Some(top));
        assert_eq!(lib.trash_folder_of(earlier), None);
        assert_eq!(lib.trash_folder_of(loose), None);
        let held = lib.trashed_folder(top);
        assert_eq!(held.folders, vec![top, inner]);
        assert_eq!(held.notes.len(), 2);

        lib.restore_trashed_folder(top, t(6));
        assert!(lib.trashed_folders().is_empty());
        assert_eq!(lib.space_folder(b), Some(inner));
        assert_eq!(lib.folder(inner).and_then(|f| f.parent()), Some(top));
        assert!(lib.is_active(a) && lib.is_active(b));
        assert!(!lib.is_active(earlier) && !lib.is_active(loose));
    }

    #[test]
    fn deleting_a_trashed_folder_for_good_takes_its_notes_together() {
        let mut lib = open();
        let top = lib.create_folder("Top", None, t(2)).unwrap();
        let a = note_in(&mut lib, Some(top));
        let loose = note_in(&mut lib, None);
        lib.trash_space(loose, t(3));
        lib.trash_folder_tree(top, t(4)).unwrap();
        let purged = lib.purge_trashed_folder(top, t(5));
        assert_eq!(purged.spaces, 1);
        assert!(lib.space(a).is_none());
        assert!(lib.space(loose).is_some());
        assert!(lib.trashed_folders().is_empty());
    }

    #[test]
    fn a_note_restored_on_its_own_brings_its_folders_back() {
        let mut lib = open();
        let top = lib.create_folder("Top", None, t(2)).unwrap();
        let inner = lib.create_folder("Inner", Some(top), t(2)).unwrap();
        let b = note_in(&mut lib, Some(inner));
        let a = note_in(&mut lib, Some(top));
        lib.trash_folder_tree(top, t(3)).unwrap();
        lib.restore_space(b, t(4));
        assert_eq!(lib.space_folder(b), Some(inner));
        assert_eq!(lib.folder(inner).and_then(|f| f.parent()), Some(top));
        assert!(lib.folder(top).is_some());
        // The rest stays in the Trash, now on its own: its folder is back.
        assert!(!lib.is_active(a));
        assert_eq!(lib.trash_folder_of(a), None);
    }

    #[test]
    fn a_long_name_back_beside_its_twin_stays_within_the_limit() {
        let mut lib = open();
        let long = "x".repeat(crate::folder::FOLDER_NAME_MAX);
        let old = lib.create_folder(&long, None, t(2)).unwrap();
        note_in(&mut lib, Some(old));
        lib.trash_folder_tree(old, t(3)).unwrap();
        lib.create_folder(&long, None, t(4)).unwrap();
        lib.restore_trashed_folder(old, t(5));
        let name = lib.folder(old).unwrap().name().to_owned();
        assert_eq!(name.chars().count(), crate::folder::FOLDER_NAME_MAX);
        assert!(name.ends_with(" 2"));
        // Delete folder moves a child up beside a twin the same way.
        let parent = lib.create_folder("P", None, t(6)).unwrap();
        let child = lib.create_folder(&long, Some(parent), t(6)).unwrap();
        lib.delete_folder(parent, t(7)).unwrap();
        let moved = lib.folder(child).unwrap().name().chars().count();
        assert!(moved <= crate::folder::FOLDER_NAME_MAX);
    }

    fn tagged(lib: &Lib, id: SpaceId) -> bool {
        lib.ai_tag_id("ai")
            .is_some_and(|tag| lib.space(id).unwrap().tags().contains(&tag))
    }

    /// `Work`, shared, holds `Old`, which holds a note: sharing tagged it.
    fn shared_work(lib: &mut Lib) -> (FolderId, FolderId, SpaceId) {
        let work = lib.create_folder("Work", None, t(2)).unwrap();
        let old = lib.create_folder("Old", Some(work), t(2)).unwrap();
        let note = note_in(lib, Some(old));
        lib.set_folder_shared(work, true, t(3)).unwrap();
        assert!(tagged(lib, note));
        (work, old, note)
    }

    #[test]
    fn unsharing_a_folder_untags_a_note_in_a_folder_of_it_in_the_trash() {
        let mut lib = open();
        let (work, old, note) = shared_work(&mut lib);
        lib.trash_folder_tree(old, t(4)).unwrap();
        assert!(tagged(&lib, note), "the Trash keeps tags");
        lib.set_folder_shared(work, false, t(5)).unwrap();
        assert!(!tagged(&lib, note));
        // Sharing it again tags it again, in the Trash too.
        lib.set_folder_shared(work, true, t(6)).unwrap();
        assert!(tagged(&lib, note));
    }

    #[test]
    fn deleting_a_shared_folder_untags_a_note_in_a_folder_of_it_in_the_trash() {
        let mut lib = open();
        let (work, old, note) = shared_work(&mut lib);
        lib.trash_folder_tree(old, t(4)).unwrap();
        lib.delete_folder(work, t(5)).unwrap();
        assert!(!tagged(&lib, note));
        // The trashed folder moved up with what Work held, so it still
        // shows in the Trash, and comes back at the top level.
        assert_eq!(lib.deleted_folder(old).and_then(|f| f.parent()), None);
        assert_eq!(lib.trashed_folders(), vec![old]);
        lib.restore_trashed_folder(old, t(6));
        assert_eq!(lib.space_folder(note), Some(old));
        assert!(!tagged(&lib, note));
    }

    #[test]
    fn a_note_restored_outside_every_shared_folder_loses_the_sharing_tag() {
        let mut lib = open();
        let (work, old, note) = shared_work(&mut lib);
        lib.trash_folder_tree(old, t(4)).unwrap();
        // Work goes to the Trash after: Old wasn't in it any more.
        lib.trash_folder_tree(work, t(5)).unwrap();
        assert_eq!(lib.trash_folder_of(note), Some(old));
        lib.restore_space(note, t(6));
        assert_eq!(lib.space_folder(note), Some(old));
        assert_eq!(lib.folder(old).and_then(|f| f.parent()), None);
        assert!(lib.folder(work).is_none(), "Work stays in the Trash");
        assert!(!tagged(&lib, note));
    }

    #[test]
    fn a_folder_restored_into_a_shared_folder_keeps_or_takes_the_tag() {
        let mut lib = open();
        let (_, old, note) = shared_work(&mut lib);
        lib.trash_folder_tree(old, t(4)).unwrap();
        lib.restore_trashed_folder(old, t(5));
        assert!(tagged(&lib, note), "kept");

        let home = lib.create_folder("Home", None, t(6)).unwrap();
        let attic = lib.create_folder("Attic", Some(home), t(6)).unwrap();
        let box_note = note_in(&mut lib, Some(attic));
        lib.trash_folder_tree(attic, t(7)).unwrap();
        // Home is shared while Attic is in the Trash.
        lib.set_folder_shared(home, true, t(8)).unwrap();
        lib.restore_trashed_folder(attic, t(9));
        assert!(tagged(&lib, box_note), "taken");
    }

    #[test]
    fn a_strict_project_still_finds_its_notes_in_a_trashed_folder() {
        let mut lib = open();
        let project = lib.create_folder("Flumen", None, t(2)).unwrap();
        let old = lib.create_folder("Old", Some(project), t(2)).unwrap();
        let note = note_in(&mut lib, Some(old));
        // The project shows to agents by a tagged note in it.
        let index = note_in(&mut lib, Some(project));
        for id in [note, index] {
            lib.tag_space(id, &crate::TagName::parse("ai").unwrap(), t(3))
                .unwrap();
        }
        lib.trash_folder_tree(old, t(4)).unwrap();
        let strict = crate::AiScope::new("ai").with_project(Some(project), true);
        assert!(lib.ai_visible_trashed(note, &strict).is_some());
        let other = lib.create_folder("Other", None, t(5)).unwrap();
        let elsewhere = crate::AiScope::new("ai").with_project(Some(other), true);
        assert!(lib.ai_visible_trashed(note, &elsewhere).is_none());
    }
}
