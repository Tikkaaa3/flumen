//! What the rest of the app asks Windows for that needs no window: which file
//! a path names, its short name, a network drive, the user's `PATH`, random
//! bytes, and whether Windows is dark.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// The volume serial number and file index of the file at `path`, which
/// every name of one file shares. `None` when it can't be opened.
pub fn file_identity(path: &Path) -> Option<(u32, u64)> {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };
    let file = std::fs::File::open(path).ok()?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }.ok()?;
    let index = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
    Some((info.dwVolumeSerialNumber, index))
}

/// A file's name as text.
pub fn name_text(name: &OsStr) -> String {
    name.to_string_lossy().into_owned()
}

/// Whether a file whose name starts with a dot is hidden.
pub const DOT_FILES_HIDE: bool = false;

/// Nothing: a file that replaces another keeps only its own details here.
pub fn take_over_details(_old: &Path, _new: &Path) -> std::io::Result<()> {
    Ok(())
}

pub fn short_path(path: &Path) -> Option<String> {
    use windows::Win32::Storage::FileSystem::GetShortPathNameW;
    use windows::core::HSTRING;
    let wide = HSTRING::from(path.as_os_str());
    let mut buf = vec![0u16; 1024];
    // SAFETY: `wide` is NUL-terminated and `buf` is a writable buffer of
    // its stated length.
    let len = unsafe { GetShortPathNameW(&wide, Some(&mut buf)) } as usize;
    (len > 0 && len < buf.len()).then(|| String::from_utf16_lossy(&buf[..len]))
}

/// Whether drive `letter` is a network drive, as Windows' own table of
/// mapped drives says (no host is contacted).
pub fn remote_drive(letter: u8) -> bool {
    use windows::Win32::Storage::FileSystem::GetDriveTypeW;
    use windows::core::HSTRING;
    const DRIVE_REMOTE: u32 = 4;
    let root = HSTRING::from(format!("{}:\\", char::from(letter)));
    // SAFETY: `root` is a NUL-terminated wide string that lives across the call.
    unsafe { GetDriveTypeW(&root) == DRIVE_REMOTE }
}

/// `%VAR%` in a `PATH` entry, expanded from this process's environment.
fn expand(entry: &str) -> String {
    let mut out = String::new();
    let mut rest = entry;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        match after.find('%') {
            Some(end) => {
                let name = &after[..end];
                match std::env::var(name) {
                    Ok(value) if !name.is_empty() => out.push_str(&value),
                    _ => {
                        out.push('%');
                        out.push_str(name);
                        out.push('%');
                    }
                }
                rest = &after[end + 1..];
            }
            None => {
                out.push_str(&rest[start..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

/// The user's own `PATH`, as Windows keeps it for new terminals.
pub fn user_path() -> Vec<PathBuf> {
    let Ok(key) = windows_registry::CURRENT_USER.open("Environment") else {
        return Vec::new();
    };
    let Ok(raw) = key.get_string("Path") else {
        return Vec::new();
    };
    raw.split(';')
        .filter(|entry| !entry.trim().is_empty())
        .map(|entry| PathBuf::from(expand(entry.trim())))
        .collect()
}

/// A new random token: 32 random bytes from Windows' generator, as hex.
pub fn random_token() -> String {
    use std::hash::{BuildHasher, Hasher};
    use windows::Win32::Security::Cryptography::{
        BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom,
    };
    let mut bytes = [0u8; 32];
    // SAFETY: the buffer is 32 bytes long, and no algorithm handle is
    // needed with the system's preferred generator.
    let status = unsafe { BCryptGenRandom(None, &mut bytes, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
    if status.is_err() {
        // Still nothing another process could guess: the standard
        // library's hash keys come from the system's randomness too.
        for (ix, chunk) in bytes.chunks_mut(8).enumerate() {
            let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
            hasher.write_usize(ix);
            chunk.copy_from_slice(&hasher.finish().to_le_bytes());
        }
    }
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Whether Windows' own surfaces (the taskbar and notifications) are dark,
/// which can differ from the apps' setting. Light when Windows won't say.
pub fn windows_dark() -> bool {
    windows_registry::CURRENT_USER
        .open(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize")
        .and_then(|key| key.get_u32("SystemUsesLightTheme"))
        .is_ok_and(|light| light == 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_entries_expand_their_variables() {
        // SAFETY: tests in this module don't read this variable elsewhere.
        unsafe { std::env::set_var("FLUMEN_CONNECT_TEST_DIR", r"C:\Users\me") };
        assert_eq!(
            expand(r"%FLUMEN_CONNECT_TEST_DIR%\AppData\bin"),
            r"C:\Users\me\AppData\bin"
        );
        assert_eq!(expand("%NOT_SET_ANYWHERE_X%\\x"), "%NOT_SET_ANYWHERE_X%\\x");
        assert_eq!(expand("100%"), "100%");
    }
}
