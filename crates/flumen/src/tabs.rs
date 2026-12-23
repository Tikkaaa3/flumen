//! The tabs in the title bar, the one or two panes under them, the new tab
//! page, and Home, which shows while no tab is open.
//!
//! `Workspace` owns `Tabs`, the editor of every open note, each open note's
//! zoom, whether the notes bar is open, and the file that brings them back
//! on the next start. Every note on screen has a tab in the strip. The
//! library's open Space is the note in the pane that holds the keys: a tab's
//! click opens its note there, and a note opened anywhere else (the notes
//! bar, the search, a link) shows where it already is, or opens in that
//! pane. A click in the other pane gives it the keys, and its note becomes
//! the open Space. Each open note keeps its editor, and with it its zoom and
//! scroll, while its tab is open, so moving it between a tab and either pane
//! lays nothing out again. A scratch note left empty is removed as its tab
//! closes and as the app quits.
//!
//! Tabs and notes-bar rows drag: along the strip to reorder, onto the page
//! to open here or beside, and while split onto either pane to show there,
//! swapping when the tab came from the other pane.

pub(crate) mod history;
mod state;

use crate::i18n::tr;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use flumen_model::{FolderId, Layout, NoteFilter, NoteSort, Page, Space, SpaceId};
use flumen_store::Writer;
use gpui::{
    Action, AnyElement, App, Bounds, Context, DragMoveEvent, Entity, FocusHandle, Focusable,
    KeyDownEvent, MouseButton, Pixels, Point, Role, ScrollHandle, SharedString, Task, WeakEntity,
    Window, actions, canvas, div, point, prelude::*, px, relative,
};

pub use state::{Pane, Shows, Tab, Tabs};

use crate::clock::Clock;
use crate::context_menu::MenuRow;
use crate::editor::{DocumentEditor, MoveCapture, editor_dock};
use crate::keys;
use crate::loads::{self, LoadQueue};
use crate::pdf::PdfView;

use crate::platform::{self, KeyBinding};
use crate::replay::probe;
use crate::report::{FocusReport, Report, SessionSnapshot, TabsSnapshot};
use crate::search::ToggleSearch;
use crate::session::blocked_message;
use crate::shell::AppLibrary;
use crate::spaces::tree::TreePrefs;
use crate::spaces::{BAR_WIDTH, NoteItem, NoteMenu, SavedFilter, display_title, saved};
use crate::theme::Theme;
use crate::titlebar;
use crate::ui;

actions!(
    tabs,
    [
        CloseTab,
        NextTab,
        PrevTab,
        ReopenTab,
        NewTab,
        MoveTabLeft,
        MoveTabRight,
        SplitPane,
        OtherPane,
    ]
);

/// The widest a tab grows for a long name, and the narrowest a tab with a
/// very short name is. A tab is as wide as its icon, its name and the room
/// its `x` takes, between the two.
const TAB_WIDTH: f32 = 190.;
const TAB_MIN: f32 = 84.;
/// A tab this wide or narrower keeps its width in a full strip, so a short
/// name ("New tab", "Ideas") is never cut for a few pixels; wider tabs give
/// up the room, down to this width, before the strip scrolls.
const TAB_KEEP: f32 = 112.;
/// The room kept at a tab's end for its `x`, whether it shows or not.
const TAB_CLOSE_ROOM: f32 = 20.;
/// A tab's padding at its start and end, and the room after its icon.
const TAB_PAD_LEFT: f32 = 10.;
const TAB_PAD_RIGHT: f32 = 6.;
const TAB_ICON_GAP: f32 = 8.;
/// A tab: a 28 px pill centred in the 44 px strip.
const TAB_HEIGHT: f32 = 28.;
const TAB_CORNER: f32 = 8.;
/// The room between two tabs in the strip.
const TAB_GAP: f32 = 3.;
/// Each pane keeps at least this much of the width while split.
const PANE_MIN: f32 = 280.;
/// The line between the panes.
const DIVIDER: f32 = 1.;
/// How far an arrow key moves the divider, as a share of the width.
const DIVIDER_STEP: f32 = 0.02;
/// How much of the page the right part takes, where a dropped tab opens
/// beside the note.
const BESIDE_SHARE: f32 = 0.4;
/// How many recent notes the right pane lists while it has no tab.
const RECENT_COUNT: usize = 8;
/// How long the tabs wait to be written after a change, so a divider drag
/// writes once.
const SAVE_DELAY: Duration = Duration::from_millis(400);
const FILE: &str = "tabs.json";
/// The key in the tabs file that says whether the notes bar was open.
const NOTES_BAR: &str = "notes_bar";
/// The key in the tabs file that holds each open note's zoom.
const ZOOMS: &str = "zooms";
/// The key in the tabs file that holds the notes a New action made, which
/// leave for good if their last tab closes with them untouched.
const MADE_NEW: &str = "made_new";
/// The keys in the tabs file for the notes bar's width, its tree, and its
/// saved filters, kept with whether it is open.
const NOTES_BAR_WIDTH: &str = "notes_bar_width";
const SAVED_FILTERS: &str = "saved_filters";
const NOTES_TREE: &str = "notes_tree";

pub fn bind_keys(cx: &mut impl crate::keys::Bind) {
    cx.bind_keys([
        KeyBinding::new("ctrl-w", CloseTab, None),
        KeyBinding::new("ctrl-tab", NextTab, None),
        KeyBinding::new("ctrl-shift-tab", PrevTab, None),
        KeyBinding::new("ctrl-pagedown", NextTab, None),
        KeyBinding::new("ctrl-pageup", PrevTab, None),
        KeyBinding::new("ctrl-shift-t", ReopenTab, None),
        KeyBinding::new("ctrl-t", NewTab, None),
        KeyBinding::new("ctrl-shift-pageup", MoveTabLeft, None),
        KeyBinding::new("ctrl-shift-pagedown", MoveTabRight, None),
        KeyBinding::new("ctrl-\\", SplitPane, None),
        KeyBinding::new("f6", OtherPane, None),
    ]);
}

/// For the root of a window that is not the main window, so the tab keys
/// typed there never change tabs out of sight.
pub fn stop_tab_keys<E: InteractiveElement>(element: E) -> E {
    element
        .on_action(|_: &CloseTab, _, _| {})
        .on_action(|_: &NextTab, _, _| {})
        .on_action(|_: &PrevTab, _, _| {})
        .on_action(|_: &ReopenTab, _, _| {})
        .on_action(|_: &NewTab, _, _| {})
        .on_action(|_: &MoveTabLeft, _, _| {})
        .on_action(|_: &MoveTabRight, _, _| {})
        .on_action(|_: &SplitPane, _, _| {})
        .on_action(|_: &OtherPane, _, _| {})
}

/// What the content area shows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum View {
    /// A page of the rail, with the tabs still in place and the panes
    /// hidden.
    Page(Page),
    /// The note in the pane that holds the keys.
    Note(SpaceId),
    /// No note: Home, or the new tab page or the recent notes in the pane
    /// that holds the keys.
    Blank,
}

/// A tab, or a notes-bar row, on its way to another place.
#[derive(Clone)]
pub struct NoteDrag {
    pub tab: Tab,
    pub name: SharedString,
    /// A row's note may have no tab yet, and opens as a session allows.
    pub from_row: bool,
}

/// Where a drag would land if it were let go now.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Drop {
    /// Into the strip, before tab `n`, or after the last.
    Gap(usize),
    /// Onto the page without a split: in place, or beside it.
    Here,
    Beside,
    /// Onto a pane while split.
    Pane(Pane),
}

/// The divider between the panes, while it is dragged.
struct DividerDrag;

pub struct Ghost(Option<SharedString>);

impl Render for Ghost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.global::<Theme>();
        match &self.0 {
            Some(name) => div()
                .px(px(10.))
                .py(px(4.))
                .rounded(px(6.))
                .border_1()
                .border_color(theme.accent)
                .bg(theme.surface)
                .text_color(theme.text)
                .text_size(px(12.))
                .shadow_md()
                .child(name.clone()),
            None => div(),
        }
    }
}

/// Starts a tab's or a row's drag: the drop targets show, and the ghost
/// follows the pointer.
pub fn start_drag(
    workspace: &WeakEntity<Workspace>,
    drag: &NoteDrag,
    cx: &mut App,
) -> Entity<Ghost> {
    let _ = workspace.update(cx, |workspace, cx| {
        workspace.dragging = true;
        workspace.dropping = None;
        workspace.menu = None;
        cx.notify();
    });
    cx.new(|_| Ghost(Some(drag.name.clone())))
}

/// What keeping the tabs in step with a focus session did to them.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SessionTabs {
    Unchanged,
    /// A session that restricts its notes hid the other tabs.
    Hidden,
    /// The session ended, and the tabs from before it came back.
    BroughtBack,
}

/// Keeps the tabs in step with the session, so a crash or a quit between the
/// two can't leave the earlier tabs lost or the session's rule unkept.
fn sync_session_tabs(tabs: &mut Tabs, library: &AppLibrary) -> SessionTabs {
    let run = library.timer().run().filter(|run| run.restricted());
    match (run, tabs.is_hiding()) {
        (Some(run), false) => {
            let notes: Vec<SpaceId> = library
                .timer()
                .picks()
                .spaces()
                .iter()
                .copied()
                .filter(|id| library.space(*id).is_some_and(Space::is_active))
                .collect();
            tabs.hide_for_session(&notes, run.started_at().as_millis());
            SessionTabs::Hidden
        }
        (None, true) => {
            tabs.bring_back(|note, since| {
                library
                    .space(note)
                    .is_some_and(|space| space.created_at().as_millis() >= since)
            });
            SessionTabs::BroughtBack
        }
        _ => SessionTabs::Unchanged,
    }
}

/// The right-click menu of a tab.
struct Menu {
    tab: usize,
    /// The tab it opened on, so a menu left open while the tabs moved
    /// closes instead of acting on another tab.
    on: Tab,
    at: Point<Pixels>,
}

pub struct Workspace {
    library: Entity<AppLibrary>,
    store: Writer,
    tabs: Tabs,
    file: PathBuf,
    /// What the file holds, so an unchanged state is not written again.
    written: String,
    save: Option<Task<()>>,
    editors: HashMap<SpaceId, Entity<DocumentEditor>>,
    /// The panes of the PDF notes open in a tab.
    pdfs: HashMap<SpaceId, Entity<PdfView>>,
    loading: HashSet<SpaceId>,
    failed: HashMap<SpaceId, String>,
    /// What an editor's capture menu hands on; only an open Inbox shows one,
    /// and nothing opens it now.
    moves: Entity<LoadQueue<MoveCapture>>,
    /// Each open note's zoom, which goes with the note into any pane and is
    /// kept in the tabs file. A note space's view the library keeps too.
    zooms: HashMap<SpaceId, f32>,
    /// The notes a New action made, with the folder each was made in, as
    /// the library last told: kept in the tabs file so the rule holds over
    /// a restart.
    made_new: HashMap<SpaceId, Option<FolderId>>,
    /// Whether the notes bar shows beside the content.
    bar_open: bool,
    /// Whether the bar showed when the notes gave way to the Flumen or
    /// Tasks page, which coming back to them brings again.
    bar_on_return: Option<bool>,
    /// The notes bar's width, which its right edge drags.
    bar_width: f32,
    /// The notes bar's view, its Folders setting, and what holds its tree
    /// steady.
    tree: TreePrefs,
    /// The notes bar's saved filters, in the order they were saved.
    saved_filters: Vec<SavedFilter>,
    menu: Option<Menu>,
    /// Where the strip's Tab actions menu opened, while it shows.
    strip_menu: Option<Point<Pixels>>,
    /// Whether a page that is not a tab, such as Settings, covers the
    /// tabs, so none of them looks like where you are.
    covered: bool,
    /// The tab under the pointer, which shows its `x`, and its place. A
    /// tab that moved since, as when one before it closed, shows none.
    hovered_tab: Option<(usize, Tab)>,
    /// While a tab or a row is dragged, and where it would land.
    dragging: bool,
    dropping: Option<Drop>,
    strip_scroll: ScrollHandle,
    new_tab_keys: FocusHandle,
    recent_keys: FocusHandle,
    divider_keys: FocusHandle,
    /// Each pane's keys, which hold its note's while it has them.
    pane_keys: [FocusHandle; 2],
    /// The History open beside a note, while it is.
    history: Option<history::History>,
    /// When a tab switch asked for the frame that draws the other note,
    /// for `--report-latency`.
    switched_at: Option<Instant>,
    /// How many times a tab was shown by a click, a key, or a close, so
    /// Settings knows to give the content area back.
    switches: u64,
}

fn pane_ix(pane: Pane) -> usize {
    match pane {
        Pane::Left => 0,
        Pane::Right => 1,
    }
}

impl Workspace {
    pub fn new(
        library: Entity<AppLibrary>,
        store: Writer,
        data_dir: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let file = data_dir.join(FILE);
        let read = std::fs::read_to_string(&file).ok();
        let saved: Option<serde_json::Value> = read
            .as_deref()
            .and_then(|text| serde_json::from_str(text).ok());
        let mut tabs = {
            let lib = library.read(cx);
            let live = |id: SpaceId| lib.space(id).is_some_and(Space::is_active);
            match &saved {
                Some(value) => Tabs::from_json(value, live),
                None => Tabs::default(),
            }
        };
        let zooms = state::zooms_from_json(saved.as_ref().and_then(|value| value.get(ZOOMS)));
        let marks = state::made_new_from_json(saved.as_ref().and_then(|value| value.get(MADE_NEW)));
        library.update(cx, |library, _| library.restore_made_new(marks));
        let made_new: HashMap<SpaceId, Option<FolderId>> = library.read(cx).made_new().collect();
        let session_tabs = sync_session_tabs(&mut tabs, library.read(cx));
        let bar_open = saved
            .as_ref()
            .and_then(|value| value.get(NOTES_BAR))
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        let bar_width = saved
            .as_ref()
            .and_then(|value| value.get(NOTES_BAR_WIDTH))
            .and_then(serde_json::Value::as_f64)
            .map_or(BAR_WIDTH, |width| saved::bar_width(width as f32));
        let tree = TreePrefs::from_json(saved.as_ref().and_then(|value| value.get(NOTES_TREE)));
        let saved_filters = {
            let lib = library.read(cx);
            saved::from_json(
                saved.as_ref().and_then(|value| value.get(SAVED_FILTERS)),
                |tag| lib.tag(tag).is_some(),
            )
        };
        let lib = library.read(cx);
        let live = |id: SpaceId| lib.space(id).is_some_and(Space::is_active);
        let ui = *lib.ui();
        let brought_back = session_tabs == SessionTabs::BroughtBack;
        let mut reopen = None;
        if ui.page() == Page::Spaces {
            match ui.open_space().filter(|id| live(*id) && !brought_back) {
                // The pane that shows it takes the keys, else the keyed pane
                // shows it.
                Some(id) => {
                    tabs.open(id);
                }
                // The keyed pane's note shows, or its new tab page or recent
                // notes, or Home with no tabs.
                None => reopen = tabs.shows(tabs.keyed()).note(),
            }
        }
        cx.observe_in(&library, window, Self::follow).detach();
        let moves = cx.new(|_| LoadQueue::new(library.clone(), store.clone()));
        let mut workspace = Workspace {
            library,
            store,
            tabs,
            file,
            written: read.unwrap_or_default(),
            save: None,
            editors: HashMap::new(),
            pdfs: HashMap::new(),
            loading: HashSet::new(),
            failed: HashMap::new(),
            moves,
            zooms,
            made_new,
            bar_open,
            bar_on_return: None,
            bar_width,
            tree,
            saved_filters,
            menu: None,
            strip_menu: None,
            covered: false,
            hovered_tab: None,
            dragging: false,
            dropping: None,
            strip_scroll: ScrollHandle::new(),
            new_tab_keys: cx.focus_handle(),
            recent_keys: cx.focus_handle(),
            divider_keys: cx.focus_handle().tab_stop(true),
            pane_keys: [cx.focus_handle(), cx.focus_handle()],
            history: None,
            switched_at: None,
            switches: 0,
        };
        if let Some(id) = reopen {
            let now = Clock::now(cx);
            workspace
                .library
                .update(cx, |library, _| library.open_space(id, now));
        } else if brought_back && ui.page() == Page::Spaces {
            workspace
                .library
                .update(cx, |library, _| library.close_space());
        }
        workspace.ensure_shown(window, cx);
        // The strip knows its own width once it has drawn, so the active tab
        // comes into view in the frame after the first.
        cx.on_next_frame(window, |_, window, cx| {
            cx.on_next_frame(window, |workspace, _, cx| {
                workspace.scroll_to_active();
                cx.notify();
            });
        });
        workspace.save(cx);
        if session_tabs != SessionTabs::Unchanged {
            workspace.write();
        }
        workspace
    }

    /// Brings the active tab into view in the strip.
    fn scroll_to_active(&self) {
        if let Some(ix) = self.tabs.active_index() {
            self.strip_scroll.scroll_to_item(ix);
        }
    }

    /// How many times a tab has been shown, by a click, a key, or a close.
    pub fn switches(&self) -> u64 {
        self.switches
    }

    /// What the content area shows. The tabs with no note open are the new
    /// tab page or the recent notes, and no tabs at all are Home.
    pub fn view(&self, cx: &App) -> View {
        let ui = self.library.read(cx).ui();
        match (ui.page(), ui.open_space()) {
            (Page::Spaces, Some(id)) => View::Note(id),
            (Page::Spaces, None) => View::Blank,
            (page, _) => View::Page(page),
        }
    }

    pub fn tabs(&self) -> &Tabs {
        &self.tabs
    }

    /// The panes the content area draws while a tab shows, and what each
    /// shows: one, or two while split.
    pub fn panes(&self) -> Vec<(Pane, Shows)> {
        let mut panes = vec![(Pane::Left, self.tabs.shows(Pane::Left))];
        if self.tabs.is_split() {
            panes.push((Pane::Right, self.tabs.shows(Pane::Right)));
        }
        panes
    }

    pub fn bar_open(&self) -> bool {
        self.bar_open
    }

    /// Opens or folds the notes bar, which the next start brings back.
    pub fn set_bar_open(&mut self, open: bool, cx: &mut Context<Self>) {
        if self.bar_open != open {
            self.bar_open = open;
            self.changed(cx);
        }
    }

    /// Folds the bar away for the Focus or Tasks page, and, when it leaves
    /// a note, the new tab page or Home, keeps how the bar was for the way back.
    pub fn fold_bar_for_page(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.view(cx), View::Page(_)) {
            self.bar_on_return = Some(self.bar_open);
        }
        self.set_bar_open(false, cx);
    }

    pub fn bar_width(&self) -> f32 {
        self.bar_width
    }

    pub fn tree(&self) -> &TreePrefs {
        &self.tree
    }

    /// Changes the notes bar's tree settings, which are written with the
    /// tabs.
    pub fn edit_tree(&mut self, cx: &mut Context<Self>, edit: impl FnOnce(&mut TreePrefs)) {
        let before = self.tree.clone();
        edit(&mut self.tree);
        if self.tree != before {
            self.changed(cx);
        }
    }

    /// Sets the notes bar's width, held between its least and its most,
    /// which the next start brings back.
    pub fn set_bar_width(&mut self, width: f32, cx: &mut Context<Self>) {
        let width = saved::bar_width(width);
        if (self.bar_width - width).abs() > 0.25 {
            self.bar_width = width;
            self.changed(cx);
        }
    }

    pub fn saved_filters(&self) -> &[SavedFilter] {
        &self.saved_filters
    }

    /// Changes the saved filters, which are written with the tabs.
    pub fn edit_saved_filters(
        &mut self,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut Vec<SavedFilter>),
    ) {
        let before = self.saved_filters.clone();
        edit(&mut self.saved_filters);
        if self.saved_filters != before {
            self.changed(cx);
        }
    }

    /// The editor of `note`, once its document is in memory.
    pub fn editor(&self, note: SpaceId) -> Option<Entity<DocumentEditor>> {
        self.editors.get(&note).cloned()
    }

    /// The pane of a PDF note, once it is open.
    pub fn pdf_view(&self, note: SpaceId) -> Option<Entity<PdfView>> {
        self.pdfs.get(&note).cloned()
    }

    /// The note in the pane that holds the keys, while the tabs show.
    pub fn keyed_note(&self, cx: &App) -> Option<SpaceId> {
        if !self.tabs_shown(cx) {
            return None;
        }
        self.tabs.shows(self.tabs.keyed()).note()
    }

    /// The PDF pane that holds the keys, while the tabs show.
    pub fn keyed_pdf(&self, cx: &App) -> Option<Entity<PdfView>> {
        self.keyed_note(cx).and_then(|id| self.pdf_view(id))
    }

    pub fn load_failure(&self, note: SpaceId) -> Option<&str> {
        self.failed.get(&note).map(String::as_str)
    }

    /// The keys of the pane that holds them while it shows no note: the new
    /// tab page's, Home's, or the recent notes'.
    pub fn blank_keys(&self) -> FocusHandle {
        match self.tabs.shows(self.tabs.keyed()) {
            Shows::Recent => self.recent_keys.clone(),
            Shows::Home | Shows::Tab(_) => self.new_tab_keys.clone(),
        }
    }

    /// The editor of the pane that holds the keys, while the tabs show:
    /// what the toolbar and a replay's editor steps act on.
    pub fn keyed_editor(&self, cx: &App) -> Option<Entity<DocumentEditor>> {
        self.keyed_note(cx).and_then(|id| self.editor(id))
    }

    /// The width a note page opens to fit: the content area's, the whole
    /// window but the rail and the notes bar, so a note opened beside
    /// another looks as it would in a tab of its own.
    fn content_width(&self, window: &Window) -> Pixels {
        let bar = if self.bar_open { self.bar_width } else { 0. };
        window.viewport_size().width - px(crate::shell::RAIL_WIDTH + bar)
    }

    /// The editor of `note`, made now when its document is in memory, else
    /// once a load brings it.
    pub fn ensure(
        &mut self,
        note: SpaceId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<DocumentEditor>> {
        // A PDF note has a pane of its own, and its document holds what is
        // drawn on its pages, which an editor over the pane shows.
        if self.library.read(cx).pdf(note).is_some() {
            self.ensure_pdf(note, window, cx);
            return None;
        }
        if let Some(editor) = self.editors.get(&note) {
            return Some(editor.clone());
        }
        let library = self.library.read(cx);
        if library.space(note).is_none_or(|space| !space.is_active()) {
            return None;
        }
        if library.document(note).is_some() {
            let (library, moves) = (self.library.clone(), self.moves.clone());
            let editor = cx.new(|cx| DocumentEditor::new(library, moves, note, window, cx));
            let (kept, width) = (self.zooms.get(&note).copied(), self.content_width(window));
            editor.update(cx, |editor, _| editor.open_page_zoom(kept, width));
            self.failed.remove(&note);
            self.editors.insert(note, editor.clone());
            return Some(editor);
        }
        self.load(note, cx);
        None
    }

    /// Loads `note`'s document once, keeping why it failed.
    fn load(&mut self, note: SpaceId, cx: &mut Context<Self>) {
        let library = self.library.read(cx);
        if !library.needs_document(note) || !self.loading.insert(note) {
            return;
        }
        let load = loads::load(&self.store, &self.library, note, cx);
        cx.spawn(async move |workspace, cx| {
            let loaded = load.await;
            let _ = workspace.update(cx, |workspace, cx| {
                workspace.loading.remove(&note);
                if let Err(reason) = loaded {
                    workspace.failed.insert(note, reason);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// A PDF note's pane, and the editor of its marks once its document is
    /// in memory.
    fn ensure_pdf(&mut self, note: SpaceId, window: &mut Window, cx: &mut Context<Self>) {
        let library = self.library.read(cx);
        if library.space(note).is_none_or(|space| !space.is_active()) {
            return;
        }
        let loaded = library.document(note).is_some();
        let view = match self.pdfs.get(&note) {
            Some(view) => view.clone(),
            None => {
                let library = self.library.clone();
                let view = cx.new(|cx| PdfView::new(library, note, window, cx));
                if let Some(zoom) = self.zooms.get(&note).copied() {
                    view.update(cx, |view, _| view.keep_zoom(zoom));
                }
                self.pdfs.insert(note, view.clone());
                view
            }
        };
        if loaded {
            let editor = match self.editors.get(&note) {
                Some(editor) => editor.clone(),
                None => {
                    let (library, moves) = (self.library.clone(), self.moves.clone());
                    let editor = cx.new(|cx| DocumentEditor::new(library, moves, note, window, cx));
                    self.failed.remove(&note);
                    self.editors.insert(note, editor.clone());
                    editor
                }
            };
            if view.read(cx).editor().is_none() {
                view.update(cx, |view, cx| view.attach_editor(editor, cx));
            }
            return;
        }
        self.load(note, cx);
    }

    /// Makes the editors of the notes on screen in either pane, but the
    /// library's open note's, which the notes bar's page makes as it opens,
    /// so it can give a new editor the keys.
    pub fn ensure_shown(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ui = self.library.read(cx).ui();
        let open = ui.open_space().filter(|_| ui.page() == Page::Spaces);
        let shown: Vec<SpaceId> = self
            .panes()
            .into_iter()
            .filter_map(|(_, shows)| shows.note())
            .filter(|note| Some(*note) != open)
            .collect();
        for note in shown {
            self.ensure(note, window, cx);
        }
    }

    /// Follows the library: a note opened anywhere shows where it is on
    /// screen, which takes the keys, or opens in the keyed pane, and a note
    /// gone to the Trash leaves.
    fn follow(&mut self, library: Entity<AppLibrary>, window: &mut Window, cx: &mut Context<Self>) {
        let lib = library.read(cx);
        // An AI call's open trial may yet be taken back; its end tells
        // again.
        if lib.in_trial() {
            return;
        }
        let ui = *lib.ui();
        let live = |id: SpaceId| lib.space(id).is_some_and(|space| space.is_active());
        let dropped = self.tabs.retain(live);
        let mut changed = dropped;
        let session_tabs = sync_session_tabs(&mut self.tabs, lib);
        if session_tabs != SessionTabs::Unchanged {
            self.session_tabs_changed(window, cx);
            return;
        }
        if self.tabs.is_hiding() {
            changed |= self.tabs.retain_session_tabs(|id| lib.may_open(id));
        }
        let keyed = self.tabs.shows(self.tabs.keyed());
        match (ui.page(), ui.open_space()) {
            (Page::Spaces, Some(id)) if keyed.note() != Some(id) => {
                self.tabs.open(id);
                self.scroll_to_active();
                self.switched_at = Some(Instant::now());
                changed = true;
            }
            // The open note left, as one moved to the Trash does: the tab
            // that took its place shows. With none, Home already does.
            (Page::Spaces, None) if keyed.note().is_some() => {
                cx.defer_in(window, |workspace, window, cx| {
                    if workspace.view(cx) == View::Blank
                        && workspace
                            .tabs
                            .shows(workspace.tabs.keyed())
                            .note()
                            .is_some()
                    {
                        workspace.show_active(window, cx);
                    }
                });
            }
            _ => {}
        }
        self.drop_closed(cx);
        let open: HashSet<SpaceId> = self.tabs.notes().collect();
        self.failed.retain(|id, _| open.contains(id));
        self.ensure_shown(window, cx);
        // A pane had the keys while its note loaded.
        for pane in [Pane::Left, Pane::Right] {
            if self.pane_keys[pane_ix(pane)].is_focused(window)
                && let Some(editor) = self.tabs.shows(pane).note().and_then(|id| self.editor(id))
            {
                window.focus(&editor.read(cx).focus_handle(cx), cx);
            }
        }
        if changed {
            self.changed(cx);
        }
        // Once the tabs show what the library opened: History opened from a
        // note's row menu, for a note that wasn't open, opens that note
        // first, and closing History before its tab showed closed it at once.
        self.follow_history(cx);
        cx.notify();
    }

    /// A session hid the tabs or brought them back. They are written at
    /// once, so a crash a moment later still finds the earlier tabs. The
    /// keyed pane's tab shows unless the Focus or Tasks page is in front of
    /// the tabs.
    fn session_tabs_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        self.write();
        self.drop_closed(cx);
        self.ensure_shown(window, cx);
        let show = self.tabs_shown(cx);
        cx.defer_in(window, move |workspace, window, cx| {
            if show {
                workspace.show_active(window, cx);
            } else {
                workspace.changed(cx);
            }
        });
        cx.notify();
    }

    /// Makes the library's open note the keyed pane's: its note, or none
    /// for the new tab page, Home and the recent notes, which take the keys.
    fn show_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Back from the Focus or Tasks page, the bar is as it was left.
        if matches!(self.view(cx), View::Page(_))
            && let Some(open) = self.bar_on_return.take()
        {
            self.set_bar_open(open, cx);
        }
        self.menu = None;
        self.switched_at = Some(Instant::now());
        self.switches += 1;
        self.scroll_to_active();
        match self.tabs.shows(self.tabs.keyed()) {
            Shows::Tab(Tab::Note(id)) => {
                let now = Clock::now(cx);
                self.library.update(cx, |library, cx| {
                    library.open_space(id, now);
                    cx.notify();
                });
            }
            Shows::Home | Shows::Tab(Tab::New) | Shows::Recent => {
                self.library.update(cx, |library, cx| {
                    library.close_space();
                    cx.notify();
                });
                window.focus(&self.blank_keys(), cx);
            }
        }
        self.ensure_shown(window, cx);
        self.changed(cx);
    }

    /// Shows the keyed pane's tab again, as a click on it does, from the
    /// Focus or Tasks page.
    pub fn back_to_tabs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_active(window, cx);
    }

    /// The rail chose a page, which takes the content area from the tabs.
    pub fn page_chosen(&mut self, cx: &mut Context<Self>) {
        self.menu = None;
        self.changed(cx);
    }

    /// A click on tab `ix`: a tab on screen gives its pane the keys, and
    /// any other opens in the pane you work in.
    pub fn activate(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.tabs.activate(ix);
        self.show_active(window, cx);
        self.focus_keyed_soon(window, cx);
    }

    pub fn close(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.hovered_tab = None;
        let before = (self.tabs.keyed(), self.tabs.shows(self.tabs.keyed()));
        let note = self.tabs.tabs().get(ix).and_then(|tab| tab.note());
        self.tabs.close(ix);
        let after = (self.tabs.keyed(), self.tabs.shows(self.tabs.keyed()));
        if before != after && self.tabs_shown(cx) {
            self.show_active(window, cx);
        } else {
            self.changed(cx);
        }
        if let Some(note) = note {
            self.discard_if_empty(note, cx);
        }
        self.drop_closed(cx);
    }

    /// Whether an image is still being stored for `note`. Its note looks
    /// empty until the image lands, so it must not be removed meanwhile.
    fn storing_images(&self, note: SpaceId, cx: &App) -> bool {
        self.editors
            .get(&note)
            .is_some_and(|editor| editor.read(cx).intake_pending())
    }

    /// An empty scratch tab that is already open in the strip, if any, so
    /// clicking Scratch again focuses it instead of spawning duplicate
    /// empty `Untitled` scratch notes.
    pub fn open_empty_scratch(&self, cx: &App) -> Option<usize> {
        let library = self.library.read(cx);
        self.tabs.tabs().iter().position(|tab| {
            tab.note().is_some_and(|note| {
                !self.storing_images(note, cx) && library.is_empty_scratch(note)
            })
        })
    }

    /// Removes `note` when it is a scratch note left empty, so the Scratch
    /// button leaves no empty notes behind. If the note wasn't loaded yet
    /// (for instance a tab left over from an earlier launch), loads it first
    /// so closing an untouched scratch tab still cleans it up.
    fn discard_if_empty(&mut self, note: SpaceId, cx: &mut Context<Self>) {
        if self.tabs.place(note).is_some() || self.storing_images(note, cx) {
            return;
        }
        let needs_load = self.library.update(cx, |library, cx| {
            if library.discard_empty_scratch(note) {
                cx.notify();
                return false;
            }
            library.document(note).is_none() && library.may_be_empty_scratch(note)
        });
        if !needs_load {
            return;
        }
        let store = self.store.clone();
        cx.spawn(async move |workspace, cx| {
            let Ok(doc) = store.load_document(note, Layout::Pages).await else {
                return;
            };
            let _ = workspace.update(cx, |workspace, cx| {
                if workspace.tabs.place(note).is_some() || workspace.storing_images(note, cx) {
                    return;
                }
                let now = Clock::now(cx);
                workspace.library.update(cx, |library, cx| {
                    library.attach_document(doc, now);
                    if library.discard_empty_scratch(note) {
                        cx.notify();
                    }
                });
            });
        })
        .detach();
    }

    /// As the app quits: every scratch note left empty in a tab goes, and
    /// the tabs file forgets it.
    pub fn discard_empty_scratches(&mut self, cx: &mut Context<Self>) {
        let notes: Vec<SpaceId> = self
            .tabs
            .notes()
            .chain(self.tabs.hidden_notes())
            .filter(|&note| !self.storing_images(note, cx))
            .collect();
        let mut gone = false;
        self.library.update(cx, |library, cx| {
            for note in notes {
                gone |= library.discard_empty_scratch(note);
            }
            if gone {
                cx.notify();
            }
        });
        if gone {
            let library = self.library.read(cx);
            let live = |id: SpaceId| library.space(id).is_some_and(Space::is_active);
            self.tabs.retain(live);
        }
    }

    /// `Ctrl+W`: closes the tab you work in, which ends a split, or the
    /// recent notes while they have the keys. Nothing on Home, but where the
    /// app stays in the Dock the window closes then, as a Mac's do.
    pub fn close_keyed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.shows(self.tabs.keyed()) == Shows::Recent {
            self.tabs.close_keyed();
            self.show_active(window, cx);
            self.focus_keyed_soon(window, cx);
        } else if let Some(ix) = self.tabs.active_index() {
            self.close(ix, window, cx);
        } else if platform::STAYS_IN_DOCK {
            platform::request_close(platform::Hwnd::of(window));
        }
    }

    pub fn cycle(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.tabs().is_empty() {
            return;
        }
        self.tabs.cycle(back);
        self.show_active(window, cx);
        self.focus_keyed_soon(window, cx);
    }

    /// Tab actions' Close other tabs: every tab but the one you work in.
    pub fn close_others(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let keep = self.tabs.active();
        for ix in (0..self.tabs.tabs().len()).rev() {
            if self.tabs.tabs().get(ix).copied() != keep {
                self.close(ix, window, cx);
            }
        }
    }

    /// Tab actions' Close tabs to the right of the one you work in.
    pub fn close_to_the_right(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(active) = self.tabs.active_index() else {
            return;
        };
        for ix in (active + 1..self.tabs.tabs().len()).rev() {
            self.close(ix, window, cx);
        }
    }

    pub fn reopen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let library = self.library.read(cx);
        let live = |id: SpaceId| {
            library.space(id).is_some_and(|space| space.is_active()) && library.may_open(id)
        };
        if self.tabs.reopen(live).is_some() {
            self.show_active(window, cx);
        }
    }

    /// `+` and `Ctrl+T`: the new tab page, in the pane you work in.
    pub fn new_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.tabs.new_tab();
        self.show_active(window, cx);
    }

    /// Moves the active tab one place left or right, as a drag would.
    pub fn move_active(&mut self, right: bool, cx: &mut Context<Self>) {
        let Some(from) = self.tabs.active_index() else {
            return;
        };
        let to = match right {
            true => from + 1,
            false => from.wrapping_sub(1),
        };
        self.tabs.move_tab(from, to);
        self.scroll_to_active();
        self.changed(cx);
    }

    /// The split button and `Ctrl+\`: on, the note you are in stays where
    /// it is with the keys and the right pane opens the last other tab you
    /// used; off, the other pane closes and you stay in your note. Nothing
    /// on Home, which has no tab to show beside another.
    pub fn split(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.tabs().is_empty() {
            return;
        }
        crate::report::SplitReport::pressed(cx);
        self.tabs.toggle_split();
        self.show_active(window, cx);
        self.focus_keyed_soon(window, cx);
    }

    /// The tab a note has, made after the active tab when it has none, if
    /// a session lets it open.
    fn tab_for(&mut self, note: SpaceId, cx: &mut Context<Self>) -> Option<Tab> {
        if self.tabs.place(note).is_some() {
            return Some(Tab::Note(note));
        }
        let allowed = self.library.update(cx, |library, cx| {
            cx.notify();
            library.space(note).is_some_and(Space::is_active) && library.ask_to_open(note)
        });
        allowed.then(|| self.tabs.ensure_tab(note))
    }

    /// **Open beside** from a note's menu or its row's: without a split
    /// the window splits with it on the right; while split it shows in the
    /// pane you don't work in. It takes the keys.
    pub fn open_beside(&mut self, note: SpaceId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tab_for(note, cx) else {
            return;
        };
        self.tabs.open_beside(tab);
        self.show_active(window, cx);
        self.focus_keyed_soon(window, cx);
    }

    /// A tab's menu's **Open beside** and **Move to the other pane**.
    fn tab_beside(&mut self, ix: usize, other: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(&tab) = self.tabs.tabs().get(ix) else {
            return;
        };
        match other {
            true => self.tabs.move_to_other_pane(tab),
            false => self.tabs.open_beside(tab),
        };
        self.show_active(window, cx);
        self.focus_keyed_soon(window, cx);
    }

    /// The `...` menu's **Close this pane**: the pane showing `note`
    /// closes, and its tab stays.
    pub fn close_pane_of(&mut self, note: SpaceId, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(pane) = self.tabs.shown(note).filter(|_| self.tabs.is_split()) {
            self.tabs.close_pane(pane);
            self.show_active(window, cx);
            self.focus_keyed_soon(window, cx);
        }
    }

    /// A click in `pane` gives it the keys, and its note becomes the open
    /// one.
    fn give_keys(&mut self, pane: Pane, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.keyed() == pane || (pane == Pane::Right && !self.tabs.is_split()) {
            return;
        }
        self.tabs.give_keys(pane);
        self.show_active(window, cx);
    }

    /// `F6`: the keys go to the other pane.
    pub fn other_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.tabs.is_split() || !self.tabs_shown(cx) {
            return;
        }
        self.give_keys(self.tabs.keyed().other(), window, cx);
        self.focus_keyed_soon(window, cx);
    }

    /// Gives the keyed pane's note the keys once the library's observers
    /// have run, so the other pane's note, which takes them as it shows,
    /// can't take them back.
    fn focus_keyed_soon(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.defer_in(window, |workspace, window, cx| {
            if workspace.tabs_shown(cx) {
                workspace.focus_keyed(window, cx);
            }
        });
    }

    fn focus_keyed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pane = self.tabs.keyed();
        let target = match self.tabs.shows(pane) {
            Shows::Tab(Tab::Note(id)) => match (self.pdf_view(id), self.editor(id)) {
                (Some(view), _) => view.focus_handle(cx),
                (None, Some(editor)) => editor.read(cx).focus_handle(cx),
                (None, None) => self.pane_keys[pane_ix(pane)].clone(),
            },
            Shows::Home | Shows::Tab(Tab::New) => self.new_tab_keys.clone(),
            Shows::Recent => self.recent_keys.clone(),
        };
        if !target.contains_focused(window, cx) {
            window.focus(&target, cx);
        }
        cx.notify();
    }

    /// Whether the content area shows the tabs: a note, the new tab page,
    /// the recent notes, or Home.
    fn tabs_shown(&self, cx: &App) -> bool {
        !matches!(self.view(cx), View::Page(_))
    }

    /// Drops the editors of notes no longer in a tab. One that is still
    /// storing images stays until a later change, because the images land
    /// through it; reopening its note meanwhile reuses it, so a note never
    /// has two editors.
    fn drop_closed(&mut self, cx: &mut Context<Self>) {
        let open: HashSet<SpaceId> = self.tabs.notes().collect();
        self.pdfs.retain(|id, view| {
            if open.contains(id) {
                return true;
            }
            view.update(cx, |view, cx| view.release(cx));
            false
        });
        self.editors.retain(|id, editor| {
            if open.contains(id) || editor.read(cx).intake_pending() {
                return true;
            }
            editor.update(cx, |editor, cx| {
                editor.vim_let_go(cx);
                editor.keep_label(cx);
                editor.save_view(cx);
            });
            // A note closed is a moment worth going back to.
            self.store.keep_version(*id);
            false
        });
        self.discard_untouched_new(cx);
    }

    /// A note a New action made, which no tab holds any more, goes for good
    /// if it was never touched, with no toast and no Trash entry, so
    /// opening a new note and closing it leaves no "Untitled" behind. One
    /// touched stays and forgets it was new. A note the library hasn't
    /// read is read first; one still storing images waits.
    fn discard_untouched_new(&mut self, cx: &mut Context<Self>) {
        let held: HashSet<SpaceId> = self.tabs.notes().chain(self.tabs.hidden_notes()).collect();
        let left: Vec<SpaceId> = self
            .library
            .read(cx)
            .made_new()
            .map(|(id, _)| id)
            .filter(|id| !held.contains(id) && !self.storing_images(*id, cx))
            .collect();
        let mut unread = vec![];
        if !left.is_empty() {
            self.library.update(cx, |library, cx| {
                let mut gone = false;
                for id in left {
                    gone |= library.discard_untouched_new(id);
                    if library.document(id).is_none()
                        && let Some(space) = library.space(id)
                        && library.made_new().any(|(marked, _)| marked == id)
                    {
                        unread.push((id, space.layout()));
                    }
                }
                if gone {
                    cx.notify();
                }
            });
        }
        for (id, layout) in unread {
            let store = self.store.clone();
            cx.spawn(async move |workspace, cx| {
                let Ok(doc) = store.load_document(id, layout).await else {
                    return;
                };
                let _ = workspace.update(cx, |workspace, cx| {
                    if workspace.tabs.place(id).is_some() || workspace.storing_images(id, cx) {
                        return;
                    }
                    let now = Clock::now(cx);
                    workspace.library.update(cx, |library, cx| {
                        if library.document(id).is_none() {
                            library.attach_document(doc, now);
                        }
                        if library.discard_untouched_new(id) {
                            cx.notify();
                        }
                    });
                    workspace.made_new = workspace.library.read(cx).made_new().collect();
                    workspace.save(cx);
                });
            })
            .detach();
        }
        self.made_new = self.library.read(cx).made_new().collect();
    }

    /// The left pane's share of the width, which the next start brings
    /// back.
    fn set_share(&mut self, share: f32, cx: &mut Context<Self>) {
        self.tabs.set_share(share);
        self.changed(cx);
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        self.follow_history(cx);
        self.save(cx);
        cx.notify();
    }

    /// Writes the tabs a moment after the last change.
    fn save(&mut self, cx: &mut Context<Self>) {
        self.save = Some(cx.spawn(async move |workspace, cx| {
            cx.background_executor().timer(SAVE_DELAY).await;
            let _ = workspace.update(cx, |workspace, _| workspace.write());
        }));
    }

    /// Keeps each shown note's zoom, and writes the tabs soon when one
    /// changed.
    fn keep_zooms(&mut self, cx: &mut Context<Self>) {
        let shown: Vec<SpaceId> = self
            .panes()
            .into_iter()
            .filter_map(|(_, shows)| shows.note())
            .collect();
        let mut moved = false;
        for note in shown {
            let zoom = match (self.pdfs.get(&note), self.editors.get(&note)) {
                (Some(view), _) => view.read(cx).note_zoom(),
                (None, Some(editor)) => editor.read(cx).page_zoom(),
                (None, None) => None,
            };
            if let Some(zoom) = zoom
                && self.zooms.get(&note) != Some(&zoom)
            {
                self.zooms.insert(note, zoom);
                moved = true;
            }
        }
        if moved {
            self.save(cx);
        }
    }

    /// Writes the tabs now when they changed: the next file is written
    /// whole beside the old one and then takes its name, so a crash leaves
    /// one or the other.
    pub fn write(&mut self) {
        self.save = None;
        let open: HashSet<SpaceId> = self.tabs.notes().chain(self.tabs.hidden_notes()).collect();
        self.zooms.retain(|note, _| open.contains(note));
        let mut value = self.tabs.to_json();
        value[NOTES_BAR] = self.bar_open.into();
        value[NOTES_BAR_WIDTH] = f64::from(self.bar_width).into();
        value[NOTES_TREE] = self.tree.to_json();
        value[SAVED_FILTERS] = saved::to_json(&self.saved_filters);
        value[ZOOMS] = state::zooms_to_json(&self.zooms);
        value[MADE_NEW] = state::made_new_to_json(&self.made_new);
        let text = value.to_string();
        if text == self.written {
            return;
        }
        let next = self.file.with_extension("json.next");
        let wrote = std::fs::write(&next, &text).and_then(|_| std::fs::rename(&next, &self.file));
        match wrote {
            Ok(()) => self.written = text,
            Err(error) => eprintln!("flumen: the tabs were not saved: {error}"),
        }
    }

    /// Before the window closes or the app quits: every open note keeps
    /// where its canvas is viewed and its zoom, and the tabs are written.
    pub fn before_quit(&mut self, cx: &mut Context<Self>) {
        for editor in self.editors.values() {
            editor.update(cx, |editor, cx| {
                editor.vim_let_go(cx);
                editor.keep_label(cx);
                editor.save_view(cx);
            });
        }
        let zooms: Vec<(SpaceId, f32)> = self
            .editors
            .iter()
            .filter(|(note, _)| !self.pdfs.contains_key(note))
            .filter_map(|(note, editor)| Some((*note, editor.read(cx).page_zoom()?)))
            .chain(
                self.pdfs
                    .iter()
                    .filter_map(|(note, view)| Some((*note, view.read(cx).note_zoom()?))),
            )
            .collect();
        self.zooms.extend(zooms);
        let views: Vec<String> = self
            .pdfs
            .values()
            .map(|view| view.read(cx).snapshot(cx))
            .collect();
        if cx.has_global::<crate::pdf::PdfReport>() {
            cx.global_mut::<crate::pdf::PdfReport>().views = views;
        }

        self.write();
    }

    /// Gives the keys to the pane they went to by `Tab`, so the toolbar and
    /// the open note follow.
    fn track_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.tabs.is_split() {
            return;
        }
        let other = self.tabs.keyed().other();
        if self.pane_keys[pane_ix(other)].contains_focused(window, cx) {
            cx.defer_in(window, move |workspace, window, cx| {
                if workspace.pane_keys[pane_ix(other)].contains_focused(window, cx) {
                    workspace.give_keys(other, window, cx);
                }
            });
        }
    }

    /// A dot on a PDF note's tab while its file is behind what Flumen holds.
    fn behind_dot(&self, tab: Tab, ix: usize, theme: &Theme, cx: &App) -> Option<AnyElement> {
        let Tab::Note(id) = tab else { return None };
        self.library.read(cx).pdf_behind(id).then(|| {
            div()
                .relative()
                .flex_none()
                .size(px(7.))
                .rounded(px(4.))
                .bg(theme.accent)
                .child(probe("tab-behind", ix))
                .into_any_element()
        })
    }

    fn name(&self, tab: Tab, cx: &App) -> SharedString {
        match tab {
            Tab::New => tr("New tab").into(),
            Tab::Note(id) => self
                .library
                .read(cx)
                .space(id)
                .map_or(tr("Untitled").into(), crate::spaces::shown_title),
        }
    }

    /// The pane a tab shows in while split, which its icon and its
    /// accessible name say. `None` when not split, when the tab shows in
    /// neither pane, and on a page such as Tasks.
    fn pane_mark(&self, tab: Tab, cx: &App) -> Option<Pane> {
        if !self.tabs.is_split() || !self.tabs_shown(cx) {
            return None;
        }
        self.tabs.pane_of(tab)
    }

    /// A tab's accessible name: its note's, and its pane while split.
    fn label(&self, tab: Tab, cx: &App) -> SharedString {
        let name = self.name(tab, cx);
        match self.pane_mark(tab, cx) {
            Some(Pane::Left) => trf!("{name}, left pane", name = name).into(),
            Some(Pane::Right) => trf!("{name}, right pane", name = name).into(),
            None => name,
        }
    }

    fn shows_name(&self, shows: Shows, cx: &App) -> SharedString {
        match shows {
            Shows::Home => tr("Home").into(),
            Shows::Tab(tab) => self.name(tab, cx),
            Shows::Recent => tr("Recent notes").into(),
        }
    }

    /// Tells `--report-focus` what the tabs show: `active` is the tab you
    /// work in (0 on Home, whose view is `home`), `side` what the other pane
    /// shows while split, and `keys` the pane that holds them.
    fn observe(&self, cx: &mut App) {
        let view = match self.view(cx) {
            View::Note(_) => "note",
            View::Blank if self.tabs.tabs().is_empty() => "home",
            View::Blank => "new",
            View::Page(page) => page.key(),
        };
        let tabs: Vec<String> = self
            .tabs
            .tabs()
            .iter()
            .map(|tab| self.name(*tab, cx).to_string())
            .collect();
        let side = self
            .tabs
            .other()
            .map(|shows| self.shows_name(shows, cx).to_string());
        let labels: Vec<String> = self
            .tabs
            .tabs()
            .iter()
            .map(|tab| self.label(*tab, cx).to_string())
            .collect();
        FocusReport::observe_tabs(cx, || TabsSnapshot {
            tabs,
            active: self.tabs.active_index().unwrap_or_default(),
            side,
            view,
            keys: self.tabs.keyed().key(),
            bar: self.bar_open,
            labels,
        });
        let library = self.library.read(cx);
        let session = SessionSnapshot {
            run: match library.timer().run() {
                Some(run) if run.restricted() => "restricted",
                Some(_) => "open",
                None => "none",
            },
            hidden: self
                .tabs
                .hidden_notes()
                .into_iter()
                .map(|note| self.name(Tab::Note(note), cx).to_string())
                .collect(),
            blocked: blocked_message(library),
        };
        FocusReport::observe_session(cx, session);
    }

    /// Records how long the tab switch took to draw, from its key or click
    /// to the frame after the one that drew it, for `--report-latency`.
    fn time_switch(&mut self, window: &mut Window, cx: &mut App) {
        let Some(at) = self.switched_at.take() else {
            return;
        };
        if !cx.has_global::<Report>() {
            return;
        }
        let render = Instant::now();
        Report::record(cx, |report| report.switch_pending = Some((at, render)));
        window.on_next_frame(move |_, cx| {
            Report::record(cx, |report| report.tab_switches.push(at.elapsed()));
        });
    }

    /// Where a dragged tab or row lands: the strip, a pane, or the page.
    fn drop_at(&mut self, drag: &NoteDrag, at: Drop, window: &mut Window, cx: &mut Context<Self>) {
        self.dragging = false;
        self.dropping = None;
        let tab = match (drag.tab, drag.from_row) {
            (Tab::Note(note), true) => match self.tab_for(note, cx) {
                Some(tab) => tab,
                None => {
                    cx.notify();
                    return;
                }
            },
            (tab, _) => tab,
        };
        match at {
            Drop::Gap(gap) => {
                self.tabs.move_to_gap(tab, gap);
                if drag.from_row {
                    self.tabs.drop_on(self.tabs.keyed(), tab);
                    self.show_active(window, cx);
                }
                self.changed(cx);
                return;
            }
            Drop::Here => self.tabs.drop_on(Pane::Left, tab),
            Drop::Beside => {
                self.tabs.open_beside(tab);
            }
            Drop::Pane(pane) => self.tabs.drop_on(pane, tab),
        }
        self.show_active(window, cx);
        self.focus_keyed_soon(window, cx);
    }

    /// A drag let go where nothing takes it leaves no drop targets behind.
    fn settle_drag(&mut self, cx: &App) {
        if self.dragging && !cx.has_active_drag() {
            self.dragging = false;
            self.dropping = None;
        }
    }

    /// Where the pointer is during a drag, as the strip, a tab, or the page
    /// heard it.
    fn drag_over(&mut self, at: Option<Drop>, cx: &mut Context<Self>) {
        if self.dropping != at {
            self.dropping = at;
            cx.notify();
        }
    }
}

/// How a tab draws, from where its note is on screen.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TabLook {
    /// The tab you work in: a filled, lifted pill with a hairline edge
    /// and a semibold name.
    Keyed,
    /// On screen in the other pane: no fill, its name in the full ink.
    Shown,
    /// Every other tab: no fill, its name in the third ink.
    Plain,
}

/// What the title bar and the content area draw from the workspace.
impl Workspace {
    /// How `tab` draws. While the Focus or Tasks page, or Settings, is in
    /// front no tab is on screen, so none is filled.
    fn look(&self, tab: Tab, cx: &App) -> TabLook {
        if self.covered || !self.tabs_shown(cx) {
            return TabLook::Plain;
        }
        match self.tabs.pane_of(tab) {
            Some(pane) if pane == self.tabs.keyed() => TabLook::Keyed,
            Some(_) => TabLook::Shown,
            None => TabLook::Plain,
        }
    }

    /// The tab strip over the sheet: the notes bar's button, the tabs and
    /// `+`, empty bar that drags the window, the split button, Tab
    /// actions, and the window's buttons. The app mark is the rail's.
    pub fn title_bar(
        &mut self,
        quiet: bool,
        covered: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use crate::editor::icons::menu as icon;
        use crate::ui::{H, Lit, icon_button, icon_frame};
        let theme = *cx.global::<Theme>();
        self.covered = covered;
        self.observe(cx);
        self.settle_drag(cx);
        let all = self.tabs.tabs().to_vec();
        let count = all.len();
        let looks: Vec<TabLook> = all.iter().map(|tab| self.look(*tab, cx)).collect();
        let tabs: Vec<AnyElement> = all
            .iter()
            .enumerate()
            .map(|(ix, tab)| self.tab(ix, *tab, looks[ix], &theme, window, cx))
            .collect();
        let gap_line = |gap: usize, theme: &Theme| {
            div()
                .absolute()
                .top(px(2.))
                .bottom(px(2.))
                .left(px(if gap == 0 { 0. } else { -1. }))
                .w(px(2.))
                .rounded(px(1.))
                .bg(theme.accent)
                .child(probe("tab-drop-line", 0))
        };
        // The title bar's buttons stay out of the Tab walk, as the rail does:
        // Ctrl+T and Ctrl+\ are their keys.
        let plus = icon_frame(
            div()
                .id("tab-new")
                .role(Role::Button)
                .aria_label(crate::key_sheet::tip(
                    tr("New tab"),
                    &[crate::key_sheet::Way::Bound(
                        crate::key_sheet::boxed::<NewTab>,
                        crate::key_sheet::ANYWHERE,
                    )],
                    cx,
                )),
            H,
            Lit::Off,
            &theme,
        )
        .ml(px(4.))
        .tooltip(crate::key_sheet::tooltip(
            tr("New tab"),
            &[crate::key_sheet::Way::Bound(
                crate::key_sheet::boxed::<NewTab>,
                crate::key_sheet::ANYWHERE,
            )],
        ))
        .child(crate::ui::glyph(icon::PLUS, crate::ui::ICON))
        .child(probe("tab-new", 0))
        .when(self.dropping == Some(Drop::Gap(count)), |plus| {
            plus.child(gap_line(count, &theme).left(px(-5.)))
        })
        .on_drag_move(
            cx.listener(move |workspace, event: &DragMoveEvent<NoteDrag>, _, cx| {
                if event.bounds.contains(&event.event.position) {
                    workspace.drag_over(Some(Drop::Gap(count)), cx);
                }
            }),
        )
        .on_click(cx.listener(|workspace, _, window, cx| workspace.new_tab(window, cx)));
        let split_open = self.tabs.is_split();
        let split_name = match split_open {
            true => tr("Split off"),
            false => tr("Split"),
        };
        let split_keys = [crate::key_sheet::Way::Bound(
            crate::key_sheet::boxed::<SplitPane>,
            crate::key_sheet::ANYWHERE,
        )];
        // Home has no tab to show beside another.
        let no_tabs = count == 0;
        let split = icon_frame(
            keys::disabled(
                div()
                    .id("tab-split")
                    .role(Role::Button)
                    .aria_label(crate::key_sheet::tip(split_name, &split_keys, cx))
                    .aria_toggled(match split_open {
                        true => gpui::Toggled::True,
                        false => gpui::Toggled::False,
                    }),
                no_tabs,
            ),
            H,
            if split_open { Lit::On } else { Lit::Off },
            &theme,
        )
        .when(no_tabs, |split| split.opacity(0.45).cursor_default())
        .tooltip(crate::key_sheet::tooltip(split_name, &split_keys))
        .child(crate::ui::glyph(icon::SPLIT, crate::ui::ICON))
        .child(probe("tab-split", 0))
        .on_click(cx.listener(|workspace, _, window, cx| workspace.split(window, cx)));
        // The notes bar's own button, first in the strip where the eye
        // starts: it shows or hides the bar, and its tooltip names the key.
        // Lit while the bar shows beside the tabs.
        let bar_open = self.bar_open();
        let bar_name = match bar_open {
            true => tr("Hide notes bar"),
            false => tr("Show notes bar"),
        };
        let bar_keys = [crate::key_sheet::Way::Bound(
            crate::key_sheet::boxed::<crate::shell::ShowNotes>,
            crate::key_sheet::ANYWHERE,
        )];
        let bar_lit = bar_open && !covered && self.tabs_shown(cx);
        let bar_toggle = icon_frame(
            div()
                .id("notes-bar-toggle")
                .role(Role::Button)
                .aria_label(crate::key_sheet::tip(bar_name, &bar_keys, cx))
                .aria_toggled(match bar_open {
                    true => gpui::Toggled::True,
                    false => gpui::Toggled::False,
                }),
            H,
            if bar_lit { Lit::On } else { Lit::Off },
            &theme,
        )
        .tooltip(crate::key_sheet::tooltip(bar_name, &bar_keys))
        .child(crate::ui::glyph(icon::SIDEBAR, crate::ui::ICON))
        .child(probe("notes-bar-toggle", 0))
        .on_click(|_, window, cx| window.dispatch_action(Box::new(crate::shell::ToggleNotes), cx));
        let strip_open = self.strip_menu.is_some();
        let actions = keys::first_stop(icon_button(
            "tab-actions",
            icon::MORE,
            tr("Tab actions"),
            H,
            if strip_open { Lit::Open } else { Lit::Off },
            &theme,
        ))
        .aria_expanded(strip_open)
        .tooltip(crate::key_sheet::tooltip(tr("Tab actions"), &[]))
        .child(probe("tab-actions", 0))
        .on_click(cx.listener(|workspace, event: &gpui::ClickEvent, _, cx| {
            workspace.menu = None;
            workspace.strip_menu = match workspace.strip_menu {
                Some(_) => None,
                None => Some(event.position()),
            };
            cx.notify();
        }));
        let menu = self.menu_element(&theme, cx);
        let strip_menu = self.strip_menu_element(&theme, cx);
        // The strip starts beside the rail only while no column stands
        // between them.
        let past_buttons = match quiet || bar_open || covered {
            true => 0.,
            false => titlebar::past_buttons(window),
        };
        let row = div()
            .flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .items_center()
            .when(past_buttons > 0., |bar| {
                bar.child(
                    titlebar::drags(div())
                        .flex_none()
                        .w(px(past_buttons))
                        .h_full(),
                )
            })
            .when(!quiet, |bar| {
                bar.child(div().flex_none().pl(px(6.)).pr(px(6.)).child(bar_toggle))
            })
            .when(!quiet, |bar| {
                bar.child(
                    div()
                        .id("tab-strip")
                        .role(Role::TabList)
                        .aria_label(tr("Tabs"))
                        .flex()
                        .flex_shrink(1.)
                        .min_w_0()
                        // The pills sit centred in the row, apart from
                        // the sheet below.
                        .h_full()
                        .pl(px(2.))
                        .gap(px(TAB_GAP))
                        .items_center()
                        .overflow_x_scroll()
                        .track_scroll(&self.strip_scroll)
                        .children(tabs)
                        .child(plus)
                        // Off the strip, the drag no longer lands in it.
                        .on_drag_move(cx.listener(
                            |workspace, event: &DragMoveEvent<NoteDrag>, _, cx| {
                                let off = !event.bounds.contains(&event.event.position);
                                if off && matches!(workspace.dropping, Some(Drop::Gap(_))) {
                                    workspace.drag_over(None, cx);
                                }
                            },
                        ))
                        .on_drop(cx.listener(|workspace, drag: &NoteDrag, window, cx| {
                            match workspace.dropping {
                                Some(at @ Drop::Gap(_)) => workspace.drop_at(drag, at, window, cx),
                                _ => {
                                    workspace.dragging = false;
                                    cx.notify();
                                }
                            }
                        })),
                )
            })
            .child(titlebar::drags(div()).flex_1().min_w(px(48.)).h_full())
            .when(!quiet, |bar| {
                bar.child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(2.))
                        // Tab actions' centre stands a caption button's
                        // width from Minimise's, as the window's buttons
                        // stand from each other.
                        .pr(px(8.))
                        .child(split)
                        .child(actions),
                )
            })
            .child(
                // The window's buttons fill the strip's height, so their
                // glyphs share one centre line with Split and Tab actions,
                // and the screen's top edge still reaches Close when
                // maximised.
                div()
                    .flex_none()
                    .h_full()
                    .children(titlebar::caption_buttons(true, window, cx, &theme)),
            );
        div()
            .flex()
            .flex_none()
            .h(px(titlebar::MAIN_HEIGHT))
            .w_full()
            .text_color(theme.text)
            .child(row)
            .children(menu)
            .children(strip_menu)
            .into_any_element()
    }

    /// The design's tab commands, in its order, for the tab `on` and its
    /// place, `None` on Home, where Split and Close tab are muted: New tab, Split or Split off, Open beside, Move to the other pane while
    /// split, Note options, Close tab, Close other tabs, Close tabs to the
    /// right, Reopen closed tab (muted while there is none), Commands, and
    /// Keyboard shortcuts, each with its icon. The Tab actions menu (`strip`)
    /// and a tab's right-click both list them; their probes start
    /// `tab-actions-` and `tab-menu-`.
    fn tab_commands(&self, on: Option<(usize, Tab)>, strip: bool) -> Vec<MenuRow<Self>> {
        use crate::editor::icons::menu as icon;
        use crate::key_sheet::{ANYWHERE, boxed};
        let id = |actions: &'static str, menu: &'static str| if strip { actions } else { menu };
        let count = self.tabs.tabs().len();
        let split = self.tabs.is_split();
        let mut rows = vec![
            MenuRow::new(
                id("tab-actions-new", "tab-menu-new"),
                tr("New tab"),
                |workspace: &mut Self, window, cx| workspace.new_tab(window, cx),
            )
            .icon(icon::PLUS)
            .bound(boxed::<NewTab>, ANYWHERE),
            MenuRow::new(
                id("tab-actions-split", "tab-menu-split"),
                if split { tr("Split off") } else { tr("Split") },
                |workspace: &mut Self, window, cx| workspace.split(window, cx),
            )
            .icon(icon::SPLIT)
            .bound(boxed::<SplitPane>, ANYWHERE)
            .enabled(on.is_some()),
        ];
        if let Some((ix, Tab::Note(note))) = on {
            // With one tab and one pane there is nothing to show beside it.
            rows.push(
                MenuRow::new(
                    id("tab-actions-beside", "tab-menu-beside"),
                    tr("Open beside"),
                    move |workspace: &mut Self, window, cx| {
                        workspace.tab_beside(ix, false, window, cx)
                    },
                )
                .icon(icon::PANEL)
                .enabled(split || count > 1),
            );
            if split {
                rows.push(
                    MenuRow::new(
                        id("tab-actions-other", "tab-menu-other"),
                        tr("Move to the other pane"),
                        move |workspace: &mut Self, window, cx| {
                            workspace.tab_beside(ix, true, window, cx)
                        },
                    )
                    .icon(icon::PANEL),
                );
            }
            rows.push(
                MenuRow::new(
                    id("tab-actions-options", "tab-menu-options"),
                    tr("Note options"),
                    move |workspace: &mut Self, window, cx| {
                        workspace.activate(ix, window, cx);
                        window.dispatch_action(
                            NoteMenu {
                                space: note,
                                item: NoteItem::Options,
                            }
                            .boxed_clone(),
                            cx,
                        );
                    },
                )
                .icon(icon::MORE),
            );
        }
        rows.push(
            MenuRow::new(
                id("tab-actions-close", "tab-menu-close"),
                tr("Close tab"),
                move |workspace: &mut Self, window, cx| {
                    if let Some((ix, _)) = on {
                        workspace.close(ix, window, cx)
                    }
                },
            )
            .icon(icon::CLOSE)
            .bound(boxed::<CloseTab>, ANYWHERE)
            .enabled(on.is_some()),
        );
        if strip && count > 1 {
            rows.push(MenuRow::new(
                "tab-actions-close-others",
                tr("Close other tabs"),
                |workspace: &mut Self, window, cx| workspace.close_others(window, cx),
            ));
        }
        if strip && self.tabs.active_index().is_some_and(|ix| ix + 1 < count) {
            rows.push(MenuRow::new(
                "tab-actions-close-right",
                tr("Close tabs to the right"),
                |workspace: &mut Self, window, cx| workspace.close_to_the_right(window, cx),
            ));
        }
        rows.extend([
            MenuRow::new(
                id("tab-actions-reopen", "tab-menu-reopen"),
                tr("Reopen closed tab"),
                |workspace: &mut Self, window, cx| workspace.reopen(window, cx),
            )
            .icon(icon::UNDO)
            .bound(boxed::<ReopenTab>, ANYWHERE)
            .enabled(self.tabs.has_closed()),
            MenuRow::new(
                id("tab-actions-commands", "tab-menu-commands"),
                tr("Commands"),
                |_: &mut Self, window, cx| {
                    window.dispatch_action(crate::palette::TogglePalette.boxed_clone(), cx)
                },
            )
            .icon(icon::SEARCH),
            MenuRow::new(
                id("tab-actions-keys", "tab-menu-keys"),
                tr("Keyboard shortcuts"),
                |_: &mut Self, window, cx| {
                    window.dispatch_action(crate::key_sheet::ToggleKeys.boxed_clone(), cx)
                },
            )
            .icon(icon::KEYBOARD),
        ]);
        rows
    }

    /// The strip's Tab actions menu: every open tab, each with its icon and
    /// its `x`, the one you work in tinted, then a rule and the tab
    /// commands for the tab you work in. On Home the commands alone.
    fn strip_menu_element(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        use crate::context_menu::menu_line;
        let at = self.strip_menu?;
        let active = self.tabs.active_index();
        let tabs = self.tabs.tabs().to_vec();
        let (ink, soft) = (theme.accent_ink, theme.accent_soft);
        let head: Vec<AnyElement> = tabs
            .iter()
            .enumerate()
            .map(|(ix, &tab)| {
                let here = active == Some(ix);
                let close = div()
                    .id(("tab-actions-tab-close", ix))
                    .role(Role::Button)
                    .aria_label(tr("Close tab"));
                let close = ui::icon_frame(close, ui::H_SM, ui::Lit::Off, theme)
                    .child(ui::glyph(crate::editor::icons::menu::CLOSE, ui::ICON_SM))
                    .child(probe("tab-actions-tab-close", ix))
                    .cursor_pointer()
                    .on_click(cx.listener(move |workspace, _, window, cx| {
                        cx.stop_propagation();
                        workspace.close(ix, window, cx);
                        if workspace.tabs.tabs().is_empty() {
                            workspace.strip_menu = None;
                        }
                        cx.notify();
                    }));
                let row = div()
                    .id(("tab-actions-tab", ix))
                    .role(Role::MenuItem)
                    .aria_label(self.name(tab, cx));
                let icon_ink = if here { ink } else { theme.ink_3 };
                menu_line(row, true, false, theme)
                    .pr(px(2.))
                    .when(here, |row| {
                        row.bg(soft).text_color(ink).font_weight(ui::MEDIUM)
                    })
                    .child(
                        div()
                            .flex_none()
                            .text_color(icon_ink)
                            .child(ui::glyph(self.tab_glyph(tab, cx), ui::ICON)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(self.name(tab, cx)),
                    )
                    .child(close)
                    .child(probe("tab-actions-tab", ix))
                    .cursor_pointer()
                    .on_click(cx.listener(move |workspace, _, window, cx| {
                        workspace.strip_menu = None;
                        workspace.activate(ix, window, cx);
                        cx.notify();
                    }))
                    .into_any_element()
            })
            .collect();
        let on = active.and_then(|ix| Some((ix, *tabs.get(ix)?)));
        let rows = self.tab_commands(on, true);
        Some(crate::context_menu::menu_with_head(
            "tab-actions-menu",
            tr("Tab actions"),
            point(at.x, px(titlebar::MAIN_HEIGHT - 4.)),
            gpui::Anchor::TopRight,
            head,
            rows,
            theme,
            |workspace, _| workspace.strip_menu = None,
            cx,
        ))
    }

    /// A tab's kind as the design draws it: a note page, a note space, a
    /// PDF, or the new tab page's layers.
    fn tab_glyph(&self, tab: Tab, cx: &App) -> crate::editor::icons::Glyph {
        use crate::editor::icons::menu as icon;
        let layout = tab
            .note()
            .and_then(|note| self.library.read(cx).space(note).map(Space::layout));
        match layout {
            Some(Layout::Pages) => icon::NOTE,
            Some(Layout::Canvas) => icon::CANVAS,
            Some(Layout::Pdf) => icon::FILE,
            None => icon::LAYERS,
        }
    }

    fn tab(
        &self,
        ix: usize,
        tab: Tab,
        look: TabLook,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let name = self.name(tab, cx);
        // As wide as its icon, its whole name in semibold, as the open tab
        // sets it, and its `x`'s room, at most `TAB_WIDTH`: the hover fill
        // hugs the name a tab at rest shows, and a tab keeps its width
        // whether it is open, under the pointer or neither.
        let width = {
            let icon = match tab.note() {
                Some(_) => crate::ui::ICON + TAB_ICON_GAP,
                None => 0.,
            };
            let text = name_width(window, &name);
            (TAB_PAD_LEFT + icon + text + TAB_CLOSE_ROOM + TAB_PAD_RIGHT + 2.)
                .ceil()
                .clamp(TAB_MIN, TAB_WIDTH)
        };
        let id: SharedString = match tab {
            Tab::Note(note) => format!("tab-{note}").into(),
            Tab::New => "tab-new-page".into(),
        };
        let hovered = self.hovered_tab == Some((ix, tab)) && !self.dragging;
        let keyed = look == TabLook::Keyed;
        let (hover, ink) = (theme.hover, theme.ink);
        let behind = self.behind_dot(tab, ix, theme, cx);
        let has_dot = behind.is_some();
        // The `x` shows on the tab you're in and on hover, over the end of
        // the name. A PDF behind its file shows its dot there instead,
        // which gives way to the `x` on hover.
        let shows_close = hovered || (keyed && !has_dot);
        let close = shows_close.then(|| {
            crate::ui::icon_frame(
                div()
                    .id(SharedString::from(format!("{id}-close")))
                    .role(Role::Button)
                    .aria_label(trf!("Close {name}", name = name)),
                crate::ui::H_SM,
                crate::ui::Lit::Off,
                theme,
            )
            .absolute()
            .top(px((TAB_HEIGHT - crate::ui::H_SM) / 2.))
            .right(px(2.))
            // Ctrl+W closes the tab you're in, so only its `x` names it.
            .tooltip(crate::key_sheet::tooltip(
                tr("Close tab"),
                match keyed {
                    true => &[crate::key_sheet::Way::Bound(
                        crate::key_sheet::boxed::<CloseTab>,
                        crate::key_sheet::ANYWHERE,
                    )],
                    false => &[],
                },
            ))
            .child(crate::ui::glyph(
                crate::editor::icons::menu::CLOSE,
                crate::ui::ICON_SM,
            ))
            .child(probe("tab-close", ix))
            .on_click(cx.listener(move |workspace, _, window, cx| {
                cx.stop_propagation();
                workspace.close(ix, window, cx);
            }))
        });
        let dot = behind
            .filter(|_| !shows_close)
            .map(|dot| div().absolute().top(px(10.5)).right(px(10.5)).child(dot));
        // A new tab has no icon; a note's says its layout, in the accent's
        // ink on the tab you're in: a tab says its pane only in its
        // accessible name.
        let icon = tab.note().map(|_| {
            div()
                .flex_none()
                .when(keyed, |icon| icon.text_color(theme.accent_ink))
                .child(crate::ui::glyph(self.tab_glyph(tab, cx), crate::ui::ICON))
        });
        let label = self.label(tab, cx);
        // The accent line where a dragged tab would land, at this tab's left
        // edge. It floats, so it moves nothing.
        let line = (self.dropping == Some(Drop::Gap(ix))).then(|| {
            div()
                .absolute()
                .top(px(2.))
                .bottom(px(2.))
                .left(px(-(TAB_GAP + 2.) / 2.))
                .w(px(2.))
                .rounded(px(1.))
                .bg(theme.accent)
                .child(probe("tab-drop-line", 0))
        });
        // The open pill: the sheet in the light theme, the raised step in
        // the dark one, where the sheet is too close to the chrome.
        let fill = match theme.dark {
            true => theme.raised,
            false => theme.sheet,
        };
        let weak = cx.weak_entity();
        let drag = NoteDrag {
            tab,
            name: name.clone(),
            from_row: false,
        };
        div()
            .id(id)
            .role(Role::Tab)
            .cursor_pointer()
            .aria_label(label)
            .aria_selected(keyed)
            .relative()
            .flex()
            .flex_grow(0.)
            // The framework shrinks by this weight times the width, so a
            // tab gives up room in step with what it has past `TAB_KEEP`:
            // the wide ones reach it together and the short ones stay whole.
            .flex_shrink((width - TAB_KEEP).max(0.) / width)
            .flex_basis(px(width))
            .min_w(px(width.min(TAB_KEEP)))
            .h(px(TAB_HEIGHT))
            .pl(px(TAB_PAD_LEFT))
            .pr(px(TAB_PAD_RIGHT))
            .gap(px(TAB_ICON_GAP))
            .items_center()
            .rounded(px(TAB_CORNER))
            .border_1()
            .border_color(gpui::transparent_black())
            .text_size(px(crate::ui::TEXT))
            .text_color(match look {
                TabLook::Keyed | TabLook::Shown => theme.ink,
                TabLook::Plain => theme.ink_3,
            })
            .when(keyed, |tab| {
                tab.bg(fill)
                    .border_color(theme.line)
                    .shadow(theme.shadow(1))
                    .font_weight(crate::ui::SEMIBOLD)
            })
            .when(!keyed, |tab| {
                tab.hover(move |s| s.bg(hover).text_color(ink))
            })
            .children(icon)
            .child(
                // A name too long ends in "...", short of the `x`'s room,
                // which is kept whether the `x` shows or not, so a tab
                // keeps its width under the pointer.
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .mr(px(TAB_CLOSE_ROOM))
                    .child(name.clone())
                    .when(keyed, |name| name.child(probe("tab-name", 0)))
                    .when(look == TabLook::Shown, |name| {
                        name.child(probe("tab-shown", 0))
                    }),
            )
            .children(dot)
            .children(close)
            .children(line)
            .child(probe("tab", ix))
            .on_hover(cx.listener(move |workspace, hovered: &bool, _, cx| {
                let was = workspace.hovered_tab;
                match hovered {
                    true => workspace.hovered_tab = Some((ix, tab)),
                    false if was.is_some_and(|(at, _)| at == ix) => workspace.hovered_tab = None,
                    false => {}
                }
                if workspace.hovered_tab != was {
                    cx.notify();
                }
            }))
            .cursor_pointer()
            .on_click(
                cx.listener(move |workspace, event: &gpui::ClickEvent, window, cx| {
                    workspace.activate(ix, window, cx);
                    // A double-click names the note, as `F2` does.
                    if event.click_count() == 2 && tab.note().is_some() {
                        window.dispatch_action(crate::spaces::RenameNote.boxed_clone(), cx);
                    }
                }),
            )
            .on_mouse_up(
                MouseButton::Middle,
                cx.listener(move |workspace, _, window, cx| workspace.close(ix, window, cx)),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |workspace, event: &gpui::MouseDownEvent, _, cx| {
                    workspace.strip_menu = None;
                    workspace.menu = Some(Menu {
                        tab: ix,
                        on: tab,
                        at: event.position,
                    });
                    cx.notify();
                }),
            )
            .on_drag(drag, move |drag, _, _, cx| start_drag(&weak, drag, cx))
            // The left half lands before this tab, and the right half after.
            .on_drag_move(
                cx.listener(move |workspace, event: &DragMoveEvent<NoteDrag>, _, cx| {
                    let (bounds, at) = (event.bounds, event.event.position);
                    if bounds.contains(&at) {
                        let gap = match at.x < bounds.center().x {
                            true => ix,
                            false => ix + 1,
                        };
                        workspace.drag_over(Some(Drop::Gap(gap)), cx);
                    }
                }),
            )
            .into_any_element()
    }

    /// A tab's right-click menu: the tab commands, for that tab.
    fn menu_element(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.menu.as_ref()?;
        let ix = menu.tab;
        let tab = *self.tabs.tabs().get(ix)?;
        if tab != menu.on {
            return None;
        }
        let at = menu.at;
        let rows = self.tab_commands(Some((ix, tab)), false);
        Some(crate::context_menu::menu(
            "tab-menu",
            tr("Tab"),
            at,
            rows,
            theme,
            |workspace, _| workspace.menu = None,
            cx,
        ))
    }

    /// The content area while a tab shows: each pane as the shell drew it,
    /// the one with the keys with an accent line along its top while split
    /// and the toolbar floating over its top centre, the divider between
    /// them, and while a tab or a row is dragged the places it can land.
    /// While `studying`, Study's card lies over the note, so no toolbar.
    pub fn content(
        &mut self,
        panes: Vec<(Pane, AnyElement)>,
        trailing: Option<crate::editor::RibbonEnd>,
        studying: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = *cx.global::<Theme>();
        self.settle_drag(cx);
        self.track_keys(window, cx);
        self.time_switch(window, cx);
        self.keep_zooms(cx);
        let split = self.tabs.is_split();
        let keyed = self.tabs.keyed();
        let share = self.tabs.share();
        let ribbon = crate::theme::ribbon();
        let history = self.history_note();
        for (pane, shows) in self.panes() {
            let Some(note) = shows.note() else { continue };
            let mark = split.then_some((pane, pane == keyed));
            let in_history = history == Some(note);
            if let Some(editor) = self.editors.get(&note) {
                editor.update(cx, |editor, _| {
                    editor.pane_mark = mark;
                    editor.in_history = in_history;
                });
            }
            if let Some(view) = self.pdfs.get(&note) {
                view.update(cx, |view, _| {
                    view.pane_mark = mark;
                    view.in_history = in_history;
                });
            }
        }
        let mut bar = match ribbon {
            true => None,
            false => self
                .keyed_editor(cx)
                .map(|editor| editor_dock(editor, &theme, cx)),
        };
        let mut children: Vec<AnyElement> = Vec::new();
        for (pane, element) in panes {
            let element = match self.tabs.shows(pane).note() {
                Some(note) if Some(note) == history => self.history_frame(element, &theme, cx),
                _ => element,
            };
            let name = match self.tabs.shows(pane) {
                shows if split => match pane {
                    Pane::Left => trf!("Left pane, {shows}", shows = self.shows_name(shows, cx)),
                    Pane::Right => trf!("Right pane, {shows}", shows = self.shows_name(shows, cx)),
                },
                shows => trf!("Pane, {shows}", shows = self.shows_name(shows, cx)),
            };
            let lit = split && pane == keyed;
            let accent = lit.then(|| {
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .h(px(2.))
                    .bg(theme.accent)
                    .child(probe("pane-keyed", pane_ix(pane)))
            });
            // A version shown by History takes no edits, so no toolbar.
            let in_history = history.is_some() && self.tabs.shows(pane).note() == history;
            let toolbar = if pane == keyed && !in_history && !studying {
                bar.take()
            } else {
                None
            };
            // A pane with no note, so no zoom, still shows its icon.
            let corner = (split && self.tabs.shows(pane).note().is_none()).then(|| {
                let color = if pane == keyed {
                    theme.accent
                } else {
                    theme.muted
                };
                div()
                    .absolute()
                    .bottom(px(8.))
                    .right(px(16.))
                    .child(pane_icon(pane, color, CORNER_ICON))
            });
            let column = div()
                .id(("pane", pane_ix(pane)))
                .role(Role::Pane)
                .aria_label(name)
                .track_focus(&self.pane_keys[pane_ix(pane)])
                .relative()
                .flex()
                .flex_col()
                .min_w(px(if split { PANE_MIN } else { 0. }))
                .min_h_0()
                .h_full()
                .map(|column| match (split, pane) {
                    (true, Pane::Left) => column.flex_none().w(relative(share)),
                    _ => column.flex_1().min_w_0(),
                })
                .overflow_hidden()
                .child(div().flex().flex_1().min_h_0().min_w_0().child(element))
                .children(toolbar)
                .children(corner)
                .children(accent)
                // The divider's grab reaches into the right pane, drawn
                // over the pane's note so the note does not take the press.
                .children((split && pane == Pane::Right).then(|| {
                    self.divider_grab("pane-divider-beyond", cx)
                        .left_0()
                        .w(px(crate::ui::GRAB))
                }))
                .child(probe("pane", pane_ix(pane)))
                // A press anywhere in the pane gives it the keys, before the
                // note under the pointer hears it.
                .capture_any_mouse_down(cx.listener(move |workspace, _, window, cx| {
                    workspace.give_keys(pane, window, cx)
                }));
            children.push(column.into_any_element());
            if split && pane == Pane::Left {
                children.push(self.divider(&theme, cx));
            }
        }
        let overlay = self.dragging.then(|| self.drop_zones(&theme, cx));
        let ribbon = ribbon.then(|| self.ribbon(trailing, &theme, window, cx));
        let panes = div()
            .id("panes")
            .relative()
            .flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .children(children)
            .children(overlay)
            .on_drag_move(
                cx.listener(|workspace, event: &DragMoveEvent<DividerDrag>, _, cx| {
                    let bounds = event.bounds;
                    let width = f32::from(bounds.size.width).max(1.);
                    let at = f32::from(event.event.position.x - bounds.left()) / width;
                    let least = (PANE_MIN / width).min(0.5);
                    workspace.set_share(at.clamp(least, 1. - least), cx);
                }),
            );
        match ribbon {
            None => panes.into_any_element(),
            Some(ribbon) => div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .child(ribbon)
                .child(panes)
                .into_any_element(),
        }
    }

    /// The Ribbon, under the title bar across the content area: the modes
    /// with the keyed pane's undo and zoom, that row's tools, and its
    /// settings. It acts on the pane that holds the keys, and while that
    /// pane shows an earlier version only its first line shows, greyed.
    fn ribbon(
        &mut self,
        trailing: Option<crate::editor::RibbonEnd>,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let note = self.tabs.shows(self.tabs.keyed()).note();
        let in_history = note.is_some() && note == self.history_note();
        let editor = self.keyed_editor(cx);
        let pdf = note.and_then(|note| self.pdfs.get(&note).cloned());
        let corner: Option<(crate::editor::Corner, crate::editor::PanePress)> =
            match (&pdf, &editor) {
                (Some(view), _) => {
                    let corner = view.read(cx).corner();
                    let view = view.downgrade();
                    let press: crate::editor::PanePress =
                        std::rc::Rc::new(move |does, window, cx| {
                            if let Some(view) = view.upgrade() {
                                view.update(cx, |view, cx| view.press_pane(does, window, cx));
                            }
                        });
                    Some((corner, press))
                }
                (None, Some(editor)) => {
                    let corner = editor.read(cx).corner();
                    let editor = editor.downgrade();
                    let press: crate::editor::PanePress =
                        std::rc::Rc::new(move |does, window, cx| {
                            if let Some(editor) = editor.upgrade() {
                                editor.update(cx, |editor, cx| {
                                    window.focus(&editor.focus_handle(cx), cx);
                                    editor.press_pane(does, window, cx)
                                });
                            }
                        });
                    Some((corner, press))
                }
                (None, None) => None,
            };
        let target = crate::editor::RibbonTarget {
            editor: editor.clone(),
            corner,
            inert: in_history.then_some(tr("An earlier version takes no edits")),
        };
        let width = f32::from(self.content_width(window));
        let drawing = editor.as_ref().is_some_and(|e| e.read(cx).is_drawing());
        let modes = crate::editor::ribbon_modes(&target, width, trailing, theme, window, cx);
        let (tools, settings) = match (editor, in_history) {
            (Some(editor), false) => (
                crate::editor::ribbon_tools(&editor, width, theme, cx),
                editor.update(cx, |editor, cx| {
                    editor.settings_line(width, theme, window, cx)
                }),
            ),
            _ => (None, None),
        };
        // As in the design: one line, and while drawing a second with the
        // draw tools, their settings at its right end in a wide pane and on
        // a third line of their own in a narrower one.
        let paired = drawing && width >= crate::editor::RIBBON_DRAW_PAIRED;
        let (right, below) = match paired {
            true => (settings, None),
            false => (None, settings),
        };
        let mut strip = div().flex().flex_col().w_full().child(modes);
        if let Some(tools) = tools {
            strip = strip.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .pl(px(10.))
                    .pr(px(10.))
                    .border_b_1()
                    .border_color(theme.border)
                    .child(tools)
                    .children(right.map(|right| div().flex_none().min_w_0().child(right))),
            );
        }
        strip = strip.children(below);
        div()
            .id("ribbon")
            .relative()
            .flex()
            .flex_col()
            .flex_none()
            .bg(theme.background)
            .child(strip)
            .child(probe("ribbon", 0))
            .into_any_element()
    }

    /// The line between the panes, which drags to set their widths, and
    /// whose double-click, or `Home`, puts them back to half and half.
    /// The 1 px hairline between split panes. Its grab is invisible and
    /// reaches a few pixels to each side: over it, and while it drags,
    /// only the pointer changes. The grab's right half lies in the right
    /// pane (see `divider_grab`).
    fn divider(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        keys::tab_stop(
            div().id("pane-divider"),
            Role::Splitter,
            tr("Pane widths (Left and Right, Home for half and half)"),
            theme,
        )
        .track_focus(&self.divider_keys)
        .relative()
        .flex_none()
        .w(px(DIVIDER))
        .h_full()
        .bg(theme.border)
        .cursor_col_resize()
        .child(
            self.divider_grab("pane-divider-grab", cx)
                .right_0()
                .w(px(crate::ui::GRAB + DIVIDER)),
        )
        .child(probe("pane-divider", 0))
        .on_drag(DividerDrag, |_, _, _, cx| cx.new(|_| Ghost(None)))
        .on_click(cx.listener(|workspace, event: &gpui::ClickEvent, _, cx| {
            if event.click_count() == 2 {
                workspace.set_share(state::SHARE_HALF, cx);
            }
        }))
        .on_key_down(cx.listener(|workspace, event: &KeyDownEvent, _, cx| {
            let share = workspace.tabs.share();
            let to = match event.keystroke.key.as_str() {
                "left" => share - DIVIDER_STEP,
                "right" => share + DIVIDER_STEP,
                "home" => state::SHARE_HALF,
                _ => return,
            };
            cx.stop_propagation();
            workspace.set_share(to, cx);
        }))
        .into_any_element()
    }

    /// An invisible part of the divider's grab: it drags and double-clicks
    /// as the divider does, and takes the press from what lies under it.
    fn divider_grab(
        &mut self,
        id: &'static str,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        div()
            .id(id)
            .absolute()
            .top_0()
            .bottom_0()
            .occlude()
            .cursor_col_resize()
            .on_drag(DividerDrag, |_, _, _, cx| cx.new(|_| Ghost(None)))
            .on_click(cx.listener(|workspace, event: &gpui::ClickEvent, _, cx| {
                if event.click_count() == 2 {
                    workspace.set_share(state::SHARE_HALF, cx);
                }
            }))
    }

    /// Over the panes while a tab or a row is dragged: **Open here** and
    /// **Open beside**, the right 2/5 of the page, or while split **Show
    /// here** on each pane. On Home, with nothing to open beside, **Open
    /// here** alone. The place under the pointer is lit.
    fn drop_zones(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let split = self.tabs.is_split();
        let share = self.tabs.share();
        let home = self.tabs.tabs().is_empty();
        let zones: Vec<(Drop, &'static str, &'static str, f32)> = match split {
            false if home => vec![(Drop::Here, "drop-here", tr("Open here"), 1.)],
            false => vec![
                (Drop::Here, "drop-here", tr("Open here"), 1. - BESIDE_SHARE),
                (Drop::Beside, "drop-beside", tr("Open beside"), BESIDE_SHARE),
            ],
            true => vec![
                (Drop::Pane(Pane::Left), "drop-left", tr("Show here"), share),
                (
                    Drop::Pane(Pane::Right),
                    "drop-right",
                    tr("Show here"),
                    1. - share,
                ),
            ],
        };
        let lit = self.dropping;
        let zone = |(at, id, label, part): (Drop, &'static str, &'static str, f32),
                    theme: &Theme| {
            let on = lit == Some(at);
            keys::tab_stop(div().id(id), Role::Group, label, theme)
                .relative()
                .flex()
                .flex_none()
                .w(relative(part))
                .h_full()
                .p(px(10.))
                .child(
                    div()
                        .flex()
                        .size_full()
                        .items_center()
                        .justify_center()
                        .rounded(px(10.))
                        .border_2()
                        .border_dashed()
                        .border_color(if on { theme.accent } else { theme.border })
                        .when(on, |zone| zone.bg(theme.accent_soft))
                        .text_size(px(13.))
                        .text_color(if on { theme.accent } else { theme.muted })
                        .child(label),
                )
                .child(probe(id, 0))
                .when(on, |zone| zone.child(probe("drop-lit", 0)))
        };
        let children: Vec<AnyElement> = zones
            .into_iter()
            .map(|z| zone(z, theme).into_any_element())
            .collect();
        div()
            .id("drop-zones")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .flex()
            .bg(theme.background.opacity(0.55))
            .children(children)
            .on_drag_move(
                cx.listener(move |workspace, event: &DragMoveEvent<NoteDrag>, _, cx| {
                    let (bounds, at) = (event.bounds, event.event.position);
                    if !bounds.contains(&at) {
                        if !matches!(workspace.dropping, Some(Drop::Gap(_)) | None) {
                            workspace.drag_over(None, cx);
                        }
                        return;
                    }
                    let along =
                        f32::from(at.x - bounds.left()) / f32::from(bounds.size.width).max(1.);
                    let drop = match split {
                        false if !home && along >= 1. - BESIDE_SHARE => Drop::Beside,
                        false => Drop::Here,
                        true if along < share => Drop::Pane(Pane::Left),
                        true => Drop::Pane(Pane::Right),
                    };
                    workspace.drag_over(Some(drop), cx);
                }),
            )
            .on_drop(cx.listener(
                |workspace, drag: &NoteDrag, window, cx| match workspace.dropping {
                    Some(at) if !matches!(at, Drop::Gap(_)) => {
                        workspace.drop_at(drag, at, window, cx)
                    }
                    _ => {
                        workspace.dragging = false;
                        cx.notify();
                    }
                },
            ))
            .into_any_element()
    }

    /// The right pane while there is no other tab: your recent notes to
    /// pick from, and **New note page**. A pick opens in this pane.
    pub fn recent_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = *cx.global::<Theme>();
        let hover = theme.hover;
        let library = self.library.read(cx);
        let shown: HashSet<SpaceId> = self.tabs.notes().collect();
        let filter = NoteFilter {
            sort: NoteSort::LastOpened,
            ..NoteFilter::default()
        };
        let recent: Vec<(SpaceId, SharedString, Layout)> = library
            .notes(&filter)
            .into_iter()
            .filter(|space| !shown.contains(&space.id()))
            .take(RECENT_COUNT)
            .map(|space| (space.id(), display_title(space), space.layout()))
            .collect();
        let rows: Vec<AnyElement> = recent
            .into_iter()
            .enumerate()
            .map(|(k, (id, title, layout))| {
                keys::tab_stop(
                    div().id(("recent-note", k)),
                    Role::ListItem,
                    trf!(
                        "{title}, {kind}",
                        title = title,
                        kind = crate::spaces::layout_label(layout)
                    ),
                    &theme,
                )
                .relative()
                .flex()
                .items_center()
                .gap(px(10.))
                .w(px(280.))
                .h(px(ui::H + 4.))
                .px(px(10.))
                .rounded(px(ui::R2))
                .text_size(px(ui::TEXT))
                .text_color(theme.ink)
                .hover(move |s| s.bg(hover))
                .child(
                    div()
                        .flex_none()
                        .text_color(theme.ink_3)
                        .child(ui::glyph(layout_icon(layout), ui::ICON)),
                )
                .child(div().flex_1().min_w_0().truncate().child(title))
                .child(probe("recent-note", k))
                .cursor_pointer()
                .on_click(cx.listener(move |workspace, _, window, cx| {
                    workspace.open_in_recent(id, window, cx)
                }))
                .into_any_element()
            })
            .collect();
        let empty = rows.is_empty().then(|| {
            div()
                .text_size(px(ui::TEXT))
                .text_color(theme.ink_3)
                .child(tr("No other notes yet."))
        });
        let new_page = keys::tab_stop(
            div().id("recent-new"),
            Role::Button,
            tr("New note page"),
            &theme,
        )
        .w(px(280.))
        .mt(px(6.))
        .map(|button| ui::button_frame(button, ui::Kind::Default, ui::Size::Medium, true, &theme))
        .child(tr("New note page"))
        .child(probe("recent-new", 0))
        .cursor_pointer()
        .on_click(cx.listener(|workspace, _, _, cx| {
            workspace.tabs.give_keys(Pane::Right);
            let now = Clock::now(cx);
            workspace.library.update(cx, |library, cx| {
                library.new_note(Layout::Pages, now);
                cx.notify();
            });
        }));
        div()
            .id("recent-notes")
            .role(Role::List)
            .aria_label(tr("Recent notes"))
            .track_focus(&self.recent_keys)
            .key_context(keys::ITEMS)
            .flex()
            .flex_col()
            .flex_1()
            .items_center()
            .justify_center()
            .gap(px(2.))
            .bg(theme.sheet)
            .child(
                div()
                    .relative()
                    .w(px(280.))
                    .pb(px(6.))
                    .px(px(10.))
                    .text_size(px(ui::TEXT_SM))
                    .font_weight(ui::SEMIBOLD)
                    .text_color(theme.ink_3)
                    .child(tr("Recent notes"))
                    .child(probe("recent-notes", 0)),
            )
            .children(rows)
            .children(empty)
            .child(new_page)
            .into_any_element()
    }

    /// A pick from the recent notes, which opens in their pane.
    fn open_in_recent(&mut self, note: SpaceId, window: &mut Window, cx: &mut Context<Self>) {
        if !self.tabs.is_split() {
            return;
        }
        if self.tab_for(note, cx).is_none() {
            return;
        }
        self.tabs.drop_on(Pane::Right, Tab::Note(note));
        self.show_active(window, cx);
        self.focus_keyed_soon(window, cx);
    }

    /// The new tab page: the mark, "New tab", then three plain rows, Open
    /// to find a note by name or browse for a file, a new note space and a
    /// new note page, each with its icon and its name. Open shows its keys
    /// as key caps; the two others have no keys of their own.
    pub fn new_tab_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        self.start_page("new-tab-content", tr("New tab"), cx)
    }

    /// Home, which shows while no tab is open: the new tab page under its
    /// own name. It has an id of its own, so a screen reader says the name
    /// as the last tab closes and Home takes the keys.
    pub fn home_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        self.start_page("home-content", tr("Home"), cx)
    }

    fn start_page(
        &mut self,
        id: &'static str,
        title: &'static str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use crate::editor::icons::menu as icon;
        use crate::key_sheet::{ANYWHERE, boxed, first_keys};
        let theme = *cx.global::<Theme>();
        let (hover, lit) = (theme.hover, theme.accent_ink);
        let open_keys = first_keys(boxed::<ToggleSearch>, ANYWHERE, cx);
        let row = |id: &'static str,
                   label: &'static str,
                   glyph: crate::editor::icons::Glyph,
                   hint: Option<SharedString>| {
            keys::tab_stop(div().id(id), Role::Button, label, &theme)
                .group(id)
                .relative()
                .flex()
                .items_center()
                .gap(px(12.))
                .h(px(40.))
                .pl(px(12.))
                .pr(px(10.))
                .rounded(px(ui::R3))
                .text_size(px(ui::TEXT_MD))
                .font_weight(ui::MEDIUM)
                .text_color(theme.ink)
                .hover(move |s| s.bg(hover))
                .cursor_pointer()
                .child(
                    div()
                        .flex_none()
                        .text_color(theme.ink_3)
                        .group_hover(id, move |s| s.text_color(lit))
                        .child(ui::glyph(glyph, ui::ICON)),
                )
                .child(div().flex_1().min_w_0().truncate().child(label))
                .children(hint.map(|hint| ui::key_cap(hint, &theme)))
                .child(probe(id, 0))
        };
        let create = |layout: Layout| {
            move |workspace: &mut Workspace,
                  _: &gpui::ClickEvent,
                  _: &mut Window,
                  cx: &mut Context<Workspace>| {
                let now = Clock::now(cx);
                workspace.library.update(cx, |library, cx| {
                    library.new_note(layout, now);
                    cx.notify();
                });
            }
        };
        let actions = div()
            .w(px(320.))
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(
                row("new-tab-open", tr("Open"), icon::SEARCH, open_keys).on_click(
                    |_, window, cx| window.dispatch_action(ToggleSearch.boxed_clone(), cx),
                ),
            )
            .child(
                row("new-tab-space", tr("New note space"), icon::CANVAS, None)
                    .on_click(cx.listener(create(Layout::Canvas))),
            )
            .child(
                row("new-tab-page", tr("New note page"), icon::NOTE, None)
                    .on_click(cx.listener(create(Layout::Pages))),
            );
        div()
            .id(id)
            .relative()
            .size_full()
            .role(Role::Group)
            .aria_label(title)
            .track_focus(&self.new_tab_keys)
            .key_context(keys::ITEMS)
            .flex()
            .flex_col()
            .flex_1()
            .items_center()
            .justify_center()
            .gap(px(6.))
            .pb(px(60.))
            .bg(theme.sheet)
            .child(orbit_mark(42.))
            .child(
                div()
                    .mt(px(12.))
                    .mb(px(14.))
                    .font_family(ui::display_face())
                    .font_weight(ui::SEMIBOLD)
                    .text_size(px(20.))
                    .text_color(theme.ink)
                    .child(title),
            )
            .child(actions)
            .child(probe(id, 0))
            .into_any_element()
    }
}

/// How wide `name` is at a tab's size in semibold.
fn name_width(window: &Window, name: &str) -> f32 {
    // The window's root face, which the strip inherits.
    let font = gpui::Font {
        fallbacks: crate::i18n::font_fallbacks(),
        weight: crate::ui::SEMIBOLD,
        ..gpui::font(crate::ui::text_face())
    };
    let run = gpui::TextRun {
        len: name.len(),
        font,
        color: gpui::black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line =
        window
            .text_system()
            .shape_line(name.to_owned().into(), px(crate::ui::TEXT), &[run], None);
    f32::from(line.width)
}

/// A note's icon by its layout, as its tab shows it.
fn layout_icon(layout: Layout) -> crate::editor::icons::Glyph {
    use crate::editor::icons::menu as icon;
    match layout {
        Layout::Pages => icon::NOTE,
        Layout::Canvas => icon::CANVAS,
        Layout::Pdf => icon::FILE,
    }
}

pub fn orbit_mark(side: f32) -> AnyElement {
    canvas(
        |_, _, _| (),
        move |bounds: Bounds<Pixels>, _, window, cx| {
            crate::float::paint_app_mark(bounds, cx.global::<Theme>(), window);
        },
    )
    .size(px(side))
    .into_any_element()
}

/// The width of the pane icon in a pane's corner.
pub const CORNER_ICON: f32 = 12.;

/// The pane icon: a rounded outline `width` wide with the half of its
/// pane filled, the left half for the left pane and the right half for
/// the right one. It stands before a tab's name while split, and in each
/// pane's corner before its zoom.
pub fn pane_icon(pane: Pane, color: gpui::Hsla, width: f32) -> gpui::Div {
    div().relative().flex_none().size(px(width)).child(
        canvas(
            |_, _, _| (),
            move |bounds: Bounds<Pixels>, _, window, _| {
                paint_pane_icon(bounds, pane, color, width, window)
            },
        )
        .absolute()
        .size_full(),
    )
}

/// Paints the pane icon centred in `bounds`, its edges on whole device
/// pixels so it stays crisp at 100%, 125%, and 150%.
pub fn paint_pane_icon(
    bounds: Bounds<Pixels>,
    pane: Pane,
    color: gpui::Hsla,
    width: f32,
    window: &mut Window,
) {
    let scale = window.scale_factor();
    let snap = |v: f32| (v * scale).round() / scale;
    let (w, h) = (snap(width), snap(width * 0.8));
    let c = bounds.center();
    let (left, top) = (snap(f32::from(c.x) - w / 2.), snap(f32::from(c.y) - h / 2.));
    let line = snap(1.).max(1. / scale);
    let radius = px(snap(width * 0.2));
    let outline = Bounds::new(point(px(left), px(top)), gpui::size(px(w), px(h)));
    window.paint_quad(gpui::quad(
        outline,
        radius,
        gpui::transparent_black(),
        px(line),
        color,
        gpui::BorderStyle::Solid,
    ));
    let half = snap(w / 2.);
    let (x, fill_w, corners) = match pane {
        Pane::Left => (
            left,
            half,
            gpui::Corners {
                top_left: radius,
                bottom_left: radius,
                ..Default::default()
            },
        ),
        Pane::Right => (
            left + half,
            w - half,
            gpui::Corners {
                top_right: radius,
                bottom_right: radius,
                ..Default::default()
            },
        ),
    };
    let filled = Bounds::new(point(px(x), px(top)), gpui::size(px(fill_w), px(h)));
    window.paint_quad(gpui::fill(filled, color).corner_radii(corners));
}
