//! The Settings page, which the rail's gear and `Ctrl+,` open in the content
//! area: General (the appearance, the floating companion's switch and its
//! hotkey), Focus timer (what the Focus page's gear changes), Calendars,
//! Your data (back up, restore, and export all notes), and Storage, down its
//! left side. It writes the `Companion`
//! record, the timer's `Prefs`, and the appearance; `Float` makes Windows
//! match the companion. The shell makes one each time the page opens, while
//! the backup and restore jobs live on the shell so a reopened page sees
//! them.

use crate::i18n::{self, tr, trc, tx};
use std::path::PathBuf;

use flumen_model::{Hotkey, HotkeyKey, Mods, Prefs, ReminderMode};
use flumen_store::{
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
use crate::editor::icons;
use crate::float::{Float, HotkeyStatus};
use crate::images::Images;
use crate::keys;
use crate::mcp::LocalAiSettings;
use crate::picker::Dismissed;
use crate::platform::{self, PathAnswer, Refusal};
use crate::replay::{probe, probing};
use crate::shell::AppLibrary;
use crate::tasks::dates;
use crate::theme::{self, Accent, Appearance, Theme, ToolbarStyle};
use crate::voice::{self, Voice};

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
            Busy::Backup => tr("Backing up\u{2026}"),
            Busy::Read => tr("Reading the backup\u{2026}"),
            Busy::Restore => tr("Restoring\u{2026}"),
            Busy::Export => tr("Exporting notes\u{2026}"),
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
        let text = match dialog {
            "save" => trf!("Couldn’t open the save dialog: {error}", error = error),
            "file" => trf!("Couldn’t open the file dialog: {error}", error = error),
            _ => trf!("Couldn’t open the folder dialog: {error}", error = error),
        };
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

    fn backup_now(&mut self, window: &Window, cx: &mut Context<Self>) {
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
        let picked = platform::prompt_for_new_path(&folder, &name, window, cx);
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
                            if summary.left_out() > 0 {
                                println!(
                                    "backup-left-out count={} images={} pdfs={}",
                                    summary.left_out(),
                                    summary.missing_images,
                                    summary.missing_pdfs
                                );
                            }
                        }
                        let mut text = trn!(
                            "Backed up {count} note and {images} ({size}).",
                            "Backed up {count} notes and {images} ({size}).",
                            summary.spaces,
                            images = trn!("{count} image", "{count} images", summary.images),
                            size = bytes_text(summary.bytes)
                        );
                        // Files already gone are left out rather than failing
                        // every backup, and the notice says so.
                        if summary.left_out() > 0 {
                            text.push(' ');
                            text.push_str(&trn!(
                                "It left out {count} file a note shows, which was already missing from the data folder.",
                                "It left out {count} files notes show, which were already missing from the data folder.",
                                summary.left_out()
                            ));
                        }
                        Notice {
                            text: text.into(),
                            problem: summary.left_out() > 0,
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

    fn restore_now(&mut self, window: &Window, cx: &mut Context<Self>) {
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
        let options = PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(tr("Restore").into()),
        };
        let picked = platform::prompt_for_paths(options, &["zip"], window, cx);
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
                            text: trf!("Restore failed: {reason}", reason = reason).into(),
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
        if !matches!(self.mode, Mode::Confirm { .. }) {
            return;
        }
        // While saves fail, restoring loses the changes not saved yet, as
        // quitting would: the same bar asks first, and going on restores.
        if crate::quit_ask::asks_restore(Self::restore_anyway(cx), cx) {
            return;
        }
        self.start_restore(false, cx);
    }

    /// What a Restore and lose changes answer runs.
    fn restore_anyway(cx: &mut Context<Self>) -> impl FnOnce(&mut App) + 'static {
        let jobs = cx.entity().downgrade();
        move |cx: &mut App| {
            let _ = jobs.update(cx, |jobs, cx| jobs.start_restore(true, cx));
        }
    }

    /// Stages the restore, then saves once more and restarts into it. The
    /// restore keeps this data aside, so its last changes, typing during
    /// the staging too, must reach the file first: if that save fails or
    /// doesn't finish, the staged restore is undone, since a crash would
    /// otherwise finish it at the next launch, and the bar asks. With
    /// `lose_changes` the person already chose to restore anyway.
    fn start_restore(&mut self, lose_changes: bool, cx: &mut Context<Self>) {
        let Mode::Confirm { zip, .. } = &self.mode else {
            return;
        };
        let zip = zip.clone();
        let confirm = std::mem::replace(&mut self.mode, Mode::Busy(Busy::Restore));
        self.notice = None;
        let data_dir = self.data_dir.clone();
        let background = cx.background_executor().clone();
        cx.spawn(async move |jobs, cx| {
            let staging = data_dir.clone();
            let staged = background
                .spawn(async move { prepare_restore(&zip, &staging).map(|_| ()) })
                .await;
            let result = match staged {
                Err(error) => Err(restore_reason(&error)),
                Ok(()) => {
                    // The same save a quit makes: the bar's text and the
                    // tabs, then a wait for the file.
                    let unsaved = cx.update(crate::quit_ask::last_save_fails);
                    let target = data_dir.clone();
                    if unsaved && !lose_changes {
                        let undone = background
                            .spawn(async move { cancel_restore(&target) })
                            .await;
                        match undone {
                            Ok(()) => {
                                let _ = jobs.update(cx, |jobs, cx| {
                                    jobs.mode = confirm;
                                    let go = Self::restore_anyway(cx);
                                    crate::quit_ask::show_restore_ask(go, cx);
                                    cx.notify();
                                });
                                return;
                            }
                            Err(cancel) => Err(trf!(
                                "the last changes could not be saved, and the prepared restore could not be undone: {cancel}",
                                cancel = cancel
                            )),
                        }
                    } else {
                        background
                            .spawn(async move {
                                restart_self().map_err(|error| match cancel_restore(&target) {
                                    Ok(()) => error.to_string(),
                                    Err(cancel) => trf!(
                                        "{error}; could not cancel the prepared restore: {cancel}",
                                        error = error,
                                        cancel = cancel
                                    ),
                                })
                            })
                            .await
                    }
                }
            };
            match result {
                Ok(()) => cx.update(|cx| cx.quit()),
                Err(reason) => {
                    let _ = jobs.update(cx, |jobs, cx| {
                        jobs.mode = Mode::Idle;
                        jobs.notice = Some(Notice {
                            text: trf!("Restore failed: {reason}", reason = reason).into(),
                            problem: true,
                            probe: "settings-restore-error",
                        });
                        cx.notify();
                    });
                }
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
                        text: trf!("Export failed: {reason}", reason = reason).into(),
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
    let notes = trn!("{count} note", "{count} notes", done.notes);
    let images = trn!("{count} image", "{count} images", done.images);
    let pdfs = trn!("{count} PDF", "{count} PDFs", done.pdfs);
    let folder = done.folder.display();
    let mut text = match (done.images > 0, done.pdfs > 0) {
        (false, false) => trf!(
            "Exported {notes} to {folder}.",
            notes = notes,
            folder = folder
        ),
        (true, false) => trf!(
            "Exported {notes} and {images} to {folder}.",
            notes = notes,
            images = images,
            folder = folder
        ),
        (false, true) => trf!(
            "Exported {notes} and {pdfs} to {folder}.",
            notes = notes,
            pdfs = pdfs,
            folder = folder
        ),
        (true, true) => trf!(
            "Exported {notes}, {images} and {pdfs} to {folder}.",
            notes = notes,
            images = images,
            pdfs = pdfs,
            folder = folder
        ),
    };
    if done.linked_pdfs > 0 {
        text.push(' ');
        text.push_str(tr(platform::LINKED_PDFS_STAY));
    }
    if !done.failed.is_empty() {
        let shown: Vec<&str> = done.failed.iter().take(4).map(String::as_str).collect();
        text.push(' ');
        text.push_str(&trf!(
            "Couldn’t write {files}.",
            files = shown.join(trc("list separator", "; "))
        ));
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

    /// Whether this system's Flumen has the section.
    fn is_here(self) -> bool {
        match self {
            Section::Calendars => platform::HAS_CALENDARS,
            Section::LocalAi => platform::HAS_AI_APPS,
            Section::General | Section::Timer | Section::Backup | Section::Storage => true,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Section::General => tr("General"),
            Section::Timer => tr("Focus timer"),
            Section::Calendars => tr("Calendars"),
            Section::LocalAi => tr("AI apps"),
            Section::Backup => tr("Your data"),
            Section::Storage => tr("Storage"),
        }
    }

    /// Its icon, as the design draws it.
    fn glyph(self) -> icons::Glyph {
        match self {
            Section::General => icons::GEAR,
            Section::Timer => icons::STOPWATCH,
            Section::Calendars => icons::CALENDAR,
            Section::LocalAi => icons::SPARKLE,
            Section::Backup => icons::FOLDER,
            Section::Storage => icons::LAYERS,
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
    /// The Calendars section's own block.
    calendars: Option<Entity<CalendarSettings>>,
    /// The AI apps section's own block.
    local_ai: Option<Entity<LocalAiSettings>>,
    _keys: Subscription,
    /// Around the page, so `Ctrl+,` can give it the keys and `Tab` goes on
    /// to its first control.
    focus: FocusHandle,
    /// Around the list of sections, which the shell draws beside the rail.
    nav_focus: FocusHandle,
    /// Around a restore's confirm, which takes the keys as it shows, so
    /// `Tab` goes on to Cancel.
    confirm_keys: FocusHandle,
    /// Whether the last frame showed the confirm.
    confirming: bool,
    storage: Storage,
    /// The section's scroll, and its slim scrollbar across frames.
    scroll: gpui::ScrollHandle,
    scroll_bar: std::rc::Rc<crate::scrollbar::State>,
    /// Where the Language menu opened, while it is open.
    language_menu: Option<gpui::Point<gpui::Pixels>>,
    /// Where the Voice menu opened, while it is open.
    voice_menu: Option<gpui::Point<gpui::Pixels>>,
    /// The voices the system has, once they are read.
    voices: Option<Vec<Voice>>,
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
        // A main window hidden or left while the recorder listens stops it,
        // so the hotkey isn't held back while nobody is recording.
        cx.observe_window_activation(window, |page, window, cx| {
            if !window.is_window_active() && page.recorder != Recorder::Idle {
                page.set_recorder(Recorder::Idle, cx);
                cx.notify();
            }
            if window.is_window_active() {
                page.read_voices(cx);
            }
        })
        .detach();
        // Settings closed while listening gives the hotkey back.
        cx.on_release(|page, cx| {
            page.float
                .update(cx, |float, cx| float.hold_hotkey(false, cx));
        })
        .detach();
        let calendars = crate::calendars::get(cx).map(|calendars| {
            let library = library.clone();
            cx.new(|cx| CalendarSettings::new(calendars, library, window, cx))
        });
        let scroll = gpui::ScrollHandle::new();
        let local_ai = crate::mcp::get(cx)
            .map(|mcp| cx.new(|cx| LocalAiSettings::new(mcp, scroll.clone(), window, cx)));
        let mut page = SettingsPage {
            library,
            float,
            jobs,
            recorder: Recorder::Idle,
            section,
            calendars,
            local_ai,
            _keys: Self::watch_keys(window.window_handle(), cx),
            focus: cx.focus_handle(),
            nav_focus: cx.focus_handle(),
            confirm_keys: cx.focus_handle(),
            confirming: false,
            storage: Storage::measure(cx),
            scroll,
            scroll_bar: Default::default(),
            language_menu: None,
            voice_menu: None,
            voices: None,
        };
        page.read_voices(cx);
        page
    }

    /// Reads the voices off this thread, for the Voice row. Read again as
    /// Flumen comes back to the front, so one just added in the system's
    /// settings is there.
    fn read_voices(&mut self, cx: &mut Context<Self>) {
        if !platform::HAS_VOICES
            || self.library.read(cx).prefs().reminder_mode() != ReminderMode::Voice
        {
            return;
        }
        let voices = cx.background_spawn(async { platform::voices() });
        cx.spawn(async move |page, cx| {
            let voices = voices.await;
            let _ = page.update(cx, |page, cx| {
                if page.voices.as_ref() != Some(&voices) {
                    page.voices = Some(voices);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The Voice row's menu: Automatic, then every voice the system has
    /// with its language, the one chosen checked.
    fn voice_menu_element(
        &self,
        at: gpui::Point<gpui::Pixels>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use crate::context_menu::{MenuRow, menu};
        let voices = self.voices.as_deref().unwrap_or_default();
        let chosen = voice::chosen().filter(|id| voices.iter().any(|each| each.id == *id));
        let row = |id: &'static str, label: &'static str, voice: Option<String>| {
            let on = voice == chosen;
            MenuRow::new(id, label, move |page: &mut Self, _, cx| {
                page.voice_menu = None;
                voice::choose(voice.clone());
                cx.notify();
            })
            .checked(on)
        };
        let mut rows = vec![row("settings-voice-auto", trc("voice", "Automatic"), None)];
        rows.extend(voices.iter().enumerate().map(|(k, each)| {
            row(
                voice::kept(format!("settings-voice-{k}")),
                voice::kept(format!("{} \u{b7} {}", each.name, each.language)),
                Some(each.id.clone()),
            )
        }));
        menu(
            "settings-voice-menu",
            tx("Voices"),
            at,
            rows,
            theme,
            |page: &mut Self, cx| {
                page.voice_menu = None;
                cx.notify();
            },
            cx,
        )
    }

    /// The Language row's menu: System, then every language listed, each
    /// in its own words, the one chosen checked.
    fn language_menu_element(
        &self,
        at: gpui::Point<gpui::Pixels>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use crate::context_menu::{MenuRow, menu};
        let chosen = i18n::choice();
        let rows: Vec<MenuRow<Self>> = i18n::choices()
            .into_iter()
            .map(|each| {
                MenuRow::new(
                    language_row_id(each),
                    each.label(),
                    move |page: &mut Self, _, cx| {
                        page.language_menu = None;
                        i18n::set_choice(each, cx);
                    },
                )
                .checked(each == chosen)
            })
            .collect();
        menu(
            "settings-language-menu",
            tx("Languages"),
            at,
            rows,
            theme,
            |page: &mut Self, cx| {
                page.language_menu = None;
                cx.notify();
            },
            cx,
        )
    }

    /// Shows `section`, as a click on its entry does.
    pub fn show(&mut self, section: Section, cx: &mut Context<SettingsPage>) {
        self.section = section;
        // A question left unanswered isn't there on the way back.
        if let Some(ai) = &self.local_ai {
            ai.update(cx, |ai, cx| ai.drop_question(cx));
        }
        self.set_recorder(Recorder::Idle, cx);
        cx.notify();
    }

    /// Ahead of every key binding, so `Ctrl+1` while recording is a
    /// hotkey and not a page change. `Escape` closes the page when the
    /// recorder is idle, and cancels the restore confirm and the AI apps'
    /// question.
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
        window: &mut Window,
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
        // The restore is about to restart Flumen; until that is decided the
        // page stays so the user cannot leave a prepared restore behind.
        if restoring {
            return escape;
        }
        if self.recorder == Recorder::Idle {
            // Only while the page or its section list has the keys: an overlay
            // on top (search, a menu, its own too) and the Calendars link field keep their
            // own `Escape`, so it never closes the page over them.
            let typing = self
                .calendars
                .as_ref()
                .is_some_and(|calendars| calendars.read(cx).typing(window, cx))
                || self
                    .local_ai
                    .as_ref()
                    .is_some_and(|ai| ai.read(cx).typing(window, cx));
            let keyed = self.focus.contains_focused(window, cx)
                || self.nav_focus.contains_focused(window, cx);
            let escape = escape && keyed && !typing && !keys::held(window, cx);
            let asked = escape
                && self
                    .local_ai
                    .as_ref()
                    .is_some_and(|ai| ai.update(cx, |ai, cx| ai.cancel_question(window, cx)));
            if escape && !asked {
                cx.emit(Dismissed);
            }
            return escape;
        }
        match hear(keystroke) {
            Heard::Modifier => return true,
            Heard::Cancel => self.set_recorder(Recorder::Idle, cx),
            Heard::Refused => self.set_recorder(Recorder::Refused, cx),
            Heard::Hotkey(hotkey) => {
                self.set_recorder(Recorder::Idle, cx);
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
        self.set_recorder(Recorder::Idle, cx);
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
        let next = match self.recorder {
            Recorder::Idle => Recorder::Listening,
            Recorder::Listening | Recorder::Refused => Recorder::Idle,
        };
        self.set_recorder(next, cx);
        cx.notify();
    }

    /// Every change of the recorder goes through here: while it listens
    /// the companion holds its hotkey back, so the combination reaches the
    /// recorder, even when it is the one registered now.
    fn set_recorder(&mut self, recorder: Recorder, cx: &mut Context<SettingsPage>) {
        self.recorder = recorder;
        let held = recorder != Recorder::Idle;
        self.float
            .update(cx, |float, cx| float.hold_hotkey(held, cx));
    }

    fn set_reminder_mode(&mut self, mode: ReminderMode, cx: &mut Context<SettingsPage>) {
        self.library.update(cx, |library, cx| {
            let prefs = library.prefs().with_reminder_mode(mode);
            library.set_prefs(prefs);
            cx.notify();
        });
        // A Mac asks the person for permission here, which waits for the first
        // reminder.
        if cfg!(windows) && !probing(cx) {
            platform::register_toasts();
        }
        self.read_voices(cx);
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
            tr("Task reminder"),
            tr("This is how Flumen reminders will appear."),
        );
        match mode {
            ReminderMode::ToastOnly => {}
            ReminderMode::Chime => {
                platform::play_wav(crate::chime::wav());
            }
            ReminderMode::Voice => {
                let said = tr("Reminder: This is how Flumen reminders sound.");
                platform::speak(said, said);
            }
        }
    }

    /// The line under the hotkey: what the recorder wants, or how the
    /// hotkey stands with Windows. A problem has its own probe.
    fn status(&self, enabled: bool, cx: &App) -> Option<(&'static str, Option<&'static str>)> {
        match self.recorder {
            Recorder::Listening => return Some((tr("Press the new shortcut. Esc cancels."), None)),
            Recorder::Refused => {
                return Some((
                    tr("Use Ctrl, Alt, or Win with a letter, digit, F key, or Space."),
                    Some("settings-hotkey-refused"),
                ));
            }
            Recorder::Idle if !enabled => return None,
            Recorder::Idle => {}
        }
        match self.float.read(cx).hotkey_status() {
            HotkeyStatus::Off => None,
            HotkeyStatus::Active | HotkeyStatus::Pretend => {
                Some((tr("Opens capture from any app."), None))
            }
            HotkeyStatus::Refused(Refusal::Taken) => {
                Some((tr("Used by another app"), Some("settings-hotkey-problem")))
            }
            HotkeyStatus::Refused(Refusal::Failed(_)) => Some((
                tr("Windows refused this shortcut"),
                Some("settings-hotkey-problem"),
            )),
        }
    }

    /// The list of sections, `width` wide, which the shell draws beside
    /// the rail for the whole window's height, its heading in the title
    /// row.
    pub fn nav_column(
        &mut self,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = *cx.global::<Theme>();
        self.nav(width, &theme, window, cx)
    }

    /// The entries down the window's left side, under the heading.
    fn nav(
        &self,
        width: f32,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // Each keeps its place in the list, so its probe is the same with
        // the ones this system lacks left out.
        let here = Section::ALL.into_iter().enumerate();
        let entries = here.filter(|(_, each)| each.is_here()).map(|(k, each)| {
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
            .gap(px(8.))
            .h(px(30.))
            .pl(px(8.))
            .pr(px(4.))
            .rounded(px(crate::ui::R2))
            .text_size(px(crate::ui::TEXT))
            .text_color(theme.ink)
            .when(on, |entry| {
                entry.bg(theme.accent_soft).font_weight(crate::ui::SEMIBOLD)
            })
            .when(!on, |entry| entry.hover(move |s| s.bg(hover)))
            .child(probe("settings-section", k))
            .child(icons::icon(
                each.glyph(),
                crate::ui::ICON,
                if on { theme.accent_ink } else { theme.ink_3 },
            ))
            .child(each.label())
            .cursor_pointer()
            .on_click(cx.listener(move |page, _, _, cx| page.show(each, cx)))
        });
        let entries: Vec<AnyElement> = entries.map(|e| e.into_any_element()).collect();
        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(width))
            .h_full()
            .bg(theme.chrome)
            .child(
                crate::titlebar::drags(div())
                    .flex()
                    .flex_none()
                    .items_center()
                    .h(px(crate::titlebar::MAIN_HEIGHT))
                    .pl(px(10. + crate::titlebar::past_buttons(window)))
                    .pr(px(8.))
                    .font_family(crate::ui::display_face())
                    .text_size(px(crate::ui::TEXT_MD))
                    .font_weight(crate::ui::SEMIBOLD)
                    .child(tr("Settings")),
            )
            .child(
                div()
                    .id("settings-nav")
                    .role(Role::TabList)
                    .aria_label(tr("Settings sections"))
                    .track_focus(&self.nav_focus)
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .px(px(6.))
                    .children(entries),
            )
            .into_any_element()
    }

    fn general(&self, theme: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let companion = self.library.read(cx).companion();
        let enabled = companion.enabled();
        let listening = self.recorder != Recorder::Idle;
        let hotkey: SharedString = match listening {
            true => tr("Press keys").into(),
            false => companion.hotkey().to_string().into(),
        };
        let chosen = theme::appearance();
        let modes = Appearance::ALL.into_iter().enumerate().map(|(k, each)| {
            segment(
                keys::tab_stop(
                    div().id(("settings-appearance", k)),
                    Role::RadioButton,
                    each.label(),
                    theme,
                ),
                each == chosen,
                true,
                theme,
            )
            .child(probe("settings-appearance", k))
            .child(each.label())
            .cursor_pointer()
            .on_click(move |_, _, cx| theme::set_appearance(each, cx))
        });
        let appearance = segments("settings-appearance", tr("Appearance"), theme).children(modes);
        let hue = theme::accent();
        let dark = theme.dark;
        let hues = Accent::ALL.into_iter().enumerate().map(|(k, each)| {
            let on = each == hue;
            let fill: gpui::Hsla = gpui::rgb(each.colors(dark).solid).into();
            let (ring, hover_ring) = (theme.ink, theme.line_2);
            keys::tab_stop(
                div().id(("settings-accent", k)),
                Role::RadioButton,
                each.label(),
                theme,
            )
            .aria_toggled(if on { Toggled::True } else { Toggled::False })
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(28.))
            .rounded_full()
            .border_2()
            .border_color(if on { ring } else { gpui::transparent_black() })
            .when(!on, |swatch| {
                swatch.hover(move |s| s.border_color(hover_ring))
            })
            .child(div().size(px(18.)).rounded_full().bg(fill))
            .child(probe("settings-accent", k))
            .tooltip(crate::key_sheet::tooltip(each.label(), &[]))
            .cursor_pointer()
            .on_click(move |_, _, cx| theme::set_accent(each, cx))
        });
        let accent = div()
            .id("settings-accent")
            .role(Role::RadioGroup)
            .aria_label(tr("Accent"))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(2.))
            .children(hues);
        let style = theme::toolbar_style();
        let styles = ToolbarStyle::ALL.into_iter().enumerate().map(|(k, each)| {
            segment(
                keys::tab_stop(
                    div().id(("settings-toolbar", k)),
                    Role::RadioButton,
                    each.label(),
                    theme,
                ),
                each == style,
                true,
                theme,
            )
            .child(probe("settings-toolbar", k))
            .child(each.label())
            .cursor_pointer()
            .on_click(move |_, _, cx| theme::set_toolbar_style(each, cx))
        });
        let toolbar = segments("settings-toolbar", tr("Toolbar"), theme).children(styles);
        let cursors = platform::OWN_CURSORS.then(|| {
            let system = theme::system_cursors();
            let options = [("Flumen", false), (trc("cursors", "System"), true)];
            let options = options.into_iter().enumerate().map(|(k, (name, each))| {
                segment(
                    keys::tab_stop(
                        div().id(("settings-cursors", k)),
                        Role::RadioButton,
                        name,
                        theme,
                    ),
                    each == system,
                    true,
                    theme,
                )
                .child(probe("settings-cursors", k))
                .child(name)
                .cursor_pointer()
                .on_click(move |_, _, cx| theme::set_system_cursors(each, cx))
            });
            setting_row(
                tr("Cursors"),
                Some(
                    detail_text(
                        tr("System shows the cursors your computer is set to use."),
                        theme,
                    )
                    .into_any_element(),
                ),
                segments("settings-cursors", tr("Cursors"), theme).children(options),
            )
            .into_any_element()
        });
        let language_open = self.language_menu.is_some();
        let language_name = i18n::choice().label();
        let language = dropdown(
            keys::tab_stop(
                div().id("settings-language"),
                Role::Button,
                trf!("Language, {language}", language = language_name),
                theme,
            ),
            language_name,
            language_open,
            true,
            theme,
        )
        .aria_expanded(language_open)
        .child(probe("settings-language", 0))
        .on_click(cx.listener(|page, event: &gpui::ClickEvent, _, cx| {
            page.language_menu = match page.language_menu {
                Some(_) => None,
                None => Some(event.position()),
            };
            cx.notify();
        }));
        // The dot grid on note spaces, and snapping to it, each its own
        // switch.
        let grid_switch =
            |id: &'static str, name: &'static str, on: bool, flip: fn(bool, &mut App)| {
                keys::tab_stop(div().id(id), Role::Switch, name, theme)
                    .aria_toggled(if on { Toggled::True } else { Toggled::False })
                    .relative()
                    .flex_none()
                    .child(probe(id, 0))
                    .child(crate::focus_page::switch(on, theme))
                    .cursor_pointer()
                    .on_click(move |_, window, cx| {
                        flip(!on, cx);
                        window.refresh();
                    })
            };
        let dots = grid_switch(
            "settings-dots",
            tr("Dot grid"),
            crate::editor::dots_shown(cx),
            crate::editor::set_dots,
        );
        let snap = grid_switch(
            "settings-snap",
            tr("Snap to grid"),
            crate::editor::snapping(cx),
            crate::editor::set_snap,
        );
        let vim = grid_switch(
            "settings-vim",
            tr("Vim mode"),
            crate::editor::vim_on(cx),
            crate::editor::set_vim,
        );
        let companion_switch = keys::tab_stop(
            div().id("settings-companion"),
            Role::Switch,
            tr("Floating companion"),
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
        // Off with the companion, when its row dims.
        let icon_switch = keys::disabled(
            keys::tab_stop(
                div().id("settings-companion-icon"),
                Role::Switch,
                tr("Show floating icon"),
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
        .child(probe("settings-companion-icon", 0))
        .child(crate::focus_page::switch(enabled && icon_shown, theme))
        .when(!enabled, |sw| sw.opacity(0.42))
        .when(enabled, |sw| {
            sw.on_click(cx.listener(|page, _, _, cx| page.toggle_companion_icon(cx)))
        });
        // The shortcut as key caps, as the design draws it: a press on them
        // records a new one.
        let caps: Vec<_> = match listening {
            true => vec![],
            false => hotkey
                .split('+')
                .map(str::trim)
                .filter(|key| !key.is_empty())
                .map(|key| crate::ui::key_cap(key.to_owned(), theme))
                .collect(),
        };
        let change = crate::ui::button_frame(
            keys::disabled(
                keys::tab_stop(
                    div().id("settings-hotkey"),
                    Role::Button,
                    trf!("Shortcut, {hotkey}", hotkey = hotkey),
                    theme,
                ),
                !enabled,
            ),
            crate::ui::Kind::Quiet,
            crate::ui::Size::Small,
            enabled,
            theme,
        )
        .gap(px(4.))
        .tooltip(crate::key_sheet::tooltip(tr("Change the shortcut"), &[]))
        .child(probe("settings-hotkey", 0))
        .when(listening, |button| {
            button.text_color(theme.accent_ink).child(hotkey.clone())
        })
        .children(caps)
        .when(enabled, |button| {
            button
                .cursor_pointer()
                .on_click(cx.listener(|page, _, _, cx| page.toggle_recording(cx)))
        });
        // Preview opens the capture bar, as the shortcut does.
        let preview = button_frame(
            keys::disabled(
                keys::tab_stop(
                    div().id("settings-capture-preview"),
                    Role::Button,
                    tr("Preview quick capture"),
                    theme,
                ),
                !enabled,
            ),
            enabled,
            theme,
        )
        .child(probe("settings-capture-preview", 0))
        .child(tr("Preview"))
        .when(enabled, |button| {
            button
                .cursor_pointer()
                .on_click(cx.listener(|page, _, _, cx| {
                    page.float.read(cx).preview_capture();
                }))
        });
        let shortcut = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .child(change)
            .child(preview);
        // Only what the recorder wants, or a problem, shows under it.
        let status = self.status(enabled, cx);
        let detail: Option<AnyElement> = match status {
            Some((text, Some(name))) => Some(
                crate::ui::says(div().id(name), text)
                    .relative()
                    .mt(px(2.))
                    .px(px(6.))
                    .py(px(3.))
                    .rounded(px(crate::ui::R1))
                    .text_size(px(crate::ui::TEXT_SM))
                    .bg(theme.warning)
                    .text_color(theme.warning_text)
                    .child(probe(name, 0))
                    .child(text)
                    .into_any_element(),
            ),
            Some((text, None)) if listening => Some(detail_text(text, theme).into_any_element()),
            _ => None,
        };
        let look = [
            setting_row(tr("Appearance"), None, appearance).into_any_element(),
            setting_row(
                tr("Accent"),
                Some(
                    detail_text(tr("Used for selected controls, links and buttons."), theme)
                        .into_any_element(),
                ),
                accent,
            )
            .into_any_element(),
            setting_row(
                tr("Toolbar"),
                Some(
                    detail_text(
                        tr("Dock floats over the note. Ribbon sits along the top."),
                        theme,
                    )
                    .into_any_element(),
                ),
                toolbar,
            )
            .into_any_element(),
            setting_row(
                tr("Language"),
                Some(detail_text(tr(platform::SYSTEM_LANGUAGE), theme).into_any_element()),
                language,
            )
            .into_any_element(),
        ];
        let look = look.into_iter().chain(cursors);
        let spaces = [
            setting_row(tr("Dot grid"), None, dots).into_any_element(),
            setting_row(tr("Snap to grid"), None, snap).into_any_element(),
        ];
        let companion_rows = [
            setting_row(
                tr("Floating companion"),
                Some(
                    detail_text(
                        tr("Quick capture, a tray icon and a floating timer."),
                        theme,
                    )
                    .into_any_element(),
                ),
                companion_switch,
            )
            .into_any_element(),
            setting_row(tr("Show floating icon"), None, icon_switch).into_any_element(),
            setting_row(tr("Capture shortcut"), detail, shortcut).into_any_element(),
        ];
        let notices_off = platform::notices_off().then(|| notices_off_row(theme));
        let reminders = notices_off
            .into_iter()
            .chain([self.reminder_mode_row(theme, cx)]);
        let reminders = reminders.chain(self.voice_row(theme, cx)).chain([
            self.test_reminder_row(theme, cx),
            self.move_reminder_row(theme, cx),
            self.move_sound_row(theme, cx).into_any_element(),
            self.hold_reminders_row(theme, cx),
        ]);
        let vim_row = setting_row(
            tr("Vim mode"),
            Some(
                detail_text(
                    tr("Vim’s keys in note pages and code blocks. Esc leaves Insert."),
                    theme,
                )
                .into_any_element(),
            ),
            vim,
        )
        .into_any_element();
        let keys_row = [
            vim_row,
            setting_row(
                tr("Keyboard shortcuts"),
                None,
                button("settings-keys-sheet", tr("Show"), theme)
                    // "Show" alone doesn't say what.
                    .aria_label(tr("Keyboard shortcuts"))
                    .on_click(|_, window, cx| {
                        window.dispatch_action(Box::new(crate::key_sheet::ToggleKeys), cx)
                    }),
            )
            .into_any_element(),
        ];
        let mut rows = group(tr("Look"), look, false, theme);
        if platform::HAS_COMPANION {
            rows.extend(group(tr("Companion"), companion_rows, false, theme));
        }
        rows.extend(group(tr("Reminders"), reminders, false, theme));
        rows.extend(group(tr("Note spaces"), spaces, false, theme));
        rows.extend(group(tr("Keys"), keys_row, true, theme));
        if let Some(at) = self.language_menu {
            rows.push(self.language_menu_element(at, theme, cx));
        }
        if let Some(at) = self.voice_menu {
            rows.push(self.voice_menu_element(at, theme, cx));
        }
        rows
    }

    /// Whether the reminder to move chimes, which only means something
    /// while the reminder is on.
    fn move_sound_row(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let prefs = self.library.read(cx).prefs();
        let (on, every) = (prefs.move_sound(), prefs.move_every_min());
        // Off with the reminder, as the design disables it.
        let off = every == 0;
        let switch = keys::disabled(
            keys::tab_stop(
                div().id("settings-move-sound"),
                Role::Switch,
                tr("Sound with the movement reminder"),
                theme,
            ),
            off,
        )
        .aria_toggled(if on { Toggled::True } else { Toggled::False })
        .relative()
        .flex_none()
        .child(probe("settings-move-sound", 0))
        .child(crate::focus_page::switch(on, theme))
        .when(off, |sw| sw.opacity(0.42))
        .when(!off, |sw| {
            sw.cursor_pointer()
                .on_click(cx.listener(|page, _, _, cx| page.toggle_move_sound(cx)))
        });
        setting_row(tr("Movement reminder sound"), None, switch)
    }

    /// Test reminder, on its own row under Task reminders: a reminder now,
    /// delivered the way chosen above.
    fn test_reminder_row(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let test = button_frame(
            keys::tab_stop(
                div().id("settings-reminder-test"),
                Role::Button,
                tr("Test task reminder"),
                theme,
            ),
            true,
            theme,
        )
        .child(probe("settings-reminder-test", 0))
        .child(crate::ui::glyph(icons::menu::BELL, crate::ui::ICON_SM))
        .child(tr("Test"))
        .cursor_pointer()
        .on_click(cx.listener(|page, _, _, cx| page.test_reminder(cx)));
        setting_row(tr("Test reminder"), None, test).into_any_element()
    }

    fn move_reminder_row(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let chosen = self.library.read(cx).prefs().move_every_min();
        let options = Prefs::MOVE_EVERY.into_iter().enumerate().map(|(k, each)| {
            let label: SharedString = match each {
                0 => tr("Off").into(),
                n => trf!("{minutes} min", minutes = n).into(),
            };
            segment(
                keys::tab_stop(
                    div().id(("settings-move-every", k)),
                    Role::RadioButton,
                    label.clone(),
                    theme,
                ),
                each == chosen,
                true,
                theme,
            )
            .child(probe("settings-move-every", k))
            .child(label)
            .cursor_pointer()
            .on_click(cx.listener(move |page, _, _, cx| page.set_move_every(each, cx)))
        });
        let group =
            segments("settings-move-every", tr("Movement reminder"), theme).children(options);
        setting_row(tr("Movement reminder"), None, group).into_any_element()
    }

    fn reminder_mode_row(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let chosen = self.library.read(cx).prefs().reminder_mode();
        let label_of = |mode: ReminderMode| match mode {
            ReminderMode::ToastOnly => tr("Notification only"),
            ReminderMode::Chime => tr("Chime"),
            ReminderMode::Voice => tr("Voice"),
        };
        let options = ReminderMode::ALL.into_iter().enumerate().map(|(k, each)| {
            let label = label_of(each);
            segment(
                keys::tab_stop(
                    div().id(("settings-reminder-mode", k)),
                    Role::RadioButton,
                    label,
                    theme,
                ),
                each == chosen,
                true,
                theme,
            )
            .child(probe("settings-reminder-mode", k))
            .child(label)
            .cursor_pointer()
            .on_click(cx.listener(move |page, _, _, cx| page.set_reminder_mode(each, cx)))
        });
        let group = segments(
            "settings-reminder-mode",
            tr("Task reminder delivery"),
            theme,
        )
        .children(options);
        setting_row(tr("Task reminders"), None, group).into_any_element()
    }

    /// Which voice speaks the reminders, under the Voice delivery. Says so
    /// when none speaks Flumen's language, with the way to add one.
    fn voice_row(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let voices = self.voices.as_deref()?;
        if self.library.read(cx).prefs().reminder_mode() != ReminderMode::Voice {
            return None;
        }
        let chosen = voice::chosen().and_then(|id| voices.iter().find(|each| each.id == id));
        let name: SharedString = match chosen {
            Some(voice) => voice.name.clone().into(),
            None => trc("voice", "Automatic").into(),
        };
        let open = self.voice_menu.is_some();
        let pick = dropdown(
            keys::tab_stop(
                div().id("settings-voice"),
                Role::Button,
                trf!("Reminder voice, {voice}", voice = name),
                theme,
            ),
            name,
            open,
            true,
            theme,
        )
        .aria_expanded(open)
        .child(probe("settings-voice", 0))
        .on_click(cx.listener(|page, event: &gpui::ClickEvent, _, cx| {
            page.voice_menu = match page.voice_menu {
                Some(_) => None,
                None => Some(event.position()),
            };
            cx.notify();
        }));
        let app = i18n::current();
        let missing = chosen.is_none() && !voice::speaks_app(voices, app);
        let detail = match missing {
            true => trf!(
                "No voice for {language} is installed, so reminders use another voice or the chime.",
                language = app.native_name()
            )
            .into(),
            false => SharedString::from(tr("Automatic fits the voice to each reminder’s language.")),
        };
        let control = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .when(missing, |row| {
                row.child(
                    button("settings-voice-add", tr("Add a voice\u{2026}"), theme)
                        .on_click(|_, _, _| platform::open_voice_settings()),
                )
            })
            .child(pick);
        let detail = detail_text(detail, theme).into_any_element();
        Some(setting_row(tr("Reminder voice"), Some(detail), control).into_any_element())
    }

    fn hold_reminders_row(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let hold = self.library.read(cx).prefs().hold_reminders_in_focus();
        let switch = keys::tab_stop(
            div().id("settings-reminder-hold"),
            Role::Switch,
            tr("Hold reminders during Focus"),
            theme,
        )
        .aria_toggled(if hold { Toggled::True } else { Toggled::False })
        .relative()
        .flex_none()
        .child(probe("settings-reminder-hold", 0))
        .child(crate::focus_page::switch(hold, theme))
        .cursor_pointer()
        .on_click(cx.listener(|page, _, _, cx| page.toggle_hold_reminders_in_focus(cx)));
        setting_row(tr("Hold reminders during Focus"), None, switch).into_any_element()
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
                crate::ui::says(div().id(notice.probe), notice.text.clone())
                    .relative()
                    .mt(px(10.))
                    .px(px(8.))
                    .py(px(6.))
                    .rounded(px(crate::ui::R2))
                    .text_size(px(crate::ui::TEXT_SM))
                    .map(|line| match notice.problem {
                        true => line.bg(theme.warning).text_color(theme.warning_text),
                        false => line.text_color(theme.ink_3),
                    })
                    .child(probe(notice.probe, 0))
                    .child(notice.text.clone())
                    .into_any_element()
            });
            (busy, busy_text, notice)
        };
        let job_button = |id: &'static str, label: &'static str| {
            button_frame(
                keys::disabled(
                    keys::tab_stop(div().id(id), Role::Button, label, theme),
                    busy,
                ),
                !busy,
                theme,
            )
            .child(probe(id, 0))
            .child(label)
        };
        let backup =
            job_button("settings-backup", tr("Back up now\u{2026}")).when(!busy, |button| {
                button.on_click(cx.listener(|page, _, window, cx| {
                    page.jobs.update(cx, |jobs, cx| jobs.backup_now(window, cx))
                }))
            });
        let restore = job_button("settings-restore", tr("Restore\u{2026}")).when(!busy, |button| {
            button.on_click(cx.listener(|page, _, window, cx| {
                page.jobs
                    .update(cx, |jobs, cx| jobs.restore_now(window, cx))
            }))
        });
        let export_all = job_button("settings-export-all", tr("Export Markdown\u{2026}")).when(
            !busy,
            |button| {
                button.on_click(cx.listener(|page, _, window, cx| {
                    let owner = platform::Hwnd::try_of(window);
                    let library = page.library.clone();
                    page.jobs
                        .update(cx, |jobs, cx| jobs.export_all_now(owner, library, cx))
                }))
            },
        );
        let backups = [
            setting_row(
                tr("Back up now"),
                Some(detail_tip(
                    "settings-backup-detail",
                    tr("Everything in one file."),
                    tr("Everything in one file, ink, card schedules, and tasks included, for bringing back into Flumen."),
                    theme,
                )),
                backup,
            )
            .into_any_element(),
            setting_row(tr("Restore from backup"), None, restore).into_any_element(),
        ];
        let export = [setting_row(
            tr("Export all notes"),
            Some(detail_tip(
                "settings-export-all-detail",
                tr("Readable Markdown files in a folder you pick."),
                tr("Readable files in a folder you pick, for other apps and for keeping. The Inbox, ink, card schedules, and tasks stay in the backup only."),
                theme,
            )),
            export_all,
        )
        .into_any_element()];
        let mut rows = group(tr("Backup"), backups, false, theme);
        rows.extend(group(tr("Export"), export, true, theme));
        rows.extend(busy_text.map(|text| {
            crate::ui::says(div().id("settings-busy"), text)
                .relative()
                .mt(px(10.))
                .text_size(px(crate::ui::TEXT_SM))
                .text_color(theme.ink_3)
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
            .unwrap_or_else(|| "Flumen".into());
        let cancel = button("settings-restore-cancel", tr("Cancel"), theme).on_click(
            cx.listener(|page, _, _, cx| page.jobs.update(cx, |jobs, cx| jobs.cancel_confirm(cx))),
        );
        let restart = primary_button("settings-restore-yes", tr("Restore and restart"), theme)
            .on_click(cx.listener(|page, _, _, cx| {
                page.jobs.update(cx, |jobs, cx| jobs.confirm_restore(cx))
            }));
        question_card("settings-confirm", tr("Restore this backup?"), theme)
            .track_focus(&self.confirm_keys)
            .mt(px(20.))
            .child(probe("settings-restore-confirm", 0))
            .child(
                div()
                    .text_size(px(crate::ui::TEXT_SM))
                    .text_color(theme.ink_3)
                    .child(trf!(
                        "{when} \u{b7} Notes: {spaces} \u{b7} Images: {images}",
                        when = when,
                        spaces = info.spaces,
                        images = info.images
                    )),
            )
            .child(question_text(platform::restore_question(&folder), theme))
            .child(question_answers(cancel, restart))
            .into_any_element()
    }
}

// ---- The page's rows ------------------------------------------------------
//
// Every section draws with these, so the page reads as one: small group
// names in the third ink, each group's rows in a bordered box with a 12 px
// corner and hairlines between them, the rows that hang off another dimmed
// under it, one segmented control, one button, and the shortcut as key
// caps.

/// The least room a setting's name keeps beside its control.
const NAME_MIN: f32 = 130.;

/// A setting's row on the page: its name and what it does on the left, and
/// its control on the right, at least 52 px tall.
pub(crate) fn setting_row(
    title: impl IntoElement,
    detail: Option<AnyElement>,
    control: impl IntoElement,
) -> gpui::Div {
    // With no room for the name beside it, the control goes under it.
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x(px(16.))
        .gap_y(px(8.))
        .min_h(px(52.))
        .px(px(16.))
        .py(px(9.))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .flex_1()
                .min_w(px(NAME_MIN))
                .child(
                    div()
                        .text_size(px(13.5))
                        .font_weight(crate::ui::MEDIUM)
                        .child(title),
                )
                .children(detail),
        )
        .child(control)
}

/// The line under a setting's name.
pub(crate) fn detail_text(text: impl Into<SharedString>, theme: &Theme) -> gpui::Div {
    div()
        .max_w(px(400.))
        .text_size(px(crate::ui::TEXT_SM))
        .line_height(gpui::relative(1.4))
        .text_color(theme.ink_3)
        .child(text.into())
}

/// Said where reminders are set while the system keeps Flumen's
/// notifications back.
pub(crate) fn notices_off_text() -> &'static str {
    tr("macOS doesn’t show Flumen’s notifications. You can allow them in System Settings.")
}

/// The same as a row, with the way to System Settings.
pub(crate) fn notices_off_row(theme: &Theme) -> AnyElement {
    let said = notices_off_text();
    setting_row(
        tr("Notifications are off"),
        Some(
            crate::ui::says(div().id("settings-notices-off"), said)
                .child(detail_text(said, theme))
                .into_any_element(),
        ),
        button("settings-notices-open", tr("Open System Settings"), theme)
            .on_click(|_, _, _| platform::open_notice_settings()),
    )
    .into_any_element()
}

/// A shortened line under a setting's name, whose whole text shows on
/// hover.
pub(crate) fn detail_tip(
    id: impl Into<gpui::ElementId>,
    text: impl Into<SharedString>,
    full: impl Into<SharedString>,
    theme: &Theme,
) -> AnyElement {
    let full = full.into();
    detail_text(text, theme)
        .id(id)
        .tooltip(move |_, cx| {
            let full = full.clone();
            cx.new(|_| SettingTip(full)).into()
        })
        .into_any_element()
}

/// The tooltip that holds a setting's whole description.
pub(crate) struct SettingTip(pub(crate) SharedString);

impl Render for SettingTip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.global::<Theme>();
        crate::ui::tip_wrapped(self.0.clone(), 340., theme)
    }
}

/// The name over a group of rows, such as Look: 12 px semibold in the
/// third ink.
pub(crate) fn group_heading(title: &'static str, theme: &Theme) -> gpui::Div {
    div()
        .pt(px(24.))
        .pb(px(8.))
        .px(px(2.))
        .text_size(px(crate::ui::TEXT_SM))
        .font_weight(crate::ui::SEMIBOLD)
        .text_color(theme.ink_3)
        .child(title)
}

/// The end of a group: only the room before the next heading.
pub(crate) fn group_rule(_theme: &Theme) -> AnyElement {
    div().h(px(4.)).into_any_element()
}

/// A group's rows in their bordered box: the raised step, a 12 px corner,
/// and a hairline between each row and the next.
pub(crate) fn group_box(rows: impl IntoIterator<Item = AnyElement>, theme: &Theme) -> gpui::Div {
    let line = theme.line;
    div()
        .flex()
        .flex_col()
        .rounded(px(crate::ui::R4))
        .border_1()
        .border_color(line)
        .bg(theme.raised)
        .children(rows.into_iter().enumerate().map(move |(k, row)| {
            div()
                .when(k > 0, |row| row.border_t_1().border_color(line))
                .child(row)
        }))
}

/// A group of rows under its heading, in its box, with room after it
/// unless it is the section's last.
pub(crate) fn group(
    title: &'static str,
    rows: impl IntoIterator<Item = AnyElement>,
    last: bool,
    theme: &Theme,
) -> Vec<AnyElement> {
    let mut out = vec![
        group_heading(title, theme).into_any_element(),
        group_box(rows, theme).into_any_element(),
    ];
    if !last {
        out.push(group_rule(theme));
    }
    out
}

/// A row that hangs off the one above it, in line with the others as the
/// design keeps them, and dimmed while the row it hangs off leaves it
/// disabled.
pub(crate) fn nested(row: impl IntoElement, dim: bool, _more: bool, _theme: &Theme) -> AnyElement {
    div()
        .child(div().when(dim, |row| row.opacity(0.45)).child(row))
        .into_any_element()
}

/// The options of a choice in the shared segmented control's track.
pub(crate) fn segments(
    id: &'static str,
    name: &'static str,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    crate::ui::segments(id, name, theme)
}

/// A choice as a dropdown: the shared select, with the option in use and
/// a chevron, whose menu the caller opens. `live` is false while it is
/// disabled.
pub(crate) fn dropdown(
    button: gpui::Stateful<gpui::Div>,
    value: impl Into<SharedString>,
    open: bool,
    live: bool,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    crate::ui::select_frame(button, value, open, live, theme).min_w(px(152.))
}

/// One option of a segmented control, picked or not. `live` is false
/// while the control is disabled, so it takes no hover.
pub(crate) fn segment(
    option: gpui::Stateful<gpui::Div>,
    on: bool,
    live: bool,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    crate::ui::segment(option, on, live, theme)
}

/// The look every button on the page shares: the shared default button
/// at its small size. `live` is false while it is disabled, so it fades
/// and takes no hover.
pub(crate) fn button_frame(
    button: gpui::Stateful<gpui::Div>,
    live: bool,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    crate::ui::button_frame(
        button,
        crate::ui::Kind::Default,
        crate::ui::Size::Small,
        live,
        theme,
    )
}

/// The tinted button, as **+ Add .ics link** and **Connect**: the
/// accent's ink on its soft fill, an icon before the words.
pub(crate) fn tinted_button(
    button: gpui::Stateful<gpui::Div>,
    glyph: Option<icons::Glyph>,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let (soft, strong) = (theme.accent_soft, theme.accent_soft_2);
    button
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(7.))
        .h(px(crate::ui::H_LG))
        .px(px(12.))
        .rounded(px(crate::ui::R3))
        .bg(soft)
        .text_size(px(crate::ui::TEXT))
        .font_weight(crate::ui::MEDIUM)
        .text_color(theme.accent_ink)
        .cursor_pointer()
        .hover(move |s| s.bg(strong))
        .children(glyph.map(|glyph| crate::ui::glyph(glyph, crate::ui::ICON)))
}

/// A button on the page, a tab stop with a probe named `id`.
pub(crate) fn button(
    id: &'static str,
    label: &'static str,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    button_frame(
        keys::tab_stop(div().id(id), Role::Button, label, theme),
        true,
        theme,
    )
    .child(probe(id, 0))
    .child(label)
}

/// `button` in the accent, for a question's yes.
pub(crate) fn primary_button(
    id: &'static str,
    label: &'static str,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    crate::ui::button_frame(
        keys::tab_stop(div().id(id), Role::Button, label, theme),
        crate::ui::Kind::Primary,
        crate::ui::Size::Small,
        true,
        theme,
    )
    .child(probe(id, 0))
    .child(label)
}

/// The card a page asks a question in, under its `title`.
pub(crate) fn question_card(
    id: &'static str,
    title: impl Into<SharedString>,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let title = title.into();
    div()
        .id(id)
        .role(Role::AlertDialog)
        .aria_label(title.clone())
        .flex()
        .flex_col()
        .gap(px(8.))
        .p(px(16.))
        .rounded(px(crate::ui::R4))
        .border_1()
        .border_color(theme.line)
        .bg(theme.raised)
        .shadow(theme.shadow(1))
        .relative()
        .child(
            div()
                .text_size(px(crate::ui::TEXT_MD))
                .font_weight(crate::ui::SEMIBOLD)
                .child(title),
        )
}

/// Scrolls the page so the card it is put in shows whole, as far as it fits.
/// For the frame the card opens in.
pub(crate) fn bring_into_view(scroll: &gpui::ScrollHandle) -> impl IntoElement {
    let scroll = scroll.clone();
    gpui::canvas(
        move |card, window, cx| {
            window.defer(cx, move |window, _| {
                let view = scroll.bounds();
                let by = scroll_by(
                    [view.top(), view.bottom()],
                    [card.top(), card.bottom() + px(16.)],
                );
                if by != px(0.) {
                    let at = scroll.offset();
                    scroll.set_offset(gpui::point(at.x, at.y - by));
                    window.refresh();
                }
            })
        },
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
}

/// How far down a page goes to show `item` in its `view`, each a top and a
/// bottom: not at all when it shows already, and never past the item's top.
fn scroll_by(view: [gpui::Pixels; 2], item: [gpui::Pixels; 2]) -> gpui::Pixels {
    (item[1] - view[1]).max(px(0.)).min(item[0] - view[0])
}

/// What a yes to a `question_card` does.
pub(crate) fn question_text(text: impl Into<SharedString>, theme: &Theme) -> gpui::Div {
    div()
        .text_size(px(crate::ui::TEXT))
        .line_height(gpui::relative(1.45))
        .text_color(theme.ink_2)
        .child(text.into())
}

/// A `question_card`'s buttons, at its end.
pub(crate) fn question_answers(no: impl IntoElement, yes: impl IntoElement) -> gpui::Div {
    div()
        .flex()
        .justify_end()
        .gap(px(6.))
        .mt(px(4.))
        .child(no)
        .child(yes)
}

fn bytes_text(bytes: u64) -> String {
    const KB: u64 = 1024;
    const MB: u64 = KB * 1024;
    match bytes {
        bytes if bytes >= MB => trf!(
            "{size} MB",
            size = crate::i18n::decimal(bytes as f64 / MB as f64, 1)
        ),
        bytes if bytes >= KB => trf!(
            "{size} KB",
            size = crate::i18n::decimal(bytes as f64 / KB as f64, 1)
        ),
        bytes => trn!("{count} byte", "{count} bytes", bytes),
    }
}

fn backup_failed(error: &BackupError, cx: &App) -> Notice {
    let reason = match error {
        BackupError::Busy => tr("another backup or restore is already running").into(),
        BackupError::Failed { reason } | BackupError::Io { reason } => reason.clone(),
        BackupError::Stopped => tr("Flumen stopped saving, so the backup stopped.").into(),
        BackupError::WouldReplace { missing } => trn!(
            "{count} file a note shows is missing, so this backup would be incomplete. An incomplete backup is only saved under a new name, so the file already at that name is kept. Choose another name.",
            "{count} files notes show are missing, so this backup would be incomplete. An incomplete backup is only saved under a new name, so the file already at that name is kept. Choose another name.",
            *missing
        ),
        BackupError::AiChangesMoved => {
            tr("an AI app changed your notes while the backup ran, so it stopped and the last backup is kept. Try again.")
                .into()
        }
    };
    if probing(cx) {
        println!("backup-refused reason={reason}");
    }
    Notice {
        text: trf!("Backup failed: {reason}", reason = reason).into(),
        problem: true,
        probe: "settings-backup-error",
    }
}

fn restore_reason(error: &RestoreError) -> String {
    match error {
        RestoreError::Busy => tr("another backup or restore is already running").into(),
        RestoreError::Io { reason }
        | RestoreError::InvalidArchive { reason }
        | RestoreError::InvalidManifest { reason }
        | RestoreError::CorruptDatabase { reason } => reason.clone(),
        RestoreError::TooNew { found, supported } => trf!(
            "this backup is from a newer Flumen (schema {found}; this Flumen supports {supported})",
            found = found,
            supported = supported
        ),
        RestoreError::BadImageHash { entry } => {
            trf!("the image {entry} in the backup is damaged", entry = entry)
        }
    }
}

/// The Language menu's row ids, which are also its probes: System's, then
/// one per language in the picker's order.
fn language_row_id(choice: i18n::Choice) -> &'static str {
    const IDS: [&str; 20] = [
        "settings-language-system",
        "settings-language-en",
        "settings-language-es",
        "settings-language-tr",
        "settings-language-ko",
        "settings-language-zh-hans",
        "settings-language-zh-hant",
        "settings-language-ja",
        "settings-language-pt-br",
        "settings-language-de",
        "settings-language-fr",
        "settings-language-pl",
        "settings-language-ru",
        "settings-language-uk",
        "settings-language-ar",
        "settings-language-it",
        "settings-language-nl",
        "settings-language-hi",
        "settings-language-id",
        "settings-language-vi",
    ];
    let index = match choice {
        i18n::Choice::System => 0,
        i18n::Choice::Lang(lang) => i18n::Lang::LISTED
            .iter()
            .position(|each| *each == lang)
            .map_or(0, |at| at + 1),
    };
    IDS[index]
}

// ---- Storage ---------------------------------------------------------------

/// What Settings' Storage section shows: what the data folder's images and
/// kept PDFs take, measured off the main thread as the popover opens.
struct Storage {
    images: Option<u64>,
    /// How many image files the data folder holds.
    image_count: Option<usize>,
    pdfs: Option<u64>,
    /// The copy whose **Remove** was pressed once and waits for a second
    /// press. Nothing is removed without asking.
    armed: Option<flumen_model::ImageHash>,
}

impl Storage {
    fn measure(cx: &mut Context<SettingsPage>) -> Storage {
        let images = cx.global::<crate::pdf::PdfDataDir>().0.join("images");
        let pdfs = cx.global::<crate::pdf::PdfFiles>().0.dir().to_owned();
        let sizes = cx.background_executor().spawn(async move {
            let count = std::fs::read_dir(&images).map_or(0, |dir| {
                dir.filter_map(Result::ok)
                    .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
                    .count()
            });
            (
                flumen_store::folder_size(&images),
                count,
                flumen_store::folder_size(&pdfs),
            )
        });
        cx.spawn(async move |panel, cx| {
            let (images, count, pdfs) = sizes.await;
            let _ = panel.update(cx, |panel, cx| {
                panel.storage.images = Some(images);
                panel.storage.image_count = Some(count);
                panel.storage.pdfs = Some(pdfs);
                cx.notify();
            });
        })
        .detach();
        Storage {
            images: None,
            image_count: None,
            pdfs: None,
            armed: None,
        }
    }
}

impl SettingsPage {
    /// Storage: what imported images and kept PDFs take, each kept copy with
    /// its size, when it was last opened, and a button that removes it after
    /// a second press. A copy no note has used in 90 days says so.
    fn storage_section(&self, theme: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let library = self.library.read(cx);
        let now = Clock::now(cx);
        let copies = library.kept_copies();
        let offered: std::collections::BTreeSet<_> = library
            .copies_to_offer(now)
            .into_iter()
            .map(|copy| copy.hash)
            .collect();
        let images_count = |n: usize| trn!("{count} image", "{count} images", n);
        let copies_count = |n: usize| trn!("{count} copy", "{count} copies", n);
        // The count, then what it takes once there is something.
        let images_text = match (self.storage.image_count, self.storage.images) {
            (Some(0), _) => images_count(0),
            (Some(n), Some(bytes)) => trf!(
                "{count}, {size}",
                count = images_count(n),
                size = bytes_text(bytes)
            ),
            _ => "\u{2026}".to_owned(),
        };
        let copies_text = match (copies.len(), self.storage.pdfs) {
            (0, _) => copies_count(0),
            (n, Some(bytes)) => trf!(
                "{count}, {size}",
                count = copies_count(n),
                size = bytes_text(bytes)
            ),
            (n, None) => copies_count(n),
        };
        let today = Clock::today(cx);
        let mut rows: Vec<AnyElement> = vec![];
        for (ix, copy) in copies.iter().enumerate() {
            let name = copy
                .notes
                .iter()
                .filter_map(|id| library.space(*id))
                .find_map(|space| space.title().map(|t| t.as_str().to_owned()))
                .unwrap_or_else(|| tr("Untitled").into());
            let unused = offered.contains(&copy.hash);
            let armed = self.storage.armed == Some(copy.hash);
            let hash = copy.hash;
            let size = bytes_text(copy.size);
            // Each variant is a whole entry, so a language can make "opened"
            // agree with the copy it describes.
            let detail = match (copy.opened_at, unused) {
                (None, false) => trf!("{size}, never opened", size = size),
                (None, true) => trf!("{size}, never opened, unused for 90 days", size = size),
                (Some(at), unused) => {
                    let day = dates::chip_in_sentence(
                        platform::local_day(flumen_model::Timestamp::from_millis(at)),
                        today,
                    );
                    match unused {
                        false => trf!("{size}, opened {day}", size = size, day = day),
                        true => trf!(
                            "{size}, opened {day}, unused for 90 days",
                            size = size,
                            day = day
                        ),
                    }
                }
            };
            let danger = theme.danger;
            let remove = crate::ui::button_rest(
                keys::tab_stop(
                    div().id(("storage-remove", ix)),
                    Role::Button,
                    if armed {
                        tr("Remove this copy now")
                    } else {
                        tr("Remove copy")
                    },
                    theme,
                ),
                crate::ui::Kind::Quiet,
                crate::ui::Size::Small,
                theme,
            )
            .hover(move |s| s.text_color(danger))
            .when(armed, |button| button.text_color(danger))
            .child(if armed { tr("Remove?") } else { tr("Remove") })
            .child(probe("storage-remove", ix))
            .cursor_pointer()
            .on_click(cx.listener(move |panel, _, _, cx| panel.remove_copy(hash, cx)));
            rows.push(
                setting_row(
                    SharedString::from(name),
                    Some(detail_text(detail, theme).into_any_element()),
                    remove,
                )
                .relative()
                .child(probe("storage-copy", ix))
                .into_any_element(),
            );
        }
        let offer = (!offered.is_empty()).then(|| {
            detail_text(
                trn!(
                    "{count} copy no note has used in 90 days. Remove them below if you like.",
                    "{count} copies no note has used in 90 days. Remove them below if you like.",
                    offered.len()
                ),
                theme,
            )
            .into_any_element()
        });
        let value = |text: String| {
            div()
                .flex_none()
                .text_size(px(crate::ui::TEXT))
                .text_color(theme.ink_2)
                .child(text)
        };
        let hint = match offer {
            Some(offer) => Some(offer),
            None if copies.is_empty() => {
                Some(detail_text(tr("Use the PDF menu to keep a copy."), theme).into_any_element())
            }
            None => None,
        };
        let space_rows = [
            setting_row(tr("Images"), None, value(images_text))
                .relative()
                .child(probe("storage-summary", 0))
                .into_any_element(),
            setting_row(tr("Kept PDFs"), hint, value(copies_text)).into_any_element(),
        ];
        let copies_list = group_box(rows, theme)
            .id("storage-copies")
            .into_any_element();
        let mut out = group(tr("Space used"), space_rows, copies.is_empty(), theme);
        if !copies.is_empty() {
            out.push(group_heading(tr("Kept PDF copies"), theme).into_any_element());
            out.push(copies_list);
        }
        out
    }

    /// The first press arms **Remove**, and the second removes the copy:
    /// each note that kept it links to the file it came from again, and the
    /// file goes once that has committed.
    fn remove_copy(&mut self, hash: flumen_model::ImageHash, cx: &mut Context<Self>) {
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
        let keys =
            self.focus.contains_focused(window, cx) || self.nav_focus.contains_focused(window, cx);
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
            // The timer's one set of settings: number boxes with their
            // units, and the two switches, under the page's heads.
            (Section::Timer, None) => {
                crate::focus_page::timer_settings_rows(&self.library, &theme, cx)
            }
            (Section::Calendars, None) => self
                .calendars
                .clone()
                .map(|calendars| vec![calendars.into_any_element()])
                .unwrap_or_default(),
            (Section::LocalAi, None) => self
                .local_ai
                .clone()
                .map(|ai| vec![ai.into_any_element()])
                .unwrap_or_default(),
            (Section::Backup, None) => self.backup(&theme, cx),
            (Section::Storage, None) => self.storage_section(&theme, cx),
        };
        div()
            .id("settings")
            .role(Role::Main)
            .aria_label(tr("Settings"))
            .track_focus(&self.focus)
            .relative()
            .when(keys, |page| page.child(probe("settings-keys", 0)))
            .flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(crate::scrollbar::over(
                div()
                    .id("settings-content")
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .px(gpui::relative(0.05))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .w_full()
                            .max_w(px(680.))
                            .mx_auto()
                            .pt(px(30.))
                            .pb(px(50.))
                            .text_color(theme.ink)
                            .child(
                                div()
                                    .font_family(crate::ui::display_face())
                                    .text_size(px(crate::tasks::PAGE_TITLE))
                                    .line_height(px(34.))
                                    .font_weight(crate::ui::BOLD)
                                    .child(section.label()),
                            )
                            .children(body),
                    ),
                self.scroll.clone(),
                self.scroll_bar.clone(),
            ))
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
    fn a_page_scrolls_just_far_enough_to_show_a_card() {
        for (card, by) in [
            ([120., 180.], 0.),
            ([100., 200.], 0.),
            // Cut off below, and all below.
            ([150., 230.], 30.),
            ([250., 300.], 100.),
            // Taller than the page: its top stays in view.
            ([150., 400.], 50.),
            // Above.
            ([40., 90.], -60.),
        ] {
            assert_eq!(
                scroll_by([px(100.), px(200.)], card.map(px)),
                px(by),
                "{card:?}"
            );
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
