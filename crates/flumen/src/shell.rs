use crate::i18n::{tr, trc, tx};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use flumen_model::{BlockId, Library, Page, SpaceId, State, TaskId};
use flumen_store::{HitAt, StoreEvent, Writer};
use gpui::{
    Action, App, Bounds, Context, Entity, FocusHandle, Focusable, Role, SharedString, WeakEntity,
    Window, WindowBounds, WindowOptions, actions, div, prelude::*, px, size,
};

use crate::clock::Clock;
use crate::editor::DocumentEditor;
use crate::editor::icons::{Glyph, menu as icon};
use crate::float::{Float, Launch};
use crate::focus_page::FocusPage;
use crate::keys;
use crate::movement::MoveReminder;
use crate::picker::Dismissed;
use crate::platform::{self, KeyBinding, PathAnswer};
use crate::reminders::ReminderScheduler;
use crate::replay;
use crate::report::{FocusReport, SearchSnapshot};
use crate::search::{SearchEvent, SearchOverlay, Target, ToggleSearch};
use crate::session::{RibbonTimer, SessionOverlay};
use crate::settings::{Section, SettingsJobs, SettingsPage};
use crate::spaces::{Landing, NoteMenu, SpacesPage};
use crate::tabs::{self, Pane, Shows, Tab, View, Workspace};
use crate::tasks::TasksPage;
use crate::theme::Theme;
use crate::ticker::Ticker;

pub type AppLibrary = Library<Writer>;

/// The main window's smallest size in logical pixels, width by height.
pub const MIN_WINDOW: (f32, f32) = (640., 420.);

pub struct Startup {
    pub started: Instant,
    pub app_ready: Duration,
    pub storage_ready: Duration,
    /// The folder holding `flumen.db` and `images`, which Settings backs up
    /// and restores.
    pub data_dir: PathBuf,
    pub exit_after_first_frame: bool,
    /// Whether the window takes the foreground when it opens.
    pub activate: bool,
    /// When true (`--tray`), open the main window hidden so Flumen starts
    /// silently in the system tray without popping up or stealing focus.
    pub start_in_tray: bool,
    /// The main window's size in logical pixels, from `--window-size`.
    pub window_size: Option<(f32, f32)>,
}

/// One action for every page.
#[derive(Clone, PartialEq, Debug, Action)]
#[action(namespace = flumen, no_json)]
pub struct Navigate(pub Page);

actions!(shell, [ToggleSettings, NewScratch, ToggleNotes, ShowNotes]);

/// Goes to a task on the Tasks page, scrolls it into view, and highlights
/// it for a moment.
#[derive(Clone, PartialEq, Debug, Action)]
#[action(namespace = flumen, no_json)]
pub struct ShowTask(pub TaskId);

/// Opens a tracked line's Space with the caret at the end of the line.
#[derive(Clone, PartialEq, Debug, Action)]
#[action(namespace = flumen, no_json)]
pub struct OpenLine {
    pub space: SpaceId,
    pub block: BlockId,
}

/// Opens a note in its tab with the keys in it, as a click on its row in
/// the notes bar does: from a link to it in another note.
#[derive(Clone, PartialEq, Debug, Action)]
#[action(namespace = flumen, no_json)]
pub struct OpenNote(pub SpaceId);

/// Opens a note with its History beside it, as its menu's History does:
/// from Recent AI changes, when Undo can't put a change back.
#[derive(Clone, PartialEq, Debug, Action)]
#[action(namespace = flumen, no_json)]
pub struct OpenHistory(pub SpaceId);

/// Studies every due and new flashcard in every note, from the notes bar or
/// the Focus page.
#[derive(Clone, PartialEq, Debug, Action)]
#[action(namespace = flumen, no_json)]
pub struct StudyDue;

/// Starts a multi-note flashcard Study session across `spaces` (e.g. from the
/// Focus page's linked notes).
#[derive(Clone, PartialEq, Debug, Action)]
#[action(namespace = flumen, no_json)]
pub struct StudySpaces {
    pub title: String,
    pub spaces: Vec<SpaceId>,
}

/// An entry of the rail.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Rail {
    /// Starts a new scratch note in a new tab.
    Scratch,
    /// Opens or folds the notes bar.
    Notes,
    Page(Page),
}

/// The rail, top to bottom, with each entry's name, the action its key
/// runs, and its icon. `Ctrl+1` to `Ctrl+4` follow this order; the
/// tooltips read them from the keymap.
const RAIL: [(Rail, &str, &str, crate::key_sheet::ActionFn, Glyph); 4] = [
    (
        Rail::Scratch,
        "rail-scratch",
        tx("Scratch"),
        crate::key_sheet::boxed::<NewScratch>,
        icon::PEN,
    ),
    (
        Rail::Notes,
        "rail-notes",
        tx("Notes"),
        crate::key_sheet::boxed::<ShowNotes>,
        icon::DOC,
    ),
    (
        Rail::Page(Page::Focus),
        "focus",
        tx("Focus"),
        crate::key_sheet::go_focus,
        icon::TIMER,
    ),
    (
        Rail::Page(Page::Tasks),
        "tasks",
        tx("Tasks"),
        crate::key_sheet::go_tasks,
        icon::TASKS,
    ),
];

/// A rail entry's tooltip: its name, and its key in the muted colour, such
/// as "Notes  Ctrl+2", read from the keymap as it shows.
struct RailTip {
    name: &'static str,
    key: Option<SharedString>,
    /// How far right of the pointer it starts, to clear the rail.
    shift: gpui::Pixels,
}

/// The tooltip of a rail entry whose key runs ction.
fn rail_tip(
    name: &'static str,
    action: crate::key_sheet::ActionFn,
) -> impl Fn(&mut Window, &mut App) -> gpui::AnyView + 'static {
    move |window, cx| {
        let key = crate::key_sheet::first_keys(action, crate::key_sheet::ANYWHERE, cx);
        // A tooltip starts at the pointer; this one stands right of the
        // rail instead, so it never covers the tile's label.
        let shift = (px(RAIL_WIDTH + RAIL_TIP_GAP) - window.mouse_position().x).max(px(0.));
        cx.new(|_| RailTip { name, key, shift }).into()
    }
}

/// The room between the rail's edge and a rail tooltip.
const RAIL_TIP_GAP: f32 = 6.;

impl Render for RailTip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.global::<Theme>();
        div()
            .map(crate::ui::root_font)
            .pl(self.shift)
            .child(crate::ui::tip(self.name, self.key.clone(), theme))
    }
}

/// Whether a session runs, and if so whether it is paused.
fn rail_run(library: &AppLibrary) -> Option<bool> {
    library.timer().run()?;
    Some(matches!(library.timer().state(), State::Paused { .. }))
}

/// The rail's width: 52 px of chrome, its buttons centred in it.
pub const RAIL_WIDTH: f32 = 52.;
/// A rail button's side, and its corner.
const RAIL_BUTTON: f32 = 38.;
const RAIL_CORNER: f32 = 9.;
/// The app mark at the rail's top.
const RAIL_MARK: f32 = 28.;

/// One rail button: its icon alone, the name in its tooltip. While it is
/// where you are it takes the soft accent, the accent's ink and a 3 px
/// accent bar at the window's left edge.
fn rail_tile(
    id: &'static str,
    glyph: Glyph,
    selected: bool,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let (hover, press, ink) = (theme.hover, theme.press, theme.ink);
    let inset = (RAIL_WIDTH - RAIL_BUTTON) / 2.;
    div()
        .id(id)
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(RAIL_BUTTON))
        .rounded(px(RAIL_CORNER))
        .when(selected, |tile| {
            tile.bg(theme.accent_soft)
                .text_color(theme.accent_ink)
                .child(
                    div()
                        .absolute()
                        .left(px(-inset))
                        .top(px(10.))
                        .bottom(px(10.))
                        .w(px(3.))
                        .rounded(px(2.))
                        .bg(theme.accent),
                )
        })
        .when(!selected, |tile| {
            tile.text_color(theme.ink_3)
                .hover(move |s| s.bg(hover).text_color(ink))
        })
        .active(move |s| s.bg(press))
        .child(crate::ui::glyph(glyph, crate::ui::ICON_RAIL))
        .cursor_pointer()
}

/// The dot on Focus while a session runs and another page is on: the
/// accent, ringed in the chrome so it stands off the icon.
fn rail_badge(theme: &Theme) -> impl IntoElement {
    div()
        .absolute()
        .top(px(5.))
        .right(px(5.))
        .size(px(7.))
        .rounded_full()
        .bg(theme.accent)
        .border_2()
        .border_color(theme.chrome)
        .child(replay::probe("rail-running", 0))
}

/// Handles `Navigate` at the app level; `bind_navigation_keys` binds
/// `Ctrl+1` to `Ctrl+4`, `Ctrl+N`, and `Ctrl+,`. An app-level handler runs wherever focus is, including in the
/// rename field and after a focused element leaves the screen, when GPUI
/// dispatches from the root node and a view's own listeners would be
/// skipped.
pub fn bind_navigation(library: Entity<AppLibrary>, cx: &mut App) {
    cx.on_action(move |Navigate(page): &Navigate, cx| {
        library.update(cx, |library, cx| {
            library.navigate(*page);
            cx.notify();
        });
    });
}

/// The keys `bind_navigation` handles, bound with the rest by
/// `keys::bind_all`.
pub fn bind_navigation_keys(cx: &mut impl keys::Bind) {
    cx.bind_keys([
        // The later binding is the one the rail, the palette, and the
        // tooltips show, so the rail reads Ctrl+1 to Ctrl+4.
        KeyBinding::new("ctrl-n", NewScratch, None),
        KeyBinding::new("ctrl-1", NewScratch, None),
        // The key's own action, so the bar it opens takes the keys, as a
        // click on Notes doesn't.
        KeyBinding::new("ctrl-2", ShowNotes, None),
        KeyBinding::new("ctrl-3", Navigate(Page::Focus), None),
        KeyBinding::new("ctrl-4", Navigate(Page::Tasks), None),
    ]);
    cx.bind_keys([KeyBinding::new("ctrl-,", ToggleSettings, None)]);
}

/// For the root of a window that is not the main window. `Ctrl+1` to
/// `Ctrl+4`, `Ctrl+N`, and `Ctrl+K` belong to the main window, so they stop
/// here before the app-level handlers change its page or open its search
/// out of sight.
pub fn stop_navigation<E: InteractiveElement>(element: E) -> E {
    tabs::stop_tab_keys(element)
        .on_action(|_: &Navigate, _, _| {})
        .on_action(|_: &NewScratch, _, _| {})
        .on_action(|_: &ToggleNotes, _, _| {})
        .on_action(|_: &ShowNotes, _, _| {})
        .on_action(|_: &ToggleSettings, _, _| {})
        .on_action(|_: &ToggleSearch, _, _| {})
        .on_action(|_: &crate::palette::TogglePalette, _, _| {})
        .on_action(|_: &crate::key_sheet::ToggleKeys, _, _| {})
}

pub fn open_main_window(
    library: Entity<AppLibrary>,
    writer: Writer,
    startup: Startup,
    launch: Launch,
    cx: &mut App,
) {
    let (width, height) = startup.window_size.unwrap_or((1040., 680.));
    let bounds = Bounds::centered(None, size(px(width), px(height)), cx);
    let data_dir = startup.data_dir.clone();
    cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(crate::titlebar::options(crate::titlebar::MAIN_HEIGHT)),
            app_owns_titlebar_drag: true,
            window_min_size: Some(size(px(MIN_WINDOW.0), px(MIN_WINDOW.1))),
            focus: startup.activate && !startup.start_in_tray,
            show: !startup.start_in_tray,
            ..Default::default()
        },
        |window, cx| cx.new(|cx| Shell::new(library, writer, data_dir, launch, window, cx)),
    )
    .expect("open the main window");
    let activate = startup.activate && !startup.start_in_tray;
    report_first_frame(startup, cx);
    if activate {
        cx.activate(true);
    }
}

/// Brings the main window back, for a click on Flumen in the Dock while no
/// window of it shows.
pub fn reopen(cx: &mut App) {
    for window in cx.windows() {
        if let Some(shell) = window.downcast::<Shell>() {
            let _ = shell.update(cx, |shell, _, cx| shell.float.read(cx).open_main());
        }
    }
}

/// Prints the line `scripts/measure-startup.ps1` parses, then quits when
/// asked to.
fn report_first_frame(startup: Startup, cx: &mut App) {
    if !startup.exit_after_first_frame {
        return;
    }
    let Some(window) = cx.windows().into_iter().next() else {
        return;
    };
    let _ = window.update(cx, |_, window, _| {
        window.on_next_frame(move |_, cx| {
            let ms = |d: Duration| d.as_secs_f64() * 1000.0;
            let shaped = match crate::editor::FIRST_FRAME_SHAPING.get() {
                Some((blocks, took)) => {
                    format!(" first-frame-shape-ms={:.2} shaped={blocks}", ms(*took))
                }
                None => String::new(),
            };
            println!(
                "app-ready-ms={:.1} storage-ready-ms={:.1} first-frame-ms={:.1}{shaped}",
                ms(startup.app_ready),
                ms(startup.storage_ready),
                ms(startup.started.elapsed())
            );
            cx.quit();
        });
    });
}

enum SaveHealth {
    Saving,
    Failing(String),
    Stopped,
}

pub struct Shell {
    library: Entity<AppLibrary>,
    /// The tabs, the side pane, and every open note's editor.
    workspace: Entity<Workspace>,
    /// The notes bar and the open note's page.
    spaces: Entity<SpacesPage>,
    tasks: Entity<TasksPage>,
    focus: Entity<FocusPage>,
    /// The small timer and the message a focus session shows.
    session: Entity<SessionOverlay>,
    /// The session's timer as the Ribbon holds it.
    ribbon_timer: Entity<RibbonTimer>,
    _ticker: Entity<Ticker>,
    reminders: Entity<ReminderScheduler>,
    _movement: Entity<MoveReminder>,
    float: Entity<Float>,
    /// The Settings page, while it shows in the content area in place of
    /// the page or note there.
    settings: Option<Entity<SettingsPage>>,
    /// The backup and restore jobs, which outlive the page so a reopened
    /// one still shows a running job and its result.
    settings_jobs: Entity<SettingsJobs>,
    /// What had the keys when Settings opened, which gets them back when it
    /// closes the way it opened.
    settings_keys_from: Option<FocusHandle>,
    /// The workspace's switches when Settings opened: a tab shown since,
    /// even the one already shown, goes back to the tabs.
    settings_switches: u64,
    /// The `Ctrl+K` search, while it is open.
    search: Option<Entity<SearchOverlay>>,

    /// The keys sheet, while `Ctrl+/` or `F1` has it open.
    keys_sheet: Option<Entity<crate::key_sheet::KeySheet>>,
    store: Writer,
    save: SaveHealth,
    /// The page shown when the library last changed.
    page: Page,
    /// The note open when the library last changed.
    note: Option<SpaceId>,
    /// Whether a session runs, and if so whether it is paused, as last
    /// drawn: the ticker redraws the shell only when that changes.
    rail_run: Option<bool>,
    /// Notes loading so their links to a renamed note take its new title.
    relabeling: std::collections::HashSet<SpaceId>,
}

impl Shell {
    fn new(
        library: Entity<AppLibrary>,
        writer: Writer,
        data_dir: PathBuf,
        launch: Launch,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&library, |_, _, cx| cx.notify()).detach();
        cx.observe_in(&library, window, |shell, library, window, cx| {
            // A session that ends changes the library and stops the ticker,
            // which then tells no one: the rail's dot follows the library too.
            shell.rail_run = rail_run(library.read(cx));
            let ui = library.read(cx).ui();
            let (page, note) = (ui.page(), ui.open_space());
            if note != shell.note {
                shell.note = note;
                // A note opened from elsewhere, such as the search or the
                // companion, leaves Settings for it.
                shell.close_settings_for_view(cx);
            }
            if page != shell.page {
                shell.page = page;
                // Going to another page leaves Settings.
                shell.close_settings_for_view(cx);
                // Once the page has painted, after its own observers, which may
                // give it the keys. A next-frame callback runs before that
                // frame draws, so the check waits one frame more.
                cx.on_next_frame(window, |_, window, cx| {
                    cx.on_next_frame(window, Self::keys_to_page)
                });
            }
        })
        .detach();
        cx.defer_in(window, Self::keys_to_page);
        // A control that had the keys left the screen, as a deleted task's
        // buttons or a closed popover's do. Its nearest focusable ancestor
        // takes them, else the page.
        cx.on_focus_lost(window, |shell, window, cx| {
            if keys::give_back_lost(window, cx) {
                return;
            }
            let page = shell.library.read(cx).ui().page();
            // A focusable ancestor of what left, such as the settings
            // popover around its confirm, keeps the keys where they were.
            if let Some(target) = window.focus_lost_restore_target(cx) {
                window.focus(&target, cx);
                return;
            }
            if shell.workspace.read(cx).view(cx) == View::Blank {
                let keys = shell.workspace.read(cx).blank_keys();
                window.focus(&keys, cx);
                return;
            }
            if page == Page::Spaces {
                // The page's own deferred handlers say where its keys go,
                // and this is for when none did. GPUI draws no frame for a
                // focus change made in this listener, so theirs must come
                // first or they would find the keys already given.
                let target = shell.spaces.read(cx).keys_fallback(cx);
                cx.defer_in(window, move |_, window, cx| {
                    if let Some(target) = target
                        && window.focused(cx).is_none()
                    {
                        window.focus(&target, cx);
                    }
                });
                return;
            }
            let target = window
                .focus_lost_restore_target(cx)
                .or_else(|| shell.page_keys(cx));
            if let Some(target) = target {
                window.focus(&target, cx);
            }
        })
        .detach();
        // GPUI handles WM_SETTINGCHANGE, so this fires when Windows switches
        // between light and dark. Every window draws from the one `Theme`.
        cx.observe_window_appearance(window, |_, window, cx| {
            cx.set_global(Theme::for_appearance(window.appearance()));
            cx.refresh_windows();
        })
        .detach();
        let main_hwnd = crate::platform::Hwnd::of(window);
        let sync_shortcuts = launch.system_wide;
        let initial_icon = cx.global::<Theme>().icon_index();
        crate::platform::set_window_icon(main_hwnd, initial_icon);
        crate::platform::adopt_cursors(main_hwnd);
        if sync_shortcuts {
            crate::platform::sync_app_icon_shortcuts(initial_icon);
        }
        cx.observe_global::<Theme>(move |_, cx| {
            let icon = cx.global::<Theme>().icon_index();
            crate::platform::set_window_icon(main_hwnd, icon);
            if sync_shortcuts {
                crate::platform::sync_app_icon_shortcuts(icon);
            }
        })
        .detach();
        // Before the notes bar, so a note opened anywhere has its tab, or is
        // shown where it already is, before the note's page follows it.
        let workspace = cx.new(|cx| {
            Workspace::new(
                library.clone(),
                writer.clone(),
                data_dir.clone(),
                window,
                cx,
            )
        });
        let tasks = cx.new(|cx| TasksPage::new(library.clone(), writer.clone(), window, cx));
        let spaces = cx.new(|cx| {
            SpacesPage::new(
                library.clone(),
                writer.clone(),
                tasks.clone(),
                workspace.clone(),
                window,
                cx,
            )
        });
        let ticker = cx.new(|cx| Ticker::new(library.clone(), window, cx));
        cx.observe(&ticker, |shell: &mut Shell, _, cx| {
            let run = rail_run(shell.library.read(cx));
            if run != shell.rail_run {
                shell.rail_run = run;
                cx.notify();
            }
        })
        .detach();
        let reminders = cx.new(|cx| ReminderScheduler::new(library.clone(), cx));
        let movement = cx.new(|cx| MoveReminder::new(library.clone(), cx));
        let focus = cx.new(|cx| FocusPage::new(library.clone(), &ticker, cx));
        let mut was_quiet = false;
        cx.observe(&focus, move |_, focus, cx| {
            let quiet = focus.read(cx).quiet_view;
            if quiet != was_quiet {
                was_quiet = quiet;
                cx.notify();
            }
        })
        .detach();
        let session = cx.new(|cx| SessionOverlay::new(library.clone(), &ticker, cx));
        let ribbon_timer = cx.new(|cx| RibbonTimer::new(library.clone(), &ticker, cx));
        // App-level, as `Navigate` is, so the editor and the Linked panel
        // reach the Tasks page, and the Tasks page the editor, wherever
        // focus is.
        let showing = tasks.downgrade();
        App::on_action(cx, move |ShowTask(task): &ShowTask, cx| {
            let _ = showing.update(cx, |page, cx| page.show_task(*task, cx));
        });
        let opening = spaces.downgrade();
        App::on_action(cx, move |line: &OpenLine, cx| {
            let _ = opening.update(cx, |page, cx| {
                page.open_at(line.space, Landing::LineEnd(line.block), cx)
            });
        });
        let opening = spaces.downgrade();
        App::on_action(cx, move |OpenNote(note): &OpenNote, cx| {
            let _ = opening.update(cx, |page, cx| page.open_at(*note, Landing::Open, cx));
        });
        let (opening, shell, main) = (spaces.downgrade(), cx.weak_entity(), window.window_handle());
        App::on_action(cx, move |OpenHistory(note): &OpenHistory, cx| {
            let (note, opening, shell) = (*note, opening.clone(), shell.clone());
            cx.defer(move |cx| {
                let _ = main.update(cx, |_, window, cx| {
                    let _ = opening.update(cx, |page, cx| page.open_at(note, Landing::Open, cx));
                    let _ = shell.update(cx, |shell, cx| {
                        shell.close_settings(window, cx);
                        shell
                            .workspace
                            .update(cx, |workspace, cx| workspace.open_history(note, window, cx));
                    });
                });
            });
        });
        let float = cx.new(|cx| Float::new(library.clone(), ticker.clone(), launch, window, cx));
        let (shell, main) = (cx.weak_entity(), window.window_handle());
        // App-level, so it works wherever the keys are in this window, and
        // the companion's roots can stop it. The key's dispatch holds this
        // window, so the search opens once that dispatch is over.
        on_shell::<ToggleSearch>(shell.clone(), main, Shell::toggle_search, cx);
        // The shell's own keys, app-level too, for when the control that had
        // the keys has left the screen: GPUI then dispatches from the root,
        // above the shell's listeners, and the key would do nothing. While
        // the shell is on the dispatch path its listeners take the key first.
        fn on_shell<A: gpui::Action>(
            shell: WeakEntity<Shell>,
            main: gpui::AnyWindowHandle,
            run: fn(&mut Shell, &mut Window, &mut Context<Shell>),
            cx: &mut App,
        ) {
            App::on_action(cx, move |_: &A, cx| run_later(shell.clone(), main, run, cx));
        }
        fn run_later(
            shell: WeakEntity<Shell>,
            main: gpui::AnyWindowHandle,
            run: fn(&mut Shell, &mut Window, &mut Context<Shell>),
            cx: &mut App,
        ) {
            cx.defer(move |cx| {
                let _ = main.update(cx, |_, window, cx| {
                    shell.update(cx, |shell, cx| {
                        shell.come_into_sight(window, cx);
                        run(shell, window, cx)
                    })
                });
            });
        }
        on_shell::<ToggleNotes>(
            shell.clone(),
            main,
            |s, w, cx| s.toggle_notes(false, w, cx),
            cx,
        );
        on_shell::<ShowNotes>(
            shell.clone(),
            main,
            |s, w, cx| s.toggle_notes(true, w, cx),
            cx,
        );
        on_shell::<NewScratch>(shell.clone(), main, Shell::scratch_from_anywhere, cx);
        // Heard before `bind_navigation`'s, which goes to the page.
        let going = shell.clone();
        App::on_action(cx, move |_: &Navigate, cx| {
            cx.propagate();
            run_later(going.clone(), main, |_, _, _| {}, cx);
        });
        // A tab opened from the menu bar brings a closed window back.
        if platform::MENU_BAR {
            on_shell::<tabs::NewTab>(shell.clone(), main, Shell::new_tab, cx);
            on_shell::<tabs::ReopenTab>(shell.clone(), main, Shell::reopen_tab, cx);
        }
        on_shell::<ToggleSettings>(shell.clone(), main, Shell::settings_from_anywhere, cx);
        // `Ctrl+P`, app-level as `Ctrl+K` is, and the actions only the
        // palette offers.
        on_shell::<crate::palette::TogglePalette>(shell.clone(), main, Shell::toggle_palette, cx);
        on_shell::<crate::key_sheet::ToggleKeys>(shell.clone(), main, Shell::toggle_keys, cx);
        on_shell::<crate::palette::NewNotePage>(
            shell.clone(),
            main,
            |s, _, cx| s.new_note(flumen_model::Layout::Pages, cx),
            cx,
        );
        on_shell::<crate::palette::NewNoteSpace>(
            shell.clone(),
            main,
            |s, _, cx| s.new_note(flumen_model::Layout::Canvas, cx),
            cx,
        );
        on_shell::<crate::palette::OpenAFile>(
            shell.clone(),
            main,
            |s, w, cx| crate::open_file::pick_and_open(s.library.clone(), w, cx),
            cx,
        );
        App::on_action(cx, |_: &crate::palette::SwitchToolbar, cx| {
            let other = crate::theme::toolbar_style().other();
            crate::theme::set_toolbar_style(other, cx);
        });
        on_shell::<crate::palette::OpenLocalAi>(
            shell.clone(),
            main,
            |s, w, cx| s.go_to_settings(Section::LocalAi, w, cx),
            cx,
        );
        // The Focus page's gear: the timer's settings live in Settings.
        on_shell::<crate::palette::OpenTimerSettings>(
            shell.clone(),
            main,
            |s, w, cx| s.go_to_settings(Section::Timer, w, cx),
            cx,
        );
        on_shell::<crate::palette::OpenLanguage>(
            shell.clone(),
            main,
            |s, w, cx| s.go_to_settings(Section::General, w, cx),
            cx,
        );
        on_shell::<crate::palette::QuickCapture>(
            shell.clone(),
            main,
            |s, _, cx| s.float.read(cx).preview_capture(),
            cx,
        );
        on_shell::<crate::palette::FilterNotes>(
            shell.clone(),
            main,
            |s, w, cx| {
                s.with_notes_bar(SpacesPage::open_filter, w, cx);
                s.spaces.update(cx, |page, cx| page.focus_filter(w, cx));
            },
            cx,
        );
        on_shell::<crate::palette::ManageTags>(
            shell.clone(),
            main,
            |s, w, cx| s.with_notes_bar(SpacesPage::manage_tags, w, cx),
            cx,
        );
        on_shell::<crate::palette::OpenAFolder>(
            shell.clone(),
            main,
            |s, w, cx| crate::open_file::pick_folder_and_open(s.library.clone(), w, cx),
            cx,
        );
        let store = writer.clone();
        let settings_jobs = cx.new(|_| SettingsJobs::new(writer.clone(), data_dir.clone()));
        let closing = workspace.clone();
        let closing_reminders = reminders.clone();
        let asked = float.clone();
        // A quit while saves seem fine keeps what the companion bar and the
        // tabs hold, then waits for the file, so a save that first fails
        // now still asks. A save that doesn't finish in time asks too:
        // nobody knows then whether the changes reached the file.
        let saving = workspace.clone();
        let saving_float = float.clone();
        let last_writer = writer.clone();
        crate::quit_ask::set_last_save(
            move |cx| {
                saving_float.update(cx, |float, cx| float.keep_popup_text(cx));
                saving.update(cx, |workspace, cx| workspace.before_quit(cx));
                last_writer.flush(Duration::from_secs(2)).is_err()
            },
            cx,
        );
        // A Windows shutdown, restart or sign-out skips the close steps,
        // so the window itself refuses it while saves fail or a field
        // holds typed text. Windows may ask while the app is busy: this
        // save only waits for the file, and any error, a timeout too,
        // refuses.
        let session_writer = writer.clone();
        crate::platform::guard_session_end(
            crate::platform::Hwnd::of(window),
            float.read(cx).os_sender(),
            move || session_writer.flush(Duration::from_secs(2)).is_err(),
        );
        window.on_window_should_close(cx, move |window, cx| {
            // Hidden to the tray, the window keeps its tabs and their
            // editors, so an empty scratch note in one goes only when the
            // app quits. Gone sooner, its editor had no note to show.
            let closes = asked.read(cx).main_may_close(cx);
            // While saves fail, closing would lose the unsaved changes: the
            // window stays until the person answers.
            if closes
                && crate::quit_ask::asks(
                    crate::quit_ask::QuitWay::Close(crate::platform::Hwnd::of(window)),
                    cx,
                )
            {
                return false;
            }
            if !closes {
                crate::quit_ask::close_hid(cx);
            }
            // Closing quits the app, and the companion goes with the
            // window, so the hotkey popup keeps what it holds now, as Quit
            // has it do.
            if closes {
                asked.update(cx, |float, cx| float.before_quit(cx));
            }
            closing.update(cx, |workspace, cx| {
                if closes {
                    workspace.discard_empty_scratches(cx);
                }
                workspace.before_quit(cx);
            });
            // A Mac's window closes while Flumen runs on, and still shows the
            // reminders itself. `before_quit` below hands them over.
            if !crate::platform::STAYS_IN_DOCK {
                closing_reminders.update(cx, |scheduler, cx| scheduler.before_quit(cx));
            }
            closes
        });
        cx.spawn(async move |shell, cx| {
            while let Some(event) = writer.next_event().await {
                let save = match event {
                    StoreEvent::SaveFailing { reason } => SaveHealth::Failing(reason),
                    StoreEvent::SaveRecovered => SaveHealth::Saving,
                    StoreEvent::Stopped => SaveHealth::Stopped,
                };
                let updated = shell.update(cx, |shell, cx| {
                    crate::quit_ask::set_failing(!matches!(save, SaveHealth::Saving), cx);
                    shell.save = save;
                    cx.notify();
                });
                if updated.is_err() {
                    break;
                }
            }
        })
        .detach();
        replay::start(window, cx);
        let page = library.read(cx).ui().page();
        let note = library.read(cx).ui().open_space();
        Shell {
            library,
            workspace,
            spaces,
            tasks,
            focus,
            session,
            ribbon_timer,
            _ticker: ticker,
            reminders,
            _movement: movement,
            float,
            settings: None,
            settings_jobs,
            settings_keys_from: None,
            settings_switches: 0,
            search: None,

            keys_sheet: None,
            store,
            save: SaveHealth::Saving,
            rail_run: None,
            relabeling: std::collections::HashSet::new(),
            page,
            note,
        }
    }

    /// Brings the window back for an action from the menu bar, which a Mac
    /// still has with the window closed or in the Dock.
    fn come_into_sight(&self, window: &Window, cx: &App) {
        if platform::out_of_sight(platform::Hwnd::of(window)) {
            self.float.read(cx).open_main();
        }
    }

    /// Gives the shown page the keys unless something on it has them, so
    /// `Tab` and the page's own keys work after a page change. A note's
    /// page gives its editor the keys itself.
    fn keys_to_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(keys) = self.page_keys(cx)
            && !keys.contains_focused(window, cx)
        {
            window.focus(&keys, cx);
        }
    }

    fn page_keys(&self, cx: &App) -> Option<FocusHandle> {
        if let Some(settings) = &self.settings {
            return Some(settings.focus_handle(cx));
        }
        match self.workspace.read(cx).view(cx) {
            View::Page(Page::Tasks) => Some(self.tasks.focus_handle(cx)),
            View::Page(Page::Focus) => Some(self.focus.focus_handle(cx)),
            View::Blank => Some(self.workspace.read(cx).blank_keys()),
            View::Page(Page::Spaces) | View::Note(_) => None,
        }
    }

    /// `Ctrl+P`: the finder with `>` typed, listing the commands that apply
    /// where the keys are, or, open already, back to them or closed.
    fn toggle_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.finder(true, window, cx)
    }

    /// The notes bar on screen beside the tabs, then `act` on it: the
    /// commands' Filter notes and Manage tags.
    fn with_notes_bar(
        &mut self,
        act: fn(&mut SpacesPage, &mut Context<SpacesPage>),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_settings_for_view(cx);
        let on_page = matches!(
            self.workspace.read(cx).view(cx),
            View::Page(Page::Focus | Page::Tasks)
        );
        self.workspace.update(cx, |workspace, cx| {
            if on_page {
                workspace.back_to_tabs(window, cx);
            }
            if !workspace.bar_open() {
                workspace.set_bar_open(true, cx);
            }
        });
        self.spaces.update(cx, act);
    }

    /// Opens the finder on the notes or on the commands, with the keys in
    /// its field. Open already on the other list, it switches; open on this
    /// one, it closes and gives the keys back to what had them. The
    /// commands are read from the dispatch path of what has the keys,
    /// before the finder takes them.
    fn finder(&mut self, commands: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(search) = self.search.clone() {
            match search.read(cx).in_commands(cx) == commands {
                true => {
                    self.search = None;
                    restore_focus(search.read(cx).restore(), window, cx);
                }
                false => search.update(cx, |search, cx| search.set_mode(commands, window, cx)),
            }
            cx.notify();
            return;
        }
        if let Some(sheet) = self.keys_sheet.take() {
            restore_focus(sheet.read(cx).restore(), window, cx);
        }
        let note = match self.settings.is_some() {
            true => None,
            false => crate::palette::Note::shown(self.library.read(cx)),
        };
        let restore = window.focused(cx);
        let entries = crate::palette::entries(note, restore.as_ref(), window, cx);
        let (library, store) = (self.library.clone(), self.store.clone());
        let search =
            cx.new(|cx| SearchOverlay::new(library, store, restore, entries, commands, window, cx));
        cx.subscribe_in(&search, window, Self::search_event)
            .detach();
        self.search = Some(search);
        cx.notify();
    }
    /// `Ctrl+/` and `F1`: opens the keys sheet, the group for where the keys
    /// are first, or closes it and gives the keys back to what had them.
    fn toggle_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.keys_sheet.take() {
            Some(sheet) => {
                restore_focus(sheet.read(cx).restore(), window, cx);
                if replay::probing(cx) {
                    println!("keys-sheet open=false unix-ms={}", crate::report::unix_ms());
                }
            }
            None => {
                if let Some(search) = self.search.take() {
                    restore_focus(search.read(cx).restore(), window, cx);
                }
                let first = self.keys_group(window, cx);
                let restore = window.focused(cx);
                // Quick capture's keys, while the companion takes them.
                let companion = self.library.read(cx).companion();
                let capture = (platform::HAS_COMPANION && companion.enabled())
                    .then(|| companion.hotkey().to_string());
                let sheet = cx
                    .new(|cx| crate::key_sheet::KeySheet::new(first, capture, restore, window, cx));
                cx.subscribe_in(&sheet, window, Self::keys_sheet_event)
                    .detach();
                self.keys_sheet = Some(sheet);
            }
        }
        cx.notify();
    }

    /// The keys sheet's group for where the keys are: the caret's table,
    /// callout, or card, the note space or page, the notes bar, the Tasks
    /// page, or a study session.
    fn keys_group(&self, window: &Window, cx: &App) -> crate::key_sheet::Group {
        use crate::key_sheet::Group;
        let contexts = window.context_stack();
        let within = |name: &str| contexts.iter().any(|context| context.contains(name));
        let editor = self.open_editor(cx);
        // The note's own controls, such as its `...`, are the note's too.
        let in_note = editor.as_ref().is_some_and(|editor| {
            editor.focus_handle(cx).contains_focused(window, cx)
                || (within("SpaceControls") && !within("NotesBar"))
        });
        match (editor, in_note) {
            _ if within("Review") => Group::Cards,
            _ if within("Tasks") => Group::Tasks,
            (Some(editor), true) => editor.read(cx).keys_group(cx),
            _ if within("Editor") => Group::Page,
            _ if within("NotesBar") || within("SpaceControls") => Group::Notes,
            _ => Group::General,
        }
    }

    /// The keys sheet closed: the keys go back to what had them.
    fn keys_sheet_event(
        &mut self,
        sheet: &Entity<crate::key_sheet::KeySheet>,
        _: &crate::key_sheet::KeySheetEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.keys_sheet.as_ref() != Some(sheet) {
            return;
        }
        let restore = sheet.read(cx).restore();
        self.keys_sheet = None;
        restore_focus(restore, window, cx);
        if replay::probing(cx) {
            println!("keys-sheet open=false unix-ms={}", crate::report::unix_ms());
        }
        cx.notify();
    }

    /// A new note page or note space, as the notes bar's `+` makes one.
    fn new_note(&mut self, layout: flumen_model::Layout, cx: &mut Context<Self>) {
        self.close_settings_for_view(cx);
        let now = Clock::now(cx);
        self.library.update(cx, |library, cx| {
            library.new_note(layout, now);
            cx.notify();
        });
    }

    /// `Ctrl+K`: the finder on the notes, or, open already, back to them or
    /// closed.
    fn toggle_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.finder(false, window, cx)
    }

    fn search_event(
        &mut self,
        search: &Entity<SearchOverlay>,
        event: &SearchEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.search.as_ref() != Some(search) {
            return;
        }
        self.search = None;
        cx.notify();
        // A command runs where the keys were, as the palette's did.
        if let SearchEvent::Run(action) = event {
            restore_focus(search.read(cx).restore(), window, cx);
            if crate::replay::probing(cx) {
                println!("palette-run action={}", action.name());
            }
            window.dispatch_action(action.boxed_clone(), cx);
            return;
        }
        // A task or a note opened from the search takes the content area,
        // even the note Settings covered.
        if !matches!(event, SearchEvent::Dismissed) {
            self.close_settings_for_view(cx);
        }
        match event {
            // Run above; the Commands row switches the dialog itself.
            SearchEvent::Run(_) | SearchEvent::Open(Target::Commands, _) => {}
            SearchEvent::Dismissed => restore_focus(search.read(cx).restore(), window, cx),
            SearchEvent::Open(Target::Browse, _) => {
                crate::open_file::pick_and_open(self.library.clone(), window, cx);
            }
            SearchEvent::Open(Target::BrowseFolder, _) => {
                crate::open_file::pick_folder_and_open(self.library.clone(), window, cx);
            }
            SearchEvent::Open(Target::Task(task), _) => {
                self.tasks.update(cx, |page, cx| page.show_task(*task, cx));
                window.focus(&self.tasks.focus_handle(cx), cx);
            }
            SearchEvent::Open(Target::Space { space, at }, query) => {
                let landing = match at {
                    HitAt::Title => Landing::Open,
                    HitAt::Page(page) => Landing::Page(*page),

                    HitAt::Block(block) => Landing::Match {
                        block: *block,
                        query: query.clone(),
                    },
                };
                self.spaces
                    .update(cx, |page, cx| page.open_at(*space, landing, cx));
            }
        }
    }

    /// What the app keeps and lets go of before it quits: scratch notes
    /// left empty go, where an open canvas is viewed is kept, then the
    /// companion's tray icon and hotkey.
    /// A replay's `fail_saves` step: the next `count` saves fail.
    pub fn slow_saves_for_replay(&self, ms: u32) {
        self.store
            .slow_commits_for_replay(Duration::from_millis(u64::from(ms)));
    }

    pub fn fail_saves_for_replay(&self, count: u32) {
        self.store.fail_next_commits_for_replay(count);
    }

    pub fn before_quit(&self, cx: &mut App) {
        self.workspace.update(cx, |workspace, cx| {
            workspace.discard_empty_scratches(cx);
            workspace.before_quit(cx)
        });
        self.float.update(cx, |float, cx| float.before_quit(cx));
        if crate::platform::STAYS_IN_DOCK {
            self.reminders
                .update(cx, |scheduler, cx| scheduler.before_quit(cx));
        }
    }

    /// The editor of the pane that holds the keys, while a note shows.
    pub fn open_editor(&self, cx: &App) -> Option<Entity<DocumentEditor>> {
        self.workspace.read(cx).keyed_editor(cx)
    }

    /// The PDF pane that holds the keys, while a PDF note shows.
    pub fn keyed_pdf(&self, cx: &App) -> Option<Entity<crate::pdf::PdfView>> {
        self.workspace.read(cx).keyed_pdf(cx)
    }

    pub fn library(&self) -> Entity<AppLibrary> {
        self.library.clone()
    }

    /// A tab key's handler, which acts on the tabs.
    fn with_tabs(
        &mut self,
        cx: &mut Context<Self>,
        act: impl FnOnce(&mut Workspace, &mut Context<Workspace>),
    ) {
        self.workspace.update(cx, act);
    }

    fn new_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.spaces
            .update(cx, |page, cx| page.close_multi_review(window, cx));
        self.with_tabs(cx, |w, cx| w.new_tab(window, cx))
    }

    fn reopen_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.spaces
            .update(cx, |page, cx| page.close_multi_review(window, cx));
        self.with_tabs(cx, |w, cx| w.reopen(window, cx))
    }

    /// Hands the notes bar what a replayed `export` step answers, as the
    /// save picker would.
    pub fn answer_export(
        &self,
        picked: PathAnswer,
        backdrop: Option<crate::editor::CanvasBackground>,
        cx: &mut App,
    ) {
        self.spaces
            .update(cx, |page, _| page.answer_export(picked, backdrop));
    }

    /// The gear and `Ctrl+,`: Settings opens in the content area with the
    /// keys, or, open already, closes and gives them back to what had them.
    fn toggle_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.settings.is_some() {
            true => self.close_settings(window, cx),
            false => {
                let from = window.focused(cx);
                self.fold_notes(cx);
                self.open_settings(Section::General, window, cx);
                self.settings_keys_from = from;
                self.give_settings_keys(window, cx);
            }
        }
    }

    /// Settings on `section` with the keys, from a command or a page's own
    /// button. Closing it gives them back.
    fn go_to_settings(&mut self, section: Section, window: &mut Window, cx: &mut Context<Self>) {
        let from = window.focused(cx).filter(|_| self.settings.is_none());
        self.open_settings(section, window, cx);
        if from.is_some() {
            self.settings_keys_from = from;
        }
        self.give_settings_keys(window, cx);
    }

    fn give_settings_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(page) = &self.settings {
            window.focus(&page.focus_handle(cx), cx);
        }
        cx.notify();
    }

    /// Closes Settings the way it opened, by the gear, `Ctrl+,`, or
    /// `Escape`: the page or note it covered shows again, with the keys
    /// back where they were.
    fn close_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A restore is preparing; until the restart is decided the page
        // stays so the prepared restore is not left behind.
        if self.settings_jobs.read(cx).restoring() || self.settings.take().is_none() {
            return;
        }
        match self.settings_keys_from.take() {
            Some(from) => window.focus(&from, cx),
            None => cx.defer_in(window, Self::keys_to_page),
        }
        cx.notify();
    }

    /// Closes Settings for another page, note, or tab, which takes the
    /// content area and the keys.
    fn close_settings_for_view(&mut self, cx: &mut Context<Self>) {
        if self.settings.is_none() || self.settings_jobs.read(cx).restoring() {
            return;
        }
        self.settings = None;
        self.settings_keys_from = None;
        cx.notify();
    }

    /// Settings in the content area, open already or opening on `section`.
    pub fn open_settings(&mut self, section: Section, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(page) = &self.settings {
            page.update(cx, |page, cx| page.show(section, cx));
            return;
        }
        self.settings_keys_from = None;
        self.settings_switches = self.workspace.read(cx).switches();
        let (library, float, jobs) = (
            self.library.clone(),
            self.float.clone(),
            self.settings_jobs.clone(),
        );
        let page = cx.new(|cx| SettingsPage::new(library, float, jobs, section, window, cx));
        cx.subscribe_in(&page, window, |shell, _, _: &Dismissed, window, cx| {
            shell.close_settings(window, cx)
        })
        .detach();
        self.settings = Some(page);
        cx.notify();
    }

    /// Answers the picker the next Back up now or Restore click would open.
    /// A replay uses this so no real dialog waits for a person.
    pub fn answer_picker(&mut self, picked: PathAnswer, cx: &mut Context<Self>) {
        self.settings_jobs
            .update(cx, |jobs, _| jobs.answer_picker(picked));
    }

    /// Scratch, Focus, Tasks, and the gear fold the notes bar away.
    fn fold_notes(&mut self, cx: &mut Context<Self>) {
        self.workspace
            .update(cx, |workspace, cx| workspace.set_bar_open(false, cx));
    }

    /// The rail's foot: Find, which opens the finder on the notes, then
    /// Settings, its tile lit while Settings shows.
    fn rail_foot(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let open = self.settings.is_some();
        let find = rail_tile("rail-find", icon::SEARCH, false, theme)
            .role(Role::Button)
            .aria_label(tr("Find"))
            .child(replay::probe("rail-find", 0))
            .tooltip(rail_tip(
                tr("Find"),
                crate::key_sheet::boxed::<ToggleSearch>,
            ))
            .on_click(cx.listener(|shell, _, window, cx| shell.toggle_search(window, cx)));
        let gear = rail_tile("rail-gear", icon::SETTINGS, open, theme)
            .role(Role::Button)
            .aria_label(tr("Settings"))
            .aria_expanded(open)
            .child(replay::probe("rail-gear", 0))
            .tooltip(rail_tip(
                tr("Settings"),
                crate::key_sheet::boxed::<ToggleSettings>,
            ))
            .on_click(cx.listener(|shell, _, window, cx| shell.toggle_settings(window, cx)));
        div()
            .relative()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(2.))
            .children((!open).then(|| replay::probe("settings-closed", 0)))
            .child(find)
            .child(gear)
    }

    /// **Scratch**, `Ctrl+1`, and `Ctrl+N` from wherever the keys are: a
    /// study session in front closes first.
    fn scratch_from_anywhere(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.spaces
            .update(cx, |page, cx| page.close_multi_review(window, cx));
        self.new_scratch(window, cx)
    }

    /// The gear and `Ctrl+,` from wherever the keys are: a study session in
    /// front closes first.
    fn settings_from_anywhere(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.spaces
            .update(cx, |page, cx| page.close_multi_review(window, cx));
        self.toggle_settings(window, cx)
    }

    /// `Ctrl+1` and `Ctrl+N`: a new note page tagged scratch, in a new tab,
    /// with the caret in it. If an empty scratch tab is already open, focuses
    /// it rather than leaving duplicate empty `Untitled` scratch notes behind.
    fn new_scratch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_settings_for_view(cx);
        self.fold_notes(cx);
        if let Some(ix) = self.workspace.read(cx).open_empty_scratch(cx) {
            self.workspace
                .update(cx, |workspace, cx| workspace.activate(ix, window, cx));
            return;
        }
        let now = Clock::now(cx);
        self.library.update(cx, |library, cx| {
            library.create_scratch(now);
            cx.notify();
        });
        // Once the tabs and the note's page have followed the library.
        cx.defer_in(window, |shell, window, cx| {
            if let Some(editor) = shell.spaces.read(cx).open_editor(cx) {
                window.focus(&editor.focus_handle(cx), cx);
            }
        });
    }

    /// `Ctrl+2` and Notes on the rail. While a note, the new tab page or Home
    /// shows, it opens the notes bar, or folds it away while it is open.
    /// From the Focus or Tasks page it shows the active tab again, with the
    /// bar as it was when the notes were left. A bar `Ctrl+2` opens takes
    /// the keys; a click on Notes leaves them where they are.
    fn toggle_notes(&mut self, by_key: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.close_settings_for_view(cx);
        let was_open = self.workspace.read(cx).bar_open();
        let on_page = matches!(
            self.workspace.read(cx).view(cx),
            View::Page(Page::Focus | Page::Tasks)
        );
        let bar = self.spaces.read(cx).bar_keys();
        let bar_had_keys = bar.contains_focused(window, cx);
        self.workspace.update(cx, |workspace, cx| {
            if on_page {
                workspace.back_to_tabs(window, cx);
            } else {
                workspace.set_bar_open(!was_open, cx);
            }
        });
        // A bar that goes with the keys in it gives them to what shows, so
        // they are never on something that is off the screen.
        if was_open && !on_page && bar_had_keys {
            let keys = match self.workspace.read(cx).view(cx) {
                View::Blank => Some(self.workspace.read(cx).blank_keys()),
                _ => self.spaces.read(cx).keys_home(cx),
            };
            restore_focus(keys, window, cx);
        }
        if by_key && !was_open && !on_page {
            // Once the bar has drawn, so its focus handle is in the tree.
            cx.defer_in(window, |shell, window, cx| {
                let keys = shell.spaces.read(cx).bar_keys();
                window.focus(&keys, cx);
            });
        }
    }

    /// The rail, under the app mark. Where you are is a tinted tile:
    /// Notes while a note or the new tab page shows, else the page's entry.
    /// While Settings shows, only its tile is lit.
    fn rail(
        &self,
        current: Option<Option<Page>>,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let bar_open = self.workspace.read(cx).bar_open();
        let running = self.rail_run.is_some();
        div()
            .id("rail")
            .role(Role::TabList)
            .aria_label(trc("rail", "Pages"))
            .flex()
            .flex_col()
            .flex_none()
            .items_center()
            .w(px(RAIL_WIDTH))
            .h_full()
            .gap(px(2.))
            .pb(px(8.))
            .bg(theme.chrome)
            // The app mark, in the title row: the window drags by it. Where
            // the system's buttons stand there, it leaves them the place.
            .child(
                crate::titlebar::drags(div())
                    .flex()
                    .flex_none()
                    .w_full()
                    .h(px(crate::titlebar::MAIN_HEIGHT))
                    .mb(px(2.))
                    .items_center()
                    .justify_center()
                    .when(!crate::titlebar::buttons_at_start(window), |cell| {
                        cell.child(crate::tabs::orbit_mark(RAIL_MARK))
                    }),
            )
            .children(RAIL.into_iter().enumerate().map(
                |(ix, (entry, id, label, action, glyph))| {
                    let label = tr(label);
                    let hint = crate::key_sheet::first_keys(action, crate::key_sheet::ANYWHERE, cx);
                    let selected = match entry {
                        Rail::Scratch => false,
                        Rail::Notes => current == Some(None),
                        Rail::Page(page) => current == Some(Some(page)),
                    };
                    let badge = running && !selected && entry == Rail::Page(Page::Focus);
                    rail_tile(id, glyph, selected, theme)
                        .role(Role::Tab)
                        .aria_label(match &hint {
                            Some(hint) => trf!("{label} ({hint})", label = label, hint = hint),
                            None => label.to_owned(),
                        })
                        .aria_selected(selected)
                        .when(entry == Rail::Notes, |item| item.aria_expanded(bar_open))
                        .child(replay::probe("rail", ix))
                        // Straight to the shell, not through an action,
                        // which starts from the control that last had
                        // the keys and is lost once that control has
                        // left the screen.
                        .tooltip(rail_tip(label, action))
                        .on_click(cx.listener(move |shell, _, window, cx| match entry {
                            Rail::Scratch => shell.scratch_from_anywhere(window, cx),
                            Rail::Notes => shell.toggle_notes(false, window, cx),
                            Rail::Page(page) => {
                                window.dispatch_action(Navigate(page).boxed_clone(), cx)
                            }
                        }))
                        .when(badge, |tile| tile.child(rail_badge(theme)))
                },
            ))
            .child(div().flex_1())
            .child(self.rail_foot(theme, cx))
    }

    /// The content area while the tabs show: each pane's note, new tab
    /// page, or recent notes, which the workspace lays out side by side.
    /// The notes bar's page draws a note, as it reads the workspace, so each
    /// is drawn here rather than from inside the workspace.
    fn panes(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        self.workspace
            .update(cx, |workspace, cx| workspace.ensure_shown(window, cx));
        let (panes, keyed) = {
            let workspace = self.workspace.read(cx);
            (workspace.panes(), workspace.tabs().keyed())
        };
        // What an earlier frame left for the Ribbon goes, so only this
        // frame's keyed note gives its Study and `...`.
        self.spaces.update(cx, |page, _| page.take_ribbon_corner());
        // A key on the session's timer keeps the page bar it floats in
        // shown, and the timer moves with the last pane's bar.
        let timer_keys = self.session.read(cx).has_keys(window, cx);
        self.spaces
            .update(cx, |page, _| page.timer_keys = timer_keys);
        let mut shift = 0.;
        let mut glass = None;
        let drawn: Vec<(Pane, gpui::AnyElement)> = panes
            .into_iter()
            .map(|(pane, shows)| {
                shift = 0.;
                glass = None;
                let element = match shows {
                    Shows::Tab(Tab::Note(id)) => self.spaces.update(cx, |page, cx| {
                        let element = page.note_pane(id, pane == keyed, window, cx);
                        shift = page.bar_shift();
                        glass = page.bar_glass();
                        element
                    }),
                    Shows::Home => self
                        .workspace
                        .update(cx, |workspace, cx| workspace.home_page(cx)),
                    Shows::Tab(Tab::New) => self
                        .workspace
                        .update(cx, |workspace, cx| workspace.new_tab_page(cx)),
                    Shows::Recent => self
                        .workspace
                        .update(cx, |workspace, cx| workspace.recent_page(cx)),
                };
                (pane, element)
            })
            .collect();
        self.session.update(cx, |session, _| {
            session.set_bar_shift(shift);
            session.set_bar_glass(glass);
        });
        let mut trailing = self.spaces.update(cx, |page, _| page.take_ribbon_corner());
        // With the Ribbon the session's timer sits at its right end, after
        // the keyed note's counts, whatever the keyed pane shows.
        let ribbon = crate::theme::ribbon();
        self.session
            .update(cx, |session, _| session.set_in_ribbon(ribbon));
        if ribbon && self.ribbon_timer.read(cx).shows(cx) {
            trailing.get_or_insert_default().timer =
                Some(self.ribbon_timer.clone().into_any_element());
        }
        let studying = self.spaces.read(cx).studying();
        self.workspace.update(cx, |workspace, cx| {
            workspace.content(drawn, trailing, studying, window, cx)
        })
    }

    fn banner(&self, theme: &Theme) -> Option<impl IntoElement> {
        let text: SharedString = match &self.save {
            SaveHealth::Saving => return None,
            SaveHealth::Failing(reason) => trf!(
                "Flumen can’t save right now. It keeps your changes and keeps trying. ({reason})",
                reason = reason
            )
            .into(),
            SaveHealth::Stopped => tr("Flumen stopped saving. Changes from now on won’t be kept. Restart Flumen to save again.").into(),
        };
        Some(
            crate::ui::says(div().id("save-problem"), text.clone())
                .flex_none()
                .px(px(16.))
                .py(px(8.))
                .bg(theme.warning)
                .text_color(theme.warning_text)
                .text_size(px(13.))
                .child(text),
        )
    }
}

impl Shell {
    /// Loads each note whose links to a renamed note wait for its new
    /// title, which it takes as it loads. A note already loading isn't
    /// asked for again.
    fn load_relabels(&mut self, cx: &mut Context<Self>) {
        let waiting = self.library.read(cx).notes_to_relabel();
        for note in waiting {
            if !self.relabeling.insert(note) {
                continue;
            }
            let loading = crate::loads::load(&self.store, &self.library, note, cx);
            cx.spawn(async move |shell, cx| {
                // One that fails stays marked, so it isn't asked for again
                // on every frame; its links keep their old title.
                match loading.await {
                    Ok(()) => {
                        let _ = shell.update(cx, |shell, _| shell.relabeling.remove(&note));
                    }
                    Err(reason) => {
                        eprintln!(
                            "flumen: a note that links to a renamed note didn't load: {reason}"
                        )
                    }
                }
            })
            .detach();
        }
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::report::SplitReport::frame_began(cx);
        crate::context_menu::set_window_height(window);
        self.load_relabels(cx);
        let theme = *cx.global::<Theme>();
        // The floating timer shows unless the Ribbon, drawn with the panes
        // below, holds it this frame.
        self.session
            .update(cx, |session, _| session.set_in_ribbon(false));
        if self.search.is_none() {
            FocusReport::observe_search(cx, SearchSnapshot::default());
        }
        let view = self.workspace.read(cx).view(cx);
        let quiet = matches!(view, View::Page(Page::Focus))
            && self.settings.is_none()
            && self.focus.read(cx).quiet_view;
        let keyed_note = self.workspace.read(cx).keyed_note(cx);
        // A tab shown since Settings opened, even the one that showed, goes
        // back to the tabs.
        if self.settings.is_some() && self.workspace.read(cx).switches() != self.settings_switches {
            self.close_settings_for_view(cx);
        }
        // Beside the rail: Settings' list while Settings shows, else the
        // notes bar while it is open.
        let side = match &self.settings {
            Some(settings) => {
                let width = self.workspace.read(cx).bar_width();
                Some(settings.update(cx, |page, cx| page.nav_column(width, window, cx)))
            }
            None => self
                .workspace
                .read(cx)
                .bar_open()
                .then(|| self.spaces.update(cx, |page, cx| page.bar(window, cx))),
        };
        let content = match (&self.settings, view) {
            (Some(settings), _) => settings.clone().into_any_element(),
            (None, View::Page(Page::Focus)) => self.focus.clone().into_any_element(),
            (None, View::Page(Page::Tasks)) => self.tasks.clone().into_any_element(),
            (None, View::Note(_) | View::Blank | View::Page(Page::Spaces)) => {
                self.panes(window, cx)
            }
        };
        let covered = self.settings.is_some();
        let title_bar = self.workspace.update(cx, |workspace, cx| {
            workspace.title_bar(quiet, covered, window, cx)
        });
        let review = self
            .spaces
            .update(cx, |page, cx| page.multi_review_overlay(&theme, window, cx));
        let dialogs = self
            .spaces
            .update(cx, |page, cx| page.note_dialogs(&theme, window, cx));
        // The notes bar edge's grab reaches over the sheet beside the bar,
        // drawn after the sheet so the sheet does not cover it; not while
        // something lies over the sheet.
        let edge = (self.settings.is_none()
            && !quiet
            && side.is_some()
            && review.is_none()
            && dialogs.is_none())
        .then(|| {
            let left = crate::shell::RAIL_WIDTH + self.workspace.read(cx).bar_width();
            self.spaces
                .update(cx, |page, cx| page.bar_edge_beyond(left, cx))
        });
        let current = match view {
            _ if self.settings.is_some() => None,
            View::Page(page) => Some(Some(page)),
            View::Note(_) | View::Blank => Some(None),
        };
        keys::walk(div())
            .on_action(cx.listener(|shell, _: &ToggleSettings, window, cx| {
                shell.settings_from_anywhere(window, cx)
            }))
            .on_action(cx.listener(|shell, _: &NewScratch, window, cx| {
                shell.scratch_from_anywhere(window, cx)
            }))
            .on_action(cx.listener(|shell, _: &ToggleNotes, window, cx| {
                shell.toggle_notes(false, window, cx)
            }))
            .on_action(
                cx.listener(|shell, _: &ShowNotes, window, cx| {
                    shell.toggle_notes(true, window, cx)
                }),
            )
            .on_action(cx.listener(|shell, _: &StudyDue, window, cx| {
                shell.close_settings_for_view(cx);
                shell
                    .spaces
                    .update(cx, |page, cx| page.start_due_review(window, cx));
            }))
            .on_action(cx.listener(|shell, study: &StudySpaces, window, cx| {
                shell.close_settings_for_view(cx);
                let title = study.title.clone();
                let spaces = study.spaces.clone();
                shell.spaces.update(cx, |page, cx| {
                    page.start_multi_review(
                        title,
                        spaces,
                        crate::spaces::ReviewMode::Due,
                        window,
                        cx,
                    )
                });
            }))
            .on_action(cx.listener(|shell, menu: &NoteMenu, window, cx| {
                let (space, item) = (menu.space, menu.item);
                if item == crate::spaces::NoteItem::Rename {
                    shell.close_settings_for_view(cx);
                }
                shell
                    .spaces
                    .update(cx, |page, cx| page.pick_note_item(space, item, window, cx));
            }))
            // A page chosen from the rail or its keys takes the content
            // area from the tabs, then the app-level handler goes there.
            .on_action(cx.listener(|shell, _: &Navigate, window, cx| {
                shell
                    .spaces
                    .update(cx, |page, cx| page.close_multi_review(window, cx));
                // From Settings the bar is folded already, so the way back
                // keeps what was kept when the notes were left.
                let from_settings = shell.settings.is_some();
                shell.close_settings_for_view(cx);
                shell.workspace.update(cx, |workspace, cx| {
                    workspace.page_chosen(cx);
                    match from_settings {
                        true => workspace.set_bar_open(false, cx),
                        false => workspace.fold_bar_for_page(cx),
                    }
                });
                cx.propagate();
            }))
            .on_action(
                cx.listener(|shell, _: &crate::spaces::RenameNote, window, cx| {
                    shell
                        .spaces
                        .update(cx, |page, cx| page.start_note_rename(window, cx));
                }),
            )
            .on_action(cx.listener(|shell, _: &tabs::CloseTab, window, cx| {
                shell
                    .spaces
                    .update(cx, |page, cx| page.close_multi_review(window, cx));
                shell.with_tabs(cx, |w, cx| w.close_keyed(window, cx))
            }))
            .on_action(cx.listener(|shell, _: &tabs::NextTab, window, cx| {
                shell
                    .spaces
                    .update(cx, |page, cx| page.close_multi_review(window, cx));
                shell.with_tabs(cx, |w, cx| w.cycle(false, window, cx))
            }))
            .on_action(cx.listener(|shell, _: &tabs::PrevTab, window, cx| {
                shell
                    .spaces
                    .update(cx, |page, cx| page.close_multi_review(window, cx));
                shell.with_tabs(cx, |w, cx| w.cycle(true, window, cx))
            }))
            .on_action(
                cx.listener(|shell, _: &tabs::ReopenTab, window, cx| shell.reopen_tab(window, cx)),
            )
            .on_action(cx.listener(|shell, _: &tabs::NewTab, window, cx| shell.new_tab(window, cx)))
            .on_action(cx.listener(|shell, _: &tabs::MoveTabLeft, _, cx| {
                shell.with_tabs(cx, |w, cx| w.move_active(false, cx))
            }))
            .on_action(cx.listener(|shell, _: &tabs::MoveTabRight, _, cx| {
                shell.with_tabs(cx, |w, cx| w.move_active(true, cx))
            }))
            .on_action(cx.listener(|shell, _: &tabs::SplitPane, window, cx| {
                shell.with_tabs(cx, |w, cx| w.split(window, cx))
            }))
            .on_action(cx.listener(|shell, _: &tabs::OtherPane, window, cx| {
                shell.with_tabs(cx, |w, cx| w.other_pane(window, cx))
            }))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(if quiet { theme.sheet } else { theme.chrome })
            .text_color(theme.text)
            .map(crate::ui::root_font)
            .on_drop(cx.listener(|shell, paths: &gpui::ExternalPaths, _, cx| {
                let paths = paths.paths().to_vec();
                crate::open_file::open_paths(paths, shell.library.clone(), cx);
            }))
            .child(replay::frame_start())
            // The rail and the notes bar (or Settings' list) run the window's
            // full height on the chrome; the tab strip starts beside them,
            // over the sheet the view sits on.
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .when(!quiet, |el| {
                        el.child(self.rail(current, &theme, window, cx))
                    })
                    .when(!quiet, |el| el.children(side))
                    .child(
                        div()
                            .relative()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            // The sheet, under the strip: a hairline on its
                            // top and left and a 10 px corner where they
                            // meet, with no frame in the quiet view.
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w_0()
                                    .min_h_0()
                                    .mt(px(crate::titlebar::MAIN_HEIGHT))
                                    .overflow_hidden()
                                    .bg(theme.sheet)
                                    .when(!quiet, |sheet| {
                                        sheet
                                            .border_t_1()
                                            .border_l_1()
                                            .border_color(theme.line)
                                            .rounded_tl(px(crate::ui::R_POP))
                                    })
                                    .children(self.banner(&theme))
                                    .children(crate::quit_ask::ask_bar(&theme, cx))
                                    .children(crate::pdf::notice_bar(&theme, keyed_note, cx))
                                    .children(crate::open_file::folder_ask_bar(&theme, cx))
                                    .child(
                                        div()
                                            .relative()
                                            .flex()
                                            .flex_1()
                                            .min_w_0()
                                            .min_h_0()
                                            .child(content)
                                            .child(self.session.clone())
                                            .children(review)
                                            .children(dialogs),
                                    ),
                            )
                            // The strip floats over the row above the
                            // sheet; its pills stay clear of the sheet.
                            .child(div().absolute().top_0().left_0().right_0().child(title_bar)),
                    )
                    .children(edge),
            )
            .children(crate::titlebar::top_line(window, &theme))
            .children(self.search.clone())
            .children(self.keys_sheet.clone())
            .child(frame_end())
    }
}

/// The root's last child: under `--report-pages` it times the window's
/// frame, from the start of the shell's render to the end of this paint.
fn frame_end() -> impl IntoElement {
    gpui::canvas(
        |_, _, _| {},
        |_, _, _, cx| crate::report::SplitReport::frame_painted(cx),
    )
    .absolute()
    .size_0()
}

fn restore_focus(to: Option<FocusHandle>, window: &mut Window, cx: &mut App) {
    match to {
        Some(handle) => window.focus(&handle, cx),
        None => window.blur(cx),
    }
}
