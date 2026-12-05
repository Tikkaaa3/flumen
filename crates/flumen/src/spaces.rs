//! The notes bar beside the content, with its search, sort, filter, and
//! `+`, and the open note's pane: its editor, with what floats over it. A
//! note page's name heads its first sheet over one quiet row of its tags and
//! details, the `...` menu sits in the pane's top-right corner beside Study
//! and Linked, and the Linked panel opens under them.
//!
//! The code keeps the 1.0 names: a note is a Space, a note space is the
//! Canvas layout, and a note page is the Pages layout.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::rc::Rc;

use flumen_model::{
    BlockId, Layout, Lifecycle, NoteFilter, NoteSort, Page, Space, SpaceId, TRASH_RETENTION_DAYS,
    TagColor, TagId, TagMatch, TaskId, Timestamp,
};
use flumen_store::Writer;
use gpui::{
    Action, Anchor, AnyElement, App, ClickEvent, Context, DragMoveEvent, Entity, FocusHandle,
    Focusable, Role, ScrollStrategy, SharedString, Stateful, UniformListScrollHandle, Window, div,
    prelude::*, px, uniform_list,
};

use crate::clock::Clock;
use crate::editor::DocumentEditor;
use crate::focus_page::{minutes, mode_label};
use crate::keys::{self, FocusNext, FocusPrev};
use crate::picker::{Dismissed, PickKey, PickRow, Picked, Picker, popup_frame};
use crate::platform::{
    self, CAPTION_FONT, GLYPH_ADD, GLYPH_CLOSE, GLYPH_LINK, GLYPH_STAR, GLYPH_STAR_FILLED,
    PathAnswer,
};
use crate::replay::probe;
use crate::report::{
    FocusReport, LinkedSessionLine, LinkedSnapshot, SpaceRowLine, SpaceTagsSnapshot, SpacesSnapshot,
};
use crate::search;
use crate::shell::{AppLibrary, ShowTask};
use crate::tabs::Workspace;
use crate::tasks::dates;
use crate::tasks::{TasksPage, check_box_pop};
use crate::text_field::{Cancelled, Edited, Submitted, TextField};
use crate::theme::Theme;
use crate::ticker::{mode_key, task_titles};

mod ai_share;
mod bar_pick;
mod bar_tree;
mod details;
mod export;
mod filter_strip;
mod review;
mod review_card;
mod row_menu;
pub(crate) mod saved;
mod tags;
mod text_hits;
mod trash_folders;
pub(crate) mod tree;

pub use saved::SavedFilter;

pub use review::ReviewMode;
// For the keys sheet, which names their keys.
pub use bar_pick::{TogglePick, TrashPicked};
pub use details::ShowDetails;
pub use review::{CloseReview, UndoGrade};
pub use row_menu::{NoteItem, NoteMenu};
use tags::{Carried, Control, Controls, Dismiss, PickerFrom, Popover};
pub use tags::{DeleteTag, RenameTag};

gpui::actions!(spaces, [RenameNote]);

pub fn bind_keys(cx: &mut impl crate::keys::Bind) {
    tags::bind_keys(cx);
    details::bind_keys(cx);
    review::bind_keys(cx);
    bar_pick::bind_keys(cx);
    // `F2`, a double-click on the tab, a click on a note page's name, and
    // the `...` menu's Rename all turn the name into the rename field.
    // Not on the Tasks page or a tag chip, whose F2 renames what they hold,
    // nor in a text field, such as the search, a PDF's find, or a row's
    // rename, where F2 does nothing.
    cx.bind_keys([gpui::KeyBinding::new(
        "f2",
        RenameNote,
        Some("!Tasks && !FilterChip && !TextField && !PdfFind && !Review"),
    )]);
}

/// The pane's top-right corner: the `...`, and Study, Linked, and the
/// session's timer to its left.
const CORNER_TOP: f32 = 12.;
const MORE_RIGHT: f32 = 10.;
const CHIPS_RIGHT: f32 = 48.;
/// The heading's text size on a note page's first sheet, at 100%.
const HEADING_SIZE: f32 = 24.;
/// The head row under a note's name, whose hover shows its quiet controls.
const HEAD_ROW_GROUP: &str = "note-head-row";
/// A tag's `×` in the head row, no bigger than the dot it stands in for.
const UNTAG_SIZE: f32 = 7.;

/// The scale a note's head row draws its tags and details line at, for
/// a page at `zoom`: the page's own, as the note's name takes it, so at
/// every zoom the row fills the room the first sheet keeps for it, which
/// grows with the page.
fn head_scale(zoom: f32) -> f32 {
    zoom
}

/// The notes bar's width until its edge is dragged.
pub const BAR_WIDTH: f32 = 296.;
/// The notes bar's right edge, which drags to set its width.
const BAR_EDGE: f32 = 6.;

/// The bar's edge, while it is dragged.
struct BarDrag;

/// What the pointer carries while the bar's edge is dragged: nothing.
struct EdgeGhost;

impl Render for EdgeGhost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}
const ROW_HEIGHT: f32 = 50.;
/// Each row in the Trash view shows title, deletion time, and Restore/Delete.
const TRASH_ROW_HEIGHT: f32 = 28.;
/// A Trash row under the pointer, which shows its Restore and Delete.
const TRASH_ROW: &str = "trash-row";
/// The most tag chips a 2-line row of the bar shows before "+n".
const ROW_CHIPS: usize = 4;
const LINKED_WIDTH: f32 = 280.;
/// The glyphs of the bar's top row.
const GLYPH_SEARCH: &str = "\u{E721}";
const GLYPH_FILTER: &str = "\u{E71C}";
const GLYPH_TRASH: &str = "\u{E74D}";
const GLYPH_STUDY: &str = "\u{E7BE}";
const GLYPH_RESTORE: &str = "\u{E7A7}";
/// How long a brief notice stays.
const BRIEF_FOR: std::time::Duration = std::time::Duration::from_secs(6);
/// How far the notice card sits from the window's right and bottom edges.
const TOAST_MARGIN: (f32, f32) = (24., 32.);
/// A note page's and a note space's icons.
const GLYPH_PAGE: &str = "\u{E8A5}";
/// Tiles, the same canvas glyph search uses.
const GLYPH_CANVAS: &str = "\u{ECA5}";

/// A note's kind as the bar and the pickers say it.
pub fn layout_label(layout: Layout) -> &'static str {
    match layout {
        Layout::Pages => "Note page",
        Layout::Canvas => "Note space",
        Layout::Pdf => "PDF",
    }
}

pub fn layout_glyph(layout: Layout) -> &'static str {
    match layout {
        Layout::Pages => GLYPH_PAGE,
        Layout::Canvas => GLYPH_CANVAS,
        Layout::Pdf => crate::pdf::GLYPH_PDF,
    }
}

/// How wide the rename field is for `name`: its text at the field's size
/// with the field's padding, border, and room for the caret, and at least
/// as wide as the field's placeholder needs.
fn rename_width(name: &str, window: &Window) -> gpui::Pixels {
    let style = window.text_style();
    let run = gpui::TextRun {
        len: name.len(),
        font: style.font(),
        color: gpui::black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let text = window
        .text_system()
        .shape_line(name.to_owned().into(), px(20.), &[run], None)
        .width;
    // 10 px of padding and a 1 px border each side, and the caret.
    (text + px(26.)).max(px(160.))
}

/// A note's name, or "Untitled" while it has none.
pub fn display_title(space: &Space) -> SharedString {
    match space.title() {
        Some(title) => title.as_str().to_owned().into(),
        None => "Untitled".into(),
    }
}

/// The notes bar and the open note's page.
pub struct SpacesPage {
    library: Entity<AppLibrary>,
    /// The open note's name, which shows while it is renamed.
    title: Entity<TextField>,
    /// The note whose name the field shows.
    title_shows: Option<SpaceId>,
    /// Whether the rename field shows in place of the name.
    renaming: bool,
    /// The note being renamed as it was before, which `Esc` puts back:
    /// each edit is saved as it is typed.
    rename_was: Option<RenameWas>,
    /// Whether a note space shows its title and tags in full in its
    /// corner. Folded, the corner holds one small pill with the title and
    /// how many tags there are, so the canvas stays clear.
    canvas_head_open: bool,
    /// The note whose head row the pointer is on, so its tags' `×`s take
    /// presses only while they show.
    head_hovered: Option<SpaceId>,
    /// The tag whose `×` the left button went down on, which a click
    /// there needs before it takes the tag off.
    untag_press: Option<(SpaceId, TagId)>,
    /// The pane's width as it last painted, which tells a note space's
    /// title how much room it has left of the toolbar. 0 until it paints.
    pane_width: Rc<std::cell::Cell<f32>>,
    /// The note in the Trash whose permanent Delete was pressed once, and
    /// waits for the second press.
    delete_armed: Option<SpaceId>,
    /// Whether Empty Trash was pressed once and waits for confirmation.
    empty_trash_armed: bool,
    /// How many frames in a row a note page drew again for its name over
    /// the sheet, which caps them so a sheet that never lays out can't keep
    /// the window drawing.
    head_waits: u8,
    /// Whether a note showed when the library last changed, so coming back
    /// from another page gives the editor the keys.
    shown: bool,
    /// The bar's keys when no control in it has them.
    list_focus: FocusHandle,
    store: Writer,
    /// The tabs, which hold the editor of every open note.
    workspace: Entity<Workspace>,
    /// Checks and unchecks the Linked panel's tasks.
    tasks: Entity<TasksPage>,
    /// The notes whose Linked panel is open, for the session.
    linked_open: HashSet<SpaceId>,
    /// The notes whose Linked from list is open, for the session.
    linked_from_open: HashSet<SpaceId>,
    /// The details panel under a note's details line, and its fields.
    details: details::Details,
    /// Where the caret goes once this note's editor is open.
    landing: Option<(SpaceId, Landing)>,
    /// The open note's or multi-note card review, while its overlay shows.
    reviewing: Option<review::Reviewing>,
    /// GPU images from a review discarded without a `Window`, dropped on the
    /// next frame.
    review_orphan_images: Vec<std::sync::Arc<gpui::RenderImage>>,
    /// Incremented whenever a review starts or closes to cancel stale async
    /// document loads for multi-note study.
    review_load_gen: u64,
    review_focus: FocusHandle,
    /// What the bar lists, and in what order, for the session.
    filter: NoteFilter,
    /// The bar's persistent inline name / `#tag` search field.
    search: Entity<TextField>,
    /// Whether the bar shows its Filter & Saved Views card.
    filter_open: bool,
    /// The search's "In notes" section: the text of notes it found.
    text: text_hits::TextSearch,
    tree_scroll: UniformListScrollHandle,
    /// The note or folder the tree just moved, lit for a moment, and the
    /// moment's token.
    flash: HashSet<SpaceId>,
    flash_folder: Option<flumen_model::FolderId>,
    /// The folder whose Delete was pressed once and waits for the second.
    folder_delete_armed: Option<flumen_model::FolderId>,
    /// The folder in the Trash whose Delete for good was pressed once.
    trash_folder_armed: Option<flumen_model::FolderId>,
    flash_token: u64,
    /// The token of the notice line that offers Undo.
    undo_token: u64,
    /// The brief notice the toast last showed, and its timer's token.
    toast_seen: Option<String>,
    toast_token: u64,
    /// The open note the tree last scrolled to.
    revealed: Option<SpaceId>,
    /// The note **Show in notes bar** waits to scroll to, once its folders
    /// open.
    show_pending: Option<SpaceId>,
    /// The folder that shows with the open note hidden in it, marked.
    hidden_open: Option<flumen_model::FolderId>,
    /// The tree's rows as last drawn, for a `Shift`+click's range.
    tree_rows: Rc<[tree::Row]>,
    /// The notes and folders picked with `Ctrl`+click and `Shift`+click.
    picks: bar_pick::Picks,
    /// When the last `Ctrl` or `Shift` press on a tree row came, for the
    /// report's pick timing.
    pick_pressed: Option<(std::time::Instant, std::time::Duration)>,
    /// One tab stop per folder.
    folder_keys: HashMap<flumen_model::FolderId, FocusHandle>,
    /// The saved filter under the pointer, which shows its `x`.
    saved_hover: Option<usize>,
    /// The tag whose colours Manage tags shows.
    manage_color: Option<TagId>,
    popover: Option<Popover>,
    /// The rows the bar drew in its last frame. A row's popover and its
    /// `...` keep the keys only while their row draws.
    drawn: Vec<SpaceId>,
    /// One tab stop per row, so a walk off the drawn rows can give the
    /// keys to a row that draws once the list scrolls to it.
    row_keys: HashMap<SpaceId, FocusHandle>,
    /// What had the keys when the last frame was built, so the list
    /// scrolls to a row only as the keys move into it.
    focused: Option<FocusHandle>,
    list_scroll: UniformListScrollHandle,
    /// The notes list's middle-click autoscroll, while it runs.
    auto: Option<crate::autoscroll::Autoscroll>,
    /// Whether the last press on a control that opens a popover came while
    /// its popover was open. That press closed it, so its click must not
    /// open it again.
    pressed_open: bool,
    /// What the line under the bar's top row says.
    notice: Option<Notice>,
    /// Notices from AI changes waiting for an Undo notice of the user's own
    /// to run out, so neither takes the other's Undo away.
    queued: Vec<Notice>,
    /// The note a tag just came off from its head row, and its page's
    /// revision then: `Ctrl+Z` puts the tag back while the notice shows
    /// and the page hasn't changed since.
    untagged: Option<(SpaceId, Option<flumen_model::Rev>)>,
    /// A move that waits on "Share ... with AI apps?", which it would make
    /// a private note visible to.
    share_ask: Option<ai_share::ShareAsk>,
    /// The filter panel's **Changed by AI**, while it is on: the notes with
    /// a version an AI app's change kept. Empty until the store answers.
    changed_by_ai: Option<HashSet<SpaceId>>,
    /// Whether the store is reading `changed_by_ai`, and whether the
    /// library changed since the read began, so it reads again.
    ai_reading: bool,
    ai_reread: bool,
    /// What a replayed export step answers the save dialog with: the path,
    /// whose extension picks the format, and the background picked.
    answered_export: Option<PathAnswer>,
    answered_backdrop: Option<crate::editor::CanvasBackground>,
    /// Whether an export is loading or writing. Two at once would remove
    /// each other's temporary files.
    exporting: bool,
    controls: Controls,
    /// Set while the pane without the keys draws its note: its controls
    /// take no keys and open nothing until a click gives the pane the keys,
    /// which makes its note the open one. Its probes are number 1.
    passive: bool,
}

/// The line under the bar's top row. A brief one goes when the open note
/// changes. An export's says where a file went, or why it didn't, so it
/// stays until it is dismissed or replaced.
enum Notice {
    Brief(String),
    Export(String),
    /// What the tree just moved, with Undo, until its time is up.
    Undo {
        text: String,
        undo: bar_tree::TreeUndo,
        token: u64,
    },
}

impl Notice {
    fn text(&self) -> &str {
        match self {
            Notice::Brief(text) | Notice::Export(text) | Notice::Undo { text, .. } => text,
        }
    }
}

/// Where the caret goes in a note opened to show something in it.
pub enum Landing {
    /// The end of a tracked line, as `OpenLine` asks.
    LineEnd(BlockId),
    /// The first word of `block` that a word of `query` begins, as a search
    /// hit asks, or the block's start when none does.
    Match { block: BlockId, query: String },
    /// A PDF's page, from 0, as a search hit in its text asks.
    Page(u32),
    /// Writing in a card, at its question's end, as Study's Edit asks.
    Card(BlockId),
    /// Where the editor already has it.
    Open,
}

/// The filter panel's toggles, with their labels and report keys.
pub(crate) const TOGGLES: [(&str, &str); 7] = [
    ("Note pages", "pages"),
    ("Note spaces", "spaces"),
    ("Favorites", "favorites"),
    ("Scratch", "scratch"),
    ("Trash", "trash"),
    // Last, so the toggles before it keep their places.
    ("PDFs", "pdfs"),
    ("Changed by AI", "changed-by-ai"),
];

impl SpacesPage {
    pub fn new(
        library: Entity<AppLibrary>,
        store: Writer,
        tasks: Entity<TasksPage>,
        workspace: Entity<Workspace>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let title = cx.new(|cx| TextField::new("Untitled", cx).named("Note name"));
        cx.subscribe_in(&title, window, |page, _, _: &Submitted, window, cx| {
            page.renaming = false;
            page.rename_was = None;
            if let Some(home) = page.keys_home(cx) {
                window.focus(&home, cx);
            }
            cx.notify();
        })
        .detach();
        cx.subscribe_in(&title, window, |page, field, _: &Cancelled, window, cx| {
            page.renaming = false;
            // Esc puts back the name the note had when renaming began.
            if let Some(was) = page.rename_was.take()
                && field.read(cx).text() != was.name
            {
                page.edit(cx, |library, now| {
                    // A name that followed the first line follows it again,
                    // and a scratch note gets its tag back.
                    library.rename_space(was.id, if was.auto { "" } else { &was.name }, now);
                    if was.scratch
                        && !library.is_scratch(was.id)
                        && let Ok(name) = flumen_model::TagName::parse(flumen_model::SCRATCH_TAG)
                    {
                        let _ = library.tag_space(was.id, &name, now);
                    }
                });
                field.update(cx, |field, cx| field.set_text(&was.name, cx));
            }
            if let Some(home) = page.keys_home(cx) {
                window.focus(&home, cx);
            }
            cx.notify();
        })
        .detach();
        let title_keys = title.focus_handle(cx);
        cx.on_blur(&title_keys, window, |page, _, cx| {
            page.renaming = false;
            cx.notify();
        })
        .detach();
        cx.subscribe(&title, |page, _, Edited(text), cx| {
            if let Some(id) = page.title_shows {
                page.edit(cx, |library, now| library.rename_space_typed(id, text, now));
            }
        })
        .detach();
        // An AI app saved to Preferences, Skills, or a project's Index: the
        // page says so, with Undo. The pane without the keys stays quiet.
        if let Some(bridge) = crate::mcp::get(cx) {
            cx.subscribe(&bridge, |page, _, saved: &crate::mcp::AiSaved, cx| {
                if !page.passive {
                    let undo = bar_tree::TreeUndo::AiChanges(saved.ids.clone());
                    page.ai_notice(saved.text.clone(), Some(undo), cx);
                }
            })
            .detach();
            cx.subscribe(
                &bridge,
                |page, _, cleaned: &crate::mcp::SharedCleaned, cx| {
                    if !page.passive {
                        page.ai_notice(cleaned.text.clone(), None, cx);
                    }
                },
            )
            .detach();
        }
        cx.observe_in(&library, window, |page, _, window, cx| {
            page.sync(window, cx);
            if page.changed_by_ai.is_some() {
                page.read_changed_by_ai(cx);
            }
        })
        .detach();
        let search = cx.new(|cx| {
            TextField::new("Search notes or #tag\u{2026}", cx)
                .named("Search notes or #tag")
                .compact()
                .bare()
                .placeholder_size(12.)
        });
        cx.subscribe(&search, |page, _, Edited(text), cx| {
            page.filter.query = text.to_string();
            cx.notify();
        })
        .detach();
        cx.subscribe_in(&search, window, |page, field, _: &Cancelled, window, cx| {
            if !page.filter.query.is_empty() {
                page.filter.query.clear();
                field.update(cx, |field, cx| field.set_text("", cx));
                cx.notify();
            }
            window.focus(&page.list_focus, cx);
        })
        .detach();
        cx.subscribe_in(&search, window, |page, _, _: &Submitted, window, cx| {
            let first = page.listed(page.library.read(cx)).first().copied();
            if let Some(first) = first
                && !page.filter.trash
            {
                page.open_note(first, window, cx);
            } else if first.is_some() || page.filter.trash || !page.open_first_hit(window, cx) {
                window.focus(&page.list_focus, cx);
            }
        })
        .detach();
        let details = details::Details::new(window, cx);
        let mut page = SpacesPage {
            library,
            title,
            title_shows: None,
            renaming: false,
            rename_was: None,
            canvas_head_open: false,
            head_hovered: None,
            untag_press: None,
            pane_width: Rc::default(),
            delete_armed: None,
            empty_trash_armed: false,
            head_waits: 0,
            shown: false,
            list_focus: cx.focus_handle(),
            store,
            workspace,
            tasks,
            linked_open: HashSet::new(),
            linked_from_open: HashSet::new(),
            details,
            landing: None,
            reviewing: None,
            review_orphan_images: Vec::new(),
            review_load_gen: 0,
            review_focus: cx.focus_handle(),
            filter: NoteFilter::default(),
            search,
            filter_open: false,
            text: text_hits::TextSearch::default(),
            tree_scroll: UniformListScrollHandle::new(),
            flash: HashSet::new(),
            flash_folder: None,
            folder_delete_armed: None,
            trash_folder_armed: None,
            flash_token: 0,
            undo_token: 0,
            toast_seen: None,
            toast_token: 0,
            revealed: None,
            show_pending: None,
            hidden_open: None,
            tree_rows: Rc::from([]),
            picks: bar_pick::Picks::default(),
            pick_pressed: None,
            folder_keys: HashMap::new(),
            saved_hover: None,
            manage_color: None,
            popover: None,
            drawn: Vec::new(),
            row_keys: HashMap::new(),
            focused: None,
            list_scroll: UniformListScrollHandle::new(),
            auto: None,
            pressed_open: false,
            notice: None,
            queued: Vec::new(),
            untagged: None,
            share_ask: None,
            changed_by_ai: None,
            ai_reading: false,
            ai_reread: false,
            answered_export: None,
            answered_backdrop: None,
            exporting: false,
            controls: Controls::default(),
            passive: false,
        };
        page.sync(window, cx);
        page
    }

    /// `F2` and the other ways to rename: the open note's name turns into
    /// the rename field, all of it selected so typing replaces it. Nothing
    /// while no note shows.
    pub fn start_note_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.reviewing.is_some() {
            return;
        }
        let library = self.library.read(cx);
        let ui = library.ui();
        let Some(space) = ui
            .open_space()
            .filter(|_| ui.page() == Page::Spaces)
            .and_then(|id| library.space(id))
        else {
            return;
        };
        let text = space
            .title()
            .map_or(String::new(), |title| title.as_str().to_owned());
        self.popover = None;
        self.renaming = true;
        self.rename_was = Some(RenameWas {
            id: space.id(),
            name: text.clone(),
            auto: space.auto_title(),
            scratch: library.is_scratch(space.id()),
        });
        let all = text.encode_utf16().count();
        self.title.update(cx, |field, cx| {
            field.set_text(&text, cx);
            gpui::EntityInputHandler::set_selected_text_range(field, 0..all, window, cx);
        });
        window.focus(&self.title.focus_handle(cx), cx);
        cx.notify();
    }

    /// A click on a note page's name. In the pane without the keys it
    /// gives that pane its note first, as a press anywhere else in it
    /// does, and renames once the panes have followed, so it is always the
    /// clicked note that is renamed.
    fn rename_from_heading(&mut self, id: SpaceId, window: &mut Window, cx: &mut Context<Self>) {
        if self.library.read(cx).ui().open_space() == Some(id) {
            self.start_note_rename(window, cx);
            return;
        }
        self.edit(cx, |library, now| library.open_space(id, now));
        cx.defer_in(window, move |page, window, cx| {
            if page.library.read(cx).ui().open_space() == Some(id) {
                page.start_note_rename(window, cx);
            }
        });
    }

    /// Where the keys go back to when the header lets them go: the review
    /// while one is open, else the open note's view on the Spaces page.
    fn keys_home(&self, cx: &App) -> Option<FocusHandle> {
        if self.reviewing.is_some() {
            return Some(self.review_focus.clone());
        }
        let ui = self.library.read(cx).ui();
        if ui.page() != Page::Spaces {
            return None;
        }
        let open = ui.open_space()?;
        let workspace = self.workspace.read(cx);
        workspace
            .pdf_view(open)
            .map(|view| view.focus_handle(cx))
            .or_else(|| workspace.editor(open).map(|editor| editor.focus_handle(cx)))
    }

    /// Where the keys go when the control that had them leaves the screen:
    /// the open note's editor, else the bar.
    pub fn keys_fallback(&self, cx: &App) -> Option<FocusHandle> {
        self.keys_home(cx).or_else(|| Some(self.list_focus.clone()))
    }

    /// The bar's own keys, which `Ctrl+2` gives it as it opens.
    pub fn bar_keys(&self) -> FocusHandle {
        self.list_focus.clone()
    }

    /// The open note's editor, when a note shows.
    pub fn open_editor(&self, cx: &App) -> Option<Entity<DocumentEditor>> {
        let open = self.library.read(cx).ui().open_space()?;
        self.workspace.read(cx).editor(open)
    }

    /// The editor of the note shown when the library last changed, which
    /// may have left the screen since.
    fn shown_editor(&self, cx: &App) -> Option<Entity<DocumentEditor>> {
        self.workspace.read(cx).editor(self.title_shows?)
    }

    /// Follows the open note, and keeps the name field on its name while
    /// the field doesn't have the keys.
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ui = self.library.read(cx).ui();
        let (open, shown) = (
            ui.open_space(),
            ui.page() == Page::Spaces && ui.open_space().is_some(),
        );
        let arrived = shown && !self.shown;
        self.shown = shown;
        let changed = open != self.title_shows;
        if (changed || !shown)
            && let Some(editor) = self.shown_editor(cx)
        {
            // A menu left open would be there on the way back.
            editor.update(cx, |editor, cx| {
                editor.close_capture_menu(window, cx);
            });
        }
        if changed || !shown {
            self.renaming = false;
            if matches!(
                self.popover,
                Some(Popover::Link { .. } | Popover::NoteMenu(_))
            ) {
                self.popover = None;
            }
            if let Some(Notice::Brief(_)) = self.notice {
                self.clear_notice(cx);
            }
            if self
                .reviewing
                .as_ref()
                .and_then(review::Reviewing::single_space)
                .is_some_and(|review_space| !shown || Some(review_space) != open)
            {
                self.clear_review(window);
            }
        }
        self.flush_orphan_review_images(window);
        if changed && let Some(editor) = self.shown_editor(cx) {
            editor.update(cx, |editor, cx| {
                editor.save_view(cx);
                editor.end_drag();
            });
        }
        self.sync_title(open, changed, window, cx);
        self.sync_editor(changed || arrived, window, cx);
        self.place_landing(window, cx);
        cx.notify();
    }

    /// Opens `space` and, once its editor is open, puts the caret where
    /// `landing` says and gives the editor the keys. A document not in
    /// memory loads first, as opening the note loads it.
    pub fn open_at(&mut self, space: SpaceId, landing: Landing, cx: &mut Context<Self>) {
        self.landing = Some((space, landing));
        self.discard_review();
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
        if let Some(view) = self.workspace.read(cx).pdf_view(*space) {
            if let Some((_, Landing::Page(page))) = self.landing.take() {
                view.update(cx, |view, cx| view.go_to_page(page, cx));
            }
            window.focus(&view.focus_handle(cx), cx);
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
            Landing::Card(block) => {
                editor.update(cx, |editor, cx| editor.edit_card(block, window, cx));
            }
            Landing::Open | Landing::Page(_) => {}
        }

        window.focus(&editor.focus_handle(cx), cx);
    }

    /// Keeps the open note's editor, loading its document first when it
    /// isn't in memory. An editor that appears, new, reopened, or shown
    /// again after another page, takes the keys unless the name field has
    /// them, as it does while a note is renamed.
    fn sync_editor(&mut self, opened: bool, window: &mut Window, cx: &mut Context<Self>) {
        let ui = self.library.read(cx).ui();
        let (Some(id), Page::Spaces) = (ui.open_space(), ui.page()) else {
            return;
        };
        let title_focused = self.title.focus_handle(cx).is_focused(window);
        let had = self.workspace.read(cx).editor(id).is_some()
            || self.workspace.read(cx).pdf_view(id).is_some();
        let editor = self
            .workspace
            .update(cx, |workspace, cx| workspace.ensure(id, window, cx));
        if let Some(view) = self.workspace.read(cx).pdf_view(id)
            && (opened || !had)
            && !title_focused
            && self.reviewing.is_none()
        {
            window.focus(&view.focus_handle(cx), cx);
            return;
        }

        if let Some(editor) = editor
            && (opened || !had)
            && !title_focused
            && self.popover.is_none()
            && self.reviewing.is_none()
        {
            window.focus(&editor.focus_handle(cx), cx);
        }
    }

    /// Shows the open note's name in the field: at once for another note,
    /// and for the same one only while the field doesn't have the keys, so
    /// a name that follows the first line never fights the typing.
    fn sync_title(
        &mut self,
        open: Option<SpaceId>,
        changed: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.title_shows = open;
        if !changed && self.title.focus_handle(cx).is_focused(window) {
            return;
        }
        let text = open
            .and_then(|id| self.library.read(cx).space(id))
            .and_then(Space::title)
            .map_or(String::new(), |title| title.as_str().to_owned());
        if self.title.read(cx).text() != text {
            self.title.update(cx, |field, cx| field.set_text(&text, cx));
        }
    }

    fn edit(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut AppLibrary, Timestamp)) {
        let now = Clock::now(cx);
        self.library.update(cx, |library, cx| {
            change(library, now);
            cx.notify();
        });
    }

    /// Opens `id` in its tab, or shows the tab it has, and gives its editor
    /// the keys, as a click on its row in the bar does. A note already open
    /// takes them too, so a click on its row always lands in it.
    fn open_note(&mut self, id: SpaceId, window: &mut Window, cx: &mut Context<Self>) {
        self.close_multi_review(window, cx);
        self.edit(cx, |library, now| library.open_space(id, now));
        cx.defer_in(window, move |page, window, cx| {
            if page.library.read(cx).ui().open_space() == Some(id)
                && let Some(editor) = page.open_editor(cx)
            {
                window.focus(&editor.focus_handle(cx), cx);
            }
        });
    }

    /// Makes a note from the bar's `+` and opens it in a tab with the caret
    /// in it.
    fn create(&mut self, layout: Layout, cx: &mut Context<Self>) {
        self.popover = None;
        self.filter.trash = false;
        self.edit(cx, |library, now| {
            library.new_note(layout, now);
        });
    }

    /// The bar: its top row, the search field and filter panel while they
    /// are open, any notice, then a row per note.
    pub fn bar(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        // Under `--report-focus`, a pick's timing: its press handler, from
        // the press to the bar's render that shows it, and that render.
        let pressed = if self.picks.take_changed() {
            self.pick_pressed.take()
        } else {
            None
        };
        let started = std::time::Instant::now();
        let bar = self.bar_inner(window, cx);
        if let Some((pressed, handler)) = pressed
            && cx.has_global::<FocusReport>()
        {
            let ms = |d: std::time::Duration| d.as_secs_f64() * 1000.;
            println!(
                "pick-timing handler-ms={:.2} press-to-render-ms={:.1} render-ms={:.1}",
                ms(handler),
                ms(started.duration_since(pressed)),
                ms(started.elapsed())
            );
        }
        bar
    }

    fn bar_inner(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = *cx.global::<Theme>();
        let library = self.library.read(cx);
        self.controls.forget_gone(library);
        let trashed_count = library.trashed().count();
        if !self.filter.trash || trashed_count == 0 {
            self.empty_trash_armed = false;
        }
        if !self.filter.trash {
            self.delete_armed = None;
        }
        if self
            .popover
            .as_ref()
            .and_then(Popover::chip)
            .is_some_and(|tag| library.tag(tag).is_none())
        {
            self.popover = None;
        }
        if let Some(Popover::FolderMenu(folder) | Popover::FolderRename { folder, .. }) =
            &self.popover
            && library.folder(*folder).is_none()
        {
            self.popover = None;
        }
        // Counting every note's tags costs about 115 µs on 1,000 notes, so
        // it runs only for a frame that shows or reports the counts, or that
        // has a picked tag gone from the library to check.
        let gone = self
            .filter
            .tags
            .iter()
            .any(|tag| library.tag(*tag).is_none());
        let carried = if gone || self.filter_open || cx.has_global::<FocusReport>() {
            Carried::count(library)
        } else {
            Carried::default()
        };
        // A tag no listed note carries has no chip to unpick it by.
        let trash = self.filter.trash;
        self.filter
            .tags
            .retain(|tag| library.tag(*tag).is_some() || carried.on(*tag, trash));
        let ids = self.listed(library);
        self.sync_text_search(&ids, cx);
        let library = self.library.read(cx);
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
        // The Trash's folders, each one row for all it holds, while nothing
        // but the Trash narrows the list.
        let trash_folders = if self.filter.trash && !self.filter.narrows_beyond_trash() {
            library.trashed_folders()
        } else {
            Vec::new()
        };
        let empty = (ids.is_empty() && trash_folders.is_empty()).then(|| self.empty_text(library));
        // Picks belong to the tree: the Trash and the flat list let go of them.
        if !self.shows_tree() && !self.picks.is_empty() {
            self.picks.clear();
        }
        self.drawn.clear();
        if self.popover.as_ref().and_then(Popover::row).is_some()
            || matches!(self.controls.focused(window), Some(Control::RowMore(_)))
        {
            cx.defer_in(window, Self::leave_undrawn_row);
        }
        self.observe_list(&ids, empty, &carried, window, cx);
        let width = self.workspace.read(cx).bar_width();
        let top = self.bar_top(&theme, window, cx);
        let edge = self.bar_edge(&theme, cx);
        let active_strip = (!self.filter_open)
            .then(|| self.active_filter_strip(&theme, cx))
            .flatten();
        let panel = self
            .filter_open
            .then(|| self.filter_panel(&carried, &theme, window, cx));
        let trash_rule = (self.filter.trash && trashed_count > 0).then(|| {
            div()
                .flex_none()
                .px(px(14.))
                .py(px(6.))
                .text_size(px(11.))
                .text_color(theme.faint)
                .child(format!(
                    "Notes here are deleted for good after {TRASH_RETENTION_DAYS} days."
                ))
        });
        let notice = self.notice_line(&theme, window, cx);
        let (list_head, list) = if self.shows_tree() {
            self.tree_view(&ids, empty, &theme, cx)
        } else if self.filter.trash {
            let folders = self.trash_folder_rows(&trash_folders, &theme, window, cx);
            let list = self.list(ids, empty, &theme, cx);
            (
                self.trash_header(trashed_count, &theme, cx),
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .children(folders)
                    .child(list)
                    .into_any_element(),
            )
        } else {
            (
                self.list_head(ids.len(), &theme, cx),
                self.list(ids, empty, &theme, cx),
            )
        };
        let starred = self.starred_row(&theme, cx);
        let share_ask = self.share_ask_card(&theme, cx);
        let foot = self.bar_foot(trashed_count, &theme, cx);
        div()
            .id("notes-bar")
            .role(Role::Navigation)
            .aria_label("Notes")
            .track_focus(&self.list_focus)
            .relative()
            .when(self.list_focus.is_focused(window), |bar| {
                bar.child(probe("spaces-list-keys", 0))
            })
            // `SpaceControls`, and `NotesBar` for the picks' `Delete`.
            .key_context(bar_pick::BAR_KEYS)
            .on_action(cx.listener(|page, _: &FocusNext, window, cx| page.walk(true, window, cx)))
            .on_action(cx.listener(|page, _: &FocusPrev, window, cx| page.walk(false, window, cx)))
            // Only while the bar itself holds the keys, as after a click on a
            // row: a control in it with the keys, such as a saved filter,
            // hears its own `Delete`.
            .on_action(cx.listener(|page, _: &bar_pick::TrashPicked, window, cx| {
                if page.list_focus.is_focused(window)
                    && !page.picks.is_empty()
                    && page.popover.is_none()
                    && page.share_ask.is_none()
                {
                    page.trash_picks(cx);
                } else {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|page, _: &Dismiss, window, cx| {
                if page.auto.take().is_some() {
                    cx.notify();
                    return;
                }
                // Esc lets go of the picked rows before it leaves the bar.
                if page.popover.is_none() && page.share_ask.is_none() && !page.picks.is_empty() {
                    page.picks.clear();
                    cx.notify();
                    return;
                }
                page.dismiss(window, cx)
            }))
            .children(self.auto.as_ref().map(|auto| auto.mark(&theme)))
            .flex()
            .flex_col()
            .flex_none()
            .w(px(width))
            .h_full()
            .bg(theme.background)
            .border_r_1()
            .border_color(theme.border)
            .on_drag_move(cx.listener(|page, event: &DragMoveEvent<BarDrag>, _, cx| {
                let width = f32::from(event.event.position.x - event.bounds.left());
                page.workspace
                    .update(cx, |workspace, cx| workspace.set_bar_width(width, cx));
                cx.notify();
            }))
            .child(probe("notes-bar", 0))
            .child(top)
            .children(active_strip)
            .children(panel)
            .child(list_head)
            .child(starred)
            .children(share_ask)
            .children(notice)
            .child(list)
            .children(trash_rule)
            .child(foot)
            .child(edge)
            .into_any_element()
    }

    /// The bar's right edge, which drags to widen or narrow it, and whose
    /// double-click puts it back to its first width.
    fn bar_edge(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let accent = theme.accent;
        div()
            .id("notes-bar-edge")
            .absolute()
            .top_0()
            .bottom_0()
            .right(px(-1.))
            .w(px(BAR_EDGE))
            .cursor_col_resize()
            .hover(move |s| s.bg(accent.opacity(0.5)))
            .child(probe("notes-bar-edge", 0))
            .on_drag(BarDrag, |_, _, _, cx| cx.new(|_| EdgeGhost))
            .cursor_pointer()
            .on_click(cx.listener(|page, event: &ClickEvent, _, cx| {
                if event.click_count() == 2 {
                    page.workspace
                        .update(cx, |workspace, cx| workspace.set_bar_width(BAR_WIDTH, cx));
                    cx.notify();
                }
            }))
            .into_any_element()
    }

    /// Clean top bar: inline search (`Search notes or #tag…`), original Flumen
    /// funnel filter button (with active indicator dot), and subtly raised
    /// `+` new-note button.
    fn bar_top(&mut self, theme: &Theme, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let plus_open = matches!(self.popover, Some(Popover::Plus));
        let has_filter = self.filter.kind.is_some()
            || !self.filter.tags.is_empty()
            || self.filter.favorites
            || self.filter.scratch
            || self.filter.trash
            || self.changed_by_ai.is_some();
        let query_non_empty = !self.filter.query.is_empty();
        let search_focused = self.search.focus_handle(cx).is_focused(window);
        let (hover, accent) = (theme.hover, theme.accent);

        let search_box = div()
            .id("notes-search")
            .relative()
            .flex()
            .flex_1()
            .min_w_0()
            .h(px(28.))
            .px(px(7.))
            .rounded(px(7.))
            .bg(theme.surface)
            .border_1()
            .border_color(if search_focused { accent } else { theme.border })
            .items_center()
            .gap(px(5.))
            .child(
                div()
                    .flex_none()
                    .font_family(CAPTION_FONT)
                    .text_size(px(11.))
                    .text_color(theme.faint)
                    .child(GLYPH_SEARCH),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .child(self.search.clone())
                    .child(probe("notes-search-field", 0)),
            )
            // A faint cap for the finder, `Ctrl K` read from the keymap. A
            // press on it opens the finder; one anywhere else in the field
            // still filters the bar. It goes while the field holds text.
            .when(!query_non_empty, |box_el| {
                use crate::key_sheet::{self, ANYWHERE, Way, boxed};
                use crate::search::ToggleSearch;
                let (text, edge) = (theme.text, theme.edge);
                box_el.children(
                    key_sheet::cap_text(boxed::<ToggleSearch>, ANYWHERE, cx).map(|keys| {
                        crate::settings::small_cap(keys, theme)
                            .id("notes-search-cap")
                            .relative()
                            .h(px(16.))
                            .px(px(4.))
                            .text_size(px(10.5))
                            .cursor_pointer()
                            .hover(move |s| s.text_color(text).border_color(edge))
                            .tooltip(key_sheet::tooltip(
                                "Find any note",
                                &[Way::Bound(boxed::<ToggleSearch>, ANYWHERE)],
                            ))
                            .on_mouse_down(gpui::MouseButton::Left, |_, window, cx| {
                                window.prevent_default();
                                cx.stop_propagation();
                            })
                            .on_click(|_, window, cx| {
                                window.dispatch_action(Box::new(ToggleSearch), cx)
                            })
                            .child(probe("notes-search-cap", 0))
                    }),
                )
            })
            .when(query_non_empty, |box_el| {
                box_el.child(
                    div()
                        .id("notes-search-clear")
                        .role(Role::Button)
                        .aria_label("Clear search")
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .size(px(18.))
                        .rounded(px(4.))
                        .font_family(CAPTION_FONT)
                        .text_size(px(8.))
                        .text_color(theme.muted)
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover))
                        .child(GLYPH_CLOSE)
                        .on_click(cx.listener(|page, _, window, cx| {
                            page.filter.query.clear();
                            page.search.update(cx, |field, cx| field.set_text("", cx));
                            window.focus(&page.list_focus, cx);
                            cx.notify();
                        })),
                )
            })
            .child(probe("notes-search", 0));

        // Original Flumen Funnel Filter Icon (`GLYPH_FILTER`)
        let filter = self
            .bar_button(
                Control::Filter,
                "notes-filter",
                "Filter & saved filters",
                GLYPH_FILTER,
                theme,
                cx,
            )
            .aria_expanded(self.filter_open)
            .tooltip(crate::key_sheet::tooltip("Filter & saved filters", &[]))
            .hover(move |s| s.bg(hover))
            .when(has_filter, |b| {
                b.bg(theme.accent_soft)
                    .text_color(accent)
                    .border_color(accent.opacity(0.32))
            })
            .when(!has_filter && self.filter_open, |b| {
                b.bg(theme.selected)
                    .text_color(theme.text)
                    .border_color(theme.edge)
            })
            .when(has_filter, |b| {
                b.child(
                    div()
                        .absolute()
                        .top(px(4.))
                        .right(px(4.))
                        .size(px(6.))
                        .rounded(px(3.))
                        .bg(accent),
                )
            })
            .cursor_pointer()
            .on_click(cx.listener(|page, _, _, cx| {
                page.filter_open = !page.filter_open;
                page.popover = None;
                cx.notify();
            }));

        // Convenient `+` button to create notes
        let plus_menu = plus_open.then(|| self.plus_menu(theme, cx));
        let plus = self
            .bar_button(Control::Plus, "notes-new", "New note", GLYPH_ADD, theme, cx)
            .aria_expanded(plus_open)
            // Ctrl+1 and Ctrl+N make a note page, as the menu's first item does.
            .tooltip(crate::key_sheet::tooltip(
                "New note",
                &[crate::key_sheet::Way::Bound(
                    crate::key_sheet::boxed::<crate::shell::NewScratch>,
                    crate::key_sheet::ANYWHERE,
                )],
            ))
            .text_size(px(11.))
            .bg(theme.surface)
            .border_color(if plus_open { accent } else { theme.border })
            .text_color(if plus_open { accent } else { theme.text })
            .when(plus_open, |b| b.bg(theme.accent_soft))
            .hover(move |s| s.border_color(accent).text_color(accent))
            .capture_any_mouse_down(cx.listener(|page, _, _, _| {
                page.pressed_open = matches!(page.popover, Some(Popover::Plus));
            }))
            .cursor_pointer()
            .on_click(cx.listener(|page, event: &ClickEvent, window, cx| {
                page.filter_open = false;
                page.open_bar_menu(Popover::Plus, event, window, cx)
            }));

        let plus_popup = plus_menu.map(|body| {
            div().absolute().top_full().right_0().child(popup_frame(
                body,
                Anchor::TopRight,
                theme,
                cx,
                |page, window, cx| page.close_popover(false, window, cx),
            ))
        });

        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.))
            .px(px(8.))
            .pt(px(8.))
            .pb(px(6.))
            .child(search_box)
            .child(filter)
            .child(div().relative().child(plus).children(plus_popup))
            .into_any_element()
    }

    /// Compact list header between the map/filter and the note list: count +
    /// active filter summary on the left, Sort selector dropdown on the right.
    fn list_head(&mut self, count: usize, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let active_saved = self.active_saved_filter(cx);
        let summary = if self.filter.trash {
            "Deleted notes".to_owned()
        } else {
            let base = if count == 1 {
                "1 note".to_owned()
            } else {
                format!("{count} notes")
            };
            if let Some(sv) = active_saved {
                format!("{base} \u{b7} {}", sv.name)
            } else if !self.filter.tags.is_empty() {
                let library = self.library.read(cx);
                let sep = match self.filter.tag_match {
                    TagMatch::All => " + ",
                    TagMatch::Any => " | ",
                };
                let names: Vec<String> = self
                    .filter
                    .tags
                    .iter()
                    .filter_map(|id| library.tag(*id))
                    .map(|t| format!("#{}", t.name().as_str()))
                    .collect();
                if names.is_empty() {
                    base
                } else {
                    format!("{base} \u{b7} {}", names.join(sep))
                }
            } else {
                base
            }
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.))
            .px(px(10.))
            .pt(px(2.))
            .pb(px(5.))
            .border_b_1()
            .border_color(theme.edge)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(10.5))
                    .text_color(theme.faint)
                    .child(summary),
            )
            .child(self.sort_button(theme, cx))
            .into_any_element()
    }

    /// The bar's sort, with its menu under it while open.
    pub(super) fn sort_button(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let sort_open = matches!(self.popover, Some(Popover::Sort));
        let sort_handle = self.controls.handle(Control::Sort, cx);
        let (hover, accent) = (theme.hover, theme.accent);
        let sort_menu = sort_open.then(|| self.sort_menu(theme, cx));
        let sort_popup = sort_menu.map(|body| {
            div().absolute().top_full().right_0().child(popup_frame(
                body,
                Anchor::TopRight,
                theme,
                cx,
                |page, window, cx| page.close_popover(false, window, cx),
            ))
        });
        let sort_btn = div()
            .id("notes-sort")
            .track_focus(&sort_handle)
            .role(Role::Button)
            .aria_label("Sort notes")
            .aria_expanded(sort_open)
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.))
            .h(px(20.))
            .px(px(6.))
            .rounded(px(5.))
            .border_1()
            .border_color(gpui::transparent_black())
            .text_size(px(10.5))
            .text_color(theme.muted)
            .cursor_pointer()
            .when(sort_open, |b| b.bg(theme.selected).text_color(theme.text))
            .hover(move |s| s.bg(hover))
            .focus_visible(move |s| s.border_color(accent))
            .child(self.filter.sort.label())
            .child(
                div()
                    .font_family(CAPTION_FONT)
                    .text_size(px(8.))
                    .child(platform::GLYPH_DOWN),
            )
            .child(probe("notes-sort", 0))
            .capture_any_mouse_down(cx.listener(|page, _, _, _| {
                page.pressed_open = matches!(page.popover, Some(Popover::Sort));
            }))
            .cursor_pointer()
            .on_click(cx.listener(|page, event: &ClickEvent, window, cx| {
                page.open_bar_menu(Popover::Sort, event, window, cx)
            }));

        div()
            .relative()
            .child(sort_btn)
            .children(sort_popup)
            .into_any_element()
    }

    fn bar_button(
        &mut self,
        control: Control,
        id: &'static str,
        label: &'static str,
        glyph: &'static str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Stateful<gpui::Div> {
        let handle = self.controls.handle(control, cx);
        let accent = theme.accent;
        div()
            .id(id)
            .track_focus(&handle)
            .role(Role::Button)
            .cursor_pointer()
            .aria_label(label)
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(28.))
            .rounded(px(6.))
            .border_1()
            .border_color(gpui::transparent_black())
            .font_family(CAPTION_FONT)
            .text_size(px(13.))
            .text_color(theme.muted)
            .focus_visible(move |s| s.border_color(accent))
            .child(glyph)
            .child(probe(id, 0))
    }

    fn open_bar_menu(
        &mut self,
        which: Popover,
        event: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let same = matches!(
            (&self.popover, &which),
            (Some(Popover::Sort), Popover::Sort) | (Some(Popover::Plus), Popover::Plus)
        );
        if same {
            self.close_popover(true, window, cx);
            return;
        }
        if self.pressed_open && !matches!(event, ClickEvent::Keyboard(_)) {
            return;
        }
        self.popover = Some(which);
        self.clear_notice(cx);
        self.controls.focus(Control::MenuItem(0), window, cx);
        cx.notify();
    }

    fn sort_menu(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let sort = self.filter.sort;
        let items: Vec<AnyElement> = NoteSort::ALL
            .into_iter()
            .enumerate()
            .map(|(k, each)| {
                let handle = self.controls.handle(Control::MenuItem(k), cx);
                let id = SharedString::from(format!("notes-sort-{}", each.key()));
                tags::menu_item(id, each.label(), &handle, theme)
                    .aria_selected(each == sort)
                    .gap(px(8.))
                    .child(probe("notes-sort-item", k))
                    .when(each == sort, |item| {
                        item.child(
                            div()
                                .font_family(CAPTION_FONT)
                                .text_size(px(10.))
                                .text_color(theme.accent)
                                .child(platform::GLYPH_CHECK),
                        )
                    })
                    .cursor_pointer()
                    .on_click(cx.listener(move |page, event: &ClickEvent, window, cx| {
                        page.filter.sort = each;
                        let by_key = matches!(event, ClickEvent::Keyboard(_));
                        page.close_popover(by_key, window, cx);
                    }))
                    .into_any_element()
            })
            .collect();
        div()
            .id("notes-sort-menu")
            .role(Role::Menu)
            .aria_label("Sort")
            .flex()
            .flex_col()
            .w(px(170.))
            .gap(px(2.))
            .children(items)
            .into_any_element()
    }

    fn plus_menu(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let item =
            |page: &mut Self, k: usize, id: &'static str, label, layout, cx: &mut Context<Self>| {
                let handle = page.controls.handle(Control::MenuItem(k), cx);
                tags::menu_item(id, label, &handle, theme)
                    .child(probe(id, 0))
                    .cursor_pointer()
                    .on_click(cx.listener(move |page, _, _, cx| page.create(layout, cx)))
                    .into_any_element()
            };
        let space = item(self, 0, "new-canvas", "New note space", Layout::Canvas, cx);
        let page = item(self, 1, "new-pages", "New note page", Layout::Pages, cx);
        let pdf = {
            let handle = self.controls.handle(Control::MenuItem(2), cx);
            tags::menu_item("new-open", "Open a file\u{2026}", &handle, theme)
                .child(probe("new-open", 0))
                .cursor_pointer()
                .on_click(cx.listener(move |page, _, window, cx| {
                    page.popover = None;
                    page.filter.trash = false;
                    crate::open_file::pick_and_open(page.library.clone(), window, cx);
                    cx.notify();
                }))
                .into_any_element()
        };
        let open_folder = {
            let handle = self.controls.handle(Control::MenuItem(3), cx);
            tags::menu_item("new-open-folder", "Open a folder\u{2026}", &handle, theme)
                .child(probe("new-open-folder", 0))
                .cursor_pointer()
                .on_click(cx.listener(move |page, _, window, cx| {
                    page.popover = None;
                    page.filter.trash = false;
                    crate::open_file::pick_folder_and_open(page.library.clone(), window, cx);
                    cx.notify();
                }))
                .into_any_element()
        };

        let folder = {
            let handle = self.controls.handle(Control::MenuItem(4), cx);
            tags::menu_item("new-folder", "New folder", &handle, theme)
                .child(probe("new-folder", 0))
                .cursor_pointer()
                .on_click(cx.listener(|page, _, window, cx| page.new_folder(None, window, cx)))
                .into_any_element()
        };

        div()
            .id("notes-new-menu")
            .role(Role::Menu)
            .aria_label("New note")
            .flex()
            .flex_col()
            .w(px(184.))
            .gap(px(2.))
            .child(space)
            .child(page)
            .child(folder)
            .child(pdf)
            .child(open_folder)
            .into_any_element()
    }

    /// Opens the inline search field with the keys in it.
    #[allow(dead_code)]
    fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.search.focus_handle(cx), cx);
        cx.notify();
    }

    /// What the bar just did, as a small card floating at the bottom-right
    /// of the window, over the page, so nothing in the bar moves for it.
    /// A brief one goes by itself after a few seconds; one with Undo after
    /// its own time; an export's stays until it is closed.
    fn notice_line(
        &mut self,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let notice = self.notice.as_ref()?;
        if let Notice::Brief(text) = notice
            && self.toast_seen.as_deref() != Some(text.as_str())
        {
            self.toast_seen = Some(text.clone());
            self.toast_token += 1;
            let token = self.toast_token;
            cx.spawn(async move |page, cx| {
                cx.background_executor().timer(BRIEF_FOR).await;
                let _ = page.update(cx, |page, cx| {
                    if page.toast_token == token && matches!(page.notice, Some(Notice::Brief(_))) {
                        page.clear_notice(cx);
                    }
                });
            })
            .detach();
        }
        let notice = self.notice.as_ref()?;
        let undoes = matches!(notice, Notice::Undo { .. });
        let text = notice.text().to_owned();
        let dismiss = self.controls.handle(Control::NoticeDismiss, cx);
        let undo = self.controls.handle(Control::Undo, cx);
        let (hover, accent) = (theme.hover, theme.accent);
        let undo = undoes.then(|| {
            div()
                .id("notice-undo")
                .track_focus(&undo)
                .role(Role::Button)
                .aria_label("Undo")
                .relative()
                .flex()
                .flex_none()
                .items_center()
                .h(px(28.))
                .px(px(10.))
                .rounded(px(6.))
                .border_1()
                .border_color(gpui::transparent_black())
                .text_size(px(13.))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme.accent)
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .focus_visible(move |s| s.border_color(accent))
                .child("Undo")
                .child(probe("notice-undo", 0))
                .on_click(cx.listener(|page, _, window, cx| {
                    if let Some(Notice::Undo { undo, .. }) = page.notice.take() {
                        page.undo_tree(undo, window, cx);
                    }
                    if page.controls.focused(window) == Some(Control::Undo) {
                        window.focus(&page.list_focus, cx);
                    }
                    page.show_next(cx);
                }))
        });
        let close = div()
            .id("notice-dismiss")
            .track_focus(&dismiss)
            .role(Role::Button)
            .aria_label("Dismiss")
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(28.))
            .rounded(px(6.))
            .border_1()
            .border_color(gpui::transparent_black())
            .font_family(CAPTION_FONT)
            .text_size(px(9.))
            .text_color(theme.muted)
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .focus_visible(move |s| s.border_color(accent))
            .child(GLYPH_CLOSE)
            .child(probe("notice-dismiss", 0))
            .on_click(cx.listener(|page, _, window, cx| {
                if page.controls.focused(window) == Some(Control::NoticeDismiss) {
                    window.focus(&page.list_focus, cx);
                }
                page.clear_notice(cx);
            }));
        let card = div()
            .id("notes-toast")
            .cursor_pointer()
            .on_click(|_, _, cx| cx.stop_propagation())
            .occlude()
            .relative()
            .flex()
            .items_center()
            .gap(px(4.))
            .max_w(px(460.))
            .min_h(px(40.))
            .py(px(4.))
            .pl(px(14.))
            .pr(px(6.))
            .rounded(px(8.))
            .bg(theme.raised)
            .border_1()
            .border_color(theme.border)
            .shadow_md()
            .text_size(px(13.))
            .text_color(theme.text)
            .child(probe("filter-notice", 0))
            .child(div().flex_1().min_w_0().mr(px(8.)).child(text))
            .children(undo)
            .child(close);
        let size = window.viewport_size();
        Some(
            gpui::deferred(
                gpui::anchored()
                    .position(gpui::point(
                        size.width - px(TOAST_MARGIN.0),
                        size.height - px(TOAST_MARGIN.1),
                    ))
                    .anchor(Anchor::BottomRight)
                    .child(card),
            )
            .with_priority(1)
            .into_any_element(),
        )
    }

    /// What the bar says when it lists nothing.
    fn empty_text(&self, library: &AppLibrary) -> &'static str {
        if self.filter.trash && !self.filter.narrows_beyond_trash() {
            "The Trash is empty."
        } else if library.notes(&NoteFilter::default()).is_empty() && !self.filter.trash {
            "No notes yet. Make one with +."
        } else if !self.filter.query.trim().is_empty() {
            "No note's name holds that."
        } else {
            "No notes match the filters."
        }
    }

    /// Schedules background cleanup of orphaned image files after one or more
    /// trashed notes are permanently removed.
    fn clean_unused_images(&self, cx: &mut Context<Self>) {
        let Some(data_dir) = cx
            .try_global::<crate::pdf::PdfDataDir>()
            .map(|dir| dir.0.clone())
        else {
            return;
        };
        let writer = self.store.clone();
        cx.background_executor()
            .spawn(async move {
                let _ = writer.remove_unused_images(&data_dir);
            })
            .detach();
    }

    /// The Trash's line over its list: its name and count, and Empty…,
    /// which asks on the same line.
    fn trash_header(&mut self, count: usize, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let (hover, accent, red) = (theme.hover, theme.accent, theme.ink_red);
        let empty_handle = self.controls.handle(Control::EmptyTrash, cx);
        let cancel_handle = self.controls.handle(Control::EmptyTrashCancel, cx);
        let armed = self.empty_trash_armed && count > 0;
        let empty_all = cx.listener(|page, _, _, cx| {
            if !page.empty_trash_armed {
                page.empty_trash_armed = true;
                page.delete_armed = None;
                cx.notify();
                return;
            }
            page.empty_trash_armed = false;
            page.delete_armed = None;
            let now = Clock::now(cx);
            let purged = page.library.update(cx, |library, cx| {
                let purged = library.empty_trash(now);
                cx.notify();
                purged
            });
            for hash in purged.freed_pdfs {
                crate::pdf::remove_copy_file(hash, page.library.clone(), cx);
            }
            if purged.spaces > 0 {
                page.clean_unused_images(cx);
            }
        });
        let small = |id: &'static str| {
            div()
                .id(id)
                .relative()
                .flex()
                .flex_none()
                .items_center()
                .h(px(22.))
                .px(px(8.))
                .rounded(px(5.))
                .border_1()
                .text_size(px(11.5))
                .cursor_pointer()
        };
        let line = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.))
            .h(px(32.))
            .pl(px(12.))
            .pr(px(8.))
            .border_b_1()
            .border_color(theme.edge);
        if armed {
            line.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(red)
                    .child(format!("Delete all {count} for good?")),
            )
            .child(
                small("trash-empty-cancel")
                    .track_focus(&cancel_handle)
                    .role(Role::Button)
                    .aria_label("Cancel emptying Trash")
                    .border_color(theme.border)
                    .bg(theme.surface)
                    .text_color(theme.text)
                    .hover(move |s| s.bg(hover))
                    .focus_visible(move |s| s.border_color(accent))
                    .child("Cancel")
                    .cursor_pointer()
                    .on_click(cx.listener(|page, _, _, cx| {
                        page.empty_trash_armed = false;
                        cx.notify();
                    })),
            )
            .child(
                small("trash-empty")
                    .track_focus(&empty_handle)
                    .role(Role::Button)
                    .aria_label(format!("Delete all {count} for good"))
                    .border_color(red)
                    .bg(red)
                    .text_color(theme.background)
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .hover(|s| s.opacity(0.9))
                    .focus_visible(move |s| s.border_color(theme.text))
                    .child("Delete")
                    .child(probe("trash-empty", 0))
                    .cursor_pointer()
                    .on_click(empty_all),
            )
            .into_any_element()
        } else {
            line.child(
                div()
                    .text_size(px(12.5))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(theme.text)
                    .child("Trash"),
            )
            .child(
                div()
                    .flex_1()
                    .text_size(px(12.))
                    .text_color(theme.faint)
                    .child(count.to_string()),
            )
            .when(count > 0, |line| {
                line.child(
                    small("trash-empty")
                        .track_focus(&empty_handle)
                        .role(Role::Button)
                        .aria_label("Empty Trash")
                        .border_color(gpui::transparent_black())
                        .text_color(theme.muted)
                        .hover(move |s| s.bg(red.opacity(0.12)).text_color(red))
                        .focus_visible(move |s| s.border_color(accent))
                        .child("Empty\u{2026}")
                        .child(probe("trash-empty", 0))
                        .cursor_pointer()
                        .on_click(empty_all),
                )
            })
            .into_any_element()
        }
    }

    /// A trashed row's Delete: the first press asks on the row, the second
    /// deletes the note for good.
    fn trash_delete_click(&mut self, id: SpaceId, cx: &mut Context<Self>) {
        if self.delete_armed != Some(id) {
            self.delete_armed = Some(id);
            self.empty_trash_armed = false;
            cx.notify();
            return;
        }
        self.delete_armed = None;
        let now = Clock::now(cx);
        let freed = self.library.update(cx, |library, cx| {
            let freed = library.delete_space_for_good(id, now);
            cx.notify();
            freed
        });
        if let Ok(freed_hash) = freed {
            if let Some(hash) = freed_hash {
                crate::pdf::remove_copy_file(hash, self.library.clone(), cx);
            }
            self.clean_unused_images(cx);
        }
    }

    /// The bar's foot: one line with Study due cards, for someone who has
    /// cards, and the Trash, which shows and leaves the Trash.
    fn bar_foot(&mut self, count: usize, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let (hover, accent) = (theme.hover, theme.accent);
        let in_trash = self.filter.trash;
        let foot_button = |id: &'static str, handle: &FocusHandle, label: String| {
            div()
                .id(id)
                .track_focus(handle)
                .role(Role::Button)
                .aria_label(label)
                .relative()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(6.))
                .h(px(26.))
                .px(px(8.))
                .rounded(px(6.))
                .border_1()
                .border_color(gpui::transparent_black())
                .text_size(px(12.))
                .text_color(theme.muted)
                .cursor_pointer()
                .hover(move |s| s.bg(hover).text_color(theme.text))
                .focus_visible(move |s| s.border_color(accent))
        };
        let glyph = |glyph: &'static str| {
            div()
                .font_family(CAPTION_FONT)
                .text_size(px(12.))
                .child(glyph)
        };
        let study = self.library.read(cx).has_cards().then(|| {
            let handle = self.controls.handle(Control::StudyDue, cx);
            foot_button("notes-study-due", &handle, "Study due cards".to_owned())
                .child(glyph(GLYPH_STUDY))
                .child("Study")
                .child(probe("notes-study-due", 0))
                .cursor_pointer()
                .on_click(cx.listener(|page, _, window, cx| {
                    page.popover = None;
                    page.start_due_review(window, cx);
                }))
        });
        let trash = {
            let handle = self.controls.handle(Control::TrashToggle, cx);
            let label = if count > 0 {
                format!("Trash, {count}")
            } else {
                "Trash".to_owned()
            };
            foot_button("notes-trash-toggle", &handle, label)
                .when(in_trash, |b| b.bg(theme.selected).text_color(theme.text))
                .child(glyph(GLYPH_TRASH))
                .child("Trash")
                .when(count > 0, |b| {
                    b.child(
                        div()
                            .text_size(px(11.))
                            .text_color(theme.faint)
                            .child(count.to_string()),
                    )
                })
                .child(probe("notes-trash-toggle", 0))
                .cursor_pointer()
                .on_click(cx.listener(|page, _, _, cx| {
                    page.filter.trash = !page.filter.trash;
                    page.delete_armed = None;
                    page.empty_trash_armed = false;
                    page.clear_notice(cx);
                    page.popover = None;
                    cx.notify();
                }))
        };
        let both = study.is_some();
        div()
            .flex()
            .flex_none()
            .items_center()
            .px(px(6.))
            .py(px(4.))
            .border_t_1()
            .border_color(theme.border)
            .children(study)
            .when(both, |foot| foot.child(div().flex_1()))
            .child(trash)
            .into_any_element()
    }

    /// The listed notes, `ids`, of which it only reads the rows in view.
    fn list(
        &self,
        ids: Rc<[SpaceId]>,
        empty: Option<&'static str>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let Some(empty) = empty
            && self.filter.trash
            && !self.filter.narrows_beyond_trash()
        {
            return div()
                .flex()
                .flex_col()
                .flex_1()
                .items_center()
                .pt(px(24.))
                .text_size(px(12.))
                .text_color(theme.faint)
                .child(
                    div()
                        .relative()
                        .child(probe("spaces-empty", 0))
                        .child(empty),
                )
                .into_any_element();
        }
        if let Some(empty) = empty {
            let clear = self.narrows().then(|| {
                text_button("filter-clear", "Clear the filters".to_owned(), theme)
                    .relative()
                    .child(probe("filter-clear", 0))
                    .cursor_pointer()
                    .on_click(cx.listener(|page, _, window, cx| {
                        page.clear_filters();
                        window.focus(&page.list_focus, cx);
                        cx.notify();
                    }))
            });
            return div()
                .flex()
                .flex_col()
                .flex_1()
                .items_start()
                .gap(px(4.))
                .px(px(12.))
                .py(px(8.))
                .text_size(px(12.))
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
        let trash = self.filter.trash;
        let list_id = if trash { "spaces-trash" } else { "spaces" };
        let list = uniform_list(
            list_id,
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
                    .map(|(k, row)| page.row(first + k, row, trash, &theme, window, cx))
                    .collect()
            }),
        )
        .track_scroll(&self.list_scroll)
        .key_context(keys::ITEMS)
        .flex_1();
        crate::autoscroll::list(
            list,
            |page: &mut Self| &mut page.auto,
            |page| page.list_scroll.0.borrow().base_handle.clone(),
            cx,
        )
        .into_any_element()
    }

    pub(crate) fn clear_filters(&mut self) {
        let sort = self.filter.sort;
        let query = std::mem::take(&mut self.filter.query);
        self.filter = NoteFilter {
            sort,
            query,
            ..NoteFilter::default()
        };
        self.changed_by_ai = None;
    }

    fn row(
        &mut self,
        ix: usize,
        row: RowData,
        trash: bool,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = row.id;
        let hover = theme.hover;
        if trash {
            let keys = self.row_keys(id, cx);
            let kind = layout_label(row.layout);
            let name = format!("{}, {kind}", row.title);
            let today = Clock::today(cx);
            let left = row.trashed_at.map(|at| days_left(at, today));
            let armed = self.delete_armed == Some(id);
            let (accent, red, green) = (theme.accent, theme.ink_red, theme.ink_green);
            let place = {
                let library = self.library.read(cx);
                library
                    .space_folder(id)
                    .map(|folder| library.folder_path(folder).replace('/', " / "))
            };
            let tip = TrashTip {
                title: row.title.clone(),
                kind: kind.into(),
                place,
                deleted: row.trashed_at.map(platform::local_day),
                left,
            };
            let icon_button = |key: &'static str,
                               glyph: &'static str,
                               label: &'static str,
                               tint: gpui::Hsla| {
                keys::keep_keys_on_click(keys::tab_stop(div().id(key), Role::Button, label, theme))
                    .relative()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(22.))
                    .rounded(px(5.))
                    .border_1()
                    .border_color(gpui::transparent_black())
                    .font_family(CAPTION_FONT)
                    .text_size(px(11.))
                    .text_color(theme.muted)
                    .cursor_pointer()
                    .hover(move |s| s.bg(tint.opacity(0.16)).text_color(tint))
                    .focus_visible(move |s| s.border_color(accent))
                    .tooltip(move |_, cx| cx.new(|_| bar_tree::IconTip(label)).into())
                    .child(glyph)
            };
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
                .relative()
                .group(TRASH_ROW)
                .child(probe("space-row", ix))
                .flex()
                .items_center()
                .gap(px(8.))
                .h(px(TRASH_ROW_HEIGHT))
                .w_full()
                .pl(px(8.))
                .pr(px(4.))
                .rounded(px(6.))
                .text_size(px(13.));
            let line = if armed {
                line.bg(red.opacity(0.1))
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.))
                            .text_color(red)
                            .child("Delete for good?")
                            .child(probe("row-title", ix)),
                    )
                    .child(
                        div()
                            .id("delete-cancel")
                            .flex()
                            .flex_none()
                            .items_center()
                            .h(px(22.))
                            .px(px(7.))
                            .rounded(px(5.))
                            .text_size(px(11.5))
                            .text_color(theme.muted)
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover).text_color(theme.text))
                            .child("Cancel")
                            .on_click(cx.listener(|page, _, _, cx| {
                                cx.stop_propagation();
                                page.delete_armed = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        keys::keep_keys_on_click(keys::tab_stop(
                            div().id("delete-for-good"),
                            Role::Button,
                            "Delete for good",
                            theme,
                        ))
                        .relative()
                        .flex()
                        .flex_none()
                        .items_center()
                        .h(px(22.))
                        .px(px(8.))
                        .rounded(px(5.))
                        .border_1()
                        .border_color(red)
                        .bg(red)
                        .text_size(px(11.5))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme.background)
                        .cursor_pointer()
                        .hover(|s| s.opacity(0.9))
                        .child("Delete")
                        .child(probe("row-delete", ix))
                        .on_click(cx.listener(move |page, _, _, cx| {
                            cx.stop_propagation();
                            page.trash_delete_click(id, cx);
                        })),
                    )
            } else {
                // Its last days show beside the name; Restore and Delete
                // show over the row's end under the pointer or the keys.
                let soon = left.filter(|left| *left <= 3).map(|left| {
                    div()
                        .flex_none()
                        .text_size(px(11.))
                        .text_color(theme.warning_text)
                        .child(if left <= 0 {
                            "today".to_owned()
                        } else {
                            format!("{left}d")
                        })
                });
                let shown = keys.contains_focused(window, cx);
                let restore = icon_button("restore", GLYPH_RESTORE, "Restore", green)
                    .child(probe("row-restore", ix))
                    .cursor_pointer()
                    .on_click(cx.listener(move |page, _, _, cx| {
                        cx.stop_propagation();
                        page.delete_armed = None;
                        page.edit(cx, |library, now| library.restore_space(id, now));
                        page.restored(id, cx);
                    }));
                let delete = icon_button("delete-for-good", GLYPH_TRASH, "Delete for good", red)
                    .child(probe("row-delete", ix))
                    .cursor_pointer()
                    .on_click(cx.listener(move |page, _, _, cx| {
                        cx.stop_propagation();
                        page.trash_delete_click(id, cx);
                    }));
                line.hover(move |s| s.bg(hover))
                    .child(
                        div()
                            .flex_none()
                            .w(px(14.))
                            .font_family(CAPTION_FONT)
                            .text_size(px(12.))
                            .text_color(theme.faint)
                            .child(layout_glyph(row.layout)),
                    )
                    .child(
                        div()
                            .id("trash-title")
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(theme.muted)
                            .tooltip(move |_, cx| cx.new(|_| tip.clone()).into())
                            .child(row.title)
                            .child(probe("row-title", ix)),
                    )
                    .children(soon)
                    .child(
                        div()
                            .absolute()
                            .right(px(4.))
                            .top_0()
                            .bottom_0()
                            .flex()
                            .items_center()
                            .opacity(if shown { 1. } else { 0. })
                            .group_hover(TRASH_ROW, |s| s.opacity(1.))
                            .child(
                                div().rounded(px(5.)).bg(theme.background).child(
                                    div()
                                        .flex()
                                        .gap(px(2.))
                                        .pl(px(6.))
                                        .rounded(px(5.))
                                        .bg(hover)
                                        .child(restore)
                                        .child(delete),
                                ),
                            ),
                    )
            };
            return div().px(px(6.)).py(px(1.)).child(line).into_any_element();
        }
        let shown = row.tags.len().min(ROW_CHIPS);
        let more = row.tags.len() - shown;
        let kind = layout_label(row.layout);
        // On hover, show a rich colored tooltip with the full title, kind, star, and colored tag pills.
        let tip = RowTip {
            title: row.title.clone(),
            kind,
            star: row.star,
            tags: row.tags.clone(),
        };
        // Vertical multi-color left spine matching the note's tags.
        let spine = (!row.tags.is_empty()).then(|| {
            let colors: Vec<gpui::Hsla> = row
                .tags
                .iter()
                .take(4)
                .map(|(_, color)| theme.tag_dot(*color))
                .collect();
            div()
                .absolute()
                .left(px(4.))
                .top(px(6.))
                .bottom(px(6.))
                .w(px(3.))
                .flex()
                .flex_col()
                .gap(px(1.5))
                .children(
                    colors
                        .into_iter()
                        .map(|dot| div().flex_1().w_full().rounded(px(2.)).bg(dot)),
                )
        });
        // Second line: colored tag pills below the title so titles never crush.
        let second_line = if row.tags.is_empty() {
            div()
                .flex()
                .items_center()
                .pl(px(20.))
                .text_size(px(10.))
                .text_color(theme.faint)
                .child(kind)
                .into_any_element()
        } else {
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .pl(px(20.))
                .overflow_hidden()
                .children(row.tags.into_iter().take(ROW_CHIPS).map(|(name, color)| {
                    let (fill, text) = theme.tag(color);
                    div()
                        .flex_none()
                        .max_w(px(74.))
                        .h(px(16.))
                        .px(px(6.))
                        .rounded(px(7.))
                        .bg(fill)
                        .text_size(px(9.5))
                        .line_height(px(16.))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(text)
                        .truncate()
                        .child(format!("#{name}"))
                }))
                .when(more > 0, |chips| {
                    chips.child(
                        div()
                            .flex_none()
                            .text_size(px(9.5))
                            .text_color(theme.faint)
                            .child(format!("+{more}")),
                    )
                })
                .into_any_element()
        };
        let renaming = self.row_rename_field(id);
        let drag_name = row.title.clone();
        let name = format!("{}, {kind}", row.title);
        let title = match renaming.clone() {
            Some(field) => self.row_rename(field, cx),
            None => div()
                .relative()
                .flex_1()
                .min_w_0()
                .text_size(px(12.5))
                .font_weight(gpui::FontWeight::MEDIUM)
                .truncate()
                .child(row.title)
                .child(probe("row-title", ix))
                .into_any_element(),
        };
        let keys = self.row_keys(id, cx);
        let open = self.library.read(cx).ui().open_space() == Some(id)
            && self.library.read(cx).ui().page() == Page::Spaces;
        let star = row.star;
        let muted = theme.muted;
        let row_star = div()
            .id(SharedString::from(format!("star-{id}")))
            .role(Role::Button)
            .aria_label(if star { "Unstar" } else { "Star" })
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(20.))
            .rounded(px(4.))
            .font_family(CAPTION_FONT)
            .text_size(px(10.))
            .text_color(if star {
                theme.accent
            } else {
                gpui::transparent_black()
            })
            .when(!star, |s| {
                s.group_hover(row_menu::ROW_GROUP, move |s| s.text_color(muted))
            })
            .child(if star { GLYPH_STAR_FILLED } else { GLYPH_STAR })
            .hover(move |s| s.bg(hover))
            .child(probe("row-star", ix))
            .cursor_pointer()
            .on_click(cx.listener(move |page, _, _, cx| {
                cx.stop_propagation();
                page.edit(cx, |library, _| {
                    let _ = library.set_favorite(id, !star);
                })
            }))
            .into_any_element();

        let top_line = div()
            .flex()
            .items_center()
            .gap(px(5.))
            .min_w_0()
            .child(
                div()
                    .flex_none()
                    .w(px(15.))
                    .font_family(CAPTION_FONT)
                    .text_size(px(11.5))
                    .text_color(theme.faint)
                    .child(layout_glyph(row.layout)),
            )
            .child(title)
            .when(self.library.read(cx).pdf_behind(id), |line| {
                line.child(
                    div()
                        .relative()
                        .flex_none()
                        .size(px(7.))
                        .rounded(px(4.))
                        .bg(theme.accent)
                        .child(probe("row-behind", ix)),
                )
            })
            .when(row.linked, |line| {
                line.child(
                    div()
                        .relative()
                        .flex_none()
                        .font_family(CAPTION_FONT)
                        .text_size(px(10.5))
                        .text_color(theme.muted)
                        .child(GLYPH_LINK)
                        .child(probe("row-linked", ix)),
                )
            })
            .child(row_star)
            .child(self.row_more(ix, id, row.star, theme, window, cx));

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
            .flex_col()
            .justify_center()
            .gap(px(2.5))
            .h(px(ROW_HEIGHT))
            .w_full()
            .pl(px(12.))
            .pr(px(4.))
            .rounded(px(7.))
            .border_1()
            .border_color(gpui::transparent_black())
            .when(open, |line| line.bg(theme.selected))
            .when(renaming.is_none(), |line| {
                line.tooltip(move |_, cx| cx.new(|_| tip.clone()).into())
            })
            .children(spine)
            .child(top_line)
            .child(second_line)
            .hover(move |s| s.bg(hover))
            .on_mouse_down(
                gpui::MouseButton::Right,
                cx.listener(move |page, _, window, cx| {
                    // Or the press would take the keys from the menu.
                    window.prevent_default();
                    page.open_row_menu(id, window, cx)
                }),
            )
            .when(renaming.is_none(), |line| {
                let workspace = self.workspace.downgrade();
                let drag = crate::tabs::NoteDrag {
                    tab: crate::tabs::Tab::Note(id),
                    name: drag_name.clone(),
                    from_row: true,
                };
                line.on_click(
                    cx.listener(move |page, _, window, cx| page.open_note(id, window, cx)),
                )
                // A row drags as a tab does: onto the strip or the page.
                .on_drag(drag, move |drag, _, _, cx| {
                    crate::tabs::start_drag(&workspace, drag, cx)
                })
            });
        div().px(px(6.)).py(px(1.)).child(line).into_any_element()
    }

    /// A pane's note, with the same look in either pane. The pane with the
    /// keys draws the open note with all it holds; the other draws its note
    /// passive, and a click in it gives it the keys.
    pub fn note_pane(
        &mut self,
        id: SpaceId,
        keyed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = *cx.global::<Theme>();
        let library = self.library.read(cx);
        let Some(space) = library.space(id).cloned() else {
            return div().flex_1().into_any_element();
        };
        self.passive = !(keyed && library.ui().open_space() == Some(id));
        let pane = self.open_space_panel(&space, &theme, window, cx);
        self.passive = false;
        pane
    }

    /// Which of two probes of one name this pane's are: 0 in the pane with
    /// the keys, 1 in the other.
    fn nth(&self) -> usize {
        usize::from(self.passive)
    }

    fn open_space_panel(
        &mut self,
        space: &Space,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = space.id();
        let passive = self.passive;
        // Typing doesn't always tell the library's observers, so the name
        // that follows the first line catches up as the page draws.
        if !passive
            && self.title_shows == Some(id)
            && !self.title.focus_handle(cx).is_focused(window)
        {
            let name = space.title().map_or("", |title| title.as_str());
            if self.title.read(cx).text() != name {
                let name = name.to_owned();
                self.title.update(cx, |field, cx| field.set_text(&name, cx));
            }
        }
        if !passive {
            self.observe_space_tags(space, window, cx);
        }
        let linked = self.linked_tasks(id, cx);
        let sessions = self.linked_sessions(id, cx);
        let count = linked.len() + sessions.len();
        let open = count > 0 && self.linked_open.contains(&id);
        let linked_from = self.library.read(cx).linked_from(id);
        let from_open = !linked_from.is_empty() && !open && self.linked_from_open.contains(&id);
        self.details.linked = linked_from.len();
        if !passive {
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
        }
        let workspace = self.workspace.read(cx);
        let pdf = workspace.pdf_view(id);
        let head = match space.layout() {
            Layout::Pages => workspace.editor(id).and_then(|editor| {
                let (_, width, zoom) = editor.read(cx).sheet_head()?;
                Some((editor, width, zoom))
            }),
            Layout::Canvas | Layout::Pdf => None,
        };
        // A new editor lays its sheet out in its first frame, and the name
        // over the sheet needs that, so the page draws again next frame.
        if head.is_some() || space.layout() != Layout::Pages || workspace.editor(id).is_none() {
            self.head_waits = 0;
        } else if self.head_waits < 3 {
            self.head_waits += 1;
            window.request_animation_frame();
        }
        let body = match (workspace.editor(id), workspace.load_failure(id)) {
            _ if pdf.is_some() => div()
                .flex()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .children(pdf)
                .into_any_element(),
            (Some(editor), _) => div()
                .flex()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .bg(theme.surface)
                .child(editor)
                .into_any_element(),
            (None, Some(reason)) => card(
                "This document can't be opened",
                reason.to_owned().into(),
                theme,
            ),
            (None, None) => card(
                layout_label(space.layout()),
                "Opening the document.".into(),
                theme,
            ),
        };
        let title = display_title(space).to_string();
        let study = self.review_button(id, title, theme, window, cx);
        let (study_keys, study_face) = match study {
            Some(study) => (Some(study.keys), study.face),
            None => (None, None),
        };
        let overlay = if passive {
            None
        } else {
            self.review_overlay(theme, window, cx)
        };
        // The `...` holds Link to a task, and its picker opens under it.
        let more = self.note_more(space, theme, cx);
        // With the bar folded, the pane with the keys shows what the bar
        // would, as a tag the head row just took off, with Undo.
        let toast = (!passive && !self.workspace.read(cx).bar_open())
            .then(|| self.notice_line(theme, window, cx))
            .flatten();
        let in_session = self.library.read(cx).timer().run().is_some();
        let chips_right = CHIPS_RIGHT
            + match in_session {
                true => crate::session::TIMER_WIDTH + 6.,
                false => 0.,
            };
        // The notes that link here, beside the tasks and sessions that do.
        let from_count = linked_from.len();
        let from_chip = (from_count > 0).then(|| {
            let label = match from_count {
                1 => "Linked from 1 note".to_owned(),
                n => format!("Linked from {n} notes"),
            };
            button("linked-from", label, theme)
                .relative()
                .flex()
                .items_center()
                .h(px(28.))
                .py(px(0.))
                .rounded(px(8.))
                .bg(theme.raised)
                .text_color(theme.muted)
                .when(from_open, |button| button.bg(theme.selected))
                .child(probe("linked-from", usize::from(passive)))
                .cursor_pointer()
                .on_click(cx.listener(move |page, _, _, cx| {
                    if !page.linked_from_open.remove(&id) {
                        page.linked_from_open.insert(id);
                        page.linked_open.remove(&id);
                    }
                    cx.notify();
                }))
        });
        let linked_chip = (count > 0).then(|| {
            button("linked", "Linked", theme)
                .relative()
                .flex()
                .items_center()
                .h(px(28.))
                .py(px(0.))
                .gap(px(6.))
                .rounded(px(8.))
                .bg(theme.raised)
                .when(open, |button| button.bg(theme.selected))
                .child(div().text_color(theme.muted).child(count.to_string()))
                .child(probe("space-linked", usize::from(passive)))
                .cursor_pointer()
                .on_click(cx.listener(move |page, _, _, cx| {
                    if !page.linked_open.remove(&id) {
                        page.linked_open.insert(id);
                        page.linked_from_open.remove(&id);
                    }
                    cx.notify();
                }))
        });
        let controls = |element: gpui::Div, cx: &mut Context<Self>| {
            element
                .key_context(tags::CONTROLS)
                .on_action(
                    cx.listener(|page, _: &FocusNext, window, cx| page.walk(true, window, cx)),
                )
                .on_action(
                    cx.listener(|page, _: &FocusPrev, window, cx| page.walk(false, window, cx)),
                )
                .on_action(cx.listener(|page, _: &Dismiss, window, cx| page.dismiss(window, cx)))
        };
        let corner = controls(
            div()
                .absolute()
                .top(px(CORNER_TOP))
                .right(px(chips_right))
                .flex()
                .items_center()
                .gap(px(6.)),
            cx,
        )
        .children(study_keys)
        .children(study_face)
        .children(from_chip)
        .children(linked_chip);
        let more = controls(
            div().absolute().top(px(CORNER_TOP)).right(px(MORE_RIGHT)),
            cx,
        )
        .child(more);
        // A single-note review covers the sheet, and its name with it.
        let heading = match &self.reviewing {
            Some(reviewing) if !passive && !reviewing.is_multi() => None,
            _ => self.heading(space, head, theme, window, cx),
        };
        // Over the whole pane, whose top left is the body's, so the heading
        // places itself from there, as the editor's own floating parts do.
        let heading = heading.map(|heading| {
            let width = self.pane_width.clone();
            let measure = gpui::canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    let now = f32::from(bounds.size.width);
                    if (width.get() - now).abs() > 0.5 {
                        width.set(now);
                        window.refresh();
                    }
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full();
            controls(div().absolute().top_0().left_0().size_full(), cx)
                .child(measure)
                .child(heading)
        });
        div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            // Before the page's own undo: a tag just taken off comes back.
            .capture_action(cx.listener(|page, _: &crate::editor::Undo, window, cx| {
                if page.undo_untag_by_keys(window, cx) {
                    cx.stop_propagation();
                }
            }))
            .child(
                // A tab group, so the Tab walk reaches what floats over the
                // note (its head row, Study, Linked, and the `...`) before
                // the note itself, as it reached the title band's controls.
                // GPUI orders a stop outside a group before one inside it.
                div()
                    .tab_group()
                    .key_context(tags::BODY)
                    .on_action(
                        cx.listener(|page, _: &FocusPrev, window, cx| page.walk(false, window, cx)),
                    )
                    .relative()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .child(body)
                    .when(open, |row| {
                        // It floats over the document, under the corner's
                        // chips, so opening it never refits a note page to a
                        // narrower view.
                        row.child(
                            div()
                                .absolute()
                                .top(px(CORNER_TOP + 32.))
                                .bottom_0()
                                .right(px(44.))
                                .flex()
                                .flex_col()
                                .p(px(8.))
                                .child(self.linked_panel(id, linked, sessions, theme, window, cx)),
                        )
                    })
                    .when(from_open, |row| {
                        row.child(
                            div()
                                .absolute()
                                .top(px(CORNER_TOP + 32.))
                                .bottom_0()
                                .right(px(44.))
                                .flex()
                                .flex_col()
                                .p(px(8.))
                                .child(self.linked_from_panel(id, linked_from, theme, cx)),
                        )
                    })
                    .children(overlay),
            )
            // Where the note's name was: it tells a replay that the note
            // shows, from the pane's top-left corner.
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size(px(8.))
                    .child(probe("note-name", usize::from(passive))),
            )
            .children(heading)
            .child(corner)
            .child(more)
            .children(toast)
            .into_any_element()
    }

    /// What floats at the top of the pane's note: on a note page, its name,
    /// then its head row of tags and details, at the head of the first
    /// sheet of `head`'s editor, `head`'s width wide at its zoom. While the
    /// note is renamed, the field takes the name's place, or the pane's top
    /// left on a note space or a PDF.
    fn heading(
        &mut self,
        space: &Space,
        head: Option<(Entity<DocumentEditor>, gpui::Pixels, f32)>,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let named = !space.auto_title() && space.title().is_some();
        // Only the pane with the keys renames; the other keeps its name.
        let renaming = self.renaming && !self.passive;
        let field = renaming.then(|| {
            // As wide as the name, and no wider than the room there is,
            // where a longer name scrolls.
            let wide = rename_width(self.title.read(cx).text(), window);
            div()
                .relative()
                .flex_shrink(1.)
                .min_w(px(160.))
                .max_w_full()
                .w(wide)
                .child(self.title.clone())
                .child(probe("note-rename", 0))
                .into_any_element()
        });
        let Some((editor, width, zoom)) = head else {
            // A note space or a PDF, or a page still opening.
            if space.layout() == Layout::Canvas {
                let title_row = if let Some(field) = field {
                    field
                } else {
                    let title: SharedString = if named {
                        display_title(space)
                    } else {
                        "Untitled".into()
                    };
                    let label = if named {
                        format!("{title}. Click to rename")
                    } else {
                        "Untitled. Click to add a title".to_owned()
                    };
                    let hover = theme.hover;
                    let muted = theme.muted;
                    let space_id = space.id();
                    keys::keep_keys_on_click(div().id("canvas-heading"))
                        .occlude()
                        .role(Role::Heading)
                        .aria_label(label)
                        .relative()
                        .flex()
                        .items_center()
                        .h(px(32.))
                        .min_w_0()
                        .max_w(px(360.))
                        .px(px(8.))
                        .rounded(px(6.))
                        .text_size(px(16.5))
                        .font_weight(if named {
                            gpui::FontWeight::SEMIBOLD
                        } else {
                            gpui::FontWeight::NORMAL
                        })
                        .text_color(if named { theme.text } else { theme.faint })
                        .hover(move |s| {
                            let s = s.bg(hover);
                            if named { s } else { s.text_color(muted) }
                        })
                        .cursor_text()
                        .truncate()
                        .child(title)
                        .child(probe("note-heading", self.nth()))
                        .on_click(cx.listener(move |page, _, window, cx| {
                            page.rename_from_heading(space_id, window, cx)
                        }))
                        .into_any_element()
                };
                let renaming_now = renaming;
                let (top, room) = self.canvas_head_room();
                if !self.canvas_head_open && !renaming_now {
                    return Some(self.folded_canvas_head(space, named, top, room, theme, cx));
                }
                // The same quiet row as a note page's, in the title chip.
                let head_row = self.head_row(space, 1.0, false, true, theme, window, cx);
                let fold = (!renaming_now).then(|| {
                    let hover = theme.hover;
                    keys::keep_keys_on_click(div().id("canvas-head-fold"))
                        .occlude()
                        .role(Role::Button)
                        .aria_label("Fold the title and tags")
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(24.))
                        .rounded(px(6.))
                        .font_family(CAPTION_FONT)
                        .text_size(px(10.))
                        .text_color(theme.muted)
                        .hover(move |s| s.bg(hover))
                        .cursor_pointer()
                        .child("\u{E70E}")
                        .child(probe("canvas-head-fold", self.nth()))
                        .on_click(cx.listener(|page, _, _, cx| {
                            page.canvas_head_open = false;
                            cx.notify();
                        }))
                });
                return Some(
                    div()
                        .absolute()
                        .top(px(top))
                        .left(px(12.))
                        .flex()
                        .flex_col()
                        .items_start()
                        .gap(px(5.))
                        .w(px(room))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .max_w_full()
                                .min_w_0()
                                .gap(px(2.))
                                .child(title_row)
                                .children(fold),
                        )
                        .children(head_row)
                        .into_any_element(),
                );
            }
            if let Some(field) = field {
                // Across the pane, so a long name stops at its far side.
                return Some(
                    div()
                        .absolute()
                        .top(px(CORNER_TOP))
                        .left(px(12.))
                        .right(px(12.))
                        .flex()
                        .child(field)
                        .into_any_element(),
                );
            }
            return None;
        };
        let space_id = space.id();
        let has_tags = !space.tags().is_empty();
        let name = (!renaming).then(|| {
            let title: SharedString = if named {
                display_title(space)
            } else {
                "Untitled".into()
            };
            let label = if named {
                format!("{title}. Click to rename")
            } else {
                "Untitled. Click to add a title".to_owned()
            };
            let muted = theme.muted;
            keys::keep_keys_on_click(div().id("note-heading"))
                .occlude()
                .role(Role::Heading)
                .aria_label(label)
                .relative()
                .flex_shrink(1.)
                .min_w_0()
                .truncate()
                .text_size(px(HEADING_SIZE * zoom))
                .line_height(px(32. * zoom))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(if named { theme.text } else { theme.faint })
                .when(!named, |heading| {
                    heading.hover(move |s| s.text_color(muted))
                })
                .cursor_text()
                .child(title)
                .child(probe("note-heading", self.nth()))
                .on_click(cx.listener(move |page, _, window, cx| {
                    page.rename_from_heading(space_id, window, cx)
                }))
                .into_any_element()
        });
        let id = space.id();
        let painted = gpui::canvas(
            |_, _, _| {},
            move |bounds, _, _, cx| {
                crate::report::SplitReport::heading_painted(
                    cx,
                    id,
                    f32::from(bounds.origin.x),
                    f32::from(bounds.origin.y),
                )
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_0();
        // A note with no name keeps `+ Tag` beside it until it has tags.
        let inline_add_tag = (!has_tags && !named)
            .then(|| self.heading_add_tag_button(space_id, zoom, true, None, theme, cx))
            .flatten();
        // Under the name: the tags with the `+`, then a titled note's
        // details line on a row of its own (`DETAILS_ROOM`).
        let head_row = (has_tags || named)
            .then(|| self.head_row(space, zoom, true, named, theme, window, cx))
            .flatten();
        let head_height = 32. + 28. + 29. * 5. + 28.;
        let title_row = div()
            .w(width)
            .h(px(32. * zoom))
            .flex()
            .items_center()
            .gap(px(6.))
            .children(field)
            .children(name)
            .children(inline_add_tag)
            .child(painted);
        let row = div()
            .w(width)
            .flex()
            .flex_col()
            .items_start()
            .child(title_row)
            .children(head_row)
            .into_any_element();
        Some(
            SheetHead {
                editor,
                row,
                head_height,
                tag_scale: has_tags.then_some(head_scale(zoom)),
                details: named,
                drawn: (width, zoom),
                page: cx.weak_entity(),
            }
            .into_any_element(),
        )
    }

    /// A note space's corner, folded: one small pill with its title and
    /// how many tags it has. A press opens the title and tags in full.
    /// Where a note space's title sits and how wide it may be: in the top
    /// left corner, as wide as it needs short of the note's own corner at
    /// the top right. Nothing floats over the top of the note any more.
    fn canvas_head_room(&self) -> (f32, f32) {
        const LEFT: f32 = 12.;
        const WIDEST: f32 = 520.;
        // The note's corner: Study, Linked from, Linked, the timer, `...`.
        const CORNER: f32 = 300.;
        let pane = self.pane_width.get();
        if pane <= 0. {
            return (CORNER_TOP, WIDEST);
        }
        (CORNER_TOP, (pane - 2. * LEFT - CORNER).clamp(120., WIDEST))
    }

    fn folded_canvas_head(
        &mut self,
        space: &Space,
        named: bool,
        top: f32,
        room: f32,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let title: SharedString = if named {
            display_title(space)
        } else {
            "Untitled".into()
        };
        let tags = space.tags().len();
        let hover = theme.hover;
        let label = match tags {
            0 => format!("{title}. Show the title"),
            1 => format!("{title}, 1 tag. Show the title and tags"),
            n => format!("{title}, {n} tags. Show the title and tags"),
        };
        // The details line shows folded too, under the chip, as a note
        // page's shows under its name.
        let details = (!self.passive).then(|| self.details_line(space, 1.0, theme, cx));
        div()
            .absolute()
            .top(px(top))
            .left(px(12.))
            .flex()
            .flex_col()
            .items_start()
            .gap(px(4.))
            .max_w(px(room))
            .child(
                keys::keep_keys_on_click(div().id("canvas-head-open"))
                    .occlude()
                    .role(Role::Button)
                    .aria_label(label)
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .h(px(26.))
                    .max_w(px(room.min(300.)))
                    .px(px(9.))
                    .rounded(px(13.))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.raised)
                    .text_size(px(12.5))
                    .text_color(theme.muted)
                    .hover(move |s| s.bg(hover))
                    .cursor_pointer()
                    .child(div().min_w_0().truncate().child(title))
                    .when(tags > 0, |pill| {
                        pill.child(
                            div()
                                .flex_none()
                                .px(px(5.))
                                .rounded(px(7.))
                                .bg(theme.hover)
                                .text_size(px(11.))
                                .child(format!("#{tags}")),
                        )
                    })
                    .child(
                        div()
                            .flex_none()
                            .font_family(CAPTION_FONT)
                            .text_size(px(9.))
                            .child(platform::GLYPH_DOWN),
                    )
                    .child(probe("canvas-head-open", self.nth()))
                    .on_click(cx.listener(|page, _, _, cx| {
                        page.canvas_head_open = true;
                        cx.notify();
                    })),
            )
            .children(details)
            .into_any_element()
    }

    /// What sits under a note's title. On a page: its tags and the `+` that
    /// opens the tag picker, wrapping in one row, then, when `details`, the
    /// faint details line on a row of its own, with the `+` after it when
    /// there are no tags. On a note space's title chip: one row, the tags,
    /// then the details text and the `+`. Each tag's `×`, in its dot's
    /// place, and the `+` show only while the pointer is on the row that
    /// holds the `+`, or while a control in it has the keys by the keyboard
    /// or the picker is open. A tag's press shows the notes with it in the
    /// Notes bar.
    #[allow(clippy::too_many_arguments)]
    fn head_row(
        &mut self,
        space: &Space,
        zoom: f32,
        on_page: bool,
        details: bool,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let space_id = space.id();
        let tags: Vec<(TagId, SharedString, TagColor)> = {
            let library = self.library.read(cx);
            tags::tag_names(library, space, &BTreeSet::new())
                .into_iter()
                .map(|(id, name)| {
                    let color = library.tag(id).map_or(TagColor::Blue, |tag| tag.color());
                    (id, name, color)
                })
                .collect()
        };
        let passive = self.passive;
        if tags.is_empty() && !details && passive {
            return None;
        }
        let picking = self
            .popover
            .as_ref()
            .is_some_and(|p| p.heading_picker(space_id).is_some());
        let keyed = window.last_input_was_keyboard()
            && matches!(
                self.controls.focused(window),
                Some(Control::HeadingTagAdd | Control::DetailsLine)
            );
        let awake = !passive && (picking || keyed);
        // Whether the `×`s show: the row is awake, or the pointer was on it
        // when the page last drew.
        let shown = awake || (!passive && self.head_hovered == Some(space_id));
        let scale = head_scale(zoom);
        let pill_h = 24. * scale;
        let text_sz = 12.5 * scale;
        let dot_sz = 7. * scale;
        let slot = 14. * scale;
        let pills: Vec<AnyElement> = tags
            .iter()
            .enumerate()
            .map(|(ix, (tag_id, name, color))| {
                let tag_id = *tag_id;
                let (fill_bg, fg) = theme.tag(*color);
                let dot = div()
                    .flex_none()
                    .size(px(dot_sz))
                    .rounded(px(dot_sz * 0.5))
                    .bg(theme.tag_dot(*color))
                    .when(!passive && awake, |dot| dot.opacity(0.))
                    .when(!passive && !awake, |dot| {
                        dot.group_hover(HEAD_ROW_GROUP, |s| s.opacity(0.))
                    });
                // The `×` takes the dot's place, so the tag keeps its size.
                // It is only as big as its glyph, and it takes a press only
                // while it shows, so a press on the tag's edge filters.
                let untag = (!passive).then(|| {
                    let glyph = div()
                        .id(SharedString::from(format!("note-head-untag-{tag_id}")))
                        .role(Role::Button)
                        .aria_label(SharedString::from(format!("Remove #{name}")))
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .size(px(UNTAG_SIZE * scale))
                        .font_family(CAPTION_FONT)
                        .text_size(px(8. * scale))
                        .opacity(if awake { 1. } else { 0. })
                        .when(!awake, |x| x.group_hover(HEAD_ROW_GROUP, |s| s.opacity(1.)))
                        .child(GLYPH_CLOSE);
                    let glyph = match shown {
                        false => glyph,
                        true => glyph
                            .relative()
                            .child(probe("note-head-untag", ix))
                            .hover(move |s| s.text_color(fg.opacity(0.6)))
                            .cursor_pointer()
                            .on_mouse_down(
                                gpui::MouseButton::Left,
                                cx.listener(move |page, _, window, cx| {
                                    cx.stop_propagation();
                                    window.prevent_default();
                                    page.untag_press = Some((space_id, tag_id));
                                }),
                            )
                            .on_click(cx.listener(move |page, _, _, cx| {
                                cx.stop_propagation();
                                // Only a press that began on the `×`.
                                if page.untag_press.take() == Some((space_id, tag_id)) {
                                    page.untag_from_head(space_id, tag_id, cx);
                                }
                            })),
                    };
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(glyph)
                });
                div()
                    .id(SharedString::from(format!("note-head-tag-{tag_id}")))
                    .role(Role::Button)
                    .aria_label(SharedString::from(format!("Filter by #{name}")))
                    .relative()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(2. * scale))
                    .h(px(pill_h))
                    .pl(px(5. * scale))
                    .pr(px(9. * scale))
                    .rounded(px(12. * scale))
                    .bg(fill_bg)
                    .text_size(px(text_sz))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(fg)
                    .hover(|s| s.opacity(0.9))
                    .child(
                        div()
                            .relative()
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .size(px(slot))
                            .child(dot)
                            .children(untag),
                    )
                    .child(format!("#{name}"))
                    .child(probe("note-heading-tag", ix))
                    .on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
                        window.prevent_default();
                    })
                    .cursor_pointer()
                    .on_click(cx.listener(move |page, _, _, cx| {
                        page.workspace
                            .update(cx, |workspace, cx| workspace.set_bar_open(true, cx));
                        page.filter.trash = false;
                        page.filter.favorites = false;
                        page.filter.scratch = false;
                        page.filter.tags.clear();
                        page.filter.tags.insert(tag_id);
                        page.clear_notice(cx);
                        cx.notify();
                    }))
                    .into_any_element()
            })
            .collect();
        let details = details.then(|| self.details_line(space, scale, theme, cx));
        let add =
            self.heading_add_tag_button(space_id, zoom, tags.is_empty(), Some(awake), theme, cx);
        // The row whose pointer wakes the `×`s and the `+`: the tags' row,
        // or with no tags the row the `+` sits in.
        let wakes = |row: gpui::Stateful<gpui::Div>, cx: &mut Context<Self>| {
            row.group(HEAD_ROW_GROUP).occlude().when(!passive, |row| {
                row.on_hover(cx.listener(move |page, hovered: &bool, _, cx| {
                    let now = hovered.then_some(space_id);
                    if page.head_hovered != now {
                        page.head_hovered = now;
                        cx.notify();
                    }
                }))
                // A press anywhere on the row forgets one on a `×`
                // that never let go there.
                .capture_any_mouse_down(cx.listener(|page, _, _, _| {
                    page.untag_press = None;
                }))
            })
        };
        if on_page {
            // On a page the tags and the `+` wrap in their row, and the
            // details line has a row of its own under them, with the `+`
            // after it when there are no tags.
            let has_tags = !tags.is_empty();
            let tag_row = has_tags.then(|| {
                wakes(div().id("note-heading-tags"), cx)
                    .relative()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .max_w_full()
                    .gap_x(px(6. * scale))
                    .gap_y(px(5. * scale))
                    .mt(px(4. * scale))
                    .child(probe("note-heading-tags", tags.len()))
                    .children(pills)
            });
            let (tag_row, details_add) = match tag_row {
                Some(row) => (Some(row.children(add)), None),
                None => (None, add),
            };
            let details_row = div().id("note-details-row");
            let details_row = match has_tags {
                true => details_row.occlude(),
                false => wakes(details_row, cx).child(probe("note-heading-tags", 0)),
            }
            .relative()
            .flex()
            .items_center()
            .max_w_full()
            .min_w_0()
            .gap(px(4. * scale))
            .mt(px(6. * scale))
            .h(px(22. * scale))
            .children(details.map(|details| {
                // The chevron lines up with the title's left edge.
                div().flex().min_w_0().ml(px(-4. * scale)).child(details)
            }))
            .children(details_add);
            return Some(
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .max_w_full()
                    .children(tag_row)
                    .child(details_row)
                    .into_any_element(),
            );
        }
        // The details text and the `+` wrap together, after the last tag.
        let tail = div()
            .flex()
            .items_center()
            .flex_shrink(1.)
            .min_w_0()
            .gap(px(4. * scale))
            .when(!tags.is_empty(), |tail| tail.ml(px(3. * scale)))
            .children(details)
            .children(add);
        Some(
            wakes(div().id("note-heading-tags"), cx)
                .relative()
                .flex()
                .flex_wrap()
                .items_center()
                .max_w_full()
                .gap(px(5. * scale))
                .pl(px(8.))
                .child(probe("note-heading-tags", tags.len()))
                .children(pills)
                .child(tail)
                .into_any_element(),
        )
    }

    /// Takes `tag` off `space` from its head row's `×`, and says so with
    /// Undo, which puts the tag back, made again with its colour when that
    /// was its last use.
    fn untag_from_head(&mut self, space: SpaceId, tag: TagId, cx: &mut Context<Self>) {
        let Some((name, color)) = self
            .library
            .read(cx)
            .tag(tag)
            .map(|tag| (tag.name().clone(), tag.picked_color()))
        else {
            return;
        };
        let mut removed = false;
        self.edit(cx, |library, _| {
            removed = library.untag_space(space, tag).is_ok();
        });
        if removed {
            let text = format!("Removed #{}.", name.as_str());
            self.offer_undo(text, bar_tree::TreeUndo::Untag { space, name, color }, cx);
            let rev = self.library.read(cx).shown(space).map(|doc| doc.rev());
            self.untagged = Some((space, rev));
        }
    }

    /// `Ctrl+Z` just after a tag came off the open note from its head row:
    /// the tag goes back, as the notice's Undo puts it, while that notice
    /// shows and the page hasn't changed since. After a change to the page,
    /// `Ctrl+Z` is the page's undo again. True when it put the tag back.
    fn undo_untag_by_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some((space, rev)) = self.untagged else {
            return false;
        };
        let showing = match &self.notice {
            Some(Notice::Undo {
                undo: bar_tree::TreeUndo::Untag { space: at, .. },
                ..
            }) => Some(*at),
            _ => None,
        };
        let library = self.library.read(cx);
        let open = library.ui().open_space();
        let now = library.shown(space).map(|doc| doc.rev());
        if !untag_undo_applies((space, rev), open, showing, now) {
            self.untagged = None;
            return false;
        }
        self.untagged = None;
        if let Some(Notice::Undo { undo, .. }) = self.notice.take() {
            self.undo_tree(undo, window, cx);
        }
        self.show_next(cx);
        true
    }

    /// The compact `+` / `+ Tag` button in a note's heading that opens the tag
    /// picker right below it. In the head row, `quiet` says whether the row
    /// is awake: asleep, the button shows only while the pointer is on the
    /// row or it has the keys by the keyboard. `None` beside an unnamed
    /// note's name, where it always shows.
    fn heading_add_tag_button(
        &mut self,
        space: SpaceId,
        zoom: f32,
        show_label: bool,
        quiet: Option<bool>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.passive {
            return None;
        }
        let scale = head_scale(zoom);
        let picker = self
            .popover
            .as_ref()
            .and_then(|p| p.heading_picker(space))
            .cloned();
        let typed = picker.as_ref().map(|p| tags::typed_probe(p, cx));
        let (hover, accent) = (theme.hover, theme.accent);
        let handle = self.controls.handle(Control::HeadingTagAdd, cx);
        // After the last tag it is a round `+` as tall as a tag. After the
        // details line, with no tags, it is a little lower, so the line
        // keeps its height when it shows.
        let round = quiet.is_some() && !show_label;
        let tall = if quiet.is_some() && !round { 20. } else { 24. } * scale;
        let btn = div()
            .id("note-heading-add-tag")
            // In the head row, the row blocks the mouse, so the pointer on
            // the button still counts as on the row.
            .when(quiet.is_none(), |btn| btn.occlude())
            .track_focus(&handle)
            .role(Role::Button)
            .aria_label("Add tag")
            .aria_expanded(picker.is_some())
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .gap(px(3. * scale))
            .h(px(tall))
            .when(round, |btn| btn.w(px(tall)))
            .when(!round, |btn| {
                btn.px(px(if show_label { 8. } else { 6. } * scale))
            })
            .rounded(px(tall * 0.5))
            .when(quiet == Some(false), |btn| {
                btn.opacity(0.)
                    .group_hover(HEAD_ROW_GROUP, |s| s.opacity(1.))
            })
            .border_1()
            // In the head row it shows only while the row is awake, a
            // thin ring after the tags, bare after the details line.
            .border_color(match (picker.is_some(), quiet.is_some(), round) {
                (true, _, _) => accent,
                (false, true, true) => theme.border,
                (false, true, false) => gpui::transparent_black(),
                (false, false, _) => theme.border.opacity(0.65),
            })
            .bg(match (picker.is_some(), quiet.is_some()) {
                (true, _) => theme.selected,
                (false, true) => gpui::transparent_black(),
                (false, false) => theme.surface.opacity(0.72),
            })
            .text_size(px(12. * scale))
            .text_color(theme.muted)
            .cursor_pointer()
            .hover(move |s| s.bg(hover).text_color(theme.text))
            .focus_visible(move |s| s.border_color(accent).opacity(1.))
            .on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
                window.prevent_default();
            })
            .capture_any_mouse_down(cx.listener(move |page, _, _, _| {
                page.pressed_open = page
                    .popover
                    .as_ref()
                    .is_some_and(|p| p.heading_picker(space).is_some());
            }))
            .child(
                div()
                    .font_family(CAPTION_FONT)
                    .text_size(px(9.5 * scale))
                    .child(GLYPH_ADD),
            )
            .when(show_label, |b| b.child("Tag"))
            .child(probe("note-heading-add-tag", 0))
            .cursor_pointer()
            .on_click(cx.listener(move |page, event: &ClickEvent, window, cx| {
                let by_key = matches!(event, ClickEvent::Keyboard(_));
                if page
                    .popover
                    .as_ref()
                    .is_some_and(|p| p.heading_picker(space).is_some())
                {
                    page.close_popover(true, window, cx);
                } else if by_key || !page.pressed_open {
                    page.open_tag_picker(space, PickerFrom::Heading, window, cx);
                }
            }));
        let popup = picker.map(|picker| {
            div().absolute().top_full().left_0().child(popup_frame(
                picker.into_any_element(),
                Anchor::TopLeft,
                theme,
                cx,
                |page, window, cx| page.close_popover(false, window, cx),
            ))
        });
        Some(
            div()
                .relative()
                .flex_none()
                .child(btn)
                .children(typed)
                .children(popup)
                .into_any_element(),
        )
    }

    /// The task picker the link button opens: "New task named after this
    /// note", then the open tasks, each checked when it links the note.
    pub(crate) fn open_link_picker(
        &mut self,
        space: SpaceId,
        by_key: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let library = self.library.clone();
        let picker = cx.new(|cx| {
            Picker::new(
                "Find a task",
                "No open task matches.",
                ("link-picker-field", "link-picker-item"),
                move |query, cx| {
                    let library = library.read(cx);
                    let linked: BTreeSet<TaskId> = library
                        .tasks_linking(space)
                        .into_iter()
                        .map(|task| task.id())
                        .collect();
                    let new = PickRow {
                        key: PickKey::NewTask,
                        title: "New task named after this note".into(),
                        detail: None,
                        checked: false,
                    };
                    std::iter::once(new)
                        .chain(library.pick_tasks(query).into_iter().map(|task| PickRow {
                            key: PickKey::Task(task.id()),
                            title: task.display_title().trim().to_owned().into(),
                            detail: crate::tasks::card_detail(task, library),
                            checked: linked.contains(&task.id()),
                        }))
                        .collect::<Vec<_>>()
                },
                window,
                cx,
            )
        });
        cx.subscribe_in(
            &picker,
            window,
            move |page, _, picked: &Picked, window, cx| {
                match picked.key {
                    PickKey::NewTask => {
                        let name = page
                            .library
                            .read(cx)
                            .space(space)
                            .map(display_title)
                            .unwrap_or_default();
                        page.edit(cx, |library, now| {
                            if let Some(task) = library.add_task(&name, None, now) {
                                library.link_task(task, space);
                            }
                        });
                    }
                    PickKey::Task(task) if picked.checked => {
                        page.edit(cx, |library, _| library.unlink_task(task, space))
                    }
                    PickKey::Task(task) => {
                        page.edit(cx, |library, _| library.link_task(task, space))
                    }
                    _ => {}
                }
                page.close_popover(true, window, cx);
            },
        )
        .detach();
        cx.subscribe_in(&picker, window, |page, _, _: &Dismissed, window, cx| {
            page.close_popover(true, window, cx);
        })
        .detach();
        self.popover = Some(Popover::Link {
            picker,
            space,
            by_key,
        });
        cx.notify();
    }

    /// The `...` in the pane's top-right corner, with its menu under it
    /// while it is open: Star, Rename, Link to a task, Study cards, Tags,
    /// Export..., Open beside, Close this pane while split, and Move to Trash. A PDF's adds Save to
    /// file, Save a copy, Keep a copy in Flumen, Open with, and Locate, and
    /// has no Export. Tags opens the picker at the note's row in the bar.
    fn note_more(&mut self, space: &Space, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let id = space.id();
        let handle = self.controls.handle(Control::NoteMore, cx);
        let passive = self.passive;
        let open_menu = !passive && matches!(self.popover, Some(Popover::NoteMenu(at)) if at == id);
        let open = open_menu;
        let (hover, accent) = (theme.hover, theme.accent);
        let pdf = space.layout() == Layout::Pdf;
        // Link to a task from the menu opens its picker here.
        let picker = match &self.popover {
            Some(Popover::Link {
                picker, space: at, ..
            }) if *at == id && !passive => Some(picker.clone()),
            _ => None,
        };
        let menu = open_menu.then(|| {
            let starred = space.is_favorite();
            let (total_cards, due_cards) = self.note_card_counts(id, cx);
            let cards = total_cards > 0;
            let show_study_all = due_cards > 0 && due_cards < total_cards;
            let library = self.library.read(cx);
            let linked_file = library.pdf(id).is_some_and(|file| !file.is_kept());
            let behind = library.pdf_behind(id);
            let file_items: &[(NoteItem, &'static str)] = &[
                (NoteItem::Save, "note-menu-save"),
                (NoteItem::SaveCopy, "note-menu-save-copy"),
                (NoteItem::KeepCopy, "note-menu-keep-copy"),
                (NoteItem::OpenWith, "note-menu-open-with"),
                (NoteItem::Locate, "note-menu-locate"),
            ];
            let split = self.workspace.read(cx).tabs().is_split();
            let callout_cards = space.layout() == Layout::Pages
                && library
                    .document(id)
                    .is_some_and(|doc| !flumen_model::callout_cards_of(doc).is_empty());
            let keep = |item: NoteItem| match item {
                NoteItem::Study => cards,
                NoteItem::MakeCards => callout_cards,
                NoteItem::StudyAll => show_study_all,
                NoteItem::Export => !pdf,
                NoteItem::Outline => space.layout() == Layout::Pages,
                NoteItem::ClosePane => split,
                // Keep a copy, Open with, and Locate act on the linked file,
                // which a kept PDF no longer has.
                NoteItem::KeepCopy | NoteItem::OpenWith | NoteItem::Locate => linked_file,
                NoteItem::Save => behind,
                _ => true,
            };
            // The items in groups, a rule between two: the note, its cards,
            // Export and where it shows, and the Trash.
            let groups: [&[(NoteItem, &'static str)]; 5] = [
                if pdf { file_items } else { &[] },
                &[
                    (NoteItem::Star, "note-menu-star"),
                    (NoteItem::Rename, "note-menu-rename"),
                    (NoteItem::Tags, "note-menu-tags"),
                    (NoteItem::Link, "note-menu-link"),
                    (NoteItem::History, "note-menu-history"),
                ],
                &[
                    (NoteItem::Study, "note-menu-study"),
                    (NoteItem::StudyAll, "note-menu-study-all"),
                    (NoteItem::MakeCards, "note-menu-make-cards"),
                ],
                &[
                    (NoteItem::Outline, "note-menu-outline"),
                    (NoteItem::Export, "note-menu-export"),
                    (NoteItem::Beside, "note-menu-beside"),
                    (NoteItem::ClosePane, "note-menu-close-pane"),
                    (NoteItem::Keys, "note-menu-keys"),
                ],
                &[(NoteItem::Trash, "note-menu-trash")],
            ];
            let mut rows: Vec<row_menu::MenuLine> = vec![];
            for group in groups {
                let part: Vec<row_menu::MenuLine> = group
                    .iter()
                    .filter(|(item, _)| keep(*item))
                    .map(|&(item, probe)| row_menu::MenuLine::Item(item, probe))
                    .collect();
                if part.is_empty() {
                    continue;
                }
                if !rows.is_empty() {
                    rows.push(row_menu::MenuLine::Rule);
                }
                rows.extend(part);
            }
            // A note page's menu ends with its counts, and the selection's
            // while there is one.
            if space.layout() == Layout::Pages {
                let editor = self.workspace.read(cx).editor(id);
                let selected = editor.and_then(|editor| editor.read(cx).selected_text(cx));
                let all = self.library.read(cx).document(id).map(|doc| {
                    doc.iter()
                        .map(|(block, _)| block.text())
                        .collect::<Vec<_>>()
                        .join("\n")
                });
                if let Some(all) = all {
                    rows.push(row_menu::MenuLine::Rule);
                    rows.push(row_menu::MenuLine::Text(
                        count_line(&all),
                        "note-menu-count",
                    ));
                    if let Some(selected) = selected {
                        let line = format!("Selected: {}", count_line(&selected));
                        rows.push(row_menu::MenuLine::Text(line, "note-menu-count-selected"));
                    }
                }
            }
            let mut k = 0;
            let items: Vec<AnyElement> = rows
                .into_iter()
                .map(|row| match row {
                    row_menu::MenuLine::Rule => row_menu::menu_rule(theme),
                    row_menu::MenuLine::Text(text, probe_name) => {
                        row_menu::menu_text(text, probe_name, theme)
                    }
                    row_menu::MenuLine::Item(item, probe_name) => {
                        let handle = self.controls.handle(Control::NoteMenuItem(k), cx);
                        k += 1;
                        let label = item.label(starred);
                        tags::menu_item(probe_name, label, &handle, theme)
                            .child(probe(probe_name, 0))
                            .cursor_pointer()
                            .on_click(cx.listener(move |page, _, window, cx| {
                                // The keys go back to the `...`, unless the
                                // item sends them somewhere itself.
                                page.close_popover(true, window, cx);
                                page.pick_note_item(id, item, window, cx);
                            }))
                            .into_any_element()
                    }
                })
                .collect();
            div().absolute().top_full().right_0().child(popup_frame(
                div()
                    .id("note-menu")
                    .role(Role::Menu)
                    .aria_label("Note")
                    .flex()
                    .flex_col()
                    .w(px(200.))
                    .gap(px(2.))
                    .children(items)
                    .into_any_element(),
                Anchor::TopRight,
                theme,
                cx,
                |page, window, cx| page.close_popover(false, window, cx),
            ))
        });
        let button = div()
            .id("note-more")
            .occlude()
            .when(!passive, |button| button.track_focus(&handle))
            .role(Role::Button)
            .aria_label("Note menu")
            .aria_expanded(open)
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .w(px(30.))
            .h(px(28.))
            .rounded(px(8.))
            .border_1()
            .border_color(gpui::transparent_black())
            .font_family(CAPTION_FONT)
            .text_size(px(14.))
            .text_color(theme.muted)
            .hover(move |s| s.bg(hover))
            .focus_visible(move |s| s.border_color(accent))
            .when(open, |b| b.bg(theme.selected))
            .child(platform::GLYPH_MORE)
            .child(probe("note-more", self.nth()))
            .capture_any_mouse_down(cx.listener(move |page, _, _, _| {
                page.pressed_open = matches!(page.popover, Some(Popover::NoteMenu(at)) if at == id);
            }))
            .cursor_pointer()
            .on_click(cx.listener(move |page, event: &ClickEvent, window, cx| {
                if matches!(page.popover, Some(Popover::NoteMenu(_))) {
                    page.close_popover(true, window, cx);
                    return;
                }
                if page.pressed_open && !matches!(event, ClickEvent::Keyboard(_)) {
                    return;
                }
                page.popover = Some(Popover::NoteMenu(id));
                page.controls.focus(Control::NoteMenuItem(0), window, cx);
                cx.notify();
            }));
        let popup = picker.map(|picker| {
            div().absolute().top_full().right_0().child(popup_frame(
                picker.into_any_element(),
                Anchor::TopRight,
                theme,
                cx,
                |page, window, cx| page.close_popover(false, window, cx),
            ))
        });
        div()
            .relative()
            .flex_none()
            .child(button)
            .children(menu)
            .children(popup)
            .into_any_element()
    }

    /// What the Linked panel lists for a note: the live tasks that link to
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

    /// What the Linked panel lists of a note's sessions: the ended ones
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
                        task: task_titles(library, session.tasks()),
                    },
                    mode: mode_label(session.mode()),
                }
            })
            .collect()
    }

    /// The panel over the document's right side: the tasks that link to
    /// the note, with their boxes, then its sessions.
    fn linked_panel(
        &self,
        space: SpaceId,
        tasks: Vec<LinkedTask>,
        sessions: Vec<LinkedSession>,
        theme: &Theme,
        window: &mut Window,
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
        let rows = tasks
            .into_iter()
            .enumerate()
            .map(|(k, task)| {
                let id = task.id;
                let pop = self
                    .tasks
                    .update(cx, |tasks, _| tasks.sample_check_pop(id, window));
                let check = keys::keep_keys_on_click(check_box_pop(
                    format!("linked-check-{id}"),
                    task.title.clone(),
                    task.done,
                    pop,
                    theme,
                ))
                .child(probe("linked-check", k))
                .when(task.read_only, |check| check.opacity(0.5))
                .when(!task.read_only, |check| {
                    check.on_click(cx.listener(move |page, event: &ClickEvent, _, cx| {
                        page.tasks.update(cx, |tasks, cx| {
                            if tasks.takes_check_click(id, event.click_count(), cx) {
                                tasks.toggle_task(id, cx);
                            }
                        });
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
                        .cursor_pointer()
                        .on_click(move |_, window, cx| {
                            window.dispatch_action(ShowTask(id).boxed_clone(), cx)
                        }),
                    )
            })
            .collect::<Vec<_>>();
        crate::motion::popover_enter(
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
                            .cursor_pointer()
                            .on_click(cx.listener(
                                move |page, _, _, cx| {
                                    page.linked_open.remove(&space);
                                    cx.notify();
                                },
                            )),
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
                ),
            "linked-panel-enter",
            -4.,
        )
    }
}

impl SpacesPage {
    /// The short list **Linked from** opens: each note that links here,
    /// by its name, with the line that holds the link. A click opens that
    /// note at the line.
    fn linked_from_panel(
        &self,
        space: SpaceId,
        from: Vec<flumen_model::LinkedFrom>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let hover = theme.hover;
        let library = self.library.read(cx);
        let rows: Vec<_> = from
            .into_iter()
            .enumerate()
            .map(|(k, from)| {
                let title: SharedString = library
                    .space(from.space)
                    .map_or("Untitled".into(), display_title);
                let (note, block) = (from.space, from.block);
                keys::keep_keys_on_click(keys::tab_stop(
                    div().id(SharedString::from(format!("linked-from-{note}"))),
                    Role::Link,
                    title.clone(),
                    theme,
                ))
                .relative()
                .flex()
                .flex_col()
                .px(px(8.))
                .py(px(4.))
                .rounded(px(6.))
                .hover(move |s| s.bg(hover))
                .child(probe("linked-from-row", k))
                .child(div().text_size(px(13.)).truncate().child(title))
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(theme.muted)
                        .truncate()
                        .child(from.line.trim().to_owned()),
                )
                .cursor_pointer()
                .on_click(cx.listener(move |page, _, _, cx| {
                    page.linked_from_open.remove(&space);
                    page.open_at(note, Landing::LineEnd(block), cx);
                }))
            })
            .collect();
        crate::motion::popover_enter(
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
                        .child(div().text_size(px(14.)).child("Linked from"))
                        .child(
                            keys::keep_keys_on_click(keys::tab_stop(
                                div().id("linked-from-close"),
                                Role::Button,
                                "Close Linked from",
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
                            .child(probe("linked-from-close", 0))
                            .cursor_pointer()
                            .on_click(cx.listener(
                                move |page, _, _, cx| {
                                    page.linked_from_open.remove(&space);
                                    cx.notify();
                                },
                            )),
                        ),
                )
                .child(
                    div()
                        .id("linked-from-rows")
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_h_0()
                        .gap(px(2.))
                        .overflow_y_scroll()
                        .children(rows),
                ),
            "linked-from-enter",
            -4.,
        )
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
    /// Joined to a line in a trashed note, so its box can't change.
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
        .bg(theme.surface)
        .child(div().text_size(px(18.)).child(label))
        .child(div().text_size(px(13.)).text_color(theme.muted).child(note))
        .into_any_element()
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
    .px(px(10.))
    .py(px(4.))
    .rounded(px(6.))
    .border_1()
    .border_color(theme.border)
    .bg(theme.surface)
    .text_size(px(12.))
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

/// Human-readable deletion time for a Trash row, such as "Deleted today",
/// "Deleted yesterday", "Deleted 4d ago", or "Deleted Nov 10".
/// The whole days a trashed note has before it goes for good.
/// `n` with a comma between each three digits, as `12,345`.
fn thousands(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (ix, digit) in digits.chars().enumerate() {
        if ix > 0 && (digits.len() - ix).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// A text's words and characters, as a note page's menu says them: words
/// as Unicode splits them, and every character but a line break.
fn count_line(text: &str) -> String {
    use unicode_segmentation::UnicodeSegmentation;
    let words = text.unicode_words().count();
    let chars = text.chars().filter(|c| *c != '\n').count();
    let noun = |n: usize, one: &str, many: &str| match n {
        1 => format!("1 {one}"),
        n => format!("{} {many}", thousands(n)),
    };
    format!(
        "{} \u{b7} {}",
        noun(words, "word", "words"),
        noun(chars, "character", "characters")
    )
}

fn days_left(at: Timestamp, today: flumen_model::Day) -> i64 {
    let gone = i64::from(platform::local_day(at).days()) + TRASH_RETENTION_DAYS;
    gone - i64::from(today.days())
}

/// A trashed row's tooltip: its whole name, its kind and the folder it
/// was in, and when it was deleted and goes for good.
#[derive(Clone)]
struct TrashTip {
    title: SharedString,
    kind: SharedString,
    place: Option<String>,
    deleted: Option<flumen_model::Day>,
    left: Option<i64>,
}

impl Render for TrashTip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.global::<Theme>();
        let what = match &self.place {
            Some(place) => format!("{} \u{b7} was in {place}", self.kind),
            None => self.kind.to_string(),
        };
        let when = self.deleted.zip(self.left).map(|(day, left)| {
            let gone = day.plus(TRASH_RETENTION_DAYS as i32);
            div()
                .text_color(if left <= 3 {
                    theme.warning_text
                } else {
                    theme.muted
                })
                .child(format!(
                    "Deleted {} \u{b7} goes for good {}",
                    dates::short(day),
                    dates::short(gone)
                ))
        });
        div()
            .max_w(px(280.))
            .px(px(10.))
            .py(px(8.))
            .rounded(px(8.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.raised)
            .shadow_md()
            .flex()
            .flex_col()
            .gap(px(3.))
            .text_size(px(12.))
            .child(
                div()
                    .text_size(px(12.5))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(theme.text)
                    .child(self.title.clone()),
            )
            .child(div().text_color(theme.muted).child(what))
            .children(when)
    }
}

/// A notes-bar row's hover tooltip: its full title, kind/star metadata,
/// and its tags as plain text, each with its colour's dot.
#[derive(Clone)]
struct RowTip {
    title: SharedString,
    kind: &'static str,
    star: bool,
    tags: Vec<(SharedString, TagColor)>,
}

impl Render for RowTip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.global::<Theme>();
        let sub = if self.star {
            format!("{} \u{b7} \u{2605} Starred", self.kind)
        } else {
            self.kind.to_owned()
        };
        div()
            .max_w(px(290.))
            .p(px(9.))
            .rounded(px(9.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.raised)
            .shadow_md()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                div()
                    .text_size(px(12.5))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(theme.text)
                    .child(self.title.clone()),
            )
            .child(div().text_size(px(10.)).text_color(theme.faint).child(sub))
            .when(!self.tags.is_empty(), |tip| {
                tip.child(
                    // Rows of three tags of a fixed height, not a wrapping
                    // row: a tooltip is measured at its narrowest, where a
                    // wrapping row puts each tag on a line of its own and
                    // then stretches the one line it draws to that height.
                    div()
                        .flex()
                        .flex_col()
                        .items_start()
                        .gap(px(4.))
                        .pt(px(2.))
                        .children(self.tags.chunks(3).map(|line| {
                            div()
                                .flex()
                                .gap(px(4.))
                                .children(line.iter().map(|(name, color)| {
                                    let dot = theme.tag_dot(*color);
                                    div()
                                        .flex()
                                        .flex_none()
                                        .items_center()
                                        .gap(px(4.))
                                        .h(px(18.))
                                        .pr(px(6.))
                                        .text_size(px(10.5))
                                        .text_color(theme.muted)
                                        .child(div().size(px(6.)).rounded(px(3.)).bg(dot))
                                        .child(format!("#{name}"))
                                }))
                        })),
                )
            })
    }
}

struct RowData {
    id: SpaceId,
    title: SharedString,
    layout: Layout,
    star: bool,
    /// Each tag's name and colour.
    tags: Vec<(SharedString, flumen_model::TagColor)>,
    /// Whether a task or a session links to it.
    linked: bool,
    /// When the note was moved to the Trash, if it is there.
    trashed_at: Option<Timestamp>,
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
                .map(|(id, name)| {
                    let color = library
                        .tag(id)
                        .map_or(flumen_model::TagColor::Blue, |tag| tag.color());
                    (name, color)
                })
                .collect(),
            linked: !library.tasks_linking(space.id()).is_empty()
                || !library.sessions_linking(space.id()).is_empty(),
            trashed_at: match space.lifecycle() {
                Lifecycle::Trashed { at } => Some(at),
                Lifecycle::Active => None,
            },
        }
    }
}

/// The notes the bar lists for `filter`, and of them only the ones in
/// `changed_by_ai` while **Changed by AI** is on.
fn listed<P: flumen_model::Persist>(
    filter: &NoteFilter,
    changed_by_ai: Option<&HashSet<SpaceId>>,
    library: &flumen_model::Library<P>,
) -> Rc<[SpaceId]> {
    library
        .notes(filter)
        .into_iter()
        .map(Space::id)
        .filter(|id| changed_by_ai.is_none_or(|ids| ids.contains(id)))
        .collect()
}

impl SpacesPage {
    /// The notes the bar lists now.
    fn listed(&self, library: &AppLibrary) -> Rc<[SpaceId]> {
        let ids = listed(&self.filter, self.changed_by_ai.as_ref(), library);
        // A note that went to the Trash with its folder is in that
        // folder's row, unless a search or filter looks for notes.
        if self.filter.trash && !self.filter.narrows_beyond_trash() {
            return ids
                .iter()
                .copied()
                .filter(|id| library.trash_folder_of(*id).is_none())
                .collect();
        }
        ids
    }

    /// Whether anything but the order narrows what the bar lists.
    fn narrows(&self) -> bool {
        self.filter.narrows() || self.changed_by_ai.is_some()
    }

    /// Turns **Changed by AI** on or off; on, it asks the store which notes
    /// an AI app changed.
    fn set_changed_by_ai(&mut self, on: bool, cx: &mut Context<Self>) {
        self.changed_by_ai = on.then(HashSet::new);
        if on {
            self.read_changed_by_ai(cx);
        }
        cx.notify();
    }

    /// Reads the notes an AI app changed again, one read at a time.
    fn read_changed_by_ai(&mut self, cx: &mut Context<Self>) {
        if self.ai_reading {
            self.ai_reread = true;
            return;
        }
        self.ai_reading = true;
        let read = self.store.spaces_changed_by_ai();
        cx.spawn(async move |page, cx| {
            let read = read.await;
            let _ = page.update(cx, |page, cx| {
                page.ai_reading = false;
                if let (Some(ids), Ok(read)) = (page.changed_by_ai.as_mut(), read) {
                    *ids = read.into_iter().collect();
                    cx.notify();
                }
                if std::mem::take(&mut page.ai_reread) && page.changed_by_ai.is_some() {
                    page.read_changed_by_ai(cx);
                }
            });
        })
        .detach();
    }
}

trait NarrowsBeyondTrash {
    fn narrows_beyond_trash(&self) -> bool;
}

impl NarrowsBeyondTrash for NoteFilter {
    /// Whether anything but the Trash toggle and the order narrows it.
    fn narrows_beyond_trash(&self) -> bool {
        NoteFilter {
            trash: false,
            ..self.clone()
        }
        .narrows()
    }
}

impl SpacesPage {
    /// A row of the bar, which the keys reach. A press on it that no
    /// control in it took gives the keys to the bar.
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

    /// Moves the keys to the next or previous control. While a picker is
    /// open its field keeps them, as the picker's arrows need it to. The
    /// list draws only the rows in view, so a walk off the last drawn row,
    /// or the first, scrolls on to the row past it.
    fn walk(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(
            self.popover,
            Some(Popover::Picker { .. } | Popover::Link { .. } | Popover::PickPicker { .. })
        ) {
            return;
        }
        // The tree's rows are not the list's, so its walk stays on the rows
        // that draw.
        if self.shows_tree() {
            if forward {
                window.focus_next(cx);
            } else {
                window.focus_prev(cx);
            }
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
        let ids = self.listed(self.library.read(cx));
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
        let keys = match forward || self.filter.trash {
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
            Some(Popover::Link { picker, .. }) => Some(picker.read(cx)),
            _ => None,
        };
        let focus = if picker.is_some_and(|picker| picker.is_focused(window, cx)) {
            "picker".to_owned()
        } else if self.title.focus_handle(cx).is_focused(window) {
            "title".to_owned()
        } else if let Some(field) = self.details_focus(window, cx) {
            field.to_owned()
        } else if self
            .open_editor(cx)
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
            row: false,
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
            names: space
                .names()
                .iter()
                .map(|n| n.as_str().to_owned())
                .collect(),
            details: space
                .details()
                .iter()
                .map(|d| format!("{}: {}", d.key(), d.value()))
                .collect(),
        };
        FocusReport::observe_space_tags(cx, snapshot);
    }

    /// Tells `--report-focus` what the bar shows, every row of it.
    fn observe_list(
        &self,
        ids: &[SpaceId],
        empty: Option<&'static str>,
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
        } else if self.search.focus_handle(cx).is_focused(window) {
            "search".to_owned()
        } else if picker.is_some_and(|picker| picker.is_focused(window, cx)) {
            "picker".to_owned()
        } else {
            self.controls
                .focus_name(window, library)
                .unwrap_or("-".to_owned())
        };
        let filter = &self.filter;
        // The tree's picks, by name, so a replay can check them each step.
        let picks: Vec<String> = self
            .picks
            .items()
            .iter()
            .map(|pick| match pick {
                bar_pick::Pick::Note(id) => library
                    .space(*id)
                    .map_or("?".to_owned(), |s| display_title(s).to_string()),
                bar_pick::Pick::Folder(id) => library
                    .folder(*id)
                    .map_or("?".to_owned(), |f| format!("{}/", f.name())),
            })
            .collect();
        let snapshot = SpacesSnapshot {
            trash: filter.trash,
            trashed: library.trashed().count(),
            sort: filter.sort.key(),
            filter: format!(
                "kind={} favorites={} scratch={} query={:?} tree-picks={picks:?}",
                match filter.kind {
                    None => "-",
                    Some(Layout::Pages) => "pages",
                    Some(Layout::Canvas) => "spaces",
                    Some(Layout::Pdf) => "pdfs",
                },
                filter.favorites,
                filter.scratch,
                filter.query
            ),
            tags: self
                .chip_tags(library, carried)
                .map(|tag| {
                    (
                        tag.name().as_str().to_owned(),
                        self.filter.tags.contains(&tag.id()),
                        tag.color().key(),
                    )
                })
                .collect(),
            rows: ids
                .iter()
                .filter_map(|id| library.space(*id))
                .map(|space| {
                    let row = RowData::read(space, library, &self.filter.tags);
                    SpaceRowLine {
                        title: row.title.to_string(),
                        kind: match row.layout {
                            Layout::Pages => "page",
                            Layout::Canvas => "space",
                            Layout::Pdf => "pdf",
                        },
                        star: row.star,
                        tags: row.tags.iter().map(|(name, _)| name.to_string()).collect(),
                        linked: row.linked,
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

impl Render for SpacesPage {
    /// The open note's page. The bar is drawn by `bar`, beside it.
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.global::<Theme>();
        let library = self.library.read(cx);
        let open = library
            .ui()
            .open_space()
            .and_then(|id| library.space(id))
            .cloned();
        match open {
            Some(space) => self.open_space_panel(&space, &theme, window, cx),
            None => div().flex_1().into_any_element(),
        }
    }
}

/// A note page's name row, placed on the head of its first sheet in the
/// frame that draws the sheet. The editor's prepaint, which runs before
/// this one, has just placed the sheet for the pane's bounds and scroll,
/// so the name never trails it when the pane narrows, widens, or scrolls.
struct SheetHead {
    editor: Entity<DocumentEditor>,
    row: AnyElement,
    head_height: f32,
    /// While the note has tags, the scale its head row's tags are drawn
    /// at, so the row's height tells how many lines they wrapped to.
    tag_scale: Option<f32>,
    /// Whether the details line sits under the tags, which the height
    /// leaves out when it counts their lines.
    details: bool,
    /// The sheet's width and zoom the row was built at, from the frame
    /// before. When the sheet has since changed, as it does while the pane
    /// narrows or widens with the notes bar, the page draws again next
    /// frame, so the name never keeps a stale size.
    drawn: (gpui::Pixels, f32),
    page: gpui::WeakEntity<SpacesPage>,
}

impl IntoElement for SheetHead {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl gpui::Element for SheetHead {
    type RequestLayoutState = ();
    type PrepaintState = bool;

    fn id(&self) -> Option<gpui::ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (gpui::LayoutId, ()) {
        // Its top left is the pane's, which the sheet's head is measured
        // from, and the row lays itself out in prepaint.
        let mut style = gpui::Style {
            position: gpui::Position::Absolute,
            ..Default::default()
        };
        style.inset.top = px(0.).into();
        style.inset.left = px(0.).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: gpui::Bounds<gpui::Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> bool {
        let Some((at, width, zoom)) = self.editor.read(cx).sheet_head() else {
            return false;
        };
        let (drawn_width, drawn_zoom) = self.drawn;
        if (zoom - drawn_zoom).abs() > 1e-4 || (width - drawn_width).abs() > px(0.5) {
            let page = self.page.clone();
            window.on_next_frame(move |_, cx| {
                let _ = page.update(cx, |_, cx| cx.notify());
            });
        }
        let space = gpui::size(
            gpui::AvailableSpace::Definite(width),
            gpui::AvailableSpace::Definite(px(self.head_height * zoom)),
        );
        let size = self.row.layout_as_root(space, window, cx);
        // Under the name's row, one line of tags is 4 above and 24 tall, and
        // each further one 5 apart and 24 tall, at the tags' scale, with the
        // details line's 28 under them. The first sheet keeps room for as
        // many lines as there are.
        if let Some(scale) = self.tag_scale {
            let details = if self.details {
                f32::from(crate::editor::DETAILS_ROOM)
            } else {
                0.
            };
            let below = (f32::from(size.height) - 32. * zoom) / scale - details;
            let rows = ((below + 1.) / 29.).round().max(1.) as usize;
            if rows != self.editor.read(cx).head_rows() {
                let editor = self.editor.clone();
                window.on_next_frame(move |_, cx| {
                    editor.update(cx, |editor, cx| {
                        if editor.set_head_rows(rows) {
                            cx.notify();
                        }
                    });
                });
            }
        }
        self.row.prepaint_at(bounds.origin + at, window, cx);
        true
    }

    fn paint(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        _: gpui::Bounds<gpui::Pixels>,
        _: &mut (),
        placed: &mut bool,
        window: &mut Window,
        cx: &mut App,
    ) {
        if *placed {
            self.row.paint(window, cx);
        }
    }
}

/// Whether `Ctrl+Z` puts back the tag that came off `space` when its page
/// was at `rev`: that note is still the open one, its notice still shows,
/// and its page hasn't changed since. On any other note `Ctrl+Z` is that
/// page's own undo.
fn untag_undo_applies(
    (space, rev): (SpaceId, Option<flumen_model::Rev>),
    open: Option<SpaceId>,
    showing: Option<SpaceId>,
    now: Option<flumen_model::Rev>,
) -> bool {
    open == Some(space) && showing == Some(space) && now == rev
}

/// A note as it was when renaming began.
struct RenameWas {
    id: SpaceId,
    name: String,
    /// Its name followed its first line.
    auto: bool,
    /// It carried the scratch tag, which naming it takes off.
    scratch: bool,
}

#[cfg(test)]
mod count_tests {
    use super::*;

    #[test]
    fn ctrl_z_puts_a_tag_back_only_on_the_note_it_came_off() {
        use flumen_model::{Change, Library, Snapshot, UiState};
        let mut library: Library<Vec<Vec<Change>>> = Library::open(
            Snapshot {
                ui: UiState::new(Page::Spaces, None),
                ..Snapshot::default()
            },
            vec![],
            Timestamp::from_millis(0),
        );
        let at = Timestamp::from_millis;
        let a = library.new_note(Layout::Pages, at(1)).unwrap();
        let b = library.new_note(Layout::Pages, at(2)).unwrap();
        let rev = library.shown(a).map(|doc| doc.rev());
        let untagged = (a, rev);
        assert!(untag_undo_applies(untagged, Some(a), Some(a), rev));
        assert!(
            !untag_undo_applies(untagged, Some(b), Some(a), rev),
            "on another note, Ctrl+Z undoes that note's typing"
        );
        assert!(!untag_undo_applies(untagged, Some(a), None, rev));
        let doc = library.shown(a).unwrap();
        let start = doc.start().unwrap();
        let edit = flumen_model::Edit::Insert {
            range: doc.range(start, start).unwrap(),
            text: "x".into(),
            marks: flumen_model::MarkSet::EMPTY,
            by: flumen_model::InsertBy::Typing,
        };
        library.edit(a, flumen_model::Selection::caret(start).into(), edit, at(3));
        let changed = library.shown(a).map(|doc| doc.rev());
        assert_ne!(changed, rev);
        assert!(
            !untag_undo_applies(untagged, Some(a), Some(a), changed),
            "a page changed since is its own undo"
        );
    }

    #[test]
    fn a_note_counts_its_words_and_characters() {
        assert_eq!(thousands(7), "7");
        assert_eq!(thousands(1234), "1,234");
        assert_eq!(thousands(1234567), "1,234,567");
        assert_eq!(
            count_line("One line\ntwo, three."),
            "4 words \u{b7} 19 characters"
        );
        assert_eq!(count_line("Hi"), "1 word \u{b7} 2 characters");
    }

    #[test]
    fn changed_by_ai_lists_only_the_notes_an_ai_app_changed() {
        use flumen_model::{Change, Library, Snapshot, UiState};
        let mut library: Library<Vec<Vec<Change>>> = Library::open(
            Snapshot {
                ui: UiState::new(Page::Spaces, None),
                ..Snapshot::default()
            },
            vec![],
            Timestamp::from_millis(0),
        );
        let at = Timestamp::from_millis;
        let mine = library.new_note(Layout::Pages, at(1)).unwrap();
        let theirs = library.new_note(Layout::Pages, at(2)).unwrap();
        let space = library.new_note(Layout::Canvas, at(3)).unwrap();
        let gone = library.new_note(Layout::Pages, at(4)).unwrap();
        library.trash_space(gone, at(5));
        let filter = NoteFilter::default();
        let all = listed(&filter, None, &library);
        assert_eq!(all.len(), 3, "off, it lists every note");
        let changed: HashSet<SpaceId> = [theirs, space, gone].into();
        let only = listed(&filter, Some(&changed), &library);
        assert!(only.contains(&theirs) && only.contains(&space));
        assert!(!only.contains(&mine));
        assert!(!only.contains(&gone), "a trashed note stays in the Trash");
        let pages = NoteFilter {
            kind: Some(Layout::Pages),
            ..NoteFilter::default()
        };
        assert_eq!(
            &*listed(&pages, Some(&changed), &library),
            &[theirs],
            "it narrows the other filters"
        );
        let none = listed(&filter, Some(&HashSet::new()), &library);
        assert!(none.is_empty(), "while it loads, it lists nothing");
    }
}
