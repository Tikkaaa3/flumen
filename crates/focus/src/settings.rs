//! The Settings page, which the rail's gear and `Ctrl+,` open in the content
//! area: General (the appearance, the floating companion's switch and its
//! hotkey), Focus timer (what the Focus page's gear changes), Calendars,
//! Your data (back up, restore, and export all notes), and Storage, down its
//! left side. It writes the `Companion`
//! record, the timer's `Prefs`, and the appearance; `Float` makes Windows
//! match the companion. The shell makes one each time the page opens, while
//! the backup and restore jobs live on the shell so a reopened page sees
//! them.

use std::path::PathBuf;
use std::time::Duration;

use focus_model::{Hotkey, HotkeyKey, Mods, Prefs, ReminderMode};
use focus_store::{
    BackupError, RestoreError, RestoreInfo, Writer, cancel_restore, default_backup_name,
    prepare_restore, read_backup_info, restart_self,
};
use gpui::{
    AnyElement, AnyWindowHandle, App, Context, Entity, EventEmitter, FocusHandle, Focusable,
    Keystroke, PathPromptOptions, Role, SharedString, Subscription, Toggled, Window, div,
    prelude::*, px,
};

use crate::calendars::settings::CalendarSettings;
use crate::clock::Clock;
use crate::float::{Float, HotkeyStatus};
use crate::images::Images;
use crate::focus_page::{primary, secondary};
use crate::keys;
use crate::mcp::LocalAiSettings;
use crate::picker::Dismissed;
use crate::platform::{self, PathAnswer, Refusal};
use crate::replay::{probe, probing};
use crate::shell::AppLibrary;
use crate::tasks::dates;
use crate::theme::{self, Appearance, Theme, ToolbarStyle};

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

/// Which backup, restore, or export job is running.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Busy {
    Backup,
    Read,
    Restore,
    Export,
}

impl Busy {
    fn text(self) -> &'static str {
        match self {
            Busy::Backup => "Backing up\u{2026}",
            Busy::Read => "Reading the backup\u{2026}",
            Busy::Restore => "Restoring\u{2026}",
            Busy::Export => "Exporting notes\u{2026}",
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

    /// **Export all notes...**: the folder dialog, then every note goes out
    /// as files into a new folder inside the one picked.
    fn export_all_now(
        &mut self,
        owner: Option<platform::Hwnd>,
        library: Entity<AppLibrary>,
        cx: &mut Context<Self>,
    ) {
        if !matches!(self.mode, Mode::Idle) {
            return;
        }
        if let Some(picked) = self.answered.take() {
            self.export_all_picked(picked, library, cx);
            return;
        }
        if probing(cx) {
            eprintln!("replay: the export folder dialog opens only for an answer step");
            return;
        }
        let answer = platform::pick_folder(owner);
        cx.spawn(async move |jobs, cx| {
            let picked = answer.recv().await;
            let _ = jobs.update(cx, |jobs, cx| match picked {
                Ok(Ok(Some(folder))) => jobs.export_all_picked(Ok(folder), library, cx),
                Ok(Err(error)) => jobs.dialog_failed("folder", error, cx),
                Ok(Ok(None)) | Err(_) => {}
            });
        })
        .detach();
    }

    fn export_all_picked(
        &mut self,
        picked: PathAnswer,
        library: Entity<AppLibrary>,
        cx: &mut Context<Self>,
    ) {
        let into = match picked {
            Ok(into) => into,
            Err(error) => return self.dialog_failed("folder", error, cx),
        };
        let Some(images) = cx.try_global::<Images>().map(|images| images.0.clone()) else {
            return;
        };
        self.mode = Mode::Busy(Busy::Export);
        self.notice = None;
        let plan = crate::export_all::plan(library.read(cx), &self.data_dir);
        let writer = self.writer.clone();
        let today = Clock::today(cx);
        let task = cx
            .background_executor()
            .spawn(crate::export_all::run(plan, writer, images, into, today));
        cx.spawn(async move |jobs, cx| {
            let result = task.await;
            let _ = jobs.update(cx, |jobs, cx| {
                jobs.mode = Mode::Idle;
                jobs.notice = Some(match result {
                    Ok(done) => {
                        if probing(cx) {
                            println!(
                                "export-all notes={} images={} pdfs={} failed={:?} folder={}",
                                done.notes,
                                done.images,
                                done.pdfs,
                                done.failed,
                                done.folder.display()
                            );
                        }
                        Notice {
                            text: exported_text(&done).into(),
                            problem: !done.failed.is_empty(),
                            probe: "settings-export-done",
                        }
                    }
                    Err(reason) => Notice {
                        text: format!("Export failed: {reason}").into(),
                        problem: true,
                        probe: "settings-export-error",
                    },
                });
                cx.notify();
            });
        })
        .detach();
    }
}

/// What **Export all notes...** wrote, in one line.
fn exported_text(done: &crate::export_all::Exported) -> String {
    let count = |n: usize, one: &str, many: &str| match n {
        1 => format!("1 {one}"),
        n => format!("{n} {many}"),
    };
    let mut parts = vec![count(done.notes, "note", "notes")];
    if done.images > 0 {
        parts.push(count(done.images, "image", "images"));
    }
    if done.pdfs > 0 {
        parts.push(count(done.pdfs, "PDF", "PDFs"));
    }
    let listed = match parts.len() {
        1 => parts.remove(0),
        _ => {
            let last = parts.pop().unwrap_or_default();
            format!("{} and {last}", parts.join(", "))
        }
    };
    let mut text = format!("Exported {listed} to {}.", done.folder.display());
    if done.linked_pdfs > 0 {
        text.push_str(" Linked PDFs stay where they are on your PC.");
    }
    if !done.failed.is_empty() {
        let shown: Vec<&str> = done.failed.iter().take(4).map(String::as_str).collect();
        text.push_str(&format!(" Couldn't write {}.", shown.join("; ")));
    }
    text
}

/// The Settings page's sections, down its left side.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Section {
    #[default]
    General,
    Timer,
    Calendars,
    LocalAi,
    Backup,
    Storage,
}

impl Section {
    pub const ALL: [Section; 6] = [
        Section::General,
        Section::Timer,
        Section::Calendars,
        Section::LocalAi,
        Section::Backup,
        Section::Storage,
    ];

    fn label(self) -> &'static str {
        match self {
            Section::General => "General",
            Section::Timer => "Focus timer",
            Section::Calendars => "Calendars",
            Section::LocalAi => "Local AI (MCP)",
            Section::Backup => "Your data",
            Section::Storage => "Storage",
        }
    }

    /// Its icon in Segoe Fluent Icons.
    fn glyph(self) -> &'static str {
        match self {
            Section::General => crate::focus_page::GLYPH_SETTINGS,
            Section::Timer => "\u{E916}",
            Section::Calendars => platform::GLYPH_CALENDAR,
            Section::LocalAi => "\u{E99A}",
            Section::Backup => "\u{E895}",
            Section::Storage => "\u{EDA2}",
        }
    }
}

/// The Settings page, which the shell shows in the content area in place of
/// the page or note there, from the rail's gear or `Ctrl+,`.
pub struct SettingsPage {
    library: Entity<AppLibrary>,
    float: Entity<Float>,
    jobs: Entity<SettingsJobs>,
    recorder: Recorder,
    section: Section,
    /// The Calendars section, M18's own block.
    calendars: Option<Entity<CalendarSettings>>,
    /// The Local AI (MCP) section, M24's own block.
    local_ai: Option<Entity<LocalAiSettings>>,
    _keys: Subscription,
    /// Around the page, so `Ctrl+,` can give it the keys and `Tab` goes on
    /// to its first control.
    focus: FocusHandle,
    /// Around a restore's confirm, which takes the keys as it shows, so
    /// `Tab` goes on to Cancel.
    confirm_keys: FocusHandle,
    /// Whether the last frame showed the confirm.
    confirming: bool,
    storage: Storage,
}

impl EventEmitter<Dismissed> for SettingsPage {}

impl Focusable for SettingsPage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl SettingsPage {
    pub fn new(
        library: Entity<AppLibrary>,
        float: Entity<Float>,
        jobs: Entity<SettingsJobs>,
        section: Section,
        window: &mut Window,
        cx: &mut Context<SettingsPage>,
    ) -> SettingsPage {
        cx.observe(&library, |_, _, cx| cx.notify()).detach();
        // The hotkey's status changes after the record does, once the
        // controller has tried to register it.
        cx.observe(&float, |_, _, cx| cx.notify()).detach();
        // The jobs outlive this page, so a reopened one draws their state.
        cx.observe(&jobs, |_, _, cx| cx.notify()).detach();
        let calendars = crate::calendars::get(cx).map(|calendars| {
            let library = library.clone();
            cx.new(|cx| CalendarSettings::new(calendars, library, window, cx))
        });
        let local_ai = crate::mcp::get(cx).map(|mcp| cx.new(|cx| LocalAiSettings::new(mcp, window, cx)));
        SettingsPage {
            library,
            float,
            jobs,
            recorder: Recorder::Idle,
            section,
            calendars,
            local_ai,
            _keys: Self::watch_keys(window.window_handle(), cx),
            focus: cx.focus_handle(),
            confirm_keys: cx.focus_handle(),
            confirming: false,
            storage: Storage::measure(cx),
        }
    }

    /// Shows `section`, as a click on its entry does.
    pub fn show(&mut self, section: Section, cx: &mut Context<SettingsPage>) {
        self.section = section;
        self.recorder = Recorder::Idle;
        cx.notify();
    }

    /// Ahead of every key binding, so `Ctrl+1` while recording is a
    /// hotkey and not a page change. `Escape` closes the page when the
    /// recorder is idle, and cancels the restore confirm.
    fn watch_keys(main: AnyWindowHandle, cx: &mut Context<SettingsPage>) -> Subscription {
        let page = cx.entity().downgrade();
        cx.intercept_keystrokes(move |event, window, cx| {
            if window.window_handle() != main {
                return;
            }
            let Some(page) = page.upgrade() else {
                return;
            };
            if page.update(cx, |page, cx| page.key(&event.keystroke, window, cx)) {
                cx.stop_propagation();
            }
        })
    }

    /// Whether the page took the keystroke.
    fn key(
        &mut self,
        keystroke: &Keystroke,
        window: &Window,
        cx: &mut Context<SettingsPage>,
    ) -> bool {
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
        // page stays so the user cannot leave a prepared restore behind.
        if restoring {
            return escape;
        }
        if self.recorder == Recorder::Idle {
            // Only while the page has the keys: an overlay on top of it
            // (search, a menu) and the Calendars link field keep their
            // own `Escape`, so it never closes the page over them.
            let typing = self
                .calendars
                .as_ref()
                .is_some_and(|calendars| calendars.read(cx).typing(window, cx))
                || self
                    .local_ai
                    .as_ref()
                    .is_some_and(|ai| ai.read(cx).typing(window, cx));
            let escape = escape && self.focus.contains_focused(window, cx) && !typing;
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

    fn toggle_companion(&mut self, cx: &mut Context<SettingsPage>) {
        self.recorder = Recorder::Idle;
        self.library.update(cx, |library, cx| {
            let record = library.companion();
            library.set_companion(record.with_enabled(!record.enabled()));
            cx.notify();
        });
    }

    fn toggle_companion_icon(&mut self, cx: &mut Context<SettingsPage>) {
        self.library.update(cx, |library, cx| {
            let record = library.companion();
            if record.enabled() {
                library.set_companion(record.with_icon_shown(!record.icon_shown()));
                cx.notify();
            }
        });
    }

    fn toggle_recording(&mut self, cx: &mut Context<SettingsPage>) {
        self.recorder = match self.recorder {
            Recorder::Idle => Recorder::Listening,
            Recorder::Listening | Recorder::Refused => Recorder::Idle,
        };
        cx.notify();
    }

    fn set_reminder_mode(&mut self, mode: ReminderMode, cx: &mut Context<SettingsPage>) {
        self.library.update(cx, |library, cx| {
            let prefs = library.prefs().with_reminder_mode(mode);
            library.set_prefs(prefs);
            cx.notify();
        });
        if !probing(cx) {
            platform::register_toasts();
        }
    }

    fn set_move_every(&mut self, minutes: u16, cx: &mut Context<SettingsPage>) {
        self.library.update(cx, |library, cx| {
            let prefs = library.prefs().with_move_every_min(minutes);
            library.set_prefs(prefs);
            cx.notify();
        });
        if minutes > 0 && !probing(cx) {
            platform::register_toasts();
        }
    }

    /// Turns the reminder's chime on or off, and plays it once on, so you
    /// hear what it will sound like.
    fn toggle_move_sound(&mut self, cx: &mut Context<SettingsPage>) {
        let on = self.library.update(cx, |library, cx| {
            let on = !library.prefs().move_sound();
            let prefs = library.prefs().with_move_sound(on);
            library.set_prefs(prefs);
            cx.notify();
            on
        });
        if on && !probing(cx) {
            platform::play_wav(crate::chime::wav());
        }
    }

    fn toggle_hold_reminders_in_focus(&mut self, cx: &mut Context<SettingsPage>) {
        self.library.update(cx, |library, cx| {
            let current = library.prefs().hold_reminders_in_focus();
            let prefs = library.prefs().with_hold_reminders_in_focus(!current);
            library.set_prefs(prefs);
            cx.notify();
        });
    }

    fn test_reminder(&self, cx: &mut Context<SettingsPage>) {
        if probing(cx) {
            return;
        }
        let mode = self.library.read(cx).prefs().reminder_mode();
        platform::register_toasts();
        platform::notify(
            platform::Badge::Bell,
            "Task reminder",
            "This is how Focus reminders will appear.",
        );
        match mode {
            ReminderMode::ToastOnly => {}
            ReminderMode::Chime => {
                platform::play_wav(crate::chime::wav());
            }
            ReminderMode::Voice => {
                platform::speak("Reminder: This is how Focus reminders sound.");
            }
        }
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

    /// The entries down the page's left side.
    fn nav(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let entries = Section::ALL.into_iter().enumerate().map(|(k, each)| {
            let on = each == self.section;
            let hover = theme.hover;
            keys::tab_stop(
                div().id(("settings-section", k)),
                Role::Tab,
                each.label(),
                theme,
            )
            .aria_selected(on)
            .relative()
            .flex()
            .items_center()
            .gap(px(10.))
            .h(px(34.))
            .px(px(10.))
            .rounded(px(8.))
            .text_size(px(13.5))
            .when(on, |entry| {
                entry
                    .bg(theme.selected)
                    .font_weight(gpui::FontWeight::SEMIBOLD)
            })
            .when(!on, |entry| {
                entry.text_color(theme.muted).hover(move |s| s.bg(hover))
            })
            .child(probe("settings-section", k))
            .child(
                div()
                    .font_family(platform::CAPTION_FONT)
                    .text_size(px(14.))
                    .child(each.glyph()),
            )
            .child(each.label())
            .cursor_pointer()
            .on_click(cx.listener(move |page, _, _, cx| page.show(each, cx)))
        });
        div()
            .id("settings-nav")
            .role(Role::TabList)
            .aria_label("Settings sections")
            .flex()
            .flex_col()
            .flex_none()
            .gap(px(2.))
            .w(px(210.))
            .h_full()
            .px(px(10.))
            .py(px(18.))
            .border_r_1()
            .border_color(theme.border)
            .child(
                div()
                    .px(px(10.))
                    .pb(px(10.))
                    .text_size(px(12.5))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(theme.muted)
                    .child("Settings"),
            )
            .children(entries)
            .into_any_element()
    }

    fn general(&self, theme: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let companion = self.library.read(cx).companion();
        let enabled = companion.enabled();
        let listening = self.recorder != Recorder::Idle;
        let hotkey: SharedString = match listening {
            true => "Press keys".into(),
            false => companion.hotkey().to_string().into(),
        };
        let chosen = theme::appearance();
        let modes = Appearance::ALL.into_iter().enumerate().map(|(k, each)| {
            let on = each == chosen;
            let hover = theme.hover;
            keys::tab_stop(
                div().id(("settings-appearance", k)),
                Role::RadioButton,
                each.label(),
                theme,
            )
            .aria_toggled(if on { Toggled::True } else { Toggled::False })
            .relative()
            .flex()
            .items_center()
            .h(px(26.))
            .px(px(12.))
            .rounded(px(6.))
            .text_size(px(12.5))
            .when(on, |mode| mode.bg(theme.selected))
            .when(!on, |mode| {
                mode.text_color(theme.muted).hover(move |s| s.bg(hover))
            })
            .child(probe("settings-appearance", k))
            .child(each.label())
            .cursor_pointer()
            .on_click(move |_, _, cx| theme::set_appearance(each, cx))
        });
        let appearance = div()
            .id("settings-appearance")
            .role(Role::RadioGroup)
            .aria_label("Appearance")
            .flex()
            .flex_none()
            .gap(px(2.))
            .p(px(3.))
            .rounded(px(9.))
            .border_1()
            .border_color(theme.border)
            .children(modes);
        let style = theme::toolbar_style();
        let styles = ToolbarStyle::ALL.into_iter().enumerate().map(|(k, each)| {
            let on = each == style;
            let hover = theme.hover;
            keys::tab_stop(
                div().id(("settings-toolbar", k)),
                Role::RadioButton,
                each.label(),
                theme,
            )
            .aria_toggled(if on { Toggled::True } else { Toggled::False })
            .relative()
            .flex()
            .items_center()
            .h(px(26.))
            .px(px(12.))
            .rounded(px(6.))
            .text_size(px(12.5))
            .when(on, |mode| mode.bg(theme.selected))
            .when(!on, |mode| {
                mode.text_color(theme.muted).hover(move |s| s.bg(hover))
            })
            .child(probe("settings-toolbar", k))
            .child(each.label())
            .cursor_pointer()
            .on_click(move |_, _, cx| theme::set_toolbar_style(each, cx))
        });
        let toolbar = div()
            .id("settings-toolbar")
            .role(Role::RadioGroup)
            .aria_label("Toolbar")
            .flex()
            .flex_none()
            .gap(px(2.))
            .p(px(3.))
            .rounded(px(9.))
            .border_1()
            .border_color(theme.border)
            .children(styles);
        let companion_switch = keys::tab_stop(
            div().id("settings-companion"),
            Role::Switch,
            "Floating companion",
            theme,
        )
        .aria_toggled(if enabled {
            Toggled::True
        } else {
            Toggled::False
        })
        .relative()
        .flex_none()
        .child(probe("settings-companion", 0))
        .child(crate::focus_page::switch(enabled, theme))
        .cursor_pointer()
        .on_click(cx.listener(|page, _, _, cx| page.toggle_companion(cx)));
        let icon_shown = companion.icon_shown();
        let icon_switch = keys::disabled(
            keys::tab_stop(
                div().id("settings-companion-icon"),
                Role::Switch,
                "Show floating icon",
                theme,
            ),
            !enabled,
        )
        .aria_toggled(if enabled && icon_shown {
            Toggled::True
        } else {
            Toggled::False
        })
        .relative()
        .flex_none()
        .when(!enabled, |sw| sw.opacity(0.45))
        .child(probe("settings-companion-icon", 0))
        .child(crate::focus_page::switch(enabled && icon_shown, theme))
        .when(enabled, |sw| {
            sw.on_click(cx.listener(|page, _, _, cx| page.toggle_companion_icon(cx)))
        });
        let hover = theme.hover;
        let change = keys::disabled(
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
        .flex_none()
        .items_center()
        .h(px(30.))
        .px(px(12.))
        .rounded(px(8.))
        .border_1()
        .border_color(if listening {
            theme.accent
        } else {
            theme.border
        })
        .text_size(px(13.))
        .child(probe("settings-hotkey", 0))
        .child(if listening { "Cancel" } else { "Change" })
        .map(|button| match enabled {
            true => button
                .hover(move |s| s.bg(hover))
                .cursor_pointer()
                .on_click(cx.listener(|page, _, _, cx| page.toggle_recording(cx))),
            false => button.text_color(theme.muted),
        });
        let shortcut = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .h(px(28.))
                    .px(px(10.))
                    .rounded(px(7.))
                    .border_1()
                    .border_color(if listening {
                        theme.accent
                    } else {
                        theme.border
                    })
                    .text_size(px(12.5))
                    .when(!enabled, |key| key.text_color(theme.muted))
                    .child(hotkey),
            )
            .child(change);
        let status = self.status(enabled, cx);
        let detail: AnyElement = match status {
            Some((text, Some(name))) => div()
                .relative()
                .mt(px(4.))
                .px(px(6.))
                .py(px(3.))
                .rounded(px(4.))
                .text_size(px(12.))
                .bg(theme.warning)
                .text_color(theme.warning_text)
                .child(probe(name, 0))
                .child(text)
                .into_any_element(),
            Some((text, None)) => detail_text(text, theme).into_any_element(),
            None => detail_text("Opens capture from any app.", theme).into_any_element(),
        };
        vec![
            setting_row(
                "Appearance",
                Some(detail_text("System follows Windows.", theme).into_any_element()),
                appearance,
                theme,
            ),
            setting_row(
                "Toolbar",
                Some(
                    detail_text(
                        "Dock: one bar at the bottom, and settings beside what you work on. Ribbon: lines under the tabs, and nothing over the note.",
                        theme,
                    )
                    .into_any_element(),
                ),
                toolbar,
                theme,
            ),
            setting_row(
                "Floating companion",
                Some(
                    detail_text(
                        "Quick capture shortcut, tray icon, and floating timer while a session runs.",
                        theme,
                    )
                    .into_any_element(),
                ),
                companion_switch,
                theme,
            ),
            setting_row(
                "Show floating icon",
                Some(
                    detail_text(
                        "Hide the floating button while keeping the capture shortcut and tray icon active.",
                        theme,
                    )
                    .into_any_element(),
                ),
                icon_switch,
                theme,
            ),
            setting_row("Capture shortcut", Some(detail), shortcut, theme),
            self.reminder_mode_row(theme, cx),
            self.hold_reminders_row(theme, cx),
            self.move_reminder_row(theme, cx),
            self.move_sound_row(theme, cx),
        ]
    }

    /// Whether the reminder to move chimes, which only means something
    /// while the reminder is on.
    fn move_sound_row(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let prefs = self.library.read(cx).prefs();
        let (on, every) = (prefs.move_sound(), prefs.move_every_min());
        let switch = keys::tab_stop(
            div().id("settings-move-sound"),
            Role::Switch,
            "Sound with the movement reminder",
            theme,
        )
        .aria_toggled(if on { Toggled::True } else { Toggled::False })
        .relative()
        .flex_none()
        .child(probe("settings-move-sound", 0))
        .child(crate::focus_page::switch(on, theme))
        .on_click(cx.listener(|page, _, _, cx| page.toggle_move_sound(cx)));
        let detail = if every == 0 {
            "Play the reminder chime with the toast. Pick how often above to turn the reminder on."
        } else {
            "Play the reminder chime with the toast, so you notice it away from the screen."
        };
        setting_row(
            "Movement reminder sound",
            Some(detail_text(detail, theme).into_any_element()),
            switch,
            theme,
        )
    }

    fn move_reminder_row(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let chosen = self.library.read(cx).prefs().move_every_min();
        let hover = theme.hover;
        let options = Prefs::MOVE_EVERY.into_iter().enumerate().map(|(k, each)| {
            let on = each == chosen;
            let label: SharedString = match each {
                0 => "Off".into(),
                n => format!("{n} min").into(),
            };
            keys::tab_stop(
                div().id(("settings-move-every", k)),
                Role::RadioButton,
                label.clone(),
                theme,
            )
            .aria_toggled(if on { Toggled::True } else { Toggled::False })
            .relative()
            .flex()
            .items_center()
            .h(px(26.))
            .px(px(10.))
            .rounded(px(6.))
            .text_size(px(12.5))
            .when(on, |opt| opt.bg(theme.selected))
            .when(!on, |opt| {
                opt.text_color(theme.muted).hover(move |s| s.bg(hover))
            })
            .child(probe("settings-move-every", k))
            .child(label)
            .cursor_pointer()
            .on_click(cx.listener(move |page, _, _, cx| page.set_move_every(each, cx)))
        });
        let group = div()
            .id("settings-move-every")
            .role(Role::RadioGroup)
            .aria_label("Movement reminder")
            .flex()
            .flex_none()
            .gap(px(2.))
            .p(px(3.))
            .rounded(px(9.))
            .border_1()
            .border_color(theme.border)
            .children(options);
        setting_row(
            "Movement reminder",
            Some(
                detail_text(
                    "A toast to stand up after this long at your desk. Five minutes away, or a Focus break, starts the count again.",
                    theme,
                )
                .into_any_element(),
            ),
            group,
            theme,
        )
    }

    fn reminder_mode_row(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let chosen = self.library.read(cx).prefs().reminder_mode();
        let hover = theme.hover;
        let label_of = |mode: ReminderMode| match mode {
            ReminderMode::ToastOnly => "Toast only",
            ReminderMode::Chime => "Chime",
            ReminderMode::Voice => "Voice",
        };
        let options = ReminderMode::ALL.into_iter().enumerate().map(|(k, each)| {
            let on = each == chosen;
            let label = label_of(each);
            keys::tab_stop(
                div().id(("settings-reminder-mode", k)),
                Role::RadioButton,
                label,
                theme,
            )
            .aria_toggled(if on { Toggled::True } else { Toggled::False })
            .relative()
            .flex()
            .items_center()
            .h(px(26.))
            .px(px(10.))
            .rounded(px(6.))
            .text_size(px(12.5))
            .when(on, |opt| opt.bg(theme.selected))
            .when(!on, |opt| {
                opt.text_color(theme.muted).hover(move |s| s.bg(hover))
            })
            .child(probe("settings-reminder-mode", k))
            .child(label)
            .cursor_pointer()
            .on_click(cx.listener(move |page, _, _, cx| page.set_reminder_mode(each, cx)))
        });
        let group = div()
            .id("settings-reminder-mode")
            .role(Role::RadioGroup)
            .aria_label("Task reminder delivery")
            .flex()
            .flex_none()
            .gap(px(2.))
            .p(px(3.))
            .rounded(px(9.))
            .border_1()
            .border_color(theme.border)
            .children(options);
        let test = keys::tab_stop(
            div().id("settings-reminder-test"),
            Role::Button,
            "Test task reminder",
            theme,
        )
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .h(px(30.))
        .px(px(10.))
        .rounded(px(8.))
        .border_1()
        .border_color(theme.border)
        .text_size(px(12.5))
        .hover(move |s| s.bg(hover))
        .child(probe("settings-reminder-test", 0))
        .child("Test")
        .cursor_pointer()
        .on_click(cx.listener(|page, _, _, cx| page.test_reminder(cx)));
        let control = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .child(group)
            .child(test);
        setting_row(
            "Task reminders",
            Some(
                detail_text(
                    "Calm text toast by default. Voice uses offline Windows speech on a background thread.",
                    theme,
                )
                .into_any_element(),
            ),
            control,
            theme,
        )
    }

    fn hold_reminders_row(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let hold = self.library.read(cx).prefs().hold_reminders_in_focus();
        let switch = keys::tab_stop(
            div().id("settings-reminder-hold"),
            Role::Switch,
            "Hold reminders during Focus",
            theme,
        )
        .aria_toggled(if hold { Toggled::True } else { Toggled::False })
        .relative()
        .flex_none()
        .child(probe("settings-reminder-hold", 0))
        .child(crate::focus_page::switch(hold, theme))
        .cursor_pointer()
        .on_click(cx.listener(|page, _, _, cx| page.toggle_hold_reminders_in_focus(cx)));
        setting_row(
            "Hold reminders during Focus",
            Some(
                detail_text(
                    "Quietly hold task reminders while a Focus interval is running, then deliver them when you pause or finish.",
                    theme,
                )
                .into_any_element(),
            ),
            switch,
            theme,
        )
    }

    fn backup(&self, theme: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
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
                    .mt(px(10.))
                    .px(px(8.))
                    .py(px(6.))
                    .rounded(px(6.))
                    .text_size(px(13.))
                    .map(|line| match notice.problem {
                        true => line.bg(theme.warning).text_color(theme.warning_text),
                        false => line.text_color(theme.muted),
                    })
                    .child(probe(notice.probe, 0))
                    .child(notice.text.clone())
                    .into_any_element()
            });
            (busy, busy_text, notice)
        };
        let job_button = |id: &'static str, label: &'static str| {
            keys::disabled(secondary(id, label, theme), busy)
                .flex_none()
                .when(busy, |button| button.text_color(theme.muted))
        };
        let backup = job_button("settings-backup", "Back up now\u{2026}").when(!busy, |button| {
            button.on_click(
                cx.listener(|page, _, _, cx| page.jobs.update(cx, |jobs, cx| jobs.backup_now(cx))),
            )
        });
        let restore =
            job_button("settings-restore", "Restore from backup\u{2026}").when(!busy, |button| {
                button.on_click(cx.listener(|page, _, _, cx| {
                    page.jobs.update(cx, |jobs, cx| jobs.restore_now(cx))
                }))
            });
        let export_all =
            job_button("settings-export-all", "Export all notes\u{2026}").when(!busy, |button| {
                button.on_click(cx.listener(|page, _, window, cx| {
                    let owner = platform::Hwnd::try_of(window);
                    let library = page.library.clone();
                    page.jobs
                        .update(cx, |jobs, cx| jobs.export_all_now(owner, library, cx))
                }))
            });
        let mut rows = vec![
            setting_row(
                "Back up now",
                Some(
                    detail_text(
                        "Everything in one file, ink, card schedules, and tasks included, for bringing back into Focus.",
                        theme,
                    )
                    .into_any_element(),
                ),
                backup,
                theme,
            ),
            setting_row(
                "Restore from backup",
                Some(
                    detail_text(
                        "Replaces everything in Focus with a backup, then restarts. Focus asks first.",
                        theme,
                    )
                    .into_any_element(),
                ),
                restore,
                theme,
            ),
            setting_row(
                "Export all notes",
                Some(
                    detail_text(
                        "Readable files in a folder you pick, for other apps and for keeping. The Inbox, ink, card schedules, and tasks stay in the backup only.",
                        theme,
                    )
                    .into_any_element(),
                ),
                export_all,
                theme,
            ),
        ];
        rows.extend(busy_text.map(|text| {
            div()
                .relative()
                .mt(px(10.))
                .text_size(px(13.))
                .text_color(theme.muted)
                .child(probe("settings-busy", 0))
                .child(text)
                .into_any_element()
        }));
        rows.extend(notice);
        rows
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
            .track_focus(&self.confirm_keys)
            .flex()
            .flex_col()
            .gap(px(8.))
            .mt(px(8.))
            .p(px(16.))
            .rounded(px(12.))
            .border_1()
            .border_color(theme.border)
            .relative()
            .child(probe("settings-restore-confirm", 0))
            .child(div().text_size(px(14.)).child("Restore this backup?"))
            .child(
                div()
                    .text_size(px(12.5))
                    .text_color(theme.muted)
                    .child(format!(
                        "{when} \u{b7} Spaces: {} \u{b7} Images: {}",
                        info.spaces, info.images
                    )),
            )
            .child(
                div()
                    .text_size(px(12.5))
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
                        secondary("settings-restore-cancel", "Cancel", theme).cursor_pointer().on_click(
                            cx.listener(|page, _, _, cx| {
                                page.jobs.update(cx, |jobs, cx| jobs.cancel_confirm(cx))
                            }),
                        ),
                    )
                    .child(
                        primary("settings-restore-yes", "Restore and restart", theme).on_click(
                            cx.listener(|page, _, _, cx| {
                                page.jobs.update(cx, |jobs, cx| jobs.confirm_restore(cx))
                            }),
                        ),
                    ),
            )
            .into_any_element()
    }
}

/// A setting's row on the page: its name and what it does on the left, and
/// its control on the right.
fn setting_row(
    title: &'static str,
    detail: Option<AnyElement>,
    control: impl IntoElement,
    theme: &Theme,
) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(px(16.))
        .min_h(px(64.))
        .py(px(8.))
        .border_b_1()
        .border_color(theme.border)
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(div().text_size(px(14.)).child(title))
                .children(detail),
        )
        .child(control)
        .into_any_element()
}

fn detail_text(text: &'static str, theme: &Theme) -> gpui::Div {
    div()
        .mt(px(2.))
        .text_size(px(12.5))
        .text_color(theme.faint)
        .child(text)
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
    fn measure(cx: &mut Context<SettingsPage>) -> Storage {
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

impl SettingsPage {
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
            .cursor_pointer()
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
            .child(
                div()
                    .relative()
                    .py(px(4.))
                    .text_size(px(13.5))
                    .text_color(theme.muted)
                    .child(probe("storage-summary", 0))
                    .child(summary),
            )
            .children(offer)
            .child(
                div()
                    .id("storage-copies")
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .mt(px(8.))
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

impl Render for SettingsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.global::<Theme>();
        let keys = self.focus.contains_focused(window, cx);
        let confirm = match self.jobs.read(cx).mode() {
            Mode::Confirm { info, .. } => Some(*info),
            _ => None,
        };
        // A backup's confirm shows in Backup, wherever the page was, and
        // takes the keys once it has drawn.
        if confirm.is_some() {
            self.section = Section::Backup;
        }
        if confirm.is_some() != self.confirming {
            self.confirming = confirm.is_some();
            if self.confirming {
                cx.defer_in(window, |page, window, cx| {
                    window.focus(&page.confirm_keys, cx)
                });
            }
        }
        let section = self.section;
        let body: Vec<AnyElement> = match (section, confirm) {
            (_, Some(info)) => vec![self.confirm(info, &theme, cx)],
            (Section::General, None) => self.general(&theme, cx),
            (Section::Timer, None) => {
                let mut rows = vec![
                    detail_text(
                        "The same settings as the gear on the Focus page. Lengths apply from the next interval.",
                        &theme,
                    )
                    .mb(px(4.))
                    .into_any_element(),
                ];
                rows.extend(crate::focus_page::timer_settings(
                    &self.library,
                    true,
                    &theme,
                    cx,
                ));
                rows
            }
            (Section::Calendars, None) => {
                let mut rows = vec![
                    detail_text(
                        "Events show above each day's tasks on the Tasks page.",
                        &theme,
                    )
                    .mb(px(10.))
                    .into_any_element(),
                ];
                rows.extend(
                    self.calendars
                        .clone()
                        .map(|calendars| calendars.into_any_element()),
                );
                rows
            }
            (Section::LocalAi, None) => self
                .local_ai
                .clone()
                .map(|ai| vec![ai.into_any_element()])
                .unwrap_or_default(),
            (Section::Backup, None) => self.backup(&theme, cx),
            (Section::Storage, None) => vec![self.storage_section(&theme, cx)],
        };
        div()
            .id("settings")
            .role(Role::Main)
            .aria_label("Settings")
            .track_focus(&self.focus)
            .relative()
            .when(keys, |page| page.child(probe("settings-keys", 0)))
            .flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(self.nav(&theme, cx))
            .child(
                div()
                    .id("settings-content")
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_y_scroll()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .max_w(px(680.))
                            .px(px(44.))
                            .pt(px(22.))
                            .pb(px(40.))
                            .child(
                                div()
                                    .mb(px(8.))
                                    .text_size(px(20.))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .child(section.label()),
                            )
                            .children(body),
                    ),
            )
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
