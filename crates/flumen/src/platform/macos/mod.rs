//! Every macOS-only detail of the app lives here. What a Mac can't do yet
//! is in `missing.rs`, one stand-in each, so the list of what is left is
//! that file.

use std::path::PathBuf;

mod clipboard;
mod dialogs;
mod instance;
mod keyboard;
mod keys;
mod menu;
mod missing;
mod notices;
mod open;
mod pipe;
mod quit;
mod sound;
mod system;
mod time;
mod window;
mod words;

pub use clipboard::{FILES_COME_WITH_NAMES, copy_png, holds_box_picture, png_from_tiff};
pub use dialogs::{
    pick_files, pick_folder, prompt_for_new_path, prompt_for_paths, save_file, show_fatal_error,
};
pub use instance::{FirstInstance, Instance, claim_instance};
pub use keys::{
    KEY_JOINT, KEYS_HINT, KeyBinding, MODIFIER_KEYS, bind_own_keys, bindings, command_held,
    is_shortcut, key_sign, keys_in, read_keys, repeats, spelled, types_text, windows_keys,
};
pub use menu::{MENU_BAR, show_menu_bar};
pub use missing::*;
pub use notices::{
    finish_schedule, hear_notices, notices_off, notify, notify_tagged, open_notice_settings,
    register_toasts, sync_scheduled_toasts,
};
pub use open::hear_files;
pub use pipe::PipeServer;
pub use quit::{ask_session_end, guard_session_end, session_end_answered, set_saves_failing};
pub use sound::{HAS_VOICES, open_voice_settings, play_wav, speak, voices};
pub use system::{
    DOT_FILES_HIDE, apps_with_id, file_identity, idle_ms, name_text, on_own_disks, random_token,
    short_path, stays_put, take_over_details, user_path,
};
pub use time::{Instant, local_day, local_time, local_to_timestamp, wall_timer};
pub use window::{Hwnd, apply, is_hidden, out_of_sight, request_close};
pub use words::{
    LINKED_PDFS_STAY, NOT_KEPT_AS_FILE, RESTORE_STILL_CLOSING, SYSTEM_LANGUAGE, graphics_failure,
    pdfium_missing, restore_question, sharing_tag_left_off,
};

/// The folder of the `flumen` command stays out of the PATH, which on a Mac
/// is set in the person's own shell files. AI apps get the command's whole
/// path instead (`mcp::connect::flumen_command`).
pub mod path_env {
    pub fn allow(_allowed: bool) {}

    pub fn add_command_folder() {}
}

/// Whether the floating companion, its tray icon and the global hotkey run
/// here. A launch on a Mac is one with `--no-companion`.
pub const HAS_COMPANION: bool = false;

/// Whether Flumen reads calendars here and shows their events. A Mac leaves
/// what notes from Windows hold of them as it is.
pub const HAS_CALENDARS: bool = false;

/// Whether AI apps can reach Flumen here.
pub const HAS_AI_APPS: bool = true;

/// The red, yellow and green buttons are the system's own, over the left
/// end of the title row.
pub const SYSTEM_BUTTONS: bool = true;

/// Closing the main window leaves Flumen running, and a click on it in the
/// Dock brings the window back.
pub const STAYS_IN_DOCK: bool = true;

/// The system's own interface font, San Francisco.
pub const UI_FONT: &str = ".SystemUIFont";
pub const MONO_FONT: &str = "Menlo";

/// The font of a note saved or copied as a PNG picture. San Francisco comes
/// as one file for every weight, which the picture's renderer can't use.
/// This is the system's closest font with a file for each.
pub const PICTURE_FONT: &str = "Helvetica Neue";
/// The fonts of a note saved as an SVG picture, as the file names them. A
/// browser takes the first, San Francisco on a Mac.
pub const SVG_FONTS: &str = "system-ui, -apple-system, 'Helvetica Neue', sans-serif";

/// The system's fonts a typed note in a PDF may be written with when
/// Helvetica can't spell it, tried in order: each is one TrueType face, which
/// PDFium can embed. Arial Unicode has nearly every script, Chinese and
/// Japanese too, but is large, and the PDF holds the whole font.
pub const NOTE_FONTS: [&str; 5] = [
    "Supplemental/Arial.ttf",
    "Supplemental/Tahoma.ttf",
    "Supplemental/AppleGothic.ttf",
    "Apple Symbols.ttf",
    "Supplemental/Arial Unicode.ttf",
];

/// Where `NOTE_FONTS` are.
pub fn fonts_dir() -> PathBuf {
    PathBuf::from("/System/Library/Fonts")
}

/// A Mac has no font of window button icons, so these are plain signs of
/// the interface font.
pub const FLUENT_ICONS: &str = UI_FONT;
pub const GLYPH_MINIMIZE: &str = "\u{2212}";
pub const GLYPH_MAXIMIZE: &str = "\u{25A1}";
pub const GLYPH_RESTORE: &str = "\u{25A3}";
pub const GLYPH_CLOSE: &str = "\u{00D7}";

/// Opens a link's address in the default browser, or a `mailto:` one in the
/// mail app. Only a `WebUrl` gets here, so only `http`, `https`, and
/// `mailto` addresses open, and none can be read as an option of `open`.
pub fn open_link(url: &flumen_model::WebUrl) -> Result<(), String> {
    let done = std::process::Command::new("/usr/bin/open")
        .arg(url.as_str())
        .status()
        .map_err(|error| error.to_string())?;
    match done.success() {
        true => Ok(()),
        false => Err(format!("open ended with {done}")),
    }
}

/// `~/Library/Application Support/Flumen` in a release build, and
/// `Flumen-dev` there in every other, so a build of work in progress never
/// opens the person's real notes. `None` without a home folder.
pub fn default_data_dir() -> Option<PathBuf> {
    flumen_mcp::data_dir::home_default_dir()
}

/// The app's own start without `--data-dir`. There was never an older
/// folder on a Mac to take over, so it is [`default_data_dir`].
pub fn take_default_data_dir() -> Option<PathBuf> {
    default_data_dir()
}

/// Where a save dialog starts: the person's Documents folder, else the
/// working folder without a home folder.
pub fn documents_dir() -> PathBuf {
    std::env::home_dir().map_or_else(
        || std::env::current_dir().unwrap_or_default(),
        |home| home.join("Documents"),
    )
}
