//! The Google sign-in, kept in Windows Credential Manager under a name that
//! includes the data folder, so a test folder never touches another
//! folder's sign-in. The token is never written anywhere else.

use std::path::Path;

use windows::Win32::Foundation::FILETIME;
use windows::Win32::Security::Credentials::{
    CRED_FLAGS, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree,
    CredReadW, CredWriteW,
};
use windows::core::{PCWSTR, PWSTR};

/// The Credential Manager name for `data_dir`'s sign-in.
pub fn target(data_dir: &Path) -> String {
    format!("Flumen Google sign-in: {}", folder_text(data_dir))
}

fn folder_text(data_dir: &Path) -> String {
    let full = std::path::absolute(data_dir).unwrap_or_else(|_| data_dir.to_owned());
    let text = full.display().to_string();
    text.trim_end_matches(['\\', '/']).to_lowercase()
}

/// The names an older Focus kept `data_dir`'s sign-in under, before the
/// rename: its own name with this folder, and with the `Focus` folder the
/// app moved to `Flumen` (`Focus-dev` to `Flumen-dev`).
fn legacy_targets(data_dir: &Path) -> Vec<String> {
    let text = folder_text(data_dir);
    let mut folders = vec![text.clone()];
    for (new, old) in [("flumen", "focus"), ("flumen-dev", "focus-dev")] {
        if let Some(parent) = text.strip_suffix(new)
            && parent.ends_with(['\\', '/'])
        {
            folders.push(format!("{parent}{old}"));
        }
    }
    folders
        .into_iter()
        .map(|folder| format!("Focus Google sign-in: {folder}"))
        .collect()
}

/// Moves the sign-in an older Focus kept for this folder to `target`, the
/// first time the renamed app looks for it, so the rename doesn't sign the
/// person out. Nothing happens when `target` already holds one.
pub fn adopt_legacy(data_dir: &Path, target: &str) {
    if load(target).is_some() {
        return;
    }
    for old in legacy_targets(data_dir) {
        if let Some(secret) = load(&old) {
            if save(target, &secret).is_ok() {
                let _ = delete(&old);
            }
            return;
        }
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

pub fn save(target: &str, secret: &str) -> Result<(), String> {
    let mut name = wide(target);
    let mut user = wide("Google");
    let mut blob = secret.as_bytes().to_vec();
    let credential = CREDENTIALW {
        Flags: CRED_FLAGS(0),
        Type: CRED_TYPE_GENERIC,
        TargetName: PWSTR(name.as_mut_ptr()),
        Comment: PWSTR::null(),
        LastWritten: FILETIME::default(),
        CredentialBlobSize: blob.len() as u32,
        CredentialBlob: blob.as_mut_ptr(),
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        AttributeCount: 0,
        Attributes: std::ptr::null_mut(),
        TargetAlias: PWSTR::null(),
        UserName: PWSTR(user.as_mut_ptr()),
    };
    // SAFETY: every pointer in `credential` points into a buffer that lives
    // across the call.
    unsafe { CredWriteW(&credential, 0) }
        .map_err(|e| format!("Windows couldn\u{2019}t keep the sign-in: {}", e.message()))
}

pub fn load(target: &str) -> Option<String> {
    let name = wide(target);
    let mut found: *mut CREDENTIALW = std::ptr::null_mut();
    // SAFETY: `found` receives a buffer Windows allocates, read here and
    // freed with `CredFree`.
    unsafe {
        CredReadW(PCWSTR(name.as_ptr()), CRED_TYPE_GENERIC, None, &mut found).ok()?;
        let credential = &*found;
        let bytes = std::slice::from_raw_parts(
            credential.CredentialBlob,
            credential.CredentialBlobSize as usize,
        );
        let secret = String::from_utf8(bytes.to_vec()).ok();
        CredFree(found.cast());
        secret.filter(|s| !s.is_empty())
    }
}

/// Removes the sign-in. One that isn't there is removed already.
pub fn delete(target: &str) -> Result<(), String> {
    let name = wide(target);
    // SAFETY: the name lives across the call.
    match unsafe { CredDeleteW(PCWSTR(name.as_ptr()), CRED_TYPE_GENERIC, None) } {
        Ok(()) => Ok(()),
        Err(e) if e.code() == windows::Win32::Foundation::ERROR_NOT_FOUND.to_hresult() => Ok(()),
        Err(e) => Err(e.message()),
    }
}

/// Held by every test that uses Credential Manager. Calls to it from several
/// threads at once sometimes read a sign-in another thread just changed, so
/// these tests take turns. The app calls it from its calendar thread only.
#[cfg(test)]
pub(crate) static IN_CREDENTIAL_MANAGER: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sign_in_is_kept_per_data_folder_and_removed() {
        let _turn = IN_CREDENTIAL_MANAGER.lock();
        let dir =
            std::env::temp_dir().join(format!("flumen-credential-test-{}", std::process::id()));
        let other = dir.join("other");
        let (a, b) = (target(&dir), target(&other));
        assert_ne!(a, b);
        assert_eq!(
            target(&dir),
            target(Path::new(&format!("{}\\", dir.display())))
        );
        save(&a, "secret-a").unwrap();
        assert_eq!(load(&a).as_deref(), Some("secret-a"));
        assert_eq!(load(&b), None, "another folder has no sign-in");
        delete(&a).unwrap();
        assert_eq!(load(&a), None);
        delete(&a).unwrap();
    }

    #[test]
    fn a_sign_in_focus_kept_moves_to_the_flumen_name_once() {
        let _turn = IN_CREDENTIAL_MANAGER.lock();
        let root =
            std::env::temp_dir().join(format!("flumen-credential-legacy-{}", std::process::id()));
        let dir = root.join("Flumen");
        let new = target(&dir);
        let old = format!("Focus Google sign-in: {}", folder_text(&root.join("Focus")));
        assert!(legacy_targets(&dir).contains(&old));
        save(&old, "secret-old").unwrap();
        adopt_legacy(&dir, &new);
        assert_eq!(load(&new).as_deref(), Some("secret-old"));
        assert_eq!(load(&old), None, "the old name is removed");
        // A sign-in under the new name wins over one left under the old.
        save(&old, "stale").unwrap();
        adopt_legacy(&dir, &new);
        assert_eq!(load(&new).as_deref(), Some("secret-old"));
        delete(&old).unwrap();
        delete(&new).unwrap();
    }
}
