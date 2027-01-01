//! What the rest of the app asks macOS for that needs no window: which file
//! a path names, what the system keeps beside a file, the user's `PATH`,
//! where an app is, random bytes, and how long nobody has used the Mac.

use std::ffi::{CString, OsStr};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use objc2_app_kit::NSWorkspace;
use objc2_foundation::NSString;
use unicode_normalization::UnicodeNormalization;

use super::dialogs::path_of;

/// The device and inode of the file at `path`, which every name of one file
/// shares. `None` when it can't be read.
pub fn file_identity(path: &Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let info = std::fs::metadata(path).ok()?;
    Some((info.dev(), info.ino()))
}

/// Gives `new`, about to replace the file at `old`, what a Mac keeps beside a
/// file's bytes, as other apps do when they save: who may open it, the tags
/// from Finder, and when it was made. Fails when `old` may not be written.
/// With no file at `old` it does nothing.
pub fn take_over_details(old: &Path, new: &Path) -> std::io::Result<()> {
    use std::os::darwin::fs::FileTimesExt;
    let Ok(info) = std::fs::metadata(old) else {
        return Ok(());
    };
    let name = |path: &Path| CString::new(path.as_os_str().as_bytes());
    let (from, to) = (name(old)?, name(new)?);
    // SAFETY: both names end in a NUL and live through the calls.
    unsafe {
        if libc::access(from.as_ptr(), libc::W_OK) != 0 {
            return Err(std::io::Error::last_os_error());
        }
        // A disk with no room for these, such as a USB stick, still takes
        // the file.
        libc::copyfile(
            from.as_ptr(),
            to.as_ptr(),
            std::ptr::null_mut(),
            libc::COPYFILE_ACL | libc::COPYFILE_XATTR,
        );
    }
    if let Ok(made) = info.created() {
        let file = std::fs::File::options().write(true).open(new)?;
        let _ = file.set_times(std::fs::FileTimes::new().set_created(made));
    }
    let _ = std::fs::set_permissions(new, info.permissions());
    Ok(())
}

/// A file's name as text, with `\u{e9}` as one character. A Mac can hand it
/// over as two, `e` and its accent, which no longer equals the same name
/// typed in a note.
pub fn name_text(name: &OsStr) -> String {
    name.to_string_lossy().nfc().collect()
}

/// Whether a file whose name starts with a dot is hidden, as `.DS_Store`,
/// which Finder leaves in most folders.
pub const DOT_FILES_HIDE: bool = true;

/// Only Windows keeps a second, short name of a file.
pub fn short_path(_path: &Path) -> Option<String> {
    None
}

/// Only Windows has drive letters.
pub fn remote_drive(_letter: u8) -> bool {
    false
}

/// The folders of this process's `PATH`.
pub fn user_path() -> Vec<PathBuf> {
    std::env::var_os("PATH")
        .map(|path| std::env::split_paths(&path).collect())
        .unwrap_or_default()
}

/// The apps on this Mac with the id `id`, wherever they are and whatever
/// they are called, the one macOS would open first. One in the Trash isn't
/// installed any more, though macOS still knows it.
pub fn apps_with_id(id: &str) -> Vec<PathBuf> {
    objc2::rc::autoreleasepool(|_| {
        NSWorkspace::sharedWorkspace()
            .URLsForApplicationsWithBundleIdentifier(&NSString::from_str(id))
            .iter()
            .filter_map(|url| path_of(&url))
            .filter(|app| !app.iter().any(|part| part == ".Trash"))
            .collect()
    })
}

/// Whether the program at `path` is where it will still be later. It isn't
/// once it has moved, or while it runs from a disk image, or from the
/// read-only place macOS opens a downloaded app in until it is moved.
pub fn stays_put(path: &Path) -> bool {
    let Ok(name) = CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    // What macOS calls that place.
    if path.iter().any(|part| part == "AppTranslocation") {
        return false;
    }
    // SAFETY: the name ends in a NUL, and the call fills in the rest.
    unsafe {
        let mut volume: libc::statfs = std::mem::zeroed();
        libc::statfs(name.as_ptr(), &mut volume) == 0
            && volume.f_flags & libc::MNT_RDONLY as u32 == 0
    }
}

/// A new random token: 32 random bytes from the system's generator, as hex.
pub fn random_token() -> String {
    flumen_calendar::google::oauth::random_bytes(32)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// How long since the last key press or mouse move anywhere, in any app.
pub fn idle_ms() -> Option<u64> {
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGEventSourceSecondsSinceLastEventType(state: i32, kind: u32) -> f64;
    }
    /// `kCGEventSourceStateCombinedSessionState`.
    const THIS_SESSION: i32 = 0;
    /// `kCGAnyInputEventType`.
    const ANY_INPUT: u32 = u32::MAX;
    // SAFETY: takes two numbers and only reads a clock.
    let seconds = unsafe { CGEventSourceSecondsSinceLastEventType(THIS_SESSION, ANY_INPUT) };
    (seconds >= 0.).then_some((seconds * 1000.) as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_that_replaces_another_keeps_its_tags_and_its_date() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("flumen-details-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (old, new) = (dir.join("old"), dir.join("new"));
        std::fs::write(&old, "a").unwrap();
        std::fs::set_permissions(&old, std::fs::Permissions::from_mode(0o640)).unwrap();
        let tag = |args: &[&str], path: &Path| {
            let out = std::process::Command::new("/usr/bin/xattr")
                .args(args)
                .arg(path)
                .output()
                .unwrap();
            String::from_utf8(out.stdout).unwrap()
        };
        tag(&["-w", "com.apple.metadata:test", "red"], &old);
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&new, "b").unwrap();
        let made = |path: &Path| std::fs::metadata(path).unwrap().created().unwrap();
        assert_ne!(made(&old), made(&new));

        take_over_details(&old, &new).unwrap();
        assert_eq!(tag(&["-p", "com.apple.metadata:test"], &new).trim(), "red");
        assert_eq!(made(&old), made(&new));
        let mode = std::fs::metadata(&new).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o640);
        assert_eq!(std::fs::read(&new).unwrap(), b"b", "the bytes stay");

        std::fs::set_permissions(&old, std::fs::Permissions::from_mode(0o440)).unwrap();
        assert!(take_over_details(&old, &new).is_err(), "it is read-only");
        assert!(take_over_details(&dir.join("none"), &new).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_app_is_found_by_its_id() {
        let finder = apps_with_id("com.apple.finder");
        assert!(
            finder.contains(&PathBuf::from("/System/Library/CoreServices/Finder.app")),
            "{finder:?}"
        );
        assert!(apps_with_id("app.flumennote.no-such-app").is_empty());
    }

    #[test]
    fn a_program_stays_put_unless_it_is_gone_or_on_a_read_only_volume() {
        let own = std::env::current_exe().unwrap();
        assert!(stays_put(&own));
        assert!(!stays_put(&own.join("moved")));
        let root = std::env::temp_dir().join(format!("flumen-stays-{}", std::process::id()));
        let opened = root.join("AppTranslocation/0A1B/d/Flumen.app");
        std::fs::create_dir_all(&opened).unwrap();
        assert!(stays_put(&root) && !stays_put(&opened));
        let _ = std::fs::remove_dir_all(&root);
        // The system's own volume can't be written to.
        assert!(!stays_put(Path::new("/System/Library/CoreServices")));
    }

    #[test]
    fn a_name_in_two_parts_reads_as_the_typed_one() {
        assert_eq!(name_text(OsStr::new("cafe\u{301}.md")), "caf\u{e9}.md");
    }

    #[test]
    fn two_names_of_one_file_are_the_same_file() {
        let dir = std::env::temp_dir().join(format!("flumen-identity-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (one, two, other) = (dir.join("one"), dir.join("two"), dir.join("other"));
        std::fs::write(&one, "a").unwrap();
        std::fs::write(&other, "a").unwrap();
        std::fs::hard_link(&one, &two).unwrap();
        assert_eq!(file_identity(&one), file_identity(&two));
        assert_ne!(file_identity(&one), file_identity(&other));
        assert_eq!(file_identity(&dir.join("none")), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn each_token_is_64_hex_digits_of_its_own() {
        let (one, two) = (random_token(), random_token());
        assert_eq!(one.len(), 64);
        assert!(one.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_ne!(one, two);
    }
}
