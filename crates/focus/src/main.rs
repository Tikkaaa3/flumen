#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod editor;
mod error_window;
mod platform;
mod report;
mod shell;
mod spaces;
mod text_field;
mod theme;
mod titlebar;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use focus_model::Library;
use gpui::{App, AppContext, WindowAppearance};
use gpui_platform::application;

use crate::report::{CanvasReport, InkReport, PageReport, Report};
use crate::shell::{Shell, Startup};
use crate::theme::Theme;

struct Args {
    data_dir: PathBuf,
    exit_after_first_frame: bool,
    report_latency: bool,
    report_pages: bool,
    report_ink: bool,
    report_canvas: bool,
    no_activate: bool,
    replay: Option<Vec<editor::Step>>,
    appearance: Option<WindowAppearance>,
}

impl Args {
    /// `--data-dir <path>` replaces `%APPDATA%\Focus`, for tests and
    /// measurements. `--exit-after-first-frame` prints startup timing and quits.
    /// `--report-latency` prints editor timings when the app quits.
    /// `--report-pages` prints, when the app quits, each settled placement
    /// that differed from the one before, for scripts that check breaks.
    /// `--report-ink` does the same for every stroke's anchor and place.
    /// `--report-canvas` does it for a canvas's boxes, its view, and what
    /// the pointer is doing.
    /// `--theme light|dark` replaces the Windows setting at launch, so
    /// scripts can capture both palettes. `--no-activate` opens the window
    /// without taking the foreground, so a scripted launch leaves the
    /// desktop to whoever is using it. `--replay <file>` feeds the events
    /// in a JSON file to the editor once the open document is measured
    /// (see `editor/replay.rs`).
    fn from_env() -> Result<Args, String> {
        let mut data_dir = None;
        let mut exit_after_first_frame = false;
        let mut report_latency = false;
        let mut report_pages = false;
        let mut report_ink = false;
        let mut report_canvas = false;
        let mut no_activate = false;
        let mut replay = None;
        let mut appearance = None;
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
                Some("--no-activate") => no_activate = true,
                Some("--replay") => {
                    let file = args.next().ok_or("--replay needs a file")?;
                    let text = std::fs::read_to_string(&file)
                        .map_err(|e| format!("--replay {}: {e}", file.display()))?;
                    let steps = editor::parse_replay(&text)
                        .map_err(|e| format!("--replay {}: {e}", file.display()))?;
                    replay = Some(steps);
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
            no_activate,
            replay,
            appearance,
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
        if let Some(steps) = args.replay.take() {
            cx.set_global(editor::Replay::new(steps));
        }

        let app_ready = started.elapsed();
        let (writer, snapshot) = match storage.wait() {
            Ok(opened) => opened,
            Err(error) => return error_window::open(error, &args.data_dir, cx),
        };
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
            if let Some(report) = cx.try_global::<CanvasReport>() {
                for line in report.lines() {
                    println!("{line}");
                }
            }
            async {}
        })
        .detach();

        text_field::bind_keys(cx);
        editor::bind_keys(cx);
        let library = cx.new(|_| Library::open(snapshot, writer.clone()));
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
}
