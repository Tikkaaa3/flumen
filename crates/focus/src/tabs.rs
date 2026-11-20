//! The tabs in the title bar, the side pane, and the new tab page.
//!
//! `Workspace` owns `Tabs`, the editor of every open note, whether the notes
//! bar is open, and the file that brings them back on the next start. The
//! library's open Space is the main pane's note: a tab's click opens its
//! note there, and a note opened anywhere else (the notes bar, the search, a
//! link) gets a tab, or shows the one it has. Each open note keeps its
//! editor while its tab is open, so going back to a tab lays nothing out
//! again. A scratch note left empty is removed as its tab closes and as the
//! app quits.

mod state;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use focus_model::{Layout, Page, Review, Space, SpaceId};
use focus_store::Writer;
use gpui::{
    Action, AnyElement, App, Bounds, Context, DragMoveEvent, Entity, FocusHandle, Focusable,
    KeyBinding, KeyDownEvent, MouseButton, Pixels, Point, Role, ScrollHandle, SharedString, Task,
    Window, WindowControlArea, actions, anchored, canvas, deferred, div, point, prelude::*, px,
};

pub use state::{Place, Tab, Tabs};

use crate::clock::Clock;
use crate::editor::{DocumentEditor, MoveCapture, editor_toolbar};
use crate::keys;
use crate::loads::{self, LoadQueue};
use crate::pdf::PdfView;

use crate::platform::{CAPTION_FONT, GLYPH_ADD, GLYPH_CLOSE};
use crate::replay::probe;
use crate::report::{FocusReport, Report, SessionSnapshot, TabsSnapshot};
use crate::search::ToggleSearch;
use crate::session::blocked_message;
use crate::shell::AppLibrary;
use crate::spaces::{NoteItem, NoteMenu, display_title};
use crate::theme::Theme;
use crate::titlebar;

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

/// A tab's widest and narrowest. Tabs that don't fit shrink to the
/// narrowest, then the strip scrolls.
const TAB_MAX: f32 = 200.;
const TAB_MIN: f32 = 88.;
/// How far a tab's curved sides reach past its box, into its neighbours.
const FLARE: f32 = 10.;
/// The main pane keeps at least this much beside the side pane.
const MAIN_MIN: f32 = 320.;
/// How far an arrow key moves the divider.
const DIVIDER_STEP: f32 = 24.;
/// How long the tabs wait to be written after a change, so a divider drag
/// writes once.
const SAVE_DELAY: Duration = Duration::from_millis(400);
const FILE: &str = "tabs.json";
/// The key in the tabs file that says whether the notes bar was open.
const NOTES_BAR: &str = "notes_bar";

pub fn bind_keys(cx: &mut App) {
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

/// Which pane holds the keys, or last did.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pane {
    Main,
    Side,
}

/// What the content area shows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum View {
    /// A page of the rail, with the tabs still in place and the side pane
    /// hidden.
    Page(Page),
    /// The active tab's note.
    Note(SpaceId),
    /// The active tab's new tab page.
    NewTab,
}

/// A tab on its way to another place in the strip.
struct TabDrag {
    from: usize,
    name: SharedString,
}

/// The divider between the panes, while it is dragged.
struct DividerDrag;

struct Ghost(Option<SharedString>);

impl Render for Ghost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.global::<Theme>();
        match &self.0 {
            Some(name) => div()
                .px(px(10.))
                .py(px(4.))
                .rounded(px(6.))
                .border_1()
                .border_color(theme.border)
                .bg(theme.surface)
                .text_color(theme.text)
                .text_size(px(12.))
                .child(name.clone()),
            None => div(),
        }
    }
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
    /// The panes of the PDF notes open in a tab or to the side.
    pdfs: HashMap<SpaceId, Entity<PdfView>>,
    loading: HashSet<SpaceId>,
    failed: HashMap<SpaceId, String>,
    /// What an editor's capture menu hands on; no editor shows one in 2.0.
    moves: Entity<LoadQueue<MoveCapture>>,
    /// Whether the notes bar shows beside the content.
    bar_open: bool,
    keyed: Pane,
    menu: Option<Menu>,
    strip_scroll: ScrollHandle,
    new_tab_keys: FocusHandle,
    divider_keys: FocusHandle,
    side_keys: FocusHandle,
    /// When a tab switch asked for the frame that draws the other note,
    /// for `--report-latency`.
    switched_at: Option<Instant>,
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
        let session_tabs = sync_session_tabs(&mut tabs, library.read(cx));
        let restricted = tabs.is_hiding();
        let bar_open = saved
            .as_ref()
            .and_then(|value| value.get(NOTES_BAR))
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(true);
        // With no tabs to bring back and no note left open, the app opens on
        // a new scratch note with the caret in it, so typing at once lands
        // in a note.
        let had_open = {
            let lib = library.read(cx);
            lib.ui()
                .open_space()
                .is_some_and(|id| lib.space(id).is_some_and(Space::is_active))
        };
        if tabs.notes().next().is_none() && !had_open && !restricted {
            let now = Clock::now(cx);
            library.update(cx, |library, _| library.create_scratch(now));
        }
        let lib = library.read(cx);
        let live = |id: SpaceId| lib.space(id).is_some_and(Space::is_active);
        let ui = *lib.ui();
        let brought_back = session_tabs == SessionTabs::BroughtBack;
        let mut reopen = None;
        if ui.page() == Page::Spaces {
            match ui.open_space().filter(|id| live(*id) && !brought_back) {
                Some(id) => {
                    if tabs.place(id) == Some(Place::Side) {
                        tabs.close_side();
                    }
                    tabs.open(id);
                }
                // The active tab's note shows, or the new tab page.
                None => reopen = tabs.active().note(),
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
            bar_open,
            keyed: Pane::Main,
            menu: None,
            strip_scroll: ScrollHandle::new(),
            new_tab_keys: cx.focus_handle(),
            divider_keys: cx.focus_handle().tab_stop(true),
            side_keys: cx.focus_handle(),
            switched_at: None,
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
        workspace.ensure_side(window, cx);
        workspace.save(cx);
        if session_tabs != SessionTabs::Unchanged {
            workspace.write();
        }
        workspace
    }

    /// What the content area shows. The tabs with no note open are the new
    /// tab page.
    pub fn view(&self, cx: &App) -> View {
        let ui = self.library.read(cx).ui();
        match (ui.page(), ui.open_space()) {
            (Page::Spaces, Some(id)) => View::Note(id),
            (Page::Spaces, None) => View::NewTab,
            (page, _) => View::Page(page),
        }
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

    /// The editor of `note`, once its document is in memory.
    pub fn editor(&self, note: SpaceId) -> Option<Entity<DocumentEditor>> {
        self.editors.get(&note).cloned()
    }

    /// The pane of a PDF note, once it is open.
    pub fn pdf_view(&self, note: SpaceId) -> Option<Entity<PdfView>> {
        self.pdfs.get(&note).cloned()
    }

    /// The PDF pane that holds the keys, or last did, while the tabs show.
    pub fn keyed_pdf(&self, cx: &App) -> Option<Entity<PdfView>> {
        let main = match self.view(cx) {
            View::Note(id) => self.pdf_view(id),
            View::NewTab | View::Page(_) => None,
        };
        let side = self.tabs.side().and_then(|id| self.pdf_view(id));
        match self.keyed {
            Pane::Side => side.or(main),
            Pane::Main => main.or(side),
        }
    }

    pub fn load_failure(&self, note: SpaceId) -> Option<&str> {
        self.failed.get(&note).map(String::as_str)
    }

    pub fn new_tab_keys(&self) -> FocusHandle {
        self.new_tab_keys.clone()
    }

    /// The editor of the pane that holds the keys, or last did, while the
    /// tabs show: what the toolbar and a replay's editor steps act on.
    pub fn keyed_editor(&self, cx: &App) -> Option<Entity<DocumentEditor>> {
        let main = match self.view(cx) {
            View::Note(id) => self.editor(id),
            View::NewTab => None,
            View::Page(_) => return None,
        };
        let side = self.tabs.side().and_then(|id| self.editor(id));
        match self.keyed {
            Pane::Side => side.or(main),
            Pane::Main => main.or(side),
        }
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
            self.failed.remove(&note);
            self.editors.insert(note, editor.clone());
            return Some(editor);
        }
        if library.needs_document(note) && self.loading.insert(note) {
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
        None
    }

    /// A PDF note's pane, and the editor of its marks once its document is
    /// in memory.
    fn ensure_pdf(&mut self, note: SpaceId, window: &mut Window, cx: &mut Context<Self>) {
        let library = self.library.read(cx);
        if library.space(note).is_none_or(|space| !space.is_active()) {
            return;
        }
        let loaded = library.document(note).is_some();
        let needs = library.needs_document(note);
        let view = match self.pdfs.get(&note) {
            Some(view) => view.clone(),
            None => {
                let library = self.library.clone();
                let view = cx.new(|cx| PdfView::new(library, note, window, cx));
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
        if needs && self.loading.insert(note) {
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
    }

    fn ensure_side(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(side) = self.tabs.side() {
            self.ensure(side, window, cx);
        }
    }

    /// Follows the library: a note opened anywhere gets its tab, a note to
    /// the side stays there, and a note gone to the Trash leaves.
    fn follow(&mut self, library: Entity<AppLibrary>, window: &mut Window, cx: &mut Context<Self>) {
        let lib = library.read(cx);
        let ui = *lib.ui();
        let live = |id: SpaceId| lib.space(id).is_some_and(|space| space.is_active());
        let dropped = self.tabs.retain(live);
        let mut changed = dropped;
        let session_tabs = sync_session_tabs(&mut self.tabs, lib);
        if session_tabs != SessionTabs::Unchanged {
            self.session_tabs_changed(window, cx);
            return;
        }
        match (ui.page(), ui.open_space()) {
            (Page::Spaces, Some(id)) => {
                if self.tabs.place(id) == Some(Place::Side) {
                    // Opened again where it already is: the main pane keeps
                    // its note, and the side pane takes the keys.
                    self.keyed = Pane::Side;
                    cx.defer_in(window, |workspace, window, cx| {
                        workspace.show_active(window, cx);
                        workspace.focus_side(window, cx);
                    });
                } else if self.tabs.active() != Tab::Note(id) {
                    self.tabs.open(id);
                    self.keyed = Pane::Main;
                    self.switched_at = Some(Instant::now());
                    changed = true;
                }
            }
            // The open note left, as one moved to the Trash does: the tab
            // that took its place shows, or the new tab page.
            (Page::Spaces, None) if self.tabs.active().note().is_some() => {
                cx.defer_in(window, |workspace, window, cx| {
                    if workspace.view(cx) == View::NewTab {
                        workspace.show_active(window, cx);
                    }
                });
            }
            _ => {}
        }
        self.drop_closed(cx);
        let open: HashSet<SpaceId> = self.tabs.notes().collect();
        self.failed.retain(|id, _| open.contains(id));
        self.ensure_side(window, cx);
        // The side pane had the keys while its note loaded.
        if self.side_keys.is_focused(window)
            && let Some(editor) = self.tabs.side().and_then(|id| self.editor(id))
        {
            window.focus(&editor.read(cx).focus_handle(cx), cx);
        }
        if changed {
            self.changed(cx);
        }
        cx.notify();
    }

    /// A session hid the tabs or brought them back. They are written at
    /// once, so a crash a moment later still finds the earlier tabs. The
    /// active tab shows unless the Focus or Tasks page is in front of the
    /// tabs.
    fn session_tabs_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        self.keyed = Pane::Main;
        self.write();
        self.drop_closed(cx);
        self.ensure_side(window, cx);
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

    /// Shows the active tab in the content area: its note through the
    /// library, or the new tab page.
    fn show_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        self.switched_at = Some(Instant::now());
        self.strip_scroll.scroll_to_item(self.tabs.active_index());
        match self.tabs.active() {
            Tab::Note(id) => {
                self.keyed = Pane::Main;
                let now = Clock::now(cx);
                self.library.update(cx, |library, cx| {
                    library.open_space(id, now);
                    cx.notify();
                });
            }
            Tab::New => {
                self.library.update(cx, |library, cx| {
                    library.close_space();
                    cx.notify();
                });
                window.focus(&self.new_tab_keys, cx);
            }
        }
        self.changed(cx);
    }

    /// Shows the active tab again, as a click on it does, from the Focus or
    /// Tasks page.
    pub fn back_to_tabs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_active(window, cx);
    }

    /// The rail chose a page, which takes the content area from the tabs.
    pub fn page_chosen(&mut self, cx: &mut Context<Self>) {
        self.menu = None;
        self.changed(cx);
    }

    pub fn activate(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.tabs.activate(ix);
        self.show_active(window, cx);
    }

    pub fn close(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let active = ix == self.tabs.active_index();
        let note = self.tabs.tabs().get(ix).and_then(|tab| tab.note());
        self.tabs.close(ix);
        if active && self.tabs_shown(cx) {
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

    /// Removes `note` when it is a scratch note left empty, so the Scratch
    /// button leaves no empty notes behind.
    fn discard_if_empty(&mut self, note: SpaceId, cx: &mut Context<Self>) {
        if self.tabs.place(note).is_some() || self.storing_images(note, cx) {
            return;
        }
        self.library.update(cx, |library, cx| {
            if library.discard_empty_scratch(note) {
                cx.notify();
            }
        });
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

    /// `Ctrl+W`: closes the side pane while it holds the keys, else the
    /// active tab.
    pub fn close_keyed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.side().is_some() && self.side_has_keys(window, cx) {
            self.close_side(window, cx);
        } else {
            self.close(self.tabs.active_index(), window, cx);
        }
    }

    pub fn cycle(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.tabs.cycle(back);
        self.show_active(window, cx);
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

    pub fn new_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.tabs.new_tab();
        self.show_active(window, cx);
    }

    /// Moves the active tab one place left or right, as a drag would.
    pub fn move_active(&mut self, right: bool, cx: &mut Context<Self>) {
        let from = self.tabs.active_index();
        let to = match right {
            true => from + 1,
            false => from.wrapping_sub(1),
        };
        self.move_tab(from, to, cx);
    }

    fn move_tab(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        self.tabs.move_tab(from, to);
        self.strip_scroll.scroll_to_item(self.tabs.active_index());
        self.changed(cx);
    }

    /// The split button and `Ctrl+\`.
    pub fn split(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let was = self.tabs.side();
        self.tabs.split();
        match self.tabs.side() {
            Some(_) if was.is_none() => {
                self.show_active(window, cx);
                self.ensure_side(window, cx);
                self.focus_side_soon(window, cx);
            }
            _ => {
                self.keyed = Pane::Main;
                self.changed(cx);
                self.focus_main(window, cx);
            }
        }
    }

    /// **Open to the side** from a tab's or a note's menu. The tabs show,
    /// as the side pane only shows beside them.
    pub fn open_to_side(&mut self, note: SpaceId, window: &mut Window, cx: &mut Context<Self>) {
        let allowed = self.library.update(cx, |library, cx| {
            cx.notify();
            library.ask_to_open(note)
        });
        if !allowed {
            return;
        }
        self.tabs.open_to_side(note);
        self.show_active(window, cx);
        self.ensure_side(window, cx);
        self.focus_side_soon(window, cx);
    }

    pub fn swap(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.tabs.swap();
        self.ensure_side(window, cx);
        self.show_active(window, cx);
    }

    pub fn close_side(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.tabs.close_side();
        self.menu = None;
        self.keyed = Pane::Main;
        self.changed(cx);
        self.focus_main(window, cx);
    }

    /// `F6`: the keys go to the other pane's note.
    pub fn other_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.side().is_none() || !self.tabs_shown(cx) {
            return;
        }
        if self.side_has_keys(window, cx) {
            self.focus_main(window, cx);
        } else {
            self.focus_side(window, cx);
        }
    }

    fn side_has_keys(&self, window: &Window, cx: &App) -> bool {
        self.side_keys.contains_focused(window, cx)
    }

    fn focus_side(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.keyed = Pane::Side;
        let target = match self.tabs.side().and_then(|id| self.editor(id)) {
            Some(editor) => editor.read(cx).focus_handle(cx),
            None => self.side_keys.clone(),
        };
        window.focus(&target, cx);
        cx.notify();
    }

    /// Gives the side pane the keys once the library's observers have run,
    /// so the main pane, which takes them as its note shows, can't take
    /// them back.
    fn focus_side_soon(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.keyed = Pane::Side;
        cx.defer_in(window, |workspace, window, cx| {
            workspace.focus_side(window, cx)
        });
    }

    fn focus_main(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.keyed = Pane::Main;
        match self.view(cx) {
            View::Note(id) => {
                if let Some(editor) = self.editor(id) {
                    window.focus(&editor.read(cx).focus_handle(cx), cx);
                }
            }
            View::NewTab => window.focus(&self.new_tab_keys, cx),
            View::Page(_) => {}
        }
        cx.notify();
    }

    /// Whether the content area shows a tab: a note or the new tab page.
    fn tabs_shown(&self, cx: &App) -> bool {
        !matches!(self.view(cx), View::Page(_))
    }

    /// Drops the editors of notes no longer in a tab or the side pane. One
    /// that is still storing images stays until a later change, because the
    /// images land through it; reopening its note meanwhile reuses it, so a
    /// note never has two editors.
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
                editor.keep_label(cx);
                editor.save_view(cx);
            });
            false
        });
    }

    pub fn set_side_width(&mut self, width: f32, cx: &mut Context<Self>) {
        self.tabs.set_side_width(width);
        self.changed(cx);
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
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

    /// Writes the tabs now when they changed: the next file is written
    /// whole beside the old one and then takes its name, so a crash leaves
    /// one or the other.
    pub fn write(&mut self) {
        self.save = None;
        let mut value = self.tabs.to_json();
        value[NOTES_BAR] = self.bar_open.into();
        let text = value.to_string();
        if text == self.written {
            return;
        }
        let next = self.file.with_extension("json.next");
        let wrote = std::fs::write(&next, &text).and_then(|_| std::fs::rename(&next, &self.file));
        match wrote {
            Ok(()) => self.written = text,
            Err(error) => eprintln!("focus: the tabs were not saved: {error}"),
        }
    }

    /// Before the window closes or the app quits: every open note keeps
    /// where its canvas is viewed, and the tabs are written.
    pub fn before_quit(&mut self, cx: &mut Context<Self>) {
        for editor in self.editors.values() {
            editor.update(cx, |editor, cx| {
                editor.keep_label(cx);
                editor.save_view(cx);
            });
        }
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

    /// Keeps which pane holds the keys, which the toolbar follows.
    fn track_keys(&mut self, window: &Window, cx: &App) {
        if self.side_has_keys(window, cx) {
            self.keyed = Pane::Side;
        } else if let View::Note(id) = self.view(cx)
            && self.editor(id).is_some_and(|editor| {
                editor
                    .read(cx)
                    .focus_handle(cx)
                    .contains_focused(window, cx)
            })
        {
            self.keyed = Pane::Main;
        }
    }

    /// A dot on a PDF note's tab while its file is behind what Focus holds.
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
            Tab::New => "New tab".into(),
            Tab::Note(id) => self
                .library
                .read(cx)
                .space(id)
                .map_or("Untitled".into(), display_title),
        }
    }

    /// Tells `--report-focus` what the tabs show.
    fn observe(&self, cx: &mut App) {
        let view = match self.view(cx) {
            View::Note(_) => "note",
            View::NewTab => "new",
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
            .side()
            .map(|note| self.name(Tab::Note(note), cx).to_string());
        let keys = match self.keyed {
            Pane::Main => "main",
            Pane::Side => "side",
        };
        FocusReport::observe_tabs(cx, || TabsSnapshot {
            tabs,
            active: self.tabs.active_index(),
            side,
            view,
            keys,
            bar: self.bar_open,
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
}

/// What the title bar and the content area draw from the workspace.
impl Workspace {
    /// The title bar: the tabs and `+`, empty bar that drags the window,
    /// the split button, and the window's buttons.
    pub fn title_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = *cx.global::<Theme>();
        let shown = self.tabs_shown(cx);
        let active = self.tabs.active_index();
        self.observe(cx);
        let tabs: Vec<AnyElement> = self
            .tabs
            .tabs()
            .to_vec()
            .into_iter()
            .enumerate()
            .map(|(ix, tab)| {
                let next_active = ix + 1 == active;
                self.tab(ix, tab, ix == active, shown, next_active, &theme, cx)
            })
            .collect();
        let hover = theme.hover;
        // The title bar's buttons stay out of the Tab walk, as the rail does:
        // Ctrl+T and Ctrl+\ are their keys.
        let plus = div()
            .id("tab-new")
            .role(Role::Button)
            .aria_label("New tab (Ctrl+T)")
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(26.))
            .ml(px(FLARE))
            .rounded(px(6.))
            .font_family(CAPTION_FONT)
            .text_size(px(11.))
            .text_color(theme.muted)
            .hover(move |s| s.bg(hover))
            .child(GLYPH_ADD)
            .child(probe("tab-new", 0))
            .on_click(cx.listener(|workspace, _, window, cx| workspace.new_tab(window, cx)));
        let split_open = self.tabs.side().is_some();
        let split = div()
            .id("tab-split")
            .role(Role::Button)
            .aria_label(match split_open {
                true => "Close the side pane (Ctrl+\\)",
                false => "Open to the side (Ctrl+\\)",
            })
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .w(px(40.))
            .h_full()
            .hover(move |s| s.bg(hover))
            .when(split_open, |b| b.bg(theme.selected))
            .child(split_icon(theme.text))
            .child(probe("tab-split", 0))
            .on_click(cx.listener(|workspace, _, window, cx| workspace.split(window, cx)));
        let menu = self.menu_element(&theme, cx);
        div()
            .flex()
            .flex_none()
            .h(px(titlebar::HEIGHT))
            .w_full()
            .bg(theme.chrome)
            .text_color(theme.text)
            .child(
                div()
                    .id("tab-strip")
                    .role(Role::TabList)
                    .aria_label("Tabs")
                    .flex()
                    .flex_shrink(1.)
                    .min_w_0()
                    .h_full()
                    .items_end()
                    .pl(px(8. + FLARE))
                    .overflow_x_scroll()
                    .track_scroll(&self.strip_scroll)
                    .children(tabs)
                    .child(div().flex().h_full().items_center().child(plus)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(48.))
                    .h_full()
                    .window_control_area(WindowControlArea::Drag),
            )
            .child(split)
            .child(titlebar::caption_buttons(true, window, &theme))
            .children(menu)
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn tab(
        &self,
        ix: usize,
        tab: Tab,
        active: bool,
        shown: bool,
        next_active: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let name = self.name(tab, cx);
        let id: SharedString = match tab {
            Tab::Note(note) => format!("tab-{note}").into(),
            Tab::New => "tab-new-page".into(),
        };
        let (fill, edge) = (theme.background, theme.border);
        let strong = active && shown;
        let hover = theme.hover;
        let close = div()
            .id(SharedString::from(format!("{id}-close")))
            .role(Role::Button)
            .aria_label(format!("Close {name}"))
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(18.))
            .rounded(px(4.))
            .font_family(CAPTION_FONT)
            .text_size(px(8.))
            .text_color(theme.muted)
            .hover(move |s| s.bg(hover))
            .child(GLYPH_CLOSE)
            .child(probe("tab-close", ix))
            .on_click(cx.listener(move |workspace, _, window, cx| {
                cx.stop_propagation();
                workspace.close(ix, window, cx);
            }));
        let shape = canvas(
            |_, _, _| (),
            move |bounds: Bounds<Pixels>, _, window, _| {
                if strong || active {
                    let color = match strong {
                        true => fill,
                        false => fill.opacity(0.55),
                    };
                    paint_tab(bounds, color, window);
                } else if !next_active {
                    paint_edge(bounds, edge, window);
                }
            },
        )
        .absolute()
        .top_0()
        .bottom_0()
        .left(px(-FLARE))
        .right(px(-FLARE));
        let ghost_name = name.clone();
        let weak = cx.weak_entity();
        div()
            .id(id)
            .role(Role::Tab)
            .aria_label(name.clone())
            .aria_selected(active)
            .relative()
            .flex()
            .flex_shrink(1.)
            .w(px(TAB_MAX))
            .min_w(px(TAB_MIN))
            .h(px(28.))
            .items_center()
            .gap(px(4.))
            .pl(px(12.))
            .pr(px(6.))
            .text_size(px(12.))
            .text_color(if strong { theme.text } else { theme.muted })
            .child(shape)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(name.clone()),
            )
            .children(self.behind_dot(tab, ix, theme, cx))
            .child(close)
            .child(probe("tab", ix))
            .on_click(
                cx.listener(move |workspace, _, window, cx| workspace.activate(ix, window, cx)),
            )
            .on_mouse_up(
                MouseButton::Middle,
                cx.listener(move |workspace, _, window, cx| workspace.close(ix, window, cx)),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |workspace, event: &gpui::MouseDownEvent, _, cx| {
                    workspace.menu = Some(Menu {
                        tab: ix,
                        at: event.position,
                    });
                    cx.notify();
                }),
            )
            .on_drag(
                TabDrag {
                    from: ix,
                    name: ghost_name,
                },
                |drag, _, _, cx| cx.new(|_| Ghost(Some(drag.name.clone()))),
            )
            .drag_over::<TabDrag>(move |style, _, _, _| style.bg(hover))
            .on_drop(move |drag: &TabDrag, _, cx| {
                let _ = weak.update(cx, |workspace, cx| workspace.move_tab(drag.from, ix, cx));
            })
            .into_any_element()
    }

    /// A tab's right-click menu: open its note to the side, star it,
    /// export it, study its cards, move it to the Trash, or close the tab.
    fn menu_element(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.menu.as_ref()?;
        let ix = menu.tab;
        let tab = *self.tabs.tabs().get(ix)?;
        let hover = theme.hover;
        let library = self.library.read(cx);
        let starred = tab
            .note()
            .and_then(|note| library.space(note))
            .is_some_and(Space::is_favorite);
        let cards = tab
            .note()
            .and_then(|note| library.document(note))
            .is_some_and(|doc| Review::cards(doc).next().is_some());
        let pdf = tab.note().is_some_and(|note| library.pdf(note).is_some());
        let item = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .role(Role::MenuItem)
                .aria_label(label)
                .relative()
                .px(px(10.))
                .py(px(5.))
                .rounded(px(4.))
                .text_size(px(13.))
                .hover(move |s| s.bg(hover))
                .child(label)
                .child(probe(id, 0))
        };
        let side =
            tab.note().map(|note| {
                item("tab-menu-side", "Open to the side").on_click(cx.listener(
                    move |workspace, _, window, cx| workspace.open_to_side(note, window, cx),
                ))
            });
        let note_items: Vec<AnyElement> = tab
            .note()
            .map(|note| {
                let items: &[(NoteItem, &'static str)] = &[
                    (NoteItem::Star, "tab-menu-star"),
                    (NoteItem::Export, "tab-menu-export"),
                    (NoteItem::Study, "tab-menu-study"),
                    (NoteItem::Trash, "tab-menu-trash"),
                ];
                items
                    .iter()
                    .filter(|(each, _)| *each != NoteItem::Study || cards)
                    .filter(|(each, _)| *each != NoteItem::Export || !pdf)
                    .map(|&(each, id)| {
                        item(id, each.label(starred))
                            .on_click(cx.listener(move |workspace, _, window, cx| {
                                workspace.menu = None;
                                cx.notify();
                                window.dispatch_action(
                                    NoteMenu {
                                        space: note,
                                        item: each,
                                    }
                                    .boxed_clone(),
                                    cx,
                                );
                            }))
                            .into_any_element()
                    })
                    .collect()
            })
            .unwrap_or_default();
        let close = item("tab-menu-close", "Close tab").on_click(cx.listener(
            move |workspace, _, window, cx| {
                workspace.menu = None;
                workspace.close(ix, window, cx)
            },
        ));
        Some(
            deferred(
                anchored()
                    .position(menu.at)
                    .snap_to_window_with_margin(px(8.))
                    .child(
                        div()
                            .id("tab-menu")
                            .role(Role::Menu)
                            .aria_label("Tab")
                            .occlude()
                            .min_w(px(180.))
                            .p(px(4.))
                            .rounded(px(8.))
                            .border_1()
                            .border_color(theme.border)
                            .bg(theme.surface)
                            .text_color(theme.text)
                            .shadow_md()
                            .on_mouse_down_out(cx.listener(|workspace, _, _, cx| {
                                workspace.menu = None;
                                cx.notify();
                            }))
                            .children(side)
                            .children(note_items)
                            .child(close),
                    ),
            )
            .into_any_element(),
        )
    }

    /// The content area while a tab shows: the main pane with the toolbar
    /// at its top, and the side pane when a note is open there.
    pub fn content(
        &mut self,
        main: AnyElement,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = *cx.global::<Theme>();
        self.track_keys(window, cx);
        self.time_switch(window, cx);
        let bar = self
            .keyed_editor(cx)
            .map(|editor| editor_toolbar(editor, &theme, cx));
        let main = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(MAIN_MIN.min(240.)))
            .min_h_0()
            .children(bar)
            .child(div().flex().flex_1().min_h_0().child(main));
        let side = self.side_pane(&theme, window, cx);
        div()
            .id("panes")
            .flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(main)
            .children(side)
            .on_drag_move(
                cx.listener(|workspace, event: &DragMoveEvent<DividerDrag>, _, cx| {
                    let width = event.bounds.right() - event.event.position.x;
                    let most = (event.bounds.size.width - px(MAIN_MIN)).max(px(state::SIDE_MIN));
                    workspace.tabs.set_side_width(f32::from(width.min(most)));
                    workspace.changed(cx);
                }),
            )
            .into_any_element()
    }

    fn side_pane(
        &mut self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let note = self.tabs.side()?;
        let editor = self.ensure(note, window, cx);
        let pdf = self.pdf_view(note);
        let name = self.name(Tab::Note(note), cx);
        let hover = theme.hover;
        let header_button = |id: &'static str, label: &'static str, glyph: &'static str| {
            keys::tab_stop(div().id(id), Role::Button, label, theme)
                .relative()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(26.))
                .rounded(px(6.))
                .font_family(CAPTION_FONT)
                .text_size(px(11.))
                .text_color(theme.muted)
                .hover(move |s| s.bg(hover))
                .child(glyph)
                .child(probe(id, 0))
        };
        let header = div()
            .flex()
            .flex_none()
            .h(px(36.))
            .px(px(12.))
            .gap(px(4.))
            .items_center()
            .border_b_1()
            .border_color(theme.border)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(13.))
                    .child(name.clone())
                    .child(probe("side-name", 0)),
            )
            .child(
                header_button("side-swap", "Swap with the main note", "\u{E8AB}")
                    .on_click(cx.listener(|workspace, _, window, cx| workspace.swap(window, cx))),
            )
            .child(
                header_button("side-close", "Close the side pane", GLYPH_CLOSE)
                    .text_size(px(9.))
                    .on_click(
                        cx.listener(|workspace, _, window, cx| workspace.close_side(window, cx)),
                    ),
            );
        let body = match (editor, pdf) {
            (_, Some(pdf)) => div()
                .flex()
                .flex_1()
                .min_h_0()
                .child(pdf)
                .into_any_element(),
            (Some(editor), None) => div()
                .flex()
                .flex_1()
                .min_h_0()
                .child(editor)
                .into_any_element(),
            (None, None) => div()
                .flex()
                .flex_1()
                .items_center()
                .justify_center()
                .text_size(px(13.))
                .text_color(theme.muted)
                .child(match self.load_failure(note) {
                    Some(reason) => format!("This document can't be opened. {reason}"),
                    None => "Opening the document.".to_owned(),
                })
                .into_any_element(),
        };
        let accent = theme.accent;
        let divider = keys::tab_stop(
            div().id("side-divider"),
            Role::Splitter,
            "Side pane width (Left and Right)",
            theme,
        )
        .track_focus(&self.divider_keys)
        .relative()
        .flex_none()
        .w(px(5.))
        .h_full()
        .bg(theme.border)
        .cursor_col_resize()
        .hover(move |s| s.bg(accent))
        .child(probe("side-divider", 0))
        .on_drag(DividerDrag, |_, _, _, cx| cx.new(|_| Ghost(None)))
        .on_key_down(cx.listener(|workspace, event: &KeyDownEvent, _, cx| {
            let by = match event.keystroke.key.as_str() {
                "left" => DIVIDER_STEP,
                "right" => -DIVIDER_STEP,
                _ => return,
            };
            cx.stop_propagation();
            let width = workspace.tabs.side_width() + by;
            workspace.set_side_width(width, cx);
        }));
        Some(
            div()
                .flex()
                .flex_shrink(1.)
                .min_w(px(state::SIDE_MIN))
                .w(px(self.tabs.side_width()))
                .h_full()
                .child(divider)
                .child(
                    div()
                        .id("side-pane")
                        .role(Role::Pane)
                        .aria_label(format!("Side pane, {name}"))
                        .track_focus(&self.side_keys)
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .bg(theme.surface)
                        .child(header)
                        .child(body),
                )
                .into_any_element(),
        )
    }

    /// The new tab page: Open finds a note by name, and the two buttons
    /// make a note.
    pub fn new_tab_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = *cx.global::<Theme>();
        let hover = theme.hover;
        let button = |id: &'static str, label: &'static str| {
            keys::tab_stop(div().id(id), Role::Button, label, &theme)
                .relative()
                .w(px(220.))
                .py(px(7.))
                .flex()
                .justify_center()
                .rounded(px(8.))
                .border_1()
                .border_color(theme.border)
                .bg(theme.surface)
                .text_size(px(13.))
                .hover(move |s| s.bg(hover))
                .child(label)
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
        div()
            .id("new-tab-page")
            .role(Role::Group)
            .aria_label("New tab")
            .track_focus(&self.new_tab_keys)
            .key_context(keys::ITEMS)
            .flex()
            .flex_col()
            .flex_1()
            .items_center()
            .justify_center()
            .gap(px(10.))
            .bg(theme.background)
            .child(
                button("new-tab-open", "Open").on_click(|_, window, cx| {
                    window.dispatch_action(ToggleSearch.boxed_clone(), cx)
                }),
            )
            .child(
                button("new-tab-space", "New note space")
                    .on_click(cx.listener(create(Layout::Canvas))),
            )
            .child(
                button("new-tab-page", "New note page")
                    .on_click(cx.listener(create(Layout::Pages))),
            )
            .child(button("new-tab-pdf", "Open a PDF…").on_click(cx.listener(
                |workspace, _, window, cx| {
                    crate::pdf::pick_and_open(workspace.library.clone(), window, cx)
                },
            )))
            .into_any_element()
    }
}

/// A tab's shape: curved sides that slope out into its neighbours, as one
/// piece with the content below it.
fn paint_tab(bounds: Bounds<Pixels>, color: gpui::Hsla, window: &mut Window) {
    let (l, r) = (bounds.left(), bounds.right());
    let (t, b) = (bounds.top() + px(1.), bounds.bottom());
    let at = |x: Pixels, y: Pixels| point(x, y);
    let mut path = gpui::PathBuilder::fill();
    path.move_to(at(l, b));
    path.curve_to(at(l + px(6.), b - px(5.)), at(l + px(6.), b));
    path.line_to(at(l + px(11.), t + px(6.)));
    path.curve_to(at(l + px(18.), t), at(l + px(13.), t));
    path.line_to(at(r - px(18.), t));
    path.curve_to(at(r - px(11.), t + px(6.)), at(r - px(13.), t));
    path.line_to(at(r - px(6.), b - px(5.)));
    path.curve_to(at(r, b), at(r - px(6.), b));
    path.close();
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

/// The curved line between two tabs that are not active.
fn paint_edge(bounds: Bounds<Pixels>, color: gpui::Hsla, window: &mut Window) {
    let r = bounds.right() - px(FLARE);
    let (t, b) = (bounds.top() + px(7.), bounds.bottom() - px(5.));
    let mut path = gpui::PathBuilder::stroke(px(1.));
    path.move_to(point(r - px(3.), b));
    path.curve_to(point(r + px(3.), t), point(r + px(1.), b - px(8.)));
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

/// Two panes side by side.
fn split_icon(color: gpui::Hsla) -> AnyElement {
    canvas(
        |_, _, _| (),
        move |bounds: Bounds<Pixels>, _, window, _| {
            let c = bounds.center();
            let at = |x: f32, y: f32| point(c.x + px(x), c.y + px(y));
            let mut path = gpui::PathBuilder::stroke(px(1.));
            path.move_to(at(-7., -5.5));
            path.line_to(at(7., -5.5));
            path.line_to(at(7., 5.5));
            path.line_to(at(-7., 5.5));
            path.close();
            path.move_to(at(1.5, -5.5));
            path.line_to(at(1.5, 5.5));
            if let Ok(path) = path.build() {
                window.paint_path(path, color);
            }
        },
    )
    .size(px(16.))
    .into_any_element()
}
