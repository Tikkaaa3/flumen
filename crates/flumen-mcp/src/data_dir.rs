//! Where the data folder is by default, for the app, the bridge, and the
//! `flumen` command alike: `%APPDATA%\Flumen` in the installer's build and
//! `%APPDATA%\Flumen-dev` in every other, so a build of work in progress never
//! opens the person's real notes.
//!
//! Before the app was renamed it was Focus, and its folder `%APPDATA%\Focus`
//! (or `Focus-dev`). The app moves that folder once, on a start without
//! `--data-dir` ([`take_legacy`]). The bridge and the command never move
//! anything: they use the Flumen folder when it exists, else the old one
//! ([`default_dir`]), so they reach the notes before the app first starts.
//!
//! On a Mac the folder is in `~/Library/Application Support`, by the same
//! names, and there was never an older one.

use std::path::{Path, PathBuf};

/// The data folder's name under `%APPDATA%`. `scripts/build-installer.ps1`
/// sets `FLUMEN_INSTALLER_BUILD=1` while it compiles; Cargo tracks the
/// variable, so a build without it compiles again rather than reusing the
/// installer's.
pub fn folder_name() -> &'static str {
    match option_env!("FLUMEN_INSTALLER_BUILD") {
        Some("1") => "Flumen",
        _ => "Flumen-dev",
    }
}

/// Whether this is the installer's build, which opens the person's real
/// notes and may clean up what an installed Focus left.
pub fn installer_build() -> bool {
    folder_name() == "Flumen"
}

/// The name the same build used before the rename: `Focus` or `Focus-dev`.
pub fn legacy_folder_name() -> &'static str {
    match option_env!("FLUMEN_INSTALLER_BUILD") {
        Some("1") => "Focus",
        _ => "Focus-dev",
    }
}

/// Why there is no default folder, for the error that asks for
/// `--data-dir`.
pub const NO_DEFAULT: &str = match cfg!(target_os = "macos") {
    true => "this user has no home folder",
    false => "APPDATA is not set",
};

/// The default folder on a Mac, `~/Library/Application Support/Flumen` or
/// `Flumen-dev`. Flumen never had another name there, so a `Focus` folder
/// beside it is another program's.
#[cfg(target_os = "macos")]
pub fn home_default_dir() -> Option<PathBuf> {
    std::env::home_dir().map(|home| in_home(&home))
}

#[cfg(target_os = "macos")]
fn in_home(home: &Path) -> PathBuf {
    home.join("Library/Application Support").join(folder_name())
}

/// The default folder in `appdata`: the Flumen folder, or the old Focus one
/// while only that exists. Moves nothing.
pub fn default_dir(appdata: &Path) -> PathBuf {
    pick(appdata, folder_name(), legacy_folder_name())
}

fn pick(appdata: &Path, name: &str, legacy: &str) -> PathBuf {
    let dir = appdata.join(name);
    let old = appdata.join(legacy);
    match !dir.exists() && old.is_dir() {
        true => old,
        false => dir,
    }
}

/// What the app's start did with the old folder.
#[derive(Debug, PartialEq, Eq)]
pub enum Taken {
    /// There was nothing to move: the Flumen folder is in use, or neither
    /// folder exists yet.
    Nothing,
    /// The old folder became the Flumen folder.
    Moved { from: PathBuf },
    /// The old folder couldn't be moved, such as while an old Focus still has
    /// it open, so this run uses it where it is. The next start tries again.
    Kept { error: String },
}

/// For the app's start without `--data-dir`: moves `%APPDATA%\Focus` to
/// `%APPDATA%\Flumen` when only the old one exists, and returns the folder to
/// open with what happened.
pub fn take_legacy(appdata: &Path) -> (PathBuf, Taken) {
    take(appdata, folder_name(), legacy_folder_name())
}

fn take(appdata: &Path, name: &str, legacy: &str) -> (PathBuf, Taken) {
    let dir = appdata.join(name);
    let old = appdata.join(legacy);
    if dir.exists() || !old.is_dir() {
        return (dir, Taken::Nothing);
    }
    match std::fs::rename(&old, &dir) {
        Ok(()) => (dir, Taken::Moved { from: old }),
        Err(error) => (
            old,
            Taken::Kept {
                error: error.to_string(),
            },
        ),
    }
}

/// The line the app writes on stderr for what [`take_legacy`] did, if any.
pub fn taken_note(dir: &Path, taken: &Taken) -> Option<String> {
    match taken {
        Taken::Nothing => None,
        Taken::Moved { from } => Some(format!(
            "flumen: moved the data folder from {} to {}",
            from.display(),
            dir.display()
        )),
        Taken::Kept { error } => Some(format!(
            "flumen: couldn't move the old data folder {} ({error}), so this run uses it \
             where it is; the next start tries again",
            dir.display()
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A program called Focus can have its own folder there.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_macs_default_folder_is_never_a_focus_one() {
        let home = std::env::temp_dir().join(format!("flumen-home-{}", std::process::id()));
        let support = home.join("Library/Application Support");
        for name in ["Focus", "Focus-dev"] {
            std::fs::create_dir_all(support.join(name)).unwrap();
        }
        assert_eq!(in_home(&home), support.join("Flumen-dev"));
        let _ = std::fs::remove_dir_all(&home);
    }

    fn scratch(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "flumen-data-dir-{tag}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn the_names_follow_the_build() {
        assert!(matches!(folder_name(), "Flumen" | "Flumen-dev"));
        assert_eq!(
            legacy_folder_name(),
            folder_name().replace("Flumen", "Focus")
        );
    }

    #[test]
    fn the_bridge_and_command_use_the_old_folder_only_while_it_is_alone() {
        let appdata = scratch("pick");
        assert_eq!(pick(&appdata, "Flumen", "Focus"), appdata.join("Flumen"));
        std::fs::create_dir(appdata.join("Focus")).unwrap();
        assert_eq!(
            pick(&appdata, "Flumen", "Focus"),
            appdata.join("Focus"),
            "only the old folder: use it, and move nothing"
        );
        assert!(appdata.join("Focus").is_dir() && !appdata.join("Flumen").exists());
        std::fs::create_dir(appdata.join("Flumen")).unwrap();
        assert_eq!(pick(&appdata, "Flumen", "Focus"), appdata.join("Flumen"));
        let _ = std::fs::remove_dir_all(&appdata);
    }

    #[test]
    fn the_app_moves_the_old_folder_once_and_never_over_a_new_one() {
        let appdata = scratch("take");
        assert_eq!(
            take(&appdata, "Flumen", "Focus"),
            (appdata.join("Flumen"), Taken::Nothing),
            "a first run with no folder at all"
        );

        std::fs::create_dir(appdata.join("Focus")).unwrap();
        std::fs::write(appdata.join("Focus").join("focus.db"), b"notes").unwrap();
        let (dir, taken) = take(&appdata, "Flumen", "Focus");
        assert_eq!(dir, appdata.join("Flumen"));
        assert_eq!(
            taken,
            Taken::Moved {
                from: appdata.join("Focus")
            }
        );
        assert_eq!(std::fs::read(dir.join("focus.db")).unwrap(), b"notes");
        assert!(!appdata.join("Focus").exists());
        assert!(
            taken_note(&dir, &taken)
                .unwrap()
                .contains("moved the data folder")
        );

        // Both there: the Flumen folder wins, and the old one stays as it is.
        std::fs::create_dir(appdata.join("Focus")).unwrap();
        assert_eq!(
            take(&appdata, "Flumen", "Focus"),
            (appdata.join("Flumen"), Taken::Nothing)
        );
        assert!(appdata.join("Focus").is_dir());
        let _ = std::fs::remove_dir_all(&appdata);
    }

    #[test]
    fn an_old_folder_that_cant_move_is_used_where_it_is() {
        let appdata = scratch("kept");
        let old = appdata.join("Focus");
        std::fs::create_dir(&old).unwrap();
        // A file open without delete sharing, as an old Focus holds its
        // database, makes the folder's rename fail on Windows.
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            let held = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(false)
                .share_mode(0)
                .open(old.join("focus.db"))
                .unwrap();
            let (dir, taken) = take(&appdata, "Flumen", "Focus");
            assert_eq!(dir, old);
            assert!(matches!(taken, Taken::Kept { .. }), "{taken:?}");
            assert!(
                taken_note(&dir, &taken)
                    .unwrap()
                    .contains("next start tries again")
            );
            assert!(!appdata.join("Flumen").exists());
            drop(held);
            // The next start moves it.
            let (dir, taken) = take(&appdata, "Flumen", "Focus");
            assert_eq!(dir, appdata.join("Flumen"));
            assert!(matches!(taken, Taken::Moved { .. }));
        }
        let _ = std::fs::remove_dir_all(&appdata);
    }
}
