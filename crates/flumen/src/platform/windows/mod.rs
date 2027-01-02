//! Every Windows-only detail of the app lives here.

use std::path::{Path, PathBuf};
use std::sync::{OnceLock, mpsc};
use std::time::{SystemTime as StdSystemTime, UNIX_EPOCH};

use flumen_model::{Day, Timestamp};
use windows::Data::Xml::Dom::XmlDocument;
use windows::Foundation::DateTime;
use windows::UI::Notifications::{
    ScheduledToastNotification, ToastNotification, ToastNotificationManager,
};
use windows::core::HSTRING;

use super::art::{self, Badge};
use super::shared::{self, LocalTime, REMINDER_TOAST_GROUP, ScheduledToast};
use super::tray;

mod backdrop;
mod clipboard;
mod cursors;
mod desk;
mod end_session;
mod keys;
pub mod path_env;
mod pick;
mod pipe;
mod save;
mod shortcuts;
mod speech;
mod system;
mod toast_click;
mod version;
mod words;

pub use backdrop::acrylic;
pub use clipboard::{FILES_COME_WITH_NAMES, copy_png, holds_box_picture, png_from_tiff};
pub use cursors::{OWN_CURSORS, adopt_cursors, cursors_changed, want_cursor};
pub use keys::{
    KEY_JOINT, KEYS_HINT, KeyBinding, MODIFIER_KEYS, bind_own_keys, bindings, command_held,
    is_shortcut, key_sign, keys_in, read_keys, repeats, spelled, types_text, windows_keys,
};
pub use pick::{pick_files, pick_folder, prompt_for_new_path, prompt_for_paths};
pub use pipe::PipeServer;
pub use save::save_file;

pub use desk::{
    FirstInstance, Hwnd, Instance, apply, claim_instance, dpi_of, is_hidden, monitor_of, monitors,
    request_close, tell_active, watch_drag_end, window_rect,
};
pub use desk::{
    foreground, monitor_holding, pointer_in_client, pointer_monitor, pointer_on_shape,
    pointer_over, primary_button_down,
};
pub use desk::{set_window_icon, small_icon_px, start_drag};
pub use end_session::{
    ask_session_end, guard_session_end, session_end_answered, set_saves_failing,
};
pub use shortcuts::sync_app_icon_shortcuts;
pub use speech::{HAS_VOICES, open_voice_settings, speak, voices};
pub use system::{
    DOT_FILES_HIDE, file_identity, name_text, random_token, remote_drive, short_path,
    take_over_details, user_path, windows_dark,
};
pub use toast_click::{CLICK_ARG, allow as allow_toast_click, serve_toast_click};
pub use version::{
    caption_font, draws_top_line, pretend_windows_build, pretends_older_windows, windows_build,
};
pub use words::{
    GOOGLE_DATA, LINKED_PDFS_STAY, NOT_KEPT_AS_FILE, RESTORE_STILL_CLOSING, SYSTEM_LANGUAGE,
    graphics_failure, pdfium_missing, restore_question, sharing_tag_left_off,
};

/// Whether the app's menus are in a bar of the system's, which stays with no
/// window open. On Windows the app has no such bar.
pub const MENU_BAR: bool = false;

pub fn show_menu_bar(_: &mut gpui::App) {}

/// Whether an action can reach the main window while it is out of sight, as
/// from a menu bar of the system's. Nothing does here.
pub fn out_of_sight(_: Hwnd) -> bool {
    false
}

/// Opens a link's address in the default browser, or a `mailto:` one in
/// the mail app, through the shell's open verb. Only a `WebUrl` gets here,
/// so only `http`, `https`, and `mailto` addresses open, and the address is
/// handed over as the file to open, never as a command line.
pub fn open_link(url: &flumen_model::WebUrl) -> Result<(), String> {
    open_shell(url.as_str())
}

/// Opens `address` through the shell's open verb.
fn open_shell(address: &str) -> Result<(), String> {
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use windows::core::PCWSTR;
    let verb: Vec<u16> = "open".encode_utf16().chain(Some(0)).collect();
    let file: Vec<u16> = address.encode_utf16().chain(Some(0)).collect();
    // SAFETY: both strings are NUL-terminated and live across the call,
    // which no window owns.
    let done = unsafe {
        ShellExecuteW(
            None,
            PCWSTR(verb.as_ptr()),
            PCWSTR(file.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    match done.0 as isize > 32 {
        true => Ok(()),
        false => Err(format!("ShellExecuteW returned {}", done.0 as isize)),
    }
}

/// `%APPDATA%\Flumen` in the installer's build, and `%APPDATA%\Flumen-dev` in
/// every other build, so a build of work in progress never opens the
/// person's real notes; the old `Focus` folder while only it exists (see
/// `flumen_mcp::data_dir`). Moves nothing. `None` when `APPDATA` is not set.
pub fn default_data_dir() -> Option<PathBuf> {
    std::env::var_os("APPDATA")
        .map(|appdata| flumen_mcp::data_dir::default_dir(Path::new(&appdata)))
}

/// The app's own start without `--data-dir`: [`default_data_dir`], after
/// moving the old `%APPDATA%\Focus` folder to `%APPDATA%\Flumen` when only
/// it exists. What happened goes to stderr.
pub fn take_default_data_dir() -> Option<PathBuf> {
    let appdata = std::env::var_os("APPDATA")?;
    let (dir, taken) = flumen_mcp::data_dir::take_legacy(Path::new(&appdata));
    if let Some(note) = flumen_mcp::data_dir::taken_note(&dir, &taken) {
        eprintln!("{note}");
    }
    Some(dir)
}

/// Where a save dialog starts: the person's Documents folder, else the
/// working folder when Windows doesn't name a profile.
pub fn documents_dir() -> PathBuf {
    std::env::var_os("USERPROFILE").map_or_else(
        || std::env::current_dir().unwrap_or_default(),
        |home| PathBuf::from(home).join("Documents"),
    )
}

/// A message box with an error icon that waits for OK, for a launch that
/// cannot go on. It is the only window the app shows before it has one of
/// its own, so nothing owns it; it is set topmost and to the foreground
/// so it cannot open behind another window.
#[cfg(windows)]
pub fn show_fatal_error(title: &str, message: &str) {
    use windows::Win32::UI::WindowsAndMessaging::{
        MB_ICONERROR, MB_OK, MB_SETFOREGROUND, MB_TOPMOST, MessageBoxW,
    };
    use windows::core::PCWSTR;

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }
    let caption = wide(title);
    let body = wide(message);
    // SAFETY: both strings are NUL-terminated and outlive the call, and a
    // null owner is allowed for a box with no window over it.
    unsafe {
        MessageBoxW(
            None,
            PCWSTR(body.as_ptr()),
            PCWSTR(caption.as_ptr()),
            MB_OK | MB_ICONERROR | MB_SETFOREGROUND | MB_TOPMOST,
        );
    }
}

/// The caller has already written the reason to stderr, which is enough
/// where Windows' boxes are not there to show.
#[cfg(not(windows))]
pub fn show_fatal_error(_title: &str, _message: &str) {}

/// Whether the floating companion, its tray icon and the global hotkey run
/// here.
pub const HAS_COMPANION: bool = true;

/// Whether Flumen reads calendars here and shows their events.
pub const HAS_CALENDARS: bool = true;

/// Whether AI apps can reach Flumen here.
pub const HAS_AI_APPS: bool = true;

/// Flumen draws the main window's own buttons, at the right end of the
/// title row.
pub const SYSTEM_BUTTONS: bool = false;

/// Closing the main window quits, unless the companion can bring it back.
pub const STAYS_IN_DOCK: bool = false;

pub const UI_FONT: &str = "Segoe UI";
pub const MONO_FONT: &str = "Consolas";

/// The font of a note saved or copied as a PNG picture.
pub const PICTURE_FONT: &str = UI_FONT;
/// The fonts of a note saved as an SVG picture, as the file names them.
pub const SVG_FONTS: &str = "'Segoe UI', sans-serif";

/// The system's fonts a typed note in a PDF may be written with when
/// Helvetica can't spell it, tried in order: each is one TrueType face, which
/// PDFium can embed. Between them they cover Latin, Greek, Cyrillic, Hebrew,
/// Arabic, Thai, Indic scripts, Korean, and symbols.
pub const NOTE_FONTS: [&str; 7] = [
    "segoeui.ttf",
    "arial.ttf",
    "tahoma.ttf",
    "malgun.ttf",
    "ebrima.ttf",
    "gadugi.ttf",
    "seguisym.ttf",
];

/// Where `NOTE_FONTS` are.
pub fn fonts_dir() -> PathBuf {
    std::env::var_os("WINDIR")
        .map(|dir| PathBuf::from(dir).join("Fonts"))
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows\Fonts"))
}

/// Windows 11's icon font, the source of the caption button glyphs.
pub const FLUENT_ICONS: &str = "Segoe Fluent Icons";
/// Windows 10's, with the same glyphs. `caption_font` picks between them.
pub const MDL2_ICONS: &str = "Segoe MDL2 Assets";
pub const GLYPH_MINIMIZE: &str = "\u{E921}";
pub const GLYPH_MAXIMIZE: &str = "\u{E922}";
pub const GLYPH_RESTORE: &str = "\u{E923}";
pub const GLYPH_CLOSE: &str = "\u{E8BB}";

#[repr(C)]
#[derive(Default)]
struct SystemTime {
    year: u16,
    month: u16,
    day_of_week: u16,
    day: u16,
    hour: u16,
    minute: u16,
    second: u16,
    milliseconds: u16,
}

#[repr(C)]
struct FileTime {
    low: u32,
    high: u32,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn FileTimeToSystemTime(file_time: *const FileTime, system_time: *mut SystemTime) -> i32;
    fn SystemTimeToFileTime(system_time: *const SystemTime, file_time: *mut FileTime) -> i32;
    fn SystemTimeToTzSpecificLocalTime(
        time_zone: *const std::ffi::c_void,
        universal: *const SystemTime,
        local: *mut SystemTime,
    ) -> i32;
    fn TzSpecificLocalTimeToSystemTime(
        time_zone: *const std::ffi::c_void,
        local: *const SystemTime,
        universal: *mut SystemTime,
    ) -> i32;
}

/// Milliseconds from 1601-01-01, where Windows counts from, to 1970-01-01.
const WINDOWS_EPOCH_MS: i64 = 11_644_473_600_000;

/// The local calendar date at `at`, by the time zone Windows is set to,
/// with the daylight saving rules of that date. A time Windows can't
/// convert falls back to the UTC date.
pub fn local_day(at: Timestamp) -> Day {
    local_time(at).day
}

/// The local date and time of day at `at`, as `local_day` reads it. A
/// time Windows can't convert falls back to UTC.
pub fn local_time(at: Timestamp) -> LocalTime {
    let ms = at.as_millis();
    let utc = LocalTime {
        day: Day::from_days(ms.div_euclid(86_400_000) as i32),
        hour: (ms.rem_euclid(86_400_000) / 3_600_000) as u16,
        minute: (ms.rem_euclid(3_600_000) / 60_000) as u16,
    };
    let Some(ticks) = at
        .as_millis()
        .checked_add(WINDOWS_EPOCH_MS)
        .and_then(|ms| ms.checked_mul(10_000))
        .and_then(|t| u64::try_from(t).ok())
    else {
        return utc;
    };
    let file_time = FileTime {
        low: ticks as u32,
        high: (ticks >> 32) as u32,
    };
    let mut universal = SystemTime::default();
    let mut local = SystemTime::default();
    // SAFETY: both calls only read and write the structs passed, which are
    // laid out as Windows' FILETIME and SYSTEMTIME, and a null time zone
    // means the current one.
    let converted = unsafe {
        FileTimeToSystemTime(&file_time, &mut universal) != 0
            && SystemTimeToTzSpecificLocalTime(std::ptr::null(), &universal, &mut local) != 0
    };
    let day = Day::from_civil(
        i32::from(local.year),
        u32::from(local.month),
        u32::from(local.day),
    );
    match day {
        Some(day) if converted => LocalTime {
            day,
            hour: local.hour,
            minute: local.minute,
        },
        _ => utc,
    }
}

/// Converts a local calendar date and 24-hour wall-clock time to a UTC
/// `Timestamp` using Windows' current time zone and daylight saving rules.
/// Falls back to UTC if Windows cannot convert the date.
pub fn local_to_timestamp(day: Day, hour: u16, minute: u16) -> Timestamp {
    let hour = hour.min(23);
    let minute = minute.min(59);
    let utc_fallback = Timestamp::from_millis(
        i64::from(day.days()) * 86_400_000
            + i64::from(hour) * 3_600_000
            + i64::from(minute) * 60_000,
    );
    let (year, month, date) = day.civil();
    let (Ok(year), Ok(month), Ok(date)) = (
        u16::try_from(year),
        u16::try_from(month),
        u16::try_from(date),
    ) else {
        return utc_fallback;
    };
    let local = SystemTime {
        year,
        month,
        day_of_week: 0,
        day: date,
        hour,
        minute,
        second: 0,
        milliseconds: 0,
    };
    let mut universal = SystemTime::default();
    let mut file_time = FileTime { low: 0, high: 0 };
    // SAFETY: both calls only read and write the structs passed, which match
    // Windows' SYSTEMTIME and FILETIME layouts, and a null time zone means
    // the current system time zone.
    let converted = unsafe {
        TzSpecificLocalTimeToSystemTime(std::ptr::null(), &local, &mut universal) != 0
            && SystemTimeToFileTime(&universal, &mut file_time) != 0
    };
    if !converted {
        return utc_fallback;
    }
    let ticks = (u64::from(file_time.high) << 32) | u64::from(file_time.low);
    let ms = (ticks / 10_000) as i64 - WINDOWS_EPOCH_MS;
    Timestamp::from_millis(ms)
}

const SND_ASYNC: u32 = 0x0001;
const SND_NODEFAULT: u32 = 0x0002;
const SND_MEMORY: u32 = 0x0004;

#[link(name = "winmm")]
unsafe extern "system" {
    fn PlaySoundW(sound: *const u8, module: *const std::ffi::c_void, flags: u32) -> i32;
}

/// Starts playing a WAV file held in memory and returns at once. A sound
/// that is still playing stops. False when Windows can't play it.
pub fn play_wav(wav: &'static [u8]) -> bool {
    // SAFETY: with SND_MEMORY the first argument is the WAV image itself,
    // which is 'static, so it outlives the asynchronous playback.
    unsafe {
        PlaySoundW(
            wav.as_ptr(),
            std::ptr::null(),
            SND_MEMORY | SND_ASYNC | SND_NODEFAULT,
        ) != 0
    }
}

/// Whether the Accent setting takes the cool pictures (the earlier blue
/// accent's) in notifications and the tray icon, as `Theme::icon_index`
/// picks the app icon.
fn blue_accent() -> bool {
    !crate::theme::accent().warm()
}

/// The app id a toast is shown under. Windows takes the name it shows
/// above the toast from its registry key.
pub const APP_ID: &str = "Flumen.App";

/// Whether Windows is set to show no animations, under Settings,
/// Accessibility, Visual effects.
pub fn reduced_motion() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{
        SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
    };
    let mut animates = windows::core::BOOL(1);
    // SAFETY: this action writes one BOOL through the pointer it is given.
    let asked = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some(std::ptr::from_mut(&mut animates).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    asked.is_ok() && !animates.as_bool()
}

/// Registers `APP_ID` under the current user, so an unpackaged app can show
/// toasts under it with the name Flumen. Writing it again changes nothing.
/// Before Windows 11 it also names the class a click on a toast calls (see
/// `toast_click`), which keeps a missed one in Action Center.
pub fn register_app_id() -> windows::core::Result<()> {
    let activator = toast_click::registers(windows_build())
        .then(|| std::env::current_exe().ok())
        .flatten()
        .map(|exe| (toast_click::CLICK_CLASS, toast_click::command_for(&exe)));
    register_app_id_as(APP_ID, activator)
}

/// Registers `app_id`, and `activator`, a class and the command that serves
/// it, when there is one. The class goes in first, so the app id never names
/// one that is not there.
fn register_app_id_as(
    app_id: &str,
    activator: Option<(windows::core::GUID, String)>,
) -> windows::core::Result<()> {
    let key = windows_registry::CURRENT_USER
        .create(format!(r"Software\Classes\AppUserModelId\{app_id}"))?;
    key.set_string("DisplayName", "Flumen")?;
    // The icon in a notification's header, in the tile that suits Windows'
    // own light or dark setting now. Without it the header has none.
    if let Some(icon) = art::header_icon(windows_dark(), blue_accent()) {
        let _ = key.set_string("IconUri", icon.to_string_lossy().as_ref());
    }
    // Without it a toast still shows, so a failure here is not one.
    if let Some((class, command)) = activator {
        let named = toast_click::register_class(&class, &command)
            .and_then(|()| key.set_string("CustomActivator", toast_click::braced(&class)));
        if let Err(error) = named {
            eprintln!("flumen: a click on a notification will not open Flumen: {error}");
        }
    }
    Ok(())
}

/// The app id an older Focus showed its toasts under, before the rename.
pub const LEGACY_APP_ID: &str = "Focus.App";

/// Clears what an older Focus left under [`LEGACY_APP_ID`]: the reminders it
/// scheduled, which Windows would otherwise still show after the rename, and
/// then its registry key. The app schedules its own reminders under
/// [`APP_ID`] as usual. Does nothing when the key is gone.
pub fn forget_legacy_app_id() {
    let key = format!(r"Software\Classes\AppUserModelId\{LEGACY_APP_ID}");
    if windows_registry::CURRENT_USER.open(&key).is_err() {
        return;
    }
    if let Ok(notifier) =
        ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(LEGACY_APP_ID))
        && let Ok(scheduled) = notifier.GetScheduledToastNotifications()
    {
        for i in 0..scheduled.Size().unwrap_or(0) {
            if let Ok(item) = scheduled.GetAt(i) {
                let _ = notifier.RemoveFromSchedule(&item);
            }
        }
    }
    let _ = windows_registry::CURRENT_USER.remove_tree(&key);
}

fn toast_xml(title: &str, body: &str, badge: Badge) -> windows::core::Result<XmlDocument> {
    let xml = XmlDocument::new()?;
    // The app's tile with a badge for what happened, beside the text, in
    // the palette of Windows' own light or dark setting.
    let logo = art::logo(windows_dark(), blue_accent(), badge)
        .map(|path| {
            format!(
                "<image placement=\"appLogoOverride\" src=\"{}\"/>",
                xml_text(&file_uri(&path))
            )
        })
        .unwrap_or_default();
    xml.LoadXml(&HSTRING::from(format!(
        "<toast><visual><binding template=\"ToastGeneric\"><text>{}</text><text>{}</text>\
         {logo}</binding></visual><audio silent=\"true\"/></toast>",
        xml_text(title),
        xml_text(body)
    )))?;
    Ok(xml)
}

/// A `file:///` address for a local path, as a toast's image wants.
fn file_uri(path: &std::path::Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    let mut uri = String::from("file:///");
    for ch in text.chars() {
        match ch {
            ' ' => uri.push_str("%20"),
            '#' => uri.push_str("%23"),
            '%' => uri.push_str("%25"),
            _ => uri.push(ch),
        }
    }
    uri
}

/// Shows a toast with a title and a line under `APP_ID`, and returns once
/// Windows has it.
pub fn show_toast(title: &str, body: &str, badge: Badge) -> windows::core::Result<()> {
    show_toast_tagged(title, body, badge, None, None)
}

fn show_toast_tagged(
    title: &str,
    body: &str,
    badge: Badge,
    tag: Option<&str>,
    group: Option<&str>,
) -> windows::core::Result<()> {
    let xml = toast_xml(title, body, badge)?;
    let toast = ToastNotification::CreateToastNotification(&xml)?;
    if let Some(tag) = tag {
        let _ = toast.SetTag(&HSTRING::from(tag));
    }
    if let Some(group) = group {
        let _ = toast.SetGroup(&HSTRING::from(group));
    }
    ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(APP_ID))?.Show(&toast)
}

/// Registers the app id, as the notification switch does when it turns
/// on. A failure is logged once, and the toasts it would allow just fail.
pub fn register_toasts() {
    if let Err(error) = register_app_id() {
        log_toast_failure_once(&error);
    }
}

/// How long since the last key press or mouse move anywhere in Windows,
/// or `None` when Windows won't say.
pub fn idle_ms() -> Option<u64> {
    use windows::Win32::System::SystemInformation::GetTickCount;
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    let mut info = LASTINPUTINFO {
        cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    // SAFETY: `info` is a live LASTINPUTINFO with its size set, as the call
    // asks.
    let read = unsafe { GetLastInputInfo(&mut info) }.as_bool();
    // SAFETY: GetTickCount takes nothing and only reads a counter.
    let now = unsafe { GetTickCount() };
    read.then(|| u64::from(now.wrapping_sub(info.dwTime)))
}

/// Shows a toast on a thread of its own, so a slow WinRT call never holds
/// up the window. A failure is logged once and changes nothing else.
pub fn notify(badge: Badge, title: impl Into<String>, body: impl Into<String>) {
    let title = title.into();
    let body = body.into();
    std::thread::spawn(move || {
        if let Err(error) = show_toast(&title, &body, badge) {
            log_toast_failure_once(&error);
        }
    });
}

/// Shows a calm toast with a WinRT tag and group so it replaces any matching
/// scheduled reminder toast in Action Center.
pub fn notify_tagged(
    title: impl Into<String>,
    body: impl Into<String>,
    tag: String,
    group: &'static str,
) {
    let title = title.into();
    let body = body.into();
    std::thread::spawn(move || {
        let _ = register_app_id();
        if let Err(error) = show_toast_tagged(&title, &body, Badge::Bell, Some(&tag), Some(group)) {
            log_toast_failure_once(&error);
        }
    });
}

/// Replaces Windows' scheduled toasts in `REMINDER_TOAST_GROUP` with `toasts`
/// on a serialized background worker thread. Coalesces rapid updates to the
/// latest list so UI edits stay instant and ordered.
pub fn sync_scheduled_toasts(toasts: Vec<ScheduledToast>) {
    static WORKER: OnceLock<mpsc::Sender<Vec<ScheduledToast>>> = OnceLock::new();
    let tx = WORKER.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<Vec<ScheduledToast>>();
        let _ = std::thread::Builder::new()
            .name("flumen-toast-schedule".into())
            .spawn(move || {
                while let Ok(mut latest) = rx.recv() {
                    while let Ok(newer) = rx.try_recv() {
                        latest = newer;
                    }
                    if let Err(error) = apply_scheduled_toasts(&latest) {
                        log_toast_failure_once(&error);
                    }
                }
            });
        tx
    });
    let _ = tx.send(toasts);
}

fn apply_scheduled_toasts(toasts: &[ScheduledToast]) -> windows::core::Result<()> {
    if !toasts.is_empty() {
        let _ = register_app_id();
    }
    let notifier = ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(APP_ID))?;
    let existing = notifier.GetScheduledToastNotifications()?;
    let group = HSTRING::from(REMINDER_TOAST_GROUP);
    for i in 0..existing.Size()? {
        if let Ok(item) = existing.GetAt(i)
            && item.Group().ok().as_ref() == Some(&group)
        {
            let _ = notifier.RemoveFromSchedule(&item);
        }
    }
    let now_ms = StdSystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    // WinRT rejects a scheduled toast whose delivery time is not strictly in the future.
    let min_future_ms = now_ms.saturating_add(1_500);
    for item in toasts {
        let ms = item.at.as_millis();
        if ms < min_future_ms {
            continue;
        }
        let Some(universal) = ms
            .checked_add(WINDOWS_EPOCH_MS)
            .and_then(|v| v.checked_mul(10_000))
        else {
            continue;
        };
        let xml = toast_xml(&item.title, &item.body, Badge::Bell)?;
        let scheduled = ScheduledToastNotification::CreateScheduledToastNotification(
            &xml,
            DateTime {
                UniversalTime: universal,
            },
        )?;
        let _ = scheduled.SetGroup(&group);
        if !item.tag.is_empty() {
            let _ = scheduled.SetTag(&HSTRING::from(&item.tag));
        }
        let _ = notifier.AddToSchedule(&scheduled);
    }
    Ok(())
}

fn log_toast_failure_once(error: &windows::core::Error) {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| eprintln!("flumen: a notification failed: {error}"));
}

fn xml_text(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    use super::*;

    use windows::UI::Notifications::NotificationSetting;

    /// Whether Windows lets `APP_ID` show toasts, as its notification
    /// settings say.
    fn toast_setting() -> windows::core::Result<NotificationSetting> {
        ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(APP_ID))?.Setting()
    }

    /// The spike for the toast. It writes the app id under the current user
    /// and shows a real toast, so it runs only when asked:
    /// `cargo test --release -p flumen toast -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn an_unpackaged_app_shows_a_toast_under_its_registered_id() {
        let started = std::time::Instant::now();
        let registered = register_app_id();
        println!("register_app_id: {registered:?} in {:?}", started.elapsed());
        let key = windows_registry::CURRENT_USER
            .open(format!(r"Software\Classes\AppUserModelId\{APP_ID}"))
            .and_then(|key| key.get_string("DisplayName"));
        println!("DisplayName: {key:?}");
        let setting = toast_setting();
        println!("ToastNotifier::Setting: {setting:?}");
        let started = std::time::Instant::now();
        let shown = show_toast(
            "Focus interval done",
            "Time for a short break.",
            Badge::Done,
        );
        println!("show_toast: {shown:?} in {:?}", started.elapsed());
        assert_eq!(key.as_deref().ok(), Some("Flumen"));
        assert_eq!(setting.ok(), Some(NotificationSetting::Enabled));
        assert!(shown.is_ok());
    }

    /// Under an app id and a class of the test's own: the app id names the
    /// class, and the class its command, only when there is one. Windows 11
    /// gets the two values it always had and nothing else.
    #[test]
    fn an_app_id_names_a_click_class_only_when_given_one() {
        use windows_registry::CURRENT_USER;
        let app_id = format!("Flumen.Test.{}", std::process::id());
        let app_key = format!(r"Software\Classes\AppUserModelId\{app_id}");
        let class = windows::core::GUID::from_u128(
            0x5b0e_77d1_2f0c_4a55_8e21_0000_0000_0000 + u128::from(std::process::id()),
        );
        let class_key = format!(r"Software\Classes\CLSID\{}", toast_click::braced(&class));
        struct Gone(Vec<String>);
        impl Drop for Gone {
            fn drop(&mut self) {
                for key in &self.0 {
                    let _ = CURRENT_USER.remove_tree(key);
                }
            }
        }
        let _gone = Gone(vec![app_key.clone(), class_key.clone()]);

        register_app_id_as(&app_id, None).unwrap();
        let key = CURRENT_USER.open(&app_key).unwrap();
        let mut names: Vec<String> = key.values().unwrap().map(|(name, _)| name).collect();
        names.sort();
        names.retain(|name| name != "IconUri");
        assert_eq!(names, ["DisplayName"]);
        assert!(CURRENT_USER.open(&class_key).is_err());

        register_app_id_as(&app_id, Some((class, "a command".into()))).unwrap();
        assert_eq!(
            key.get_string("CustomActivator").unwrap(),
            toast_click::braced(&class)
        );
        let server = CURRENT_USER
            .open(format!(r"{class_key}\LocalServer32"))
            .unwrap();
        assert_eq!(server.get_string("").unwrap(), "a command");
    }

    fn copy_dir(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for entry in std::fs::read_dir(from).unwrap() {
            let entry = entry.unwrap();
            let target = to.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                copy_dir(&entry.path(), &target);
            } else {
                std::fs::copy(entry.path(), target).unwrap();
            }
        }
    }

    /// The first start of the installed app over a Focus 1.0 install, on a
    /// fake `%APPDATA%`: the old folder moves, `focus.db` becomes
    /// `flumen.db`, and migration 41 makes each Inbox capture a note. The
    /// 1.0 folder is the one `scripts/v1-data` made with 1.0's own store.
    #[test]
    fn a_1_0_folder_moves_and_opens_with_its_captures_as_notes() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let appdata =
            std::env::temp_dir().join(format!("flumen-upgrade-{}-{nanos}", std::process::id()));
        let old = appdata.join(flumen_mcp::data_dir::legacy_folder_name());
        copy_dir(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../flumen-store/tests/data/focus-1.0"),
            &old,
        );

        let (dir, taken) = flumen_mcp::data_dir::take_legacy(&appdata);
        assert_eq!(dir, appdata.join(flumen_mcp::data_dir::folder_name()));
        assert_eq!(
            taken,
            flumen_mcp::data_dir::Taken::Moved { from: old.clone() }
        );
        assert!(!old.exists(), "the old folder is gone");
        let (db, renamed) = flumen_store::database_path(&dir);
        assert_eq!(renamed, flumen_store::Renamed::Renamed);
        let (writer, snapshot) = flumen_store::start(db).wait().unwrap();
        let mut titles: Vec<&str> = snapshot
            .spaces
            .iter()
            .filter(|space| !space.is_inbox())
            .filter_map(|space| space.title().map(|title| title.as_str()))
            .collect();
        titles.sort();
        assert_eq!(
            titles,
            vec![
                "A first line much longer than any note name may be, so the",
                "Buy stamps",
                "Filed",
                "Sketch this",
                "Trip plan",
                "half a thought",
            ]
        );
        drop(writer);
        let (again, taken) = flumen_mcp::data_dir::take_legacy(&appdata);
        assert_eq!(
            (again, taken),
            (dir, flumen_mcp::data_dir::Taken::Nothing),
            "the next start moves nothing"
        );
        let _ = std::fs::remove_dir_all(&appdata);
    }
}
