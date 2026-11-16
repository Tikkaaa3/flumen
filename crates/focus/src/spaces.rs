use std::collections::{BTreeSet, HashMap, HashSet};
use std::rc::Rc;

use focus_model::{
    BlockId, Document, Layout, Page, Space, SpaceFilter, SpaceId, SpacesView, TagId, TaskId,
    Timestamp,
};
use focus_store::Writer;
use gpui::{
    Action, AnyElement, App, Context, Entity, FocusHandle, Focusable, Role, ScrollStrategy,
    SharedString, Stateful, UniformListScrollHandle, Window, div, prelude::*, px, uniform_list,
};

use crate::clock::Clock;
use crate::editor::{DocumentEditor, MoveCapture, TOOLBAR_HEIGHT};
use crate::focus_page::{minutes, mode_label};
use crate::keys::{self, FocusNext, FocusPrev};
use crate::loads::{self, LoadQueue};
use crate::platform::{
    self, CAPTION_FONT, GLYPH_CLOSE, GLYPH_INBOX, GLYPH_STAR, GLYPH_STAR_FILLED, PathAnswer,
};
use crate::replay::probe;
use crate::report::{
    FocusReport, LinkedSessionLine, LinkedSnapshot, SpaceRowLine, SpaceTagsSnapshot, SpacesSnapshot,
};
use crate::search;
use crate::shell::{AppLibrary, Navigate, ShowTask};
use crate::tasks::dates;
use crate::tasks::{TasksPage, check_box};
use crate::text_field::{Edited, Submitted, TextField};
use crate::theme::Theme;
use crate::ticker::mode_key;

mod export;
mod review;
mod row_menu;
mod tags;

use tags::{Carried, Control, Controls, Dismiss, PickerFrom, Popover};

pub fn bind_keys(cx: &mut App) {
    tags::bind_keys(cx);
    review::bind_keys(cx);
}

const ROW_HEIGHT: f32 = 52.;
/// The back button's width, which the tag row is indented by.
const BACK_WIDTH: f32 = 40.;
/// The most tag chips a row of the list shows before "+n".
const ROW_CHIPS: usize = 3;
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
    /// Where the caret goes once this Space's editor is open.
    landing: Option<(SpaceId, Landing)>,
    /// The open Space's card review, while its overlay shows.
    reviewing: Option<review::Reviewing>,
    review_focus: FocusHandle,
    /// The list's tab and picked tags, for the session.
    filter: SpaceFilter,
    popover: Option<Popover>,
    /// The rows the list drew in its last frame. A row's popover and its
    /// `...` keep the keys only while their row draws.
    drawn: Vec<SpaceId>,
    /// One tab stop per row, so a walk off the drawn rows can give the
    /// keys to a row that draws once the list scrolls to it.
    row_keys: HashMap<SpaceId, FocusHandle>,
    /// What had the keys when the last frame was built, so the list
    /// scrolls to a row only as the keys move into it.
    focused: Option<FocusHandle>,
    list_scroll: UniformListScrollHandle,
    /// Whether the last press on `+ Tag` or `...` came while its popover
    /// was open. That press closed it, so its click must not open it again.
    pressed_open: bool,
    /// What the line under the filter row says.
    notice: Option<Notice>,
    /// What a replayed export step answers the save picker with.
    answered_export: Option<PathAnswer>,
    /// Whether an export is loading or writing. Two at once would remove
    /// each other's temporary files.
    exporting: bool,
    controls: Controls,
}

/// The line under the filter row. A brief one goes when the page or the open
/// Space changes. An export's says where a file went, or why it didn't, so it
/// stays until it is dismissed or replaced.
enum Notice {
    Brief(String),
    Export(String),
}

impl Notice {
    fn text(&self) -> &str {
        match self {
            Notice::Brief(text) | Notice::Export(text) => text,
        }
    }
}

/// Where the caret goes in a Space opened to show something in it.
pub enum Landing {
    /// The end of a tracked line, as `OpenLine` asks.
    LineEnd(BlockId),
    /// The first word of `block` that a word of `query` begins, as a search
    /// hit asks, or the block's start when none does.
    Match { block: BlockId, query: String },
    /// Where the editor already has it, as opening the Space from the list
    /// leaves it.
    Open,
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
        let title = cx.new(|cx| TextField::new("Untitled", cx).named("Space name"));
        cx.subscribe_in(&title, window, |page, _, _: &Submitted, window, cx| {
            if let Some(home) = page.keys_home(cx) {
                window.focus(&home, cx);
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
            landing: None,
            reviewing: None,
            review_focus: cx.focus_handle(),
            filter: SpaceFilter::default(),
            popover: None,
            drawn: Vec::new(),
            row_keys: HashMap::new(),
            focused: None,
            list_scroll: UniformListScrollHandle::new(),
            pressed_open: false,
            notice: None,
            answered_export: None,
            exporting: false,
            controls: Controls::default(),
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

    /// Where the keys go back to when the header lets them go: the review
    /// while one is open, else the open Space's editor.
    fn keys_home(&self, cx: &App) -> Option<FocusHandle> {
        match self.reviewing {
            Some(_) => Some(self.review_focus.clone()),
            None => self.open_editor(cx).map(|editor| editor.focus_handle(cx)),
        }
    }

    /// Where the keys go when the control that had them leaves the screen:
    /// the list, or in an open Space where the header sends them.
    pub fn keys_fallback(&self, cx: &App) -> Option<FocusHandle> {
        match self.library.read(cx).ui().open_space() {
            Some(_) => self.keys_home(cx),
            None => Some(self.list_focus.clone()),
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
        if changed || !shown {
            self.popover = None;
            if let Some(Notice::Brief(_)) = self.notice {
                self.notice = None;
            }
            self.reviewing = None;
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
        if arrived && open.is_none() {
            window.focus(&self.list_focus, cx);
        }
        self.sync_editor(changed || arrived, window, cx);
        self.place_landing(window, cx);
        cx.notify();
    }

    /// Opens `space` on this page and, once its editor is open, puts the
    /// caret where `landing` says and gives the editor the keys. A document
    /// not in memory loads first, as opening the Space loads it.
    pub fn open_at(&mut self, space: SpaceId, landing: Landing, cx: &mut Context<Self>) {
        self.landing = Some((space, landing));
        self.reviewing = None;
        self.edit(cx, |library, now| library.open_space(space, now));
    }

    fn place_landing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((space, _)) = &self.landing else {
            return;
        };
        if self.library.read(cx).ui().open_space() != Some(*space) {
            self.landing = None;
            return;
        }
        let Some(editor) = self.open_editor(cx) else {
            return;
        };
        let Some((space, landing)) = self.landing.take() else {
            return;
        };
        match landing {
            Landing::LineEnd(block) => {
                editor.update(cx, |editor, cx| editor.caret_at_line_end(block, window, cx))
            }
            Landing::Match { block, query } => {
                let offset = self
                    .library
                    .read(cx)
                    .document(space)
                    .and_then(|document| document.block(block))
                    .and_then(|block| search::first_match(block.text(), &query))
                    .unwrap_or(0);
                editor.update(cx, |editor, cx| editor.jump_to(block, offset, window, cx))
            }
            Landing::Open => {}
        }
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
        &mut self,
        trashed: usize,
        carried: &Carried,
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
                            .on_click(cx.listener(|page, _, window, cx| {
                                window.focus(&page.list_focus, cx);
                                page.showing_trash = !page.showing_trash;
                                page.popover = None;
                                page.notice = None;
                                cx.notify();
                            })),
                    ),
            )
            .when(!self.showing_trash, |header| {
                header
                    .child(new_space_buttons(cx.entity(), theme))
                    .child(self.filter_row(carried, theme, cx))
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
            self.row_stop(
                keys::tab_stop(
                    div().id("inbox-row"),
                    Role::ListItem,
                    format!("Inbox, {holds}"),
                    theme,
                ),
                cx,
            )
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

    /// What the list says when it lists nothing: why its tab is empty, or
    /// when the tab has Spaces, that none carries every picked tag.
    fn empty_text(&self, library: &AppLibrary, now: Timestamp) -> &'static str {
        let tab = SpaceFilter {
            view: self.filter.view,
            tags: Default::default(),
        };
        if self.showing_trash {
            "The Trash is empty."
        } else if library.active().next().is_none() {
            "No Spaces yet. Create one above."
        } else if !library.spaces(&tab, now).is_empty() {
            "No Spaces here carry every picked tag."
        } else if self.filter.view == SpacesView::Favorites {
            "No favorites yet. Star a Space to add it here."
        } else {
            "No Spaces used in the last 14 days."
        }
    }

    /// The listed Spaces, `ids`, of which it only reads the rows in view.
    fn list(
        &self,
        ids: Rc<[SpaceId]>,
        empty: Option<&'static str>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let Some(empty) = empty {
            let clear = (!self.showing_trash && !self.filter.tags.is_empty()).then(|| {
                text_button("filter-clear", "Clear the picked tags".to_owned(), theme)
                    .relative()
                    .child(probe("filter-clear", 0))
                    .on_click(cx.listener(|page, _, window, cx| {
                        page.filter.tags.clear();
                        window.focus(&page.list_focus, cx);
                        cx.notify();
                    }))
            });
            return div()
                .flex()
                .items_center()
                .gap(px(8.))
                .px(px(16.))
                .py(px(8.))
                .text_size(px(13.))
                .text_color(theme.muted)
                .child(
                    div()
                        .relative()
                        .child(probe("spaces-empty", 0))
                        .child(empty),
                )
                .children(clear)
                .into_any_element();
        }
        let showing_trash = self.showing_trash;
        uniform_list(
            "spaces",
            ids.len(),
            cx.processor(move |page, range: std::ops::Range<usize>, window, cx| {
                let theme = *cx.global::<Theme>();
                let first = range.start;
                let shown = ids.get(range).unwrap_or_default();
                // GPUI asks for the first row to measure it before it asks
                // for the rows in view, so the frame's last call says
                // which rows drew.
                page.drawn = shown.to_vec();
                let library = page.library.read(cx);
                let rows: Vec<RowData> = shown
                    .iter()
                    .filter_map(|id| library.space(*id))
                    .map(|space| RowData::read(space, library, &page.filter.tags))
                    .collect();
                rows.into_iter()
                    .enumerate()
                    .map(|(k, row)| page.row(first + k, row, showing_trash, &theme, window, cx))
                    .collect()
            }),
        )
        .track_scroll(&self.list_scroll)
        .key_context(keys::ITEMS)
        .flex_1()
        .into_any_element()
    }

    fn row(
        &mut self,
        ix: usize,
        row: RowData,
        showing_trash: bool,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = row.id;
        let hover = theme.hover;
        let shown = row.tags.len().min(ROW_CHIPS);
        let more = row.tags.len() - shown;
        let chips = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.))
            .children(row.tags.into_iter().take(ROW_CHIPS).map(|name| {
                div()
                    .flex_none()
                    .max_w(px(120.))
                    .h(px(20.))
                    .px(px(8.))
                    .rounded(px(10.))
                    .border_1()
                    .border_color(theme.border)
                    .text_size(px(11.))
                    .line_height(px(18.))
                    .text_color(theme.muted)
                    .truncate()
                    .child(name)
            }))
            .when(more > 0, |chips| {
                chips.child(
                    div()
                        .text_size(px(11.))
                        .text_color(theme.muted)
                        .child(format!("+{more}")),
                )
            });
        let star = row.star;
        let row_star = div()
            .id(SharedString::from(format!("star-{id}")))
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(28.))
            .rounded(px(14.))
            .font_family(CAPTION_FONT)
            .text_size(px(14.))
            .text_color(if star { theme.accent } else { theme.muted })
            .when(star || !showing_trash, |s| {
                s.child(if star { GLYPH_STAR_FILLED } else { GLYPH_STAR })
            });
        let row_star = if showing_trash {
            row_star.into_any_element()
        } else {
            row_star
                .hover(move |s| s.bg(hover))
                .child(probe("row-star", ix))
                .on_click(cx.listener(move |page, _, _, cx| {
                    cx.stop_propagation();
                    page.edit(cx, |library, _| {
                        let _ = library.set_favorite(id, !star);
                    })
                }))
                .into_any_element()
        };
        let renaming = self.row_rename_field(id);
        let name = format!("{}, {}", row.title, layout_label(row.layout));
        let title = match renaming.clone() {
            Some(field) => self.row_rename(field, cx),
            None => div()
                .relative()
                .text_size(px(14.))
                .truncate()
                .child(row.title)
                .child(probe("row-title", ix))
                .into_any_element(),
        };
        let keys = self.row_keys(id, cx);
        let line = self
            .row_stop(
                keys::tab_stop(
                    div().id(SharedString::from(id.to_string())),
                    Role::ListItem,
                    name,
                    theme,
                )
                .track_focus(&keys),
                cx,
            )
            .group(row_menu::ROW_GROUP)
            .relative()
            .child(probe("space-row", ix))
            .flex()
            .items_center()
            .gap(px(12.))
            .h(px(ROW_HEIGHT))
            .w_full()
            .px(px(12.))
            .rounded(px(6.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .child(title)
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(theme.muted)
                            .child(layout_label(row.layout)),
                    ),
            )
            .child(chips)
            .child(row_star);
        let line = if showing_trash {
            line.child(button("restore", "Restore", theme).on_click(cx.listener(
                move |page, _, _, cx| page.edit(cx, |library, now| library.restore_space(id, now)),
            )))
        } else {
            line.hover(move |s| s.bg(hover))
                .child(self.row_more(ix, id, star, theme, window, cx))
                .on_mouse_down(
                    gpui::MouseButton::Right,
                    cx.listener(move |page, _, window, cx| {
                        // Or the press would take the keys from the menu.
                        window.prevent_default();
                        page.open_row_menu(id, window, cx)
                    }),
                )
                .when(renaming.is_none(), |line| {
                    line.on_click(cx.listener(move |page, _, _, cx| {
                        page.edit(cx, |library, now| library.open_space(id, now))
                    }))
                })
        };
        div().px(px(8.)).child(line).into_any_element()
    }

    fn open_space_panel(
        &mut self,
        space: &Space,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = space.id();
        self.observe_space_tags(space, window, cx);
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
        let taggable = !space.is_inbox();
        let star = taggable.then(|| self.star(space, theme, cx));
        let review = self.review_button(id, display_title(space).to_string(), theme, cx);
        let overlay = self.review_overlay(theme, cx);
        let tag_row = taggable.then(|| {
            div()
                .pl(px(BACK_WIDTH + 12.))
                .child(self.tag_row(space, theme, cx))
        });
        let header = div()
            .key_context(tags::CONTROLS)
            .on_action(cx.listener(|page, _: &FocusNext, window, cx| page.walk(true, window, cx)))
            .on_action(cx.listener(|page, _: &FocusPrev, window, cx| page.walk(false, window, cx)))
            .on_action(cx.listener(|page, _: &Dismiss, window, cx| page.dismiss(window, cx)))
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        button("back", "\u{2190}", theme)
                            .aria_label("Back to the list")
                            .w(px(BACK_WIDTH))
                            .flex()
                            .justify_center()
                            .on_click(|_, window, cx| {
                                window.dispatch_action(Navigate(Page::Spaces).boxed_clone(), cx)
                            }),
                    )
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
                    .children(star)
                    .children(review)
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
            .children(tag_row);
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap(px(16.))
            .p(px(24.))
            .child(header)
            .child(
                div()
                    .key_context(tags::BODY)
                    .on_action(
                        cx.listener(|page, _: &FocusPrev, window, cx| page.walk(false, window, cx)),
                    )
                    .relative()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(body)
                    .when(open, |row| {
                        // It floats over the document, so opening it never
                        // refits a Pages sheet to a narrower view, and
                        // starts below the editor's toolbar, which stays
                        // whole.
                        row.child(
                            div()
                                .absolute()
                                .top(TOOLBAR_HEIGHT)
                                .bottom_0()
                                .right_0()
                                .flex()
                                .flex_col()
                                .p(px(8.))
                                .child(self.linked_panel(id, linked, sessions, theme, cx)),
                        )
                    })
                    .children(overlay),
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
            let check = keys::keep_keys_on_click(check_box(
                format!("linked-check-{id}"),
                task.title.clone(),
                task.done,
                theme,
            ))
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
                    keys::keep_keys_on_click(keys::tab_stop(
                        div().id(SharedString::from(format!("linked-task-{id}"))),
                        Role::Link,
                        task.title.clone(),
                        theme,
                    ))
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
                        keys::keep_keys_on_click(keys::tab_stop(
                            div().id("linked-close"),
                            Role::Button,
                            "Close Linked",
                            theme,
                        ))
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
        .child(
            new("new-canvas", "New Canvas Space", Layout::Canvas)
                .relative()
                .child(probe("new-canvas", 0)),
        )
}

fn button(id: &'static str, label: impl Into<SharedString>, theme: &Theme) -> Stateful<gpui::Div> {
    let hover = theme.hover;
    let label = label.into();
    keys::keep_keys_on_click(keys::tab_stop(
        div().id(id),
        Role::Button,
        label.clone(),
        theme,
    ))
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
    keys::keep_keys_on_click(keys::tab_stop(
        div().id(id),
        Role::Button,
        label.clone(),
        theme,
    ))
    .px(px(8.))
    .py(px(4.))
    .rounded(px(6.))
    .text_size(px(12.))
    .text_color(theme.muted)
    .hover(move |s| s.bg(hover))
    .child(label)
}

/// A row of the list, read from its Space.
struct RowData {
    id: SpaceId,
    title: SharedString,
    layout: Layout,
    star: bool,
    tags: Vec<SharedString>,
}

impl RowData {
    /// With the `picked` tags first, so a row that matches a filter shows
    /// why before its "+n".
    fn read(space: &Space, library: &AppLibrary, picked: &BTreeSet<TagId>) -> RowData {
        RowData {
            id: space.id(),
            title: display_title(space),
            layout: space.layout(),
            star: space.is_favorite(),
            tags: tags::tag_names(library, space, picked)
                .into_iter()
                .map(|(_, name)| name)
                .collect(),
        }
    }
}

/// The Spaces the list shows: the Trash's, or the active ones `filter`
/// keeps.
fn listed(
    trash: bool,
    filter: &SpaceFilter,
    library: &AppLibrary,
    now: Timestamp,
) -> Rc<[SpaceId]> {
    if trash {
        library.trashed().map(Space::id).collect()
    } else {
        library
            .spaces(filter, now)
            .into_iter()
            .map(Space::id)
            .collect()
    }
}

impl SpacesPage {
    /// A list row, which the keys reach. A press on it that no control in
    /// it took gives the keys to the list, as it did before rows were tab
    /// stops.
    fn row_stop(&self, row: Stateful<gpui::Div>, cx: &mut Context<Self>) -> Stateful<gpui::Div> {
        row.on_mouse_down(
            gpui::MouseButton::Left,
            cx.listener(|page, _, window, cx| {
                if !window.default_prevented() {
                    window.prevent_default();
                    window.focus(&page.list_focus, cx);
                }
            }),
        )
    }

    fn row_keys(&mut self, id: SpaceId, cx: &mut App) -> FocusHandle {
        self.row_keys
            .entry(id)
            .or_insert_with(|| cx.focus_handle().tab_stop(true))
            .clone()
    }

    fn row_has_keys(&self, id: SpaceId, window: &Window, cx: &App) -> bool {
        self.row_keys
            .get(&id)
            .is_some_and(|keys| keys.contains_focused(window, cx))
    }

    /// Moves the keys to the page's next or previous control. While the
    /// tag picker is open its field keeps them, as the picker's arrows
    /// need it to. The list draws only the rows in view, so a walk off the
    /// last drawn row, or the first, scrolls on to the row past it.
    fn walk(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.popover, Some(Popover::Picker { .. })) {
            return;
        }
        let edge = match forward {
            true => self.drawn.last(),
            false => self.drawn.first(),
        }
        .copied()
        .filter(|id| self.popover.is_none() && self.row_has_keys(*id, window, cx));
        if forward {
            window.focus_next(cx);
        } else {
            window.focus_prev(cx);
        }
        let Some(edge) = edge else {
            return;
        };
        if self
            .drawn
            .iter()
            .any(|id| self.row_has_keys(*id, window, cx))
        {
            return;
        }
        let ids = listed(
            self.showing_trash,
            &self.filter,
            self.library.read(cx),
            Clock::now(cx),
        );
        let Some(ix) = ids.iter().position(|id| *id == edge).and_then(|ix| {
            if forward {
                ix.checked_add(1)
            } else {
                ix.checked_sub(1)
            }
        }) else {
            return;
        };
        let Some(&id) = ids.get(ix) else {
            return;
        };
        // Back into a row is onto its last control, its `...`.
        let keys = match forward || self.showing_trash {
            true => self.row_keys(id, cx),
            false => self.controls.handle(Control::RowMore(id), cx),
        };
        self.list_scroll.scroll_to_item(ix, ScrollStrategy::Nearest);
        window.focus(&keys, cx);
    }

    fn observe_space_tags(&self, space: &Space, window: &Window, cx: &mut Context<Self>) {
        if !cx.has_global::<FocusReport>() {
            return;
        }
        let library = self.library.read(cx);
        let picker = match &self.popover {
            Some(Popover::Picker {
                picker,
                from: PickerFrom::AddTag { .. },
                ..
            }) => Some(picker.read(cx)),
            _ => None,
        };
        let focus = if picker.is_some_and(|picker| picker.is_focused(window, cx)) {
            "picker".to_owned()
        } else if self.title.focus_handle(cx).is_focused(window) {
            "title".to_owned()
        } else if self
            .editor
            .as_ref()
            .is_some_and(|editor| editor.focus_handle(cx).is_focused(window))
        {
            "editor".to_owned()
        } else {
            self.controls
                .focus_name(window, library)
                .unwrap_or("-".to_owned())
        };
        let snapshot = SpaceTagsSnapshot {
            space: display_title(space).to_string(),
            row: !space.is_inbox(),
            star: space.is_favorite(),
            tags: tags::tag_names(library, space, &BTreeSet::new())
                .into_iter()
                .map(|(_, name)| name.to_string())
                .collect(),
            picker: picker.map(|picker| {
                (
                    picker.query(cx).to_owned(),
                    picker
                        .listed(cx)
                        .rows
                        .into_iter()
                        .map(|row| (row.title.to_string(), row.checked))
                        .collect(),
                )
            }),
            focus,
        };
        FocusReport::observe_space_tags(cx, snapshot);
    }
}

impl Render for SpacesPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.global::<Theme>();
        let library = self.library.read(cx);
        self.controls.forget_gone(library);
        if self
            .popover
            .as_ref()
            .and_then(Popover::chip)
            .is_some_and(|tag| library.tag(tag).is_none())
        {
            self.popover = None;
        }
        let trashed = library.trashed().count();
        let open = library
            .ui()
            .open_space()
            .and_then(|id| library.space(id))
            .cloned();
        if let Some(space) = open {
            return self.open_space_panel(&space, &theme, window, cx);
        }
        let now = Clock::now(cx);
        let carried = Carried::count(library);
        // A tag no active Space carries has no chip to unpick it by.
        self.filter.tags.retain(|tag| carried.on_active(*tag));
        let ids = listed(self.showing_trash, &self.filter, library, now);
        let drawn = &self.drawn;
        self.row_keys
            .retain(|id, keys| drawn.contains(id) || keys.is_focused(window));
        let focused = window.focused(cx);
        if focused != self.focused {
            self.focused = focused;
            let keys_in = self
                .row_keys
                .iter()
                .find(|(_, keys)| keys.contains_focused(window, cx))
                .and_then(|(id, _)| ids.iter().position(|row| row == id));
            if let Some(ix) = keys_in {
                self.list_scroll.scroll_to_item(ix, ScrollStrategy::Nearest);
            }
        }
        let empty = ids.is_empty().then(|| self.empty_text(library, now));
        let inbox =
            (!self.showing_trash).then(|| library.document(SpaceId::INBOX).map(Document::captures));
        self.drawn.clear();
        if self.popover.as_ref().and_then(Popover::row).is_some()
            || matches!(self.controls.focused(window), Some(Control::RowMore(_)))
        {
            cx.defer_in(window, Self::leave_undrawn_row);
        }
        self.observe_list(&ids, empty, inbox, &carried, window, cx);
        div()
            .id("spaces-list")
            .role(Role::List)
            .aria_label(if self.showing_trash {
                "Trash"
            } else {
                "Spaces"
            })
            .track_focus(&self.list_focus)
            .relative()
            .when(self.list_focus.is_focused(window), |page| {
                page.child(probe("spaces-list-keys", 0))
            })
            .key_context(tags::CONTROLS)
            .on_action(cx.listener(|page, _: &FocusNext, window, cx| page.walk(true, window, cx)))
            .on_action(cx.listener(|page, _: &FocusPrev, window, cx| page.walk(false, window, cx)))
            .on_action(cx.listener(|page, _: &Dismiss, window, cx| page.dismiss(window, cx)))
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .pb(px(8.))
            .child(self.list_header(trashed, &carried, &theme, cx))
            .children(inbox.map(|captures| self.inbox_row(captures, &theme, cx)))
            .child(self.list(ids, empty, &theme, cx))
            .into_any_element()
    }
}

impl SpacesPage {
    /// Tells `--report-focus` what the list shows, every row of it.
    fn observe_list(
        &self,
        ids: &[SpaceId],
        empty: Option<&'static str>,
        inbox: Option<Option<usize>>,
        carried: &Carried,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if !cx.has_global::<FocusReport>() {
            return;
        }
        let library = self.library.read(cx);
        let popover = self.popover.as_ref();
        let picker = popover
            .and_then(Popover::row_picker)
            .map(|picker| picker.read(cx));
        let focus = if self.list_focus.is_focused(window) {
            "list".to_owned()
        } else if popover
            .and_then(Popover::field)
            .is_some_and(|field| field.focus_handle(cx).is_focused(window))
        {
            "rename".to_owned()
        } else if picker.is_some_and(|picker| picker.is_focused(window, cx)) {
            "picker".to_owned()
        } else {
            self.controls
                .focus_name(window, library)
                .unwrap_or("-".to_owned())
        };
        let snapshot = SpacesSnapshot {
            trash: self.showing_trash,
            trashed: library.trashed().count(),
            inbox,
            tab: (!self.showing_trash).then(|| tags::tab_key(self.filter.view)),
            tags: if self.showing_trash {
                vec![]
            } else {
                self.chip_tags(library, carried)
                    .map(|tag| {
                        (
                            tag.name().as_str().to_owned(),
                            self.filter.tags.contains(&tag.id()),
                        )
                    })
                    .collect()
            },
            rows: ids
                .iter()
                .filter_map(|id| library.space(*id))
                .map(|space| {
                    let row = RowData::read(space, library, &self.filter.tags);
                    SpaceRowLine {
                        title: row.title.to_string(),
                        star: row.star,
                        tags: row.tags.iter().map(ToString::to_string).collect(),
                    }
                })
                .collect(),
            empty,
            popover: popover.map_or("-".to_owned(), |popover| popover.line(library, carried)),
            picker: picker.map(|picker| {
                (
                    picker.query(cx).to_owned(),
                    picker
                        .listed(cx)
                        .rows
                        .into_iter()
                        .map(|row| (row.title.to_string(), row.checked))
                        .collect(),
                )
            }),
            notice: self
                .notice
                .as_ref()
                .map_or_else(String::new, |notice| notice.text().to_owned()),
            focus,
        };
        FocusReport::observe_spaces(cx, snapshot);
    }
}
