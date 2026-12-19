//! The notes bar beside the content, with its search, sort, filter, and
//! `+`, and the open note's pane: its editor, with what floats over it. A
//! note page's name heads its first sheet over one quiet row of its tags and
//! details, the `...` menu sits in the pane's top-right corner beside Study
//! and Linked, and the Linked panel opens under them.
//!
//! The code keeps the 1.0 names: a note is a Space, a note space is the
//! Canvas layout, and a note page is the Pages layout.

use crate::i18n::{tr, tx};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::rc::Rc;

use flumen_model::{
    BlockId, FolderId, Layout, Lifecycle, NoteFilter, NoteSort, Page, Space, SpaceId,
    TRASH_RETENTION_DAYS, TagColor, TagId, TagMatch, TaskId, Timestamp,
};
use flumen_store::Writer;
use gpui::{
    Action, Anchor, AnyElement, App, ClickEvent, Context, DragMoveEvent, Entity, FocusHandle,
    Focusable, Role, ScrollStrategy, SharedString, Stateful, UniformListScrollHandle, Window, div,
    prelude::*, px, uniform_list,
};

use crate::clock::Clock;
use crate::editor::DocumentEditor;
use crate::editor::icons::{Glyph, menu as icon};
use crate::focus_page::{minutes, mode_label};
use crate::keys::{self, FocusNext, FocusPrev};
use crate::picker::{Dismissed, PickKey, PickRow, Picked, Picker, popup_frame};
use crate::platform::{self, PathAnswer};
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
mod hover_card;
mod note_dialogs;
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

gpui::actions!(
    spaces,
    [
        RenameNote,
        SearchNext,
        SearchPrev,
        SearchPageNext,
        SearchPagePrev
    ]
);

/// Around the notes bar's search field, where Up and Down walk the results
/// while the caret stays in the field.
const NOTES_SEARCH: &str = "NotesSearch";
/// How many results `PageUp` and `PageDown` move the search's highlight.
const SEARCH_PAGE: isize = 8;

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
    cx.bind_keys([
        gpui::KeyBinding::new("down", SearchNext, Some(NOTES_SEARCH)),
        gpui::KeyBinding::new("up", SearchPrev, Some(NOTES_SEARCH)),
        gpui::KeyBinding::new("pagedown", SearchPageNext, Some(NOTES_SEARCH)),
        gpui::KeyBinding::new("pageup", SearchPagePrev, Some(NOTES_SEARCH)),
    ]);
}

/// A result the notes bar's search lists and Up and Down walk: a note of
/// the tree, or a note found by its text, under "In notes".
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum BarHit {
    Note(SpaceId),
    Text(SpaceId),
}

/// The pane's top-right corner: the `...`, and Study, Linked, and the
/// session's timer to its left.
const CORNER_TOP: f32 = crate::editor::CLUSTER_TOP;
const MORE_RIGHT: f32 = 10.;
/// With the Ribbon, a note space's floating label: how far in from the
/// pane's left and the canvas's top it sits, how tall it is, its row and
/// its `+` and `v` buttons.
const LABEL_INSET: f32 = 12.;
const LABEL_HEIGHT: f32 = 36.;
const LABEL_ROW: f32 = 26.;
const LABEL_BUTTON: f32 = 26.;
/// With the Ribbon, where the Linked panel and the Links list open from
/// the pane's top, just under the Ribbon's right end, which holds their
/// counts.
const RIBBON_PANEL_TOP: f32 = 0.;
/// Below this pane width the page bar's counts show their icon and number
/// only, as in the design.
const NARROW_CORNER: f32 = 590.;
/// The heading's text size on a note page, at 100%: the design's display
/// size, bold, in the titles' face.
const HEADING_SIZE: f32 = crate::ui::TEXT_DISPLAY;
/// The most lines a note page's title wraps to before the page stops
/// keeping room for more.
const MOST_TITLE_LINES: usize = 8;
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
pub const BAR_WIDTH: f32 = 245.;

/// The bar's edge, while it is dragged.
struct BarDrag;

/// What the pointer carries while the bar's edge is dragged: nothing.
struct EdgeGhost;

impl Render for EdgeGhost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}
/// A row of the flat list a filter shows: its name over its tags.
const ROW_HEIGHT: f32 = 44.;
/// Where a flat row's words start: after its 8 px inset, icon and gap.
const ROW_TEXT_AT: f32 = 24.;
/// Each row in the Trash view shows title, deletion time, and Restore/Delete.
const TRASH_ROW_HEIGHT: f32 = bar_tree::TREE_ROW;
/// The Trash's count line says how long notes stay, in its tooltip.
const TRASH_RETENTION_TIP: &str = tx("Notes here are deleted for good after 30 days.");
const _: () = assert!(TRASH_RETENTION_DAYS == 30);
/// A Trash row under the pointer, which shows its Restore and Delete.
const TRASH_ROW: &str = "trash-row";
/// The most tag chips a 2-line row of the bar shows before "+n".
const ROW_CHIPS: usize = 4;
const LINKED_WIDTH: f32 = 280.;
/// How long a brief notice stays.
const BRIEF_FOR: std::time::Duration = std::time::Duration::from_secs(6);
/// How far the notice card sits from the window's right and bottom edges.
const TOAST_MARGIN: (f32, f32) = (24., 32.);

/// A note's kind as the bar and the pickers say it.
pub fn layout_label(layout: Layout) -> &'static str {
    match layout {
        Layout::Pages => tr("Note page"),
        Layout::Canvas => tr("Note space"),
        Layout::Pdf => tr("PDF"),
    }
}

/// A note's kind as a stroke icon: a page with lines, four tiles for a
/// space, a page with a block for a PDF.
pub fn layout_icon(layout: Layout) -> Glyph {
    match layout {
        Layout::Pages => icon::PAGE,
        Layout::Canvas => icon::SPACE,
        Layout::Pdf => icon::PDF,
    }
}

/// `name` shaped bold at `size`, as a note's title draws it.
fn title_line(name: &str, size: f32, window: &Window) -> gpui::ShapedLine {
    let mut font = window.text_style().font();
    font.weight = gpui::FontWeight::BOLD;
    let run = gpui::TextRun {
        len: name.len(),
        font,
        color: gpui::black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window
        .text_system()
        .shape_line(name.to_owned().into(), px(size), &[run], None)
}

/// `name` shaped as a note page's title draws it: bold in the titles'
/// face at `size`, wrapped to `width`.
fn title_wrapped(
    name: &str,
    size: f32,
    width: gpui::Pixels,
    window: &Window,
) -> Option<gpui::WrappedLine> {
    let mut font = window.text_style().font();
    font.family = crate::ui::display_face().into();
    font.weight = gpui::FontWeight::BOLD;
    let run = gpui::TextRun {
        len: name.len(),
        font,
        color: gpui::black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window
        .text_system()
        .shape_text(name.to_owned().into(), px(size), &[run], Some(width), None)
        .ok()?
        .into_iter()
        .next()
}

/// How many lines a note page's title takes at `size` in a row `width`
/// wide, at least one and at most `MOST_TITLE_LINES`.
fn title_lines(name: &str, size: f32, width: gpui::Pixels, window: &Window) -> usize {
    title_wrapped(name, size, width, window)
        .map_or(1, |line| line.wrap_boundaries().len() + 1)
        .clamp(1, MOST_TITLE_LINES)
}

/// How wide the rename field is for `name`: its text at `size` with the
/// field's padding and room for the caret, and at least as wide as the
/// field's placeholder needs.
fn rename_width(name: &str, size: f32, window: &Window) -> gpui::Pixels {
    let text = title_line(name, size, window).width;
    // 6 px of padding each side, and the caret.
    (text + px(18.)).max(px(120.))
}

/// Whether a pane `width` wide is too narrow for the page bar's words:
/// its counts then show their icon and number only.
pub(crate) fn compact_bar(width: f32) -> bool {
    width > 0. && width < NARROW_CORNER
}

/// A PDF's Find in PDF button, which opens the PDF's own find bar.
/// At the Ribbon's size with `ribbon`.
fn pdf_find_button(view: Entity<crate::pdf::PdfView>, ribbon: bool, theme: &Theme) -> AnyElement {
    let (side, corner, glyph) = ribbon_or_bar(ribbon);
    crate::ui::icon_frame(
        div()
            .id("pdf-find-button")
            .occlude()
            .role(Role::Button)
            .aria_label(tr("Find in PDF")),
        side,
        crate::ui::Lit::Off,
        theme,
    )
    .rounded(px(corner))
    .tooltip(crate::key_sheet::tooltip(tr("Find in PDF"), &[]))
    .child(crate::ui::glyph(icon::SEARCH, glyph))
    .child(probe("pdf-find-button", 0))
    .on_click(move |_, window, cx| {
        view.update(cx, |view, cx| view.open_find(window, cx));
    })
    .into_any_element()
}

/// An icon button's side, corner and icon: the Ribbon's 32 px with `ribbon`,
/// else the page bar's 28 px.
fn ribbon_or_bar(ribbon: bool) -> (f32, f32, f32) {
    match ribbon {
        true => (
            crate::editor::RIBBON_BUTTON,
            crate::editor::RIBBON_CORNER,
            crate::editor::RIBBON_ICON,
        ),
        false => (crate::ui::H, crate::ui::R2, crate::ui::ICON),
    }
}

/// A note's name, or "Untitled" while it has none.
pub fn display_title(space: &Space) -> SharedString {
    match space.title() {
        Some(title) => title.as_str().to_owned().into(),
        None => tr("Untitled").into(),
    }
}

/// A note's name as its tab, its row, and its head show it: a PDF's with
/// its extension, as the design names its file "City guide.pdf".
pub fn shown_title(space: &Space) -> SharedString {
    let title = display_title(space);
    match space.layout() == Layout::Pdf && !title.to_lowercase().ends_with(".pdf") {
        true => format!("{title}.pdf").into(),
        false => title,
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
    /// The note whose head row the pointer is on, so its tags' `×`s take
    /// presses only while they show.
    head_hovered: Option<SpaceId>,
    /// The keyed note's Study and `...` for the Ribbon's right end, this
    /// frame.
    ribbon_corner: Option<crate::editor::RibbonEnd>,
    /// Holds the keyed note's corner, so a key on one of its controls keeps
    /// a page bar that slides away shown.
    corner_keys: FocusHandle,
    /// How far up the page bar of the pane last drawn has slid, which the
    /// shell gives the session's timer that floats in it.
    bar_shift: f32,
    /// Whether the page bar of the pane being drawn, or last drawn, lies on
    /// the note's cover, so its controls are drawn for a picture, and if so
    /// whether the picture behind the bar's right end, where the note's
    /// corner and the session's timer sit, is light.
    bar_glass: Option<bool>,
    /// Whether a key is on the session's timer, which floats in the page
    /// bar and so keeps it shown; the shell sets it each frame.
    pub timer_keys: bool,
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
    /// The Linked panel's own keys, which the Linked chip gives it when the
    /// keys open it, so `Tab` goes on into its close and its tasks.
    linked_keys: FocusHandle,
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
    /// The top-level `AI` folder while AI apps are on: the bar's AI entry
    /// shows it as its own tree.
    ai_root: Option<FolderId>,
    /// The main tree leaves `ai_root` out: it is the home AI apps keep
    /// their notes in, not the older top-level layout.
    ai_hides: bool,
    /// AI apps' notes still have the layout from before the AI folder, so
    /// the AI entry offers to move them.
    ai_at_top: bool,
    ai_tag: Option<String>,
    /// Which of the bar's places shows, Starred, Scratch, AI or the Trash,
    /// and the view from before one came on.
    places: Places<(NoteFilter, bool, UniformListScrollHandle)>,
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
    /// The tree's lines the last frame drew, so a walk off them scrolls on.
    tree_drawn: std::ops::Range<usize>,
    /// The notes and folders picked with `Ctrl`+click and `Shift`+click.
    picks: bar_pick::Picks,
    /// When the last `Ctrl` or `Shift` press on a tree row came, for the
    /// report's pick timing.
    pick_pressed: Option<(std::time::Instant, std::time::Duration)>,
    /// The tree row a plain left press is down on, lit at once on the
    /// press so the row shows picked before the release opens it.
    pressed_row: Option<bar_pick::Pick>,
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
    /// The search's results in the tree's order, each with its line in the
    /// list, from the last frame, and the one lit, by its place among them.
    /// Up and Down move it while the caret stays in the field; a new
    /// search lights the first.
    bar_results: Rc<[(BarHit, usize)]>,
    search_at: usize,
    /// Whether the search field held words and the keys in the last frame,
    /// so its lit result shows.
    searching: bool,
    /// One tab stop per row, so a walk off the drawn rows can give the
    /// keys to a row that draws once the list scrolls to it.
    row_keys: HashMap<SpaceId, FocusHandle>,
    /// What had the keys when the last frame was built, so the list
    /// scrolls to a row only as the keys move into it.
    focused: Option<FocusHandle>,
    list_scroll: UniformListScrollHandle,
    /// The slim scrollbar over the notes bar's list, across frames.
    list_bar: Rc<crate::scrollbar::State>,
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

/// The bar's places that show only their notes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Quick {
    Starred,
    Scratch,
    Ai,
    Trash,
}

/// The bar's places as one choice: at most one is on, and `before` is the
/// view from before one came on, which comes back when it goes off. A
/// press on another place while one is on keeps that view, so the place
/// that goes off never comes back by itself.
struct Places<V> {
    on: Option<Quick>,
    before: Option<V>,
}

impl<V> Default for Places<V> {
    fn default() -> Self {
        Self {
            on: None,
            before: None,
        }
    }
}

/// What a press on a place shows.
#[derive(Debug, PartialEq)]
enum PlacePress<V> {
    /// Only the place's notes.
    Show(Quick),
    /// The place went off: the view from before it, or the tree as it is
    /// with no place on.
    Back(Option<V>),
}

impl<V> Places<V> {
    /// A press on `place`. `now` is the view showing, kept only when no
    /// place is on.
    fn press(&mut self, place: Quick, now: impl FnOnce() -> V) -> PlacePress<V> {
        if self.on == Some(place) {
            self.on = None;
            return PlacePress::Back(self.before.take());
        }
        if self.on.is_none() {
            self.before = Some(now());
        }
        self.on = Some(place);
        PlacePress::Show(place)
    }

    /// Turns `on` on, or every place off, from outside the bar's rows, as
    /// the filter card does. No earlier view comes back from it.
    fn set(&mut self, on: Option<Quick>) {
        self.on = on;
        self.before = None;
    }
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
    (tx("Note pages"), "pages"),
    (tx("Note spaces"), "spaces"),
    (tx("Starred"), "favorites"),
    (tx("Scratch"), "scratch"),
    (tx("Trash"), "trash"),
    // Last, so the toggles before it keep their places.
    (tx("PDFs"), "pdfs"),
    (tx("Changed by AI"), "changed-by-ai"),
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
        let title = cx.new(|cx| {
            TextField::new(tx("Untitled"), cx)
                .named(tx("Note name"))
                .in_place()
        });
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
            TextField::new(tx("Search or #tag"), cx)
                .named(tx("Search notes or #tag"))
                .compact()
                .bare()
                .placeholder_size(12.)
        });
        cx.subscribe(&search, |page, _, Edited(text), cx| {
            page.filter.query = text.to_string();
            page.search_at = 0;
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
            // The lit result, which Up and Down chose.
            match page.lit_result() {
                Some(BarHit::Note(id)) => {
                    page.open_note(id, window, cx);
                    return;
                }
                Some(BarHit::Text(space)) if page.open_text_hit(space, window, cx) => return,
                _ => {}
            }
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
            ribbon_corner: None,
            corner_keys: cx.focus_handle(),
            bar_shift: 0.,
            bar_glass: None,
            timer_keys: false,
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
            linked_keys: cx.focus_handle(),
            linked_from_open: HashSet::new(),
            details,
            landing: None,
            reviewing: None,
            review_orphan_images: Vec::new(),
            review_load_gen: 0,
            review_focus: cx.focus_handle(),
            filter: NoteFilter::default(),
            ai_root: None,
            ai_hides: false,
            ai_at_top: false,
            ai_tag: None,
            places: Places::default(),
            search,
            filter_open: false,
            text: text_hits::TextSearch::default(),
            tree_scroll: UniformListScrollHandle::new(),
            flash: HashSet::new(),
            flash_folder: None,
            trash_folder_armed: None,
            flash_token: 0,
            undo_token: 0,
            toast_seen: None,
            toast_token: 0,
            revealed: None,
            show_pending: None,
            hidden_open: None,
            tree_rows: Rc::from([]),
            tree_drawn: 0..0,
            picks: bar_pick::Picks::default(),
            pick_pressed: None,
            pressed_row: None,
            folder_keys: HashMap::new(),
            saved_hover: None,
            manage_color: None,
            popover: None,
            drawn: Vec::new(),
            bar_results: Rc::from([]),
            search_at: 0,
            searching: false,
            row_keys: HashMap::new(),
            focused: None,
            list_scroll: UniformListScrollHandle::new(),
            list_bar: Default::default(),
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
    /// a field in place, at the name's own size, all of it selected so
    /// typing replaces it. Each edit saves as it is typed; `Enter` or a
    /// click away keeps it, `Esc` puts the old name back. Nothing while no
    /// note shows.
    pub fn start_note_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.start_note_rename_at(None, window, cx);
    }

    /// `start_note_rename`, with the caret at `caret` (a byte offset in
    /// the name) instead of the whole name selected, as a click on the name
    /// puts it where the click was.
    fn start_note_rename_at(
        &mut self,
        caret: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.reviewing.is_some() {
            return;
        }
        let library = self.library.read(cx);
        let ui = library.ui();
        let Some(space) = ui
            .open_space()
            .filter(|_| ui.page() == Page::Spaces)
            .and_then(|id| library.space(id))
            .filter(|space| space.is_active())
        else {
            return;
        };
        let text = space
            .title()
            .map_or(String::new(), |title| title.as_str().to_owned());
        let was = RenameWas {
            id: space.id(),
            name: text.clone(),
            auto: space.auto_title(),
            scratch: library.is_scratch(space.id()),
        };
        self.popover = None;
        self.renaming = true;
        self.rename_was = Some(was);
        let range = match caret {
            Some(at) => {
                let at = text[..at.min(text.len())].encode_utf16().count();
                at..at
            }
            None => 0..text.encode_utf16().count(),
        };
        self.title.update(cx, |field, cx| {
            field.set_text(&text, cx);
            gpui::EntityInputHandler::set_selected_text_range(field, range, window, cx);
        });
        window.focus(&self.title.focus_handle(cx), cx);
        cx.notify();
    }

    /// A click on a note's name. In the pane without the keys it gives
    /// that pane its note first, as a press anywhere else in it does, and
    /// renames once the panes have followed, so it is always the clicked
    /// note that is renamed. `caret` puts the caret where the click was.
    fn rename_from_heading(
        &mut self,
        id: SpaceId,
        caret: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.library.read(cx).ui().open_space() == Some(id) {
            self.start_note_rename_at(caret, window, cx);
            return;
        }
        self.edit(cx, |library, now| library.open_space(id, now));
        cx.defer_in(window, move |page, window, cx| {
            if page.library.read(cx).ui().open_space() == Some(id) {
                page.start_note_rename_at(caret, window, cx);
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

    /// The commands' **Filter notes**: the bar's filter card, open.
    pub fn open_filter(&mut self, cx: &mut Context<Self>) {
        self.popover = None;
        self.filter_open = true;
        cx.notify();
    }

    /// The commands' **Manage tags**: every tag with its Rename and
    /// Delete, in its dialog.
    pub fn manage_tags(&mut self, cx: &mut Context<Self>) {
        self.filter_open = false;
        self.manage_color = None;
        self.popover = Some(Popover::Manage);
        cx.notify();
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
        self.leave_trash();
        let root = self.bar_root();
        self.edit(cx, |library, now| {
            if let Some(id) = library.new_note(layout, now)
                && root.is_some()
            {
                let _ = library.set_space_folder(id, root);
                library.mark_made_new(id);
            }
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

    /// Shows only the notes of one of the bar's places, Starred, Scratch,
    /// AI or the Trash, in place of any other; or, when it shows already,
    /// what showed before any place came on.
    fn quick_view(&mut self, place: Quick, cx: &mut Context<Self>) {
        let (filter, changed) = (&self.filter, self.changed_by_ai.is_some());
        let scroll = &mut self.tree_scroll;
        let press = self.places.press(place, || {
            (
                filter.clone(),
                changed,
                std::mem::replace(scroll, UniformListScrollHandle::new()),
            )
        });
        match press {
            PlacePress::Show(_) => {
                self.filter = NoteFilter {
                    sort: self.filter.sort,
                    ..Default::default()
                };
                self.changed_by_ai = None;
            }
            PlacePress::Back(Some((filter, changed, scroll))) => {
                self.filter = filter;
                self.tree_scroll = scroll;
                self.set_changed_by_ai(changed, cx);
            }
            PlacePress::Back(None) => {}
        }
        self.place_flags();
        let query = self.filter.query.clone();
        self.search
            .update(cx, |field, cx| field.set_text(&query, cx));
        self.filter_open = false;
        self.picks.clear();
        self.popover = None;
        self.clear_notice(cx);
        cx.notify();
    }

    /// Turns place `on` on, or every place off, keeping the rest of the
    /// filter, as the filter card's Scratch and Trash do.
    fn set_place(&mut self, on: Option<Quick>) {
        self.places.set(on);
        self.place_flags();
    }

    /// Leaves the Trash, as making a note does.
    fn leave_trash(&mut self) {
        if self.places.on == Some(Quick::Trash) {
            self.set_place(None);
        }
    }

    /// Whether the bar shows only the notes AI apps can reach.
    fn ai_only(&self) -> bool {
        self.places.on == Some(Quick::Ai)
    }

    /// Sets the filter's Starred, Scratch and Trash from the one place on.
    fn place_flags(&mut self) {
        let on = self.places.on;
        self.filter.favorites = on == Some(Quick::Starred);
        self.filter.scratch = on == Some(Quick::Scratch);
        self.filter.trash = on == Some(Quick::Trash);
    }

    fn bar_inner(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let tag = crate::mcp::get(cx).and_then(|bridge| {
            let settings = bridge.read(cx).settings();
            settings.enabled.then(|| settings.allowlist_tag.clone())
        });
        if tag.is_none() && self.ai_only() {
            self.set_place(None);
        }
        (self.ai_root, self.ai_hides, self.ai_at_top) = match &tag {
            None => (None, false, false),
            Some(tag) => {
                let library = self.library.read(cx);
                let scope = flumen_model::AiScope::new(tag.clone());
                let home = library.ai_home(&scope);
                // The main tree leaves the AI folder out only once AI
                // apps have their Index in it, from setup or Move. A
                // folder named AI the person made and shared stays where
                // they see it: sharing a folder never moves it.
                let settled = library.ai_home_index(home, &scope).is_some();
                let root = home.folder().or_else(|| {
                    library
                        .child_folders(None)
                        .into_iter()
                        .find(|f| f.name().eq_ignore_ascii_case(flumen_model::AI_FOLDER))
                        .map(|f| f.id())
                });
                match home {
                    // A private `AI` is the person's own: an ordinary folder
                    // in the main tree, and the AI entry has none to show
                    // and no Move.
                    flumen_model::AiHome::Taken => (None, false, false),
                    flumen_model::AiHome::Top => (root, false, true),
                    flumen_model::AiHome::Folder(_) => (root, root.is_some() && settled, false),
                }
            }
        };
        self.ai_tag = tag;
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
        self.searching = !self.filter.trash
            && !self.filter.query.trim().is_empty()
            && self.search.focus_handle(cx).is_focused(window);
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
        // The old layout's AI view says nothing under its Move row: the
        // row says where the notes are.
        let empty =
            (ids.is_empty() && trash_folders.is_empty() && !(self.ai_only() && self.ai_at_top))
                .then(|| self.empty_text(library));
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
        let edge = self.bar_edge(cx);
        let active_strip = (!self.filter_open)
            .then(|| self.active_filter_strip(&theme, cx))
            .flatten();
        let panel = self
            .filter_open
            .then(|| self.filter_panel(&carried, &theme, window, cx));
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
            .aria_label(tr("Notes"))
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
                    page.delete_picks(window, cx);
                } else {
                    cx.propagate();
                }
            }))
            // `F2` with one row picked and the bar holding the keys, as
            // after a click on a folder, renames that row in place.
            .on_action(cx.listener(
                |page, _: &RenameNote, window, cx| match page.picks.items() {
                    [pick] if page.list_focus.is_focused(window) && page.popover.is_none() => {
                        let pick = *pick;
                        page.rename_row(pick, window, cx);
                    }
                    _ => cx.propagate(),
                },
            ))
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
            .bg(theme.chrome)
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
            .children(panel)
            .child(starred)
            .child(list_head)
            // The design's hint line heads the narrowed list.
            .children(active_strip)
            .children(share_ask)
            .children(notice)
            .child(list)
            .child(foot)
            .child(edge)
            .into_any_element()
    }

    /// The bar's right edge, which drags to widen or narrow it, and whose
    /// double-click puts it back to its first width: an invisible grab over
    /// the bar's last few pixels and its hairline. Over it only the pointer
    /// changes; the hairline keeps its look. The grab's other half, over
    /// the sheet beside the bar, is [`Self::bar_edge_beyond`].
    fn bar_edge(&mut self, cx: &mut Context<Self>) -> AnyElement {
        self.edge_grab("notes-bar-edge", cx)
            .right_0()
            .w(px(crate::ui::GRAB + 1.))
            .child(probe("notes-bar-edge", 0))
            .into_any_element()
    }

    /// The half of the bar's edge grab that lies over the sheet beside the
    /// bar, for the shell to place at the bar's right edge, since the sheet
    /// draws after the bar and would cover a grab drawn by the bar itself.
    pub fn bar_edge_beyond(&mut self, left: f32, cx: &mut Context<Self>) -> AnyElement {
        self.edge_grab("notes-bar-edge-beyond", cx)
            .left(px(left))
            .w(px(crate::ui::GRAB))
            .into_any_element()
    }

    fn edge_grab(&mut self, id: &'static str, cx: &mut Context<Self>) -> Stateful<gpui::Div> {
        div()
            .id(id)
            .absolute()
            .top_0()
            .bottom_0()
            .occlude()
            .cursor_col_resize()
            .on_drag(BarDrag, |_, _, _, cx| cx.new(|_| EdgeGhost))
            .on_click(cx.listener(|page, event: &ClickEvent, _, cx| {
                if event.click_count() == 2 {
                    page.workspace
                        .update(cx, |workspace, cx| workspace.set_bar_width(BAR_WIDTH, cx));
                    cx.notify();
                }
            }))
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
        let (hover, accent, ink) = (theme.hover, theme.accent, theme.ink);

        // The finder over every note is `Ctrl K` and the rail's Find; the
        // field's tooltip names its key.
        let search_box = div()
            .id("notes-search")
            .key_context(NOTES_SEARCH)
            .on_action(cx.listener(|page, _: &SearchNext, _, cx| page.move_search(1, cx)))
            .on_action(cx.listener(|page, _: &SearchPrev, _, cx| page.move_search(-1, cx)))
            .on_action(
                cx.listener(|page, _: &SearchPageNext, _, cx| page.move_search(SEARCH_PAGE, cx)),
            )
            .on_action(
                cx.listener(|page, _: &SearchPagePrev, _, cx| page.move_search(-SEARCH_PAGE, cx)),
            )
            .relative()
            .flex()
            .flex_none()
            .w_full()
            .min_w_0()
            .h(px(crate::ui::H + 2.))
            .px(px(9.))
            .rounded(px(crate::ui::R3))
            .bg(theme.raised)
            .border_1()
            .border_color(if search_focused { accent } else { theme.line })
            .when(search_focused, |field| field.shadow(theme.focus_ring()))
            .text_size(px(crate::ui::TEXT))
            .items_center()
            .gap(px(7.))
            .when(!query_non_empty && !search_focused, |box_el| {
                use crate::key_sheet::{self, ANYWHERE, Way, boxed};
                box_el.tooltip(key_sheet::tooltip(
                    tr("Filter the notes; find any note"),
                    &[Way::Bound(boxed::<crate::search::ToggleSearch>, ANYWHERE)],
                ))
            })
            .child(
                div()
                    .flex_none()
                    .text_color(theme.ink_3)
                    .child(crate::ui::glyph(icon::SEARCH, crate::ui::ICON_SM)),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .child(self.search.clone())
                    .child(probe("notes-search-field", 0)),
            )
            // The design keeps no x in the field: the hint line under the
            // top row clears the search with the filters.
            .child(probe("notes-search", 0));

        let filter = self
            .bar_button(
                Control::Filter,
                "notes-filter",
                tr("Filter & saved filters"),
                icon::FILTER,
                theme,
                cx,
            )
            .aria_expanded(self.filter_open)
            .tooltip(crate::key_sheet::tooltip(tr("Filter & saved filters"), &[]))
            .hover(move |s| s.bg(hover).text_color(ink))
            .when(has_filter, |b| {
                b.bg(theme.accent_soft).text_color(theme.accent_ink)
            })
            .when(!has_filter && self.filter_open, |b| {
                b.bg(theme.press).text_color(theme.ink)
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
            .bar_button(
                Control::Plus,
                "notes-new",
                tr("New note"),
                icon::PLUS,
                theme,
                cx,
            )
            .aria_expanded(plus_open)
            // Ctrl+1 and Ctrl+N make a note page, as the menu's first item does.
            .tooltip(crate::key_sheet::tooltip(
                tr("New note"),
                &[crate::key_sheet::Way::Bound(
                    crate::key_sheet::boxed::<crate::shell::NewScratch>,
                    crate::key_sheet::ANYWHERE,
                )],
            ))
            .text_color(if plus_open {
                theme.accent_ink
            } else {
                theme.ink_3
            })
            .when(plus_open, |b| b.bg(theme.accent_soft))
            .hover(move |s| s.bg(hover).text_color(ink))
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
            .flex_col()
            .px(px(8.))
            .pb(px(8.))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .h(px(crate::titlebar::MAIN_HEIGHT))
                    .items_center()
                    .gap(px(2.))
                    .child(
                        div()
                            .id("notes-bar-head")
                            .flex_1()
                            .h_full()
                            .flex()
                            .items_center()
                            .pl(px(4.))
                            .window_control_area(gpui::WindowControlArea::Drag)
                            .font_family(crate::ui::display_face())
                            .text_size(px(crate::ui::TEXT_MD))
                            .font_weight(crate::ui::SEMIBOLD)
                            .text_color(theme.ink)
                            .child(tr("Notes")),
                    )
                    .child(filter)
                    .child(div().relative().child(plus).children(plus_popup)),
            )
            .child(search_box)
            .into_any_element()
    }

    /// Compact list header between the map/filter and the note list: count +
    /// active filter summary on the left, Sort selector dropdown on the right.
    fn list_head(&mut self, count: usize, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let active_saved = self.active_saved_filter(cx);
        let summary = if self.filter.trash {
            tr("Deleted notes").to_owned()
        } else {
            let base = trn!("{count} note", "{count} notes", count);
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
        let (hover, ink, ring) = (theme.hover, theme.ink, theme.focus_ring());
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
            .aria_label(tr("Sort notes"))
            .aria_expanded(sort_open)
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.))
            .h(px(crate::ui::H_SM))
            .px(px(6.))
            .rounded(px(crate::ui::R2))
            .text_size(px(crate::ui::TEXT_SM))
            .text_color(theme.ink_3)
            .cursor_pointer()
            .when(sort_open, |b| b.bg(theme.press).text_color(theme.ink))
            .hover(move |s| s.bg(hover).text_color(ink))
            .focus_visible(move |s| s.shadow(ring.clone()))
            .child(tr(self.filter.sort.label()))
            .child(crate::ui::glyph(icon::DOWN, crate::ui::ICON_SM))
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
        glyph: Glyph,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Stateful<gpui::Div> {
        let handle = self.controls.handle(control, cx);
        let ring = theme.focus_ring();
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
            .size(px(crate::ui::H))
            .rounded(px(crate::ui::R3))
            .text_color(theme.ink_3)
            .focus_visible(move |s| s.shadow(ring.clone()))
            .child(crate::ui::glyph(glyph, crate::ui::ICON))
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
                // As the shared menus mark the choice in use: the order in
                // the accent's ink, with its check at the right.
                let on = each == sort;
                tags::menu_item_icon(id, tr(each.label()), None, &handle, theme)
                    .aria_selected(on)
                    .when(on, |item| {
                        item.text_color(theme.accent_ink).child(
                            div()
                                .flex_none()
                                .ml_auto()
                                .child(crate::ui::glyph(icon::CHECK, crate::ui::ICON)),
                        )
                    })
                    .child(probe("notes-sort-item", k))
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
            .aria_label(tr("Sort"))
            .flex()
            .flex_col()
            .w(px(170.))
            .gap(px(2.))
            .children(items)
            .into_any_element()
    }

    fn plus_menu(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        use crate::editor::icons::menu;
        let item =
            |page: &mut Self, k: usize, id: &'static str, label, layout, cx: &mut Context<Self>| {
                let handle = page.controls.handle(Control::MenuItem(k), cx);
                let glyph = layout_icon(layout);
                tags::menu_item_icon(id, label, Some(glyph), &handle, theme)
                    .child(probe(id, 0))
                    .cursor_pointer()
                    .on_click(cx.listener(move |page, _, _, cx| page.create(layout, cx)))
                    .into_any_element()
            };
        let space = item(
            self,
            0,
            "new-canvas",
            tr("New note space"),
            Layout::Canvas,
            cx,
        );
        let page = item(self, 1, "new-pages", tr("New note page"), Layout::Pages, cx);
        let pdf = {
            let handle = self.controls.handle(Control::MenuItem(3), cx);
            let label = tr("Open a file\u{2026}");
            tags::menu_item_icon("new-open", label, Some(menu::FILE), &handle, theme)
                .child(probe("new-open", 0))
                .cursor_pointer()
                .on_click(cx.listener(move |page, _, window, cx| {
                    page.popover = None;
                    page.leave_trash();
                    crate::open_file::pick_and_open(page.library.clone(), window, cx);
                    cx.notify();
                }))
                .into_any_element()
        };
        let open_folder = {
            let handle = self.controls.handle(Control::MenuItem(4), cx);
            let label = tr("Open a folder\u{2026}");
            tags::menu_item_icon("new-open-folder", label, Some(menu::FOLDER), &handle, theme)
                .child(probe("new-open-folder", 0))
                .cursor_pointer()
                .on_click(cx.listener(move |page, _, window, cx| {
                    page.popover = None;
                    page.leave_trash();
                    crate::open_file::pick_folder_and_open(page.library.clone(), window, cx);
                    cx.notify();
                }))
                .into_any_element()
        };

        let folder = {
            // Keys walk the items in the order they show, as the design
            // lists them: space, page, folder, then the two opens.
            let handle = self.controls.handle(Control::MenuItem(2), cx);
            tags::menu_item_icon(
                "new-folder",
                tr("New folder"),
                Some(menu::FOLDER),
                &handle,
                theme,
            )
            .child(probe("new-folder", 0))
            .cursor_pointer()
            .on_click(cx.listener(|page, _, window, cx| page.new_folder(None, window, cx)))
            .into_any_element()
        };

        div()
            .id("notes-new-menu")
            .role(Role::Menu)
            .aria_label(tr("New note"))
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
        let ring = theme.focus_ring();
        let undo = undoes.then(|| {
            let button = div()
                .id("notice-undo")
                .track_focus(&undo)
                .role(Role::Button)
                .aria_label(tr("Undo"));
            crate::ui::toast_action(button, theme)
                .focus_visible({
                    let ring = ring.clone();
                    move |s| s.shadow(ring.clone())
                })
                .child(tr("Undo"))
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
            .aria_label(tr("Dismiss"));
        let close = crate::ui::toast_action(close, theme)
            .justify_center()
            .w(px(26.))
            .px_0()
            .focus_visible(move |s| s.shadow(ring.clone()))
            .child(crate::ui::glyph(icon::CLOSE, crate::ui::ICON_SM))
            .child(probe("notice-dismiss", 0))
            .on_click(cx.listener(|page, _, window, cx| {
                if page.controls.focused(window) == Some(Control::NoticeDismiss) {
                    window.focus(&page.list_focus, cx);
                }
                page.clear_notice(cx);
            }));
        let card = crate::ui::toast(theme)
            .id("notes-toast")
            .cursor_pointer()
            .on_click(|_, _, cx| cx.stop_propagation())
            .occlude()
            .relative()
            .gap(px(4.))
            .max_w(px(460.))
            .h_auto()
            .min_h(px(38.))
            .py(px(4.))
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
            tr("The Trash is empty.")
        } else if library.notes(&NoteFilter::default()).is_empty() && !self.filter.trash {
            tr("No notes yet. Make one with +.")
        } else if !self.filter.query.trim().is_empty() {
            tr("No note’s name holds that.")
        } else if self.ai_only() && !self.narrows() {
            tr("No notes from AI apps yet.")
        } else {
            tr("No notes match the filters.")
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
        let (hover, accent, red) = (theme.hover, theme.accent, theme.danger);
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
                .h(px(crate::ui::H_SM))
                .px(px(8.))
                .rounded(px(crate::ui::R2))
                .border_1()
                .text_size(px(crate::ui::TEXT_SM))
                .font_weight(crate::ui::MEDIUM)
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
            .border_color(theme.line);
        if armed {
            // The question on its own line, so it reads whole at any bar
            // width, and its two buttons under it at the right.
            div()
                .flex()
                .flex_col()
                .flex_none()
                .gap(px(6.))
                .pt(px(8.))
                .pb(px(8.))
                .pl(px(12.))
                .pr(px(8.))
                .border_b_1()
                .border_color(theme.line)
                .bg(red.opacity(0.06))
                .child(
                    div()
                        .text_size(px(crate::ui::TEXT_SM))
                        .line_height(gpui::relative(1.35))
                        .font_weight(crate::ui::SEMIBOLD)
                        .text_color(red)
                        .child(trn!(
                            "Delete {count} note for good?",
                            "Delete {count} notes for good?",
                            count
                        )),
                )
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap(px(4.))
                        .child(
                            small("trash-empty-cancel")
                                .track_focus(&cancel_handle)
                                .role(Role::Button)
                                .aria_label(tr("Cancel emptying Trash"))
                                .border_color(theme.line_2)
                                .bg(theme.raised)
                                .text_color(theme.ink)
                                .hover(move |s| s.bg(hover))
                                .focus_visible(move |s| s.border_color(accent))
                                .child(tr("Cancel"))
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
                                .aria_label(trn!(
                                    "Delete {count} note for good",
                                    "Delete {count} notes for good",
                                    count
                                ))
                                .border_color(red)
                                .bg(red)
                                .text_color(theme.sheet)
                                .font_weight(crate::ui::SEMIBOLD)
                                .hover(|s| s.opacity(0.9))
                                .focus_visible(move |s| s.border_color(theme.ink))
                                .child(tr("Delete"))
                                .child(probe("trash-empty", 0))
                                .cursor_pointer()
                                .on_click(empty_all),
                        ),
                )
                .into_any_element()
        } else {
            // The design's Trash heads its list with the count line and
            // the sort, as the other views do; Empty... stays beside them.
            let summary = trn!("{count} note", "{count} notes", count);
            line.child(
                div()
                    .id("trash-count")
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(crate::ui::TEXT_XS))
                    .text_color(theme.ink_3)
                    .tooltip(|_, cx| cx.new(|_| bar_tree::IconTip(TRASH_RETENTION_TIP)).into())
                    .child(summary),
            )
            .when(count > 0, |line| {
                line.child(
                    small("trash-empty")
                        .track_focus(&empty_handle)
                        .role(Role::Button)
                        .aria_label(tr("Empty Trash"))
                        .border_color(gpui::transparent_black())
                        .text_color(theme.ink_3)
                        .hover(move |s| s.bg(red.opacity(0.12)).text_color(red))
                        .focus_visible(move |s| s.border_color(accent))
                        .child(tr("Empty\u{2026}"))
                        .child(probe("trash-empty", 0))
                        .cursor_pointer()
                        .on_click(empty_all),
                )
            })
            .child(self.sort_button(theme, cx))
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
        let in_trash = self.filter.trash;
        // The design's quiet small buttons: 28 px, 12 px words in `ink_2`,
        // a 14 px icon in `ink_3`.
        let foot_button = |id: &'static str, handle: &FocusHandle, label: String, on: bool| {
            let ring = theme.focus_ring();
            crate::ui::button_frame(
                div()
                    .id(id)
                    .track_focus(handle)
                    .role(Role::Button)
                    .aria_label(label),
                crate::ui::Kind::Quiet,
                crate::ui::Size::Small,
                true,
                theme,
            )
            .gap(px(6.))
            .when(on, |b| b.bg(theme.accent_soft).text_color(theme.accent_ink))
            .focus_visible(move |s| s.shadow(ring.clone()))
        };
        let glyph = |glyph: Glyph, on: bool| {
            div()
                .text_color(if on { theme.accent_ink } else { theme.ink_3 })
                .child(crate::ui::glyph(glyph, crate::ui::ICON_SM))
        };
        // Only for someone who has flashcards.
        let has_cards = self.library.read(cx).has_cards();
        let study = has_cards.then(|| {
            let handle = self.controls.handle(Control::StudyDue, cx);
            foot_button(
                "notes-study-due",
                &handle,
                tr("Study due cards").to_owned(),
                false,
            )
            .child(glyph(icon::CARDS, false))
            .child(tr("Study"))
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
                trf!("Trash, {count}", count = count)
            } else {
                tr("Trash").to_owned()
            };
            foot_button("notes-trash-toggle", &handle, label, in_trash)
                .child(glyph(icon::TRASH, in_trash))
                .child(tr("Trash"))
                .when(count > 0, |b| {
                    b.child(
                        div()
                            .font_weight(crate::ui::REGULAR)
                            .text_color(if in_trash {
                                theme.accent_ink
                            } else {
                                theme.ink_3
                            })
                            .child(count.to_string()),
                    )
                })
                .child(probe("notes-trash-toggle", 0))
                .cursor_pointer()
                .on_click(cx.listener(|page, _, _, cx| {
                    page.quick_view(Quick::Trash, cx);
                    page.delete_armed = None;
                    page.empty_trash_armed = false;
                    page.clear_notice(cx);
                    page.popover = None;
                    cx.notify();
                }))
        };

        div()
            .flex()
            .flex_none()
            .items_center()
            .h(px(40.))
            .px(px(6.))
            .border_t_1()
            .border_color(theme.line)
            .children(study)
            .child(div().flex_1())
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
                text_button("filter-clear", tr("Clear the filters").to_owned(), theme)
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
        let list = crate::autoscroll::list(
            list,
            |page: &mut Self| &mut page.auto,
            |page| page.list_scroll.0.borrow().base_handle.clone(),
            cx,
        );
        let handle = self.list_scroll.0.borrow().base_handle.clone();
        crate::scrollbar::over(list, handle, self.list_bar.clone())
    }

    /// The search's lit result, while the field holds words and the keys.
    pub(super) fn lit_result(&self) -> Option<BarHit> {
        let last = self.bar_results.len().checked_sub(1)?;
        self.searching
            .then(|| self.bar_results[self.search_at.min(last)].0)
    }

    /// Lights the result `by` places on, within the list, and scrolls its
    /// line into view.
    fn move_search(&mut self, by: isize, cx: &mut Context<Self>) {
        let Some(last) = self.bar_results.len().checked_sub(1) else {
            return;
        };
        let at = (self.search_at.min(last) as isize + by).clamp(0, last as isize) as usize;
        self.search_at = at;
        self.tree_scroll
            .scroll_to_item(self.bar_results[at].1, ScrollStrategy::Nearest);
        cx.notify();
    }

    /// Lights `hit` as the pointer passes over it while the search holds
    /// the keys, so the pointer and the keys share one lit result.
    pub(super) fn point_at_result(&mut self, hit: BarHit, cx: &mut Context<Self>) {
        if !self.searching {
            return;
        }
        if let Some(at) = self.bar_results.iter().position(|(each, _)| *each == hit)
            && at != self.search_at
        {
            self.search_at = at;
            cx.notify();
        }
    }

    pub(crate) fn clear_filters(&mut self) {
        self.places = Places::default();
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
            let name = trf!("{title}, {kind}", title = row.title, kind = kind);
            let today = Clock::today(cx);
            let left = row.trashed_at.map(|at| days_left(at, today));
            let armed = self.delete_armed == Some(id);
            let red = theme.danger;
            let ring = theme.focus_ring();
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
                               glyph: Glyph,
                               label: &'static str,
                               tint: gpui::Hsla| {
                keys::keep_keys_on_click(keys::tab_stop(div().id(key), Role::Button, label, theme))
                    .relative()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(crate::ui::H_SM))
                    .rounded(px(crate::ui::R2))
                    .text_color(theme.ink_3)
                    .cursor_pointer()
                    .hover(move |s| s.bg(tint.opacity(0.11)).text_color(tint))
                    .tooltip(move |_, cx| cx.new(|_| bar_tree::IconTip(label)).into())
                    .child(crate::ui::glyph(glyph, crate::ui::ICON_SM))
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
                .rounded(px(crate::ui::R2))
                .text_size(px(crate::ui::TEXT));
            let line = if armed {
                line.bg(red.opacity(0.1))
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(crate::ui::TEXT_SM))
                            .text_color(red)
                            .child(tr("Delete for good?"))
                            .child(probe("row-title", ix)),
                    )
                    .child(
                        div()
                            .id("delete-cancel")
                            .flex()
                            .flex_none()
                            .items_center()
                            .h(px(crate::ui::H_SM))
                            .px(px(8.))
                            .rounded(px(crate::ui::R2))
                            .text_size(px(crate::ui::TEXT_SM))
                            .font_weight(crate::ui::MEDIUM)
                            .text_color(theme.ink_2)
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover).text_color(theme.ink))
                            .child(tr("Cancel"))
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
                            tr("Delete for good"),
                            theme,
                        ))
                        .relative()
                        .flex()
                        .flex_none()
                        .items_center()
                        .h(px(crate::ui::H_SM))
                        .px(px(8.))
                        .rounded(px(crate::ui::R2))
                        .bg(red)
                        .text_size(px(crate::ui::TEXT_SM))
                        .font_weight(crate::ui::SEMIBOLD)
                        .text_color(theme.sheet)
                        .cursor_pointer()
                        .hover(|s| s.opacity(0.9))
                        .child(tr("Delete"))
                        .child(probe("row-delete", ix))
                        .on_click(cx.listener(move |page, _, _, cx| {
                            cx.stop_propagation();
                            page.trash_delete_click(id, cx);
                        })),
                    )
            } else {
                // The design's Trash row: "Restore <name>" after the undo
                // mark, which puts the note back in one click. Its last
                // days show beside it; Delete for good shows over the
                // row's end under the pointer or the keys.
                let soon = left.filter(|left| *left <= 3).map(|left| {
                    div()
                        .flex_none()
                        .text_size(px(crate::ui::TEXT_SM))
                        .text_color(theme.warn)
                        .child(if left <= 0 {
                            tr("today").to_owned()
                        } else {
                            trf!("{count}d", count = left)
                        })
                });
                let shown = keys.contains_focused(window, cx);
                let restore_label = trf!("Restore {title}", title = row.title);
                let restore = keys::keep_keys_on_click(keys::tab_stop(
                    div().id("trash-title"),
                    Role::Button,
                    restore_label.clone(),
                    theme,
                ))
                .relative()
                .flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .gap(px(8.))
                .h_full()
                .rounded(px(crate::ui::R2))
                .focus_visible(move |s| s.shadow(ring.clone()))
                .text_color(theme.ink)
                .tooltip(move |_, cx| cx.new(|_| tip.clone()).into())
                .child(bar_tree::row_icon(icon::UNDO, false, theme))
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(restore_label)
                        .child(probe("row-title", ix)),
                )
                .child(probe("row-restore", ix))
                .cursor_pointer()
                .on_click(cx.listener(move |page, _, _, cx| {
                    cx.stop_propagation();
                    page.delete_armed = None;
                    page.edit(cx, |library, now| library.restore_space(id, now));
                    page.restored(id, cx);
                }));
                let delete =
                    icon_button("delete-for-good", icon::TRASH, tr("Delete for good"), red)
                        .child(probe("row-delete", ix))
                        .cursor_pointer()
                        .on_click(cx.listener(move |page, _, _, cx| {
                            cx.stop_propagation();
                            page.trash_delete_click(id, cx);
                        }));
                line.hover(move |s| s.bg(hover))
                    .child(restore)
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
                                div().rounded(px(crate::ui::R2)).bg(theme.chrome).child(
                                    div()
                                        .flex()
                                        .gap(px(2.))
                                        .pl(px(6.))
                                        .rounded(px(crate::ui::R2))
                                        .bg(hover)
                                        .child(delete),
                                ),
                            ),
                    )
            };
            return div().px(px(6.)).child(line).into_any_element();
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
                .pl(px(ROW_TEXT_AT))
                .text_size(px(crate::ui::TEXT_XS))
                .text_color(theme.ink_3)
                .child(kind)
                .into_any_element()
        } else {
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .pl(px(ROW_TEXT_AT))
                .overflow_hidden()
                .text_size(px(crate::ui::TEXT_XS))
                .text_color(theme.ink_3)
                // Each tag as the shared chip draws its name: the `#` alone
                // in the tag's colour.
                .children(row.tags.into_iter().take(ROW_CHIPS).map(|(name, color)| {
                    div()
                        .flex()
                        .flex_none()
                        .max_w(px(74.))
                        .min_w_0()
                        .child(
                            div()
                                .flex_none()
                                .font_weight(crate::ui::SEMIBOLD)
                                .text_color(theme.tag_dot(color))
                                .child("#"),
                        )
                        .child(div().min_w_0().truncate().child(name))
                }))
                .when(more > 0, |chips| {
                    chips.child(
                        div()
                            .flex_none()
                            .text_color(theme.ink_3)
                            .child(format!("+{more}")),
                    )
                })
                .into_any_element()
        };
        let drag_name = row.title.clone();
        let name = trf!("{title}, {kind}", title = row.title, kind = kind);
        let title = div()
            .relative()
            .flex_1()
            .min_w_0()
            .truncate()
            .child(row.title)
            .child(probe("row-title", ix))
            .into_any_element();
        let keys = self.row_keys(id, cx);
        let open = self.library.read(cx).ui().open_space() == Some(id)
            && self.library.read(cx).ui().page() == Page::Spaces;
        let star = row.star;
        let muted = theme.ink_3;
        let row_star = div()
            .id(SharedString::from(format!("star-{id}")))
            .role(Role::Button)
            .aria_label(if star { tr("Unstar") } else { tr("Star") })
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(crate::ui::H_SM))
            .rounded(px(crate::ui::R2))
            .text_color(if star {
                theme.accent_ink
            } else {
                gpui::transparent_black()
            })
            .when(!star, |s| {
                s.group_hover(row_menu::ROW_GROUP, move |s| s.text_color(muted))
            })
            .child(match star {
                true => crate::editor::icons::drawn(
                    Glyph {
                        stroke: icon::STAR.stroke,
                        fill: icon::STAR.stroke,
                    },
                    crate::editor::icons::Pen::sized(crate::ui::ICON_SM),
                    theme.accent_ink,
                ),
                false => crate::ui::glyph(icon::STAR, crate::ui::ICON_SM),
            })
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
            .gap(px(8.))
            .min_w_0()
            .child(bar_tree::row_icon(layout_icon(row.layout), open, theme))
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
                        .text_color(theme.ink_3)
                        .child(crate::ui::glyph(icon::LINK, crate::ui::ICON_SM))
                        .child(probe("row-linked", ix)),
                )
            })
            .child(row_star)
            .child(self.row_more(ix, id, theme, window, cx));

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
            .gap(px(2.))
            .h(px(ROW_HEIGHT))
            .w_full()
            .pl(px(8.))
            .pr(px(4.))
            .rounded(px(crate::ui::R2))
            .text_size(px(crate::ui::TEXT))
            .text_color(theme.ink)
            .when(open, |line| {
                line.bg(theme.accent_soft).font_weight(crate::ui::SEMIBOLD)
            })
            .tooltip(move |_, cx| cx.new(|_| tip.clone()).into())
            .children(spine)
            .child(top_line)
            .child(second_line)
            .when(!open, |line| line.hover(move |s| s.bg(hover)))
            .on_mouse_down(
                gpui::MouseButton::Right,
                cx.listener(move |page, _, window, cx| {
                    // Or the press would take the keys from the menu.
                    window.prevent_default();
                    page.open_row_menu(id, window, cx)
                }),
            )
            .map(|line| {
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
        div().px(px(6.)).child(line).into_any_element()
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

    /// The keyed note's Study and `...`, which the Ribbon shows at its right
    /// end, taken once a frame by the shell. Taking it before the panes are
    /// drawn drops what an earlier frame left.
    pub fn take_ribbon_corner(&mut self) -> Option<crate::editor::RibbonEnd> {
        self.ribbon_corner.take()
    }

    /// How far up the page bar of the pane last drawn has slid.
    pub fn bar_shift(&self) -> f32 {
        self.bar_shift
    }

    /// Whether the page bar of the pane last drawn lies on its cover, and
    /// if so whether the picture behind its right end is light.
    pub fn bar_glass(&self) -> Option<bool> {
        self.bar_glass
    }

    /// The palette for a control in the page bar of the pane being drawn:
    /// drawn for a picture while the bar lies on the note's cover.
    fn bar_theme(&self, theme: &Theme) -> Theme {
        match self.bar_glass {
            Some(light) => theme.over_picture(light),
            None => *theme,
        }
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
        let workspace_editor = matches!(space.layout(), Layout::Pages | Layout::Canvas)
            .then(|| workspace.editor(id))
            .flatten();
        self.bar_glass = workspace_editor
            .as_ref()
            .and_then(|editor| editor.read(cx).bar_glass())
            .map(|tone| tone.right);
        let bar_theme = self.bar_theme(theme);
        let head = match space.layout() {
            Layout::Pages => workspace.editor(id).and_then(|editor| {
                let (_, width, zoom) = editor.read(cx).sheet_head()?;
                Some((editor, width, zoom))
            }),
            Layout::Canvas | Layout::Pdf => None,
        };
        // A note page's name sits under its bar, cut off where it scrolls up
        // beneath it, as the text is, and the note's corner sits in the bar.
        let bar = head
            .as_ref()
            .and_then(|(editor, _, _)| editor.read(cx).page_bar_height());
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
                .children(pdf.clone())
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
                tr("This note can’t be opened"),
                reason.to_owned().into(),
                theme,
            ),
            (None, None) => card(
                layout_label(space.layout()),
                tr("Opening the note.").into(),
                theme,
            ),
        };
        let title = display_title(space).to_string();
        // In the Ribbon style the pane keeps no corner of its own: the
        // keyed note's controls sit at the Ribbon's right end, and the
        // other pane shows none of them.
        let ribbon = crate::theme::ribbon();
        let study = self.review_button(id, title, ribbon && !passive, &bar_theme, window, cx);
        let (study_keys, study_face, study_bare, study_number) = match study {
            Some(study) => (Some(study.keys), study.face, study.bare, Some(study.number)),
            None => (None, None, None, None),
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
        // The session's timer floats left of the `...`; the row keeps its
        // room there. With the Ribbon the timer sits in the Ribbon.
        let timer_room = (in_session && !ribbon)
            .then(|| div().flex_none().w(px(crate::session::TIMER_WIDTH + 6.)));
        let compact = compact_bar(self.pane_width.get());
        // The notes that link here, beside the tasks and sessions that do.
        let from_count = linked_from.len();
        // A quiet control as Study is: the link icon, "Links" and the
        // count, with no frame; the tooltip says it in full. `large` at
        // the Ribbon's size.
        let from_label: SharedString = trn!(
            "Linked from {count} note",
            "Linked from {count} notes",
            from_count
        )
        .into();
        let from_chip = |compact: bool, large: bool, cx: &mut Context<Self>| {
            crate::ui::count_frame_sized(
                keys::keep_keys_on_click(keys::tab_stop(
                    div().id("linked-from"),
                    Role::Button,
                    from_label.clone(),
                    &bar_theme,
                )),
                icon::LINK,
                tr("Links"),
                from_count.to_string(),
                false,
                compact,
                large,
                &bar_theme,
            )
            .when(from_open, |button| {
                button.bg(bar_theme.press).text_color(bar_theme.ink)
            })
            .tooltip(crate::key_sheet::tooltip(
                from_label.clone(),
                &[crate::key_sheet::PRESS],
            ))
            .child(probe("linked-from", usize::from(passive)))
            .cursor_pointer()
            .on_click(cx.listener(move |page, _, _, cx| {
                if !page.linked_from_open.remove(&id) {
                    page.linked_from_open.insert(id);
                    page.linked_open.remove(&id);
                }
                cx.notify();
            }))
            .into_any_element()
        };
        let linked_chip = |compact: bool, large: bool, cx: &mut Context<Self>| {
            crate::ui::count_frame_sized(
                keys::keep_keys_on_click(keys::tab_stop(
                    div().id("linked"),
                    Role::Button,
                    tr("Linked"),
                    &bar_theme,
                )),
                icon::TASKS,
                tr("Linked"),
                count.to_string(),
                false,
                compact,
                large,
                &bar_theme,
            )
            .when(open, |button| {
                button.bg(bar_theme.press).text_color(bar_theme.ink)
            })
            .child(probe("space-linked", usize::from(passive)))
            .cursor_pointer()
            .on_click(cx.listener(move |page, event: &ClickEvent, window, cx| {
                if !page.linked_open.remove(&id) {
                    page.linked_open.insert(id);
                    page.linked_from_open.remove(&id);
                    // Opened by the keys, the panel takes them, as it
                    // sits past the note's text, which keeps `Tab`.
                    if matches!(event, ClickEvent::Keyboard(_)) {
                        window.focus(&page.linked_keys, cx);
                    }
                }
                cx.notify();
            }))
            .into_any_element()
        };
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
        // A PDF's Find, between Study and the `...`, as in the design.
        let find = (!passive && space.layout() == Layout::Pdf)
            .then(|| pdf.clone())
            .flatten()
            .map(|view| pdf_find_button(view, ribbon, theme));
        // A page bar slides away as the page scrolls down, unless something
        // from it is open or has the keys; the pane's controls go with it.
        let held = open
            || from_open
            || (!passive
                && (self.timer_keys
                    || self.corner_keys.contains_focused(window, cx)
                    || match &self.popover {
                        Some(Popover::NoteMenu(at)) => *at == id,
                        Some(Popover::Link {
                            space, row: false, ..
                        }) => *space == id,
                        _ => false,
                    }));
        let shift = match (&workspace_editor, &pdf) {
            (_, Some(view)) => view.update(cx, |view, cx| {
                view.settle_bar(held, window, cx);
                view.bar_shift()
            }),
            (Some(editor), None) => editor.update(cx, |editor, cx| {
                editor.settle_bar(held, window, cx);
                editor.bar_shift()
            }),
            (None, None) => 0.,
        };
        self.bar_shift = shift;
        let mut corner = None;
        if ribbon {
            // The Ribbon's right end, in the design's order: Study, Links,
            // Linked, then the session's timer, which the shell adds, a
            // PDF's Find and the `...`. Each count in both its forms, as
            // the Ribbon's line decides which one shows.
            if !passive {
                let mut counts = Vec::new();
                if let (Some(worded), Some(bare), Some(number)) =
                    (study_face, study_bare, study_number)
                {
                    counts.push(crate::editor::RibbonCount {
                        word: tr("Study"),
                        number,
                        worded,
                        bare,
                    });
                }
                if from_count > 0 {
                    counts.push(crate::editor::RibbonCount {
                        word: tr("Links"),
                        number: from_count.to_string().into(),
                        worded: from_chip(false, true, cx),
                        bare: from_chip(true, true, cx),
                    });
                }
                if count > 0 {
                    counts.push(crate::editor::RibbonCount {
                        word: tr("Linked"),
                        number: count.to_string().into(),
                        worded: linked_chip(false, true, cx),
                        bare: linked_chip(true, true, cx),
                    });
                }
                let buttons = usize::from(find.is_some()) + 1;
                self.ribbon_corner = Some(crate::editor::RibbonEnd {
                    counts,
                    timer: None,
                    rest: find.into_iter().chain(Some(more)).collect(),
                    buttons,
                    frame: Some(controls(div(), cx)),
                });
            }
        } else {
            // The note's own corner, in one row: Study, Links, Linked, the
            // timer's room and the `...`. The pane's zoom sits left of it,
            // or under it in a pane too narrow for one row, so the page
            // learns how wide it is; undo and redo sit at the bar's left
            // end. A PDF's zoom sits left of the corner too.
            let measured_pdf = pdf.clone().map(|view| {
                gpui::canvas(
                    |_, _, _| {},
                    move |bounds, _, window, cx| {
                        let now = f32::from(bounds.size.width);
                        if (view.read(cx).corner_width() - now).abs() > 0.5 {
                            let view = view.clone();
                            window.on_next_frame(move |_, cx| {
                                view.update(cx, |view, cx| {
                                    if view.set_corner_width(now) {
                                        cx.notify();
                                    }
                                });
                            });
                        }
                    },
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full()
            });
            let measured = workspace_editor.clone().map(|editor| {
                gpui::canvas(
                    |_, _, _| {},
                    move |bounds, _, window, cx| {
                        let now = f32::from(bounds.size.width);
                        if (editor.read(cx).corner_width() - now).abs() > 0.5 {
                            let editor = editor.clone();
                            window.on_next_frame(move |_, cx| {
                                editor.update(cx, |editor, cx| {
                                    if editor.set_corner_width(now) {
                                        cx.notify();
                                    }
                                });
                            });
                        }
                    },
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full()
            });
            let from = (from_count > 0).then(|| from_chip(compact, false, cx));
            let linked = (count > 0).then(|| linked_chip(compact, false, cx));
            corner = Some(
                controls(div(), cx)
                    .absolute()
                    .top(px(match bar {
                        Some(_) => crate::editor::PAGE_BAR_ROW_TOP,
                        None => CORNER_TOP,
                    } - shift))
                    .right(px(MORE_RIGHT))
                    .h(px(crate::editor::CLUSTER_ROW))
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .children(measured)
                    .children(measured_pdf)
                    .when(!passive, |corner| {
                        keys::keep_keys_on_click(corner.track_focus(&self.corner_keys))
                    })
                    // The divider after the zoom, which sits just left of
                    // here.
                    .child(crate::ui::divider(&bar_theme).ml(px(0.)))
                    .children(study_keys)
                    .children(study_face)
                    .children(from)
                    .children(linked)
                    .children(timer_room)
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(2.))
                            .children(find)
                            .child(more),
                    ),
            );
        }
        // A single-note review covers the sheet, and its name with it.
        let heading = match &self.reviewing {
            Some(reviewing) if !passive && !reviewing.is_multi() => None,
            _ => self.heading(space, head, theme, window, cx),
        };
        // Over the whole pane, whose top left is the body's, so the heading
        // places itself from there, as the editor's own floating parts do;
        // on a note page, over the page under its bar, whose top left is
        // the text's.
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
            // The page lies under its bar, from the pane's top: the name
            // is cut off at the bar's foot as it slides, as the text is.
            match bar {
                Some(bar) => {
                    let clip = bar - shift;
                    let place = div()
                        .absolute()
                        .top(px(clip))
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .overflow_hidden();
                    controls(place, cx).child(measure).child(
                        div()
                            .absolute()
                            .top(px(-clip))
                            .left_0()
                            .right_0()
                            .bottom_0()
                            .child(heading),
                    )
                }
                None => controls(div().absolute().top_0().left_0().size_full(), cx)
                    .child(measure)
                    .child(heading),
            }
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
                                .top(px(if crate::theme::ribbon() {
                                    RIBBON_PANEL_TOP
                                } else {
                                    90.
                                }))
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
                                .top(px(if crate::theme::ribbon() {
                                    RIBBON_PANEL_TOP
                                } else {
                                    90.
                                }))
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
            .children(corner)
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
        // The field takes the name's own place, size and weight, with no
        // frame, so renaming is typing into the title itself: a page's
        // 42 px name at its zoom, a space's 18 px chip, a PDF's hero.
        // With the Ribbon a space's name sits in its floating label, at
        // 14 px.
        let in_label = crate::theme::ribbon() && space.layout() == Layout::Canvas;
        let (size, line) = match (space.layout(), &head) {
            (Layout::Canvas, _) if in_label => (crate::ui::TEXT_MD, LABEL_ROW),
            (Layout::Canvas, _) => (18., 32.),
            (_, Some((_, _, zoom))) => {
                (HEADING_SIZE * zoom, crate::editor::FLOW_TITLE_ROW_PX * zoom)
            }
            (_, None) => (crate::pdf::HERO_TITLE, crate::pdf::HERO_TITLE_LINE),
        };
        let field = renaming.then(|| {
            self.title
                .update(cx, |field, cx| field.set_in_bar(size, line, cx));
            let text = theme.text;
            let selected = theme.hover;
            // It takes every press on it, so none reaches the note, the
            // canvas, or the PDF under it: the second press of a
            // double-click that started the rename lands here, and a
            // press anywhere in it keeps the rename going.
            keys::keep_keys_on_click(div().id("note-rename-field"))
                .occlude()
                .relative()
                .flex_shrink(1.)
                .min_w(px(120.))
                .max_w_full()
                .map(|field| match space.layout() {
                    // As wide as the name on a space's chip, where a
                    // longer name scrolls.
                    Layout::Canvas => field
                        .w(rename_width(self.title.read(cx).text(), size, window))
                        .px(px(6.))
                        .rounded(px(6.))
                        .bg(selected),
                    // In a PDF's hero, in the name's place.
                    Layout::Pdf => field.w_full().font_family(crate::ui::display_face()),
                    // A page's whole title row, every line of a wrapped
                    // title included, so a press on any of them stays in
                    // the field.
                    _ => field
                        .flex_1()
                        .h_full()
                        .font_family(crate::ui::display_face()),
                })
                .font_weight(match in_label {
                    true => crate::ui::SEMIBOLD,
                    false => gpui::FontWeight::BOLD,
                })
                .text_color(text)
                .child(self.title.clone())
                .child(probe("note-rename", 0))
                .into_any_element()
        });
        let Some((editor, width, zoom)) = head else {
            // A note space or a PDF, or a page still opening.
            if space.layout() == Layout::Canvas {
                // The name the notes bar lists, as the design heads a space
                // with it, whether typed or taken from the first line.
                let named = space.title().is_some();
                let title_row = if let Some(field) = field {
                    field
                } else {
                    let title: SharedString = if named {
                        display_title(space)
                    } else {
                        tr("Untitled").into()
                    };
                    let label = if named {
                        trf!("{title}. Click to rename", title = title)
                    } else {
                        tr("Untitled. Click to add a title").to_owned()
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
                        .min_w_0()
                        .map(|name| match in_label {
                            // In the label: 14 px semibold, cut with an
                            // ellipsis before the label reaches the pane's
                            // right edge.
                            true => name
                                .flex_shrink(1.)
                                .min_w(px(40.))
                                .h(px(LABEL_ROW))
                                .px(px(4.))
                                .rounded(px(crate::ui::R2))
                                .text_size(px(crate::ui::TEXT_MD))
                                .font_weight(if named {
                                    crate::ui::SEMIBOLD
                                } else {
                                    crate::ui::REGULAR
                                })
                                .text_color(if named { theme.ink } else { theme.faint }),
                            false => name
                                .h(px(32.))
                                .max_w(px(360.))
                                .px(px(6.))
                                .rounded(px(6.))
                                .text_size(px(18.))
                                .font_weight(if named {
                                    gpui::FontWeight::BOLD
                                } else {
                                    gpui::FontWeight::NORMAL
                                })
                                .text_color(if named { theme.text } else { theme.faint }),
                        })
                        .hover(move |s| {
                            let s = s.bg(hover);
                            if named { s } else { s.text_color(muted) }
                        })
                        .cursor_text()
                        .truncate()
                        .child(title)
                        .child(probe("note-heading", self.nth()))
                        .on_click(cx.listener(move |page, _, window, cx| {
                            page.rename_from_heading(space_id, None, window, cx)
                        }))
                        .into_any_element()
                };
                // Right of undo and redo, which start the head strip.
                let (history, corner) =
                    self.workspace
                        .read(cx)
                        .editor(space.id())
                        .map_or((0., 0.), |editor| {
                            let editor = editor.read(cx);
                            (editor.history_room(), editor.corner_width())
                        });
                let (top, room) = self.canvas_head_room(history, corner);
                // As on a note page: the name, then in the same row the tags
                // as chips, the `+`, and the `v` that shows the details.
                // The details open in their dialog, from the row's `v`.
                let details_shown = false;
                let head_row = match renaming {
                    true => None,
                    false => {
                        self.head_row(space, 1.0, true, in_label, details_shown, theme, window, cx)
                    }
                };
                if in_label {
                    // With the Ribbon, one small label floating over the
                    // canvas's top left: the name, the tags, the `+` and
                    // the `v`, on the sheet's ground with a hairline and
                    // the small shadow. It takes every press on it, so
                    // none reaches the canvas under it, and it stops short
                    // of the pane's right edge, the name giving way first.
                    let widest = self.pane_width.get() - 2. * LABEL_INSET;
                    return Some(
                        div()
                            .id("space-label")
                            .occlude()
                            .absolute()
                            .top(px(LABEL_INSET))
                            .left(px(LABEL_INSET))
                            .when(widest > 0., |label| label.max_w(px(widest)))
                            .h(px(LABEL_HEIGHT))
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .pl(px(9.))
                            .pr(px(5.))
                            .overflow_hidden()
                            .bg(theme.sheet)
                            .border_1()
                            .border_color(theme.line)
                            .rounded(px(crate::ui::R3))
                            .shadow(theme.shadow(1))
                            .child(title_row)
                            .children(head_row.map(|row| div().flex_none().ml(px(4.)).child(row)))
                            .into_any_element(),
                    );
                }
                // The row's chips sit 14 px under a page's name; here they
                // sit beside it, centred on its 32 px row.
                let head_row =
                    head_row.map(|row| div().mt(px(-11.)).ml(px(4.)).min_w_0().child(row));
                return Some(
                    div()
                        .absolute()
                        .top(px(top))
                        .left(px(match history > 0. {
                            true => history + 4.,
                            false => 12.,
                        }))
                        .flex()
                        .items_start()
                        .gap(px(6.))
                        .max_w(px(room))
                        .child(title_row)
                        .children(head_row)
                        .into_any_element(),
                );
            }
            // A PDF renames in its hero, in the name's place, so the second
            // press of a double-click lands in the field.
            if space.layout() == Layout::Pdf
                && let Some(view) = self.workspace.read(cx).pdf_view(space.id())
            {
                return Some(self.pdf_hero(space, view, field, theme, window, cx));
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
        let left = Rc::new(std::cell::Cell::new(gpui::Point::<f32>::default()));
        let clicked_left = left.clone();
        let shown_title: SharedString = if named {
            display_title(space)
        } else {
            tr("Untitled").into()
        };
        // The title wraps to as many lines as it needs, and the page keeps
        // room for each. While it is renamed, the field takes its first
        // line and the room stays as it was.
        let title_lines = match renaming {
            true => None,
            false => Some(title_lines(
                &shown_title,
                HEADING_SIZE * zoom,
                width,
                window,
            )),
        };
        let lines_shown = title_lines.unwrap_or_else(|| editor.read(cx).head_title_lines());
        let name = (!renaming).then(|| {
            let title = shown_title.clone();
            let label = if named {
                trf!("{title}. Click to rename", title = title)
            } else {
                tr("Untitled. Click to add a title").to_owned()
            };
            let muted = theme.muted;
            keys::keep_keys_on_click(div().id("note-heading"))
                .occlude()
                .role(Role::Heading)
                .aria_label(label)
                .relative()
                .flex_shrink(1.)
                .min_w_0()
                .font_family(crate::ui::display_face())
                .text_size(px(HEADING_SIZE * zoom))
                .line_height(px(crate::editor::FLOW_TITLE_ROW_PX * zoom))
                .font_weight(gpui::FontWeight::BOLD)
                .text_color(theme.text)
                .when(!named, |heading| {
                    heading.hover(move |s| s.text_color(muted))
                })
                .cursor_text()
                .child(title.clone())
                .child(probe("note-heading", self.nth()))
                .child(
                    gpui::canvas(
                        move |bounds, _, _| {
                            left.set(gpui::point(
                                f32::from(bounds.left()),
                                f32::from(bounds.top()),
                            ))
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
                )
                // The caret goes where the click was, as in any text, on
                // whichever line of the title it was. A double-click the
                // title still heard selects the whole title, as one on
                // the field does.
                .on_click(cx.listener(move |page, event: &ClickEvent, window, cx| {
                    let caret = match (named, event) {
                        (true, ClickEvent::Mouse(_)) if event.click_count() < 2 => {
                            let at = clicked_left.get();
                            let x = (f32::from(event.position().x) - at.x).max(0.);
                            let y = (f32::from(event.position().y) - at.y).max(0.);
                            let line_height = px(crate::editor::FLOW_TITLE_ROW_PX * zoom);
                            title_wrapped(&title, HEADING_SIZE * zoom, width, window).map(|line| {
                                match line.closest_index_for_position(
                                    gpui::point(px(x), px(y)),
                                    line_height,
                                ) {
                                    Ok(ix) | Err(ix) => ix,
                                }
                            })
                        }
                        _ => None,
                    };
                    page.rename_from_heading(space_id, caret, window, cx)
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
        // Under the name: the tags as chips with the `+` and the `v`, then
        // the details line on a row of its own (`DETAILS_ROOM`) while the
        // `v` shows it.
        // Its panel opens under the line, so an open panel shows it too.
        // The details open in their dialog, from the row's `v`.
        let details_shown = false;
        let head_row = self.head_row(space, zoom, true, false, details_shown, theme, window, cx);
        let title_height = crate::editor::FLOW_TITLE_ROW_PX * lines_shown as f32;
        let head_height = title_height + 14. + 26. + 30. * 5. + 28.;
        let title_row = div()
            .w(width)
            .h(px(title_height * zoom))
            .flex()
            .items_start()
            .gap(px(6.))
            .children(field)
            .children(name)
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
                title_lines,
                lines_shown,
                tag_scale: Some(head_scale(zoom)),
                details: details_shown,
                drawn: (width, zoom),
                page: cx.weak_entity(),
            }
            .into_any_element(),
        )
    }

    /// Where a note space's title sits and how wide it may be: in the top
    /// left corner, as wide as it needs short of the note's own corner at
    /// the top right. Nothing floats over the top of the note any more.
    /// `history` is the room undo and redo take at its left, and `corner`
    /// the corner's width as last drawn, 0 before it has been.
    fn canvas_head_room(&self, history: f32, corner: f32) -> (f32, f32) {
        const LEFT: f32 = 12.;
        const WIDEST: f32 = 520.;
        // The note's corner before it has been drawn: the zoom, Study,
        // Linked from, Linked, the timer, `...`.
        const CORNER: f32 = 420.;
        // The zoom left of the corner, with the gaps either side.
        const ZOOM: f32 = 64.;
        let pane = self.pane_width.get();
        if pane <= 0. {
            return (CORNER_TOP, WIDEST);
        }
        let corner = match corner > 0. {
            true => corner + ZOOM,
            false => CORNER,
        };
        (
            CORNER_TOP,
            (pane - 2. * LEFT - history - corner).clamp(120., WIDEST),
        )
    }

    /// A PDF's hero, as a note page's head in the design: the file's name
    /// with its extension, which a click renames, then the tags, `+` and
    /// `v`, and a rule.
    fn pdf_hero(
        &mut self,
        space: &Space,
        view: Entity<crate::pdf::PdfView>,
        field: Option<AnyElement>,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let space_id = space.id();
        let title = shown_title(space);
        let muted = theme.muted;
        // While renamed, the field takes the name's place.
        let name = match field {
            Some(field) => field,
            None => keys::keep_keys_on_click(div().id("pdf-heading"))
                .occlude()
                .role(Role::Heading)
                .aria_label(SharedString::from(trf!(
                    "{title}. Click to rename",
                    title = title
                )))
                .relative()
                .min_w_0()
                .font_family(crate::ui::display_face())
                .text_size(px(crate::pdf::HERO_TITLE))
                .line_height(px(crate::pdf::HERO_TITLE_LINE))
                .font_weight(gpui::FontWeight::BOLD)
                .text_color(theme.text)
                .hover(move |s| s.text_color(muted))
                .cursor_text()
                .truncate()
                .child(title)
                .child(probe("note-heading", self.nth()))
                .on_click(cx.listener(move |page, _, window, cx| {
                    page.rename_from_heading(space_id, None, window, cx)
                }))
                .into_any_element(),
        };
        let row = self.head_row(space, 1.0, true, false, false, theme, window, cx);
        let hero = div()
            .flex()
            .flex_col()
            .justify_end()
            // Each part as wide as it is, so the hero never covers the
            // pane's corner beside the name.
            .items_start()
            .w_full()
            .h(px(crate::pdf::HERO))
            .pb(px(4.))
            .child(name)
            .children(row.map(|row| div().mt(px(4.)).child(row)))
            .into_any_element();
        PdfHead { view, row: hero }.into_any_element()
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
        label: bool,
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
                let dot = (!on_page).then(|| {
                    div()
                        .flex_none()
                        .size(px(dot_sz))
                        .rounded(px(dot_sz * 0.5))
                        .bg(theme.tag_dot(*color))
                        .when(!passive && awake, |dot| dot.opacity(0.))
                        .when(!passive && !awake, |dot| {
                            dot.group_hover(HEAD_ROW_GROUP, |s| s.opacity(0.))
                        })
                });
                // The `×` takes the dot's place, so the tag keeps its size.
                // It is only as big as its glyph, and it takes a press only
                // while it shows, so a press on the tag's edge filters.
                let untag = (!passive && !on_page).then(|| {
                    let glyph = div()
                        .id(SharedString::from(format!("note-head-untag-{tag_id}")))
                        .role(Role::Button)
                        .aria_label(SharedString::from(trf!("Remove #{name}", name = name)))
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .size(px(UNTAG_SIZE * scale))
                        .opacity(if awake { 1. } else { 0. })
                        .when(!awake, |x| x.group_hover(HEAD_ROW_GROUP, |s| s.opacity(1.)))
                        .child(crate::ui::glyph(
                            crate::editor::icons::CLOSE,
                            (UNTAG_SIZE + 3.) * scale,
                        ));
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
                if on_page {
                    // The shared tag chip, at the page's zoom: round on the
                    // well, its `#` in the tag's colour. A press opens the
                    // Tags dialog, which takes tags off and puts them on.
                    return crate::ui::tag_chip(name.clone(), theme.tag_dot(*color), theme)
                        .id(SharedString::from(format!("note-head-tag-{tag_id}")))
                        .role(Role::Button)
                        .aria_label(SharedString::from(trf!("#{name}. Tags", name = name)))
                        .relative()
                        .h(px(22. * scale))
                        .pl(px(7. * scale))
                        .pr(px(8. * scale))
                        .rounded(px(11. * scale))
                        .text_size(px(crate::ui::TEXT_SM * scale))
                        .child(probe("note-heading-tag", ix))
                        .on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
                            window.prevent_default();
                        })
                        .cursor_pointer()
                        .when(!passive, |chip| {
                            chip.on_click(cx.listener(move |page, _, window, cx| {
                                page.open_tag_picker(space_id, PickerFrom::Heading, window, cx)
                            }))
                        })
                        .into_any_element();
                }
                div()
                    .id(SharedString::from(format!("note-head-tag-{tag_id}")))
                    .role(Role::Button)
                    .aria_label(SharedString::from(trf!("Filter by #{name}", name = name)))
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
                            .children(dot)
                            .children(untag),
                    )
                    .child(format!("#{name}"))
                    .child(probe("note-heading-tag", ix))
                    .on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
                        window.prevent_default();
                    })
                    .cursor_pointer()
                    .on_click(
                        cx.listener(move |page, _, _, cx| page.filter_by_head_tag(tag_id, cx)),
                    )
                    .into_any_element()
            })
            .collect();
        let details = details.then(|| self.details_line(space, scale, theme, cx));
        // On a page the `+` always shows, round, as in the design.
        let add = match on_page {
            true => self.heading_add_tag_button(
                space_id,
                zoom,
                false,
                Some(true),
                label.then_some(LABEL_BUTTON),
                theme,
                cx,
            ),
            false => self.heading_add_tag_button(
                space_id,
                zoom,
                tags.is_empty(),
                Some(awake),
                None,
                theme,
                cx,
            ),
        };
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
            // On a page the chips, the `+`, and the `v` wrap in one row, as
            // in the design, and the details line, which the `v` shows,
            // has a row of its own under them.
            let open = details.is_some();
            let (hover, ink) = (theme.hover, theme.ink);
            let details_keys = self.controls.handle(Control::DetailsLine, cx);
            let accent = theme.accent;
            let toggle = (!passive).then(|| {
                div()
                    .id("note-details-toggle")
                    .track_focus(&details_keys)
                    .focus_visible(move |s| s.border_1().border_color(accent))
                    .role(Role::Button)
                    .aria_label(if open {
                        tr("Hide note details")
                    } else {
                        tr("Note details")
                    })
                    .aria_expanded(open)
                    .relative()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(match label {
                        true => LABEL_BUTTON,
                        false => crate::ui::H_SM * scale,
                    }))
                    .rounded(px(crate::ui::R2 * scale))
                    .text_color(theme.ink_3)
                    .hover(move |s| s.bg(hover).text_color(ink))
                    .child(crate::ui::glyph(
                        if open {
                            crate::editor::icons::CHEVRON_UP
                        } else {
                            crate::editor::icons::CHEVRON_DOWN
                        },
                        crate::ui::ICON * scale,
                    ))
                    .child(probe("note-details-toggle", 0))
                    .child(probe("note-details", 0))
                    .on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
                        window.prevent_default();
                    })
                    .cursor_pointer()
                    .tooltip(crate::key_sheet::tooltip(
                        tr("Note details"),
                        &[crate::key_sheet::PRESS],
                    ))
                    .on_click(cx.listener(move |page, event: &ClickEvent, window, cx| {
                        let by_key = matches!(event, ClickEvent::Keyboard(_));
                        page.open_details(space_id, by_key, window, cx);
                    }))
            });
            // In a space's floating label the row stays one line, beside
            // the name.
            let tag_row = wakes(div().id("note-heading-tags"), cx)
                .relative()
                .flex()
                .when(!label, |row| row.flex_wrap().mt(px(14. * scale)))
                .items_center()
                .max_w_full()
                .gap_x(px(4. * scale))
                .gap_y(px(6. * scale))
                .min_h(px(26. * scale))
                .child(probe("note-heading-tags", tags.len()))
                .children(pills)
                .children(add)
                .children(toggle);
            let details_row = details.map(|details| {
                div()
                    .id("note-details-row")
                    .occlude()
                    .relative()
                    .flex()
                    .items_center()
                    .max_w_full()
                    .min_w_0()
                    .mt(px(6. * scale))
                    .h(px(22. * scale))
                    // The chevron lines up with the title's left edge.
                    .child(div().flex().min_w_0().ml(px(-4. * scale)).child(details))
            });
            return Some(
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .max_w_full()
                    .child(tag_row)
                    .children(details_row)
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

    /// A press on a tag in a note's head: the notes bar shows the notes
    /// with it.
    fn filter_by_head_tag(&mut self, tag_id: TagId, cx: &mut Context<Self>) {
        self.workspace
            .update(cx, |workspace, cx| workspace.set_bar_open(true, cx));
        // The AI view stays; another place goes.
        if !self.ai_only() {
            self.set_place(None);
        }
        self.filter.tags.clear();
        self.filter.tags.insert(tag_id);
        self.clear_notice(cx);
        cx.notify();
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
            let text = trf!("Removed #{name}.", name = name.as_str());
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
    #[allow(clippy::too_many_arguments)]
    fn heading_add_tag_button(
        &mut self,
        space: SpaceId,
        zoom: f32,
        show_label: bool,
        quiet: Option<bool>,
        side: Option<f32>,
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
        let (hover, accent, ink) = (theme.hover, theme.accent, theme.ink);
        let handle = self.controls.handle(Control::HeadingTagAdd, cx);
        // After the last tag it is a round `+` as tall as a tag. After the
        // details line, with no tags, it is a little lower, so the line
        // keeps its height when it shows.
        let round = quiet.is_some() && !show_label;
        let tall = side.unwrap_or(if quiet.is_some() && !round { 20. } else { 24. } * scale);
        let btn = div()
            .id("note-heading-add-tag")
            // In the head row, the row blocks the mouse, so the pointer on
            // the button still counts as on the row.
            .when(quiet.is_none(), |btn| btn.occlude())
            .track_focus(&handle)
            .role(Role::Button)
            .aria_label(tr("Add tag"))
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
            .rounded(px(if round {
                crate::ui::R2 * scale
            } else {
                tall * 0.5
            }))
            .when(quiet == Some(false), |btn| {
                btn.opacity(0.)
                    .group_hover(HEAD_ROW_GROUP, |s| s.opacity(1.))
            })
            .border_1()
            // In the head row it shows only while the row is awake, a
            // thin ring after the tags, bare after the details line.
            .border_color(match (picker.is_some(), quiet.is_some(), round) {
                (true, _, _) => accent,
                (false, true, true) => gpui::transparent_black(),
                (false, true, false) => gpui::transparent_black(),
                (false, false, _) => theme.border.opacity(0.65),
            })
            .bg(match (picker.is_some(), quiet.is_some()) {
                (true, _) => theme.selected,
                (false, true) => gpui::transparent_black(),
                (false, false) => theme.surface.opacity(0.72),
            })
            .text_size(px(12. * scale))
            .text_color(theme.ink_3)
            .cursor_pointer()
            .hover(move |s| s.bg(hover).text_color(ink))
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
            .child(crate::ui::glyph(
                crate::editor::icons::PLUS,
                crate::ui::ICON * scale,
            ))
            .when(show_label, |b| b.child(tr("Tag")))
            .child(probe("note-heading-add-tag", 0))
            .cursor_pointer()
            // The Tags dialog, centred over the window.
            .on_click(cx.listener(move |page, _, window, cx| {
                page.open_tag_picker(space, PickerFrom::Heading, window, cx);
            }));
        Some(div().relative().flex_none().child(btn).into_any_element())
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
        self.open_link_picker_at(space, false, by_key, window, cx);
    }

    /// `open_link_picker`, at the note's row in the bar when `row`.
    pub(crate) fn open_link_picker_at(
        &mut self,
        space: SpaceId,
        row: bool,
        by_key: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let library = self.library.clone();
        let picker = cx.new(|cx| {
            Picker::new(
                tr("Find a task"),
                tr("No open task matches."),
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
                        title: tr("New task named after this note").into(),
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
            folders: false,
            row,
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
        let ring = theme.focus_ring();
        // Link to a task from the menu opens its picker here.
        let picker = match &self.popover {
            Some(Popover::Link {
                picker,
                space: at,
                row: false,
                ..
            }) if *at == id && !passive => Some(picker.clone()),
            _ => None,
        };
        let menu = open_menu.then(|| {
            let body = self.note_menu(id, row_menu::MenuFrom::Corner, theme, cx);
            div().absolute().top_full().right_0().child(popup_frame(
                body,
                Anchor::TopRight,
                theme,
                cx,
                |page, window, cx| page.close_popover(false, window, cx),
            ))
        });
        // At the Ribbon's size where the Ribbon holds it.
        let (side, corner, glyph) = ribbon_or_bar(crate::theme::ribbon() && !passive);
        let button = crate::ui::icon_frame(
            div()
                .id("note-more")
                .occlude()
                .when(!passive, |button| button.track_focus(&handle))
                .role(Role::Button)
                .aria_label(tr("Note menu"))
                .aria_expanded(open),
            side,
            if open {
                crate::ui::Lit::Open
            } else {
                crate::ui::Lit::Off
            },
            &self.bar_theme(theme),
        )
        .rounded(px(corner))
        .focus_visible(move |s| s.shadow(ring.clone()))
        .child(crate::ui::glyph(icon::MORE, glyph))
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
                        .child(tr("No task")),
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
                .track_focus(&self.linked_keys)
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
                        .child(div().text_size(px(14.)).child(tr("Linked")))
                        .child(
                            keys::keep_keys_on_click(keys::tab_stop(
                                div().id("linked-close"),
                                Role::Button,
                                tr("Close Linked"),
                                theme,
                            ))
                            .relative()
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(crate::ui::H_SM))
                            .rounded(px(crate::ui::R2))
                            .text_color(theme.ink_3)
                            .hover(move |s| s.bg(hover))
                            .child(crate::ui::glyph(
                                crate::editor::icons::CLOSE,
                                crate::ui::ICON_SM,
                            ))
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
                        .when(has_tasks, |list| list.child(heading(tr("Tasks"))))
                        .children(rows)
                        .when(has_sessions, |list| {
                            list.child(heading(tr("Sessions")).when(has_tasks, |h| h.pt(px(10.))))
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
                    .map_or(tr("Untitled").into(), display_title);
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
                        .child(div().text_size(px(14.)).child(tr("Linked from")))
                        .child(
                            keys::keep_keys_on_click(keys::tab_stop(
                                div().id("linked-from-close"),
                                Role::Button,
                                tr("Close Linked from"),
                                theme,
                            ))
                            .relative()
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(crate::ui::H_SM))
                            .rounded(px(crate::ui::R2))
                            .text_color(theme.ink_3)
                            .hover(move |s| s.bg(hover))
                            .child(crate::ui::glyph(
                                crate::editor::icons::CLOSE,
                                crate::ui::ICON_SM,
                            ))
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
    let words = trn!(
        "{count} word",
        "{count} words",
        words,
        count = thousands(words)
    );
    let chars = trn!(
        "{count} character",
        "{count} characters",
        chars,
        count = thousands(chars)
    );
    format!("{words} \u{b7} {chars}")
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
            Some(place) => trf!(
                "{kind} \u{b7} was in {place}",
                kind = self.kind,
                place = place
            ),
            None => self.kind.to_string(),
        };
        let when = self.deleted.zip(self.left).map(|(day, left)| {
            let gone = day.plus(TRASH_RETENTION_DAYS as i32);
            div()
                .text_color(if left <= 3 { theme.warn } else { theme.ink_3 })
                .child(trf!(
                    "Deleted {deleted} \u{b7} goes for good {gone}",
                    deleted = dates::short(day),
                    gone = dates::short(gone)
                ))
        });
        div()
            .max_w(px(280.))
            .px(px(12.))
            .py(px(11.))
            .rounded(px(crate::ui::R_POP))
            .bg(theme.raised)
            .shadow(theme.shadow(2))
            .flex()
            .flex_col()
            .gap(px(3.))
            .text_size(px(crate::ui::TEXT_XS))
            .child(
                div()
                    .text_size(px(crate::ui::TEXT))
                    .font_weight(crate::ui::SEMIBOLD)
                    .text_color(theme.ink)
                    .child(self.title.clone()),
            )
            .child(div().text_color(theme.ink_3).child(what))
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
            trf!("{kind} \u{b7} \u{2605} Starred", kind = self.kind)
        } else {
            self.kind.to_owned()
        };
        div()
            .max_w(px(290.))
            .px(px(12.))
            .py(px(11.))
            .rounded(px(crate::ui::R_POP))
            .bg(theme.raised)
            .shadow(theme.shadow(2))
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                div()
                    .text_size(px(crate::ui::TEXT))
                    .font_weight(crate::ui::SEMIBOLD)
                    .text_color(theme.ink)
                    .child(self.title.clone()),
            )
            .child(
                div()
                    .text_size(px(crate::ui::TEXT_XS))
                    .text_color(theme.ink_3)
                    .child(sub),
            )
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
                                    crate::ui::tag_chip(name.clone(), theme.tag_dot(*color), theme)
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
            title: shown_title(space),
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
    /// The notes the bar lists now. Scratch notes outside any folder have
    /// their own place, Scratch, beside Starred, so the whole list leaves
    /// them out, all but the open one, while nothing narrows it.
    fn listed(&self, library: &AppLibrary) -> Rc<[SpaceId]> {
        let ids = self.listed_all(library);
        let Some(scratch) = library.scratch_tag() else {
            return ids;
        };
        if self.narrows() {
            return ids;
        }
        let open = library.ui().open_space();
        let loose_scratch = |id: &SpaceId| {
            Some(*id) != open
                && library
                    .space(*id)
                    .is_some_and(|s| s.folder().is_none() && s.tags().contains(&scratch))
        };
        if !ids.iter().any(loose_scratch) {
            return ids;
        }
        ids.iter()
            .copied()
            .filter(|id| !loose_scratch(id))
            .collect()
    }

    /// How many notes Scratch holds: every scratch note.
    fn scratch_count(&self, library: &AppLibrary) -> usize {
        let Some(scratch) = library.scratch_tag() else {
            return 0;
        };
        library
            .active()
            .filter(|space| !space.is_inbox() && space.tags().contains(&scratch))
            .count()
    }

    fn listed_all(&self, library: &AppLibrary) -> Rc<[SpaceId]> {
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
        // The AI entry lists the AI folder's notes as a tree of their own;
        // the main tree, while it is AI apps' home, leaves them out.
        let in_root = |root: FolderId, id: &SpaceId| {
            library
                .space_folder(*id)
                .is_some_and(|folder| library.folder_within(folder, root))
        };
        if self.ai_only() {
            return match self.ai_root {
                Some(root) => ids.iter().copied().filter(|id| in_root(root, id)).collect(),
                None => Rc::from([]),
            };
        }
        if self.places.on.is_none()
            && self.ai_hides
            && self.changed_by_ai.is_none()
            && let Some(root) = self.ai_root
        {
            return ids
                .iter()
                .copied()
                .filter(|id| !in_root(root, id))
                .collect();
        }
        ids
    }

    /// The folder the bar's tree starts from: the AI folder in the AI
    /// entry, else the top level. A new note or folder, and a drop on the
    /// list, land there.
    fn bar_root(&self) -> Option<FolderId> {
        self.ai_root.filter(|_| self.ai_only())
    }

    /// Whether `folder` is the AI folder or inside it while the main tree
    /// leaves it out.
    fn hidden_in_main(&self, folder: Option<FolderId>, library: &AppLibrary) -> bool {
        match (self.ai_root, folder) {
            (Some(root), Some(folder)) if self.ai_hides => library.folder_within(folder, root),
            _ => false,
        }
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
        if self.shows_tree() {
            self.walk_tree(forward, window, cx);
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
    /// How many lines the title wrapped to, which the editor keeps room
    /// for; `None` while the title is renamed, when the room stays.
    title_lines: Option<usize>,
    /// How many lines the title row is drawn tall.
    lines_shown: usize,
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
        // Under the name's row, the chips' first line is 12 below and 26
        // tall, and each further one 30 more, with the details line's 28
        // under them while it shows. The page keeps room for as many lines
        // as there are, and for the details line.
        if let Some(scale) = self.tag_scale {
            let details = if self.details {
                f32::from(crate::editor::DETAILS_ROOM)
            } else {
                0.
            };
            let title = crate::editor::FLOW_TITLE_ROW_PX * self.lines_shown as f32 * zoom;
            let below = (f32::from(size.height) - title) / scale - details - 14. - 26.;
            let rows = 1 + (below / 30.).round().max(0.) as usize;
            let editor = self.editor.read(cx);
            let lines = self.title_lines.unwrap_or(editor.head_title_lines());
            if rows != editor.head_rows()
                || self.details != editor.head_details()
                || lines != editor.head_title_lines()
            {
                let editor = self.editor.clone();
                let details = self.details;
                window.on_next_frame(move |_, cx| {
                    editor.update(cx, |editor, cx| {
                        let rows = editor.set_head_rows(rows);
                        let lines = editor.set_head_title_lines(lines);
                        if editor.set_head_details(details) || rows || lines {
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

/// A PDF's hero, placed over its first page in the frame that draws the
/// pages, so it moves with them as they scroll.
struct PdfHead {
    view: Entity<crate::pdf::PdfView>,
    row: AnyElement,
}

impl IntoElement for PdfHead {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl gpui::Element for PdfHead {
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
        _: gpui::Bounds<gpui::Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> bool {
        let Some((at, width)) = self.view.read(cx).hero() else {
            return false;
        };
        let space = gpui::size(
            gpui::AvailableSpace::Definite(width),
            gpui::AvailableSpace::Definite(px(crate::pdf::HERO)),
        );
        self.row.layout_as_root(space, window, cx);
        self.row.prepaint_at(at, window, cx);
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

#[cfg(test)]
mod place_tests {
    use super::{PlacePress, Places, Quick};

    #[test]
    fn places_are_one_choice() {
        let mut places: Places<&str> = Places::default();
        assert_eq!(
            places.press(Quick::Ai, || "tree"),
            PlacePress::Show(Quick::Ai)
        );
        // Starred in place of AI: the view from before AI stays kept.
        assert_eq!(
            places.press(Quick::Starred, || "ai view"),
            PlacePress::Show(Quick::Starred)
        );
        assert_eq!(places.on, Some(Quick::Starred));
        // Starred off: the tree, not the AI view.
        assert_eq!(
            places.press(Quick::Starred, || "starred view"),
            PlacePress::Back(Some("tree"))
        );
        assert_eq!(places.on, None);
        // A place on from the filter card goes off to the tree as it is.
        places.set(Some(Quick::Scratch));
        assert_eq!(places.press(Quick::Scratch, || "x"), PlacePress::Back(None));
        assert_eq!(places.on, None);
    }
}
