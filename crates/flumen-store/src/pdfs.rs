//! The PDF copies Flumen keeps, each stored once in `<data>/pdfs` under the
//! SHA-256 of its bytes, like an image. A linked PDF writes nothing here.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process;
use std::sync::atomic::{AtomicU64, Ordering};

use flumen_model::ImageHash;
use sha2::{Digest, Sha256};

/// The SHA-256 of a file's bytes, which names a kept copy and tells a moved
/// file from a changed one.
pub fn hash_bytes(bytes: &[u8]) -> ImageHash {
    ImageHash::from_bytes(Sha256::digest(bytes).into())
}

/// `<dir>/<64 hex>`, no extension, as images are named.
#[derive(Clone)]
pub struct PdfStore {
    dir: PathBuf,
}

impl PdfStore {
    /// Touches no file. The first `put` creates `dir`.
    pub fn new(dir: PathBuf) -> PdfStore {
        PdfStore { dir }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn path(&self, hash: ImageHash) -> PathBuf {
        self.dir.join(hash.to_hex())
    }

    /// Stores `bytes` under `hash` unless a copy is there already: written
    /// to a part file, synced, and renamed into place, so a kill leaves no
    /// half copy under the hash's name. Never call it on the main thread.
    pub fn put(&self, hash: ImageHash, bytes: &[u8]) -> io::Result<()> {
        let path = self.path(hash);
        if path.exists() {
            return Ok(());
        }
        fs::create_dir_all(&self.dir)?;
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let part = self.dir.join(format!(
            "{}.{}-{}.part",
            hash.to_hex(),
            process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let written = (|| {
            let mut file = File::create(&part)?;
            file.write_all(bytes)?;
            file.sync_all()?;
            drop(file);
            match fs::rename(&part, &path) {
                // Another put of the same bytes got there first.
                Err(_) if path.exists() => Ok(()),
                other => other,
            }
        })();
        let _ = fs::remove_file(&part);
        written
    }

    /// Deletes the copy. A copy that is already gone is no error.
    pub fn remove(&self, hash: ImageHash) -> io::Result<()> {
        match fs::remove_file(self.path(hash)) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            other => other,
        }
    }

    /// The copy's size on disk, `None` when it is missing.
    pub fn size(&self, hash: ImageHash) -> Option<u64> {
        fs::metadata(self.path(hash)).ok().map(|m| m.len())
    }
}

/// What the files directly in `dir` take, in bytes. A missing folder takes
/// nothing.
pub fn folder_size(dir: &Path) -> u64 {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| entry.metadata().ok())
        .filter(|meta| meta.is_file())
        .map(|meta| meta.len())
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_is_stored_once_by_its_hash_and_removed_by_it() {
        let dir = tempfile::tempdir().unwrap();
        let store = PdfStore::new(dir.path().join("pdfs"));
        let bytes = b"%PDF-1.4 not really";
        let hash = hash_bytes(bytes);
        store.put(hash, bytes).unwrap();
        store.put(hash, bytes).unwrap();
        let names: Vec<String> = fs::read_dir(store.dir())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec![hash.to_hex()], "one file, no part left");
        assert_eq!(fs::read(store.path(hash)).unwrap(), bytes);
        assert_eq!(store.size(hash), Some(bytes.len() as u64));
        assert_eq!(folder_size(store.dir()), bytes.len() as u64);
        store.remove(hash).unwrap();
        store.remove(hash).unwrap();
        assert_eq!(store.size(hash), None);
        assert_eq!(folder_size(store.dir()), 0);
        assert_eq!(folder_size(&dir.path().join("none")), 0);
    }
}
