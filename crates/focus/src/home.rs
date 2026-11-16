//! The Home page: the capture box, the Inbox's count and link beside Start
//! Focus, the Spaces used last, and today's tasks. It holds no copy of the
//! model. Each frame reads the library.

use std::collections::HashSet;

use focus_model::{
    CaptureFrom, Document, Page, Space, SpaceId, State, TaskId, TasksView, Timestamp,
};
use focus_store::Writer;
use gpui::{
    AnyElement, App, Context, Entity, FocusHandle, Focusable, MouseButton, Role, SharedString,
    Window, div, prelude::*, px,
};

use crate::capture::{self, Outcome, Sent};
use crate::clock::Clock;
use crate::focus_page::primary;
use crate::keys;
use crate::platform;
use crate::replay::probe;
use crate::report::{FocusReport, HomeSnapshot};
use crate::shell::AppLibrary;
use crate::spaces::{SpacesPage, display_title, layout_label, new_space_buttons};
use crate::tasks::{self, TasksPage, check_box, dates};
use crate::text_field::{Cancelled, Edited, Submitted, TextField};
use crate::theme::Theme;
use crate::ticker::timer_verb;

/// The most rows the capture box shows before it scrolls.
const BOX_ROWS: usize = 6;
const RECENT: usize = 6;
const TODAY: usize = 8;
const COLUMN: f32 = 640.;
const ROW: f32 = 34.;

/// What the line under the box says about the last capture.
#[derive(Clone, PartialEq)]
enum Status {
    Quiet,
    Saved,
    /// Why the Inbox's document couldn't be read.
    Unread(String),
}

impl Status {
    fn text(&self) -> SharedString {
        match self {
            Status::Quiet => "".into(),
            Status::Saved => "Saved to Inbox".into(),
            Status::Unread(reason) => {
                format!("The Inbox couldn\u{2019}t be read, so this wasn\u{2019}t saved: {reason}")
                    .into()
            }
        }
    }
}

pub struct HomePage {
    library: Entity<AppLibrary>,
    store: Writer,
    /// Checks and unchecks Today's tasks, loading a line's document when
    /// it isn't in memory.
    tasks: Entity<TasksPage>,
    spaces: Entity<SpacesPage>,
    capture: Entity<TextField>,
    /// The capture draft as the box last wrote or showed it. A draft that
    /// differs was changed elsewhere, such as by the companion's popup.
    draft: String,
    status: Status,
    /// The Inbox's document is loading for a capture that found it
    /// missing.
    reading_inbox: bool,
    /// Tasks checked here, which keep their place until Home is next
    /// shown.
    checked: HashSet<TaskId>,
    /// Whether the last frame of the window was Home's.
    shown: bool,
    /// What had the focus when Home took it for the box. It gets the focus
    /// back when another page shows, so keys there don't go to the hidden
    /// box.
    focus_before: Option<FocusHandle>,
}

impl HomePage {
    pub fn new(
        library: Entity<AppLibrary>,
        store: Writer,
        tasks: Entity<TasksPage>,
        spaces: Entity<SpacesPage>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let draft = library.read(cx).capture_draft().to_owned();
        let capture = cx.new(|cx| {
            let mut field = TextField::new("Write something\u{2026}", cx)
                .named("Capture")
                .multiline(BOX_ROWS);
            field.set_text(&draft, cx);
            field
        });
        cx.subscribe(&capture, |page, _, Edited(text), cx| {
            page.draft = text.to_string();
            page.library.update(cx, |library, cx| {
                library.set_capture_draft(text);
                cx.notify();
            });
        })
        .detach();
        cx.subscribe_in(&capture, window, |page, _, _: &Submitted, window, cx| {
            page.capture(cx);
            page.focus_box(window, cx);
        })
        .detach();
        // Escape does nothing here, so the box keeps the focus the field
        // gave up.
        cx.subscribe_in(&capture, window, |page, _, _: &Cancelled, window, cx| {
            page.focus_box(window, cx);
        })
        .detach();
        cx.observe_in(&library, window, |page, library, window, cx| {
            let draft = library.read(cx).capture_draft();
            if draft != page.draft {
                page.draft = draft.to_owned();
                let draft = page.draft.clone();
                page.capture
                    .update(cx, |field, cx| field.set_text(&draft, cx));
            }
            let shown = library.read(cx).ui().page() == Page::Home;
            if shown && !page.shown {
                page.checked.clear();
                page.focus_box(window, cx);
            }
            if !shown && page.shown {
                page.give_focus_back(window, cx);
            }
            page.shown = shown;
        })
        .detach();
        let shown = library.read(cx).ui().page() == Page::Home;
        let mut page = HomePage {
            library,
            store,
            tasks,
            spaces,
            capture,
            draft,
            status: Status::Quiet,
            reading_inbox: false,
            checked: HashSet::new(),
            shown,
            focus_before: None,
        };
        if shown {
            page.focus_box(window, cx);
        }
        page
    }

    /// The capture box, which has the keys while the page shows.
    pub fn keys(&self, cx: &App) -> FocusHandle {
        self.capture.focus_handle(cx)
    }

    fn focus_box(&mut self, window: &mut Window, cx: &mut App) {
        let field = self.capture.focus_handle(cx);
        if !field.is_focused(window) {
            self.focus_before = window.focused(cx);
            window.focus(&field, cx);
        }
    }

    /// Hands the focus to what had it before the box, unless the page
    /// that now shows has already taken it.
    fn give_focus_back(&mut self, window: &mut Window, cx: &mut App) {
        let before = self.focus_before.take();
        if !self.capture.focus_handle(cx).is_focused(window) {
            return;
        }
        match before {
            Some(handle) => window.focus(&handle, cx),
            None => window.blur(cx),
        }
    }

    /// Sends the box's text to the Inbox. When the Inbox's document isn't
    /// in memory, loads it and then captures what the box holds. A load
    /// that fails keeps the text in the box and says why.
    fn capture(&mut self, cx: &mut Context<Self>) {
        if self.reading_inbox {
            return;
        }
        let field = self.capture.clone();
        let text = move |cx: &App| field.read(cx).text().to_owned();
        match capture::send(&self.library, &self.store, CaptureFrom::Draft, text, cx) {
            Sent::Now(outcome) => self.captured(outcome, cx),
            Sent::Later(task) => {
                self.reading_inbox = true;
                cx.spawn(async move |page, cx| {
                    let outcome = task.await;
                    let _ = page.update(cx, |page, cx| {
                        page.reading_inbox = false;
                        page.captured(outcome, cx);
                    });
                })
                .detach();
                cx.notify();
            }
        }
    }

    fn captured(&mut self, outcome: Outcome, cx: &mut Context<Self>) {
        match outcome {
            Outcome::Saved => {
                self.capture.update(cx, |field, cx| field.set_text("", cx));
                self.status = Status::Saved;
            }
            Outcome::Blank => {}
            Outcome::Unread(reason) => self.status = Status::Unread(reason),
        }
        cx.notify();
    }

    fn change(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut AppLibrary, Timestamp)) {
        let now = Clock::now(cx);
        self.library.update(cx, |library, cx| {
            change(library, now);
            cx.notify();
        });
    }

    fn toggle(&mut self, id: TaskId, cx: &mut Context<Self>) {
        self.checked.insert(id);
        self.tasks.update(cx, |tasks, cx| tasks.toggle_task(id, cx));
        cx.notify();
    }

    /// In `Idle`, starts the timer in its mode. Either way goes to the
    /// Focus page.
    fn start_focus(&mut self, cx: &mut Context<Self>) {
        if self.library.read(cx).timer().state() == State::Idle {
            timer_verb(&self.library, "start", cx, |library, now| {
                library.start_timer(now)
            });
        }
        self.library.update(cx, |library, cx| {
            library.navigate(Page::Focus);
            cx.notify();
        });
    }

    /// The row under the box: what the last capture did and the Inbox's
    /// link at its left, and Start Focus at its right, where it shows at
    /// any window size whatever the lists below hold.
    fn status_line(
        &self,
        inbox: Option<usize>,
        focus_label: &'static str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let link = inbox.filter(|count| *count > 0).map(|count| {
            keys::tab_stop(
                div().id("home-inbox"),
                Role::Link,
                format!("Open Inbox, {count}"),
                theme,
            )
            .relative()
            .flex_none()
            .text_color(theme.accent)
            .hover(|s| s.underline())
            .child(probe("home-inbox", 0))
            .child(format!("Open Inbox \u{b7} {count}"))
            .on_click(cx.listener(|page, _, _, cx| {
                page.change(cx, |library, now| library.open_space(SpaceId::INBOX, now))
            }))
        });
        let unread = matches!(self.status, Status::Unread(_));
        let said = div()
            .flex()
            .flex_1()
            .min_w_0()
            .items_start()
            .gap(px(12.))
            .text_size(px(13.))
            .line_height(px(20.))
            .when(self.status != Status::Quiet, |line| {
                line.child(
                    div()
                        .min_w_0()
                        .text_color(if unread {
                            theme.warning_text
                        } else {
                            theme.muted
                        })
                        .child(self.status.text()),
                )
            })
            .children(link);
        div()
            .flex()
            .items_center()
            .gap(px(16.))
            .px(px(12.))
            .child(said)
            .child(
                primary("home-focus", focus_label, theme)
                    .flex_none()
                    .on_click(cx.listener(|page, _, _, cx| page.start_focus(cx))),
            )
            .into_any_element()
    }

    fn recent(&self, rows: &[RecentRow], theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        if rows.is_empty() {
            return div()
                .flex()
                .items_center()
                .flex_wrap()
                .gap(px(12.))
                .px(px(12.))
                .text_size(px(13.))
                .text_color(theme.muted)
                .child("No Spaces yet.")
                .child(new_space_buttons(self.spaces.clone(), theme))
                .into_any_element();
        }
        let hover = theme.hover;
        div()
            .key_context(keys::ITEMS)
            .flex()
            .flex_col()
            .children(rows.iter().enumerate().map(|(ix, row)| {
                let id = row.id;
                keys::tab_stop(
                    div().id(SharedString::from(format!("home-recent-{id}"))),
                    Role::Link,
                    format!("{}, {}, {}", row.title, row.layout, row.used),
                    theme,
                )
                .relative()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .h(px(ROW))
                .px(px(12.))
                .rounded(px(6.))
                .hover(move |s| s.bg(hover))
                .child(probe("home-recent", ix))
                .child(
                    div()
                        .min_w_0()
                        .text_size(px(14.))
                        .truncate()
                        .child(row.title.clone()),
                )
                .child(
                    div()
                        .flex_none()
                        .text_size(px(12.))
                        .text_color(theme.muted)
                        .child(format!("{} \u{b7} {}", row.layout, row.used)),
                )
                .on_click(cx.listener(move |page, _, _, cx| {
                    page.change(cx, |library, now| library.open_space(id, now))
                }))
            }))
            .into_any_element()
    }

    fn today(
        &self,
        rows: &[TodayRow],
        more: usize,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if rows.is_empty() {
            return div()
                .px(px(12.))
                .text_size(px(13.))
                .text_color(theme.muted)
                .child("Nothing is due today.")
                .into_any_element();
        }
        let list = rows.iter().enumerate().map(|(ix, row)| {
            let id = row.id;
            let check = check_box(
                format!("home-check-{id}"),
                row.title.clone(),
                row.done,
                theme,
            )
            .child(probe("home-task-check", ix))
            .when(row.read_only, |check| check.opacity(0.5))
            .when(!row.read_only, |check| {
                check.on_click(cx.listener(move |page, _, _, cx| page.toggle(id, cx)))
            });
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .h(px(ROW))
                .px(px(12.))
                .child(check)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(14.))
                        .truncate()
                        .when(row.done, |title| {
                            title.line_through().text_color(theme.muted)
                        })
                        .child(row.title.clone()),
                )
        });
        let hover = theme.hover;
        let more = (more > 0).then(|| {
            keys::tab_stop(
                div().id("home-more"),
                Role::Button,
                format!("{more} more"),
                theme,
            )
            .relative()
            .flex()
            .items_center()
            .h(px(28.))
            .px(px(12.))
            .rounded(px(6.))
            .text_size(px(12.))
            .text_color(theme.muted)
            .hover(move |s| s.bg(hover))
            .child(probe("home-more", 0))
            .child(format!("{more} more"))
            .on_click(cx.listener(|page, _, _, cx| {
                page.change(cx, |library, _| {
                    library.set_tasks_view(TasksView::Today);
                    library.navigate(Page::Tasks);
                })
            }))
        });
        div()
            .key_context(keys::ITEMS)
            .flex()
            .flex_col()
            .children(list)
            .children(more)
            .into_any_element()
    }
}

struct RecentRow {
    id: SpaceId,
    title: SharedString,
    layout: &'static str,
    /// The day it was last opened or changed.
    used: String,
}

struct TodayRow {
    id: TaskId,
    title: SharedString,
    done: bool,
    /// Joined to a line in a trashed Space, so its box can't change.
    read_only: bool,
}

fn heading(text: &'static str, theme: &Theme) -> impl IntoElement {
    div()
        .id(text)
        .role(Role::Heading)
        .aria_level(2)
        .aria_label(text)
        .px(px(12.))
        .pb(px(6.))
        .text_size(px(12.))
        .text_color(theme.muted)
        .child(text)
}

impl Render for HomePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.global::<Theme>();
        let today = Clock::today(cx);
        let library = self.library.read(cx);
        let inbox = library.document(SpaceId::INBOX).map(Document::captures);
        let recent: Vec<RecentRow> = library
            .recent(RECENT)
            .into_iter()
            .map(|space| RecentRow {
                id: space.id(),
                title: display_title(space),
                layout: layout_label(space.layout()),
                used: dates::past_heading(platform::local_day(space.last_used()), today),
            })
            .collect();
        let tasks_page = self.tasks.read(cx);
        let checked = self.checked.iter().filter_map(|id| library.task(*id));
        let due = tasks::listed(TasksView::Today, today, library.tasks_today(today), checked);
        let more = due.len().saturating_sub(TODAY);
        let tasks: Vec<TodayRow> = due
            .into_iter()
            .take(TODAY)
            .map(|task| TodayRow {
                id: task.id(),
                title: task.display_title().trim().to_owned().into(),
                done: tasks_page
                    .shown_done(task.id(), cx)
                    .unwrap_or(task.is_done()),
                read_only: task
                    .joined_line()
                    .is_some_and(|line| !library.space(line.space()).is_some_and(Space::is_active)),
            })
            .collect();
        let idle = library.timer().state() == State::Idle;
        let focus_label = if idle { "Start Focus" } else { "Go to Focus" };
        let focused = self.capture.focus_handle(cx).is_focused(window);
        let draft = self.capture.read(cx).text().chars().count();
        let rows = self.capture.read(cx).rows_shown();
        FocusReport::observe_home(
            cx,
            HomeSnapshot {
                focused,
                draft,
                rows,
                status: self.status.text().to_string(),
                inbox,
                recent: recent
                    .iter()
                    .map(|row| (row.title.to_string(), row.layout, row.used.clone()))
                    .collect(),
                today: tasks
                    .iter()
                    .map(|row| (row.title.to_string(), row.done))
                    .collect(),
                focus_button: focus_label,
            },
        );

        let column = div()
            .flex()
            .flex_col()
            .w_full()
            .max_w(px(COLUMN))
            .gap(px(24.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .relative()
                            .child(self.capture.clone())
                            .child(probe("home-capture", 0)),
                    )
                    .child(self.status_line(inbox, focus_label, &theme, cx)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(heading("Recent", &theme))
                    .child(self.recent(&recent, &theme, cx)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(heading("Today", &theme))
                    .child(self.today(&tasks, more, &theme, cx)),
            );
        div()
            .id("home")
            .role(Role::Main)
            .aria_label("Home")
            .flex()
            .flex_col()
            .items_center()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_y_scroll()
            .px(px(32.))
            .pt(px(48.))
            .pb(px(32.))
            // A press on anything here that isn't a field hands focus back
            // to the box. A press in the box has focused it already.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|page, _, window, cx| page.focus_box(window, cx)),
            )
            .child(column)
    }
}
