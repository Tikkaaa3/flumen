#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod chime;
mod clock;
mod editor;
mod error_window;
mod focus_page;
mod home;
mod loads;
mod picker;
mod platform;
mod replay;
mod report;
mod rows;
mod shell;
mod spaces;
mod tasks;
mod text_field;
mod theme;
mod ticker;
mod titlebar;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use focus_model::Library;
use gpui::{App, AppContext, WindowAppearance};
use gpui_platform::application;

use crate::clock::Clock;
use crate::report::{CanvasReport, FocusReport, InkReport, PageReport, Report};
use crate::shell::{Shell, Startup};
use crate::theme::Theme;

struct Args {
    data_dir: PathBuf,
    exit_after_first_frame: bool,
    report_latency: bool,
    report_pages: bool,
    report_ink: bool,
    report_canvas: bool,
    report_focus: bool,
    no_activate: bool,
    forget_inbox: bool,
    slow_loads: Option<Duration>,
    replay: Option<Vec<replay::Step>>,
    appearance: Option<WindowAppearance>,
    clock_offset_ms: i64,
}

impl Args {
    /// `--data-dir <path>` replaces `%APPDATA%\Focus`, for tests and
    /// measurements. `--exit-after-first-frame` prints startup timing and quits.
    /// `--report-latency` prints editor timings when the app quits.
    /// `--report-pages` prints, when the app quits, each settled placement
    /// that differed from the one before, for scripts that check breaks.
    /// `--report-ink` does the same for every stroke's anchor and place.
    /// `--report-canvas` does it for a canvas's boxes, its view, and what
    /// the pointer is doing. `--report-focus` does it for the Tasks view
    /// and its rows.
    /// `--theme light|dark` replaces the Windows setting at launch, so
    /// scripts can capture both palettes. `--no-activate` opens the window
    /// without taking the foreground, so a scripted launch leaves the
    /// desktop to whoever is using it. `--replay <file>` feeds the steps
    /// in a JSON file to the window after its first frame, and quits with
    /// exit code 3 when one fails (see `replay.rs`). `--forget-inbox` starts
    /// without the Inbox's document in memory, as a launch whose read of
    /// it failed does, so a check can capture into an Inbox that has to
    /// load first. `--slow-loads <ms>` makes every document take that much
    /// longer to load, so a check can act while one loads.
    /// `--clock-offset <ms>`
    /// moves the app's
    /// clock that far from the system's, and the app prints the offset as
    /// `clock-offset=<ms>` when it quits, so a check can restart on the
    /// same timeline.
    fn from_env() -> Result<Args, String> {
        let mut data_dir = None;
        let mut exit_after_first_frame = false;
        let mut report_latency = false;
        let mut report_pages = false;
        let mut report_ink = false;
        let mut report_canvas = false;
        let mut report_focus = false;
        let mut no_activate = false;
        let mut forget_inbox = false;
        let mut slow_loads = None;
        let mut replay = None;
        let mut appearance = None;
        let mut clock_offset_ms = 0;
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
                Some("--no-activate") => no_activate = true,
                Some("--forget-inbox") => forget_inbox = true,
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
                Some("--theme") => {
                    appearance = match args.next().as_ref().and_then(|a| a.to_str()) {
                        Some("light") => Some(WindowAppearance::Light),
                        Some("dark") => Some(WindowAppearance::Dark),
                        _ => return Err("--theme needs light or dark".into()),
                    };
                }
                _ => return Err(format!("unknown argument {}", arg.display())),
            }
        }
        let data_dir = data_dir
            .or_else(platform::default_data_dir)
            .ok_or("APPDATA is not set, so pass --data-dir")?;
        Ok(Args {
            data_dir,
            exit_after_first_frame,
            report_latency,
            report_pages,
            report_ink,
            report_canvas,
            report_focus,
            no_activate,
            forget_inbox,
            slow_loads,
            replay,
            appearance,
            clock_offset_ms,
        })
    }
}

fn main() {
    let started = Instant::now();
    let mut args = Args::from_env().unwrap_or_else(|problem| {
        eprintln!("focus: {problem}");
        std::process::exit(2);
    });
    // The storage thread opens and loads the file while GPUI spends about
    // 105 ms on platform and DirectX setup.
    let storage = focus_store::start(args.data_dir.join("focus.db"));

    application().run(move |cx: &mut App| {
        // The Windows backend keeps running after the last window closes.
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        Theme::init(args.appearance, cx);
        Clock::init(args.clock_offset_ms, cx);
        if args.report_latency {
            cx.set_global(Report::default());
        }
        if args.report_pages {
            cx.set_global(PageReport::default());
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
        if let Some(slow) = args.slow_loads {
            cx.set_global(loads::SlowLoads(slow));
        }
        if let Some(steps) = args.replay.take() {
            cx.set_global(replay::Replay::new(steps));
            cx.set_global(replay::Probes::default());
        }

        let app_ready = started.elapsed();
        let (writer, mut snapshot) = match storage.wait() {
            Ok(opened) => opened,
            Err(error) => return error_window::open(error, &args.data_dir, cx),
        };
        if args.forget_inbox {
            snapshot.inbox_document = None;
        }
        let storage_ready = started.elapsed();

        // GPUI runs this callback synchronously inside `App::shutdown` and
        // limits only the returned future to 200 ms (gpui `app.rs:1233`), so
        // the blocking flush always gets its full timeout.
        let quit_writer = writer.clone();
        cx.on_app_quit(move |cx| {
            // A quit with the window still open, as `--replay` does, saves
            // the canvas view first. Closing the window saves it as it
            // closes.
            for window in cx.windows() {
                if let Some(shell) = window.downcast::<Shell>() {
                    let _ = shell.update(cx, |shell, _, cx| shell.save_view(cx));
                }
            }
            let _ = quit_writer.flush(Duration::from_secs(2));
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
            if let Some(report) = cx.try_global::<CanvasReport>() {
                for line in report.lines() {
                    println!("{line}");
                }
            }
            println!("clock-offset={}", Clock::offset_ms(cx));
            async {}
        })
        .detach();

        text_field::bind_keys(cx);
        tasks::bind_keys(cx);
        picker::bind_keys(cx);
        focus_page::bind_keys(cx);
        editor::bind_keys(cx);
        let now = Clock::now(cx);
        let library = cx.new(|_| Library::open(snapshot, writer.clone(), now));
        shell::bind_navigation(library.clone(), cx);
        shell::open_main_window(
            library,
            writer,
            Startup {
                started,
                app_ready,
                storage_ready,
                exit_after_first_frame: args.exit_after_first_frame,
                activate: !args.no_activate,
            },
            cx,
        );
    });
    if replay::failed() {
        std::process::exit(3);
    }
}
