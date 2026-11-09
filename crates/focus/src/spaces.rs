use focus_model::{Layout, Page, Space, SpaceId, Timestamp};
use focus_store::{LoadError, Writer};
use gpui::{
    Action, AnyElement, App, Context, Entity, FocusHandle, Focusable, SharedString, Stateful,
    Window, div, prelude::*, px, uniform_list,
};

use crate::editor::DocumentEditor;
use crate::shell::{AppLibrary, Navigate};
use crate::text_field::{Edited, Submitted, TextField};
use crate::theme::Theme;

const ROW_HEIGHT: f32 = 52.;

fn layout_label(layout: Layout) -> &'static str {
    match layout {
        Layout::Pages => "Pages",
        Layout::Canvas => "Canvas",
    }
}

fn display_title(space: &Space) -> SharedString {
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
    list_focus: FocusHandle,
    store: Writer,
    /// The editor of the open Space, or of the last one while the list
    /// shows, so its caret and view survive going back to the list.
    editor: Option<Entity<DocumentEditor>>,
    document: DocumentState,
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
                page.edit(cx, |library| {
                    library.rename_space(id, text, Timestamp::now())
                });
            }
        })
        .detach();
        cx.observe_in(&library, window, |page, _, window, cx| {
            page.sync(window, cx);
        })
        .detach();
        let mut page = SpacesPage {
            library,
            title,
            title_shows: None,
            showing_trash: false,
            list_focus: cx.focus_handle(),
            store,
            editor: None,
            document: DocumentState::Ready,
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

    /// Follows the open Space. Closing it hands focus to the list, so keys
    /// don't stay with an editor that has left the screen, and saves where
    /// a canvas was viewed.
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let open = self.library.read(cx).ui().open_space();
        let changed = open != self.title_shows;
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
        self.sync_editor(changed, window, cx);
        cx.notify();
    }

    /// Keeps `editor` on the open Space, loading its document first when it
    /// isn't in memory. An editor that appears, new or reopened, takes
    /// focus unless the title field has it, as it does right after creating
    /// a Space.
    fn sync_editor(&mut self, opened: bool, window: &mut Window, cx: &mut Context<Self>) {
        let library = self.library.read(cx);
        let Some(id) = library.ui().open_space() else {
            return;
        };
        let Some(layout) = library.space(id).map(Space::layout) else {
            self.editor = None;
            return;
        };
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
            let editor = cx.new(|cx| DocumentEditor::new(self.library.clone(), id, window, cx));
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
        let load = self.store.load_document(id, layout);
        cx.spawn_in(window, async move |page, cx| {
            let result = load.await;
            let _ = page.update(cx, |page, cx| match result {
                Ok(document) => page.library.update(cx, |library, cx| {
                    library.attach_document(document);
                    cx.notify();
                }),
                Err(error) => {
                    let reason = match error {
                        LoadError::Corrupt { reason } => reason,
                        LoadError::Stopped => "the storage thread stopped".into(),
                    };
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

    fn edit(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut AppLibrary)) {
        self.library.update(cx, |library, cx| {
            change(library);
            cx.notify();
        });
    }

    fn create(&mut self, layout: Layout, window: &mut Window, cx: &mut Context<Self>) {
        self.showing_trash = false;
        self.edit(cx, |library| {
            library.create_space(layout, Timestamp::now());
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
                        text_button("trash-toggle", toggle, theme).on_click(cx.listener(
                            |page, _, _, cx| {
                                page.showing_trash = !page.showing_trash;
                                cx.notify();
                            },
                        )),
                    ),
            )
            .when(!self.showing_trash, |header| {
                header.child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(
                            button("new-pages", "New Pages Space", theme).on_click(cx.listener(
                                |page, _, window, cx| page.create(Layout::Pages, window, cx),
                            )),
                        )
                        .child(button("new-canvas", "New Canvas Space", theme).on_click(
                            cx.listener(|page, _, window, cx| {
                                page.create(Layout::Canvas, window, cx)
                            }),
                        )),
                )
            })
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
                let rows: Vec<(SpaceId, SharedString, Layout)> = spaces
                    .get(range)
                    .unwrap_or_default()
                    .iter()
                    .map(|space| (space.id(), display_title(space), space.layout()))
                    .collect();
                rows.into_iter()
                    .map(|(id, title, layout)| {
                        let row = div()
                            .id(SharedString::from(id.to_string()))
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
                                    page.edit(cx, |library| {
                                        library.restore_space(id, Timestamp::now())
                                    })
                                },
                            )))
                        } else {
                            let hover = theme.hover;
                            row.hover(move |s| s.bg(hover)).on_click(cx.listener(
                                move |page, _, _, cx| {
                                    page.edit(cx, |library| library.open_space(id))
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
        let body = match (&self.editor, &self.document) {
            (Some(editor), _) => div()
                .flex()
                .flex_1()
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
                    .child(div().flex_1().min_w_0().child(self.title.clone()))
                    .child(
                        button("trash-open", "Move to Trash", theme).on_click(cx.listener(
                            move |page, _, _, cx| {
                                page.edit(cx, |library| library.trash_space(id, Timestamp::now()))
                            },
                        )),
                    ),
            )
            .child(body)
            .into_any_element()
    }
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
        div()
            .track_focus(&self.list_focus)
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .pb(px(8.))
            .child(self.list_header(trashed, &theme, cx))
            .child(self.list(count, &theme, cx))
            .into_any_element()
    }
}
