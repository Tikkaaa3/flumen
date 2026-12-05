//! A folder of the notes bar's tree. A note sits in one folder or at the top
//! level, and a folder sits in another or at the top level. A deleted folder
//! stays as a row, as a board label does.

use crate::id::FolderId;
use crate::time::Timestamp;

/// The most characters a folder's name holds.
pub const FOLDER_NAME_MAX: usize = 80;

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Folder {
    id: FolderId,
    name: String,
    parent: Option<FolderId>,
    created_at: Timestamp,
    updated_at: Timestamp,
    deleted_at: Option<Timestamp>,
    /// Shared with AI apps: they see the notes in it and in the folders
    /// inside it. Only the Flumen UI changes it.
    shared_with_ai: bool,
}

/// Why a stored folder doesn't load.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum FolderError {
    Name,
    Times,
    OwnParent,
}

/// A folder's name from what was typed: trimmed, on one line, without a
/// `/`, which writes a path, and at most [`FOLDER_NAME_MAX`] characters.
/// `None` when nothing is left.
pub fn folder_name(raw: &str) -> Option<String> {
    let raw = crate::space::without_hiding(raw);
    let name: String = raw
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace('/', "-")
        .chars()
        .take(FOLDER_NAME_MAX)
        .collect();
    let name = name.trim().to_owned();
    (!name.is_empty()).then_some(name)
}

impl Folder {
    pub fn from_stored(
        id: FolderId,
        name: String,
        parent: Option<FolderId>,
        created_at: Timestamp,
        updated_at: Timestamp,
        deleted_at: Option<Timestamp>,
    ) -> Result<Folder, FolderError> {
        if folder_name(&name).as_deref() != Some(name.as_str()) {
            return Err(FolderError::Name);
        }
        if updated_at < created_at || deleted_at.is_some_and(|at| at < created_at) {
            return Err(FolderError::Times);
        }
        if parent == Some(id) {
            return Err(FolderError::OwnParent);
        }
        Ok(Folder {
            id,
            name,
            parent,
            created_at,
            updated_at,
            deleted_at,
            shared_with_ai: false,
        })
    }

    /// The folder as stored, shared with AI apps or not.
    pub fn with_shared_with_ai(self, shared_with_ai: bool) -> Folder {
        Folder {
            shared_with_ai,
            ..self
        }
    }

    pub(crate) fn new(name: String, parent: Option<FolderId>, now: Timestamp) -> Folder {
        Folder {
            id: FolderId::generate(),
            name,
            parent,
            created_at: now,
            updated_at: now,
            deleted_at: None,
            shared_with_ai: false,
        }
    }

    /// Whether this folder itself is shared with AI apps. A folder inside a
    /// shared one is shared too; `Library::folder_shared` says so.
    pub fn shared_with_ai(&self) -> bool {
        self.shared_with_ai
    }

    pub(crate) fn set_shared_with_ai(&mut self, shared: bool, now: Timestamp) {
        self.shared_with_ai = shared;
        self.touch(now);
    }

    pub fn id(&self) -> FolderId {
        self.id
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn parent(&self) -> Option<FolderId> {
        self.parent
    }

    pub fn created_at(&self) -> Timestamp {
        self.created_at
    }

    pub fn updated_at(&self) -> Timestamp {
        self.updated_at
    }

    pub fn deleted_at(&self) -> Option<Timestamp> {
        self.deleted_at
    }

    pub fn is_live(&self) -> bool {
        self.deleted_at.is_none()
    }

    fn touch(&mut self, now: Timestamp) {
        self.updated_at = now.max(self.created_at);
    }

    pub(crate) fn rename(&mut self, name: String, now: Timestamp) {
        self.name = name;
        self.touch(now);
    }

    pub(crate) fn set_parent(&mut self, parent: Option<FolderId>, now: Timestamp) {
        self.parent = parent;
        self.touch(now);
    }

    pub(crate) fn delete(&mut self, now: Timestamp) {
        self.touch(now);
        self.deleted_at = Some(self.updated_at);
    }

    /// Brings a deleted folder back.
    pub(crate) fn undelete(&mut self, now: Timestamp) {
        self.touch(now);
        self.deleted_at = None;
    }
}
