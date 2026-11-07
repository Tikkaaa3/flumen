use focus_model::{Layout, Space, SpaceId, Timestamp};
use gpui::{
    AnyElement, Context, Entity, Focusable, SharedString, Stateful, Window, div, prelude::*, px,
    uniform_list,
};

use crate::shell::AppLibrary;
use crate::text_field::{Edited, TextField};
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

/// The list of Spaces, the Trash, and the open Space.
pub struct SpacesPage {
    library: Entity<AppLibrary>,
    title: Entity<TextField>,
    /// The Space whose title the field shows. The field is only reset when
    /// the open Space changes, so trimming never fights the typing.
    title_shows: Option<SpaceId>,
    showing_trash: bool,
}

impl SpacesPage {
    pub fn new(library: Entity<AppLibrary>, cx: &mut Context<Self>) -> Self {
        let title = cx.new(|cx| TextField::new("Untitled", cx));
        cx.subscribe(&title, |page, _, Edited(text), cx| {
            if let Some(id) = page.title_shows {
                page.edit(cx, |library| {
                    library.rename_space(id, text, Timestamp::now())
                });
            }
        })
        .detach();
        cx.observe(&library, |page, _, cx| page.sync_title(cx))
            .detach();
        let mut page = SpacesPage {
            library,
            title,
            title_shows: None,
            showing_trash: false,
        };
        page.sync_title(cx);
        page
    }

    fn sync_title(&mut self, cx: &mut Context<Self>) {
        let library = self.library.read(cx);
        let open = library.ui().open_space();
        if open != self.title_shows {
            self.title_shows = open;
            let text = open
                .and_then(|id| library.space(id))
                .and_then(Space::title)
                .map_or(String::new(), |title| title.as_str().to_owned());
            self.title.update(cx, |field, cx| field.set_text(&text, cx));
        }
        cx.notify();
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
                let open = library.ui().open_space();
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
                            row.when(open == Some(id), |row| row.bg(theme.selected))
                                .when(open != Some(id), |row| row.hover(move |s| s.bg(hover)))
                                .on_click(cx.listener(move |page, _, _, cx| {
                                    page.edit(cx, |library| library.open_space(id))
                                }))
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
        let (label, note) = match space.layout() {
            Layout::Pages => ("Pages", "Writing on pages arrives in a later version."),
            Layout::Canvas => ("Canvas", "The infinite canvas arrives in a later version."),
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
                    .child(div().flex_1().min_w_0().child(self.title.clone()))
                    .child(
                        button("trash-open", "Move to Trash", theme).on_click(cx.listener(
                            move |page, _, _, cx| {
                                page.edit(cx, |library| library.trash_space(id, Timestamp::now()))
                            },
                        )),
                    ),
            )
            .child(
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
                    .child(div().text_size(px(13.)).text_color(theme.muted).child(note)),
            )
            .into_any_element()
    }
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
        let detail = match open {
            Some(space) => self.open_space_panel(&space, &theme, cx),
            None => div()
                .flex()
                .flex_1()
                .items_center()
                .justify_center()
                .text_size(px(14.))
                .text_color(theme.muted)
                .child("Open a Space from the list, or create a new one.")
                .into_any_element(),
        };
        div()
            .flex()
            .flex_1()
            .min_w_0()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .w(px(320.))
                    .h_full()
                    .pb(px(8.))
                    .border_r_1()
                    .border_color(theme.border)
                    .child(self.list_header(trashed, &theme, cx))
                    .child(self.list(count, &theme, cx)),
            )
            .child(detail)
    }
}
