//! One Flumen per data folder. The first one holds the folder's lock file.
//! A second one writes to that file, which the first hears of, and ends.

use std::fs::{File, TryLockError};
use std::io::{self, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::path::{Path, PathBuf};

use crate::platform::{OsEvent, OsSender};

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
    lock: Option<Lock>,
}

/// The locked file, and what hears another process write to it. That
/// listens from the moment the file is locked, so a second launch while
/// this one still starts isn't lost.
#[derive(Debug)]
struct Lock {
    file: File,
    writes: io::Result<Writes>,
}

/// The Flumen that has the folder, by its lock file.
#[derive(Debug)]
pub struct RunningInstance(File);

/// Call it before GPUI starts. The process that locks the folder's lock
/// file is first, and one that finds it locked is second. The system lets
/// go of the lock when a process ends, however it ends, so a crash leaves
/// nothing behind that keeps the next launch out.
pub fn claim_instance(data_dir: &Path) -> Instance {
    match lock(&lock_path(data_dir)) {
        Ok(Locked::Now(file)) => {
            let writes = Writes::to(&file, libc::NOTE_WRITE);
            if let Err(error) = &writes {
                eprintln!("flumen: a second launch won't bring this one forward: {error}");
            }
            Instance::First(FirstInstance {
                lock: Some(Lock { file, writes }),
            })
        }
        Ok(Locked::Elsewhere(file)) => Instance::Second(RunningInstance(file)),
        Err(error) => {
            eprintln!("flumen: no single-instance lock for this data folder: {error}");
            Instance::First(FirstInstance { lock: None })
        }
    }
}

enum Locked {
    /// By this call.
    Now(File),
    /// By another process.
    Elsewhere(File),
}

fn lock(path: &Path) -> io::Result<Locked> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let file = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)?;
    match file.try_lock() {
        Ok(()) => Ok(Locked::Now(file)),
        Err(TryLockError::WouldBlock) => Ok(Locked::Elsewhere(file)),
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
    /// Asks the running Flumen to come to the front. False when its lock
    /// file couldn't be written, so it can't have heard.
    pub fn wake(mut self) -> bool {
        // What is written says nothing. The file never grows past it.
        self.0.write_all(b"\n").is_ok()
    }
}

/// Hears what happens to a file or a folder, from the moment it was made. The
/// file must stay open.
#[derive(Debug)]
pub(super) struct Writes(OwnedFd);

impl Writes {
    /// `what` are the `NOTE_` flags to hear of. A folder is written to when
    /// something is added to it or taken from it.
    pub(super) fn to(file: &File, what: u32) -> io::Result<Writes> {
        // SAFETY: makes a queue, or gives -1.
        let queue = unsafe { libc::kqueue() };
        if queue < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: a new descriptor that nothing else owns.
        let queue = unsafe { OwnedFd::from_raw_fd(queue) };
        let writes = libc::kevent {
            ident: file.as_raw_fd() as usize,
            filter: libc::EVFILT_VNODE,
            flags: libc::EV_ADD | libc::EV_CLEAR,
            fflags: what,
            data: 0,
            udata: std::ptr::null_mut(),
        };
        // SAFETY: one change to read, no room for events, so it can't block.
        let added = unsafe {
            libc::kevent(
                queue.as_raw_fd(),
                &writes,
                1,
                std::ptr::null_mut(),
                0,
                std::ptr::null(),
            )
        };
        match added {
            0 => Ok(Writes(queue)),
            _ => Err(io::Error::last_os_error()),
        }
    }

    /// Waits for the next one, however long it takes. Several since the last
    /// one count as one.
    pub(super) fn wait(&self) -> io::Result<()> {
        loop {
            // SAFETY: every field may be zero, and the call fills it in.
            let mut write: libc::kevent = unsafe { std::mem::zeroed() };
            // SAFETY: no changes, and room for one event.
            let heard = unsafe {
                libc::kevent(
                    self.0.as_raw_fd(),
                    std::ptr::null(),
                    0,
                    &mut write,
                    1,
                    std::ptr::null(),
                )
            };
            if heard > 0 {
                return Ok(());
            }
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(error);
            }
        }
    }
}

/// Ready to read once there is something to hear.
impl AsRawFd for Writes {
    fn as_raw_fd(&self) -> RawFd {
        self.0.as_raw_fd()
    }
}

impl FirstInstance {
    /// For a window that has no OS events, as the error window: a channel
    /// that hears each second launch.
    pub fn wakes(self) -> async_channel::Receiver<()> {
        let (send, wakes) = async_channel::unbounded();
        self.on_wake(move || send.try_send(()).is_ok());
        wakes
    }

    /// Keeps the folder for the life of the process, and sends
    /// `OsEvent::SecondLaunch` each time another launch on it wakes this
    /// one.
    pub(in crate::platform) fn listen(self, events: OsSender) {
        self.on_wake(move || {
            events.send(OsEvent::SecondLaunch);
            true
        });
    }

    /// Leaves the lock file open, and so locked, until the process ends,
    /// and runs `wake` for each second launch until it says to stop.
    fn on_wake(self, wake: impl Fn() -> bool + Send + 'static) {
        let Some(Lock { file, writes }) = self.lock else {
            return;
        };
        std::mem::forget(file);
        let Ok(writes) = writes else {
            return;
        };
        let heard = std::thread::Builder::new()
            .name("second launches".into())
            .spawn(move || while writes.wait().is_ok() && wake() {});
        if let Err(error) = heard {
            eprintln!("flumen: a second launch won't bring this one forward: {error}");
        }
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
    fn each_second_launch_wakes_the_first() {
        let root = scratch("wakes");
        let folder = root.join("notes");
        std::fs::create_dir(&folder).unwrap();
        let second = || match claim_instance(&folder) {
            Instance::Second(running) => running,
            Instance::First(_) => panic!("the folder was free"),
        };
        let Instance::First(first) = claim_instance(&folder) else {
            panic!("the first claim was not first");
        };
        // One that comes before the first is listening is not lost.
        assert!(second().wake());
        let wakes = first.wakes();
        assert_eq!(wakes.recv_blocking(), Ok(()));
        // A launch that only looks wakes nobody.
        drop(second());
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert!(wakes.is_empty());
        assert!(second().wake());
        assert_eq!(wakes.recv_blocking(), Ok(()));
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
