//! A PDF note's pane: its pages stacked top to bottom, as printed, white in
//! both themes. Only the pages in view, and a screen beyond, are rendered,
//! at the pane's zoom, on the PDFium thread, and a page not rendered yet is
//! a blank sheet of its own size.
//!
//! Every place on a page is kept in PDF points from the page's top-left
//! corner. The pages stack in the canvas units of `marks::Pages`, and the
//! note's drawn marks show over them through an editor of its own, whose
//! view the pane sets. What annotating adds is in `annotate`.

#[path = "annotate.rs"]
pub(crate) mod annotate;

use crate::i18n::{tr, tx};
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use flumen_model::{Located, PdfFile, PdfSeen, SpaceId};
use gpui::{
    App, AppContext, Bounds, ClipboardItem, Context, Corners, Entity, FocusHandle, Focusable, Hsla,
    InteractiveElement, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    ParentElement, Pixels, Point, Render, RenderImage, Role, ScrollDelta, ScrollEvent,
    SharedString, StatefulInteractiveElement, Styled, Subscription, Window, actions, canvas, div,
    fill, point, prelude::FluentBuilder, px, rgba, size,
};

use super::annots::Foreign;
use super::engine::{
    DocKey, Engine, InView, OpenFailed, PageSize, Rendered, SKIPPED, TextChar, Want, Wanted,
};
use super::marks::Pages;
use super::{PdfFiles, PdfReport, read_file};

use crate::clock::Clock;
use crate::editor::{self as e, DocumentEditor};
use crate::keys;
use crate::platform::{self, KeyBinding, command_held};
use crate::replay::probe;
use crate::shell::AppLibrary;
use crate::text_field::{Cancelled, Edited, Submitted, TextField, on_left};
use crate::theme::Theme;

actions!(
    pdf,
    [
        PdfZoomIn,
        PdfZoomOut,
        PdfFitWidth,
        PdfFind,
        PdfCopy,
        PdfSelectAll,
        PdfPageDown,
        PdfPageUp,
        PdfLineDown,
        PdfLineUp,
        PdfLineLeft,
        PdfLineRight,
        PdfTop,
        PdfBottom,
        PdfEscape,
        PdfNextMatch,
        PdfPrevMatch,
        PdfSave,
        PdfSaveCopy,
        PdfDeletePicked,
        PdfDraw,
        PdfGoToPage,
    ]
);

const CONTEXT: &str = "PdfView";

pub fn bind_keys(cx: &mut impl crate::keys::Bind) {
    let context = Some(CONTEXT);
    // Keys a find field also takes stay with the field while it has them,
    // and so do the keys of the marks' editor, such as a space typed in a
    // note.
    let pane = Some("PdfView && !TextField && !Editor");
    cx.bind_keys([
        KeyBinding::new("ctrl-=", PdfZoomIn, context),
        KeyBinding::new("ctrl-+", PdfZoomIn, context),
        KeyBinding::new("ctrl--", PdfZoomOut, context),
        KeyBinding::new("ctrl-0", PdfFitWidth, context),
        KeyBinding::new("ctrl-f", PdfFind, context),
        // `Ctrl+G` groups the marks picked on a page.
        KeyBinding::new("alt-g", PdfGoToPage, context),
        KeyBinding::new("ctrl-c", PdfCopy, pane),
        KeyBinding::new("ctrl-a", PdfSelectAll, pane),
        KeyBinding::new("ctrl-z", crate::editor::Undo, pane),
        // The later binding is the one the menus and tooltips show.
        KeyBinding::new("ctrl-shift-z", crate::editor::Redo, pane),
        KeyBinding::new("ctrl-y", crate::editor::Redo, pane),
        KeyBinding::new("pagedown", PdfPageDown, pane),
        KeyBinding::new("space", PdfPageDown, pane),
        KeyBinding::new("pageup", PdfPageUp, pane),
        KeyBinding::new("shift-space", PdfPageUp, pane),
        KeyBinding::new("down", PdfLineDown, pane),
        KeyBinding::new("up", PdfLineUp, pane),
        KeyBinding::new("left", PdfLineLeft, pane),
        KeyBinding::new("right", PdfLineRight, pane),
        KeyBinding::new("ctrl-home", PdfTop, pane),
        KeyBinding::new("home", PdfTop, pane),
        KeyBinding::new("ctrl-end", PdfBottom, pane),
        KeyBinding::new("end", PdfBottom, pane),
        KeyBinding::new("escape", PdfEscape, pane),
        KeyBinding::new("f3", PdfNextMatch, Some("PdfView || PdfFind")),
        KeyBinding::new("shift-f3", PdfPrevMatch, Some("PdfView || PdfFind")),
        KeyBinding::new("shift-enter", PdfPrevMatch, Some("PdfFind")),
        KeyBinding::new("ctrl-s", PdfSave, context),
        KeyBinding::new("ctrl-d", PdfDraw, pane),
        KeyBinding::new("ctrl-shift-s", PdfSaveCopy, context),
        KeyBinding::new("delete", PdfDeletePicked, pane),
        KeyBinding::new("backspace", PdfDeletePicked, pane),
    ]);
}

/// Logical pixels per PDF point at 100%: a point is a 72nd of an inch and a
/// logical pixel a 96th.
pub const PX_PER_PT: f32 = 96. / 72.;
/// Around the pages, in logical pixels. Between two of them is
/// `marks::GAP`, which zooms with them.
const MARGIN: f32 = 24.;
/// The room over the first page for the note's hero, as a note page has:
/// its name, then its tags, `+` and `v`.
pub const HERO: f32 = 124.;
/// The hero's name: its text size, and its line.
pub const HERO_TITLE: f32 = 26.;
pub const HERO_TITLE_LINE: f32 = 32.;
const ZOOM_MIN: f32 = 0.25;
const ZOOM_MAX: f32 = 5.;
const ZOOM_STEP: f32 = 1.25;
const WHEEL_LINE: f32 = 26.;
/// How tall the page number field's line is.
const PAGE_LINE: f32 = 18.;
/// About how wide Save to file is beside undo and redo, with its gap.
const SAVE_WIDTH: f32 = 118.;
/// Where Save to file sits from the pane's top under the floating corner.
const SAVE_UNDER: f32 = 92.;
/// The room over a page gone to by its number, under the page bar.
const UNDER_BAR: f32 = 8.;
/// What rendered pages may hold in memory. Past it the pages used longest
/// ago go, never one in view.
pub(super) const CACHE_BYTES: usize = 192 * 1024 * 1024;
const SELECTION: u32 = 0x0078d759;
const MATCH: u32 = 0xffc80070;
const CURRENT_MATCH: u32 = 0xff8c00a0;

/// What the pane shows.
enum State {
    /// Reading the file and opening it.
    Reading,
    /// A linked file moved or went: **File not found**, with **Locate** and
    /// **Remove**.
    Missing {
        path: String,
    },
    /// **Locate** picked a file with other bytes than Flumen last saw, and
    /// asks before taking it.
    Confirm {
        seen: PdfSeen,
        bytes: Vec<u8>,
    },
    /// It can't open, and why: a password, a damaged file, a missing copy,
    /// or no PDFium.
    Failed(String),
    Ready(Doc),
}

impl State {
    fn name(&self) -> &'static str {
        match self {
            State::Reading => "reading",
            State::Missing { .. } => "missing",
            State::Confirm { .. } => "confirm",
            State::Failed(_) => "failed",
            State::Ready(_) => "ready",
        }
    }
}

struct Doc {
    key: DocKey,
    pages: Vec<PageSize>,
    /// Where each page sits in canvas units, which the marks are drawn in.
    layout: Pages,
}

/// A place in the text: a page and a character index on it.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
struct At {
    page: u32,
    index: usize,
}

/// The selected text of one page, and the box of each character that has
/// one.
struct Run {
    page: u32,
    text: String,
    boxes: Vec<[f32; 4]>,
}

impl Run {
    /// The part of page `page`, whose characters are `chars`, between two
    /// places in the text.
    fn new(page: u32, chars: &[TextChar], (from, to): (At, At)) -> Run {
        let start = if page == from.page { from.index } else { 0 };
        let end = if page == to.page {
            to.index
        } else {
            usize::MAX
        };
        let end = end.min(chars.len());
        let run = &chars[start.min(end)..end];
        Run {
            page,
            text: run.iter().map(|c| c.c).collect(),
            boxes: run.iter().filter(|c| c.has_box()).map(|c| c.rect).collect(),
        }
    }
}

/// Selected text as it is copied: each page's from a new line.
fn joined(runs: &[Run]) -> String {
    let pages: Vec<&str> = runs.iter().map(|run| run.text.as_str()).collect();
    pages.join("\n").replace("\r\n", "\n").replace('\r', "\n")
}

struct Find {
    field: Entity<TextField>,
    query: String,
    /// Each page's text, once the PDFium thread has read it.
    texts: Option<Arc<Vec<String>>>,
    /// Each match as its page and its number on that page.
    matches: Vec<(u32, usize)>,
    current: Option<usize>,
}

/// The page number's field, while a page to go to is typed.
struct PageField {
    field: Entity<TextField>,
    /// Closes it once the keys go elsewhere.
    _left: Subscription,
}

struct Rendering {
    image: Arc<RenderImage>,
    bytes: usize,
}

pub struct PdfView {
    /// How wide the note's own corner (Study, Find, `...`) is, as the page
    /// last measured it, so the undo and zoom pill sits left of it.
    corner_width: f32,
    /// How far the page bar has slid away as the pages scroll down.
    bar_slide: crate::motion::BarSlide,
    /// Whether the pane last held the page bar shown: a menu, panel or
    /// picker from it is open.
    bar_held: bool,
    /// Hold the bar's undo, redo and Save to file, and its zoom, so a key
    /// on one keeps the bar shown.
    bar_keys: [FocusHandle; 2],
    library: Entity<AppLibrary>,
    space: SpaceId,
    focus: FocusHandle,
    state: State,
    /// The zoom the pane shows, 1 at 100%, which everything is laid out at.
    zoom: f32,
    /// The note's own zoom, which the tabs file keeps. `None` until the PDF
    /// first lays out without a kept one, when it takes the zoom that fits.
    own: Option<f32>,
    /// Whether a pane narrower than the widest page at the note's zoom
    /// shows the pages at fit width. On when the PDF opens, off once it is
    /// zoomed by hand, and on again with Fit or `Ctrl+0`. Fit width never
    /// changes `own`.
    fit: bool,
    /// The top-left of the view in the stacked pages, in logical pixels.
    scroll: Point<f32>,
    /// The pane's bounds when it last painted.
    bounds: Option<Bounds<Pixels>>,
    cache: HashMap<Want, Rendering>,
    /// Least recently used first.
    order: VecDeque<Want>,
    held: usize,
    requested: HashSet<Want>,
    wanted: Wanted,
    /// The pages in view, whose texts and annotations are worth reading.
    in_view: InView,
    /// Drawn on the GPU and no longer cached, which only a window frees.
    drops: Vec<Arc<RenderImage>>,
    texts: HashMap<u32, Arc<Vec<TextChar>>>,
    texts_asked: HashSet<u32>,
    selection: Option<(At, At)>,
    selecting: bool,
    find: Option<Find>,
    /// A quiet line over the pages, such as a file that changed.
    notice: Option<SharedString>,
    opened: Instant,
    first_page: Option<Duration>,
    /// A page to show once the PDF has opened, as a search hit asks.
    pending_page: Option<u32>,
    /// The page last gone to, and the scroll that showed it: it is the
    /// page the pane is at until the pages move.
    went: Option<(usize, f32)>,
    /// The page number the last frame showed, for the report.
    page_said: Option<usize>,
    page_field: Option<PageField>,
    /// When the page number shows as a label, while the page bar is away.
    label: crate::motion::MovingLabel,
    /// How much of the label shows this frame, from 0 to 1.
    label_shows: f32,
    /// Draws again when the label's time is over.
    label_wakes: Option<gpui::Task<()>>,
    /// The scrollbar down the pages.
    page_scrollbar: std::rc::Rc<crate::scrollbar::State>,
    /// The editor of what is drawn on the pages, once the note's document
    /// is in memory.
    editor: Option<Entity<DocumentEditor>>,
    /// The view last handed to the editor, so a move the editor made, such
    /// as showing its caret, comes back to the pages.
    pushed: Option<([f32; 2], f32)>,
    /// Whether the editor took the press now down.
    editor_pressed: bool,
    /// Where on its thumb a drag holds the sideways scrollbar.
    sideways_grab: std::rc::Rc<std::cell::Cell<Option<Pixels>>>,
    /// The other apps' annotations on the pages in view, by page.
    foreign: HashMap<u32, Vec<Foreign>>,
    foreign_asked: HashSet<u32>,
    /// The other apps' annotations the open file was opened without, by
    /// key.
    left_out: BTreeSet<String>,
    /// Counts the times the file was opened, so of two under way at once
    /// only the later one shows.
    opening: u64,
    /// A markup or another app's annotation picked with a click.
    picked: Option<annotate::Picked>,
    /// Where the left button went down on a page, to tell a click.
    pressed_at: Option<(u32, [f32; 2])>,
    /// A save under way, or the question a changed file asks.
    saving: annotate::Saving,
    /// Flumen's own marks the file holds, read when it opened, waiting for
    /// the note's document: the file's hash and each mark's page and
    /// payload.
    file_marks: Option<(flumen_model::ImageHash, Vec<(u32, String)>)>,
    /// The file holds marks Flumen wrote that the note couldn't take, so
    /// they show and save as the file's own, never taken out.
    keep_file_marks: bool,
    /// Where the view was before the file opened again, to go back to.
    restore: Option<(Point<f32>, f32, bool)>,
    /// While split, the pane the PDF shows in and whether it holds the
    /// keys, whose icon stands before the zoom.
    pub pane_mark: Option<(crate::tabs::Pane, bool)>,
    /// The pane shows History's earlier version, so no undo and zoom.
    pub in_history: bool,
    /// Where the right-click menu opened, while it is open.
    menu: Option<Point<Pixels>>,
    /// Whether the Zoom dialog, from the zoom's percent, is open.
    zoom_menu: bool,
    /// Middle-click autoscroll, while it runs.
    auto: Option<crate::autoscroll::Autoscroll>,
}

impl Drop for PdfView {
    fn drop(&mut self) {
        crate::report::LIVE_PDF_VIEWS.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
    }
}

impl PdfView {
    pub fn new(
        library: Entity<AppLibrary>,
        space: SpaceId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> PdfView {
        let mut view = PdfView {
            library,
            space,
            focus: cx.focus_handle(),
            state: State::Reading,
            zoom: 1.,
            own: None,
            fit: true,
            corner_width: 0.,
            bar_slide: Default::default(),
            bar_held: false,
            bar_keys: [cx.focus_handle(), cx.focus_handle()],
            scroll: point(0., 0.),
            bounds: None,
            cache: HashMap::new(),
            order: VecDeque::new(),
            held: 0,
            requested: HashSet::new(),
            wanted: Arc::new(Mutex::new(HashSet::new())),
            in_view: Arc::new(Mutex::new(0..0)),
            drops: vec![],
            texts: HashMap::new(),
            texts_asked: HashSet::new(),
            selection: None,
            selecting: false,
            find: None,
            notice: None,
            opened: Instant::now(),
            first_page: None,
            pending_page: None,
            went: None,
            page_said: None,
            page_field: None,
            label: Default::default(),
            label_shows: 0.,
            label_wakes: None,
            page_scrollbar: Default::default(),
            editor: None,
            pushed: None,
            editor_pressed: false,
            sideways_grab: Default::default(),
            foreign: HashMap::new(),
            foreign_asked: HashSet::new(),
            left_out: BTreeSet::new(),
            opening: 0,
            picked: None,
            pressed_at: None,
            saving: annotate::Saving::Idle,
            file_marks: None,
            keep_file_marks: false,
            restore: None,
            pane_mark: None,
            in_history: false,
            menu: None,
            zoom_menu: false,
            auto: None,
        };
        view.load(window, cx);
        crate::report::LIVE_PDF_VIEWS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        view
    }

    fn file(&self, cx: &App) -> Option<PdfFile> {
        self.library.read(cx).pdf(self.space).cloned()
    }

    /// Reads the file, linked or kept, and opens it on the PDFium thread.
    fn load(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(file) = self.file(cx) else {
            self.state = State::Failed(tr("This PDF note has no file.").into());
            return;
        };
        self.close_doc(cx);
        self.state = State::Reading;
        self.opened = Instant::now();
        self.first_page = None;
        let path = match file.is_kept() {
            true => cx.global::<PdfFiles>().0.path(file.hash()),
            false => std::path::PathBuf::from(file.path()),
        };
        let reading = cx
            .background_executor()
            .spawn(async move { read_file(&path) });
        cx.spawn(async move |view, cx| {
            let read = reading.await;
            let _ = view.update(cx, |view, cx| view.read_done(file, read, cx));
        })
        .detach();
    }

    fn read_done(
        &mut self,
        file: PdfFile,
        read: std::io::Result<(PdfSeen, Vec<u8>)>,
        cx: &mut Context<Self>,
    ) {
        let (mut seen, bytes) = match read {
            Ok(read) => read,
            Err(error) if error.kind() == std::io::ErrorKind::FileTooLarge => {
                self.state = State::Failed(trf!("This PDF can’t open: {error}.", error = error));
                cx.notify();
                return;
            }
            Err(_) if file.is_kept() => {
                self.state = State::Failed(
                    tr("Flumen’s copy of this PDF is missing from its data folder.").into(),
                );
                cx.notify();
                return;
            }
            Err(_) => {
                self.state = State::Missing {
                    path: file.path().to_owned(),
                };
                cx.notify();
                return;
            }
        };
        if file.is_kept() {
            // The copy's own path is the store's; the note keeps where it
            // came from. A copy is stored under its hash and never changes,
            // so other bytes there mean it is damaged: the note keeps its
            // hash, and only the page count is taken from what opens.
            seen.path = file.path().to_owned();
            if seen.hash != file.hash() {
                self.notice = Some(
                    tr("Flumen’s copy of this PDF is damaged: its bytes are not the ones Flumen kept. \
                     It shows what is left of it.")
                        .into(),
                );
            }
        }
        let changed = !file.is_kept() && seen.hash != file.hash();
        if changed {
            self.notice = Some(tr("This file changed since Flumen last saw it.").into());
        }
        self.open_bytes(seen, bytes, changed, cx);
    }

    /// Opens the bytes, and once they open takes what was read as the
    /// note's file, reindexing its text when it changed. Flumen's own marks
    /// in the file, and the other apps' ones deleted in Flumen, are taken
    /// out first, since Flumen draws its own.
    fn open_bytes(&mut self, seen: PdfSeen, bytes: Vec<u8>, reindex: bool, cx: &mut Context<Self>) {
        let dropped = self.dropped(cx);
        self.left_out.clone_from(&dropped);
        self.opening += 1;
        let opening = self.opening;
        if !super::annots::may_hold_marks(&bytes) && dropped.is_empty() {
            self.open_shown(seen, bytes, reindex, vec![], cx);
            return;
        }
        let bytes = Arc::new(bytes);
        let answer = cx
            .global::<Engine>()
            .scan(bytes.clone(), dropped, self.keep_file_marks);
        cx.spawn(async move |view, cx| {
            let scanned = answer.recv().await;
            let _ = view.update(cx, |view, cx| {
                if view.opening != opening {
                    return;
                }
                let (shown, found) = match scanned {
                    Ok(Ok(scanned)) => (scanned.shown, scanned.flumen),
                    _ => (None, vec![]),
                };
                PdfReport::with(cx, |r| {
                    r.lines.push(format!(
                        "pdf-scanned flumen={} taken-out={}",
                        found.len(),
                        shown.is_some()
                    ))
                });
                let shown = shown.unwrap_or_else(|| {
                    Arc::try_unwrap(bytes).unwrap_or_else(|b| b.as_ref().clone())
                });
                view.open_shown(seen, shown, reindex, found, cx);
            });
        })
        .detach();
    }

    fn open_shown(
        &mut self,
        seen: PdfSeen,
        bytes: Vec<u8>,
        reindex: bool,
        found: Vec<(u32, String)>,
        cx: &mut Context<Self>,
    ) {
        let engine = cx.global::<Engine>().clone();
        let (key, answer) = engine.open(bytes);
        let opening = self.opening;
        cx.spawn(async move |view, cx| {
            let opened = answer
                .recv()
                .await
                .unwrap_or_else(|_| Err(OpenFailed::Broken("PDFium stopped.".into())));
            let _ = view.update(cx, |view, cx| {
                if view.opening != opening {
                    cx.global::<Engine>().close(key);
                    return;
                }
                match opened {
                    Ok(pages) => {
                        let mut seen = seen;
                        seen.pages = pages.len() as u32;
                        let seen_hash = seen.hash;
                        let library = view.library.clone();
                        let space = view.space;
                        let changed = library.update(cx, |library, cx| {
                            let changed = library.pdf_seen(space, seen);
                            cx.notify();
                            changed
                        });
                        let layout = Pages::new(&pages);
                        view.state = State::Ready(Doc { key, pages, layout });
                        view.file_marks = Some((seen_hash, found));
                        view.take_file_marks(cx);
                        view.scroll = point(0., 0.);
                        if view.bounds.is_some() {
                            view.own = view.own.or(Some(view.fit_zoom()));
                            view.zoom = view.shown_zoom();
                        }
                        if let Some(page) = view.pending_page.take() {
                            view.show_page(page as usize, 0., cx);
                        }
                        if let Some((scroll, zoom, fit)) = view.restore.take() {
                            view.own = Some(zoom);
                            view.fit = fit;
                            view.zoom = view.shown_zoom();
                            view.scroll = scroll;
                            view.clamp_scroll();
                        }

                        if reindex || changed {
                            view.index_text(key, cx);
                        }
                    }
                    Err(failed) => {
                        cx.global::<Engine>().close(key);
                        view.state = State::Failed(failed.message());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Sends every page's text to the store, for search.
    fn index_text(&mut self, key: DocKey, cx: &mut Context<Self>) {
        let answer = cx.global::<Engine>().all_text(key);
        cx.spawn(async move |view, cx| {
            let Ok(Ok(pages)) = answer.recv().await else {
                return;
            };
            let _ = view.update(cx, |view, cx| {
                let pages = Arc::new(pages);
                let space = view.space;
                let to_store = pages.as_ref().clone();
                view.library.update(cx, |library, _| {
                    library.index_pdf_text(space, to_store);
                });
                if let Some(find) = &mut view.find {
                    find.texts = Some(pages);
                    view.refind(cx);
                }
            });
        })
        .detach();
    }

    fn close_doc(&mut self, cx: &mut Context<Self>) {
        if let State::Ready(doc) = &self.state {
            cx.global::<Engine>().close(doc.key);
        }
        for (_, rendering) in self.cache.drain() {
            self.drops.push(rendering.image);
        }
        self.order.clear();
        self.held = 0;
        self.requested.clear();
        self.texts.clear();
        self.texts_asked.clear();
        self.selection = None;
        self.foreign.clear();
        self.foreign_asked.clear();
        self.picked = None;
        if let Ok(mut wanted) = self.wanted.lock() {
            wanted.clear();
        }
        if let Ok(mut in_view) = self.in_view.lock() {
            *in_view = 0..0;
        }
    }

    /// Lets the GPU copies go, as a closed tab does.
    pub fn release(&mut self, cx: &mut Context<Self>) {
        self.close_doc(cx);
    }

    // ---- Layout -------------------------------------------------------

    /// Logical pixels per point.
    fn scale(&self) -> f32 {
        self.zoom * PX_PER_PT
    }

    fn doc(&self) -> Option<&Doc> {
        match &self.state {
            State::Ready(doc) => Some(doc),
            _ => None,
        }
    }

    /// The widest page, in points.
    fn widest(&self) -> f32 {
        self.doc()
            .map(|doc| doc.layout.extent()[0] / PX_PER_PT)
            .filter(|w| *w > 0.)
            .unwrap_or(612.)
    }

    fn view_size(&self) -> (f32, f32) {
        self.bounds.map_or((800., 600.), |b| {
            (f32::from(b.size.width), f32::from(b.size.height))
        })
    }

    /// The zoom that fits the widest page in the pane.
    fn fit_zoom(&self) -> f32 {
        let (width, _) = self.view_size();
        ((width - 2. * MARGIN - 44.) / (self.widest() * PX_PER_PT)).clamp(ZOOM_MIN, ZOOM_MAX)
    }

    /// Each page's top in the stacked pages, and the whole height.
    fn tops(&self) -> (Vec<f32>, f32) {
        let Some(doc) = self.doc() else {
            return (vec![], 2. * MARGIN + HERO);
        };
        let zoom = self.zoom;
        let tops = (0..doc.layout.len())
            .filter_map(|ix| doc.layout.rect(ix))
            .map(|(at, _)| MARGIN + HERO + at[1] * zoom)
            .collect();
        (tops, doc.layout.extent()[1] * zoom + 2. * MARGIN + HERO)
    }

    /// Where canvas place 0, 0 is in the stacked pages.
    fn content_origin(&self) -> (f32, f32) {
        let (view_w, _) = self.view_size();
        let width = self.widest() * self.scale();
        (
            (self.content_width().max(view_w) - width) / 2.,
            MARGIN + HERO,
        )
    }

    /// Where the note's hero goes, in the window: over the first page, as
    /// wide as the widest page, with the scroll read now so it moves with
    /// the pages. `None` before the first layout.
    pub fn hero(&self) -> Option<(Point<Pixels>, Pixels)> {
        let bounds = self.bounds?;
        self.doc()?;
        let (x, _) = self.content_origin();
        let width = self.widest() * self.scale();
        Some((
            point(
                bounds.origin.x + px(x - self.scroll.x),
                bounds.origin.y + px(MARGIN - self.scroll.y),
            ),
            px(width.max(280.)),
        ))
    }

    fn content_width(&self) -> f32 {
        self.widest() * self.scale() + 2. * MARGIN
    }

    /// Where page `ix` is in the stacked pages.
    fn page_rect(&self, ix: usize, tops: &[f32]) -> Option<Bounds<f32>> {
        let (at, extent) = self.doc()?.layout.rect(ix)?;
        let zoom = self.zoom;
        let (left, _) = self.content_origin();
        Some(Bounds {
            origin: point(left + at[0] * zoom, *tops.get(ix)?),
            size: size(extent[0] * zoom, extent[1] * zoom),
        })
    }

    fn clamp_scroll(&mut self) {
        let (view_w, view_h) = self.view_size();
        let (_, height) = self.tops();
        let max_y = (height - view_h).max(0.);
        let max_x = (self.content_width() - view_w).max(0.);
        // NaN would stay NaN through a clamp and stop the pane scrolling.
        let finite = |v: f32| if v.is_finite() { v } else { 0. };
        self.scroll.y = finite(self.scroll.y).clamp(0., finite(max_y));
        self.scroll.x = finite(self.scroll.x).clamp(0., finite(max_x));
    }

    /// The pages any part of which is within `margin` of the view.
    fn pages_near(&self, tops: &[f32], margin: f32) -> std::ops::Range<usize> {
        let Some(doc) = self.doc() else { return 0..0 };
        let (_, view_h) = self.view_size();
        let scale = self.scale();
        let from = self.scroll.y - margin;
        let to = self.scroll.y + view_h + margin;
        let first = tops.partition_point(|&top| top < from).saturating_sub(1);
        let mut last = first;
        while last < doc.pages.len() && tops[last] < to {
            last += 1;
        }
        let first = (first..last)
            .find(|&ix| tops[ix] + doc.pages[ix].height * scale >= from)
            .unwrap_or(last);
        first..last
    }

    /// The page the view's middle shows, and how far down it, from 0 to 1.
    fn anchor(&self) -> Option<(usize, f32)> {
        let (tops, _) = self.tops();
        let doc = self.doc()?;
        let (_, view_h) = self.view_size();
        let y = self.scroll.y + view_h / 2.;
        let ix = tops.partition_point(|&top| top <= y).saturating_sub(1);
        let height = doc.pages.get(ix)?.height * self.scale();
        Some((ix, ((y - tops[ix]) / height).clamp(0., 1.)))
    }

    /// The page the pane is at, from 0: the one last gone to while the
    /// pages stay where that put them, else the one that fills most of the
    /// view.
    fn page_at(&self) -> Option<usize> {
        let doc = self.doc()?;
        if let Some((ix, y)) = self.went
            && y == self.scroll.y
            && ix < doc.pages.len()
        {
            return Some(ix);
        }
        let (tops, whole) = self.tops();
        let (_, view_h) = self.view_size();
        let scale = self.scale();
        let spans: Vec<(f32, f32)> = tops
            .into_iter()
            .zip(&doc.pages)
            .map(|(top, page)| (top, page.height * scale))
            .collect();
        page_in_view(&spans, self.scroll.y, view_h, whole)
    }

    /// The zoom the pane shows: the note's own, or fit width when `fit` is
    /// on and the widest page at the note's zoom is wider than the pane.
    /// Fitting scales the pages, so every mark keeps its place on its page.
    fn shown_zoom(&self) -> f32 {
        let fits = self.fit_zoom();
        let own = self.own.unwrap_or(fits);
        match self.fit && own > fits {
            true => fits,
            false => own,
        }
    }

    /// Whether the pane shows the pages at fit width, below the note's own
    /// zoom.
    fn fitted(&self) -> bool {
        self.own.is_some_and(|own| self.zoom < own - 1e-4)
    }

    /// Takes the zoom the pane's width now calls for, keeping the same part
    /// of the pages at the top of the pane.
    fn refit(&mut self) {
        let zoom = self.shown_zoom();
        if (zoom - self.zoom).abs() < 1e-6 {
            return;
        }
        let (tops, _) = self.tops();
        let top = self.scroll.y;
        let at = tops.partition_point(|&t| t <= top).saturating_sub(1);
        let along = tops
            .get(at)
            .zip(self.doc().and_then(|d| d.pages.get(at)))
            .map(|(t, page)| (top - t) / (page.height * self.scale()));
        self.zoom = zoom;
        if let Some(along) = along {
            let (tops, _) = self.tops();
            if let Some(page) = self.doc().and_then(|d| d.pages.get(at)) {
                self.scroll.y = tops[at] + along * page.height * self.scale();
            }
        }
    }

    fn set_zoom(&mut self, zoom: f32, fit: bool, cx: &mut Context<Self>) {
        let anchor = self.anchor();
        self.own = Some(zoom.clamp(ZOOM_MIN, ZOOM_MAX));
        self.fit = fit;
        self.zoom = self.shown_zoom();
        if let Some((ix, along)) = anchor {
            let (tops, _) = self.tops();
            let (_, view_h) = self.view_size();
            if let Some(page) = self.doc().and_then(|d| d.pages.get(ix)) {
                self.scroll.y = tops[ix] + along * page.height * self.scale() - view_h / 2.;
            }
        }
        self.clamp_scroll();
        PdfReport::zoomed(cx, self.zoom, self.fit);
        cx.notify();
    }

    /// What the pane's undo and zoom show: the page and the zoom, and undo
    /// and redo once the marks can be drawn.
    pub fn corner(&self) -> crate::editor::Corner {
        crate::editor::Corner {
            page: None,
            zoom: self.zoom_label().into(),
            undo: self.editor.is_some(),
            pages: self
                .page_at()
                .zip(self.doc())
                .map(|(ix, doc)| crate::editor::PageAt {
                    page: ix + 1,
                    count: doc.pages.len(),
                    field: self.page_field.as_ref().map(|open| open.field.clone()),
                }),
        }
    }

    /// How far up the page bar sits this frame, slid away as the pages
    /// scroll down: 0 while it shows in full.
    pub fn bar_shift(&self) -> f32 {
        crate::editor::PAGE_BAR * self.bar_slide.away()
    }

    /// Settles where the page bar is this frame, before the pane draws
    /// it: away while the pages scroll down, back as they scroll up or
    /// reach the top, and shown while the pointer is in its strip, a key is
    /// on one of its controls, the Zoom dialog or the page number's field is
    /// open, the scrollbar is dragged, or the page holds it (`held`: a menu,
    /// panel or picker from the bar). With the Ribbon, and in History, it
    /// stays.
    pub fn settle_bar(&mut self, held: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.in_history || crate::theme::ribbon() {
            self.bar_slide.show();
            return;
        }
        self.bar_held = held;
        let was = self.bar_slide.away();
        self.bar_slide.scrolled(self.scroll.y, self.zoom);
        let held = held
            || self.zoom_menu
            || self.page_field.is_some()
            || self.page_scrollbar.held()
            || self
                .bar_keys
                .iter()
                .any(|keys| keys.contains_focused(window, cx));
        let moving = self.bar_slide.settle(held, Instant::now());
        crate::motion::redraw_bar(moving || self.bar_slide.away() != was, window);
    }

    /// Settles how much of the page's label shows this frame: while the
    /// pages move with the bar all the way out of view, and a moment after.
    /// One timer waits that moment out, so only the fade asks for frames.
    fn settle_label(&mut self, page: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        use crate::motion::LabelShows;
        self.label_shows = 0.;
        let Some(page) = page else { return };
        let now = Instant::now();
        self.label.seen(self.scroll.y, self.zoom, page, now);
        if self.bar_slide.away() < 1. {
            return;
        }
        match self.label.shows(now, crate::motion::enabled()) {
            LabelShows::No => {}
            LabelShows::Full(left) => {
                self.label_shows = 1.;
                if self.label_wakes.is_none() {
                    self.label_wakes = Some(cx.spawn(async move |view, cx| {
                        cx.background_executor().timer(left).await;
                        let _ = view.update(cx, |view, cx| {
                            view.label_wakes = None;
                            cx.notify();
                        });
                    }));
                }
            }
            LabelShows::Fading(shows) => {
                self.label_shows = shows;
                window.request_animation_frame();
            }
        }
    }

    /// Tells the bar whether the pointer at `y` in the window is in its
    /// strip at the pane's top.
    fn point_bar(&mut self, y: Pixels, cx: &mut Context<Self>) {
        let Some(bounds) = self.bounds else { return };
        let inside = y >= bounds.top() && y < bounds.top() + px(crate::editor::PAGE_BAR);
        if self.bar_slide.point(inside) {
            cx.notify();
        }
    }

    /// Tells the view how wide the note's own corner is. Whether it
    /// changed.
    pub fn set_corner_width(&mut self, width: f32) -> bool {
        let changed = (width - self.corner_width).abs() > 0.5;
        if changed {
            self.corner_width = width;
        }
        changed
    }

    /// How wide the note's own corner was, as the page last measured it.
    pub fn corner_width(&self) -> f32 {
        self.corner_width
    }

    fn zoom_label(&self) -> String {
        match self.fitted() {
            true => trf!(
                "Fit \u{b7} {percent}%",
                percent = format!("{:.0}", self.zoom * 100.)
            ),
            false => format!("{:.0}%", self.zoom * 100.),
        }
    }

    /// A press on the pane's undo and zoom, from its corner or the Ribbon:
    /// undo and redo are the marks', and the keys come back to the pane.
    pub fn press_pane(
        &mut self,
        does: crate::editor::PaneDoes,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::editor::PaneDoes;
        match does {
            PaneDoes::ZoomMenu => {
                self.zoom_menu = true;
                cx.notify();
            }
            PaneDoes::GoToPage => {
                self.open_page_field(window, cx);
                return;
            }
            PaneDoes::Undo | PaneDoes::Redo => {
                if let Some(editor) = self.editor.clone() {
                    editor.update(cx, |editor, cx| editor.press_pane(does, window, cx));
                    cx.notify();
                }
            }
        }
        window.focus(&self.focus, cx);
    }

    /// `Ctrl+Z` and `Ctrl+Y` on the pages, as the pane's undo and redo do.
    /// An earlier version in History has nothing to undo.
    fn press_history(
        &mut self,
        does: crate::editor::PaneDoes,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.in_history {
            true => cx.propagate(),
            false => self.press_pane(does, window, cx),
        }
    }

    /// The pane's foot in the Dock style: Save to file, then its undo and
    /// zoom, raised above the Dock in a keyed pane too narrow for both.
    /// With the Ribbon, and in History, Save to file and the pane's icon.
    fn foot(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::AnyElement {
        let save = self.save_chip(theme, cx);
        if self.in_history || crate::theme::ribbon() {
            return div()
                .absolute()
                .bottom(px(8.))
                // Clear of the scrollbar.
                .right(crate::editor::CLUSTER_RIGHT)
                .flex()
                .items_center()
                .gap(px(8.))
                .children(save)
                .children(self.pane_mark.map(|(pane, keyed)| {
                    let color = if keyed { theme.accent } else { theme.muted };
                    crate::tabs::pane_icon(pane, color, crate::tabs::CORNER_ICON)
                }))
                .into_any_element();
        }
        let corner = self.corner();
        let keyed = self.pane_mark.is_none_or(|(_, keyed)| keyed);
        let width = self
            .bounds
            .map_or(0., |bounds| f32::from(bounds.size.width));
        let dock = self.editor.as_ref().map(|editor| {
            let editor = editor.read(cx);
            crate::editor::dock_width(editor.bar_state(cx), true)
        });
        let lift = keyed
            && width > 0.
            && dock.is_some_and(|dock| {
                crate::editor::cluster_lifts(
                    width,
                    dock,
                    crate::editor::cluster_width(&corner, self.pane_mark.is_some()),
                )
            });
        let view = cx.entity().downgrade();
        let press: crate::editor::PanePress = std::rc::Rc::new(move |does, window, cx| {
            if let Some(view) = view.upgrade() {
                view.update(cx, |view, cx| view.press_pane(does, window, cx));
            }
        });
        let dock_two = self
            .editor
            .as_ref()
            .is_some_and(|editor| editor.read(cx).dock_two());
        // As in the design, in one row on the page bar: undo, redo and
        // Save to file at its left end, the zoom left of the note's own
        // corner, unless the pane is too narrow for both.
        let row = crate::editor::history_width(&corner)
            + if save.is_some() { SAVE_WIDTH } else { 0. }
            + crate::editor::zoom_width(&corner, self.pane_mark.is_some());
        let one_row = !lift && width > 0. && row + self.corner_width + 40. <= width;
        if one_row {
            let top = px(crate::editor::CLUSTER_TOP - self.bar_shift());
            let [history_keys, zoom_keys] = &self.bar_keys;
            let history = crate::editor::history_at(
                &corner,
                save,
                (top, px(8.)),
                history_keys,
                press.clone(),
                theme,
                cx,
            );
            // While the bar is away its number shows as a label. A pane
            // whose controls float keeps them, number and all.
            let label = corner
                .pages
                .clone()
                .filter(|at| at.count > 1 && self.label_shows > 0.);
            let said = label.as_ref().map(|at| at.page);
            let since = self.label.since_moved(Instant::now());
            let zoom = crate::editor::cluster_at(
                corner,
                self.pane_mark,
                None,
                (top, px(10. + self.corner_width + 4.)),
                true,
                Some(zoom_keys),
                press,
                theme,
                cx,
            );
            return div()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .children(history)
                .child(zoom)
                .children(
                    label.map(|at| crate::editor::page_label(&at, theme).opacity(self.label_shows)),
                )
                .child(canvas(
                    |_, _, _| {},
                    move |_, _, window, cx| {
                        let twice =
                            said.is_some() && crate::replay::painted_now("page-number", window, cx);
                        PdfReport::label(cx, said, twice, since);
                    },
                ))
                .into_any_element();
        }
        let lift = lift.then_some(dock_two);
        // In a pane too narrow for Save to file beside the corner, it sits
        // under it.
        let beside = crate::editor::cluster_width(&corner, self.pane_mark.is_some())
            + SAVE_WIDTH
            + 2. * f32::from(crate::editor::CLUSTER_RIGHT);
        if save.is_none() || width <= 0. || beside <= width {
            return crate::editor::cluster(corner, self.pane_mark, save, lift, press, theme, cx);
        }
        div()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .child(crate::editor::cluster(
                corner,
                self.pane_mark,
                None,
                lift,
                press,
                theme,
                cx,
            ))
            .children(save.map(|save| {
                div()
                    .absolute()
                    .top(px(SAVE_UNDER))
                    .right(crate::editor::CLUSTER_RIGHT)
                    .child(save)
            }))
            .into_any_element()
    }

    fn zoom_by(&mut self, step: f32, cx: &mut Context<Self>) {
        let zoom = self.zoom * step;
        self.set_zoom(zoom, false, cx);
    }

    /// The PDF's own zoom once it has opened, which the tabs file keeps for
    /// it. Fit width never changes it.
    pub fn note_zoom(&self) -> Option<f32> {
        self.doc().and(self.own)
    }

    /// Opens the PDF at the zoom it had, in place of the one that fits.
    pub fn keep_zoom(&mut self, zoom: f32) {
        if zoom.is_finite() && zoom > 0. {
            self.own = Some(zoom.clamp(ZOOM_MIN, ZOOM_MAX));
            self.zoom = self.own.unwrap_or(1.);
        }
    }

    /// Fit and `Ctrl+0`: back to fit width. In a pane narrower than the
    /// pages at the note's zoom that is all, so the note keeps its zoom for
    /// a wider pane; in a wider one the widest page fits the pane, as before.
    pub fn fit_width(&mut self, cx: &mut Context<Self>) {
        let fits = self.fit_zoom();
        let own = self.own.filter(|own| *own > fits).unwrap_or(fits);
        self.set_zoom(own, true, cx);
    }

    /// The scrollbar along the pages' bottom while they are wider than the
    /// pane. It is laid out after the pages, so it reads the bounds and the
    /// zoom this frame placed them at.
    fn sideways_bar(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let (read, write) = (cx.entity().downgrade(), cx.entity().downgrade());
        crate::sideways::bar(
            move |cx| read.upgrade()?.read(cx).across(),
            move |left, cx| {
                if let Some(view) = write.upgrade() {
                    view.update(cx, |view, cx| {
                        view.scroll.x = left;
                        view.clamp_scroll();
                        cx.notify();
                    });
                }
            },
            self.sideways_grab.clone(),
        )
    }

    /// The scrollbar down the pages' right edge while they are taller than
    /// the pane, as a note page has. It starts under the page bar even while
    /// that is away, so the bar coming back never moves a thumb being
    /// dragged.
    fn page_bar(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let top = match self.under_page_bar() {
            true => px(crate::editor::PAGE_BAR),
            false => px(0.),
        };
        let (read, write) = (cx.entity().downgrade(), cx.entity().downgrade());
        crate::scrollbar::bar(
            top,
            move |cx| read.upgrade()?.read(cx).along(),
            move |top, cx| {
                if let Some(view) = write.upgrade() {
                    view.update(cx, |view, cx| {
                        view.went = None;
                        view.scroll.y = top;
                        view.clamp_scroll();
                        PdfReport::scrolled(cx);
                        cx.notify();
                    });
                }
            },
            self.page_scrollbar.clone(),
        )
    }

    /// Whether the page bar lies over the pane's top, as in the Dock style.
    fn under_page_bar(&self) -> bool {
        !self.in_history && !crate::theme::ribbon()
    }

    /// What the pane shows down its length, in logical pixels: all the
    /// pages, and the part in view.
    fn along(&self) -> Option<crate::scrollbar::Along> {
        self.doc()?;
        self.bounds?;
        let (_, view_h) = self.view_size();
        Some(crate::scrollbar::Along {
            from: 0.,
            to: self.tops().1,
            top: self.scroll.y,
            span: view_h,
        })
    }

    /// Scrolls sideways by `dx`, within pages wider than the pane.
    fn scroll_across(&mut self, dx: f32, cx: &mut Context<Self>) {
        self.scroll.x += dx;
        self.clamp_scroll();
        PdfReport::scrolled(cx);
        cx.notify();
    }

    /// What the pane shows across, in logical pixels: the pages with their
    /// margin either side, and the part in view.
    fn across(&self) -> Option<crate::sideways::Across> {
        self.doc()?;
        let (view_w, _) = self.view_size();
        Some(crate::sideways::Across {
            from: 0.,
            to: self.content_width().max(view_w),
            left: self.scroll.x,
            span: view_w,
        })
    }

    fn scroll_by(&mut self, dy: f32, cx: &mut Context<Self>) {
        self.went = None;
        self.scroll.y += dy;
        self.clamp_scroll();
        PdfReport::scrolled(cx);
        cx.notify();
    }

    /// Shows page `page` from its top, now or once the PDF has opened.
    pub fn go_to_page(&mut self, page: u32, cx: &mut Context<Self>) {
        match self.doc() {
            Some(_) => self.show_page(page as usize, 0., cx),
            None => self.pending_page = Some(page),
        }
    }

    /// Scrolls so the top of page `ix`, plus `y` points, shows near the top.
    pub fn show_page(&mut self, ix: usize, y: f32, cx: &mut Context<Self>) {
        let (tops, _) = self.tops();
        if let Some(top) = tops.get(ix) {
            self.scroll.y = top + y * self.scale() - MARGIN;
            self.clamp_scroll();
            self.went = Some((ix, self.scroll.y));
            cx.notify();
        }
    }

    /// `Alt+G` or a press on the page number: a field in the number's place,
    /// with the number selected so typing replaces it. `Enter` goes to the
    /// page typed; `Escape`, or the keys going elsewhere, closes the field
    /// and moves nothing. An earlier version in History shows no number.
    fn open_page_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(page) = self.page_at().filter(|_| !self.in_history) else {
            return cx.propagate();
        };
        if self.page_field.is_none() {
            let size = match crate::theme::ribbon() {
                true => crate::editor::RIBBON_TEXT_SIZE,
                false => crate::ui::TEXT_SM,
            };
            let field = cx.new(|cx| {
                TextField::new(" ", cx)
                    .named(tx("Go to page"))
                    .in_bar(size, PAGE_LINE)
            });
            cx.subscribe_in(&field, window, |view, field, _: &Submitted, window, cx| {
                view.page_field = None;
                let typed = field.read(cx).text().to_owned();
                view.go_to_typed(&typed, cx);
                window.focus(&view.focus, cx);
                cx.notify();
            })
            .detach();
            cx.subscribe_in(&field, window, |view, _, _: &Cancelled, window, cx| {
                view.page_field = None;
                window.focus(&view.focus, cx);
                cx.notify();
            })
            .detach();
            let left = on_left(&field, window, cx, |view: &mut Self, _, cx| {
                if view.page_field.take().is_some() {
                    cx.notify();
                }
            });
            self.page_field = Some(PageField { field, _left: left });
        }
        if let Some(open) = &self.page_field {
            open.field.update(cx, |field, cx| {
                field.set_text(&(page + 1).to_string(), cx);
                field.select_whole(cx);
            });
            window.focus(&open.field.focus_handle(cx), cx);
        }
        cx.notify();
    }

    /// Shows the page `typed` names from its top, clear of the page bar, or
    /// the nearest one when the PDF has no such page. What is no number
    /// moves nothing.
    fn go_to_typed(&mut self, typed: &str, cx: &mut Context<Self>) {
        let count = self.doc().map_or(0, |doc| doc.pages.len());
        let Some(ix) = typed_page(typed, count) else {
            PdfReport::went(cx, typed, None);
            return;
        };
        let room = match self.under_page_bar() {
            true => crate::editor::PAGE_BAR + UNDER_BAR,
            false => MARGIN,
        };
        self.show_page(ix, (MARGIN - room) / self.scale(), cx);
        let top = self.tops().0.get(ix).map_or(0., |top| top - self.scroll.y);
        PdfReport::went(cx, typed, Some((ix + 1, top)));
        PdfReport::scrolled(cx);
    }

    fn set_bounds(&mut self, bounds: Bounds<Pixels>, cx: &mut Context<Self>) {
        if self.bounds == Some(bounds) {
            return;
        }
        let first = self.bounds.is_none();
        // As the Ribbon's lines come and go the pane's top moves and its
        // foot stays: the pages move with the top, so they stay still on
        // screen.
        if let Some(old) = self.bounds
            && crate::theme::ribbon()
            && old.bottom() == bounds.bottom()
            && old.size.width == bounds.size.width
        {
            self.scroll.y += f32::from(bounds.top() - old.top());
        }
        self.bounds = Some(bounds);
        // The zoom belongs to the note: it fits the pane the PDF opens in
        // when it kept none. A pane narrower than the pages at that zoom, as
        // a split can make, shows them at fit width from this frame, with
        // the same part of them at the top, and a wider one at the note's
        // zoom again.
        if first {
            self.own = self.own.or(Some(self.fit_zoom()));
            self.zoom = self.shown_zoom();
            self.scroll = point(0., 0.);
            // A page asked for before the pages had a pane, as a search hit
            // in a closed PDF does.
            if let Some((ix, _)) = self.went {
                self.show_page(ix, 0., cx);
            }
        } else if self.doc().is_some() {
            self.refit();
        }
        self.clamp_scroll();
        cx.notify();
    }

    // ---- Rendering ----------------------------------------------------

    /// Asks for the renders and texts the view needs, and frees what it
    /// doesn't.
    fn request(&mut self, scale_factor: f32, cx: &mut Context<Self>) {
        let Some(doc) = self.doc() else { return };
        let key = doc.key;
        let (tops, _) = self.tops();
        let (_, view_h) = self.view_size();
        let near = self.pages_near(&tops, view_h);
        let in_view = self.pages_near(&tops, 0.);
        let scale = self.scale() * scale_factor;
        let wants = plan_wants(&doc.pages, near, in_view.clone(), scale, CACHE_BYTES);
        if let Ok(mut wanted) = self.wanted.lock() {
            *wanted = wants.iter().copied().collect();
        }
        if let Ok(mut pages) = self.in_view.lock() {
            *pages = in_view.start as u32..in_view.end as u32;
        }
        let engine = cx.global::<Engine>().clone();
        for want in wants {
            if self.cache.contains_key(&want) {
                self.touch(want);
                continue;
            }
            if !self.requested.insert(want) {
                continue;
            }
            let answer = engine.render(key, want, self.wanted.clone());
            crate::report::PDF_RENDERS_ASKED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            cx.spawn(async move |view, cx| {
                let rendered = answer.recv().await;
                crate::report::PDF_RENDERS_ASKED.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
                let _ = view.update(cx, |view, cx| {
                    view.requested.remove(&want);
                    if view.doc().is_none_or(|doc| doc.key != key) {
                        return;
                    }
                    match rendered {
                        Ok(Ok(rendered)) => {
                            view.keep(want, rendered, cx);
                            cx.notify();
                        }
                        // Skipped while it was out of view, and back since:
                        // the next frame asks again.
                        Ok(Err(why))
                            if why == SKIPPED
                                && view.wanted.lock().is_ok_and(|w| w.contains(&want)) =>
                        {
                            cx.notify()
                        }
                        _ => {}
                    }
                });
            })
            .detach();
        }
        for ix in in_view {
            let page = ix as u32;
            if !self.texts_asked.insert(page) {
                continue;
            }
            let answer = engine.text(key, page, Some(self.in_view.clone()));
            cx.spawn(async move |view, cx| {
                let chars = answer.recv().await;
                let _ = view.update(cx, |view, cx| {
                    if view.doc().is_none_or(|doc| doc.key != key) {
                        return;
                    }
                    match chars {
                        Ok(Ok(chars)) => {
                            view.texts.insert(page, Arc::new(chars));
                            cx.notify();
                        }
                        Ok(Err(why)) if why == SKIPPED => {
                            view.texts_asked.remove(&page);
                            view.ask_again(page, cx);
                        }
                        _ => {}
                    }
                });
            })
            .detach();
        }
    }

    /// Draws again when `page`, whose read was skipped while it was out of
    /// view, is back, so the next frame asks for it again.
    fn ask_again(&self, page: u32, cx: &mut Context<Self>) {
        if self.in_view.lock().is_ok_and(|pages| pages.contains(&page)) {
            cx.notify();
        }
    }

    fn touch(&mut self, want: Want) {
        if let Some(at) = self.order.iter().position(|w| *w == want) {
            self.order.remove(at);
        }
        self.order.push_back(want);
    }

    fn keep(&mut self, want: Want, rendered: Rendered, cx: &mut Context<Self>) {
        let bytes = rendered.bgra.len();
        let Some(pixels) =
            ::image::RgbaImage::from_raw(rendered.width, rendered.height, rendered.bgra)
        else {
            return;
        };
        let image = Arc::new(RenderImage::new(vec![::image::Frame::new(pixels)]));
        PdfReport::rendered(cx, rendered.took);
        // Another width of the same page is stale once this one is here.
        let stale: Vec<Want> = self
            .cache
            .keys()
            .filter(|w| w.0 == want.0 && w.1 != want.1)
            .copied()
            .collect();
        for old in stale {
            self.evict(old);
        }
        self.cache.insert(want, Rendering { image, bytes });
        self.held += bytes;
        self.touch(want);
        let wanted = self.wanted.lock().map(|w| w.clone()).unwrap_or_default();
        while self.held > CACHE_BYTES {
            let Some(oldest) = self.order.iter().find(|w| !wanted.contains(w)).copied() else {
                break;
            };
            self.evict(oldest);
        }
        PdfReport::holds(cx, self.held);
        if self.first_page.is_none() {
            self.first_page = Some(self.opened.elapsed());
            PdfReport::first_page(cx, self.opened.elapsed());
        }
    }

    fn evict(&mut self, want: Want) {
        if let Some(rendering) = self.cache.remove(&want) {
            self.held -= rendering.bytes;
            self.drops.push(rendering.image);
        }
        if let Some(at) = self.order.iter().position(|w| *w == want) {
            self.order.remove(at);
        }
    }

    /// The best render of page `ix`: the one at `width`, else another width
    /// of it, scaled, until the new one comes.
    fn image_of(&self, ix: u32, width: u32) -> Option<Arc<RenderImage>> {
        self.cache.get(&(ix, width)).map_or_else(
            || {
                self.cache
                    .iter()
                    .find(|(w, _)| w.0 == ix)
                    .map(|(_, r)| r.image.clone())
            },
            |r| Some(r.image.clone()),
        )
    }

    // ---- Text ---------------------------------------------------------

    /// The page and the point on it, in points, under `at` in the window.
    fn page_point(&self, at: Point<Pixels>) -> Option<(u32, [f32; 2])> {
        let bounds = self.bounds?;
        let x = f32::from(at.x - bounds.origin.x) + self.scroll.x;
        let y = f32::from(at.y - bounds.origin.y) + self.scroll.y;
        let (tops, _) = self.tops();
        let ix = tops.partition_point(|&top| top <= y).saturating_sub(1);
        let rect = self.page_rect(ix, &tops)?;
        let scale = self.scale();
        Some((
            ix as u32,
            [(x - rect.origin.x) / scale, (y - rect.origin.y) / scale],
        ))
    }

    /// The window position of a point on a page, for the replay's drags.
    pub fn window_point(&self, page: u32, at: [f32; 2]) -> Option<Point<Pixels>> {
        let bounds = self.bounds?;
        let (tops, _) = self.tops();
        let rect = self.page_rect(page as usize, &tops)?;
        let scale = self.scale();
        Some(point(
            bounds.origin.x + px(rect.origin.x + at[0] * scale - self.scroll.x),
            bounds.origin.y + px(rect.origin.y + at[1] * scale - self.scroll.y),
        ))
    }

    /// The character place nearest a point on a page: before a character
    /// when the point is on its left half, after it on its right half.
    fn char_at(&self, page: u32, at: [f32; 2]) -> Option<At> {
        let chars = self.texts.get(&page)?;
        let [x, y] = at;
        let best = chars
            .iter()
            .enumerate()
            .filter(|(_, c)| c.has_box())
            .min_by(|(_, a), (_, b)| distance(a, x, y).total_cmp(&distance(b, x, y)))?;
        let (index, c) = best;
        let after = x > (c.rect[0] + c.rect[2]) / 2.;
        Some(At {
            page,
            index: index + usize::from(after),
        })
    }

    /// The selected text of the pages whose text is here.
    fn selected_text(&self) -> String {
        let Some((a, b)) = self.selection else {
            return String::new();
        };
        let range = (a.min(b), a.max(b));
        let runs: Vec<Run> = (range.0.page..=range.1.page)
            .filter_map(|page| Some(Run::new(page, self.texts.get(&page)?, range)))
            .collect();
        joined(&runs)
    }

    /// Does `then` with the selected text of every page, as it is selected
    /// now: at once when each page's text is here, and otherwise once the
    /// pages that were never in view are read, one after another so the
    /// pages on screen still draw. Their text is let go again, for a long
    /// PDF's is large. A page that can't be read counts as empty. Returns
    /// whether it was done at once.
    fn with_selected(
        &mut self,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Vec<Run>, &mut Context<Self>) + 'static,
    ) -> bool {
        let (Some((a, b)), Some(key)) = (self.selection, self.doc().map(|doc| doc.key)) else {
            return true;
        };
        let range = (a.min(b), a.max(b));
        let pages = range.0.page..=range.1.page;
        if pages.clone().all(|page| self.texts.contains_key(&page)) {
            let runs = pages
                .map(|page| Run::new(page, &self.texts[&page], range))
                .collect();
            then(self, runs, cx);
            return true;
        }
        let here = self.texts.clone();
        let engine = cx.global::<Engine>().clone();
        cx.spawn(async move |view, cx| {
            let mut runs = vec![];
            for page in pages {
                runs.push(match here.get(&page) {
                    Some(chars) => Run::new(page, chars, range),
                    None => match engine.text(key, page, None).recv().await {
                        Ok(Ok(chars)) => Run::new(page, &chars, range),
                        _ => Run::new(page, &[], range),
                    },
                });
            }
            let _ = view.update(cx, |view, cx| {
                // A file closed or opened again meanwhile read as empty.
                if view.doc().is_some_and(|doc| doc.key == key) {
                    then(view, runs, cx);
                }
            });
        })
        .detach();
        false
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        self.with_selected(cx, |_, runs, cx| {
            // Pages with no text, as a scan's, leave the clipboard alone.
            if runs.iter().all(|run| run.text.is_empty()) {
                return;
            }
            let text = joined(&runs);
            PdfReport::copied(cx, &text);
            crate::replay::write_clipboard(ClipboardItem::new_string(text), cx);
        });
    }

    /// Selects every page's text, whether it was read yet or not.
    fn select_all(&mut self, cx: &mut Context<Self>) {
        let Some(doc) = self.doc() else { return };
        let last = doc.pages.len().saturating_sub(1) as u32;
        self.selection = Some((
            At { page: 0, index: 0 },
            At {
                page: last,
                index: usize::MAX,
            },
        ));
        cx.notify();
    }

    /// The middle button autoscrolls, as on a note page and in a browser:
    /// the press leaves the mark, and the pages scroll toward the pointer,
    /// faster the further it goes. Held and dragged, it stops when the
    /// button goes up; clicked, it keeps going until the next press, the
    /// wheel, or `Esc`. A press while it runs only stops it.
    fn middle_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        self.menu = None;
        self.auto = Some(crate::autoscroll::Autoscroll::start(
            event.position,
            true,
            |view: &mut Self| &mut view.auto,
            |view, dx, dy, cx| {
                view.scroll.x += dx;
                view.scroll_by(dy, cx);
            },
            cx,
        ));
        cx.notify();
    }

    /// A right press opens the menu of Copy and Select all, and keeps the
    /// selection it lands in.
    fn right_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        self.menu = Some(event.position);
        cx.notify();
    }

    /// The open right-click menu.
    fn context_menu(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        use crate::context_menu::{MenuRow, menu};
        let at = self.menu?;
        let any = self.selection.is_some_and(|(a, b)| a != b);
        let rows = vec![
            MenuRow::new("pdf-menu-copy", tr("Copy"), |view: &mut Self, _, cx| {
                view.copy(cx)
            })
            .bound(crate::key_sheet::boxed::<PdfCopy>, crate::key_sheet::PDF)
            .enabled(any),
            MenuRow::new(
                "pdf-menu-select-all",
                tr("Select all"),
                |view: &mut Self, _, cx| view.select_all(cx),
            )
            .bound(
                crate::key_sheet::boxed::<PdfSelectAll>,
                crate::key_sheet::PDF,
            ),
        ];
        Some(menu(
            "pdf-menu",
            tr("Edit"),
            at,
            rows,
            theme,
            |view, _| view.menu = None,
            cx,
        ))
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        crate::report::ToolbarReport::pressed(cx, "pdf");
        self.menu = None;
        if event.button != MouseButton::Left {
            window.focus(&self.focus, cx);
            return;
        }
        if let Some(editor) = self.editor.clone() {
            self.sync_editor(cx);
            let took = editor.update(cx, |editor, cx| editor.pdf_press(event, window, cx));
            self.editor_pressed = took;
            if took {
                self.selection = None;
                self.picked = None;
                cx.notify();
                return;
            }
        }
        window.focus(&self.focus, cx);
        self.pressed_at = self.page_point(event.position);
        self.selection = None;
        if let Some((page, at)) = self.page_point(event.position)
            && let Some(at) = self.char_at(page, at)
        {
            self.selection = Some((at, at));
            self.selecting = true;
        }
        cx.notify();
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(auto) = self.auto.as_mut() {
            auto.pointer(event.position);
            return;
        }
        if let Some(editor) = self.editor.clone()
            && (self.editor_pressed || !self.selecting)
        {
            editor.update(cx, |editor, cx| editor.pdf_mouse_move(event, window, cx));
            if self.editor_pressed {
                return;
            }
        }
        if !self.selecting || event.pressed_button != Some(MouseButton::Left) {
            return;
        }
        if let Some((page, at)) = self.page_point(event.position)
            && let Some(head) = self.char_at(page, at)
            && let Some((anchor, _)) = self.selection
        {
            self.selection = Some((anchor, head));
            cx.notify();
        }
    }

    fn mouse_up(&mut self, event: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.button == MouseButton::Middle {
            // Held and dragged away from the mark, autoscroll stops as the
            // button goes up; after a click it keeps going.
            if self
                .auto
                .as_ref()
                .is_some_and(|auto| auto.held_away(event.position))
            {
                self.auto = None;
                cx.notify();
            }
            return;
        }
        if event.button != MouseButton::Left {
            return;
        }
        if std::mem::take(&mut self.editor_pressed) {
            if let Some(editor) = self.editor.clone() {
                editor.update(cx, |editor, cx| editor.pdf_mouse_up(window, cx));
            }
            return;
        }
        let pressed = self.pressed_at.take();
        if self.selecting {
            self.selecting = false;
            if self.selection.is_some_and(|(a, b)| a == b) {
                self.selection = None;
            }
            PdfReport::selected(cx, &self.selected_text());
            cx.notify();
        }
        if self.selection.is_none()
            && let Some((page, at)) = pressed
        {
            self.click(page, at, cx);
        }
    }

    // ---- Find ---------------------------------------------------------

    pub fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.find.is_none() {
            let field = cx.new(|cx| {
                TextField::new(tx("Find in the PDF"), cx)
                    .named(tx("Find"))
                    .compact()
            });
            cx.subscribe(&field, |view, _, Edited(text), cx| {
                if let Some(find) = &mut view.find {
                    find.query = text.to_string();
                }
                view.refind(cx);
            })
            .detach();
            cx.subscribe_in(&field, window, |view, field, _: &Submitted, window, cx| {
                view.step_match(true, cx);
                window.focus(&field.focus_handle(cx), cx);
            })
            .detach();
            cx.subscribe_in(&field, window, |view, _, _: &Cancelled, window, cx| {
                view.find = None;
                window.focus(&view.focus, cx);
                cx.notify();
            })
            .detach();
            self.find = Some(Find {
                field,
                query: String::new(),
                texts: None,
                matches: vec![],
                current: None,
            });
            if let Some(doc) = self.doc() {
                let key = doc.key;
                let answer = cx.global::<Engine>().all_text(key);
                cx.spawn(async move |view, cx| {
                    let Ok(Ok(pages)) = answer.recv().await else {
                        return;
                    };
                    let _ = view.update(cx, |view, cx| {
                        if let Some(find) = &mut view.find {
                            find.texts = Some(Arc::new(pages));
                        }
                        view.refind(cx);
                    });
                })
                .detach();
            }
        }
        if let Some(find) = &self.find {
            window.focus(&find.field.focus_handle(cx), cx);
        }
        cx.notify();
    }

    fn refind(&mut self, cx: &mut Context<Self>) {
        let Some(find) = &mut self.find else { return };
        find.matches.clear();
        find.current = None;
        let query = find.query.trim().to_lowercase();
        if let (Some(texts), false) = (&find.texts, query.is_empty()) {
            for (page, text) in texts.iter().enumerate() {
                let text = text.to_lowercase();
                let count = text.matches(&query).count();
                find.matches.extend((0..count).map(|n| (page as u32, n)));
            }
        }
        let count = find.matches.len();
        let query = find.query.clone();
        PdfReport::found(cx, &query, count);
        if count > 0 {
            self.go_to_match(0, cx);
        }
        cx.notify();
    }

    fn step_match(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Some(find) = &self.find else { return };
        let count = find.matches.len();
        if count == 0 {
            return;
        }
        let next = match (find.current, forward) {
            (None, _) => 0,
            (Some(at), true) => (at + 1) % count,
            (Some(at), false) => (at + count - 1) % count,
        };
        self.go_to_match(next, cx);
    }

    fn go_to_match(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(find) = &mut self.find else { return };
        find.current = Some(ix);
        let (page, _) = find.matches[ix];
        let query = find.query.clone();
        PdfReport::match_shown(cx, &query, page);
        let (tops, _) = self.tops();
        let (_, view_h) = self.view_size();
        let shown = self.pages_near(&tops, 0.);
        let rects = self.match_rects();
        let at = rects
            .iter()
            .find(|(_, current)| *current)
            .map(|(rect, _)| rect.origin.y);
        match at {
            Some(y) if y >= self.scroll.y && y < self.scroll.y + view_h - 40. => {}
            Some(y) => {
                self.scroll.y = y - view_h / 3.;
                self.clamp_scroll();
            }
            None if !shown.contains(&(page as usize)) => {
                self.show_page(page as usize, 0., cx);
            }
            None => {}
        }
        // The match's page is the one gone to, however little of it shows.
        self.went = Some((page as usize, self.scroll.y));
        cx.notify();
    }

    /// Each match's box on the pages whose text is here, in the stacked
    /// pages, and whether it is the current match.
    fn match_rects(&self) -> Vec<(Bounds<f32>, bool)> {
        let Some(find) = &self.find else {
            return vec![];
        };
        let query: Vec<char> = find.query.trim().to_lowercase().chars().collect();
        if query.is_empty() {
            return vec![];
        }
        let (tops, _) = self.tops();
        let mut rects = vec![];
        let current = find.current.map(|ix| find.matches[ix]);
        for (&page, chars) in &self.texts {
            let Some(rect) = self.page_rect(page as usize, &tops) else {
                continue;
            };
            let lower: Vec<char> = chars
                .iter()
                .map(|c| c.c.to_lowercase().next().unwrap_or(c.c))
                .collect();
            let mut nth = 0;
            let mut at = 0;
            while at + query.len() <= lower.len() {
                if lower[at..at + query.len()] == query[..] {
                    let is_current = current == Some((page, nth));
                    for c in &chars[at..at + query.len()] {
                        if c.has_box() {
                            rects.push((self.char_rect(c, rect), is_current));
                        }
                    }
                    nth += 1;
                    at += query.len();
                } else {
                    at += 1;
                }
            }
        }
        rects
    }

    fn char_rect(&self, c: &TextChar, page: Bounds<f32>) -> Bounds<f32> {
        let scale = self.scale();
        Bounds {
            origin: point(
                page.origin.x + c.rect[0] * scale,
                page.origin.y + c.rect[1] * scale,
            ),
            size: size(
                (c.rect[2] - c.rect[0]) * scale,
                (c.rect[3] - c.rect[1]) * scale,
            ),
        }
    }

    fn selection_rects(&self) -> Vec<Bounds<f32>> {
        let Some((a, b)) = self.selection else {
            return vec![];
        };
        let (from, to) = (a.min(b), a.max(b));
        let (tops, _) = self.tops();
        let mut rects = vec![];
        for (&page, chars) in &self.texts {
            if page < from.page || page > to.page {
                continue;
            }
            let Some(rect) = self.page_rect(page as usize, &tops) else {
                continue;
            };
            let start = if page == from.page { from.index } else { 0 };
            let end = if page == to.page {
                to.index
            } else {
                chars.len()
            };
            for c in chars[start.min(chars.len())..end.min(chars.len())].iter() {
                if c.has_box() {
                    rects.push(self.char_rect(c, rect));
                }
            }
        }
        rects
    }

    // ---- Files --------------------------------------------------------

    /// **Locate**: the picked file is taken at once when it holds the bytes
    /// Flumen last saw, and asked about when it doesn't.
    pub fn locate(&mut self, path: std::path::PathBuf, cx: &mut Context<Self>) {
        let reading = cx
            .background_executor()
            .spawn(async move { read_file(&path) });
        cx.spawn(async move |view, cx| {
            let read = reading.await;
            let _ = view.update(cx, |view, cx| {
                let (seen, bytes) = match read {
                    Ok(read) => read,
                    Err(error) => {
                        view.notice = Some(match error.kind() {
                            std::io::ErrorKind::FileTooLarge => {
                                trf!("That file can’t open: {error}.", error = error).into()
                            }
                            _ => tr("That file can’t be read.").into(),
                        });
                        cx.notify();
                        return;
                    }
                };
                let space = view.space;
                let located = view.library.update(cx, |library, _| {
                    library.locate_pdf(space, seen.clone(), false)
                });
                PdfReport::located(cx, located.ok());
                match located {
                    Ok(Located::Taken) => {
                        view.notice = None;
                        view.open_bytes(seen, bytes, false, cx);
                    }
                    Ok(Located::Changed) => view.state = State::Confirm { seen, bytes },
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn confirm_locate(&mut self, take: bool, cx: &mut Context<Self>) {
        let State::Confirm { seen, bytes } = std::mem::replace(&mut self.state, State::Reading)
        else {
            return;
        };
        if !take {
            let path = self
                .file(cx)
                .map(|f| f.path().to_owned())
                .unwrap_or_default();
            self.state = State::Missing { path };
            cx.notify();
            return;
        }
        let space = self.space;
        let taken = self.library.update(cx, |library, _| {
            library.locate_pdf(space, seen.clone(), true)
        });
        PdfReport::located(cx, taken.ok());
        self.notice = Some(tr("Flumen now opens the file you picked.").into());
        self.open_bytes(seen, bytes, true, cx);
    }

    fn pick_locate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = super::pick_pdf(window, cx);
        cx.spawn(async move |view, cx| {
            if let Some(Ok(path)) = picked.await {
                let _ = view.update(cx, |view, cx| view.locate(path, cx));
            }
        })
        .detach();
    }

    fn remove(&mut self, cx: &mut Context<Self>) {
        let space = self.space;
        let now = Clock::now(cx);
        self.library.update(cx, |library, cx| {
            library.trash_space(space, now);
            cx.notify();
        });
    }

    /// The `...` menu's **Locate**: the file in Explorer, or, when it is no
    /// longer where Flumen last saw it, a picker for where it went.
    pub fn locate_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(file) = self.file(cx) else { return };
        // A kept copy lives in Flumen's own folder. Re-linking it to another
        // file would leave its marks on the wrong PDF and orphan the copy.
        if file.is_kept() {
            return;
        }
        let path = std::path::PathBuf::from(file.path());
        if path.is_file() {
            cx.reveal_path(&path);
        } else {
            self.pick_locate(window, cx);
        }
    }

    /// The `...` menu's **Open with**: Windows asks which app opens the
    /// file. Only a file that is where Flumen last saw it.
    pub fn open_with(&mut self, cx: &mut Context<Self>) {
        let Some(file) = self.file(cx) else { return };
        if file.is_kept() {
            return;
        }
        let path = std::path::PathBuf::from(file.path());
        if !path.is_file() {
            self.notice =
                Some(tr("The file isn’t where Flumen last saw it. Locate it first.").into());
            cx.notify();
            return;
        }
        // From System32 by full path, so a rundll32.exe beside Flumen's own
        // exe or in the working folder is never the one that runs.
        let system = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
        let rundll = std::path::Path::new(&system)
            .join("System32")
            .join("rundll32.exe");
        let spawned = std::process::Command::new(rundll)
            .arg("shell32.dll,OpenAs_RunDLL")
            .arg(&path)
            .spawn();
        if spawned.is_err() {
            cx.open_with_system(&path);
        }
    }

    pub fn keep_copy(&mut self, cx: &mut Context<Self>) {
        let space = self.space;
        let library = self.library.clone();
        super::keep_copy(space, library, cx);
        self.notice = Some(tr("Flumen keeps a copy of this PDF now.").into());
        cx.notify();
    }

    pub fn snapshot(&self, cx: &App) -> String {
        let (tops, _) = self.tops();
        let shown = self.pages_near(&tops, 0.);
        let find = self.find.as_ref().map_or(String::new(), |find| {
            format!(
                " find={:?} matches={} current={}",
                find.query,
                find.matches.len(),
                find.current.map_or("-".into(), |c| c.to_string())
            )
        });
        let name = self
            .library
            .read(cx)
            .space(self.space)
            .and_then(|s| s.title().map(|t| t.as_str().to_owned()))
            .unwrap_or_default();
        format!(
            "pdf-view space={:?} state={} pages={} zoom={:.3} fit={} own={:.3} fitted={} scroll={:.0} scroll-x={:.0} most-x={:.0} shown={}..{} rendered={} held-mb={:.1} autoscroll={} selection={:?} notice={:?}{find}{} page={}",
            name,
            self.state.name(),
            self.doc().map_or(0, |d| d.pages.len()),
            self.zoom,
            self.fit,
            self.own.unwrap_or(self.zoom),
            self.fitted(),
            self.scroll.y,
            self.scroll.x,
            (self.content_width() - self.view_size().0).max(0.),
            shown.start,
            shown.end,
            self.cache.len(),
            self.held as f64 / 1_048_576.,
            self.auto.is_some(),
            self.selected_text(),
            self.notice.as_deref().unwrap_or(""),
            self.marks_snapshot(cx),
            self.page_at().map_or("-".into(), |ix| (ix + 1).to_string()),
        )
    }
}

/// The renders to ask for: each page in `near` at `scale` device pixels
/// per point, those in view first and then the nearest, for as long as
/// their pixels fit in `budget` bytes. What doesn't fit stays a blank sheet
/// until a scroll brings it nearer, so even thousands of thin pages in
/// view at once can't hold more than the cache, which never lets a wanted
/// render go. The first page always comes.
pub(super) fn plan_wants(
    pages: &[PageSize],
    near: std::ops::Range<usize>,
    in_view: std::ops::Range<usize>,
    scale: f32,
    budget: usize,
) -> Vec<Want> {
    let away = |ix: usize| {
        if in_view.contains(&ix) {
            0
        } else if ix < in_view.start {
            in_view.start - ix
        } else {
            ix + 1 - in_view.end
        }
    };
    let mut order: Vec<usize> = near.filter(|ix| *ix < pages.len()).collect();
    order.sort_by_key(|ix| away(*ix));
    let mut wants = vec![];
    let mut total: u64 = 0;
    for ix in order {
        let page = pages[ix];
        let width = (page.width * scale).round().max(1.) as u32;
        let (w, h) = super::engine::render_size(width, page.height / page.width.max(1.));
        let bytes = u64::from(w) * u64::from(h) * 4;
        if !wants.is_empty() && total + bytes > budget as u64 {
            break;
        }
        total += bytes;
        wants.push((ix as u32, width));
    }
    wants
}

/// The page a view is at, from 0, of pages that each start and are as tall
/// as `spans` says: the one that fills most of the `view` from `top` down,
/// the first of equals. At the very top it is the first page, and at the
/// end of the `whole` the last.
pub(super) fn page_in_view(spans: &[(f32, f32)], top: f32, view: f32, whole: f32) -> Option<usize> {
    let last = spans.len().checked_sub(1)?;
    if top <= 0.5 {
        return Some(0);
    }
    if top >= whole - view - 0.5 {
        return Some(last);
    }
    let first = spans
        .partition_point(|&(at, _)| at <= top)
        .saturating_sub(1);
    let mut best = (first, 0.);
    for (ix, &(at, tall)) in spans.iter().enumerate().skip(first) {
        if at >= top + view {
            break;
        }
        let shown = (at + tall).min(top + view) - at.max(top);
        if shown > best.1 + 0.5 {
            best = (ix, shown);
        }
    }
    Some(best.0)
}

/// The page, from 0, that `typed` names in a PDF of `count` pages: a whole
/// number outside it is the nearest page, and anything else names none.
pub(super) fn typed_page(typed: &str, count: usize) -> Option<usize> {
    let last = count.checked_sub(1)?;
    let typed = typed.trim();
    let digits = typed.strip_prefix(['+', '-']).unwrap_or(typed);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if typed.starts_with('-') {
        return Some(0);
    }
    // Too many digits for a number is past the last page too.
    let page = digits.parse::<usize>().unwrap_or(usize::MAX);
    Some(page.saturating_sub(1).min(last))
}

fn distance(c: &TextChar, x: f32, y: f32) -> f32 {
    let dx = if x < c.rect[0] {
        c.rect[0] - x
    } else if x > c.rect[2] {
        x - c.rect[2]
    } else {
        0.
    };
    let dy = if y < c.rect[1] {
        c.rect[1] - y
    } else if y > c.rect[3] {
        y - c.rect[3]
    } else {
        0.
    };
    // A point beside a line stays on that line before another.
    dx + dy * 4.
}

impl Focusable for PdfView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// What one frame paints, in the stacked pages' coordinates.
struct Frame {
    pages: Vec<(Bounds<f32>, Option<Arc<RenderImage>>)>,
    highlights: Vec<(Bounds<f32>, Hsla)>,
    scroll: Point<f32>,
    drops: Vec<Arc<RenderImage>>,
    /// The pane's bounds the pages were placed for.
    laid_out: Option<Bounds<Pixels>>,
}

impl Render for PdfView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let started = Instant::now();
        // Scrolling redraws only the pages, so the bar settles here too.
        self.settle_bar(self.bar_held, window, cx);
        self.follow_marks(cx);
        let page = self.page_at();
        if let (true, Some(ix), Some(doc)) = (page != self.page_said, page, self.doc()) {
            let shown = self.bar_slide.away() == 0.;
            PdfReport::page_shown(cx, ix + 1, doc.pages.len(), shown);
        }
        self.page_said = page;
        self.settle_label(page, window, cx);
        let theme = *cx.global::<Theme>();
        let body = match &self.state {
            State::Ready(_) => self.pages(window, cx),
            State::Reading => message(tr("Opening the PDF."), None, &theme),
            State::Failed(reason) => message(
                tr("This PDF can’t be opened"),
                Some(reason.clone().into()),
                &theme,
            ),
            State::Missing { path } => self.missing(path.clone(), &theme, cx),
            State::Confirm { seen, .. } => self.confirm(seen.path.clone(), &theme, cx),
        };
        let bar = self.bar(&theme, window, cx);
        let zoom_menu = self.zoom_menu.then(|| {
            crate::editor::zoom_dialog(
                self.zoom,
                false,
                &theme,
                window,
                cx,
                |view, zoom, window, cx| {
                    view.zoom_menu = false;
                    match zoom {
                        Some(zoom) => view.set_zoom(zoom, false, cx),
                        None => view.fit_width(cx),
                    }
                    window.focus(&view.focus, cx);
                },
                |view, _, cx| {
                    view.zoom_menu = false;
                    cx.notify();
                },
            )
        });
        let element = div()
            .id("pdf-view")
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .role(Role::Document)
            .aria_label("PDF")
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .bg(theme.well_2)
            .on_action(cx.listener(|v, _: &PdfZoomIn, _, cx| v.zoom_by(ZOOM_STEP, cx)))
            .on_action(cx.listener(|v, _: &PdfZoomOut, _, cx| v.zoom_by(1. / ZOOM_STEP, cx)))
            .on_action(cx.listener(|v, _: &PdfFitWidth, _, cx| v.fit_width(cx)))
            .on_action(cx.listener(|v, _: &PdfFind, w, cx| v.open_find(w, cx)))
            .on_action(cx.listener(|v, _: &PdfGoToPage, w, cx| v.open_page_field(w, cx)))
            .on_action(cx.listener(|v, _: &PdfCopy, _, cx| v.copy(cx)))
            .on_action(cx.listener(|v, _: &PdfSelectAll, _, cx| v.select_all(cx)))
            .on_action(cx.listener(|v, _: &crate::editor::Undo, w, cx| {
                v.press_history(crate::editor::PaneDoes::Undo, w, cx)
            }))
            .on_action(cx.listener(|v, _: &crate::editor::Redo, w, cx| {
                v.press_history(crate::editor::PaneDoes::Redo, w, cx)
            }))
            .on_action(cx.listener(|v, _: &PdfPageDown, _, cx| {
                let (_, h) = v.view_size();
                v.scroll_by(h * 0.9, cx)
            }))
            .on_action(cx.listener(|v, _: &PdfPageUp, _, cx| {
                let (_, h) = v.view_size();
                v.scroll_by(-h * 0.9, cx)
            }))
            .on_action(cx.listener(|v, _: &PdfLineDown, _, cx| v.scroll_by(WHEEL_LINE * 2., cx)))
            .on_action(cx.listener(|v, _: &PdfLineUp, _, cx| v.scroll_by(-WHEEL_LINE * 2., cx)))
            .on_action(
                cx.listener(|v, _: &PdfLineLeft, _, cx| v.scroll_across(-WHEEL_LINE * 2., cx)),
            )
            .on_action(
                cx.listener(|v, _: &PdfLineRight, _, cx| v.scroll_across(WHEEL_LINE * 2., cx)),
            )
            .on_action(cx.listener(|v, _: &PdfTop, _, cx| v.scroll_by(-f32::MAX / 4., cx)))
            .on_action(cx.listener(|v, _: &PdfBottom, _, cx| v.scroll_by(f32::MAX / 4., cx)))
            .on_action(cx.listener(|v, _: &PdfNextMatch, _, cx| v.step_match(true, cx)))
            .on_action(cx.listener(|v, _: &PdfPrevMatch, _, cx| v.step_match(false, cx)))
            // The menu bar's actions, where the system has one.
            .when(platform::MENU_BAR, |view| {
                view.on_action(cx.listener(|v, _: &e::Copy, _, cx| v.copy(cx)))
                    .on_action(cx.listener(|v, _: &e::SelectAll, _, cx| v.select_all(cx)))
                    .on_action(cx.listener(|v, _: &e::FindInNote, w, cx| v.open_find(w, cx)))
                    .on_action(cx.listener(|v, _: &e::FindNext, _, cx| v.step_match(true, cx)))
                    .on_action(cx.listener(|v, _: &e::FindPrev, _, cx| v.step_match(false, cx)))
            })
            .on_action(cx.listener(|v, _: &PdfEscape, _, cx| {
                let took = std::mem::take(&mut v.zoom_menu)
                    || v.auto.take().is_some()
                    || v.menu.take().is_some()
                    || v.find.take().is_some()
                    || v.picked.take().is_some()
                    || v.selection.take().is_some();
                // With nothing to cancel, History around the PDF takes it.
                if !took && v.in_history {
                    cx.propagate();
                }
                cx.notify();
            }))
            .on_action(cx.listener(|v, _: &PdfSave, w, cx| v.save(false, w, cx)))
            .on_action(cx.listener(|v, _: &PdfDraw, w, cx| v.toggle_draw(w, cx)))
            .on_action(cx.listener(|v, _: &PdfSaveCopy, w, cx| v.save_copy(w, cx)))
            .on_action(cx.listener(|v, _: &PdfDeletePicked, w, cx| v.delete_picked(w, cx)))
            .on_action(cx.listener(|v, _: &crate::editor::ZoomIn, _, cx| v.zoom_by(ZOOM_STEP, cx)))
            .on_action(
                cx.listener(|v, _: &crate::editor::ZoomOut, _, cx| v.zoom_by(1. / ZOOM_STEP, cx)),
            )
            .on_action(cx.listener(|v, _: &crate::editor::ZoomReset, _, cx| v.fit_width(cx)))
            .child(body)
            .children(bar)
            .children(zoom_menu);
        PdfReport::frame_work(cx, started.elapsed());
        element
    }
}

impl PdfView {
    /// The pages near the view, where they sit in the stacked pages, and
    /// the best render of each.
    fn placed_pages(&self, scale_factor: f32) -> Vec<(Bounds<f32>, Option<Arc<RenderImage>>)> {
        let (tops, _) = self.tops();
        let (_, view_h) = self.view_size();
        let near = self.pages_near(&tops, view_h / 2.);
        let scale = self.scale() * scale_factor;
        near.filter_map(|ix| {
            let rect = self.page_rect(ix, &tops)?;
            let page = self.doc()?.pages[ix];
            let width = (page.width * scale).round().max(1.) as u32;
            Some((rect, self.image_of(ix as u32, width)))
        })
        .collect()
    }

    /// What the pages' paint draws, placed for the pane's bounds in this
    /// frame, which `set_bounds` has just taken. A pane that narrows or
    /// widens, as a split does, places its pages, highlights, and marks
    /// for its new width in the same frame, while older renders stand in
    /// scaled until the sharp ones come.
    fn frame(&mut self, scale_factor: f32, cx: &mut Context<Self>) -> Frame {
        let theme = *cx.global::<Theme>();
        self.sync_editor(cx);
        self.request(scale_factor, cx);
        self.request_foreign(cx);
        let pages = self.placed_pages(scale_factor);
        let mut highlights: Vec<(Bounds<f32>, Hsla)> = self
            .selection_rects()
            .into_iter()
            .map(|r| (r, rgba(SELECTION).into()))
            .collect();
        highlights.splice(0..0, self.markup_rects(&theme, cx));
        highlights.extend(
            self.match_rects()
                .into_iter()
                .map(|(r, current)| (r, rgba(if current { CURRENT_MATCH } else { MATCH }).into())),
        );
        highlights.extend(self.picked_rects(&theme, cx));
        Frame {
            pages,
            highlights,
            scroll: self.scroll,
            drops: std::mem::take(&mut self.drops),
            laid_out: self.bounds,
        }
    }

    fn pages(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = *cx.global::<Theme>();
        let ready = self
            .placed_pages(window.scale_factor())
            .first()
            .is_some_and(|(_, image)| image.is_some());
        let view = cx.entity();
        let surface = canvas(
            move |bounds, window, cx| {
                view.update(cx, |view, cx| {
                    view.set_bounds(bounds, cx);
                    view.frame(window.scale_factor(), cx)
                })
            },
            move |bounds, frame, window, cx| {
                let started = Instant::now();
                // The design's page: paper on the fainter well, lifted by
                // the small shadow.
                let lift = theme.shadow(1);
                for image in frame.drops {
                    let _ = window.drop_image(image);
                }
                let origin = bounds.origin;
                let at = |r: Bounds<f32>| Bounds {
                    origin: point(
                        origin.x + px(r.origin.x - frame.scroll.x),
                        origin.y + px(r.origin.y - frame.scroll.y),
                    ),
                    size: size(px(r.size.width), px(r.size.height)),
                };
                window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
                    for (rect, image) in frame.pages {
                        let rect = at(rect);
                        window.paint_drop_shadows(rect, Corners::default(), &lift);
                        window.paint_quad(fill(rect, gpui::white()));
                        if let Some(image) = image {
                            let _ =
                                window.paint_image(rect, rect, Corners::default(), image, 0, false);
                        }
                    }
                    for (rect, color) in frame.highlights {
                        window.paint_quad(fill(at(rect), color));
                    }
                });
                PdfReport::painted(cx, started.elapsed());
                crate::report::SplitReport::pdf_painted(cx, frame.laid_out != Some(bounds));
            },
        )
        .size_full();
        div()
            .id("pdf-pages")
            .relative()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .cursor_text()
            .on_scroll(cx.listener(|view, event: &ScrollEvent, _, cx| {
                // The wheel stops autoscroll, as a browser's does.
                if view.auto.take().is_some() {
                    cx.notify();
                    return;
                }
                let delta = event.delta.pixel_delta(px(WHEEL_LINE));
                if command_held(&event.modifiers) {
                    let notches = match event.delta {
                        ScrollDelta::Lines(lines) => lines.y,
                        ScrollDelta::Pixels(p) => f32::from(p.y) / WHEEL_LINE,
                    };
                    if notches != 0. {
                        view.zoom_by(ZOOM_STEP.powf(notches.signum()), cx);
                    }
                    return;
                }
                // GPUI's Windows backend reports `Shift`+wheel as a sideways
                // turn; a `Shift`ed turn that came in upright turns here.
                let (dx, dy) = match event.modifiers.shift && delta.x == px(0.) {
                    true => (delta.y, px(0.)),
                    false => (delta.x, delta.y),
                };
                view.scroll.x -= f32::from(dx);
                view.scroll_by(-f32::from(dy), cx);
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            // The pointer at the pane's top brings the page bar back.
            .on_mouse_move(cx.listener(|view, event: &gpui::MouseMoveEvent, _, cx| {
                view.point_bar(event.position.y, cx)
            }))
            // While autoscroll runs, any press only stops it.
            .capture_any_mouse_down(cx.listener(|view, _, _, cx| {
                if view.auto.take().is_some() {
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .on_mouse_down(MouseButton::Middle, cx.listener(Self::middle_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::right_down))
            .child(surface)
            .child(self.follow_pointer(cx))
            .children(self.marks_layer())
            .child(self.page_bar(cx))
            .child(self.sideways_bar(cx))
            .child(probe("pdf-view", 0))
            .children(self.context_menu(&theme, cx))
            .children(self.auto.as_ref().map(|auto| auto.mark(&theme)))
            .children(ready.then(|| probe("pdf-ready", 0)))
            .children(self.bar_strip(&theme, cx))
            .child(self.foot(&theme, cx))
            .into_any_element()
    }

    /// The page bar's ground over the pages' top in the Dock style: the
    /// sheet with a hairline under it, which the pages scroll beneath and
    /// the bar's controls sit on. It slides up out of the pane as the pages
    /// scroll down.
    fn bar_strip(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        (!self.in_history && !crate::theme::ribbon()).then(|| {
            div()
                .id("pdf-bar-strip")
                .occlude()
                .absolute()
                .top(px(-self.bar_shift()))
                // Under the bar the pointer keeps it shown.
                .on_mouse_move(cx.listener(|view, _: &gpui::MouseMoveEvent, _, cx| {
                    if view.bar_slide.point(true) {
                        cx.notify();
                    }
                }))
                .left_0()
                .right_0()
                .h(px(crate::editor::PAGE_BAR))
                .bg(theme.sheet)
                .border_b_1()
                .border_color(theme.line)
                .into_any_element()
        })
    }

    /// **Save to file**, at the left of the page bar's history only while
    /// the file is behind what Flumen holds. `Ctrl+S` and the `...` menu
    /// save too.
    fn save_chip(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let behind = self.library.read(cx).pdf_behind(self.space);
        if !behind || self.saving == annotate::Saving::Changed {
            return None;
        }
        let busy = self.saving == annotate::Saving::Busy;
        // The design's small default button with the save icon.
        Some(
            crate::ui::button_frame(
                keys::tab_stop(
                    div().id("pdf-save").occlude(),
                    Role::Button,
                    crate::key_sheet::tip(
                        tr("Save to file"),
                        &[crate::key_sheet::Way::Bound(
                            crate::key_sheet::boxed::<PdfSave>,
                            crate::key_sheet::PDF,
                        )],
                        cx,
                    ),
                    theme,
                ),
                crate::ui::Kind::Default,
                crate::ui::Size::Small,
                true,
                theme,
            )
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|view, _, window, cx| view.save(false, window, cx)))
            .child(
                div()
                    .relative()
                    .flex_none()
                    .text_color(theme.ink_3)
                    .child(crate::ui::glyph(
                        crate::editor::icons::menu::SAVE,
                        crate::ui::ICON_SM,
                    ))
                    .child(probe("pdf-behind", 0)),
            )
            .child(if busy {
                tr("Saving\u{2026}")
            } else {
                tr("Save to file")
            })
            .child(probe("pdf-save", 0))
            .into_any_element(),
        )
    }

    /// What floats over the pages' foot while it applies: the find field,
    /// a notice, and the buttons for marking selected text, a picked
    /// markup, or a save that asks first. Save, Save a copy, and Keep a copy
    /// in Flumen moved to the `...` menu and the Save chip.
    fn bar(
        &self,
        theme: &Theme,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        self.file(cx)?;
        let ready = matches!(self.state, State::Ready(_));
        let hover = theme.hover;
        let find = self.find.as_ref().map(|find| {
            let count = match (find.texts.is_some(), find.matches.len(), find.current) {
                (false, _, _) => tr("Reading the text").to_owned(),
                (true, 0, _) if find.query.trim().is_empty() => String::new(),
                (true, 0, _) => tr("No matches").to_owned(),
                (true, n, Some(at)) => trf!("{at} of {count}", at = at + 1, count = n),
                (true, n, None) => trn!("{count} match", "{count} matches", n),
            };
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .key_context("PdfFind")
                .child(div().w(px(200.)).child(find.field.clone()))
                .child(
                    div()
                        .relative()
                        .text_size(px(12.))
                        .text_color(theme.muted)
                        .child(count)
                        .child(probe("pdf-find-count", 0)),
                )
                .child(
                    keys::tab_stop(
                        div().id("pdf-find-close"),
                        Role::Button,
                        tr("Close find"),
                        theme,
                    )
                    .relative()
                    .size(px(22.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.))
                    .text_color(theme.ink_3)
                    .hover(move |s| s.bg(hover))
                    .cursor_pointer()
                    .on_click(cx.listener(|view, _, window, cx| {
                        view.find = None;
                        window.focus(&view.focus, cx);
                        cx.notify();
                    }))
                    .child(crate::ui::glyph(
                        crate::editor::icons::CLOSE,
                        crate::ui::ICON_SM,
                    ))
                    .child(probe("pdf-find-close", 0)),
                )
        });
        let notice = self.notice.clone().map(|text| {
            div()
                .relative()
                .flex()
                .items_center()
                .gap(px(6.))
                .text_size(px(12.))
                .text_color(theme.muted)
                .child(crate::ui::says(div().id("pdf-notice-text"), text.clone()).child(text))
                .child(probe("pdf-notice", 0))
                .child(
                    keys::tab_stop(
                        div().id("pdf-notice-close"),
                        Role::Button,
                        tr("Dismiss"),
                        theme,
                    )
                    .relative()
                    .size(px(18.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.))
                    .text_color(theme.ink_3)
                    .hover(move |s| s.bg(hover))
                    .cursor_pointer()
                    .on_click(cx.listener(|view, _, _, cx| {
                        view.notice = None;
                        cx.notify();
                    }))
                    .child(crate::ui::glyph(
                        crate::editor::icons::CLOSE,
                        crate::ui::ICON_SM,
                    )),
                )
        });
        let marking = ready.then(|| self.marking_row(theme, cx)).flatten();
        if find.is_none() && notice.is_none() && marking.is_none() {
            return None;
        }
        // Over the Dock, which sits 16 px up and is 52 px tall, so the
        // find field shows above it.
        let bottom = match crate::theme::ribbon() || self.in_history {
            true => 40.,
            false => 80.,
        };
        Some(
            div()
                .absolute()
                .bottom(px(bottom))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .px(px(56.))
                .child(
                    div()
                        .occlude()
                        .flex()
                        .flex_shrink(1.)
                        .min_w_0()
                        .min_h(px(36.))
                        .py(px(3.))
                        .px(px(10.))
                        .gap(px(10.))
                        .items_center()
                        .rounded(px(11.))
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.raised)
                        .shadow_md()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .children(find)
                        .children(marking)
                        .children(notice.map(|notice| div().min_w_0().child(notice))),
                )
                .into_any_element(),
        )
    }

    fn missing(&self, path: String, theme: &Theme, cx: &mut Context<Self>) -> gpui::AnyElement {
        let hover = theme.hover;
        let button = |id: &'static str, label: &'static str| {
            keys::tab_stop(div().id(id), Role::Button, label, theme)
                .relative()
                .px(px(14.))
                .py(px(6.))
                .rounded(px(8.))
                .border_1()
                .border_color(theme.border)
                .bg(theme.surface)
                .text_size(px(13.))
                .hover(move |s| s.bg(hover))
                .child(label)
                .child(probe(id, 0))
        };
        let why: SharedString = trf!(
            "Flumen links to {path}, and nothing is there now. Locate finds it again; \
             its tags and links stay.",
            path = path
        )
        .into();
        div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .items_center()
            .justify_center()
            .gap(px(8.))
            .child(probe("pdf-missing", 0))
            .child(div().text_size(px(18.)).child(tr("File not found")))
            .child(
                crate::ui::says(
                    div().id("pdf-missing-text"),
                    spoken(tr("File not found"), &why),
                )
                .max_w(px(480.))
                .text_size(px(13.))
                .text_color(theme.muted)
                .child(why),
            )
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(
                        button("pdf-locate", tr("Locate…"))
                            .cursor_pointer()
                            .on_click(cx.listener(|view, _, w, cx| view.pick_locate(w, cx))),
                    )
                    .child(
                        button("pdf-remove", tr("Remove"))
                            .cursor_pointer()
                            .on_click(cx.listener(|view, _, _, cx| view.remove(cx))),
                    ),
            )
            .into_any_element()
    }

    fn confirm(&self, path: String, theme: &Theme, cx: &mut Context<Self>) -> gpui::AnyElement {
        let hover = theme.hover;
        let button = |id: &'static str, label: &'static str| {
            keys::tab_stop(div().id(id), Role::Button, label, theme)
                .relative()
                .px(px(14.))
                .py(px(6.))
                .rounded(px(8.))
                .border_1()
                .border_color(theme.border)
                .bg(theme.surface)
                .text_size(px(13.))
                .hover(move |s| s.bg(hover))
                .child(label)
                .child(probe(id, 0))
        };
        let why: SharedString = trf!(
            "{path} holds other pages than the PDF Flumen last saw. Use it for this \
             note anyway?",
            path = path
        )
        .into();
        div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .items_center()
            .justify_center()
            .gap(px(8.))
            .child(probe("pdf-confirm", 0))
            .child(
                div()
                    .text_size(px(18.))
                    .child(tr("This isn’t the same file")),
            )
            .child(
                crate::ui::says(
                    div().id("pdf-confirm-text"),
                    spoken(tr("This isn’t the same file"), &why),
                )
                .max_w(px(480.))
                .text_size(px(13.))
                .text_color(theme.muted)
                .child(why),
            )
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(
                        button("pdf-confirm-use", tr("Use this file"))
                            .cursor_pointer()
                            .on_click(cx.listener(|view, _, _, cx| view.confirm_locate(true, cx))),
                    )
                    .child(
                        button("pdf-confirm-cancel", tr("Cancel"))
                            .cursor_pointer()
                            .on_click(cx.listener(|view, _, _, cx| view.confirm_locate(false, cx))),
                    ),
            )
            .into_any_element()
    }
}

/// A message's title and what it says under it, as a screen reader hears
/// them.
fn spoken(title: &str, note: &str) -> SharedString {
    format!("{title}\n{note}").into()
}

fn message(title: &'static str, note: Option<SharedString>, theme: &Theme) -> gpui::AnyElement {
    let said = match &note {
        Some(note) => spoken(title, note),
        None => title.into(),
    };
    crate::ui::says(div().id("pdf-message-text"), said)
        .relative()
        .flex()
        .flex_col()
        .flex_1()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .child(probe("pdf-message", 0))
        .child(div().text_size(px(18.)).child(title))
        .children(note.map(|note| {
            div()
                .max_w(px(480.))
                .text_size(px(13.))
                .text_color(theme.muted)
                .child(note)
        }))
        .into_any_element()
}
