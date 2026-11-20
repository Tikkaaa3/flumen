//! PDF notes: linking a file or keeping a copy, finding a moved file again,
//! the copies Storage lists, and deleting a PDF for good.

use std::collections::{BTreeMap, BTreeSet};

use super::{Change, Library, Persist, Refused};
use crate::id::{LinkId, SpaceId};
use crate::image::ImageHash;
use crate::pdf::{KeptCopy, Located, PdfFile, PdfSeen};
use crate::space::{Layout, Lifecycle, Space, Title};
use crate::time::Timestamp;

/// What opening a PDF file found.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Added {
    /// A new PDF note.
    New(SpaceId),
    /// A PDF note already pointed at the file, so that one opens. `changed`
    /// when the file's bytes are not what Focus last saw.
    Existing { id: SpaceId, changed: bool },
}

impl Added {
    pub fn id(self) -> SpaceId {
        match self {
            Added::New(id) | Added::Existing { id, .. } => id,
        }
    }
}

impl<P: Persist> Library<P> {
    /// The PDF note's file, for a PDF note.
    pub fn pdf(&self, space: SpaceId) -> Option<&PdfFile> {
        self.pdfs.get(&space)
    }

    /// Every PDF note's file, active or in the Trash.
    pub fn pdfs(&self) -> impl Iterator<Item = &PdfFile> {
        self.pdfs.values()
    }

    /// Opens a PDF read just now: the note that already points at `seen`'s
    /// path or keeps a copy of its bytes, restored from the Trash when it is
    /// there, or else a new PDF note named after the file. `kept` keeps a
    /// copy, which the caller has stored by its hash. It opens in the tabs
    /// like any note, so a session that restricts its notes asks first.
    pub fn add_pdf(&mut self, seen: PdfSeen, kept: bool, now: Timestamp) -> Added {
        let existing = self
            .pdfs
            .values()
            .filter(|pdf| pdf.is_at(&seen.path) && (pdf.is_kept() == kept))
            .map(PdfFile::space)
            .max_by_key(|id| self.spaces.get(id).is_some_and(Space::is_active));
        if let Some(id) = existing {
            let mut batch = vec![];
            let mut changed = false;
            if let Some(pdf) = self.pdfs.get_mut(&id) {
                changed = pdf.hash() != seen.hash;
                if pdf.see(seen) {
                    batch.push(Change::Pdf(pdf.clone()));
                }
            }
            self.change(id, &mut batch, |space| {
                if space.is_active() {
                    return false;
                }
                space.restore(now);
                true
            });
            self.commit(batch);
            self.open_space(id, now);
            return Added::Existing { id, changed };
        }
        let title = Title::parse(&file_title(&seen.path));
        let mut space = Space::new(Layout::Pdf, now);
        space.set_title(title, now);
        space.set_auto_title(false);
        let id = space.id();
        let pdf = PdfFile::new(id, seen, kept);
        self.spaces.insert(id, space.clone());
        self.pdfs.insert(id, pdf.clone());
        self.commit(vec![Change::Space(space), Change::Pdf(pdf)]);
        self.open_space(id, now);
        Added::New(id)
    }

    /// The linked file was read again at its path and its bytes changed, as
    /// another app's save does. The note keeps its tags and links and takes
    /// the new bytes. A kept copy takes only the page count: its file is
    /// named by its hash, so other bytes read from it mean the copy is
    /// damaged, and taking their hash would point the note at a file that
    /// doesn't exist. True when anything changed.
    pub fn pdf_seen(&mut self, space: SpaceId, seen: PdfSeen) -> bool {
        let Some(pdf) = self.pdfs.get_mut(&space) else {
            return false;
        };
        let changed = match pdf.is_kept() {
            true => pdf.set_pages(seen.pages),
            false => pdf.see(seen),
        };
        if !changed {
            return false;
        }
        let change = Change::Pdf(pdf.clone());
        self.commit(vec![change]);
        true
    }

    /// **Locate**: takes the picked file at once when it holds the bytes
    /// Focus last saw. A file with other bytes is taken only once the
    /// person said yes, with `confirmed`. Tags, links, and everything else
    /// on the note stay. Refused for a note that is not a PDF.
    pub fn locate_pdf(
        &mut self,
        space: SpaceId,
        seen: PdfSeen,
        confirmed: bool,
    ) -> Result<Located, Refused> {
        let pdf = self.pdfs.get_mut(&space).ok_or(Refused)?;
        let located = if pdf.hash() == seen.hash {
            Located::Taken
        } else {
            Located::Changed
        };
        if located == Located::Changed && !confirmed {
            return Ok(Located::Changed);
        }
        if pdf.see(seen) {
            let change = Change::Pdf(pdf.clone());
            self.commit(vec![change]);
        }
        Ok(Located::Taken)
    }

    /// **Keep a copy in Focus**: the note opens Focus's copy from now on.
    /// The caller has stored the bytes by `seen.hash` first.
    pub fn keep_pdf_copy(&mut self, space: SpaceId, seen: PdfSeen) -> Result<(), Refused> {
        let pdf = self.pdfs.get_mut(&space).ok_or(Refused)?;
        let mut changed = pdf.see(seen);
        changed |= pdf.set_kept(true);
        if changed {
            let change = Change::Pdf(pdf.clone());
            self.commit(vec![change]);
        }
        Ok(())
    }

    /// Removes the copy a note keeps, from Storage: the note links to the
    /// file it came from again. Returns the copy's hash when no other note
    /// keeps it, so the caller deletes its file once this has committed.
    pub fn remove_pdf_copy(&mut self, space: SpaceId) -> Result<Option<ImageHash>, Refused> {
        let pdf = self.pdfs.get_mut(&space).ok_or(Refused)?;
        if !pdf.set_kept(false) {
            return Ok(None);
        }
        let hash = pdf.hash();
        let change = Change::Pdf(pdf.clone());
        self.commit(vec![change]);
        self.sink.commit_now();
        Ok(self.unkept(hash))
    }

    /// Deletes a PDF note in the Trash for good, with its links and its
    /// file record. Returns the hash of the copy it kept when no other note
    /// keeps it, so the caller deletes the file once this has committed.
    /// Refused for an active note, a note that isn't a PDF, and one the
    /// timer is set to open.
    pub fn delete_pdf_for_good(&mut self, space: SpaceId) -> Result<Option<ImageHash>, Refused> {
        let trashed = self
            .spaces
            .get(&space)
            .is_some_and(|s| matches!(s.lifecycle(), Lifecycle::Trashed { .. }));
        if !trashed
            || !self.pdfs.contains_key(&space)
            || self.timer.picks().spaces().contains(&space)
        {
            return Err(Refused);
        }
        let mut batch = vec![];
        let links: Vec<LinkId> = self.links.to(space).map(|link| link.id()).collect();
        for id in links {
            self.links.remove(id);
            batch.push(Change::LinkRemoved { id });
        }
        let pdf = self.pdfs.remove(&space).expect("checked above");
        self.spaces.remove(&space);
        self.documents.remove(&space);
        batch.push(Change::SpaceRemoved { id: space });
        if self.ui.open_space() == Some(space) {
            self.set_ui(self.ui.showing(self.ui.page(), None), &mut batch);
        }
        self.commit(batch);
        self.drop_unused_tags();
        self.sink.commit_now();
        Ok(pdf.is_kept().then(|| self.unkept(pdf.hash())).flatten())
    }

    /// `hash` when no note keeps a copy of it any more.
    fn unkept(&self, hash: ImageHash) -> Option<ImageHash> {
        (!self
            .pdfs
            .values()
            .any(|pdf| pdf.is_kept() && pdf.hash() == hash))
        .then_some(hash)
    }

    /// Every hash a note keeps a copy of, active or in the Trash.
    pub fn kept_hashes(&self) -> BTreeSet<ImageHash> {
        self.pdfs
            .values()
            .filter(|pdf| pdf.is_kept())
            .map(PdfFile::hash)
            .collect()
    }

    /// The copies Focus keeps, largest first, as Storage lists them.
    pub fn kept_copies(&self) -> Vec<KeptCopy> {
        let mut by_hash: BTreeMap<ImageHash, KeptCopy> = BTreeMap::new();
        for pdf in self.pdfs.values().filter(|pdf| pdf.is_kept()) {
            let space = self.spaces.get(&pdf.space());
            let copy = by_hash.entry(pdf.hash()).or_insert_with(|| KeptCopy {
                hash: pdf.hash(),
                size: pdf.size(),
                notes: vec![],
                used: false,
                opened_at: None,
            });
            copy.notes.push(pdf.space());
            copy.used |= space.is_some_and(Space::is_active);
            let opened = space.and_then(|s| s.opened_at()).map(Timestamp::as_millis);
            copy.opened_at = copy.opened_at.max(opened);
        }
        let mut copies: Vec<KeptCopy> = by_hash.into_values().collect();
        copies.sort_by(|a, b| b.size.cmp(&a.size).then(a.hash.cmp(&b.hash)));
        copies
    }

    /// The copies Storage offers to remove: no active note uses them and
    /// none of their notes was opened in 90 days.
    pub fn copies_to_offer(&self, now: Timestamp) -> Vec<KeptCopy> {
        self.kept_copies()
            .into_iter()
            .filter(|copy| {
                let since = copy
                    .notes
                    .iter()
                    .filter_map(|id| self.spaces.get(id))
                    .map(|space| space.created_at().as_millis())
                    .max()
                    .unwrap_or(0);
                copy.offered(since, now.as_millis())
            })
            .collect()
    }

    /// Removes a copy every note of which is in the Trash, from Storage's
    /// offer: each of its notes links to the file it came from again.
    /// Returns the hash, for the caller to delete the file once this has
    /// committed. Refused while an active note keeps it.
    pub fn remove_unused_copy(&mut self, hash: ImageHash) -> Result<ImageHash, Refused> {
        let notes: Vec<SpaceId> = self
            .pdfs
            .values()
            .filter(|pdf| pdf.is_kept() && pdf.hash() == hash)
            .map(PdfFile::space)
            .collect();
        if notes.is_empty()
            || notes
                .iter()
                .any(|id| self.spaces.get(id).is_some_and(Space::is_active))
        {
            return Err(Refused);
        }
        let mut batch = vec![];
        for id in notes {
            if let Some(pdf) = self.pdfs.get_mut(&id)
                && pdf.set_kept(false)
            {
                batch.push(Change::Pdf(pdf.clone()));
            }
        }
        self.commit(batch);
        self.sink.commit_now();
        Ok(hash)
    }

    /// The text of each page, for search. Stored, not kept in memory.
    pub fn index_pdf_text(&mut self, space: SpaceId, pages: Vec<String>) {
        if self.pdfs.contains_key(&space) {
            self.commit(vec![Change::PdfText { space, pages }]);
        }
    }
}

/// A file's name without its folder and its `.pdf`, as a new PDF note's
/// name.
pub fn file_title(path: &str) -> String {
    let name = path.rsplit(['\\', '/']).next().unwrap_or(path);
    match name.len().checked_sub(4) {
        Some(at) if name.is_char_boundary(at) && name[at..].eq_ignore_ascii_case(".pdf") => {
            name[..at].to_owned()
        }
        _ => name.to_owned(),
    }
}
