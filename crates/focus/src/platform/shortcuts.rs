//! Keeps Focus's Windows shortcuts (Desktop, Start Menu, Pinned Taskbar) in
//! sync with the selected Light/Dark theme by switching their icon index
//! between the embedded light icon (`focus.exe,0`, resource ID `1`) and dark
//! icon (`focus.exe,1`, resource ID `2`).
//!
//! Only existing `.lnk` files whose target resolves to the currently running
//! executable are touched, so dev/test builds never alter an installed Focus's
//! shortcuts and unrelated shortcuts are never modified.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use windows::Win32::Foundation::MAX_PATH;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoTaskMemFree, CoUninitialize, IPersistFile, STGM_READWRITE,
};
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_Programs, FOLDERID_RoamingAppData, IShellLinkW, KF_FLAG_DEFAULT,
    SHCNE_ASSOCCHANGED, SHCNE_UPDATEDIR, SHCNE_UPDATEITEM, SHCNF_FLUSH, SHCNF_IDLIST, SHCNF_PATHW,
    SHChangeNotify, SHGetKnownFolderPath, ShellLink,
};
use windows::core::{GUID, Interface, PCWSTR};

/// Requests that Focus's shortcuts be updated to match `dark` on a serialized
/// background worker so the UI thread never blocks on COM or disk I/O.
pub fn sync_app_icon_shortcuts(dark: bool) {
    let tx = worker();
    if let Ok(guard) = tx.lock() {
        let _ = guard.send(dark);
    }
}

fn worker() -> &'static Mutex<std::sync::mpsc::Sender<bool>> {
    static WORKER: OnceLock<Mutex<std::sync::mpsc::Sender<bool>>> = OnceLock::new();
    WORKER.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel::<bool>();
        let _ = std::thread::Builder::new()
            .name("focus-icon-sync".into())
            .spawn(move || {
                while let Ok(mut dark) = rx.recv() {
                    // Coalesce rapid Light/Dark toggles to the latest value.
                    while let Ok(newer) = rx.try_recv() {
                        dark = newer;
                    }
                    sync_shortcuts_blocking(dark);
                }
            });
        Mutex::new(tx)
    })
}

struct ComApartment {
    initialized: bool,
}

impl ComApartment {
    fn enter() -> Self {
        // SAFETY: initializes STA COM for this worker thread; balanced by
        // `CoUninitialize` in `Drop` when the call succeeded.
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        Self {
            initialized: hr.is_ok(),
        }
    }
}

impl Drop for ComApartment {
    fn drop(&mut self) {
        if self.initialized {
            // SAFETY: balances the matching `CoInitializeEx` on this thread.
            unsafe { CoUninitialize() };
        }
    }
}

fn sync_shortcuts_blocking(dark: bool) {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let clean_exe = strip_verbatim_prefix(&exe);
    let _com = ComApartment::enter();
    let mut updated_dirs = HashSet::new();
    let mut updated_any = false;
    for lnk in candidate_shortcuts() {
        if update_shortcut_with_retry(&lnk, &clean_exe, dark) {
            notify_shell_item_updated(&lnk);
            if let Some(parent) = lnk.parent() {
                updated_dirs.insert(parent.to_path_buf());
            }
            updated_any = true;
        }
    }
    if sync_pdf_progid_icon(&clean_exe, dark) {
        updated_any = true;
    }
    if updated_any {
        for dir in updated_dirs {
            notify_shell_dir_updated(&dir);
        }
        // Windows 11 Desktop (`SHELLDLL_DefView`) and Start Menu cache `.lnk`
        // icon indices across `SHCNE_UPDATEITEM`; `SHCNE_ASSOCCHANGED` flushes
        // that cache so repeated Light/Dark toggles visibly repaint every time.
        notify_shell_icons_changed();
    }
}

/// Retries briefly if OneDrive or Explorer holds a transient sharing lock on a
/// Desktop `.lnk` immediately after a previous toggle.
fn update_shortcut_with_retry(lnk: &Path, exe: &Path, dark: bool) -> bool {
    const ATTEMPTS: usize = 4;
    for attempt in 0..ATTEMPTS {
        match update_shortcut_icon(lnk, exe, dark) {
            Ok(changed) => return changed,
            Err(_) if attempt + 1 < ATTEMPTS => {
                std::thread::sleep(Duration::from_millis(120 * (attempt as u64 + 1)));
            }
            Err(_) => return false,
        }
    }
    false
}

/// Candidate `.lnk` files in the user's Desktop, Start Menu Programs, and
/// Pinned Taskbar folders. Each file is verified against `current_exe` before
/// any write.
fn candidate_shortcuts() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(desktop) = known_folder(&FOLDERID_Desktop) {
        dirs.push(desktop);
    }
    if let Some(programs) = known_folder(&FOLDERID_Programs) {
        dirs.push(programs);
    }
    if let Some(roaming) = known_folder(&FOLDERID_RoamingAppData) {
        let pinned = roaming
            .join("Microsoft")
            .join("Internet Explorer")
            .join("Quick Launch")
            .join("User Pinned");
        dirs.push(pinned.join("TaskBar"));
        dirs.push(pinned.join("StartMenu"));
    }

    let mut out = Vec::new();
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"))
            {
                out.push(path);
            }
        }
    }
    out
}

fn known_folder(id: &GUID) -> Option<PathBuf> {
    // SAFETY: `SHGetKnownFolderPath` allocates a NUL-terminated UTF-16 string
    // freed with `CoTaskMemFree`.
    unsafe {
        let raw = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let result = raw.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(raw.0.cast()));
        result
    }
}

/// Updates `lnk_path`'s icon index to `1` (dark) or `0` (light) when the
/// shortcut targets `exe_path`. Returns `Ok(true)` if the shortcut was saved,
/// `Ok(false)` if it points elsewhere or already had the desired icon.
fn update_shortcut_icon(
    lnk_path: &Path,
    exe_path: &Path,
    dark: bool,
) -> windows::core::Result<bool> {
    let lnk_wide = wide(lnk_path);
    let desired_index: i32 = if dark { 1 } else { 0 };
    let exe_clean = strip_verbatim_prefix(exe_path);

    // SAFETY: STA COM is initialized by the caller; buffers are owned and
    // NUL-terminated before crossing FFI.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        let persist: IPersistFile = link.cast()?;
        persist.Load(PCWSTR(lnk_wide.as_ptr()), STGM_READWRITE)?;

        let mut target_buf = vec![0u16; MAX_PATH as usize * 4];
        link.GetPath(&mut target_buf, std::ptr::null_mut(), 0)?;
        let target = PathBuf::from(from_wide_z(&target_buf));
        if !same_path(&target, &exe_clean) {
            return Ok(false);
        }

        let mut icon_buf = vec![0u16; MAX_PATH as usize * 4];
        let mut current_index: i32 = 0;
        let _ = link.GetIconLocation(&mut icon_buf, &mut current_index);
        let current_icon = from_wide_z(&icon_buf);

        let already_matches = if current_icon.is_empty() {
            current_index == 0 && desired_index == 0
        } else {
            current_index == desired_index && same_path(Path::new(&current_icon), &exe_clean)
        };
        if already_matches {
            return Ok(false);
        }

        let exe_wide = wide(&exe_clean);
        link.SetIconLocation(PCWSTR(exe_wide.as_ptr()), desired_index)?;
        persist.Save(PCWSTR(lnk_wide.as_ptr()), true)?;
        Ok(true)
    }
}

fn notify_shell_item_updated(path: &Path) {
    let path_wide = wide(path);
    // SAFETY: `path_wide` is NUL-terminated UTF-16 and lives for the call.
    unsafe {
        SHChangeNotify(
            SHCNE_UPDATEITEM,
            SHCNF_PATHW | SHCNF_FLUSH,
            Some(path_wide.as_ptr().cast()),
            None,
        );
    }
}

fn notify_shell_dir_updated(dir: &Path) {
    let dir_wide = wide(dir);
    // SAFETY: `dir_wide` is NUL-terminated UTF-16 and lives for the call.
    unsafe {
        SHChangeNotify(
            SHCNE_UPDATEDIR,
            SHCNF_PATHW | SHCNF_FLUSH,
            Some(dir_wide.as_ptr().cast()),
            None,
        );
    }
}

fn notify_shell_icons_changed() {
    // SAFETY: `SHCNE_ASSOCCHANGED` with `SHCNF_IDLIST` takes null item pointers
    // and instructs Explorer to refresh cached shell/shortcut icons.
    unsafe {
        SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST | SHCNF_FLUSH, None, None);
    }
}

/// Keeps the per-user `.pdf` Open-with DefaultIcon in sync when Focus's
/// installer registered `HKCU\Software\Classes\Focus.PDF\DefaultIcon` for this
/// exact executable. Returns `true` if the value changed.
fn sync_pdf_progid_icon(exe_path: &Path, dark: bool) -> bool {
    let Ok(key) = windows_registry::CURRENT_USER
        .options()
        .read()
        .write()
        .open(r"Software\Classes\Focus.PDF\DefaultIcon")
    else {
        return false;
    };
    let Ok(current) = key.get_string("") else {
        return false;
    };
    let (current_exe, _) = current
        .rsplit_once(',')
        .unwrap_or((current.as_str(), "0"));
    if !same_path(Path::new(current_exe.trim_matches('"')), exe_path) {
        return false;
    }
    let desired = format!("{},{}", exe_path.display(), if dark { 1 } else { 0 });
    if !current.eq_ignore_ascii_case(&desired) {
        return key.set_string("", &desired).is_ok();
    }
    false
}

fn strip_verbatim_prefix(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(stripped) = text.strip_prefix(r"\\?\") {
        PathBuf::from(stripped)
    } else {
        path.to_path_buf()
    }
}

fn same_path(a: &Path, b: &Path) -> bool {
    if a.as_os_str().is_empty() || b.as_os_str().is_empty() {
        return false;
    }
    let norm = |p: &Path| {
        let resolved = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        strip_verbatim_prefix(&resolved)
            .to_string_lossy()
            .to_ascii_lowercase()
    };
    norm(a) == norm(b)
}

fn wide(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

fn from_wide_z(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn create_test_shortcut(lnk: &Path, target: &Path) {
        let target_wide = wide(target);
        let lnk_wide = wide(lnk);
        unsafe {
            let link: IShellLinkW =
                CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
            link.SetPath(PCWSTR(target_wide.as_ptr())).unwrap();
            let persist: IPersistFile = link.cast().unwrap();
            persist.Save(PCWSTR(lnk_wide.as_ptr()), true).unwrap();
        }
    }

    fn read_shortcut_icon(lnk: &Path) -> (String, i32) {
        let lnk_wide = wide(lnk);
        unsafe {
            let link: IShellLinkW =
                CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
            let persist: IPersistFile = link.cast().unwrap();
            persist
                .Load(PCWSTR(lnk_wide.as_ptr()), STGM_READWRITE)
                .unwrap();
            let mut icon_buf = vec![0u16; MAX_PATH as usize * 4];
            let mut index = 0;
            link.GetIconLocation(&mut icon_buf, &mut index).unwrap();
            (from_wide_z(&icon_buf), index)
        }
    }

    #[test]
    fn updates_only_matching_shortcuts_and_switches_between_light_and_dark_indices() {
        let _com = ComApartment::enter();
        let dir = std::env::temp_dir().join(format!("focus-shortcut-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let exe_a = dir.join("focus.exe");
        let exe_b = dir.join("other.exe");
        std::fs::write(&exe_a, b"stub").unwrap();
        std::fs::write(&exe_b, b"stub").unwrap();

        let lnk = dir.join("Focus.lnk");
        create_test_shortcut(&lnk, &exe_a);

        // Unrelated executable must never modify this shortcut.
        assert!(!update_shortcut_icon(&lnk, &exe_b, true).unwrap());
        assert_eq!(read_shortcut_icon(&lnk), (String::new(), 0));

        // Default (",0") already matches Light mode — no unnecessary write.
        assert!(!update_shortcut_icon(&lnk, &exe_a, false).unwrap());

        // Switching to Dark updates the icon index to 1.
        assert!(update_shortcut_icon(&lnk, &exe_a, true).unwrap());
        let (path, idx) = read_shortcut_icon(&lnk);
        assert!(same_path(Path::new(&path), &exe_a));
        assert_eq!(idx, 1);

        // Idempotent when already Dark.
        assert!(!update_shortcut_icon(&lnk, &exe_a, true).unwrap());

        // Switching back to Light updates the icon index to 0.
        assert!(update_shortcut_icon(&lnk, &exe_a, false).unwrap());
        let (path, idx) = read_shortcut_icon(&lnk);
        assert!(same_path(Path::new(&path), &exe_a));
        assert_eq!(idx, 0);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
