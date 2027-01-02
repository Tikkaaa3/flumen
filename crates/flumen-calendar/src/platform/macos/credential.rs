//! The Google sign-in, kept in the person's keychain under a name that
//! includes the data folder, so a test folder never touches another folder's
//! sign-in. The token is never written anywhere else.
//!
//! macOS gives an item only to the build that saved it, because Flumen isn't
//! signed with an Apple account. For any other build it would ask for the
//! keychain's password, so it is never let ask here: a build that can't read
//! the sign-in has none, and the next sign-in, or signing out, removes the
//! old item.
#![allow(
    deprecated,
    reason = "the newer keychain takes only apps signed with an Apple account"
)]

use std::ffi::c_void;
use std::path::Path;
use std::ptr::{NonNull, null_mut};
use std::sync::Mutex;

use objc2_core_foundation::CFRetained;
use objc2_security::{
    SecCopyErrorMessageString, SecKeychain, SecKeychainItem, errSecItemNotFound,
    kSecUnlockStateStatus,
};

/// macOS's answer to a call: 0, or what went wrong.
type OSStatus = i32;

/// What the Keychain Access app shows as the item's account.
const ACCOUNT: &str = "Google";

const LOCKED: &str = "macOS couldn\u{2019}t keep the sign-in, because your keychain is locked. \
    Unlock it in the Keychain Access app, then sign in again.";

/// The keychain item's name for `data_dir`'s sign-in.
pub fn target(data_dir: &Path) -> String {
    let full = std::fs::canonicalize(data_dir)
        .or_else(|_| std::path::absolute(data_dir))
        .unwrap_or_else(|_| data_dir.to_owned());
    format!("Flumen Google sign-in: {}", full.display())
}

/// There was never an older app on a Mac to take a sign-in over from.
pub fn adopt_legacy(_data_dir: &Path, _target: &str) {}

/// The name and the secret of the last sign-in read. Locked while the
/// keychain is used, since whether macOS may ask holds for the whole app.
static LAST: Mutex<Option<(String, String)>> = Mutex::new(None);

/// Uses the keychain without letting macOS ask for a password.
fn quietly<T>(
    f: impl FnOnce(&SecKeychain, &mut Option<(String, String)>) -> Result<T, OSStatus>,
) -> Result<T, OSStatus> {
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let mut asks = 1;
    // SAFETY: `asks` outlives the call.
    unsafe {
        ok(SecKeychain::user_interaction_allowed(NonNull::from(
            &mut asks,
        )))?;
        ok(SecKeychain::set_user_interaction_allowed(false))?;
    }
    let result = keychain().and_then(|keychain| f(&keychain, &mut last));
    // SAFETY: a plain value.
    unsafe { SecKeychain::set_user_interaction_allowed(asks != 0) };
    result
}

fn ok(status: OSStatus) -> Result<(), OSStatus> {
    if status == 0 { Ok(()) } else { Err(status) }
}

/// The keychain new passwords go to, which is the login one.
#[cfg(not(test))]
fn keychain() -> Result<CFRetained<SecKeychain>, OSStatus> {
    let mut found = null_mut();
    // SAFETY: `found` receives a reference of our own.
    unsafe {
        ok(SecKeychain::copy_default(NonNull::from(&mut found)))?;
        NonNull::new(found)
            .map(|k| CFRetained::from_raw(k))
            .ok_or(objc2_security::errSecNoDefaultKeychain)
    }
}

#[cfg(test)]
use tests::keychain;

fn is_locked(keychain: &SecKeychain) -> bool {
    let mut status = 0;
    // SAFETY: `status` outlives the call.
    let asked = unsafe { SecKeychain::status(Some(keychain), NonNull::from(&mut status)) };
    asked == 0 && status & kSecUnlockStateStatus == 0
}

/// Finds `target`'s item, and reads its secret into `secret` if asked to,
/// which only the build that saved it can.
fn find(
    keychain: &SecKeychain,
    target: &str,
    secret: Option<&mut Vec<u8>>,
) -> Result<CFRetained<SecKeychainItem>, OSStatus> {
    let (mut len, mut data, mut item) = (0u32, null_mut::<c_void>(), null_mut());
    let (len_out, data_out) = match secret {
        Some(_) => (&raw mut len, &raw mut data),
        None => (null_mut(), null_mut()),
    };
    // SAFETY: the names and their lengths go together, and each place for an
    // answer outlives the call. macOS allocates `data`, which is copied and
    // given back, and `item` is a reference of our own.
    unsafe {
        ok(SecKeychain::find_generic_password(
            Some(keychain),
            target.len() as u32,
            target.as_ptr().cast(),
            ACCOUNT.len() as u32,
            ACCOUNT.as_ptr().cast(),
            len_out,
            data_out,
            &mut item,
        ))?;
        if let Some(secret) = secret
            && !data.is_null()
        {
            secret.extend_from_slice(std::slice::from_raw_parts(data.cast(), len as usize));
            SecKeychainItem::free_content(null_mut(), data);
        }
        NonNull::new(item)
            .map(|i| CFRetained::from_raw(i))
            .ok_or(errSecItemNotFound)
    }
}

/// Removes `target`'s item, whichever build saved it. `SecItemDelete` would
/// refuse another build's.
fn remove(keychain: &SecKeychain, target: &str) -> Result<(), OSStatus> {
    match find(keychain, target, None) {
        // SAFETY: the item is in the keychain.
        Ok(item) => ok(unsafe { item.delete() }),
        Err(status) if status == errSecItemNotFound => Ok(()),
        Err(status) => Err(status),
    }
}

/// What macOS says about `status`.
fn message(status: OSStatus) -> String {
    // SAFETY: the second argument is unused and must be null.
    unsafe { SecCopyErrorMessageString(status, null_mut()) }
        .map_or_else(|| format!("error {status}"), |text| text.to_string())
}

pub fn save(target: &str, secret: &str) -> Result<(), String> {
    let saved = quietly(|keychain, _| {
        if is_locked(keychain) {
            return Ok(false);
        }
        // Another build's item can't be changed so that this one reads it.
        remove(keychain, target)?;
        // SAFETY: each text and its length go together.
        ok(unsafe {
            SecKeychain::add_generic_password(
                Some(keychain),
                target.len() as u32,
                target.as_ptr().cast(),
                ACCOUNT.len() as u32,
                ACCOUNT.as_ptr().cast(),
                secret.len() as u32,
                NonNull::from(secret.as_bytes()).cast(),
                null_mut(),
            )
        })?;
        Ok(true)
    });
    match saved {
        Ok(true) => Ok(()),
        Ok(false) => Err(LOCKED.into()),
        Err(status) => Err(format!(
            "macOS couldn\u{2019}t keep the sign-in: {}",
            message(status)
        )),
    }
}

pub fn load(target: &str) -> Option<String> {
    quietly(|keychain, last| {
        let mut secret = vec![];
        let read = find(keychain, target, Some(&mut secret));
        // A keychain can lock itself after a while. The sign-in is still
        // there then, so a running Flumen goes on with what it read.
        let locked = matches!(read, Err(status) if status != errSecItemNotFound)
            && is_locked(keychain)
            && last.as_ref().is_some_and(|(name, _)| name == target);
        if !locked {
            *last = read
                .ok()
                .and_then(|_| String::from_utf8(secret).ok())
                .filter(|secret| !secret.is_empty())
                .map(|secret| (target.to_owned(), secret));
        }
        Ok(last.as_ref().map(|(_, secret)| secret.clone()))
    })
    .ok()
    .flatten()
}

/// Removes the sign-in. One that isn't there is removed already.
pub fn delete(target: &str) -> Result<(), String> {
    quietly(|keychain, last| {
        *last = None;
        remove(keychain, target)
    })
    .map_err(message)
}

/// Held by every test that changes the keychain, as on Windows.
#[cfg(test)]
pub(crate) static IN_CREDENTIAL_MANAGER: Mutex<()> = Mutex::new(());

#[cfg(test)]
pub(crate) mod tests {
    use std::ffi::{CString, OsStr};
    use std::os::unix::ffi::OsStrExt;
    use std::path::PathBuf;
    use std::process::Command;
    use std::sync::OnceLock;

    use super::*;

    const PASSWORD: &str = "test";

    /// Runs macOS's keychain tool with a home folder of its own, so the
    /// person's list of keychains stays as it is.
    fn security(home: &Path, args: &[&OsStr]) {
        let done = Command::new("/usr/bin/security")
            .args(args)
            .env_clear()
            .env("HOME", home)
            .env("CFFIXED_USER_HOME", home)
            .output()
            .unwrap();
        assert!(done.status.success(), "{done:?}");
    }

    /// A keychain file of the tests' own. No test uses the person's.
    fn file() -> &'static PathBuf {
        static FILE: OnceLock<PathBuf> = OnceLock::new();
        FILE.get_or_init(|| {
            let home = tempfile::tempdir().unwrap().keep();
            let file = home.join("tests.keychain-db");
            security(
                &home,
                &[
                    "create-keychain".as_ref(),
                    "-p".as_ref(),
                    PASSWORD.as_ref(),
                    file.as_ref(),
                ],
            );
            // It never locks by itself, since this tool would then ask for
            // the password in a window.
            security(&home, &["set-keychain-settings".as_ref(), file.as_ref()]);
            file
        })
    }

    pub(super) fn keychain() -> Result<CFRetained<SecKeychain>, OSStatus> {
        let path = CString::new(file().as_os_str().as_bytes()).unwrap();
        let mut found = null_mut();
        // SAFETY: `path` ends with a zero and outlives the call, and `found`
        // receives a reference of our own.
        unsafe {
            ok(SecKeychain::open(
                NonNull::new(path.as_ptr().cast_mut()).unwrap(),
                NonNull::from(&mut found),
            ))?;
            Ok(CFRetained::from_raw(NonNull::new(found).unwrap()))
        }
    }

    fn unlock() {
        // SAFETY: the password and its length go together.
        quietly(|keychain, _| {
            ok(unsafe {
                SecKeychain::unlock(
                    Some(keychain),
                    PASSWORD.len() as u32,
                    PASSWORD.as_ptr().cast(),
                    true,
                )
            })
        })
        .unwrap();
    }

    /// Keeps a sign-in as another build of Flumen would: in an item this
    /// program can't read.
    pub(crate) fn save_as_another_build(target: &str, secret: &str) {
        // The tool would ask in a window if a failed test left it locked.
        unlock();
        quietly(|keychain, _| remove(keychain, target)).unwrap();
        let file = file();
        security(
            file.parent().unwrap(),
            &[
                "add-generic-password".as_ref(),
                "-s".as_ref(),
                target.as_ref(),
                "-a".as_ref(),
                ACCOUNT.as_ref(),
                "-w".as_ref(),
                secret.as_ref(),
                file.as_ref(),
            ],
        );
    }

    pub(crate) fn is_there(target: &str) -> bool {
        quietly(|keychain, _| Ok(find(keychain, target, None).is_ok())).unwrap()
    }

    #[test]
    fn a_sign_in_is_kept_per_data_folder_and_removed() {
        let _turn = IN_CREDENTIAL_MANAGER.lock();
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("N\u{f6}tes \u{1f4d3}");
        let other = dir.join("other");
        std::fs::create_dir_all(&other).unwrap();
        let (a, b) = (target(&dir), target(&other));
        assert_ne!(a, b);
        let link = root.path().join("link");
        std::os::unix::fs::symlink(&dir, &link).unwrap();
        for same in [dir.join(""), dir.join("other/.."), link] {
            assert_eq!(target(&same), a, "the same folder by another path");
        }

        assert_eq!(load(&a), None);
        save(&a, "secret-a").unwrap();
        assert_eq!(load(&a).as_deref(), Some("secret-a"));
        assert_eq!(load(&b), None, "another folder has no sign-in");
        save(&a, "secret-b").unwrap();
        assert_eq!(load(&a).as_deref(), Some("secret-b"), "a new sign-in wins");
        delete(&a).unwrap();
        assert_eq!(load(&a), None);
        delete(&a).unwrap();
    }

    #[test]
    fn another_build_s_sign_in_cant_be_read_but_is_replaced_or_removed() {
        let _turn = IN_CREDENTIAL_MANAGER.lock();
        let dir = tempfile::tempdir().unwrap();
        let name = target(dir.path());
        save(&name, "mine").unwrap();
        assert_eq!(load(&name).as_deref(), Some("mine"));

        save_as_another_build(&name, "theirs");
        assert_eq!(load(&name), None, "the last one read isn't used instead");
        assert!(is_there(&name), "reading it doesn't remove it");
        save(&name, "mine again").unwrap();
        assert_eq!(load(&name).as_deref(), Some("mine again"));

        save_as_another_build(&name, "theirs");
        delete(&name).unwrap();
        assert!(!is_there(&name), "signing out leaves nothing behind");
    }

    #[test]
    fn a_keychain_that_locks_keeps_a_running_flumen_signed_in() {
        let _turn = IN_CREDENTIAL_MANAGER.lock();
        let dir = tempfile::tempdir().unwrap();
        let (name, other) = (target(dir.path()), format!("{} 2", target(dir.path())));
        save(&name, "mine").unwrap();
        save(&other, "other").unwrap();
        assert_eq!(load(&name).as_deref(), Some("mine"));

        // SAFETY: the keychain is open.
        let lock = || quietly(|keychain, _| ok(unsafe { SecKeychain::lock(Some(keychain)) }));
        lock().unwrap();
        assert_eq!(load(&name).as_deref(), Some("mine"));
        assert_eq!(save(&name, "new"), Err(LOCKED.into()));
        assert!(is_there(&name), "the sign-in before it stays");
        assert_eq!(load(&other), None, "another folder's isn't used instead");

        unlock();
        assert_eq!(load(&name).as_deref(), Some("mine"));
        lock().unwrap();
        delete(&name).unwrap();
        assert!(!is_there(&name), "signing out works while it is locked");
        assert_eq!(*LAST.lock().unwrap(), None, "and nothing is remembered");
        assert_eq!(load(&name), None);
        unlock();
        delete(&other).unwrap();
    }

    #[test]
    fn macos_may_ask_again_after_the_keychain_was_used() {
        let asks = || {
            let mut asks = 0;
            // SAFETY: `asks` outlives the call.
            unsafe { SecKeychain::user_interaction_allowed(NonNull::from(&mut asks)) };
            asks != 0
        };
        let _turn = IN_CREDENTIAL_MANAGER.lock();
        let inside = quietly(|_, _| Ok(asks())).unwrap();
        let _last = LAST.lock();
        assert!(!inside);
        assert!(asks(), "the rest of the app keeps macOS's own setting");
    }
}
