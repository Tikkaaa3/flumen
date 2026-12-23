//! The `flumen` command's folder on the per-user PATH
//! (`HKCU\Environment\Path`). Setup never adds it; the installed app does,
//! when the user connects an AI app that uses the command, and uninstall
//! takes it off again (`installer/flumen.iss`). The rules are the
//! installer's: an entry matches without case, quotes, or a trailing
//! backslash; every other entry and its order stay; a `REG_EXPAND_SZ` Path,
//! or a new one, is written as `REG_EXPAND_SZ`, so `%USERPROFILE%\...`
//! entries keep working, and a plain `REG_SZ` one stays plain; a Path that
//! isn't text is left alone. An entry written with variables
//! (`%LOCALAPPDATA%\Programs\Flumen\bin`) counts as the folder: variables
//! are expanded only to compare, never in what is written. One read and
//! write runs at a time, so two Connect clicks add the folder once.
//!
//! Only the installer's build, started without `--data-dir` and not under a
//! replay ([`allow`]), from its install folder with `bin\flumen.exe` and its
//! uninstaller beside it, ever writes. A dev build or a check never does.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// Whether this run may change the user's PATH, as `main` decides it.
static ALLOWED: AtomicBool = AtomicBool::new(false);

/// Lets this run add the command's folder to PATH: only the installer's
/// build on the person's own data folder, not under a replay.
pub fn allow(allowed: bool) {
    ALLOWED.store(allowed, Ordering::Relaxed);
}

/// The user Path value as the registry holds it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum PathValue {
    /// There is no user Path yet.
    Missing,
    /// A `REG_SZ` Path.
    Plain(String),
    /// A `REG_EXPAND_SZ` Path.
    Expand(String),
    /// A Path of another type, which can't be read back as text.
    NotText,
}

/// `text` with each `%NAME%` that `lookup` knows put in its place, as
/// Windows reads a `REG_EXPAND_SZ` entry; a name it doesn't know, or a
/// lone `%`, stays as written. Only to compare entries: what is written
/// back keeps its variables.
fn expanded(text: &str, lookup: &dyn Fn(&str) -> Option<String>) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        match after.find('%') {
            Some(end) if end > 0 => match lookup(&after[..end]) {
                Some(value) => {
                    out.push_str(&value);
                    rest = &after[end + 1..];
                }
                None => {
                    out.push('%');
                    rest = after;
                }
            },
            _ => {
                out.push('%');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// The environment's own variables, as `expanded` looks them up.
fn environment(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

/// Whether one PATH entry names `dir`: without case, surrounding quotes,
/// spaces, or a trailing backslash (a drive root keeps its own).
fn names(entry: &str, dir: &str) -> bool {
    fn bare(text: &str) -> String {
        let text = text.trim();
        let text = match text.len() >= 2 && text.starts_with('"') && text.ends_with('"') {
            true => &text[1..text.len() - 1],
            false => text,
        };
        let text = match text.ends_with('\\') && !text.ends_with(":\\") {
            true => &text[..text.len() - 1],
            false => text,
        };
        text.to_lowercase()
    }
    let entry = bare(entry);
    !entry.is_empty() && entry == bare(dir)
}

/// The Path value to write so it holds `dir`, or `None` when it is there
/// already, also written with variables (`%LOCALAPPDATA%\...`, read
/// through `lookup`), or the Path isn't text, which is left alone.
pub fn with_entry(
    value: &PathValue,
    dir: &str,
    lookup: &dyn Fn(&str) -> Option<String>,
) -> Option<PathValue> {
    let add = |paths: &str| -> Option<String> {
        if paths
            .split(';')
            .any(|entry| names(entry, dir) || names(&expanded(entry, lookup), dir))
        {
            return None;
        }
        let mut out = paths.to_owned();
        if !out.is_empty() && !out.ends_with(';') {
            out.push(';');
        }
        out.push_str(dir);
        Some(out)
    };
    match value {
        PathValue::Missing => Some(PathValue::Expand(dir.to_owned())),
        PathValue::Plain(paths) => add(paths).map(PathValue::Plain),
        PathValue::Expand(paths) => add(paths).map(PathValue::Expand),
        PathValue::NotText => None,
    }
}

/// The command's folder for the program `exe`, when `exe` runs from an
/// install: `bin\flumen.exe` and setup's uninstaller sit beside it.
fn install_command_dir(exe: &Path) -> Option<PathBuf> {
    let dir = exe.parent()?;
    let bin = dir.join("bin");
    (bin.join("flumen.exe").is_file() && dir.join("unins000.exe").is_file()).then_some(bin)
}

/// The registry's "file not found", for a value that isn't there.
const NOT_FOUND: i32 = 0x8007_0002_u32 as i32;

const ENVIRONMENT: &str = "Environment";
const PATH: &str = "Path";

/// Adds the command's folder to the user PATH when this run may, on a
/// thread of its own, and tells running programs the environment changed
/// so new terminals find it. Does nothing in any other build or run, and
/// when the folder is on PATH already.
pub fn add_command_folder() {
    if !ALLOWED.load(Ordering::Relaxed) {
        return;
    }
    let Some(dir) = std::env::current_exe()
        .ok()
        .as_deref()
        .and_then(install_command_dir)
    else {
        return;
    };
    std::thread::spawn(move || {
        if let Err(why) = add(&dir.to_string_lossy()) {
            eprintln!("flumen: couldn't add the flumen command to PATH: {why}");
        }
    });
}

/// Where the user Path is read and written: the registry, or a pretended
/// one in tests.
trait PathStore {
    fn read(&self) -> windows::core::Result<PathValue>;
    /// Writes `value`, a `Plain` or `Expand` one.
    fn write(&self, value: &PathValue) -> windows::core::Result<()>;
}

/// The user Path in `HKCU\Environment`.
struct Registry(windows_registry::Key);

impl PathStore for Registry {
    fn read(&self) -> windows::core::Result<PathValue> {
        use windows_registry::Type;
        Ok(match self.0.get_type(PATH) {
            Ok(Type::String) => PathValue::Plain(self.0.get_string(PATH)?),
            Ok(Type::ExpandString) => PathValue::Expand(self.0.get_string(PATH)?),
            Ok(_) => PathValue::NotText,
            Err(err) if err.code().0 == NOT_FOUND => PathValue::Missing,
            Err(err) => return Err(err),
        })
    }

    fn write(&self, value: &PathValue) -> windows::core::Result<()> {
        match value {
            PathValue::Plain(paths) => self.0.set_string(PATH, paths),
            PathValue::Expand(paths) => self.0.set_expand_string(PATH, paths),
            PathValue::Missing | PathValue::NotText => Ok(()),
        }
    }
}

/// One read and write of the Path at a time, so two Connect clicks close
/// together add the folder once.
static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Adds `dir` to the Path `store` holds, unless it is there already:
/// whether it wrote.
fn add_to(
    store: &dyn PathStore,
    dir: &str,
    lookup: &dyn Fn(&str) -> Option<String>,
) -> windows::core::Result<bool> {
    let _one = ONE_AT_A_TIME
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(value) = with_entry(&store.read()?, dir, lookup) else {
        return Ok(false);
    };
    store.write(&value)?;
    Ok(true)
}

fn add(dir: &str) -> windows::core::Result<()> {
    use windows_registry::CURRENT_USER;
    let key = CURRENT_USER
        .options()
        .read()
        .write()
        .create()
        .open(ENVIRONMENT)?;
    if add_to(&Registry(key), dir, &environment)? {
        broadcast_environment();
    }
    Ok(())
}

/// Tells every top-level window the environment changed, as setup's
/// `ChangesEnvironment` does, so Explorer and new terminals read the PATH
/// again. A hung window is skipped.
fn broadcast_environment() {
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        HWND_BROADCAST, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_SETTINGCHANGE,
    };
    let area: Vec<u16> = ENVIRONMENT.encode_utf16().chain([0]).collect();
    // SAFETY: `area` is a NUL-terminated wide string that outlives the call,
    // which only reads it.
    unsafe {
        SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            WPARAM(0),
            LPARAM(area.as_ptr() as isize),
            SMTO_ABORTIFHUNG,
            5_000,
            None,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIR: &str = r"C:\Users\me\AppData\Local\Programs\Flumen\bin";

    /// No variable is known: entries compare as written.
    fn none(_: &str) -> Option<String> {
        None
    }

    /// A pretended environment.
    fn me(name: &str) -> Option<String> {
        match name.to_ascii_uppercase().as_str() {
            "LOCALAPPDATA" => Some(r"C:\Users\me\AppData\Local".into()),
            "USERPROFILE" => Some(r"C:\Users\me".into()),
            _ => None,
        }
    }

    fn with_entry(value: &PathValue, dir: &str) -> Option<PathValue> {
        super::with_entry(value, dir, &none)
    }

    #[test]
    fn an_entry_written_with_variables_counts_and_stays_as_written() {
        for spelled in [
            r"%LOCALAPPDATA%\Programs\Flumen\bin",
            r"%localappdata%\programs\flumen\bin\",
            r#""%USERPROFILE%\AppData\Local\Programs\Flumen\bin""#,
        ] {
            let paths = format!(r"%USERPROFILE%\.cargo\bin;{spelled}");
            assert_eq!(
                super::with_entry(&PathValue::Expand(paths.clone()), DIR, &me),
                None,
                "{paths}"
            );
        }
        // A variable nothing knows, or a lone %, stays as written and
        // matches nothing else; the value written keeps its variables.
        let paths = r"%NOWHERE%\bin;C:\100%;%USERPROFILE%\.cargo\bin";
        assert_eq!(
            super::with_entry(&PathValue::Expand(paths.into()), DIR, &me),
            Some(PathValue::Expand(format!("{paths};{DIR}")))
        );
        assert_eq!(
            expanded(r"%NOWHERE%\x;50%%;%%", &me),
            r"%NOWHERE%\x;50%%;%%"
        );
        assert_eq!(
            expanded(r"%USERPROFILE%\a;%LocalAppData%", &me),
            r"C:\Users\me\a;C:\Users\me\AppData\Local"
        );
    }

    /// A pretended registry Path, slow to read, that counts its writes.
    struct Pretended {
        value: std::sync::Mutex<PathValue>,
        writes: std::sync::atomic::AtomicUsize,
    }

    impl PathStore for Pretended {
        fn read(&self) -> windows::core::Result<PathValue> {
            let value = self.value.lock().unwrap().clone();
            std::thread::sleep(std::time::Duration::from_millis(30));
            Ok(value)
        }

        fn write(&self, value: &PathValue) -> windows::core::Result<()> {
            self.writes.fetch_add(1, Ordering::SeqCst);
            *self.value.lock().unwrap() = value.clone();
            Ok(())
        }
    }

    #[test]
    fn two_connects_close_together_add_the_folder_once() {
        let store = std::sync::Arc::new(Pretended {
            value: std::sync::Mutex::new(PathValue::Expand(r"C:\Tools".into())),
            writes: Default::default(),
        });
        let runs: Vec<_> = (0..4)
            .map(|_| {
                let store = store.clone();
                std::thread::spawn(move || add_to(&*store, DIR, &none).unwrap())
            })
            .collect();
        let wrote: Vec<bool> = runs.into_iter().map(|run| run.join().unwrap()).collect();
        assert_eq!(wrote.iter().filter(|w| **w).count(), 1, "{wrote:?}");
        assert_eq!(store.writes.load(Ordering::SeqCst), 1);
        assert_eq!(
            *store.value.lock().unwrap(),
            PathValue::Expand(format!(r"C:\Tools;{DIR}"))
        );
    }

    #[test]
    fn the_folder_goes_last_and_every_other_entry_stays_in_order() {
        let before = PathValue::Expand(r"%USERPROFILE%\.cargo\bin;C:\Tools".into());
        assert_eq!(
            with_entry(&before, DIR),
            Some(PathValue::Expand(format!(
                r"%USERPROFILE%\.cargo\bin;C:\Tools;{DIR}"
            )))
        );
        // A trailing separator isn't doubled.
        assert_eq!(
            with_entry(&PathValue::Expand(r"C:\Tools;".into()), DIR),
            Some(PathValue::Expand(format!(r"C:\Tools;{DIR}")))
        );
        // An empty Path holds just the folder.
        assert_eq!(
            with_entry(&PathValue::Expand(String::new()), DIR),
            Some(PathValue::Expand(DIR.into()))
        );
    }

    #[test]
    fn a_folder_already_there_in_any_spelling_is_left_alone() {
        for spelled in [
            DIR.to_owned(),
            DIR.to_uppercase(),
            format!("\"{DIR}\""),
            format!(r"{DIR}\"),
            format!("  \"{}\\\"  ", DIR.to_lowercase()),
        ] {
            let paths = format!(r"C:\Tools;{spelled};D:\x");
            assert_eq!(
                with_entry(&PathValue::Expand(paths.clone()), DIR),
                None,
                "{paths}"
            );
            assert_eq!(with_entry(&PathValue::Plain(paths.clone()), DIR), None);
        }
        // A folder below it, or one only starting like it, is another one.
        assert!(with_entry(&PathValue::Plain(format!(r"{DIR}\sub;{DIR}2")), DIR).is_some());
        // Empty entries match nothing.
        assert!(with_entry(&PathValue::Plain(";;".into()), DIR).is_some());
        // A drive root keeps its backslash when compared.
        assert_eq!(with_entry(&PathValue::Plain(r"C:\".into()), r"C:\"), None);
    }

    #[test]
    fn the_type_stays_a_new_path_expands_and_a_path_that_isnt_text_is_left_alone() {
        assert_eq!(
            with_entry(&PathValue::Plain(r"C:\Tools".into()), DIR),
            Some(PathValue::Plain(format!(r"C:\Tools;{DIR}"))),
            "REG_SZ stays REG_SZ"
        );
        assert_eq!(
            with_entry(&PathValue::Missing, DIR),
            Some(PathValue::Expand(DIR.into()))
        );
        assert_eq!(with_entry(&PathValue::NotText, DIR), None);
    }

    #[test]
    fn only_a_program_with_its_command_and_uninstaller_beside_it_is_an_install() {
        let root = std::env::temp_dir().join(format!(
            "flumen-path-env-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let exe = root.join("flumen.exe");
        std::fs::create_dir_all(root.join("bin")).unwrap();
        assert_eq!(install_command_dir(&exe), None, "no command");
        std::fs::write(root.join("bin").join("flumen.exe"), "").unwrap();
        assert_eq!(install_command_dir(&exe), None, "a build folder");
        std::fs::write(root.join("unins000.exe"), "").unwrap();
        assert_eq!(install_command_dir(&exe), Some(root.join("bin")));
        let _ = std::fs::remove_dir_all(&root);
        // A test run is never allowed to write.
        assert!(!ALLOWED.load(Ordering::Relaxed));
    }
}
