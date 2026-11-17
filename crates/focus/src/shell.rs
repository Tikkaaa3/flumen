use std::path::PathBuf;
use std::time::{Duration, Instant};

use focus_model::{BlockId, Library, Page, SpaceId, TaskId};
use focus_store::{HitAt, StoreEvent, Writer};
use gpui::{
    Action, Anchor, App, Bounds, ClickEvent, Context, Entity, FocusHandle, Focusable, KeyBinding,
    Pixels, Point, Role, SharedString, TitlebarOptions, Window, WindowBounds, WindowOptions,
    actions, div, prelude::*, px, size,
};

use crate::editor::DocumentEditor;
use crate::float::{Float, Launch};
use crate::focus_page::{FocusPage, GLYPH_SETTINGS};
use crate::home::HomePage;
use crate::keys;
use crate::picker::{Dismissed, popup_frame};
use crate::platform::{CAPTION_FONT, PathAnswer, UI_FONT};
use crate::replay;
use crate::report::{FocusReport, SearchSnapshot};
use crate::search::{SearchEvent, SearchOverlay, Target, ToggleSearch};
use crate::settings::{SettingsJobs, SettingsPanel};
use crate::spaces::{Landing, SpacesPage};
use crate::tabs::{self, View, Workspace};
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
    /// The folder holding `focus.db` and `images`, which Settings backs up
    /// and restores.
    pub data_dir: PathBuf,
    pub exit_after_first_frame: bool,
    /// Whether the window takes the foreground when it opens.
    pub activate: bool,
    /// The main window's size in logical pixels, from `--window-size`.
    pub window_size: Option<(f32, f32)>,
}

/// One action for every page.
#[derive(Clone, PartialEq, Debug, Action)]
#[action(namespace = focus, no_json)]
pub struct Navigate(pub Page);

actions!(shell, [ToggleSettings]);

/// Goes to a task on the Tasks page, scrolls it into view, and highlights
/// it for a moment.
#[derive(Clone, PartialEq, Debug, Action)]
#[action(namespace = focus, no_json)]
pub struct ShowTask(pub TaskId);

/// Opens a tracked line's Space with the caret at the end of the line.
#[derive(Clone, PartialEq, Debug, Action)]
#[action(namespace = focus, no_json)]
pub struct OpenLine {
    pub space: SpaceId,
    pub block: BlockId,
}

/// The shortcut for each entry of `Page::ALL`, in the same order. The array
/// length ties it to the page list at compile time.
const PAGE_KEYS: [(&str, &str); Page::ALL.len()] = [
    ("ctrl-1", "Ctrl+1"),
    ("ctrl-2", "Ctrl+2"),
    ("ctrl-3", "Ctrl+3"),
    ("ctrl-4", "Ctrl+4"),
];

/// Binds `Ctrl+1` to `Ctrl+4` and handles `Navigate` at the app level. An
/// app-level handler runs wherever focus is, including in the rename field
/// and after a focused element leaves the screen, when GPUI dispatches from
/// the root node and a view's own listeners would be skipped.
pub fn bind_navigation(library: Entity<AppLibrary>, cx: &mut App) {
    cx.bind_keys(
        Page::ALL
            .into_iter()
            .zip(PAGE_KEYS)
            .map(|(page, (keys, _))| KeyBinding::new(keys, Navigate(page), None)),
    );
    cx.bind_keys([KeyBinding::new("ctrl-,", ToggleSettings, None)]);
    cx.on_action(move |Navigate(page): &Navigate, cx| {
        library.update(cx, |library, cx| {
            library.navigate(*page);
            cx.notify();
        });
    });
}

/// For the root of a window that is not the main window. `Ctrl+1` to
/// `Ctrl+4` and `Ctrl+K` belong to the main window, so they stop here
/// before the app-level handlers change its page or open its search out of
/// sight.
pub fn stop_navigation<E: InteractiveElement>(element: E) -> E {
    tabs::stop_tab_keys(element)
        .on_action(|_: &Navigate, _, _| {})
        .on_action(|_: &ToggleSearch, _, _| {})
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
            titlebar: Some(TitlebarOptions {
                title: Some("Focus".into()),
                appears_transparent: true,
                traffic_light_position: None,
            }),
            window_min_size: Some(size(px(MIN_WINDOW.0), px(MIN_WINDOW.1))),
            focus: startup.activate,
            ..Default::default()
        },
        |window, cx| cx.new(|cx| Shell::new(library, writer, data_dir, launch, window, cx)),
    )
    .expect("open the main window");
    let activate = startup.activate;
    report_first_frame(startup, cx);
    if activate {
        cx.activate(true);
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
    home: Entity<HomePage>,
    spaces: Entity<SpacesPage>,
    tasks: Entity<TasksPage>,
    focus: Entity<FocusPage>,
    _ticker: Entity<Ticker>,
    float: Entity<Float>,
    /// The popover behind the rail's gear, while it is open.
    settings: Option<Entity<SettingsPanel>>,
    /// The backup and restore jobs, which outlive the popover so a reopened
    /// one still shows a running job and its result.
    settings_jobs: Entity<SettingsJobs>,
    /// Where the press that last closed the popover from outside it went
    /// down. When that press was on the gear, its click must not open the
    /// popover again.
    settings_closed_at: Option<Point<Pixels>>,
    /// What had the keys when `Ctrl+,` opened the popover, which gets them
    /// back when it closes.
    settings_keys_from: Option<FocusHandle>,
    /// The `Ctrl+K` search, while it is open.
    search: Option<Entity<SearchOverlay>>,
    store: Writer,
    save: SaveHealth,
    /// The page shown when the library last changed.
    page: Page,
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
            let page = library.read(cx).ui().page();
            if page != shell.page {
                shell.page = page;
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
            let page = shell.library.read(cx).ui().page();
            if shell.workspace.read(cx).view(cx) == View::NewTab {
                let keys = shell.workspace.read(cx).new_tab_keys();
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
            let target = window.focus_lost_restore_target(cx).or_else(|| match page {
                Page::Home => Some(shell.home.read(cx).keys(cx)),
                _ => shell.page_keys(cx),
            });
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
        // Before the Spaces page, so a note opened anywhere has its tab,
        // or is shown where it already is, before that page follows it.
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
        let focus = cx.new(|cx| FocusPage::new(library.clone(), &ticker, cx));
        // Made after the Spaces page, so on Home the capture box has the
        // focus the list took for itself.
        let home = cx.new(|cx| {
            HomePage::new(
                library.clone(),
                writer.clone(),
                tasks.clone(),
                spaces.clone(),
                window,
                cx,
            )
        });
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
        let float = cx.new(|cx| {
            Float::new(
                library.clone(),
                writer.clone(),
                ticker.clone(),
                launch,
                window,
                cx,
            )
        });
        // App-level, so it works wherever the keys are in this window, and
        // the companion's roots can stop it. The key's dispatch holds this
        // window, so the search opens once that dispatch is over.
        let (shell, main) = (cx.weak_entity(), window.window_handle());
        App::on_action(cx, move |_: &ToggleSearch, cx| {
            let shell = shell.clone();
            cx.defer(move |cx| {
                let _ = main.update(cx, |_, window, cx| {
                    shell.update(cx, |shell, cx| shell.toggle_search(window, cx))
                });
            });
        });
        let store = writer.clone();
        let settings_jobs = cx.new(|_| SettingsJobs::new(writer.clone(), data_dir.clone()));
        let closing = workspace.clone();
        let asked = float.clone();
        window.on_window_should_close(cx, move |_, cx| {
            closing.update(cx, |workspace, cx| workspace.before_quit(cx));
            asked.read(cx).main_may_close(cx)
        });
        cx.spawn(async move |shell, cx| {
            while let Some(event) = writer.next_event().await {
                let save = match event {
                    StoreEvent::SaveFailing { reason } => SaveHealth::Failing(reason),
                    StoreEvent::SaveRecovered => SaveHealth::Saving,
                    StoreEvent::Stopped => SaveHealth::Stopped,
                };
                let updated = shell.update(cx, |shell, cx| {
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
        Shell {
            library,
            workspace,
            home,
            spaces,
            tasks,
            focus,
            _ticker: ticker,
            float,
            settings: None,
            settings_jobs,
            settings_closed_at: None,
            settings_keys_from: None,
            search: None,
            store,
            save: SaveHealth::Saving,
            page,
        }
    }

    /// Gives the shown page the keys unless something on it has them, so
    /// `Tab` and the page's own keys work after a page change. Home and
    /// Spaces take the keys themselves when they show.
    fn keys_to_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(keys) = self.page_keys(cx)
            && !keys.contains_focused(window, cx)
        {
            window.focus(&keys, cx);
        }
    }

    fn page_keys(&self, cx: &App) -> Option<FocusHandle> {
        match self.workspace.read(cx).view(cx) {
            View::Page(Page::Tasks) => Some(self.tasks.focus_handle(cx)),
            View::Page(Page::Focus) => Some(self.focus.focus_handle(cx)),
            View::NewTab => Some(self.workspace.read(cx).new_tab_keys()),
            View::Page(Page::Home | Page::Spaces) | View::Note(_) => None,
        }
    }

    /// Opens the search with the keys in its field, or closes it and gives
    /// the keys back to what had them.
    fn toggle_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.search.take() {
            Some(search) => restore_focus(search.read(cx).restore(), window, cx),
            None => {
                let (library, store) = (self.library.clone(), self.store.clone());
                let restore = window.focused(cx);
                let search = cx.new(|cx| SearchOverlay::new(library, store, restore, window, cx));
                cx.subscribe_in(&search, window, Self::search_event)
                    .detach();
                self.search = Some(search);
            }
        }
        cx.notify();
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
        match event {
            SearchEvent::Dismissed => restore_focus(search.read(cx).restore(), window, cx),
            SearchEvent::Open(Target::Task(task), _) => {
                self.tasks.update(cx, |page, cx| page.show_task(*task, cx));
                window.focus(&self.tasks.focus_handle(cx), cx);
            }
            SearchEvent::Open(Target::Space { space, at }, query) => {
                let landing = match at {
                    HitAt::Title => Landing::Open,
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

    /// What the app keeps and lets go of before it quits: where an open
    /// canvas is viewed, then the companion's tray icon and hotkey.
    pub fn before_quit(&self, cx: &mut App) {
        self.workspace
            .update(cx, |workspace, cx| workspace.before_quit(cx));
        self.float.update(cx, |float, cx| float.before_quit(cx));
    }

    /// The editor of the pane that holds the keys, while a note shows.
    pub fn open_editor(&self, cx: &App) -> Option<Entity<DocumentEditor>> {
        self.workspace.read(cx).keyed_editor(cx)
    }

    /// A tab key's handler, which acts on the tabs.
    fn with_tabs(
        &mut self,
        cx: &mut Context<Self>,
        act: impl FnOnce(&mut Workspace, &mut Context<Workspace>),
    ) {
        self.workspace.update(cx, act);
    }

    /// Hands the Spaces page what a replayed `export` step answers, as the
    /// save picker would.
    pub fn answer_export(&self, picked: PathAnswer, cx: &mut App) {
        self.spaces.update(cx, |page, _| page.answer_export(picked));
    }

    fn gear_clicked(&mut self, click: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        // A restore is preparing; until the restart is decided the popover
        // stays so the prepared restore is not left behind.
        if self.settings_jobs.read(cx).restoring() {
            return;
        }
        let pressed = match click {
            ClickEvent::Mouse(click) => Some(click.down.position),
            _ => None,
        };
        let closed_by_this_press = pressed.is_some() && pressed == self.settings_closed_at.take();
        if self.settings.take().is_none() && !closed_by_this_press {
            self.open_settings(window, cx);
        }
        cx.notify();
    }

    /// The gear's keyboard way, `Ctrl+,`.
    fn toggle_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings_jobs.read(cx).restoring() {
            return;
        }
        match self.settings.take() {
            Some(_) => {
                if let Some(from) = self.settings_keys_from.take() {
                    window.focus(&from, cx);
                }
            }
            None => {
                let from = window.focused(cx);
                self.open_settings(window, cx);
                self.settings_keys_from = from;
                if let Some(panel) = &self.settings {
                    window.focus(&panel.focus_handle(cx), cx);
                }
            }
        }
        cx.notify();
    }

    /// The popover behind the rail's gear, open or already open.
    pub fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings.is_some() {
            return;
        }
        self.settings_keys_from = None;
        let (library, float, jobs) = (
            self.library.clone(),
            self.float.clone(),
            self.settings_jobs.clone(),
        );
        let panel = cx.new(|cx| SettingsPanel::new(library, float, jobs, window, cx));
        cx.subscribe_in(&panel, window, |shell, _, _: &Dismissed, window, cx| {
            shell.settings = None;
            if let Some(from) = shell.settings_keys_from.take() {
                window.focus(&from, cx);
            }
            cx.notify();
        })
        .detach();
        self.settings = Some(panel);
        cx.notify();
    }

    /// Answers the picker the next Back up now or Restore click would open.
    /// A replay uses this so no real dialog waits for a person.
    pub fn answer_picker(&mut self, picked: PathAnswer, cx: &mut Context<Self>) {
        self.settings_jobs
            .update(cx, |jobs, _| jobs.answer_picker(picked));
    }

    /// The gear at the rail's foot, and the settings popover above it.
    fn rail_foot(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let hover = theme.hover;
        let open = self.settings.is_some();
        let popover = self.settings.clone().map(|panel| {
            let frame = popup_frame(
                panel.into_any_element(),
                Anchor::BottomLeft,
                theme,
                cx,
                |shell, window, cx| {
                    if shell.settings_jobs.read(cx).restoring() {
                        return;
                    }
                    // A popover that is already closed left this press for the
                    // gear, so it must not count as this press closing it.
                    if shell.settings.take().is_none() {
                        return;
                    }
                    shell.settings_closed_at = Some(window.mouse_position());
                    cx.notify();
                },
            );
            div().absolute().bottom_full().left_0().child(frame)
        });
        div()
            .relative()
            .children((!open).then(|| replay::probe("settings-closed", 0)))
            .child(
                div()
                    .id("rail-gear")
                    .role(Role::Button)
                    .aria_label("Settings")
                    .aria_expanded(open)
                    .relative()
                    .child(replay::probe("rail-gear", 0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(34.))
                    .rounded(px(6.))
                    .font_family(CAPTION_FONT)
                    .text_size(px(14.))
                    .when(open, |gear| gear.bg(theme.selected))
                    .when(!open, |gear| {
                        gear.text_color(theme.muted).hover(move |s| s.bg(hover))
                    })
                    .on_click(cx.listener(Self::gear_clicked))
                    .child(GLYPH_SETTINGS),
            )
            .children(popover)
    }

    fn rail(
        &self,
        current: Option<Page>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let hover = theme.hover;
        div()
            .id("rail")
            .role(Role::TabList)
            .aria_label("Pages")
            .flex()
            .flex_col()
            .flex_none()
            .w(px(184.))
            .h_full()
            .gap(px(2.))
            .px(px(8.))
            .py(px(12.))
            .bg(theme.chrome)
            .border_r_1()
            .border_color(theme.border)
            .children(Page::ALL.into_iter().zip(PAGE_KEYS).enumerate().map(
                |(ix, (page, (_, hint)))| {
                    let selected = Some(page) == current;
                    div()
                        .id(page.key())
                        .role(Role::Tab)
                        .aria_label(page.label())
                        .aria_selected(selected)
                        .relative()
                        .child(replay::probe("rail", ix))
                        .flex()
                        .items_center()
                        .justify_between()
                        .h(px(34.))
                        .px(px(12.))
                        .rounded(px(6.))
                        .text_size(px(14.))
                        .when(selected, |item| item.bg(theme.selected))
                        .when(!selected, |item| {
                            item.text_color(theme.muted).hover(move |s| s.bg(hover))
                        })
                        .on_click(move |_, window, cx| {
                            window.dispatch_action(Navigate(page).boxed_clone(), cx)
                        })
                        .child(page.label())
                        .child(div().text_size(px(11.)).text_color(theme.muted).child(hint))
                },
            ))
            .child(div().flex_1())
            .child(self.rail_foot(theme, cx))
    }

    fn banner(&self, theme: &Theme) -> Option<impl IntoElement> {
        let text: SharedString = match &self.save {
            SaveHealth::Saving => return None,
            SaveHealth::Failing(reason) => format!(
                "Focus can't save right now. It keeps your changes and keeps trying. ({reason})"
            )
            .into(),
            SaveHealth::Stopped => "Focus stopped saving. Changes from now on won't be kept. Restart Focus to save again.".into(),
        };
        Some(
            div()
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

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.global::<Theme>();
        if self.search.is_none() {
            FocusReport::observe_search(cx, SearchSnapshot::default());
        }
        let view = self.workspace.read(cx).view(cx);
        let body = match view {
            View::Page(Page::Home) => self.home.clone().into_any_element(),
            View::Page(Page::Focus) => self.focus.clone().into_any_element(),
            View::Page(Page::Tasks) => self.tasks.clone().into_any_element(),
            View::Page(Page::Spaces) | View::Note(_) => self.spaces.clone().into_any_element(),
            View::NewTab => self
                .workspace
                .update(cx, |workspace, cx| workspace.new_tab_page(cx)),
        };
        let content = match view {
            View::Note(_) | View::NewTab => self
                .workspace
                .update(cx, |workspace, cx| workspace.content(body, window, cx)),
            View::Page(_) => body,
        };
        let title_bar = self
            .workspace
            .update(cx, |workspace, cx| workspace.title_bar(window, cx));
        let current = match view {
            View::Page(page) => Some(page),
            View::Note(_) | View::NewTab => None,
        };
        keys::walk(div())
            .on_action(cx.listener(|shell, _: &ToggleSettings, window, cx| {
                shell.toggle_settings(window, cx)
            }))
            // A page chosen from the rail or its keys takes the content
            // area from the tabs, then the app-level handler goes there.
            .on_action(cx.listener(|shell, _: &Navigate, _, cx| {
                shell
                    .workspace
                    .update(cx, |workspace, cx| workspace.page_chosen(cx));
                cx.propagate();
            }))
            .on_action(cx.listener(|shell, _: &tabs::CloseTab, window, cx| {
                shell.with_tabs(cx, |w, cx| w.close_keyed(window, cx))
            }))
            .on_action(cx.listener(|shell, _: &tabs::NextTab, window, cx| {
                shell.with_tabs(cx, |w, cx| w.cycle(false, window, cx))
            }))
            .on_action(cx.listener(|shell, _: &tabs::PrevTab, window, cx| {
                shell.with_tabs(cx, |w, cx| w.cycle(true, window, cx))
            }))
            .on_action(cx.listener(|shell, _: &tabs::ReopenTab, window, cx| {
                shell.with_tabs(cx, |w, cx| w.reopen(window, cx))
            }))
            .on_action(cx.listener(|shell, _: &tabs::NewTab, window, cx| {
                shell.with_tabs(cx, |w, cx| w.new_tab(window, cx))
            }))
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
            .bg(theme.background)
            .text_color(theme.text)
            .font_family(UI_FONT)
            .child(replay::frame_start())
            .child(title_bar)
            .children(self.banner(&theme))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(self.rail(current, &theme, cx))
                    .child(content),
            )
            .children(self.search.clone())
    }
}

fn restore_focus(to: Option<FocusHandle>, window: &mut Window, cx: &mut App) {
    match to {
        Some(handle) => window.focus(&handle, cx),
        None => window.blur(cx),
    }
}
