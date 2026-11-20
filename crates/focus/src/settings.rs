//! The popover behind the rail's gear: the floating companion's switch and
//! its hotkey, and the backup and restore buttons. It writes only the
//! `Companion` record; `Float` makes Windows match it. The shell makes one
//! each time the popover opens, while the backup and restore jobs live on the
//! shell so a reopened popover sees them.

use std::path::PathBuf;
use std::time::Duration;

use focus_model::{Hotkey, HotkeyKey, Mods};
use focus_store::{
    BackupError, RestoreError, RestoreInfo, Writer, cancel_restore, default_backup_name,
    prepare_restore, read_backup_info, restart_self,
};
use gpui::{
    AnyElement, AnyWindowHandle, App, Context, Entity, EventEmitter, FocusHandle, Focusable,
    Keystroke, PathPromptOptions, Role, SharedString, Subscription, Window, div, prelude::*, px,
};

use crate::calendars::settings::CalendarSettings;
use crate::clock::Clock;
use crate::float::{Float, HotkeyStatus};
use crate::focus_page::{primary, secondary, switch_row};
use crate::keys;
use crate::picker::Dismissed;
use crate::platform::{self, PathAnswer, Refusal};
use crate::replay::{probe, probing};
use crate::shell::AppLibrary;
use crate::tasks::dates;
use crate::theme::Theme;

/// What a keystroke means to the hotkey recorder.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Heard {
    /// A modifier by itself. The recorder waits for the key.
    Modifier,
    Cancel,
    Hotkey(Hotkey),
    /// No Ctrl, Alt, or Win, or a key a hotkey cannot end in.
    Refused,
}

fn hear(keystroke: &Keystroke) -> Heard {
    let held = keystroke.modifiers;
    match keystroke.key.as_str() {
        "escape" => Heard::Cancel,
        "control" | "ctrl" | "alt" | "shift" | "platform" | "win" | "super" | "cmd"
        | "function" | "fn" => Heard::Modifier,
        key => HotkeyKey::named(key)
            .and_then(|key| {
                let mods = Mods {
                    ctrl: held.control,
                    alt: held.alt,
                    shift: held.shift,
                    win: held.platform,
                };
                Hotkey::new(mods, key)
            })
            .map_or(Heard::Refused, Heard::Hotkey),
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Recorder {
    Idle,
    Listening,
    /// Still listening, after a combination the model refused.
    Refused,
}

/// Which backup or restore job is running.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Busy {
    Backup,
    Read,
    Restore,
}

impl Busy {
    fn text(self) -> &'static str {
        match self {
            Busy::Backup => "Backing up\u{2026}",
            Busy::Read => "Reading the backup\u{2026}",
            Busy::Restore => "Restoring\u{2026}",
        }
    }
}

/// What the popover shows besides the companion settings.
enum Mode {
    Idle,
    /// A backup, a read of a backup, or a restore is running.
    Busy(Busy),
    /// A backup's date and counts, waiting for a yes or a cancel.
    Confirm {
        zip: PathBuf,
        info: RestoreInfo,
    },
}

/// What the last backup or restore did, under the buttons.
struct Notice {
    text: SharedString,
    problem: bool,
    probe: &'static str,
}

/// The backup and restore jobs and what they last said. One lives on the
/// shell, so a popover reopened mid-job keeps its busy line and both buttons
/// disabled, and the result shows when the job ends.
pub struct SettingsJobs {
    writer: Writer,
    data_dir: PathBuf,
    mode: Mode,
    notice: Option<Notice>,
    /// What a replay's backup or restore step answered, used in place of
    /// the real picker.
    answered: Option<PathAnswer>,
}

impl SettingsJobs {
    pub fn new(writer: Writer, data_dir: PathBuf) -> SettingsJobs {
        SettingsJobs {
            writer,
            data_dir,
            mode: Mode::Idle,
            notice: None,
            answered: None,
        }
    }

    fn mode(&self) -> &Mode {
        &self.mode
    }

    fn notice(&self) -> Option<&Notice> {
        self.notice.as_ref()
    }

    fn busy(&self) -> bool {
        matches!(self.mode, Mode::Busy(_))
    }

    /// Whether a restore is preparing and the restart has not been decided.
    pub fn restoring(&self) -> bool {
        matches!(self.mode, Mode::Busy(Busy::Restore))
    }

    /// Answers the picker the next backup or restore click would open.
    pub fn answer_picker(&mut self, picked: PathAnswer) {
        self.answered = Some(picked);
    }

    /// Says the dialog failed to open, rather than leave the click
    /// unanswered.
    fn dialog_failed(&mut self, dialog: &str, error: String, cx: &mut Context<Self>) {
        let text = format!("Couldn't open the {dialog} dialog: {error}");
        if probing(cx) {
            println!("dialog-failed text={text:?}");
        }
        self.notice = Some(Notice {
            text: text.into(),
            problem: true,
            probe: "settings-dialog-error",
        });
        cx.notify();
    }

    fn backup_picked(&mut self, picked: PathAnswer, cx: &mut Context<Self>) {
        match picked {
            Ok(path) => self.start_backup(path, cx),
            Err(error) => self.dialog_failed("save", error, cx),
        }
    }

    fn restore_picked(&mut self, picked: PathAnswer, cx: &mut Context<Self>) {
        match picked {
            Ok(path) => self.read_restore(path, cx),
            Err(error) => self.dialog_failed("file", error, cx),
        }
    }

    fn backup_now(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.mode, Mode::Idle) {
            return;
        }
        if let Some(picked) = self.answered.take() {
            self.backup_picked(picked, cx);
            return;
        }
        if probing(cx) {
            eprintln!("replay: the backup picker opens only for a backup step");
            return;
        }
        let name = default_backup_name(Clock::today(cx));
        let folder = std::env::var_os("USERPROFILE")
            .map(|home| PathBuf::from(home).join("Documents"))
            .unwrap_or_else(|| self.data_dir.clone());
        let picked = cx.prompt_for_new_path(&folder, Some(&name));
        cx.spawn(async move |jobs, cx| {
            if let Some(picked) = platform::dialog_answer(picked.await) {
                let _ = jobs.update(cx, |jobs, cx| jobs.backup_picked(picked, cx));
            }
        })
        .detach();
    }

    fn start_backup(&mut self, zip: PathBuf, cx: &mut Context<Self>) {
        self.mode = Mode::Busy(Busy::Backup);
        self.notice = None;
        let writer = self.writer.clone();
        let data_dir = self.data_dir.clone();
        let created_at = Clock::now(cx);
        let shown = zip.display().to_string();
        let task = cx
            .background_executor()
            .spawn(async move { writer.backup(&data_dir, &zip, created_at) });
        cx.spawn(async move |jobs, cx| {
            let result = task.await;
            let _ = jobs.update(cx, |jobs, cx| {
                jobs.mode = Mode::Idle;
                jobs.notice = Some(match &result {
                    Ok(summary) => {
                        if probing(cx) {
                            println!(
                                "backup spaces={} images={} bytes={} zip={shown}",
                                summary.spaces, summary.images, summary.bytes
                            );
                        }
                        Notice {
                            text: format!(
                                "Backed up {} Spaces and {} images ({}).",
                                summary.spaces,
                                summary.images,
                                bytes_text(summary.bytes)
                            )
                            .into(),
                            problem: false,
                            probe: "settings-backup-done",
                        }
                    }
                    Err(error) => backup_failed(error, cx),
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn restore_now(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.mode, Mode::Idle) {
            return;
        }
        if let Some(picked) = self.answered.take() {
            self.restore_picked(picked, cx);
            return;
        }
        if probing(cx) {
            eprintln!("replay: the restore picker opens only for a restore step");
            return;
        }
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Restore".into()),
        });
        cx.spawn(async move |jobs, cx| {
            let picked = platform::dialog_answer(picked.await)
                .and_then(|paths| paths.map(|paths| paths.into_iter().next()).transpose());
            if let Some(picked) = picked {
                let _ = jobs.update(cx, |jobs, cx| jobs.restore_picked(picked, cx));
            }
        })
        .detach();
    }

    fn read_restore(&mut self, zip: PathBuf, cx: &mut Context<Self>) {
        self.mode = Mode::Busy(Busy::Read);
        self.notice = None;
        let shown_zip = zip.clone();
        let task = cx
            .background_executor()
            .spawn(async move { read_backup_info(&zip) });
        cx.spawn(async move |jobs, cx| {
            let result = task.await;
            let _ = jobs.update(cx, |jobs, cx| {
                match result {
                    Ok(info) => {
                        if probing(cx) {
                            println!(
                                "restore-info spaces={} images={} created_at={}",
                                info.spaces,
                                info.images,
                                info.created_at.as_millis()
                            );
                        }
                        jobs.mode = Mode::Confirm {
                            zip: shown_zip,
                            info,
                        };
                    }
                    Err(error) => {
                        let reason = restore_reason(&error);
                        if probing(cx) {
                            println!("restore-refused reason={reason}");
                        }
                        jobs.mode = Mode::Idle;
                        jobs.notice = Some(Notice {
                            text: format!("Restore failed: {reason}").into(),
                            problem: true,
                            probe: "settings-restore-error",
                        });
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn confirm_restore(&mut self, cx: &mut Context<Self>) {
        let Mode::Confirm { zip, .. } = &self.mode else {
            return;
        };
        let zip = zip.clone();
        self.mode = Mode::Busy(Busy::Restore);
        self.notice = None;
        let writer = self.writer.clone();
        let data_dir = self.data_dir.clone();
        let task = cx.background_executor().spawn(async move {
            prepare_restore(&zip, &data_dir)?;
            // The restore keeps this data aside, so give its last changes
            // their chance to reach the file before the folder is renamed.
            let _ = writer.flush(Duration::from_secs(2));
            if let Err(error) = restart_self() {
                let reason = match cancel_restore(&data_dir) {
                    Ok(()) => error.to_string(),
                    Err(cancel) => {
                        format!("{error}; could not cancel the prepared restore: {cancel}")
                    }
                };
                return Err(RestoreError::Io { reason });
            }
            Ok::<(), RestoreError>(())
        });
        cx.spawn(async move |jobs, cx| match task.await {
            Ok(()) => {
                cx.update(|cx| cx.quit());
            }
            Err(error) => {
                let reason = restore_reason(&error);
                let _ = jobs.update(cx, |jobs, cx| {
                    jobs.mode = Mode::Idle;
                    jobs.notice = Some(Notice {
                        text: format!("Restore failed: {reason}").into(),
                        problem: true,
                        probe: "settings-restore-error",
                    });
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn cancel_confirm(&mut self, cx: &mut Context<Self>) {
        self.mode = Mode::Idle;
        self.notice = None;
        cx.notify();
    }
}

pub struct SettingsPanel {
    library: Entity<AppLibrary>,
    float: Entity<Float>,
    jobs: Entity<SettingsJobs>,
    recorder: Recorder,
    /// The Calendars section, M18's own block.
    calendars: Option<Entity<CalendarSettings>>,
    _keys: Subscription,
    /// Around the panel, so `Ctrl+,` can give it the keys and `Tab` and the
    /// arrows go on to its first control.
    focus: FocusHandle,
    storage: Storage,
}

impl EventEmitter<Dismissed> for SettingsPanel {}

impl Focusable for SettingsPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl SettingsPanel {
    pub fn new(
        library: Entity<AppLibrary>,
        float: Entity<Float>,
        jobs: Entity<SettingsJobs>,
        window: &mut Window,
        cx: &mut Context<SettingsPanel>,
    ) -> SettingsPanel {
        cx.observe(&library, |_, _, cx| cx.notify()).detach();
        // The hotkey's status changes after the record does, once the
        // controller has tried to register it.
        cx.observe(&float, |_, _, cx| cx.notify()).detach();
        // The jobs outlive this popover, so a reopened one draws their state.
        cx.observe(&jobs, |_, _, cx| cx.notify()).detach();
        let calendars = crate::calendars::get(cx).map(|calendars| {
            let library = library.clone();
            cx.new(|cx| CalendarSettings::new(calendars, library, window, cx))
        });
        SettingsPanel {
            library,
            float,
            jobs,
            recorder: Recorder::Idle,
            calendars,
            _keys: Self::watch_keys(window.window_handle(), cx),
            focus: cx.focus_handle(),
            storage: Storage::measure(cx),
        }
    }
    /// Ahead of every key binding, so `Ctrl+1` while recording is a
    /// hotkey and not a page change. `Escape` closes the popover when the
    /// recorder is idle, and cancels the restore confirm.
    fn watch_keys(main: AnyWindowHandle, cx: &mut Context<SettingsPanel>) -> Subscription {
        let panel = cx.entity().downgrade();
        cx.intercept_keystrokes(move |event, window, cx| {
            if window.window_handle() != main {
                return;
            }
            let Some(panel) = panel.upgrade() else {
                return;
            };
            if panel.update(cx, |panel, cx| panel.key(&event.keystroke, cx)) {
                cx.stop_propagation();
            }
        })
    }

    /// Whether the panel took the keystroke.
    fn key(&mut self, keystroke: &Keystroke, cx: &mut Context<SettingsPanel>) -> bool {
        let escape = keystroke.key == "escape" && !keystroke.modifiers.modified();
        let (confirming, restoring) = {
            let jobs = self.jobs.read(cx);
            (
                matches!(jobs.mode(), Mode::Confirm { .. }),
                jobs.restoring(),
            )
        };
        if confirming {
            if escape {
                self.jobs.update(cx, |jobs, cx| jobs.cancel_confirm(cx));
            }
            return escape;
        }
        // The restore is about to restart Focus; until that is decided the
        // panel stays so the user cannot leave a prepared restore behind.
        if restoring {
            return escape;
        }
        if self.recorder == Recorder::Idle {
            if escape {
                cx.emit(Dismissed);
            }
            return escape;
        }
        match hear(keystroke) {
            Heard::Modifier => return true,
            Heard::Cancel => self.recorder = Recorder::Idle,
            Heard::Refused => self.recorder = Recorder::Refused,
            Heard::Hotkey(hotkey) => {
                self.recorder = Recorder::Idle;
                self.library.update(cx, |library, cx| {
                    library.set_companion(library.companion().with_hotkey(hotkey));
                    cx.notify();
                });
            }
        }
        cx.notify();
        true
    }

    fn toggle_companion(&mut self, cx: &mut Context<SettingsPanel>) {
        self.recorder = Recorder::Idle;
        self.library.update(cx, |library, cx| {
            let record = library.companion();
            library.set_companion(record.with_enabled(!record.enabled()));
            cx.notify();
        });
    }

    fn toggle_recording(&mut self, cx: &mut Context<SettingsPanel>) {
        self.recorder = match self.recorder {
            Recorder::Idle => Recorder::Listening,
            Recorder::Listening | Recorder::Refused => Recorder::Idle,
        };
        cx.notify();
    }

    /// The line under the hotkey: what the recorder wants, or how the
    /// hotkey stands with Windows. A problem has its own probe.
    fn status(&self, enabled: bool, cx: &App) -> Option<(&'static str, Option<&'static str>)> {
        match self.recorder {
            Recorder::Listening => return Some(("Press the new shortcut. Esc cancels.", None)),
            Recorder::Refused => {
                return Some((
                    "Use Ctrl, Alt, or Win with a letter, digit, F key, or Space.",
                    Some("settings-hotkey-refused"),
                ));
            }
            Recorder::Idle if !enabled => return None,
            Recorder::Idle => {}
        }
        match self.float.read(cx).hotkey_status() {
            HotkeyStatus::Off => None,
            HotkeyStatus::Active | HotkeyStatus::Pretend => {
                Some(("Opens capture from any app.", None))
            }
            HotkeyStatus::Refused(Refusal::Taken) => {
                Some(("Used by another app", Some("settings-hotkey-problem")))
            }
            HotkeyStatus::Refused(Refusal::Failed(_)) => Some((
                "Windows refused this shortcut",
                Some("settings-hotkey-problem"),
            )),
        }
    }

    fn normal(&self, keys: bool, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let companion = self.library.read(cx).companion();
        let enabled = companion.enabled();
        let listening = self.recorder != Recorder::Idle;
        let hotkey: SharedString = match listening {
            true => "Press keys".into(),
            false => companion.hotkey().to_string().into(),
        };
        let hover = theme.hover;
        let hotkey_row = keys::disabled(
            keys::tab_stop(
                div().id("settings-hotkey"),
                Role::Button,
                format!("Shortcut, {hotkey}"),
                theme,
            ),
            !enabled,
        )
        .relative()
        .flex()
        .items_center()
        .justify_between()
        .h(px(32.))
        .px(px(8.))
        .rounded(px(6.))
        .child(probe("settings-hotkey", 0))
        .child("Shortcut")
        .child(
            div()
                .px(px(8.))
                .py(px(2.))
                .rounded(px(4.))
                .border_1()
                .border_color(if listening {
                    theme.accent
                } else {
                    theme.border
                })
                .text_size(px(12.))
                .child(hotkey),
        )
        .map(|row| match enabled {
            true => row
                .hover(move |s| s.bg(hover))
                .on_click(cx.listener(|panel, _, _, cx| panel.toggle_recording(cx))),
            false => row.text_color(theme.muted),
        });
        let status = self.status(enabled, cx).map(|(text, problem)| {
            div()
                .relative()
                .mx(px(8.))
                .mb(px(4.))
                .text_size(px(12.))
                .map(|line| match problem {
                    Some(name) => line
                        .px(px(6.))
                        .py(px(3.))
                        .rounded(px(4.))
                        .bg(theme.warning)
                        .text_color(theme.warning_text)
                        .child(probe(name, 0)),
                    None => line.text_color(theme.muted),
                })
                .child(text)
        });
        // Read the job state before building the element, so the listeners
        // below can borrow `cx` again.
        let (busy, busy_text, notice) = {
            let jobs = self.jobs.read(cx);
            let busy = jobs.busy();
            let busy_text = match jobs.mode() {
                Mode::Busy(state) => Some(state.text()),
                _ => None,
            };
            let notice = jobs.notice().map(|notice| {
                div()
                    .relative()
                    .mx(px(8.))
                    .mb(px(4.))
                    .px(px(6.))
                    .py(px(4.))
                    .rounded(px(4.))
                    .text_size(px(12.))
                    .map(|line| match notice.problem {
                        true => line.bg(theme.warning).text_color(theme.warning_text),
                        false => line.text_color(theme.muted),
                    })
                    .child(probe(notice.probe, 0))
                    .child(notice.text.clone())
            });
            (busy, busy_text, notice)
        };
        div()
            .id("settings")
            .role(Role::Dialog)
            .aria_label("Settings")
            .track_focus(&self.focus)
            .relative()
            .when(keys, |panel| panel.child(probe("settings-keys", 0)))
            .w(px(280.))
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(
                switch_row("settings-companion", "Floating companion", enabled, theme)
                    .on_click(cx.listener(|panel, _, _, cx| panel.toggle_companion(cx))),
            )
            .child(hotkey_row)
            .children(status)
            .child(div().h(px(1.)).mx(px(8.)).my(px(6.)).bg(theme.border))
            .child(
                div()
                    .px(px(8.))
                    .pb(px(2.))
                    .text_size(px(11.))
                    .text_color(theme.muted)
                    .child("Backup"),
            )
            .child(
                keys::disabled(
                    secondary("settings-backup", "Back up now\u{2026}", theme),
                    busy,
                )
                .w_full()
                .when(!busy, |button| {
                    button.on_click(cx.listener(|panel, _, _, cx| {
                        panel.jobs.update(cx, |jobs, cx| jobs.backup_now(cx))
                    }))
                })
                .when(busy, |button| button.text_color(theme.muted)),
            )
            .child(
                keys::disabled(
                    secondary("settings-restore", "Restore from backup\u{2026}", theme),
                    busy,
                )
                .w_full()
                .when(!busy, |button| {
                    button.on_click(cx.listener(|panel, _, _, cx| {
                        panel.jobs.update(cx, |jobs, cx| jobs.restore_now(cx))
                    }))
                })
                .when(busy, |button| button.text_color(theme.muted)),
            )
            .children(busy_text.map(|text| {
                div()
                    .relative()
                    .px(px(8.))
                    .py(px(4.))
                    .text_size(px(12.))
                    .text_color(theme.muted)
                    .child(probe("settings-busy", 0))
                    .child(text)
            }))
            .children(notice)
            .child(self.storage_section(theme, cx))
            .children(self.calendars.clone())
            .into_any_element()
    }

    fn confirm(&self, info: RestoreInfo, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let at = platform::local_time(info.created_at);
        let when = dates::moment(at.day, at.hour, at.minute, Clock::today(cx));
        let folder = self
            .jobs
            .read(cx)
            .data_dir
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Focus".into());
        div()
            .id("settings-confirm")
            .role(Role::AlertDialog)
            .aria_label("Restore this backup?")
            .track_focus(&self.focus)
            .w(px(300.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .relative()
            .child(probe("settings-restore-confirm", 0))
            .child(div().text_size(px(14.)).child("Restore this backup?"))
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(theme.muted)
                    .child(format!(
                        "{when} \u{b7} Spaces: {} \u{b7} Images: {}",
                        info.spaces, info.images
                    )),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(theme.muted)
                    .child(format!(
                        "Your current data is kept on this PC in a folder beside Focus's data \
                         folder, named \"{folder}-before-restore-<time>\". Nothing is deleted. \
                         Focus closes and reopens."
                    )),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(6.))
                    .child(
                        secondary("settings-restore-cancel", "Cancel", theme).on_click(
                            cx.listener(|panel, _, _, cx| {
                                panel.jobs.update(cx, |jobs, cx| jobs.cancel_confirm(cx))
                            }),
                        ),
                    )
                    .child(
                        primary("settings-restore-yes", "Restore and restart", theme).on_click(
                            cx.listener(|panel, _, _, cx| {
                                panel.jobs.update(cx, |jobs, cx| jobs.confirm_restore(cx))
                            }),
                        ),
                    ),
            )
            .into_any_element()
    }
}

fn bytes_text(bytes: u64) -> String {
    const KB: u64 = 1024;
    const MB: u64 = KB * 1024;
    match bytes {
        bytes if bytes >= MB => format!("{:.1} MB", bytes as f64 / MB as f64),
        bytes if bytes >= KB => format!("{:.1} KB", bytes as f64 / KB as f64),
        bytes => format!("{bytes} bytes"),
    }
}

fn backup_failed(error: &BackupError, cx: &App) -> Notice {
    let reason = match error {
        BackupError::Busy => "another backup or restore is already running".into(),
        BackupError::Failed { reason } | BackupError::Io { reason } => reason.clone(),
        BackupError::Stopped => "Focus stopped saving, so the backup stopped.".into(),
    };
    if probing(cx) {
        println!("backup-refused reason={reason}");
    }
    Notice {
        text: format!("Backup failed: {reason}").into(),
        problem: true,
        probe: "settings-backup-error",
    }
}

fn restore_reason(error: &RestoreError) -> String {
    match error {
        RestoreError::Busy => "another backup or restore is already running".into(),
        RestoreError::Io { reason }
        | RestoreError::InvalidArchive { reason }
        | RestoreError::InvalidManifest { reason }
        | RestoreError::CorruptDatabase { reason } => reason.clone(),
        RestoreError::TooNew { found, supported } => format!(
            "this backup is from a newer Focus (schema {found}; this Focus supports {supported})"
        ),
        RestoreError::BadImageHash { entry } => {
            format!("the image {entry} in the backup is damaged")
        }
    }
}

// ---- Storage (M17a) -------------------------------------------------------

/// What Settings' Storage section shows: what the data folder's images and
/// kept PDFs take, measured off the main thread as the popover opens.
struct Storage {
    images: Option<u64>,
    pdfs: Option<u64>,
    /// The copy whose **Remove** was pressed once and waits for a second
    /// press. Nothing is removed without asking.
    armed: Option<focus_model::ImageHash>,
}

impl Storage {
    fn measure(cx: &mut Context<SettingsPanel>) -> Storage {
        let images = cx.global::<crate::pdf::PdfDataDir>().0.join("images");
        let pdfs = cx.global::<crate::pdf::PdfFiles>().0.dir().to_owned();
        let sizes = cx.background_executor().spawn(async move {
            (
                focus_store::folder_size(&images),
                focus_store::folder_size(&pdfs),
            )
        });
        cx.spawn(async move |panel, cx| {
            let (images, pdfs) = sizes.await;
            let _ = panel.update(cx, |panel, cx| {
                panel.storage.images = Some(images);
                panel.storage.pdfs = Some(pdfs);
                cx.notify();
            });
        })
        .detach();
        Storage {
            images: None,
            pdfs: None,
            armed: None,
        }
    }
}

impl SettingsPanel {
    /// Storage: what imported images and kept PDFs take, each kept copy with
    /// its size, when it was last opened, and a button that removes it after
    /// a second press. A copy no note has used in 90 days says so.
    fn storage_section(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let library = self.library.read(cx);
        let now = Clock::now(cx);
        let copies = library.kept_copies();
        let offered: std::collections::BTreeSet<_> = library
            .copies_to_offer(now)
            .into_iter()
            .map(|copy| copy.hash)
            .collect();
        let size = |bytes: Option<u64>| bytes.map_or("…".to_owned(), bytes_text);
        let summary = format!(
            "Images {}. Kept PDFs {} in {} {}.",
            size(self.storage.images),
            size(self.storage.pdfs),
            copies.len(),
            if copies.len() == 1 { "copy" } else { "copies" }
        );
        let today = Clock::today(cx);
        let mut rows: Vec<AnyElement> = vec![];
        for (ix, copy) in copies.iter().enumerate() {
            let name = copy
                .notes
                .iter()
                .filter_map(|id| library.space(*id))
                .find_map(|space| space.title().map(|t| t.as_str().to_owned()))
                .unwrap_or_else(|| "Untitled".into());
            let opened = copy.opened_at.map_or("never opened".to_owned(), |at| {
                let day = platform::local_day(focus_model::Timestamp::from_millis(at));
                format!("opened {}", dates::chip(day, today))
            });
            let unused = offered.contains(&copy.hash);
            let armed = self.storage.armed == Some(copy.hash);
            let hash = copy.hash;
            let hover = theme.hover;
            let detail = format!(
                "{}, {opened}{}",
                bytes_text(copy.size),
                if unused { ", unused for 90 days" } else { "" }
            );
            let remove = keys::tab_stop(
                div().id(("storage-remove", ix)),
                Role::Button,
                if armed {
                    "Remove this copy now"
                } else {
                    "Remove copy"
                },
                theme,
            )
            .relative()
            .flex_none()
            .px(px(6.))
            .py(px(2.))
            .rounded(px(4.))
            .border_1()
            .border_color(if armed { theme.accent } else { theme.border })
            .hover(move |s| s.bg(hover))
            .child(if armed { "Remove?" } else { "Remove" })
            .child(probe("storage-remove", ix))
            .on_click(cx.listener(move |panel, _, _, cx| panel.remove_copy(hash, cx)));
            rows.push(
                div()
                    .relative()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .px(px(8.))
                    .py(px(2.))
                    .text_size(px(12.))
                    .child(probe("storage-copy", ix))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().child(name))
                            .child(div().text_color(theme.muted).child(detail)),
                    )
                    .child(remove)
                    .into_any_element(),
            );
        }
        let offer = (!offered.is_empty()).then(|| {
            div()
                .px(px(8.))
                .text_size(px(12.))
                .text_color(theme.muted)
                .child(format!(
                    "{} {} no note has used in 90 days. Remove them below if you like.",
                    offered.len(),
                    if offered.len() == 1 { "copy" } else { "copies" }
                ))
        });
        div()
            .relative()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(div().h(px(1.)).mx(px(8.)).my(px(6.)).bg(theme.border))
            .child(
                div()
                    .px(px(8.))
                    .pb(px(2.))
                    .text_size(px(11.))
                    .text_color(theme.muted)
                    .child("Storage"),
            )
            .child(
                div()
                    .relative()
                    .px(px(8.))
                    .text_size(px(12.))
                    .child(probe("storage-summary", 0))
                    .child(summary),
            )
            .children(offer)
            .child(
                div()
                    .id("storage-copies")
                    .flex()
                    .flex_col()
                    .max_h(px(180.))
                    .overflow_y_scroll()
                    .children(rows),
            )
            .into_any_element()
    }

    /// The first press arms **Remove**, and the second removes the copy:
    /// each note that kept it links to the file it came from again, and the
    /// file goes once that has committed.
    fn remove_copy(&mut self, hash: focus_model::ImageHash, cx: &mut Context<Self>) {
        if self.storage.armed != Some(hash) {
            self.storage.armed = Some(hash);
            cx.notify();
            return;
        }
        self.storage.armed = None;
        let notes: Vec<_> = self
            .library
            .read(cx)
            .pdfs()
            .filter(|pdf| pdf.is_kept() && pdf.hash() == hash)
            .map(|pdf| pdf.space())
            .collect();
        let mut freed = None;
        self.library.update(cx, |library, cx| {
            for note in notes {
                if let Ok(Some(gone)) = library.remove_pdf_copy(note) {
                    freed = Some(gone);
                }
            }
            cx.notify();
        });
        if let Some(hash) = freed {
            let size = cx
                .global::<crate::pdf::PdfFiles>()
                .0
                .size(hash)
                .unwrap_or(0);
            if let Some(pdfs) = &mut self.storage.pdfs {
                *pdfs = pdfs.saturating_sub(size);
            }
            crate::pdf::remove_copy_file(hash, self.library.clone(), cx);
        }
        cx.notify();
    }
}

impl Render for SettingsPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.global::<Theme>();
        let keys = self.focus.contains_focused(window, cx);
        let confirm = match self.jobs.read(cx).mode() {
            Mode::Confirm { info, .. } => Some(*info),
            _ => None,
        };
        match confirm {
            Some(info) => self.confirm(info, &theme, cx).into_any_element(),
            None => self.normal(keys, &theme, cx).into_any_element(),
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Keystroke, Modifiers, OperatingSystem};

    use super::*;

    fn heard(key: &str) -> Heard {
        hear(&Keystroke::parse_with_os(key, OperatingSystem::Windows).unwrap())
    }

    fn hotkey(key: &str) -> String {
        match heard(key) {
            Heard::Hotkey(hotkey) => hotkey.to_string(),
            other => panic!("{key} was heard as {other:?}"),
        }
    }

    #[test]
    fn every_key_a_hotkey_can_end_in_is_recorded_with_ctrl() {
        for key in HotkeyKey::all() {
            let name = key.to_string();
            assert_eq!(
                hotkey(&format!("ctrl-{}", name.to_lowercase())),
                format!("Ctrl+{name}")
            );
        }
        assert_eq!(HotkeyKey::all().count(), 26 + 10 + 24 + 1);
    }

    #[test]
    fn each_modifier_is_recorded_in_canonical_order() {
        assert_eq!(hotkey("ctrl-shift-k"), "Ctrl+Shift+K");
        assert_eq!(hotkey("alt-f9"), "Alt+F9");
        assert_eq!(hotkey("win-space"), "Win+Space");
        assert_eq!(hotkey("shift-win-alt-ctrl-1"), "Ctrl+Alt+Shift+Win+1");
    }

    #[test]
    fn a_key_without_ctrl_alt_or_win_or_outside_the_set_is_refused() {
        for key in [
            "k",
            "shift-k",
            "f5",
            "space",
            "ctrl-enter",
            "ctrl-tab",
            "alt-left",
            "ctrl-backspace",
            "ctrl-,",
        ] {
            assert_eq!(heard(key), Heard::Refused, "{key}");
        }
    }

    #[test]
    fn escape_cancels_with_or_without_modifiers() {
        assert_eq!(heard("escape"), Heard::Cancel);
        assert_eq!(heard("ctrl-escape"), Heard::Cancel);
    }

    #[test]
    fn a_modifier_by_itself_is_not_a_candidate() {
        for (key, modifiers) in [
            ("control", Modifiers::control()),
            ("alt", Modifiers::alt()),
            ("shift", Modifiers::shift()),
            ("platform", Modifiers::command()),
        ] {
            let keystroke = Keystroke {
                modifiers,
                key: key.into(),
                key_char: None,
            };
            assert_eq!(hear(&keystroke), Heard::Modifier, "{key}");
        }
    }
}
