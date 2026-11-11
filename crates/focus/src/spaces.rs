use std::collections::HashSet;

use focus_model::{BlockId, Document, Layout, Page, Space, SpaceId, TaskId, Timestamp};
use focus_store::Writer;
use gpui::{
    Action, AnyElement, App, Context, Entity, FocusHandle, Focusable, SharedString, Stateful,
    Window, div, prelude::*, px, uniform_list,
};

use crate::clock::Clock;
use crate::editor::{DocumentEditor, MoveCapture};
use crate::focus_page::{minutes, mode_label};
use crate::loads::{self, LoadQueue};
use crate::platform::{self, CAPTION_FONT, GLYPH_CLOSE, GLYPH_INBOX};
use crate::replay::probe;
use crate::report::{FocusReport, LinkedSessionLine, LinkedSnapshot, SpacesSnapshot};
use crate::shell::{AppLibrary, Navigate, ShowTask};
use crate::tasks::dates;
use crate::tasks::{TasksPage, check_box};
use crate::text_field::{Edited, Submitted, TextField};
use crate::theme::Theme;
use crate::ticker::mode_key;

const ROW_HEIGHT: f32 = 52.;
const LINKED_WIDTH: f32 = 280.;

pub fn layout_label(layout: Layout) -> &'static str {
    match layout {
        Layout::Pages => "Pages",
        Layout::Canvas => "Canvas",
    }
}

pub fn display_title(space: &Space) -> SharedString {
    if space.is_inbox() {
        return "Inbox".into();
    }
    match space.title() {
        Some(title) => title.as_str().to_owned().into(),
        None => "Untitled".into(),
    }
}

/// The list of Spaces and the Trash, or the open Space in their place.
pub struct SpacesPage {
    library: Entity<AppLibrary>,
    title: Entity<TextField>,
    /// The Space whose title the field shows. The field is only reset when
    /// the open Space changes, so trimming never fights the typing.
    title_shows: Option<SpaceId>,
    showing_trash: bool,
    /// Whether the Spaces page was the one shown when the library last
    /// changed, so coming back from another page gives the editor the keys.
    shown: bool,
    list_focus: FocusHandle,
    store: Writer,
    /// The captures on their way out of the Inbox. It is held here, so one
    /// that waits for its target's document still moves when the Inbox's
    /// editor has gone.
    moves: Entity<LoadQueue<MoveCapture>>,
    /// The editor of the open Space, or of the last one while the list
    /// shows, so its caret and view survive going back to the list.
    editor: Option<Entity<DocumentEditor>>,
    document: DocumentState,
    /// Checks and unchecks the Linked panel's tasks, loading a line's
    /// document when it isn't in memory.
    tasks: Entity<TasksPage>,
    /// The Spaces whose Linked panel is open, for the session.
    linked_open: HashSet<SpaceId>,
    /// A line to put the caret at the end of once its Space's editor is
    /// open.
    pending_line: Option<(SpaceId, BlockId)>,
}

/// Where the open Space's document is, when it isn't in memory yet.
#[derive(PartialEq)]
enum DocumentState {
    Ready,
    Loading(SpaceId),
    Failed(SpaceId, String),
}

impl SpacesPage {
    pub fn new(
        library: Entity<AppLibrary>,
        store: Writer,
        tasks: Entity<TasksPage>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let title = cx.new(|cx| TextField::new("Untitled", cx));
        cx.subscribe_in(&title, window, |page, _, _: &Submitted, window, cx| {
            let open = page.library.read(cx).ui().open_space();
            if let Some(editor) = page
                .editor
                .as_ref()
                .filter(|editor| Some(editor.read(cx).space()) == open)
            {
                window.focus(&editor.focus_handle(cx), cx);
            }
        })
        .detach();
        cx.subscribe(&title, |page, _, Edited(text), cx| {
            if let Some(id) = page.title_shows {
                page.edit(cx, |library, now| library.rename_space(id, text, now));
            }
        })
        .detach();
        cx.observe_in(&library, window, |page, _, window, cx| {
            page.sync(window, cx);
        })
        .detach();
        let moves = cx.new(|_| LoadQueue::new(library.clone(), store.clone()));
        let mut page = SpacesPage {
            library,
            title,
            title_shows: None,
            showing_trash: false,
            shown: false,
            list_focus: cx.focus_handle(),
            store,
            moves,
            editor: None,
            document: DocumentState::Ready,
            tasks,
            linked_open: HashSet::new(),
            pending_line: None,
        };
        page.sync(window, cx);
        page
    }

    /// Keeps where the editor's canvas is viewed, as its Space, the window,
    /// or the app closes.
    pub fn save_view(&self, cx: &mut App) {
        if let Some(editor) = &self.editor {
            editor.update(cx, |editor, cx| editor.save_view(cx));
        }
    }

    /// The open Space's editor, when the page shows it.
    pub fn open_editor(&self, cx: &App) -> Option<Entity<DocumentEditor>> {
        let open = self.library.read(cx).ui().open_space()?;
        self.editor
            .clone()
            .filter(|editor| editor.read(cx).space() == open)
    }

    /// Follows the open Space. Closing it hands focus to the list, so keys
    /// don't stay with an editor that has left the screen, and saves where
    /// a canvas was viewed.
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ui = self.library.read(cx).ui();
        let (open, shown) = (ui.open_space(), ui.page() == Page::Spaces);
        let arrived = shown && !self.shown;
        self.shown = shown;
        let changed = open != self.title_shows;
        if (changed || !shown)
            && let Some(editor) = &self.editor
        {
            // A menu left open would be there on the way back, pinned to
            // a capture that may have gone.
            editor.update(cx, |editor, cx| {
                editor.close_capture_menu(window, cx);
            });
        }
        if changed {
            self.save_view(cx);
            self.sync_title(open, cx);
            if open.is_none() {
                window.focus(&self.list_focus, cx);
                if let Some(editor) = &self.editor {
                    editor.update(cx, |editor, _| editor.end_drag());
                }
            }
        }
        self.sync_editor(changed || arrived, window, cx);
        self.place_pending_line(window, cx);
        cx.notify();
    }

    /// Opens a tracked line's Space with the caret at the end of the
    /// line, once its editor is open.
    pub fn open_line(&mut self, space: SpaceId, block: BlockId, cx: &mut Context<Self>) {
        self.pending_line = Some((space, block));
        self.edit(cx, |library, now| library.open_space(space, now));
    }

    fn place_pending_line(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((space, block)) = self.pending_line else {
            return;
        };
        if self.library.read(cx).ui().open_space() != Some(space) {
            self.pending_line = None;
            return;
        }
        let Some(editor) = self.open_editor(cx) else {
            return;
        };
        self.pending_line = None;
        editor.update(cx, |editor, cx| editor.caret_at_line_end(block, window, cx));
        window.focus(&editor.focus_handle(cx), cx);
    }

    /// Keeps `editor` on the open Space, loading its document first when it
    /// isn't in memory. An editor that appears, new, reopened, or shown
    /// again after another page, takes focus unless the title field has
    /// it, as it does right after creating a Space.
    fn sync_editor(&mut self, opened: bool, window: &mut Window, cx: &mut Context<Self>) {
        let library = self.library.read(cx);
        let Some(id) = library.ui().open_space() else {
            return;
        };
        if library.space(id).is_none() {
            self.editor = None;
            return;
        }
        let title_focused = self.title.focus_handle(cx).is_focused(window);
        if let Some(editor) = &self.editor
            && editor.read(cx).space() == id
        {
            if opened && !title_focused {
                window.focus(&editor.focus_handle(cx), cx);
            }
            return;
        }
        if library.document(id).is_some() {
            let editor = cx.new(|cx| {
                DocumentEditor::new(self.library.clone(), self.moves.clone(), id, window, cx)
            });
            if !title_focused {
                window.focus(&editor.focus_handle(cx), cx);
            }
            self.editor = Some(editor);
            self.document = DocumentState::Ready;
            return;
        }
        self.editor = None;
        if !library.needs_document(id) || self.document == DocumentState::Loading(id) {
            return;
        }
        self.document = DocumentState::Loading(id);
        let load = loads::load(&self.store, &self.library, id, cx);
        cx.spawn(async move |page, cx| {
            let loaded = load.await;
            let _ = page.update(cx, |page, cx| {
                if let Err(reason) = loaded {
                    page.document = DocumentState::Failed(id, reason);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn sync_title(&mut self, open: Option<SpaceId>, cx: &mut Context<Self>) {
        self.title_shows = open;
        let text = open
            .and_then(|id| self.library.read(cx).space(id))
            .and_then(Space::title)
            .map_or(String::new(), |title| title.as_str().to_owned());
        self.title.update(cx, |field, cx| field.set_text(&text, cx));
    }

    fn edit(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut AppLibrary, Timestamp)) {
        let now = Clock::now(cx);
        self.library.update(cx, |library, cx| {
            change(library, now);
            cx.notify();
        });
    }

    /// Makes a Space, opens it on this page, and puts the caret in its
    /// title.
    fn create(&mut self, layout: Layout, window: &mut Window, cx: &mut Context<Self>) {
        self.showing_trash = false;
        self.edit(cx, |library, now| {
            library.create_space(layout, now);
        });
        window.focus(&self.title.focus_handle(cx), cx);
    }

    fn list_header(
        &self,
        trashed: usize,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let toggle = if self.showing_trash {
            "Back to Spaces".to_owned()
        } else {
            format!("Trash ({trashed})")
        };
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .p(px(16.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(div().text_size(px(20.)).child(if self.showing_trash {
                        "Trash"
                    } else {
                        "Spaces"
                    }))
                    .child(
                        text_button("trash-toggle", toggle, theme)
                            .relative()
                            .child(probe("trash-toggle", 0))
                            .on_click(cx.listener(|page, _, _, cx| {
                                page.showing_trash = !page.showing_trash;
                                cx.notify();
                            })),
                    ),
            )
            .when(!self.showing_trash, |header| {
                header.child(new_space_buttons(cx.entity(), theme))
            })
    }

    /// The Inbox's row, pinned above the list of Spaces, with how many
    /// captures it holds once its document is in memory.
    fn inbox_row(
        &self,
        captures: Option<usize>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let holds = match captures {
            None => String::new(),
            Some(0) => "No captures".to_owned(),
            Some(1) => "1 capture".to_owned(),
            Some(count) => format!("{count} captures"),
        };
        let hover = theme.hover;
        div().px(px(8.)).child(
            div()
                .id("inbox-row")
                .relative()
                .child(probe("inbox-row", 0))
                .flex()
                .items_center()
                .gap(px(12.))
                .h(px(ROW_HEIGHT))
                .w_full()
                .px(px(12.))
                .rounded(px(6.))
                .hover(move |s| s.bg(hover))
                .child(
                    div()
                        .flex_none()
                        .font_family(CAPTION_FONT)
                        .text_size(px(16.))
                        .text_color(theme.muted)
                        .child(GLYPH_INBOX),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .overflow_hidden()
                        .child(div().text_size(px(14.)).child("Inbox"))
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(theme.muted)
                                .child(holds),
                        ),
                )
                .on_click(cx.listener(|page, _, _, cx| {
                    page.edit(cx, |library, now| library.open_space(SpaceId::INBOX, now))
                })),
        )
    }

    fn list(&self, count: usize, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        if count == 0 {
            let empty = if self.showing_trash {
                "The Trash is empty."
            } else {
                "No Spaces yet. Create one above."
            };
            return div()
                .px(px(16.))
                .text_size(px(13.))
                .text_color(theme.muted)
                .child(empty)
                .into_any_element();
        }
        let showing_trash = self.showing_trash;
        uniform_list(
            "spaces",
            count,
            cx.processor(move |page, range: std::ops::Range<usize>, _, cx| {
                let theme = *cx.global::<Theme>();
                let library = page.library.read(cx);
                let spaces: Vec<&Space> = if showing_trash {
                    library.trashed().collect()
                } else {
                    library.active().collect()
                };
                let first = range.start;
                let rows: Vec<(SpaceId, SharedString, Layout)> = spaces
                    .get(range)
                    .unwrap_or_default()
                    .iter()
                    .map(|space| (space.id(), display_title(space), space.layout()))
                    .collect();
                rows.into_iter()
                    .enumerate()
                    .map(|(k, (id, title, layout))| {
                        let row = div()
                            .id(SharedString::from(id.to_string()))
                            .relative()
                            .child(probe("space-row", first + k))
                            .flex()
                            .items_center()
                            .justify_between()
                            .h(px(ROW_HEIGHT))
                            .w_full()
                            .px(px(12.))
                            .rounded(px(6.))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .overflow_hidden()
                                    .child(div().text_size(px(14.)).truncate().child(title))
                                    .child(
                                        div()
                                            .text_size(px(12.))
                                            .text_color(theme.muted)
                                            .child(layout_label(layout)),
                                    ),
                            );
                        let row = if showing_trash {
                            row.child(button("restore", "Restore", &theme).on_click(cx.listener(
                                move |page, _, _, cx| {
                                    page.edit(cx, |library, now| library.restore_space(id, now))
                                },
                            )))
                        } else {
                            let hover = theme.hover;
                            row.hover(move |s| s.bg(hover)).on_click(cx.listener(
                                move |page, _, _, cx| {
                                    page.edit(cx, |library, now| library.open_space(id, now))
                                },
                            ))
                        };
                        div().px(px(8.)).child(row)
                    })
                    .collect()
            }),
        )
        .flex_1()
        .into_any_element()
    }

    fn open_space_panel(&self, space: &Space, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let id = space.id();
        let linked = self.linked_tasks(id, cx);
        let sessions = self.linked_sessions(id, cx);
        let count = linked.len() + sessions.len();
        let open = count > 0 && self.linked_open.contains(&id);
        FocusReport::observe_linked(
            cx,
            LinkedSnapshot {
                space: display_title(space).to_string(),
                count,
                open,
                tasks: if open {
                    linked
                        .iter()
                        .map(|task| (task.title.to_string(), task.done))
                        .collect()
                } else {
                    vec![]
                },
                sessions: if open {
                    sessions
                        .iter()
                        .map(|session| session.line.clone())
                        .collect()
                } else {
                    vec![]
                },
            },
        );
        let body = match (&self.editor, &self.document) {
            (Some(editor), _) => div()
                .flex()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .rounded(px(8.))
                .border_1()
                .border_color(theme.border)
                .bg(theme.surface)
                .child(editor.clone())
                .into_any_element(),
            (None, DocumentState::Failed(failed, reason)) if *failed == id => card(
                "This document can't be opened",
                reason.clone().into(),
                theme,
            ),
            (None, _) => card(
                layout_label(space.layout()),
                "Opening the document.".into(),
                theme,
            ),
        };
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap(px(16.))
            .p(px(24.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(button("back", "\u{2190}", theme).on_click(|_, window, cx| {
                        window.dispatch_action(Navigate(Page::Spaces).boxed_clone(), cx)
                    }))
                    .child(if space.is_inbox() {
                        // Where the title field's text is, in its size.
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .px(px(11.))
                            .py(px(7.))
                            .text_size(px(20.))
                            .line_height(px(28.))
                            .child(probe("inbox-title", 0))
                            .child("Inbox")
                    } else {
                        div().flex_1().min_w_0().child(self.title.clone())
                    })
                    .when(count > 0, |header| {
                        header.child(
                            button("linked", "Linked", theme)
                                .relative()
                                .flex()
                                .gap(px(6.))
                                .when(open, |button| button.bg(theme.selected))
                                .child(div().text_color(theme.muted).child(count.to_string()))
                                .child(probe("space-linked", 0))
                                .on_click(cx.listener(move |page, _, _, cx| {
                                    if !page.linked_open.remove(&id) {
                                        page.linked_open.insert(id);
                                    }
                                    cx.notify();
                                })),
                        )
                    })
                    .when(!space.is_inbox(), |header| {
                        header.child(
                            button("trash-open", "Move to Trash", theme)
                                .relative()
                                .child(probe("space-trash", 0))
                                .on_click(cx.listener(move |page, _, _, cx| {
                                    page.edit(cx, |library, now| library.trash_space(id, now))
                                })),
                        )
                    }),
            )
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(body)
                    .when(open, |row| {
                        // It floats over the document, so opening it never
                        // refits a Pages sheet to a narrower view.
                        row.child(
                            div()
                                .absolute()
                                .top_0()
                                .bottom_0()
                                .right_0()
                                .flex()
                                .flex_col()
                                .p(px(8.))
                                .child(self.linked_panel(id, linked, sessions, theme, cx)),
                        )
                    }),
            )
            .into_any_element()
    }

    /// What the Linked panel lists for a Space: the live tasks that link to
    /// it, oldest first.
    fn linked_tasks(&self, space: SpaceId, cx: &App) -> Vec<LinkedTask> {
        let library = self.library.read(cx);
        library
            .tasks_linking(space)
            .into_iter()
            .map(|task| LinkedTask {
                id: task.id(),
                title: task.display_title().trim().to_owned().into(),
                done: task.is_done(),
                read_only: task
                    .joined_line()
                    .is_some_and(|line| !library.space(line.space()).is_some_and(Space::is_active)),
            })
            .collect()
    }

    /// What the Linked panel lists of a Space's sessions: the ended ones
    /// that link to it, newest first.
    fn linked_sessions(&self, space: SpaceId, cx: &App) -> Vec<LinkedSession> {
        let today = Clock::today(cx);
        let library = self.library.read(cx);
        library
            .sessions_linking(space)
            .into_iter()
            .filter(|session| !session.is_open())
            .map(|session| {
                let at = platform::local_time(session.started_at());
                LinkedSession {
                    line: LinkedSessionLine {
                        when: dates::moment(at.day, at.hour, at.minute, today),
                        focused: minutes(session.worked_ms()),
                        mode: mode_key(session.mode()),
                        task: session
                            .task()
                            .and_then(|id| library.task(id))
                            .map(|task| task.display_title().trim().to_owned()),
                    },
                    mode: mode_label(session.mode()),
                }
            })
            .collect()
    }

    /// The panel over the document's right side: the tasks that link to
    /// the Space, with their boxes, then its sessions.
    fn linked_panel(
        &self,
        space: SpaceId,
        tasks: Vec<LinkedTask>,
        sessions: Vec<LinkedSession>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let hover = theme.hover;
        let heading = |text: &'static str| {
            div()
                .px(px(8.))
                .py(px(4.))
                .text_size(px(12.))
                .text_color(theme.muted)
                .child(text)
        };
        let has_tasks = !tasks.is_empty();
        let has_sessions = !sessions.is_empty();
        let session_rows = sessions.into_iter().enumerate().map(|(k, session)| {
            let line = session.line;
            div()
                .relative()
                .flex()
                .flex_col()
                .px(px(8.))
                .py(px(4.))
                .child(probe("linked-session", k))
                .child(match line.task {
                    Some(title) => div().text_size(px(13.)).truncate().child(title),
                    None => div()
                        .text_size(px(13.))
                        .text_color(theme.muted)
                        .child("No task"),
                })
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(theme.muted)
                        .truncate()
                        .child(format!(
                            "{} \u{b7} {} \u{b7} {}",
                            line.when, line.focused, session.mode
                        )),
                )
        });
        let rows = tasks.into_iter().enumerate().map(|(k, task)| {
            let id = task.id;
            let check = check_box(format!("linked-check-{id}"), task.done, theme)
                .child(probe("linked-check", k))
                .when(task.read_only, |check| check.opacity(0.5))
                .when(!task.read_only, |check| {
                    check.on_click(cx.listener(move |page, _, _, cx| {
                        page.tasks.update(cx, |tasks, cx| tasks.toggle_task(id, cx));
                    }))
                });
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .min_h(px(34.))
                .px(px(8.))
                .rounded(px(6.))
                .child(check)
                .child(
                    div()
                        .id(SharedString::from(format!("linked-task-{id}")))
                        .relative()
                        .flex_1()
                        .min_w_0()
                        .py(px(2.))
                        .text_size(px(13.))
                        .truncate()
                        .hover(move |s| s.underline())
                        .when(task.done, |title| {
                            title.line_through().text_color(theme.muted)
                        })
                        .child(probe("linked-task", k))
                        .child(task.title)
                        .on_click(move |_, window, cx| {
                            window.dispatch_action(ShowTask(id).boxed_clone(), cx)
                        }),
                )
        });
        div()
            .occlude()
            .flex()
            .flex_col()
            .min_h_0()
            .w(px(LINKED_WIDTH))
            .gap(px(2.))
            .p(px(8.))
            .rounded(px(8.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface)
            .shadow_lg()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(8.))
                    .pb(px(6.))
                    .child(div().text_size(px(14.)).child("Linked"))
                    .child(
                        div()
                            .id("linked-close")
                            .relative()
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(24.))
                            .rounded(px(6.))
                            .font_family(CAPTION_FONT)
                            .text_size(px(10.))
                            .text_color(theme.muted)
                            .hover(move |s| s.bg(hover))
                            .child(GLYPH_CLOSE)
                            .child(probe("linked-close", 0))
                            .on_click(cx.listener(move |page, _, _, cx| {
                                page.linked_open.remove(&space);
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .id("linked-rows")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .gap(px(2.))
                    .overflow_y_scroll()
                    .when(has_tasks, |list| list.child(heading("Tasks")))
                    .children(rows)
                    .when(has_sessions, |list| {
                        list.child(heading("Sessions").when(has_tasks, |h| h.pt(px(10.))))
                    })
                    .children(session_rows),
            )
            .into_any_element()
    }
}

/// A session in the Linked panel, as the report prints it, with its mode
/// as the panel shows it.
struct LinkedSession {
    line: LinkedSessionLine,
    mode: &'static str,
}

/// A row of the Linked panel.
struct LinkedTask {
    id: TaskId,
    title: SharedString,
    done: bool,
    /// Joined to a line in a trashed Space, so its box can't change.
    read_only: bool,
}

fn card(label: &'static str, note: SharedString, theme: &Theme) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .flex_1()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .rounded(px(8.))
        .border_1()
        .border_color(theme.border)
        .bg(theme.surface)
        .child(div().text_size(px(18.)).child(label))
        .child(div().text_size(px(13.)).text_color(theme.muted).child(note))
        .into_any_element()
}

/// The two buttons that make a Space, as the Spaces list shows them and
/// Home does while there is no Space.
pub fn new_space_buttons(page: Entity<SpacesPage>, theme: &Theme) -> impl IntoElement {
    let new = |id, label, layout| {
        let page = page.clone();
        button(id, label, theme).on_click(move |_, window, cx| {
            page.update(cx, |page, cx| page.create(layout, window, cx))
        })
    };
    div()
        .flex()
        .gap(px(8.))
        .child(
            new("new-pages", "New Pages Space", Layout::Pages)
                .relative()
                .child(probe("new-pages", 0)),
        )
        .child(new("new-canvas", "New Canvas Space", Layout::Canvas))
}

fn button(id: &'static str, label: &'static str, theme: &Theme) -> Stateful<gpui::Div> {
    let hover = theme.hover;
    div()
        .id(id)
        .flex_none()
        .px(px(12.))
        .py(px(6.))
        .rounded(px(6.))
        .border_1()
        .border_color(theme.border)
        .bg(theme.surface)
        .text_size(px(13.))
        .hover(move |s| s.bg(hover))
        .child(label)
}

fn text_button(id: &'static str, label: String, theme: &Theme) -> Stateful<gpui::Div> {
    let hover = theme.hover;
    div()
        .id(id)
        .px(px(8.))
        .py(px(4.))
        .rounded(px(6.))
        .text_size(px(12.))
        .text_color(theme.muted)
        .hover(move |s| s.bg(hover))
        .child(label)
}

impl Render for SpacesPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.global::<Theme>();
        let library = self.library.read(cx);
        let trashed = library.trashed().count();
        let count = if self.showing_trash {
            trashed
        } else {
            library.active().count()
        };
        let open = library
            .ui()
            .open_space()
            .and_then(|id| library.space(id))
            .cloned();
        if let Some(space) = open {
            return self.open_space_panel(&space, &theme, cx);
        }
        let inbox =
            (!self.showing_trash).then(|| library.document(SpaceId::INBOX).map(Document::captures));
        FocusReport::observe_spaces(
            cx,
            SpacesSnapshot {
                trash: self.showing_trash,
                inbox,
                rows: count,
            },
        );
        div()
            .track_focus(&self.list_focus)
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .pb(px(8.))
            .child(self.list_header(trashed, &theme, cx))
            .children(inbox.map(|captures| self.inbox_row(captures, &theme, cx)))
            .child(self.list(count, &theme, cx))
            .into_any_element()
    }
}
