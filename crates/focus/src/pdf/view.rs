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

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use focus_model::{Located, PdfFile, PdfSeen, SpaceId};
use gpui::{
    App, AppContext, Bounds, ClipboardItem, Context, Corners, Entity, FocusHandle, Focusable, Hsla,
    InteractiveElement, IntoElement, KeyBinding, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ParentElement, Pixels, Point, Render, RenderImage, Role, ScrollDelta,
    ScrollEvent, SharedString, StatefulInteractiveElement, Styled, Window, actions, canvas, div,
    fill, point, px, rgba, size,
};

use super::annots::Foreign;
use super::engine::{DocKey, Engine, OpenFailed, PageSize, Rendered, TextChar, Want, Wanted};
use super::marks::Pages;
use super::{PdfFiles, PdfReport, read_file};
use gpui::prelude::FluentBuilder;

use crate::clock::Clock;
use crate::editor::DocumentEditor;
use crate::keys;
use crate::platform::{CAPTION_FONT, GLYPH_CLOSE};
use crate::replay::probe;
use crate::shell::AppLibrary;
use crate::text_field::{Cancelled, Edited, Submitted, TextField};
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
    ]
);

const CONTEXT: &str = "PdfView";

pub fn bind_keys(cx: &mut App) {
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
        KeyBinding::new("ctrl-c", PdfCopy, pane),
        KeyBinding::new("ctrl-a", PdfSelectAll, pane),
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
const ZOOM_MIN: f32 = 0.25;
const ZOOM_MAX: f32 = 5.;
const ZOOM_STEP: f32 = 1.25;
const WHEEL_LINE: f32 = 26.;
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
    /// **Locate** picked a file with other bytes than Focus last saw, and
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

struct Find {
    field: Entity<TextField>,
    query: String,
    /// Each page's text, once the PDFium thread has read it.
    texts: Option<Arc<Vec<String>>>,
    /// Each match as its page and its number on that page.
    matches: Vec<(u32, usize)>,
    current: Option<usize>,
}

struct Rendering {
    image: Arc<RenderImage>,
    bytes: usize,
}

pub struct PdfView {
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
    /// A markup or another app's annotation picked with a click.
    picked: Option<annotate::Picked>,
    /// Where the left button went down on a page, to tell a click.
    pressed_at: Option<(u32, [f32; 2])>,
    /// A save under way, or the question a changed file asks.
    saving: annotate::Saving,
    /// Focus's own marks the file holds, read when it opened, waiting for
    /// the note's document: the file's hash and each mark's page and
    /// payload.
    file_marks: Option<(focus_model::ImageHash, Vec<(u32, String)>)>,
    /// The file holds marks Focus wrote that the note couldn't take, so
    /// they show and save as the file's own, never taken out.
    keep_file_marks: bool,
    /// Where the view was before the file opened again, to go back to.
    restore: Option<(Point<f32>, f32, bool)>,
    /// While split, the pane the PDF shows in and whether it holds the
    /// keys, whose icon stands before the zoom.
    pub pane_mark: Option<(crate::tabs::Pane, bool)>,
    /// Where the right-click menu opened, while it is open.
    menu: Option<Point<Pixels>>,
    /// While the middle button pans the pages: where the pointer was.
    middle_pan: Option<Point<Pixels>>,
    /// Where that middle press began, so one that didn't move starts
    /// autoscroll when it goes up.
    middle_from: Option<Point<Pixels>>,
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
            scroll: point(0., 0.),
            bounds: None,
            cache: HashMap::new(),
            order: VecDeque::new(),
            held: 0,
            requested: HashSet::new(),
            wanted: Arc::new(Mutex::new(HashSet::new())),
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
            editor: None,
            pushed: None,
            editor_pressed: false,
            sideways_grab: Default::default(),
            foreign: HashMap::new(),
            foreign_asked: HashSet::new(),
            picked: None,
            pressed_at: None,
            saving: annotate::Saving::Idle,
            file_marks: None,
            keep_file_marks: false,
            restore: None,
            pane_mark: None,
            menu: None,
            middle_pan: None,
            middle_from: None,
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
            self.state = State::Failed("This PDF note has no file.".into());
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
                self.state = State::Failed(format!("This PDF can't open: {error}."));
                cx.notify();
                return;
            }
            Err(_) if file.is_kept() => {
                self.state = State::Failed(
                    "Focus's copy of this PDF is missing from its data folder.".into(),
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
                    "Focus's copy of this PDF is damaged: its bytes are not the ones Focus kept. \
                     It shows what is left of it."
                        .into(),
                );
            }
        }
        let changed = !file.is_kept() && seen.hash != file.hash();
        if changed {
            self.notice = Some("This file changed since Focus last saw it.".into());
        }
        self.open_bytes(seen, bytes, changed, cx);
    }

    /// Opens the bytes, and once they open takes what was read as the
    /// note's file, reindexing its text when it changed. Focus's own marks
    /// in the file, and the other apps' ones deleted in Focus, are taken
    /// out first, since Focus draws its own.
    fn open_bytes(&mut self, seen: PdfSeen, bytes: Vec<u8>, reindex: bool, cx: &mut Context<Self>) {
        let dropped = self.dropped(cx);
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
                let (shown, found) = match scanned {
                    Ok(Ok(scanned)) => (scanned.shown, scanned.focus),
                    _ => (None, vec![]),
                };
                PdfReport::with(cx, |r| {
                    r.lines.push(format!(
                        "pdf-scanned focus={} taken-out={}",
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
        cx.spawn(async move |view, cx| {
            let opened = answer
                .recv()
                .await
                .unwrap_or_else(|_| Err(OpenFailed::Broken("PDFium stopped.".into())));
            let _ = view.update(cx, |view, cx| {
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
            return (vec![], 2. * MARGIN);
        };
        let zoom = self.zoom;
        let tops = (0..doc.layout.len())
            .filter_map(|ix| doc.layout.rect(ix))
            .map(|(at, _)| MARGIN + at[1] * zoom)
            .collect();
        (tops, doc.layout.extent()[1] * zoom + 2. * MARGIN)
    }

    /// Where canvas place 0, 0 is in the stacked pages.
    fn content_origin(&self) -> (f32, f32) {
        let (view_w, _) = self.view_size();
        let width = self.widest() * self.scale();
        ((self.content_width().max(view_w) - width) / 2., MARGIN)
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
        self.scroll.y = self.scroll.y.clamp(0., max_y);
        self.scroll.x = self.scroll.x.clamp(0., max_x);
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
            cx.notify();
        }
    }

    fn set_bounds(&mut self, bounds: Bounds<Pixels>, cx: &mut Context<Self>) {
        if self.bounds == Some(bounds) {
            return;
        }
        let first = self.bounds.is_none();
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
                    if let Ok(Ok(rendered)) = rendered
                        && view.doc().is_some_and(|doc| doc.key == key)
                    {
                        view.keep(want, rendered, cx);
                        cx.notify();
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
            let answer = engine.text(key, page);
            cx.spawn(async move |view, cx| {
                let chars = answer.recv().await;
                let _ = view.update(cx, |view, cx| {
                    if let Ok(Ok(chars)) = chars
                        && view.doc().is_some_and(|doc| doc.key == key)
                    {
                        view.texts.insert(page, Arc::new(chars));
                        cx.notify();
                    }
                });
            })
            .detach();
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

    fn selected_text(&self) -> String {
        let Some((a, b)) = self.selection else {
            return String::new();
        };
        let (from, to) = (a.min(b), a.max(b));
        let mut text = String::new();
        for page in from.page..=to.page {
            let Some(chars) = self.texts.get(&page) else {
                continue;
            };
            let start = if page == from.page { from.index } else { 0 };
            let end = if page == to.page {
                to.index
            } else {
                chars.len()
            };
            if page != from.page {
                text.push('\n');
            }
            text.extend(
                chars[start.min(chars.len())..end.min(chars.len())]
                    .iter()
                    .map(|c| c.c),
            );
        }
        text.replace("\r\n", "\n").replace('\r', "\n")
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        let text = self.selected_text();
        if text.is_empty() {
            return;
        }
        PdfReport::copied(cx, &text);
        cx.write_to_clipboard(ClipboardItem::new_string(text));
    }

    fn select_all(&mut self, cx: &mut Context<Self>) {
        let Some(doc) = self.doc() else { return };
        let last = doc.pages.len().saturating_sub(1) as u32;
        let end = self.texts.get(&last).map_or(0, |c| c.len());
        self.selection = Some((
            At { page: 0, index: 0 },
            At {
                page: last,
                index: end,
            },
        ));
        cx.notify();
    }

    /// The middle button pans the pages, as on a note space.
    fn middle_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        self.menu = None;
        self.middle_pan = Some(event.position);
        self.middle_from = Some(event.position);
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
            MenuRow::new("pdf-menu-copy", "Copy", |view: &mut Self, _, cx| view.copy(cx))
                .keys("Ctrl+C")
                .enabled(any),
            MenuRow::new("pdf-menu-select-all", "Select all", |view: &mut Self, _, cx| {
                view.select_all(cx)
            })
            .keys("Ctrl+A"),
        ];
        Some(menu(
            "pdf-menu",
            "Edit",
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
        if let Some(last) = self.middle_pan {
            if event.pressed_button == Some(MouseButton::Middle) {
                let moved = event.position - last;
                self.middle_pan = Some(event.position);
                self.scroll.x -= f32::from(moved.x);
                self.scroll_by(-f32::from(moved.y), cx);
                return;
            }
            self.middle_pan = None;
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
            // A middle press that didn't move starts autoscroll from where
            // it was.
            if self.middle_pan.take().is_some()
                && let Some(from) = self.middle_from.take()
                && crate::autoscroll::is_click(from, event.position)
            {
                self.auto = Some(crate::autoscroll::Autoscroll::start(
                    from,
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

    fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.find.is_none() {
            let field = cx.new(|cx| {
                TextField::new("Find in the PDF", cx)
                    .named("Find")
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
    /// Focus last saw, and asked about when it doesn't.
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
                                format!("That file can't open: {error}.").into()
                            }
                            _ => "That file can't be read.".into(),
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
        self.notice = Some("Focus now opens the file you picked.".into());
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
    /// longer where Focus last saw it, a picker for where it went.
    pub fn locate_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(file) = self.file(cx) else { return };
        // A kept copy lives in Focus's own folder. Re-linking it to another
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
    /// file. Only a file that is where Focus last saw it.
    pub fn open_with(&mut self, cx: &mut Context<Self>) {
        let Some(file) = self.file(cx) else { return };
        if file.is_kept() {
            return;
        }
        let path = std::path::PathBuf::from(file.path());
        if !path.is_file() {
            self.notice = Some("The file isn't where Focus last saw it. Locate it first.".into());
            cx.notify();
            return;
        }
        // From System32 by full path, so a rundll32.exe beside Focus's own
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
        self.notice = Some("Focus keeps a copy of this PDF now.".into());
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
            "pdf-view space={:?} state={} pages={} zoom={:.3} fit={} own={:.3} fitted={} scroll={:.0} scroll-x={:.0} most-x={:.0} shown={}..{} rendered={} held-mb={:.1} selection={:?} notice={:?}{find}{}",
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
            self.selected_text(),
            self.notice.as_deref().unwrap_or(""),
            self.marks_snapshot(cx),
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
        let theme = *cx.global::<Theme>();
        let body = match &self.state {
            State::Ready(_) => self.pages(window, cx),
            State::Reading => message("Opening the PDF.", None, &theme),
            State::Failed(reason) => message(
                "This PDF can't be opened",
                Some(reason.clone().into()),
                &theme,
            ),
            State::Missing { path } => self.missing(path.clone(), &theme, cx),
            State::Confirm { seen, .. } => self.confirm(seen.path.clone(), &theme, cx),
        };
        let bar = self.bar(&theme, window, cx);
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
            .bg(theme.desk)
            .on_action(cx.listener(|v, _: &PdfZoomIn, _, cx| v.zoom_by(ZOOM_STEP, cx)))
            .on_action(cx.listener(|v, _: &PdfZoomOut, _, cx| v.zoom_by(1. / ZOOM_STEP, cx)))
            .on_action(cx.listener(|v, _: &PdfFitWidth, _, cx| v.fit_width(cx)))
            .on_action(cx.listener(|v, _: &PdfFind, w, cx| v.open_find(w, cx)))
            .on_action(cx.listener(|v, _: &PdfCopy, _, cx| v.copy(cx)))
            .on_action(cx.listener(|v, _: &PdfSelectAll, _, cx| v.select_all(cx)))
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
            .on_action(cx.listener(|v, _: &PdfEscape, _, cx| {
                if v.auto.take().is_some() {
                    cx.notify();
                    return;
                }
                if v.find.take().is_none() && v.picked.take().is_none() {
                    v.selection = None;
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
            .children(bar);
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
                        window.paint_quad(fill(
                            rect.dilate(px(1.)),
                            gpui::Hsla::black().opacity(0.18),
                        ));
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
        let zoom_label = match self.fitted() {
            true => format!("Fit \u{b7} {:.0}%", self.zoom * 100.),
            false => format!("{:.0}%", self.zoom * 100.),
        };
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
                if event.modifiers.control {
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
            // While autoscroll runs, any press only stops it.
            .capture_any_mouse_down(cx.listener(|view, _, _, cx| {
                if view.auto.take().is_some() {
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .on_mouse_down(MouseButton::Middle, cx.listener(Self::middle_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::right_down))
            .when(self.middle_pan.is_some(), |pages| {
                pages.cursor(gpui::CursorStyle::ClosedHand)
            })
            .child(surface)
            .child(self.follow_pointer(cx))
            .children(self.marks_layer())
            .child(self.sideways_bar(cx))
            .child(probe("pdf-view", 0))
            .children(self.context_menu(&theme, cx))
            .children(self.auto.as_ref().map(|auto| auto.mark(&theme)))
            .children(ready.then(|| probe("pdf-ready", 0)))
            .child(self.column(&theme, cx))
            .child(
                div()
                    .absolute()
                    .bottom(px(8.))
                    .right(px(10.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .children(self.save_chip(&theme, cx))
                    .children(self.pane_mark.map(|(pane, keyed)| {
                        let color = if keyed { theme.accent } else { theme.muted };
                        crate::tabs::pane_icon(pane, color, crate::tabs::CORNER_ICON)
                    }))
                    .child(
                        div()
                            .px(px(6.))
                            .py(px(2.))
                            .rounded(px(6.))
                            .text_size(px(11.5))
                            .text_color(theme.faint)
                            .child(zoom_label),
                    ),
            )
            .into_any_element()
    }

    /// The pill at the pane's right edge, as a note space's: undo and redo
    /// of the marks once they can be drawn, then zoom in, zoom out, and fit
    /// to width.
    fn column(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::AnyElement {
        let buttons: [(&'static str, &'static str, &'static str, u8); 5] = [
            ("pane-undo", "\u{E7A7}", "Undo (Ctrl+Z)", 3),
            ("pane-redo", "\u{E7A6}", "Redo (Ctrl+Y)", 4),
            ("pdf-zoom-in", "\u{E8A3}", "Zoom in (Ctrl+=)", 0),
            ("pdf-zoom-out", "\u{E71F}", "Zoom out (Ctrl+-)", 1),
            ("pdf-fit", "\u{E9A6}", "Fit to width (Ctrl+0)", 2),
        ];
        let hover = theme.hover;
        let marks = self.editor.is_some();
        let border = theme.border;
        crate::editor::pill_frame(theme)
            .children(
                buttons
                    .into_iter()
                    .filter(|(_, _, _, does)| marks || *does < 3)
                    .map(|(id, glyph, tip, does)| {
                        let line = (marks && does == 0).then(|| crate::editor::pill_line(border));
                        let button = keys::tab_stop(div().id(id), Role::Button, tip, theme)
                            .relative()
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(28.))
                            .rounded(px(7.))
                            .font_family(CAPTION_FONT)
                            .text_size(px(13.))
                            .text_color(theme.muted)
                            .hover(move |s| s.bg(hover))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .cursor_pointer()
                            .on_click(cx.listener(move |view, _, window, cx| {
                                match does {
                                    0 => view.zoom_by(ZOOM_STEP, cx),
                                    1 => view.zoom_by(1. / ZOOM_STEP, cx),
                                    2 => view.fit_width(cx),
                                    _ => {
                                        if let Some(editor) = view.editor.clone() {
                                            let pressed = match does {
                                                3 => crate::editor::PaneDoes::Undo,
                                                _ => crate::editor::PaneDoes::Redo,
                                            };
                                            editor.update(cx, |editor, cx| {
                                                editor.press_pane(pressed, window, cx)
                                            });
                                        }
                                    }
                                }
                                window.focus(&view.focus, cx);
                            }))
                            .child(glyph)
                            .child(probe(id, 0));
                        div()
                            .flex()
                            .flex_col()
                            .items_center()
                            .children(line)
                            .child(button)
                    }),
            )
            .into_any_element()
    }

    /// **Save to file**, in the bottom-right corner only while the file is
    /// behind what Focus holds. `Ctrl+S` and the `...` menu save too.
    fn save_chip(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let behind = self.library.read(cx).pdf_behind(self.space);
        if !behind || self.saving == annotate::Saving::Changed {
            return None;
        }
        let busy = self.saving == annotate::Saving::Busy;
        let hover = theme.hover;
        Some(
            keys::tab_stop(
                div().id("pdf-save").occlude(),
                Role::Button,
                "Save to file (Ctrl+S)",
                theme,
            )
            .relative()
            .flex()
            .items_center()
            .gap(px(6.))
            .h(px(24.))
            .px(px(10.))
            .rounded(px(7.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.raised)
            .text_size(px(12.))
            .text_color(theme.text)
            .hover(move |s| s.bg(hover))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .cursor_pointer()
            .on_click(cx.listener(|view, _, window, cx| view.save(false, window, cx)))
            .child(
                div()
                    .relative()
                    .size(px(7.))
                    .rounded(px(4.))
                    .bg(theme.accent)
                    .child(probe("pdf-behind", 0)),
            )
            .child(if busy {
                "Saving\u{2026}"
            } else {
                "Save to file"
            })
            .child(probe("pdf-save", 0))
            .into_any_element(),
        )
    }

    /// What floats over the pages' foot while it applies: the find field,
    /// a notice, and the buttons for marking selected text, a picked
    /// markup, or a save that asks first. Save, Save a copy, and Keep a copy
    /// in Focus moved to the `...` menu and the Save chip.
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
                (false, _, _) => "Reading the text".to_owned(),
                (true, 0, _) if find.query.trim().is_empty() => String::new(),
                (true, 0, _) => "No matches".to_owned(),
                (true, n, Some(at)) => format!("{} of {n}", at + 1),
                (true, n, None) => format!("{n} matches"),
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
                        "Close find",
                        theme,
                    )
                    .relative()
                    .size(px(22.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.))
                    .font_family(CAPTION_FONT)
                    .text_size(px(9.))
                    .hover(move |s| s.bg(hover))
                    .cursor_pointer()
                    .on_click(cx.listener(|view, _, window, cx| {
                        view.find = None;
                        window.focus(&view.focus, cx);
                        cx.notify();
                    }))
                    .child(GLYPH_CLOSE)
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
                .child(text)
                .child(probe("pdf-notice", 0))
                .child(
                    keys::tab_stop(div().id("pdf-notice-close"), Role::Button, "Dismiss", theme)
                        .relative()
                        .size(px(18.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(4.))
                        .font_family(CAPTION_FONT)
                        .text_size(px(8.))
                        .hover(move |s| s.bg(hover))
                        .cursor_pointer()
                        .on_click(cx.listener(|view, _, _, cx| {
                            view.notice = None;
                            cx.notify();
                        }))
                        .child(GLYPH_CLOSE),
                )
        });
        let marking = ready.then(|| self.marking_row(theme, cx)).flatten();
        if find.is_none() && notice.is_none() && marking.is_none() {
            return None;
        }
        Some(
            div()
                .absolute()
                .bottom(px(40.))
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
        div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .items_center()
            .justify_center()
            .gap(px(8.))
            .child(probe("pdf-missing", 0))
            .child(div().text_size(px(18.)).child("File not found"))
            .child(
                div()
                    .max_w(px(480.))
                    .text_size(px(13.))
                    .text_color(theme.muted)
                    .child(format!(
                        "Focus links to {path}, and nothing is there now. Locate finds it again; \
                         its tags and links stay."
                    )),
            )
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(
                        button("pdf-locate", "Locate…")
                            .cursor_pointer()
                            .on_click(cx.listener(|view, _, w, cx| view.pick_locate(w, cx))),
                    )
                    .child(
                        button("pdf-remove", "Remove")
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
        div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .items_center()
            .justify_center()
            .gap(px(8.))
            .child(probe("pdf-confirm", 0))
            .child(div().text_size(px(18.)).child("This isn't the same file"))
            .child(
                div()
                    .max_w(px(480.))
                    .text_size(px(13.))
                    .text_color(theme.muted)
                    .child(format!(
                        "{path} holds other pages than the PDF Focus last saw. Use it for this \
                         note anyway?"
                    )),
            )
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(
                        button("pdf-confirm-use", "Use this file")
                            .cursor_pointer()
                            .on_click(cx.listener(|view, _, _, cx| view.confirm_locate(true, cx))),
                    )
                    .child(
                        button("pdf-confirm-cancel", "Cancel")
                            .cursor_pointer()
                            .on_click(cx.listener(|view, _, _, cx| view.confirm_locate(false, cx))),
                    ),
            )
            .into_any_element()
    }
}

fn message(title: &'static str, note: Option<SharedString>, theme: &Theme) -> gpui::AnyElement {
    div()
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
