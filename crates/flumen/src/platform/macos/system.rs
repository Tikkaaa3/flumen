//! What the rest of the app asks macOS for that needs no window: which file
//! a path names, the user's `PATH`, and random bytes.

use std::path::{Path, PathBuf};

/// The device and inode of the file at `path`, which every name of one file
/// shares. `None` when it can't be read.
pub fn file_identity(path: &Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let info = std::fs::metadata(path).ok()?;
    Some((info.dev(), info.ino()))
}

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

/// A new random token: 32 random bytes from the system's generator, as hex.
pub fn random_token() -> String {
    flumen_calendar::google::oauth::random_bytes(32)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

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
