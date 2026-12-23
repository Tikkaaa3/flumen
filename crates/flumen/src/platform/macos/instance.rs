//! One Flumen per data folder.

use std::fs::{File, TryLockError};
use std::io;
use std::path::{Path, PathBuf};

use crate::platform::OsSender;

/// Which Flumen this process is for its data folder.
#[derive(Debug)]
pub enum Instance {
    First(FirstInstance),
    /// Another Flumen already runs on the same data folder.
    Second(RunningInstance),
}

/// Holds the folder's lock file, locked until the process ends.
#[derive(Debug)]
pub struct FirstInstance {
    /// `None` when the lock file could not be made or locked. Then each
    /// launch runs on its own, and the database's own lock keeps a second
    /// one out of the notes.
    lock: Option<File>,
}

#[derive(Debug)]
pub struct RunningInstance;

/// Call it before GPUI starts. The process that locks the folder's lock
/// file is first, and one that finds it locked is second. The system lets
/// go of the lock when a process ends, however it ends, so a crash leaves
/// nothing behind that keeps the next launch out.
pub fn claim_instance(data_dir: &Path) -> Instance {
    match lock(&lock_path(data_dir)) {
        Ok(Some(file)) => Instance::First(FirstInstance { lock: Some(file) }),
        Ok(None) => Instance::Second(RunningInstance),
        Err(error) => {
            eprintln!("flumen: no single-instance lock for this data folder: {error}");
            Instance::First(FirstInstance { lock: None })
        }
    }
}

/// The locked file, or `None` while another process has it locked.
fn lock(path: &Path) -> io::Result<Option<File>> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let file = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(error)) => Err(error),
    }
}

/// `.<name>.lock` beside the data folder, not in it: a restore puts another
/// folder in the data folder's place, and the lock must hold through that.
fn lock_path(data_dir: &Path) -> PathBuf {
    let full = std::fs::canonicalize(data_dir)
        .or_else(|_| std::path::absolute(data_dir))
        .unwrap_or_else(|_| data_dir.to_owned());
    let mut name = std::ffi::OsString::from(".");
    name.push(full.file_name().unwrap_or("flumen".as_ref()));
    name.push(".lock");
    full.with_file_name(name)
}

impl RunningInstance {
    /// Asks the running Flumen to come to the front. A Mac can't yet, so it
    /// says false: nothing was woken.
    pub fn wake(self) -> bool {
        false
    }
}

impl FirstInstance {
    /// For a window that has no OS events, as the error window: a channel
    /// that would hear each second launch. Nothing sends on it.
    pub fn wakes(self) -> async_channel::Receiver<()> {
        self.hold();
        async_channel::bounded(1).1
    }

    /// Keeps the folder for the life of the process. No second launch wakes
    /// this one yet, so `_events` hears nothing of it.
    pub(in crate::platform) fn listen(self, _events: OsSender) {
        self.hold();
    }

    /// Leaves the lock file open, and so locked, until the process ends.
    fn hold(self) {
        std::mem::forget(self.lock);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "flumen-instance-{tag}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_second_claim_on_one_folder_is_second_until_the_first_lets_go() {
        let root = scratch("claims");
        let (folder, other) = (root.join("one"), root.join("two"));
        std::fs::create_dir(&folder).unwrap();
        let Instance::First(first) = claim_instance(&folder) else {
            panic!("the first claim was not first");
        };
        assert!(matches!(claim_instance(&folder), Instance::Second(_)));
        assert!(
            matches!(claim_instance(&folder.join(".")), Instance::Second(_)),
            "another spelling of the same folder"
        );
        assert!(matches!(claim_instance(&other), Instance::First(_)));
        drop(first);
        assert!(matches!(claim_instance(&folder), Instance::First(_)));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_claim_holds_while_a_restore_swaps_the_folder() {
        let root = scratch("swap");
        let folder = root.join("notes");
        std::fs::create_dir(&folder).unwrap();
        let Instance::First(first) = claim_instance(&folder) else {
            panic!("the first claim was not first");
        };
        std::fs::rename(&folder, root.join("notes-before-restore-1")).unwrap();
        assert!(
            matches!(claim_instance(&folder), Instance::Second(_)),
            "between the two renames, with no folder there"
        );
        std::fs::create_dir(&folder).unwrap();
        assert!(matches!(claim_instance(&folder), Instance::Second(_)));
        drop(first);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_first_start_makes_the_folder_the_lock_goes_in() {
        let root = scratch("new");
        let folder = root.join("not/there/yet");
        assert!(matches!(claim_instance(&folder), Instance::First(_)));
        assert!(root.join("not/there/.yet.lock").is_file());
        assert!(
            !folder.exists(),
            "the data folder itself is the store's to make"
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
