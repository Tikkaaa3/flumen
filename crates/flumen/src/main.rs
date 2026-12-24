#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

// The interface's texts; first, so its macros (`trf!`, `trn!`) reach every
// module.
#[macro_use]
mod i18n;

mod autoscroll;
mod calendars;
mod capture;
mod chime;
mod clock;
mod context_menu;
mod editor;
mod error_window;
mod export_all;
mod float;
mod focus_page;
mod highlight;
mod images;
mod key_sheet;
mod keys;
mod loads;
mod mcp;
mod motion;
mod movement;
mod open_file;
mod open_folder;
mod palette;
mod pdf;
mod picker;
mod platform;
mod quit_ask;
mod reminders;
mod replay;
mod report;
mod rows;
mod scrollbar;
mod search;
mod session;
mod settings;
mod shell;
mod sideways;
mod spaces;
mod tabs;
mod tasks;
mod text_field;
mod theme;
mod ticker;
mod titlebar;
mod ui;

use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use flumen_model::{Hotkey, Library};
use gpui::{App, AppContext, WindowAppearance};
use gpui_platform::application;

use crate::clock::Clock;
use crate::report::{
    CanvasReport, CodeReport, FloatReport, FocusReport, InkReport, PageReport, Report, SplitReport,
    ToolbarReport,
};
use crate::shell::{Shell, Startup};
use crate::theme::Theme;

struct Args {
    data_dir: PathBuf,
    /// No `--data-dir`: the person's own folder, not a check's.
    default_data_dir: bool,
    exit_after_first_frame: bool,
    report_latency: bool,
    report_pages: bool,
    report_ink: bool,
    report_canvas: bool,
    report_focus: bool,
    report_float: bool,
    report_code: bool,
    report_toolbar: bool,
    window_size: Option<(f32, f32)>,
    no_activate: bool,
    no_companion: bool,
    /// `--tray` launches Flumen silently in the system tray with the main
    /// window hidden and without stealing focus (used by the `--mcp` bridge).
    start_in_tray: bool,
    hotkey_taken: Vec<Hotkey>,
    slow_loads: Option<Duration>,
    replay: Option<Vec<replay::Step>>,
    appearance: Option<WindowAppearance>,
    toolbar: Option<theme::ToolbarStyle>,
    /// `--windows-build`: the Windows build a replay pretends.
    windows_build: Option<u32>,
    /// `--language`: the interface language for this launch, unsaved.
    language: Option<i18n::Choice>,
    clock_offset_ms: i64,
    google_endpoint: Option<String>,
    google_task_calendar: Option<String>,
    /// `--report-pdf` prints what the PDF panes did when the app quits.
    report_pdf: bool,
    /// Files named on the command line, as Explorer's **Open with** passes
    /// one: each opens as a PDF note.
    open: Vec<PathBuf>,
}

impl Args {
    /// `--data-dir <path>` replaces the default folder, `%APPDATA%\Flumen` in
    /// the installer's build and `%APPDATA%\Flumen-dev` in every other, for
    /// tests and measurements. `--exit-after-first-frame` prints startup timing and quits.
    /// `--report-latency` prints editor timings when the app quits.
    /// `--report-pages` prints, when the app quits, each settled placement
    /// that differed from the one before, for scripts that check breaks.
    /// `--report-ink` does the same for every stroke's anchor and place.
    /// `--report-canvas` does it for a canvas's boxes, its view, and what
    /// the pointer is doing. `--report-focus` does it for the Tasks view
    /// and its rows. `--report-float` does it for the floating companion.
    /// `--report-code` does it for the code blocks in view and their
    /// colours. `--report-toolbar` does it for the editor's toolbar, and
    /// prints each tooltip it showed.
    /// `--window-size <w>x<h>` opens the main window at that size in
    /// logical pixels instead of 1040 by 680, so a check can keep a
    /// viewport the size an older build's was.
    /// `--theme light|dark` replaces the Windows setting at launch, so
    /// scripts can capture both palettes, and `--toolbar dock|ribbon` the
    /// Toolbar setting, so checks run in both styles. `--language <code>`
    /// sets the interface language for one launch without saving it:
    /// `system`, a code such as `de` or `zh-Hant`, or `pseudo`, the
    /// development language that shows each text longer and accented. A
    /// replay runs in English unless it says otherwise. `--no-activate` opens the window
    /// without taking the foreground, so a scripted launch leaves the
    /// desktop to whoever is using it. `--no-companion` runs with the
    /// floating companion off whatever the stored setting says, and changes
    /// no setting, so closing the window quits and no icon appears.
    /// `--hotkey-taken <hotkey>` makes a replay's pretended hotkey
    /// registration refuse that hotkey, such as `Ctrl+Alt+N`, as Windows
    /// does when another app holds it. `--replay <file>` feeds the steps
    /// in a JSON file to the window after its first frame, and quits with
    /// exit code 3 when one fails (see `replay.rs`). `--slow-loads <ms>` makes every document take that much
    /// longer to load, so a check can act while one loads.
    /// `--clock-offset <ms>`
    /// moves the app's
    /// clock that far from the system's, and the app prints the offset as
    /// `clock-offset=<ms>` when it quits, so a check can restart on the
    /// same timeline.
    /// `--windows-build <build>` makes a replay look as it does on that build
    /// of Windows, such as 19045 for Windows 10 22H2: the caption buttons'
    /// font, the line along the window's top, and the companion's tint.
    /// Without a replay it is refused.
    /// `--google-endpoint <url>` talks to a stand-in for Google on this
    /// computer, such as `http://127.0.0.1:5000`, and takes no other host.
    /// `--google-task-calendar <name>` gives Flumen's own calendar in Google
    /// another name than "Flumen", so a test never writes in the real one.
    fn from_env() -> Result<Args, String> {
        let mut data_dir = None;
        let mut exit_after_first_frame = false;
        let mut report_latency = false;
        let mut report_pages = false;
        let mut report_ink = false;
        let mut report_canvas = false;
        let mut report_focus = false;
        let mut report_float = false;
        let mut report_code = false;
        let mut report_toolbar = false;
        let mut window_size = None;
        let mut no_activate = false;
        let mut no_companion = false;
        let mut start_in_tray = false;
        let mut hotkey_taken = Vec::new();
        let mut slow_loads = None;
        let mut replay = None;
        let mut appearance = None;
        let mut toolbar = None;
        let mut windows_build = None;
        let mut language = None;
        let mut clock_offset_ms = 0;
        let mut google_endpoint = None;
        let mut google_task_calendar = None;
        let mut report_pdf = false;
        let mut open = Vec::new();
        let mut args = std::env::args_os().skip(1);
        while let Some(arg) = args.next() {
            match arg.to_str() {
                Some("--data-dir") => {
                    let dir = args.next().ok_or("--data-dir needs a folder")?;
                    data_dir = Some(PathBuf::from(dir));
                }
                Some("--exit-after-first-frame") => exit_after_first_frame = true,
                Some("--report-latency") => report_latency = true,
                Some("--report-pages") => report_pages = true,
                Some("--report-ink") => report_ink = true,
                Some("--report-canvas") => report_canvas = true,
                Some("--report-focus") => report_focus = true,
                Some("--report-float") => report_float = true,
                Some("--report-code") => report_code = true,
                Some("--report-toolbar") => report_toolbar = true,
                Some("--window-size") => {
                    let size = args.next();
                    window_size = Some(window_size_arg(size.as_ref().and_then(|a| a.to_str()))?);
                }
                Some("--no-activate") => no_activate = true,
                Some("--no-companion") => no_companion = true,
                Some("--tray") => start_in_tray = platform::HAS_COMPANION,
                Some("--hotkey-taken") => {
                    let hotkey = args
                        .next()
                        .as_ref()
                        .and_then(|a| a.to_str())
                        .and_then(Hotkey::parse)
                        .ok_or("--hotkey-taken needs a hotkey such as Ctrl+Alt+N")?;
                    hotkey_taken.push(hotkey);
                }
                Some("--slow-loads") => {
                    let ms: u64 = args
                        .next()
                        .as_ref()
                        .and_then(|a| a.to_str())
                        .and_then(|a| a.parse().ok())
                        .ok_or("--slow-loads needs whole milliseconds")?;
                    slow_loads = Some(Duration::from_millis(ms));
                }
                Some("--replay") => {
                    let file = args.next().ok_or("--replay needs a file")?;
                    let text = std::fs::read_to_string(&file)
                        .map_err(|e| format!("--replay {}: {e}", file.display()))?;
                    let steps = replay::parse(&text)
                        .map_err(|e| format!("--replay {}: {e}", file.display()))?;
                    replay = Some(steps);
                }
                Some("--clock-offset") => {
                    clock_offset_ms = args
                        .next()
                        .as_ref()
                        .and_then(|a| a.to_str())
                        .and_then(|a| a.parse().ok())
                        .ok_or("--clock-offset needs whole milliseconds")?;
                }
                Some("--google-endpoint") => {
                    let url = args.next().and_then(|a| a.into_string().ok());
                    google_endpoint = Some(url.ok_or("--google-endpoint needs a link")?);
                }
                Some("--google-task-calendar") => {
                    let name = args.next().and_then(|a| a.into_string().ok());
                    google_task_calendar = Some(name.ok_or("--google-task-calendar needs a name")?);
                }
                Some("--theme") => {
                    appearance = match args.next().as_ref().and_then(|a| a.to_str()) {
                        Some("light") => Some(WindowAppearance::Light),
                        Some("dark") => Some(WindowAppearance::Dark),
                        _ => return Err("--theme needs light or dark".into()),
                    };
                }
                Some("--toolbar") => {
                    let style = args.next();
                    toolbar = Some(
                        style
                            .as_ref()
                            .and_then(|a| a.to_str())
                            .and_then(theme::ToolbarStyle::from_key)
                            .ok_or("--toolbar needs dock or ribbon")?,
                    );
                }
                Some("--windows-build") => {
                    let build: u32 = args
                        .next()
                        .as_ref()
                        .and_then(|a| a.to_str())
                        .and_then(|a| a.parse().ok())
                        .ok_or("--windows-build needs a build number such as 19045")?;
                    windows_build = Some(build);
                }
                Some("--language") => {
                    let code = args.next();
                    language = Some(
                        code.as_ref()
                            .and_then(|a| a.to_str())
                            .and_then(i18n::Choice::from_key)
                            .ok_or("--language needs system, pseudo or a code such as de")?,
                    );
                }
                Some("--report-pdf") => report_pdf = true,
                _ if !arg.to_string_lossy().starts_with("--") => open.push(PathBuf::from(arg)),
                _ => return Err(format!("unknown argument {}", arg.display())),
            }
        }
        if windows_build.is_some() && replay.is_none() {
            return Err("--windows-build is only for a --replay".into());
        }
        let default_data_dir = data_dir.is_none();
        let data_dir = data_dir
            .or_else(platform::take_default_data_dir)
            .ok_or("APPDATA is not set, so pass --data-dir")?;
        // A replay runs in English, whatever Windows is set to, so the
        // checks read the texts they expect.
        let language = language.or(replay
            .is_some()
            .then_some(i18n::Choice::Lang(i18n::Lang::En)));
        Ok(Args {
            data_dir,
            default_data_dir,
            exit_after_first_frame,
            report_latency,
            report_pages,
            report_ink,
            report_canvas,
            report_focus,
            report_float,
            report_code,
            report_toolbar,
            window_size,
            no_activate,
            no_companion,
            start_in_tray,
            hotkey_taken,
            slow_loads,
            replay,
            appearance,
            toolbar,
            windows_build,
            language,
            clock_offset_ms,
            google_endpoint,
            google_task_calendar,
            report_pdf,
            open,
        })
    }
}

/// `--window-size`'s value, `<w>x<h>` in logical pixels, each finite and
/// at least the window's minimum.
fn window_size_arg(arg: Option<&str>) -> Result<(f32, f32), String> {
    let (min_w, min_h) = shell::MIN_WINDOW;
    let at_least = |text: &str, min: f32| {
        text.parse()
            .ok()
            .filter(|v: &f32| v.is_finite() && *v >= min)
    };
    arg.and_then(|a| a.split_once('x'))
        .and_then(|(w, h)| Some((at_least(w, min_w)?, at_least(h, min_h)?)))
        .ok_or_else(|| {
            format!("--window-size needs a size such as 1040x716, at least {min_w}x{min_h}")
        })
}

/// What a launch says when it couldn't finish a restore, with the reason and
/// the folder to clear of other programs. Every error `finish_pending_restore`
/// returns leaves its marker in place, so the next launch takes the same
/// restore up again, and the data it was to replace is still beside it.
fn restore_failure(error: &std::io::Error, data_dir: &Path) -> String {
    trf!(
        "Flumen could not finish restoring your backup.\n\n{error}\n\n\
         Your data has not been lost: the restore will be tried again the next \
         time Flumen starts. If this keeps happening, close any program that may \
         be using the folder {folder} and start Flumen again.",
        error = error,
        folder = data_dir.display()
    )
}

/// Reads the Language setting before the app starts, so a box shown before
/// the window opens speaks the chosen language.
fn load_language_early(data_dir: &Path, language: Option<i18n::Choice>) {
    let text = std::fs::read(data_dir.join("appearance.json")).ok();
    i18n::load(text.as_deref(), language);
}

/// Runs the app and returns when it quits. `Err` holds the reason when it
/// ended before the app's own code began: the framework panics when Direct3D,
/// which draws every window, can't start. The app sets the flag it is given
/// as its first step, and a panic after that goes on as it would without this.
fn run_app(run: impl FnOnce(Rc<Cell<bool>>)) -> Result<(), String> {
    let begun = Rc::new(Cell::new(false));
    let flag = begun.clone();
    let Err(panic) = catch_unwind(AssertUnwindSafe(|| run(flag))) else {
        return Ok(());
    };
    if begun.get() {
        resume_unwind(panic);
    }
    Err(panic
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| panic.downcast_ref::<&str>().map(|text| text.to_string()))
        .unwrap_or_default())
}

/// What a launch says when the graphics could not start.
fn graphics_failure(reason: &str) -> String {
    trf!(
        "Flumen could not start its graphics (Direct3D).\n\n{error}\n\n\
         Restart your PC or update its graphics driver, then start Flumen \
         again. Your notes are safe.",
        error = reason
    )
}

/// What a launch says when a restore is still pending after the old instance
/// held the single-instance claim for the whole wait.
const RESTORE_STILL_CLOSING: &str = i18n::tx(
    "Another Flumen window is still open, so your \
     backup has not been restored yet. Close every Flumen window, then start \
     Flumen again: the restore will finish then.",
);

/// Whether the five-second wait for the old instance still leaves a restore to
/// report. It can finish while this launch waits: then another launch owns the
/// restored data and this one is an ordinary second launch, not a warning.
fn restore_still_waiting(pending_before: bool, pending_after: bool) -> bool {
    pending_before && pending_after
}

fn main() {
    // `flumen.exe --notification-click` answers one click on a notification,
    // for COM, and opens no window itself.
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == platform::CLICK_ARG)
    {
        std::process::exit(platform::serve_toast_click());
    }
    // `flumen.exe --mcp` is the MCP bridge an AI app starts once the user
    // connects it in Settings. It speaks MCP on stdin and stdout and never
    // opens a window, takes the single-instance claim, or opens the store.
    if std::env::args_os().nth(1).is_some_and(|arg| arg == "--mcp") {
        let rest = std::env::args_os().skip(2).collect();
        let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("flumen.exe"));
        // The bridge serves the `flumen` skill, rendered here, where the
        // skill's templates live.
        let hooks = flumen_mcp::Hooks {
            skill_files: Box::new(mcp::mcp_skill_files),
            jobs: Box::new(mcp::mcp_jobs),
            user_skills: Box::new(mcp::mcp_user_skills),
        };
        std::process::exit(flumen_mcp::run_with(
            rest,
            platform::default_data_dir(),
            exe,
            hooks,
        ));
    }
    let started = Instant::now();
    let mut args = Args::from_env().unwrap_or_else(|problem| {
        eprintln!("flumen: {problem}");
        std::process::exit(2);
    });
    if let Some(build) = args.windows_build {
        platform::pretend_windows_build(build);
    }
    let google = calendars::GoogleSetup::from_flags(
        args.google_endpoint.as_deref(),
        args.google_task_calendar.as_deref(),
    )
    .unwrap_or_else(|problem| {
        eprintln!("flumen: {problem}");
        std::process::exit(2);
    });
    // Before the store opens: a second launch on the same data folder only
    // wakes the first and leaves the file to it. When restarting into a
    // pending restore, wait briefly for the exiting instance to release its
    // event handle.
    let pending_restore = flumen_store::has_pending_restore(&args.data_dir);
    let mut claim_tries = 0;
    let first = loop {
        match platform::claim_instance(&args.data_dir) {
            platform::Instance::Second(_) if pending_restore && claim_tries < 250 => {
                claim_tries += 1;
                std::thread::sleep(Duration::from_millis(20));
            }
            // A launch that found a pending restore waited five seconds for
            // the old instance to let go. If the restore is still pending, say
            // so instead of returning as an ordinary second launch: otherwise
            // it would silently wait for the next start. If another launch
            // finished the restore during the wait, no restore waits here any
            // more, so this is a second launch rather than a warning.
            platform::Instance::Second(running) if pending_restore => {
                if !restore_still_waiting(
                    pending_restore,
                    flumen_store::has_pending_restore(&args.data_dir),
                ) {
                    // The restore finished during the wait. A check still must
                    // not pass by waking someone else's Flumen, so it takes the
                    // same refusal as any other second launch.
                    if args.replay.is_some() || args.exit_after_first_frame {
                        eprintln!(
                            "flumen: another Flumen has {} open, so this run cannot start",
                            args.data_dir.display()
                        );
                        std::process::exit(2);
                    }
                    if args.start_in_tray && args.open.is_empty() {
                        return;
                    }
                    println!("flumen: second-launch woke={}", running.wake());
                    return;
                }
                eprintln!(
                    "flumen: the restore is waiting for another Flumen to close on {}",
                    args.data_dir.display()
                );
                // A check or silent tray launch never pops a foreground box.
                if args.replay.is_none() && !args.exit_after_first_frame && !args.start_in_tray {
                    load_language_early(&args.data_dir, args.language);
                    platform::show_fatal_error("Flumen", i18n::tr(RESTORE_STILL_CLOSING));
                }
                std::process::exit(1);
            }
            // A check's launch must run its own steps or fail. It never passes
            // by waking someone else's Flumen.
            platform::Instance::Second(_)
                if args.replay.is_some() || args.exit_after_first_frame =>
            {
                eprintln!(
                    "flumen: another Flumen has {} open, so this run cannot start",
                    args.data_dir.display()
                );
                std::process::exit(2);
            }
            platform::Instance::Second(running) => {
                // Silent tray launch while Flumen is already running must NOT
                // pop up the main window or steal focus.
                if args.start_in_tray && args.open.is_empty() {
                    return;
                }
                // Open with: the running Flumen opens the file once woken.
                pdf::post_open_requests(&args.data_dir, &args.open);
                println!("flumen: second-launch woke={}", running.wake());
                return;
            }
            platform::Instance::First(first) => break first,
        }
    };
    let restored = match flumen_store::finish_pending_restore(&args.data_dir) {
        Ok(Some(before)) => {
            println!("restored before={}", before.display());
            true
        }
        Ok(None) => false,
        Err(error) => {
            eprintln!("flumen: restore failed: {error}");
            // A check or silent tray launch never pops a foreground box.
            if args.replay.is_none() && !args.exit_after_first_frame && !args.start_in_tray {
                load_language_early(&args.data_dir, args.language);
                platform::show_fatal_error("Flumen", &restore_failure(&error, &args.data_dir));
            }
            std::process::exit(1);
        }
    };
    let launch = float::Launch {
        first,
        companion: platform::HAS_COMPANION && !args.no_companion,
        take_foreground: !args.no_activate,
        system_wide: args.replay.is_none() && !args.exit_after_first_frame,
        start_in_tray: args.start_in_tray,
        taken: std::mem::take(&mut args.hotkey_taken),
    };
    // The storage thread opens and loads the file while GPUI spends about
    // 105 ms on platform and DirectX setup.
    // A folder an older Focus left holds `focus.db`, renamed here once.
    let (db_path, renamed) = flumen_store::database_path(&args.data_dir);
    if let flumen_store::Renamed::Kept { error } = &renamed {
        eprintln!(
            "flumen: couldn't rename {} to {} ({error}), so this run opens it as it is",
            db_path.display(),
            flumen_store::DB_FILE
        );
    }
    let storage = flumen_store::start(db_path);
    // The installed app on the person's own folder takes over from an
    // installed Focus: its scheduled reminders and app id go. A check, which
    // always names its folder, never touches them.
    let installed_run =
        args.default_data_dir && args.replay.is_none() && flumen_mcp::data_dir::installer_build();
    if installed_run {
        std::thread::spawn(platform::forget_legacy_app_id);
    }
    // Only this run may put the flumen command on the user's PATH, when an
    // app that uses it is connected.
    platform::path_env::allow(installed_run);
    // And only this run may have a click on a notification open it.
    platform::allow_toast_click(installed_run);
    let images = std::sync::Arc::new(flumen_store::ImageStore::new(args.data_dir.join("images")));

    // A check, a silent tray launch, or one that leaves the foreground alone
    // never pops a box.
    let quiet = args.replay.is_some()
        || args.exit_after_first_frame
        || args.start_in_tray
        || args.no_activate;
    let (data_dir, language) = (args.data_dir.clone(), args.language);
    #[cfg(target_os = "macos")]
    let (give, given) = async_channel::unbounded();
    let on_start = move |cx: &mut App| {
        // The Windows backend keeps running after the last window closes,
        // and a companion window alone does not keep the app open.
        cx.on_window_closed(|cx, _| {
            if !cx.windows().iter().any(|w| w.downcast::<Shell>().is_some()) {
                cx.quit();
            }
        })
        .detach();
        theme::load_appearance(
            args.data_dir.join("appearance.json"),
            args.toolbar,
            args.language,
        );
        Theme::init(args.appearance, cx);
        Clock::init(args.clock_offset_ms, cx);
        let files = images.clone();
        editor::load_draw_prefs(args.data_dir.join("drawing.json"), cx);
        float::load_bar_prefs(args.data_dir.join("companion.json"), cx);
        cx.set_global(editor::ImageFiles(std::sync::Arc::new(move |hash| {
            files.path(hash)
        })));
        cx.set_global(images::Images(images));
        if args.report_latency {
            cx.set_global(Report::default());
        }
        if args.report_pages {
            cx.set_global(PageReport::default());
            cx.set_global(SplitReport::default());
        }
        if args.report_ink {
            cx.set_global(InkReport::default());
        }
        if args.report_canvas {
            cx.set_global(CanvasReport::default());
        }
        if args.report_focus {
            cx.set_global(FocusReport::default());
        }
        if args.report_float {
            cx.set_global(FloatReport::default());
        }
        if args.report_code {
            cx.set_global(CodeReport::default());
        }
        if args.report_toolbar {
            cx.set_global(ToolbarReport::default());
        }
        if args.report_pdf {
            cx.set_global(pdf::PdfReport::default());
        }
        if let Some(slow) = args.slow_loads {
            cx.set_global(loads::SlowLoads(slow));
        }
        if let Some(steps) = args.replay.take() {
            // The launch that completed a restore is the new instance the
            // restore asked for. Running the script again would restore in a
            // loop, so it starts as a normal launch instead.
            if !restored {
                cx.set_global(replay::Replay::new(steps));
                cx.set_global(replay::Probes::default());
            }
        }

        let app_ready = started.elapsed();
        let (writer, snapshot) = match storage.wait() {
            Ok(opened) => opened,
            Err(error) => {
                if args.start_in_tray {
                    eprintln!("flumen: failed to open storage in --tray mode: {error:?}");
                    cx.quit();
                    return;
                }
                platform::show_menu_bar(cx);
                return error_window::open(error, &args.data_dir, launch.first, cx);
            }
        };
        pdf::init(&args.data_dir, writer.clone(), cx);
        let now = Clock::now(cx);
        let library = cx.new(|_| Library::open(snapshot, writer.clone(), now));
        let purged = library.update(cx, |library, _| library.purge_expired_trash(now));
        if purged.spaces > 0 {
            if !purged.freed_pdfs.is_empty() && writer.flush(Duration::from_secs(2)).is_ok() {
                let kept = library.read(cx).kept_hashes();
                let files = cx.global::<pdf::PdfFiles>().clone();
                for hash in purged.freed_pdfs {
                    let _ = files.remove_unkept(hash, &kept);
                }
            }
            println!("trash-expired removed={}", purged.spaces);
        }
        let (unused_images, unused_bytes) = writer.remove_unused_images(&args.data_dir);
        if unused_images > 0 {
            println!("orphan-images removed={unused_images} bytes={unused_bytes}");
        }
        let storage_ready = started.elapsed();

        // GPUI runs this callback synchronously inside `App::shutdown` and
        // limits only the returned future to 200 ms (gpui `app.rs:1233`), so
        // the blocking flush always gets its full timeout.
        let quit_writer = writer.clone();
        let windows_build = args.windows_build;
        cx.on_app_quit(move |cx| {
            // A quit with the window still open, as `--replay` and the
            // tray's Quit do, saves the canvas view first. Closing the
            // window saves it as it closes.
            for window in cx.windows() {
                if let Some(shell) = window.downcast::<Shell>() {
                    let _ = shell.update(cx, |shell, _, cx| shell.before_quit(cx));
                }
            }
            if let Some(bridge) = mcp::get(cx) {
                bridge.update(cx, |bridge, _| bridge.before_quit());
            }
            // Each note changed since its newest version keeps one, inside
            // the same wait as the flush.
            quit_writer.keep_versions();
            // A failure here was asked about before the quit (`quit_ask`),
            // except for what the quit steps themselves just saved.
            if let Err(error) = quit_writer.flush(Duration::from_secs(2)) {
                eprintln!("flumen: the last save before quitting failed: {error:?}");
            }
            if let Some(report) = cx.try_global::<Report>() {
                for line in report.lines() {
                    println!("{line}");
                }
            }
            if let Some(report) = cx.try_global::<PageReport>() {
                for line in report.lines() {
                    println!("{line}");
                }
            }
            if let Some(report) = cx.try_global::<SplitReport>() {
                for line in report.lines() {
                    println!("{line}");
                }
            }
            if let Some(report) = cx.try_global::<InkReport>() {
                for line in report.lines() {
                    println!("{line}");
                }
            }
            if let Some(report) = cx.try_global::<FocusReport>() {
                for line in report.lines() {
                    println!("{line}");
                }
            }
            if let Some(report) = cx.try_global::<FloatReport>() {
                for line in report.lines() {
                    println!("{line}");
                }
            }
            if let Some(report) = cx.try_global::<CanvasReport>() {
                for line in report.lines() {
                    println!("{line}");
                }
            }
            if let Some(report) = cx.try_global::<CodeReport>() {
                for line in report.lines() {
                    println!("{line}");
                }
            }
            if let Some(report) = cx.try_global::<ToolbarReport>() {
                for line in report.lines() {
                    println!("{line}");
                }
            }
            if let Some(report) = cx.try_global::<pdf::PdfReport>() {
                for line in report.lines() {
                    println!("{line}");
                }
            }
            if let Some(build) = windows_build {
                println!(
                    "window-look build={build} font=\"{}\" blur={}",
                    ui::caption_face(),
                    platform::acrylic()
                );
            }
            if let Some(line) = replay::painted_line(cx) {
                println!("{line}");
            }
            println!("clock-offset={}", Clock::offset_ms(cx));
            async {}
        })
        .detach();

        cx.set_reduce_motion(platform::reduced_motion());
        keys::bind_all(cx);
        platform::show_menu_bar(cx);
        // Before the window, which hands macOS the reminders.
        #[cfg(target_os = "macos")]
        platform::hear_notices(&args.data_dir, shell::reopen, cx);
        // Where Flumen has no AI apps or no calendars, their code never
        // starts: it would change what notes from another system hold for
        // them, such as sign out of a Google account it finds no key for.
        if platform::HAS_AI_APPS {
            mcp::McpBridge::init(
                library.clone(),
                writer.clone(),
                args.data_dir.clone(),
                launch.system_wide,
                cx,
            );
        } else {
            mcp::keep_sharing_tag(&library, &args.data_dir, cx);
        }
        if platform::HAS_CALENDARS {
            calendars::init(library.clone(), args.data_dir.clone(), google, cx);
        }
        shell::bind_navigation(library.clone(), cx);
        let opens = library.clone();
        shell::open_main_window(
            library,
            writer,
            Startup {
                started,
                app_ready,
                storage_ready,
                data_dir: args.data_dir.clone(),
                exit_after_first_frame: args.exit_after_first_frame,
                activate: !args.no_activate && !args.start_in_tray,
                start_in_tray: args.start_in_tray,
                window_size: args.window_size,
            },
            launch,
            cx,
        );
        #[cfg(target_os = "macos")]
        open_file::open_given(given, opens.clone(), cx);
        pdf::open_on_launch(std::mem::take(&mut args.open), opens, cx);
    };
    let ran = run_app(|begun| {
        let app = application();
        // Only a Mac asks this.
        app.on_reopen(shell::reopen);
        #[cfg(target_os = "macos")]
        platform::hear_files(&app, give);
        app.run(move |cx| {
            begun.set(true);
            on_start(cx);
        });
    });
    if let Err(reason) = ran {
        eprintln!("flumen: the graphics could not start: {reason}");
        if !quiet {
            load_language_early(&data_dir, language);
            platform::show_fatal_error("Flumen", &graphics_failure(&reason));
        }
        std::process::exit(1);
    }

    if replay::failed() {
        std::process::exit(3);
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{
        RESTORE_STILL_CLOSING, graphics_failure, restore_failure, restore_still_waiting, run_app,
        window_size_arg,
    };

    #[test]
    fn a_panic_before_the_app_begins_gives_its_reason_for_the_box() {
        let reason = "failed to initialize DirectX: no adapter";
        let ran = run_app(|_| panic!("failed to initialize DirectX: {}", "no adapter"));
        assert_eq!(ran.as_ref().map_err(String::as_str), Err(reason));
        assert_eq!(run_app(|_| panic!("plain")), Err("plain".to_owned()));
        let text = graphics_failure(reason);
        assert!(text.contains("could not start its graphics"));
        assert!(text.contains(reason), "the reason is in the text");
        assert!(text.contains("graphics driver"), "it says what to do");
    }

    #[test]
    fn a_run_that_began_ends_as_it_always_did() {
        assert_eq!(run_app(|begun| begun.set(true)), Ok(()));
        let later = std::panic::catch_unwind(|| {
            run_app(|begun| {
                begun.set(true);
                panic!("a fault in the app");
            })
        });
        let panic = later.expect_err("the app's own panic goes on");
        assert_eq!(panic.downcast_ref(), Some(&"a fault in the app"));
    }

    #[test]
    fn a_stalled_restore_tells_the_person_to_close_every_window_and_start_again() {
        assert!(RESTORE_STILL_CLOSING.contains("Another Flumen window is still open"));
        assert!(RESTORE_STILL_CLOSING.contains("not been restored yet"));
        assert!(RESTORE_STILL_CLOSING.contains("Close every Flumen window"));
        assert!(RESTORE_STILL_CLOSING.contains("start Flumen again"));
        assert!(RESTORE_STILL_CLOSING.contains("restore will finish then"));
    }

    #[test]
    fn a_restore_that_finished_during_the_wait_is_an_ordinary_second_launch() {
        // Started with no restore pending: never warn.
        assert!(!restore_still_waiting(false, false));
        assert!(!restore_still_waiting(false, true));
        // The restore is still pending after the wait: warn.
        assert!(restore_still_waiting(true, true));
        // It finished while this launch waited: wake the running window instead.
        assert!(!restore_still_waiting(true, false));
    }

    #[test]
    fn a_restore_failure_gives_the_reason_and_the_folder_to_clear() {
        let error = std::io::Error::new(std::io::ErrorKind::PermissionDenied, "access denied");
        let text = restore_failure(&error, Path::new(r"C:\Users\me\AppData\Roaming\Flumen"));
        assert!(text.contains("could not finish restoring your backup"));
        assert!(text.contains("access denied"), "the reason is in the text");
        assert!(
            text.contains(r"C:\Users\me\AppData\Roaming\Flumen"),
            "the folder is in the text"
        );
        assert!(
            text.contains("tried again the next time Flumen starts"),
            "it says the next launch retries"
        );
    }

    #[test]
    fn window_size_takes_only_finite_sizes_at_least_the_minimum() {
        assert_eq!(window_size_arg(Some("1040x716")), Ok((1040., 716.)));
        assert_eq!(
            window_size_arg(Some("640x420")),
            Ok((640., 420.)),
            "the minimum"
        );
        for bad in [
            "0x0", "-800x600", "800x-600", "639x420", "640x419", "NaNx600", "800xNaN", "infx600",
            "800xinf", "1040", "x", "",
        ] {
            assert!(window_size_arg(Some(bad)).is_err(), "{bad} is refused");
        }
        assert!(window_size_arg(None).is_err(), "a missing size is refused");
    }
}
