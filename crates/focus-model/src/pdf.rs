//! A PDF note's file: where it is, what was in it when Focus last saw it,
//! and whether Focus keeps a copy of its own.

use crate::id::SpaceId;
use crate::image::ImageHash;

/// How many days a copy no active note uses waits before Storage offers to
/// remove it.
pub const UNUSED_COPY_DAYS: i64 = 90;

/// What a PDF note points at. A linked PDF is the file at `path`, which
/// Focus never copies. A kept one is Focus's own copy, stored once by
/// `hash` like an image, and `path` is where it came from.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct PdfFile {
    space: SpaceId,
    path: String,
    /// The SHA-256 of the bytes as Focus last read them.
    hash: ImageHash,
    size: u64,
    /// The file's last write time in milliseconds when Focus last read it,
    /// so an unchanged file needs no hash to tell.
    modified: Option<i64>,
    pages: u32,
    kept: bool,
}

/// A file as it was read just now.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct PdfSeen {
    pub path: String,
    pub hash: ImageHash,
    pub size: u64,
    pub modified: Option<i64>,
    pub pages: u32,
}

impl PdfFile {
    /// `None` for a blank path.
    pub fn from_stored(
        space: SpaceId,
        path: String,
        hash: ImageHash,
        size: u64,
        modified: Option<i64>,
        pages: u32,
        kept: bool,
    ) -> Option<PdfFile> {
        (!path.trim().is_empty()).then_some(PdfFile {
            space,
            path,
            hash,
            size,
            modified,
            pages,
            kept,
        })
    }

    pub(crate) fn new(space: SpaceId, seen: PdfSeen, kept: bool) -> PdfFile {
        PdfFile {
            space,
            path: seen.path,
            hash: seen.hash,
            size: seen.size,
            modified: seen.modified,
            pages: seen.pages,
            kept,
        }
    }

    pub fn space(&self) -> SpaceId {
        self.space
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn hash(&self) -> ImageHash {
        self.hash
    }

    pub fn size(&self) -> u64 {
        self.size
    }

    pub fn modified(&self) -> Option<i64> {
        self.modified
    }

    pub fn pages(&self) -> u32 {
        self.pages
    }

    /// Whether Focus keeps its own copy, which then is what opens.
    pub fn is_kept(&self) -> bool {
        self.kept
    }

    /// Whether `path` names this file. Windows paths ignore case and take
    /// either slash.
    pub fn is_at(&self, path: &str) -> bool {
        same_path(&self.path, path)
    }

    /// Takes what was read. True when anything changed.
    pub(crate) fn see(&mut self, seen: PdfSeen) -> bool {
        let changed = self.path != seen.path
            || self.hash != seen.hash
            || self.size != seen.size
            || self.modified != seen.modified
            || self.pages != seen.pages;
        self.path = seen.path;
        self.hash = seen.hash;
        self.size = seen.size;
        self.modified = seen.modified;
        self.pages = seen.pages;
        changed
    }

    /// Takes the page count PDFium found. True when it changed.
    pub(crate) fn set_pages(&mut self, pages: u32) -> bool {
        std::mem::replace(&mut self.pages, pages) != pages
    }

    pub(crate) fn set_kept(&mut self, kept: bool) -> bool {
        std::mem::replace(&mut self.kept, kept) != kept
    }
}

/// Two spellings of one Windows path: case, the slash, and a trailing
/// separator don't count.
pub fn same_path(a: &str, b: &str) -> bool {
    let norm = |p: &str| p.replace('/', "\\").trim_end_matches('\\').to_lowercase();
    norm(a) == norm(b)
}

/// What **Locate** found at the picked file.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Located {
    /// The same bytes: the note takes the file.
    Taken,
    /// Other bytes than Focus last saw. Nothing changed, and the person is
    /// asked before the note takes it.
    Changed,
}

/// One copy Focus keeps, as Storage lists it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct KeptCopy {
    pub hash: ImageHash,
    pub size: u64,
    /// The notes that keep it, active or in the Trash.
    pub notes: Vec<SpaceId>,
    /// Whether an active note keeps it.
    pub used: bool,
    /// When one of its notes was last opened, in milliseconds.
    pub opened_at: Option<i64>,
}

impl KeptCopy {
    /// No active note uses it and none of its notes was opened in
    /// `UNUSED_COPY_DAYS`, so Storage offers to remove it. A copy whose
    /// notes were never opened counts from `since`, the newest note's
    /// creation.
    pub fn offered(&self, since: i64, now_ms: i64) -> bool {
        let last = self.opened_at.unwrap_or(since);
        !self.used && now_ms - last >= UNUSED_COPY_DAYS * 24 * 60 * 60 * 1000
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_matches_its_other_spellings() {
        assert!(same_path(r"C:\Docs\A.pdf", "c:/docs/a.PDF"));
        assert!(same_path(r"C:\Docs\", r"c:\docs"));
        assert!(!same_path(r"C:\Docs\A.pdf", r"C:\Docs\B.pdf"));
    }

    #[test]
    fn a_blank_path_is_no_stored_file() {
        let space = SpaceId::from_bytes(&[1; 16]).unwrap();
        let hash = ImageHash::from_bytes([2; 32]);
        assert!(PdfFile::from_stored(space, " ".into(), hash, 1, None, 1, false).is_none());
        assert!(PdfFile::from_stored(space, "a.pdf".into(), hash, 1, None, 1, false).is_some());
    }

    #[test]
    fn a_copy_is_offered_only_when_unused_for_ninety_days() {
        let day = 24 * 60 * 60 * 1000;
        let copy = |used, opened_at| KeptCopy {
            hash: ImageHash::from_bytes([3; 32]),
            size: 10,
            notes: vec![],
            used,
            opened_at,
        };
        let now = 200 * day;
        assert!(copy(false, Some(now - 90 * day)).offered(0, now));
        assert!(!copy(false, Some(now - 89 * day)).offered(0, now));
        assert!(
            !copy(true, Some(0)).offered(0, now),
            "an active note uses it"
        );
        assert!(copy(false, None).offered(now - 91 * day, now));
        assert!(!copy(false, None).offered(now - 10 * day, now));
    }
}
