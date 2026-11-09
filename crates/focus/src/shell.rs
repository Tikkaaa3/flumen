use std::time::{Duration, Instant};

use focus_model::{BlockId, Library, Page, SpaceId, TaskId};
use focus_store::{StoreEvent, Writer};
use gpui::{
    Action, AnyElement, App, Bounds, Context, Entity, KeyBinding, SharedString, TitlebarOptions,
    Window, WindowBounds, WindowOptions, div, prelude::*, px, size,
};

use crate::editor::DocumentEditor;
use crate::focus_page::FocusPage;
use crate::platform::UI_FONT;
use crate::replay;
use crate::spaces::SpacesPage;
use crate::tasks::TasksPage;
use crate::theme::Theme;
use crate::ticker::Ticker;
use crate::titlebar::title_bar;

pub type AppLibrary = Library<Writer>;

pub struct Startup {
    pub started: Instant,
    pub app_ready: Duration,
    pub storage_ready: Duration,
    pub exit_after_first_frame: bool,
    /// Whether the window takes the foreground when it opens.
    pub activate: bool,
}

/// One action for every page.
#[derive(Clone, PartialEq, Debug, Action)]
#[action(namespace = focus, no_json)]
pub struct Navigate(pub Page);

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
    cx.on_action(move |Navigate(page): &Navigate, cx| {
        library.update(cx, |library, cx| {
            library.navigate(*page);
            cx.notify();
        });
    });
}

pub fn open_main_window(
    library: Entity<AppLibrary>,
    writer: Writer,
    startup: Startup,
    cx: &mut App,
) {
    let bounds = Bounds::centered(None, size(px(1040.), px(680.)), cx);
    cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("Focus".into()),
                appears_transparent: true,
                traffic_light_position: None,
            }),
            window_min_size: Some(size(px(640.), px(420.))),
            focus: startup.activate,
            ..Default::default()
        },
        |window, cx| cx.new(|cx| Shell::new(library, writer, window, cx)),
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
    spaces: Entity<SpacesPage>,
    tasks: Entity<TasksPage>,
    focus: Entity<FocusPage>,
    _ticker: Entity<Ticker>,
    save: SaveHealth,
}

impl Shell {
    fn new(
        library: Entity<AppLibrary>,
        writer: Writer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&library, |_, _, cx| cx.notify()).detach();
        // GPUI handles WM_SETTINGCHANGE, so this fires when Windows switches
        // between light and dark.
        cx.observe_window_appearance(window, |_, window, cx| {
            cx.set_global(Theme::for_appearance(window.appearance()));
            window.refresh();
        })
        .detach();
        let tasks = cx.new(|cx| TasksPage::new(library.clone(), writer.clone(), window, cx));
        let spaces = cx
            .new(|cx| SpacesPage::new(library.clone(), writer.clone(), tasks.clone(), window, cx));
        let focus = cx.new(|cx| FocusPage::new(library.clone(), cx));
        let page = focus.downgrade();
        let ticker = cx.new(|cx| Ticker::new(library.clone(), page, window, cx));
        // App-level, as `Navigate` is, so the editor and the Linked panel
        // reach the Tasks page, and the Tasks page the editor, wherever
        // focus is.
        let showing = tasks.downgrade();
        App::on_action(cx, move |ShowTask(task): &ShowTask, cx| {
            let _ = showing.update(cx, |page, cx| page.show_task(*task, cx));
        });
        let opening = spaces.downgrade();
        App::on_action(cx, move |line: &OpenLine, cx| {
            let _ = opening.update(cx, |page, cx| page.open_line(line.space, line.block, cx));
        });
        let closing = spaces.clone();
        window.on_window_should_close(cx, move |_, cx| {
            closing.update(cx, |page, cx| page.save_view(cx));
            true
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
        Shell {
            library,
            spaces,
            tasks,
            focus,
            _ticker: ticker,
            save: SaveHealth::Saving,
        }
    }

    /// Keeps where an open canvas is viewed, before the app quits.
    pub fn save_view(&self, cx: &mut App) {
        self.spaces.update(cx, |page, cx| page.save_view(cx));
    }

    /// The open Space's editor, while the Spaces page shows it.
    pub fn open_editor(&self, cx: &App) -> Option<Entity<DocumentEditor>> {
        if self.library.read(cx).ui().page() != Page::Spaces {
            return None;
        }
        self.spaces.read(cx).open_editor(cx)
    }

    fn rail(&self, current: Page, theme: &Theme) -> impl IntoElement {
        let hover = theme.hover;
        div()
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
                    let selected = page == current;
                    div()
                        .id(page.key())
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

fn placeholder(title: &'static str, note: &'static str, theme: &Theme) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .flex_1()
        .gap(px(6.))
        .p(px(32.))
        .child(div().text_size(px(22.)).child(title))
        .child(div().text_size(px(14.)).text_color(theme.muted).child(note))
        .into_any_element()
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.global::<Theme>();
        let page = self.library.read(cx).ui().page();
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.background)
            .text_color(theme.text)
            .font_family(UI_FONT)
            .child(replay::frame_start())
            .child(title_bar("Focus", true, window, &theme))
            .children(self.banner(&theme))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(self.rail(page, &theme))
                    .child(match page {
                        Page::Spaces => self.spaces.clone().into_any_element(),
                        Page::Home => placeholder(
                            "Home",
                            "Capture and your day at a glance arrive in a later version.",
                            &theme,
                        ),
                        Page::Focus => self.focus.clone().into_any_element(),
                        Page::Tasks => self.tasks.clone().into_any_element(),
                    }),
            )
    }
}
