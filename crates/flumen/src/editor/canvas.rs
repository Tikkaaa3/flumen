//! The editor on a canvas: which blocks each box holds, shaping what the
//! view shows, and moving the view. What the pointer does is in
//! `pointer.rs`.

use std::cell::RefCell;
use std::collections::HashSet;
use std::ops::Range;
use std::rc::Rc;
use std::time::{Duration, Instant};

use flumen_model::{
    Block, BlockId, BlockKind, BoxId, BoxSide, Document, Marker, Rev, Selection, Viewport,
};
use gpui::{
    App, Bounds, Context, PinchEvent, Pixels, ScrollDelta, ScrollEvent, Task, TouchPhase, Window,
    point, px,
};

use super::card_face::CardFaces;
use super::connect::LabelEdit;
use super::layout::{Cache, Room};
use super::pointer::{PickInk, Pointer, Reshape, Under};
use super::surface::{self, CanvasView, Frame, Metrics, Placed, Shown, Spot};
use super::{
    DocumentEditor, FIRST_FRAME_SHAPING, LINES_PER_NOTCH, MEASURE_BUDGET, PrepareMode, WHEEL_LINE,
    Wheeled, ink,
};
use crate::motion;
use crate::platform::command_held;
use crate::report::{
    BoxLine, CanvasReport, CanvasSnapshot, ConnectionLine, ConnectorsLine, Report, StrokeLine,
};

/// How long the view must stay still before it is saved.
const VIEW_SAVE_DELAY: Duration = Duration::from_millis(500);
/// How far an arrow key pans, in window pixels, and with `Shift`.
const PAN_STEP: f32 = 40.;
const PAN_FAR: f32 = 200.;

/// A 165 ms ease-out camera tween on Canvas zoom buttons, `Ctrl+0`, Fit, and
/// jump-to-match / jump-to-line. Cancelled immediately on user pan, scroll,
/// pinch, or typing.
#[derive(Clone, Copy, Debug)]
struct CameraTween {
    from: CanvasView,
    to: CanvasView,
    started: Instant,
    duration: Duration,
}

impl CameraTween {
    fn sample(&self, now: Instant, viewport: Bounds<Pixels>) -> (CanvasView, bool) {
        if !motion::enabled() || self.duration.is_zero() {
            return (self.to, false);
        }
        let t =
            now.saturating_duration_since(self.started).as_secs_f32() / self.duration.as_secs_f32();
        if t >= 1. {
            (self.to, false)
        } else {
            (
                CanvasView::interpolate(self.from, self.to, t, viewport),
                true,
            )
        }
    }
}

/// A canvas's view and what the pointer is doing on it.
pub struct Canvas {
    pub view: CanvasView,
    pub pointer: Pointer,
    /// What the pointer is over with no button down, which picks the
    /// cursor, as a press there would land.
    pub hover: Under,
    /// The box that shows as hovered, with its grip, its handle, and the
    /// handles a connection starts from: the box under the pointer, kept
    /// while the pointer stays within reach of those handles, so it can
    /// cross the gap out to one. Another box under the pointer takes over.
    pub near: Option<BoxId>,
    /// The box whose remove button is under the pointer, which lights it
    /// and shows the hand.
    pub over_remove: Option<BoxId>,
    /// The shape that shows the handles a connection starts from, as
    /// `near` is for a box. See `shape_link.rs`.
    pub near_shape: Option<flumen_model::ShapeId>,
    /// Saves the view once it has stayed still for `VIEW_SAVE_DELAY`. A new
    /// move replaces it, which cancels the old wait.
    save: Option<Task<()>>,
    /// Active ease-out camera tween, cleared immediately when settled or on
    /// any user pan, scroll, pinch, or typing.
    tween: Option<CameraTween>,
    /// Whether this canvas has painted at least once, so a freshly mounted
    /// canvas landing on a search hit snaps directly instead of sliding from
    /// an unrelated initial corner.
    painted: bool,
    /// Whether the view is still being fitted to what the canvas holds: a
    /// note space never viewed. An empty one keeps its inset, and a PDF's
    /// pane sets its own view.
    pub fit_first: FitFirst,
    /// Ctrl+wheel notches that don't make a whole zoom step yet, as a
    /// high-resolution wheel or a touchpad sends them.
    notches: f32,
    /// The view when a pinch started, which a cancelled pinch goes back to.
    pinch_from: Option<CanvasView>,
    /// What the editor's last frame was placed from.
    placed: Option<Placement>,
    /// What the pick's strokes cover, for `pick_bounds`.
    pub pick_ink: RefCell<Option<PickInk>>,
    /// Each connection's curve, kept until a box at its end moves.
    /// The label being typed in the floating bar.
    pub label: Option<LabelEdit>,
    /// What a move or a resize under way snaps against.
    pub snap: Option<super::snap::SnapFrom>,
    /// The lines what is being dragged meets other items on.
    pub guides: Vec<super::snap::Guide>,
}

/// How a note space never viewed is fitted to what it holds as it opens.
/// The first paint fits it by what is known then, and each paint after
/// fits it again while its text is still being measured, so a box whose
/// text wraps is counted at its real height. A pan or a zoom in between
/// stops it, as does the last block measured.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum FitFirst {
    Off,
    /// Not fitted yet.
    Waiting,
    /// Fitted to this view, with text still to measure.
    Fitted(CanvasView),
}

impl FitFirst {
    /// Whether to fit the view again now that it is `now`: before the first
    /// fit, and while nothing has moved it from the last.
    pub fn wants(self, now: CanvasView) -> bool {
        match self {
            FitFirst::Off => false,
            FitFirst::Waiting => true,
            FitFirst::Fitted(fitted) => fitted == now,
        }
    }

    /// What comes after a fit to `view` of a frame that is `measured` or
    /// not, or after finding nothing to fit.
    pub fn after(view: Option<CanvasView>, measured: bool) -> FitFirst {
        match view {
            Some(view) if !measured => FitFirst::Fitted(view),
            _ => FitFirst::Off,
        }
    }
}

impl Canvas {
    pub fn open(saved: Option<Viewport>) -> Canvas {
        Canvas {
            view: CanvasView::open(saved),
            pointer: Pointer::Idle,
            hover: Under::Empty,
            near: None,
            over_remove: None,
            near_shape: None,
            save: None,
            tween: None,
            painted: false,
            fit_first: match saved {
                None => FitFirst::Waiting,
                Some(_) => FitFirst::Off,
            },
            notches: 0.,
            pinch_from: None,
            placed: None,
            pick_ink: RefCell::new(None),
            label: None,
            snap: None,
            guides: vec![],
        }
    }

    /// Logical destination view: the active tween's target if one is running,
    /// else the current `view`.
    fn target_view(&self) -> CanvasView {
        self.tween.map_or(self.view, |t| t.to)
    }

    /// Cancels any active camera tween immediately, keeping `self.view` where
    /// it currently sits on screen.
    pub(super) fn cancel_tween(&mut self) {
        self.tween = None;
    }

    /// Smoothly tweens from the current on-screen view to `target` over
    /// `duration`, or snaps immediately under reduced motion.
    fn tween_to(&mut self, target: CanvasView, duration: Duration) {
        if target == self.view || !motion::enabled() || duration.is_zero() {
            self.view = target;
            self.tween = None;
            return;
        }
        self.tween = Some(CameraTween {
            from: self.view,
            to: target,
            started: Instant::now(),
            duration,
        });
    }

    /// Advances an active camera tween to `now`. Returns `(moved, still_running)`.
    fn advance_tween(&mut self, now: Instant, viewport: Bounds<Pixels>) -> (bool, bool) {
        let Some(tween) = self.tween else {
            return (false, false);
        };
        let (next, running) = tween.sample(now, viewport);
        let moved = next != self.view;
        self.view = next;
        if !running {
            self.tween = None;
        }
        (moved, running)
    }
}

/// What a placed frame was placed from. While it holds, the frame is still
/// right, so a frame that only pans or zooms places nothing again.
#[derive(Clone, PartialEq, Debug)]
pub struct Placement {
    /// The document's content, boxes included.
    rev: Rev,
    /// How many layouts the cache had shaped, so a block shaped since
    /// places it again at its real height.
    shapes: u64,
    /// Where a move or a resize in progress shows boxes.
    reshape: Reshape,
    /// Which faces the cards show.
    faces: u64,
    /// The blocks that hold the selection's anchor and head, which a spare
    /// line after a card counts again for.
    held: Option<[BlockId; 2]>,
}

/// What placing a canvas reads from its document: each block with the
/// width its box wraps it at, what the cache knows of its rows, and its
/// marker, and each box with its run of blocks.
struct Placing<'a> {
    blocks: Vec<(&'a Block, Rev)>,
    runs: Vec<(Shown, Range<usize>)>,
    rooms: Vec<Room>,
    metrics: Vec<Metrics>,
    markers: Vec<Marker>,
    spare: Vec<bool>,
}

impl Placing<'_> {
    /// Places every box from what is known now, each card as `cards` shows
    /// it.
    fn place(&self, cards: &CardFaces) -> Frame {
        let placed = self
            .blocks
            .iter()
            .zip(&self.metrics)
            .zip(&self.markers)
            .zip(&self.spare)
            .map(|((((block, _), metrics), marker), spare)| Placed {
                id: block.id(),
                metrics: cards.shown(block, metrics.clone()),
                marker: *marker,
                spare: *spare,
            })
            .collect();
        surface::place_canvas(placed, self.runs.clone())
    }

    /// Shapes each of `blocks` that isn't measured, until `until` if given,
    /// and returns how many it shaped.
    fn shape(
        &mut self,
        layouts: &mut Cache,
        blocks: impl IntoIterator<Item = usize>,
        until: Option<Instant>,
        window: &mut Window,
    ) -> usize {
        let mut shaped = 0;
        for ix in blocks {
            if matches!(self.metrics[ix], Metrics::Measured(_)) {
                continue;
            }
            if until.is_some_and(|until| Instant::now() >= until) {
                break;
            }
            let (block, rev) = self.blocks[ix];
            self.metrics[ix] = Metrics::Measured(layouts.shape(block, rev, self.rooms[ix], window));
            shaped += 1;
        }
        shaped
    }
}

/// The blocks that hold `selection`'s anchor and head.
fn held(selection: Option<Selection>) -> Option<[BlockId; 2]> {
    selection.map(|selection| [selection.anchor.block, selection.head.block])
}

/// Per block, whether it is a spare line: an empty paragraph that holds
/// neither end of the selection, `held`, and has no ink anchored to it.
/// `place_canvas` gives the ones that end a box after a card no room, so
/// the box hugs the card. Nothing is removed: the caret still reaches such
/// a line from the keyboard, and in it the line counts again.
pub(super) fn spare_lines(document: &Document, held: Option<[BlockId; 2]>) -> Vec<bool> {
    document
        .iter()
        .map(|(block, _)| {
            block.kind() == BlockKind::Paragraph
                && block.is_blank()
                && held.is_none_or(|held| !held.contains(&block.id()))
                && document.strokes_in(block.id()).next().is_none()
        })
        .collect()
}

impl DocumentEditor {
    /// Each box with its run of blocks, in block order, where `reshape`
    /// shows it, and each block as the layout cache knows it. Every block of
    /// a canvas is in one box, and each box's blocks are contiguous, which
    /// the model checks.
    fn placing<'a>(&mut self, document: &'a Document, reshape: &Reshape) -> Placing<'a> {
        let blocks: Vec<(&Block, Rev)> = document.iter().collect();
        let mut runs: Vec<(Shown, Range<usize>)> = vec![];
        let labels = flumen_model::shape_labels(document);
        for (ix, (block, _)) in blocks.iter().enumerate() {
            let textbox = block
                .textbox()
                .and_then(|id| document.textbox(id))
                .expect("every block of a canvas is in a box it holds");
            match runs.last_mut() {
                Some((last, run)) if last.id == textbox.id() => run.end = ix + 1,
                _ => runs.push((
                    surface::shown_on(
                        reshape.shown(textbox),
                        document.layout(),
                        labels.contains(&textbox.id()),
                    ),
                    ix..ix + 1,
                )),
            }
        }
        let mut rooms = vec![surface::box_room(px(0.), Default::default()); blocks.len()];
        let pdf = document.layout() == flumen_model::Layout::Pdf;
        for (shown, run) in &runs {
            let label = labels.contains(&shown.id);
            for ix in run.clone() {
                let lead = match blocks[ix].0.kind() {
                    BlockKind::Paragraph => surface::box_lead(shown, label, pdf, ix == run.start),
                    _ => Default::default(),
                };
                rooms[ix] = shown.room().with_lead(lead);
            }
        }
        let metrics = blocks
            .iter()
            .zip(&rooms)
            .map(|((block, rev), room)| self.metrics(block, *rev, *room))
            .collect();
        Placing {
            blocks,
            runs,
            rooms,
            metrics,
            markers: document.markers(),
            spare: spare_lines(document, held(self.selection)),
        }
    }

    /// Places every box for a viewport. Every block of a box the view shows
    /// is shaped first, whatever it costs, so a box never paints at a
    /// guessed height, and so is the caret's box. When an edit or a caret
    /// move asked, `Paint` pans the view as little as it can to show the
    /// caret. Then it measures ahead in block order within
    /// `MEASURE_BUDGET`, so offscreen boxes get their real heights too.
    /// The last frame is kept while nothing it was placed from changed and
    /// nothing in view needs shaping, so a pan or a zoom only maps the view.
    /// A frame that matches the document now, with every block of `boxes`
    /// shaped, so ink on boxes out of view, or not measured yet, resolves.
    pub(super) fn frame_shaping(
        &mut self,
        boxes: impl IntoIterator<Item = BoxId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Rc<Frame> {
        let frame = self.fresh_frame(window, cx);
        let boxes: HashSet<BoxId> = boxes.into_iter().collect();
        let unshaped: Vec<usize> = frame
            .boxes()
            .iter()
            .filter(|column| boxes.contains(&column.id))
            .flat_map(|column| column.blocks.clone())
            .filter(|ix| frame.layout(*ix).is_none())
            .collect();
        if unshaped.is_empty() {
            return frame;
        }
        let reshape = self
            .canvas
            .as_ref()
            .expect("a canvas editor has a canvas view")
            .pointer
            .reshape();
        let library = self.library.clone();
        let document = library
            .read(cx)
            .shown(self.space)
            .unwrap_or_else(|| super::gone::document(self.note_layout()));
        let mut placing = self.placing(document, &reshape);
        placing.shape(&mut self.layouts, unshaped, None, window);
        let frame = Rc::new(placing.place(&self.cards));
        self.frame = Some(frame.clone());
        frame
    }

    pub(super) fn prepare_canvas(
        &mut self,
        viewport: Bounds<Pixels>,
        mode: PrepareMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Rc<Frame> {
        let layout = self.note_layout();
        let canvas = self
            .canvas
            .as_mut()
            .expect("a canvas editor has a canvas view");
        let (_, mut tween_running) = if mode == PrepareMode::Paint {
            canvas.advance_tween(Instant::now(), viewport)
        } else {
            (false, canvas.tween.is_some())
        };
        let before = canvas.view;
        canvas.view.clamp(viewport);
        let clamped = canvas.view != before;
        let canvas = &*canvas;
        let mut view = canvas.view.map(viewport);
        let reshape = canvas.pointer.reshape();
        let library = self.library.clone();
        let document = library
            .read(cx)
            .shown(self.space)
            .unwrap_or_else(|| super::gone::document(layout));
        self.cards.sync(document, self.selection);
        let faces = self.cards.generation();
        let held = held(self.selection);
        let placement = |shapes| Placement {
            rev: document.rev(),
            shapes,
            reshape: reshape.clone(),
            faces,
            held,
        };
        let kept = (canvas.placed.as_ref() == Some(&placement(self.layouts.shapes())))
            .then(|| self.frame.clone())
            .flatten();

        let started = Instant::now();
        let mut placing: Option<Placing> = None;
        let mut frame = match kept {
            Some(frame) => frame,
            None => Rc::new(
                placing
                    .get_or_insert_with(|| self.placing(document, &reshape))
                    .place(&self.cards),
            ),
        };
        let mut shaped = 0;
        // A note space never viewed opens fitted to what it holds, once the
        // pane's size is known at its first paint, by what is known then; it
        // is fitted again below once more of its text is measured.
        let foot = self.foot_room();
        if mode == PrepareMode::Paint
            && let Some(fitted) = self.fit_first_view(document, &frame, viewport, foot, false)
        {
            view = fitted;
        }
        let caret = self.selection.and_then(|selection| {
            let at = selection.head;
            Some(Spot {
                block: frame.index_of(at.block)?,
                offset: at.offset,
            })
        });
        let caret_box = caret
            .and_then(|at| frame.box_of(at.block))
            .map(|ix| frame.boxes()[ix].blocks.clone())
            .filter(|blocks| blocks.clone().any(|ix| frame.layout(ix).is_none()));
        if let Some(blocks) = caret_box {
            let placing = placing.get_or_insert_with(|| self.placing(document, &reshape));
            shaped += placing.shape(&mut self.layouts, blocks, None, window);
            frame = Rc::new(placing.place(&self.cards));
        }
        let mut revealed = false;
        if mode == PrepareMode::Paint {
            if self.reveal
                && let Some(at) = caret
                && let Some(rect) = frame.caret_rect(at, self.affinity)
                && let Some(canvas) = &mut self.canvas
            {
                let before = canvas.view;
                if self.centre || self.jump_tween {
                    let mut target = canvas.target_view();
                    if self.centre
                        && let Some(ix) = frame.box_of(at.block)
                    {
                        target.centre(frame.boxes()[ix].bounds, viewport);
                    }
                    // A box taller or wider than the view, centred, can still
                    // leave the caret out of it.
                    target.reveal(rect, viewport);
                    let has_room = viewport.size.width > px(0.) && viewport.size.height > px(0.);
                    if canvas.painted && has_room && motion::enabled() && target != before {
                        canvas.tween_to(target, motion::CAMERA);
                        tween_running = canvas.tween.is_some();
                        revealed = true;
                    } else {
                        canvas.cancel_tween();
                        canvas.view = target;
                        tween_running = false;
                        revealed = canvas.view != before;
                    }
                } else {
                    canvas.cancel_tween();
                    canvas.view.reveal(rect, viewport);
                    tween_running = false;
                    revealed = canvas.view != before;
                }
                view = canvas.view.map(viewport);
            }
            self.reveal = false;
            self.centre = false;
            self.jump_tween = false;
        }
        loop {
            let unshaped = frame.unshaped_in(&view);
            if unshaped.is_empty() {
                break;
            }
            let placing = placing.get_or_insert_with(|| self.placing(document, &reshape));
            shaped += placing.shape(&mut self.layouts, unshaped, None, window);
            frame = Rc::new(placing.place(&self.cards));
        }
        if mode == PrepareMode::Paint && !frame.measured() {
            let placing = placing.get_or_insert_with(|| self.placing(document, &reshape));
            let ahead = placing.shape(
                &mut self.layouts,
                0..frame.len(),
                Some(Instant::now() + MEASURE_BUDGET),
                window,
            );
            if ahead > 0 {
                shaped += ahead;
                frame = Rc::new(placing.place(&self.cards));
            }
        }
        if mode == PrepareMode::Paint
            && let Some(fitted) = self.fit_first_view(document, &frame, viewport, foot, true)
        {
            view = fitted;
        }
        let pending = !frame.measured();

        // The zoom label is drawn before the paint that fits, clamps, or
        // reveals, from the view the last paint left: when this paint moved
        // the zoom, one more frame shows it.
        let zoomed = self.view.zoom() != view.zoom();
        self.view = view;
        if placing.is_some() && self.layouts.len() > frame.len() {
            let live: HashSet<BlockId> = (0..frame.len()).map(|ix| frame.id(ix)).collect();
            self.layouts.retain(|id| live.contains(&id));
        }
        let placed = placement(self.layouts.shapes());
        if let Some(canvas) = &mut self.canvas {
            canvas.placed = Some(placed);
        }
        self.frame = Some(frame.clone());
        if clamped {
            self.view_moved(cx);
        }
        if mode == PrepareMode::Paint {
            if let Some(canvas) = &mut self.canvas {
                canvas.painted = true;
            }
            let took: Duration = started.elapsed();
            let _ = FIRST_FRAME_SHAPING.set((shaped, took));
            self.track_measuring(shaped, took, pending, &frame, cx);
            self.observe_canvas(&frame, cx);
            self.observe_faces(&frame, cx);
            if revealed {
                self.view_moved(cx);
            }
            self.wants_next_frame = pending
                || zoomed
                || self.cards.animating()
                || tween_running
                || self.check_pops_animating();
            if self.wants_next_frame {
                let editor = cx.entity();
                window.on_next_frame(move |_, cx| editor.update(cx, |_, cx| cx.notify()));
            }
        }
        frame
    }

    /// Every box, the view, the pointer, the caret, the pick, and what the
    /// IME sees, for `--report-canvas`, once every block is measured.
    fn observe_canvas(&self, frame: &Frame, cx: &mut Context<Self>) {
        let Some(canvas) = &self.canvas else {
            return;
        };
        if !cx.has_global::<CanvasReport>() || !frame.measured() {
            return;
        }
        let document = self.document(cx);
        let edges = |b: Bounds<Pixels>| [b.left(), b.top(), b.right(), b.bottom()].map(f32::from);
        let boxes = frame
            .boxes()
            .iter()
            .enumerate()
            .map(|(ix, column)| {
                let rows = column
                    .blocks
                    .clone()
                    .filter_map(|ix| {
                        let layout = frame.layout(ix)?;
                        let widest = layout
                            .rows()
                            .iter()
                            .map(|row| row.stops.last().map_or(0., |(_, x)| f32::from(*x)))
                            .fold(0., f32::max);
                        let kind = document.get(ix)?.kind();
                        Some((
                            kind,
                            layout.rows().len(),
                            f32::from(layout.style.inset) + widest,
                        ))
                    })
                    .collect();
                let bounds = column.bounds;
                BoxLine {
                    seq: column.seq,
                    id: column.id,
                    origin: [bounds.left(), bounds.top()].map(f32::from),
                    width: bounds.size.width.into(),
                    height: bounds.size.height.into(),
                    blocks: column.blocks.clone(),
                    rows,
                    outline: edges(column.outline()),
                    cards: frame.card_frames(ix).into_iter().map(edges).collect(),
                }
            })
            .collect();
        let corner = self.view.to_page(self.view.viewport().origin);
        let size = self.view.viewport().size;
        let spot = |point: flumen_model::Point| {
            let block = document.index_of(point.block)?;
            Some((block, point.offset))
        };
        let caret = self
            .selection
            .and_then(|selection| Some((spot(selection.anchor)?, spot(selection.head)?)));
        let picked = canvas.pointer.picked();
        let mut picked_boxes: Vec<u64> = frame
            .boxes()
            .iter()
            .filter(|column| picked.is_some_and(|p| p.boxes().contains(&column.id)))
            .map(|column| column.seq)
            .collect();
        picked_boxes.sort_unstable();
        let mut picked_strokes: Vec<u64> = picked.map_or(vec![], |p| {
            p.strokes()
                .iter()
                .filter_map(|id| Some(document.stroke(*id)?.seq()))
                .collect()
        });
        picked_strokes.sort_unstable();
        let mut strokes: Vec<StrokeLine> = document
            .strokes()
            .filter_map(|stroke| {
                let anchor = stroke.anchor();
                let text = match anchor.point() {
                    Some(at) => Some((frame.index_of(at.block)?, at.offset)),
                    None => None,
                };
                let block = text.map_or(0, |(block, _)| block);
                let origin = frame.ink_origin(ink::spot(anchor, block))?.at;
                let [x, y] = origin.coords();
                let [l, t, r, b] = stroke.bounds();
                Some(StrokeLine {
                    seq: stroke.seq(),
                    text,
                    origin: [x, y],
                    bounds: [x + l, y + t, x + r, y + b],
                })
            })
            .collect();
        strokes.sort_by_key(|line| line.seq);
        let box_seq = |id| document.textbox(id).map_or(0, flumen_model::TextBox::seq);
        let lines = self.canvas_lines(frame, cx);
        let connections: Vec<ConnectionLine> = lines
            .iter()
            .filter_map(|line| {
                let connection = document.connection(line.id)?;
                let (from, to) = (connection.from(), connection.to());
                let end = |end: flumen_model::End| match end.at {
                    flumen_model::EndAt::Box { textbox, side } => (box_seq(textbox), side.key()),
                    flumen_model::EndAt::Shape { side, .. } => (0, side.key()),
                    flumen_model::EndAt::Free { .. } => (0, "free"),
                };
                let (from_end, to_end) = (end(from), end(to));
                Some(ConnectionLine {
                    seq: line.seq,
                    from: (from_end.0, from_end.1, from.head.key()),
                    to: (to_end.0, to_end.1, to.head.key()),
                    tint: connection.tint().palette_key(),
                    label: connection.label().to_owned(),
                    start: line.drawn.start(),
                    end: line.drawn.end(),
                })
            })
            .collect();
        let picked_line = match canvas.pointer {
            Pointer::Line { id } => document.connection(id).map(|line| line.seq()),
            _ => None,
        };
        let mut borders: Vec<(u64, &'static str)> = document
            .boxes()
            .filter_map(|textbox| Some((textbox.seq(), textbox.border()?.palette_key())))
            .collect();
        borders.sort_unstable();
        let snapshot = CanvasSnapshot {
            corner: corner.coords(),
            zoom: canvas.view.zoom(),
            size: [size.width, size.height].map(f32::from),
            pointer: canvas.pointer.name(),
            caret,
            picked: picked_boxes,
            picked_strokes,
            ime: self.ime_state(cx),
            boxes,
            strokes,
            connections,
            picked_line,
            borders,
        };
        CanvasReport::observe(cx, snapshot);
        let marks = self.canvas_marks(frame, cx);
        let seq_of = |id: BoxId| {
            let ix = frame.boxes().iter().position(|column| column.id == id)?;
            Some((ix, frame.boxes()[ix].seq))
        };
        let mut shown: Vec<(u64, [[f32; 2]; 4])> = marks
            .connectors
            .iter()
            .filter_map(|id| {
                let (ix, seq) = seq_of(*id)?;
                let spots = frame
                    .connector_spots(ix, &self.view)
                    .map(|(_, spot)| spot.coords());
                Some((seq, spots))
            })
            .collect();
        shown.sort_by_key(|(seq, _)| *seq);
        shown.dedup_by_key(|(seq, _)| *seq);
        let target = marks.target.and_then(|(id, side)| {
            let (_, seq) = seq_of(id)?;
            Some((seq, side.map(BoxSide::key)))
        });
        CanvasReport::observe_connectors(
            cx,
            ConnectorsLine {
                boxes: shown,
                target,
            },
        );
    }

    /// Changes the canvas's view or pointer, if this is a canvas, and draws
    /// the result. Any direct pan, scroll, pinch, or pointer gesture cancels
    /// an in-flight camera tween immediately. A view that moved is saved once
    /// it stays still, and drops a pending click, as any pan or zoom does.
    pub(super) fn on_canvas(
        &mut self,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut Canvas, Bounds<Pixels>),
    ) {
        let viewport = self.view.viewport();
        let Some(canvas) = &mut self.canvas else {
            return;
        };
        canvas.cancel_tween();
        let before = canvas.view;
        change(canvas, viewport);
        if canvas.view != before {
            self.view_moved(cx);
        }
        cx.notify();
    }

    /// Tweens the canvas camera over `motion::CAMERA` (165 ms ease-out) from
    /// its current view to the target produced by `target_fn` (starting from
    /// the current logical destination so rapid zoom clicks compound cleanly).
    pub(super) fn tween_canvas(
        &mut self,
        cx: &mut Context<Self>,
        target_fn: impl FnOnce(&mut CanvasView, Bounds<Pixels>),
    ) {
        let viewport = self.view.viewport();
        let Some(canvas) = &mut self.canvas else {
            return;
        };
        let mut target = canvas.target_view();
        target_fn(&mut target, viewport);
        let changed = target != canvas.view || target != canvas.target_view();
        let has_room = viewport.size.width > px(0.) && viewport.size.height > px(0.);
        if canvas.painted && has_room && motion::enabled() {
            canvas.tween_to(target, motion::CAMERA);
        } else {
            canvas.cancel_tween();
            canvas.view = target;
        }
        if changed {
            self.view_moved(cx);
        }
        cx.notify();
    }

    /// The view moved: it is saved once it stays still for
    /// `VIEW_SAVE_DELAY`, and a pending click is dropped, as any pan or
    /// zoom drops it.
    fn view_moved(&mut self, cx: &mut Context<Self>) {
        let Some(canvas) = &mut self.canvas else {
            return;
        };
        let zoom = canvas.view.zoom();
        Report::record(cx, |report| {
            report.view_changes.push(Instant::now());
            report.view_zooms.push(zoom);
        });
        if let Pointer::Pending { .. } = canvas.pointer {
            canvas.pointer = Pointer::Idle;
        }
        canvas.save = Some(cx.spawn(async move |editor, cx| {
            cx.background_executor().timer(VIEW_SAVE_DELAY).await;
            let _ = editor.update(cx, |editor, cx| editor.save_view(cx));
        }));
    }

    /// Keeps where a canvas is viewed, through `Library::set_view`, which
    /// stores it only when it changed. Called once the view stays still,
    /// and when the Space, the window, or the app closes. Pages has no view
    /// to keep.
    pub fn save_view(&mut self, cx: &mut App) {
        let Some(canvas) = &mut self.canvas else {
            return;
        };
        canvas.save = None;
        // The view kept is the one under the Ribbon's first line alone, so
        // the note opens where it was on screen, whatever lines were open.
        let shown = canvas.target_view().before_shift(self.shifted);
        let (space, Some(view)) = (self.space, shown.saved()) else {
            return;
        };
        self.library
            .update(cx, |library, _| library.set_view(space, view));
    }

    /// An arrow key with nothing picked shows more of the canvas that way,
    /// `PAN_FAR` with `Shift`.
    pub(super) fn pan_by_keys(&mut self, dir: [f32; 2], far: bool, cx: &mut Context<Self>) {
        let step = if far { PAN_FAR } else { PAN_STEP };
        self.on_canvas(cx, |canvas, viewport| {
            canvas
                .view
                .pan(point(px(-dir[0] * step), px(-dir[1] * step)), viewport)
        });
    }

    /// `Ctrl+=` and `Ctrl+-` zoom a step in or out around the view's
    /// centre, and `Ctrl+0`, as `None`, goes back to 100%.
    pub(super) fn zoom_by_keys(&mut self, steps: Option<i32>, cx: &mut Context<Self>) {
        if self.canvas.is_none() {
            // A step goes from the zoom the pane shows, fit width or not,
            // and leaves fit width for this note. `Ctrl+0` goes back to
            // 100%, at fit width when the pane is narrower.
            let zoom = match steps {
                Some(steps) => super::surface::step_page_zoom(self.view.zoom(), steps),
                None => 1.,
            };
            self.page_fit = steps.is_none();
            self.set_page_zoom(zoom, cx);
            cx.notify();
            return;
        }
        self.tween_canvas(cx, |view, viewport| match steps {
            Some(steps) => view.step(steps, viewport.center(), viewport),
            None => view.actual_size(viewport.center(), viewport),
        });
    }

    /// Fits a note space never viewed to what `frame` holds, keeping clear
    /// of `foot`, while `FitFirst` wants it, and returns the view then.
    /// With `last`, this paint's fit is its final one when the frame is
    /// measured; before that, a paint's first fit leaves it waiting.
    fn fit_first_view(
        &mut self,
        document: &flumen_model::Document,
        frame: &Frame,
        viewport: Bounds<Pixels>,
        foot: Pixels,
        last: bool,
    ) -> Option<surface::ViewMap> {
        let canvas = self.canvas.as_mut()?;
        if !canvas.fit_first.wants(canvas.view) {
            canvas.fit_first = FitFirst::Off;
            return None;
        }
        let Some(bounds) = super::canvas_export::content_bounds(document, frame) else {
            canvas.fit_first = FitFirst::Off;
            return None;
        };
        let clear = Bounds::new(
            viewport.origin,
            gpui::size(
                viewport.size.width,
                (viewport.size.height - foot).max(px(1.)),
            ),
        );
        canvas.view.fit(bounds.bounds(), clear);
        canvas.fit_first = FitFirst::after(Some(canvas.view), last && frame.measured());
        Some(canvas.view.map(viewport))
    }

    /// The note menu's **Fit all**: `zoom_to_fit`, from outside the editor.
    pub fn fit_all(&mut self, cx: &mut Context<Self>) {
        self.zoom_to_fit(cx);
    }

    /// The pane column's Fit: shows everything on the canvas (boxes,
    /// drawings, shapes, and lines) at the largest step that holds it all,
    /// never above 100%. An empty canvas goes to 100%.
    pub(super) fn zoom_to_fit(&mut self, cx: &mut Context<Self>) {
        if self.canvas.is_none() {
            // A note page goes back to fit width. In a pane narrower than
            // the sheet at its zoom that is all, so the note keeps its zoom
            // for a wider pane; in a wider one the sheet's width fits the
            // pane, up to 100%, as before.
            let width = self.view.viewport().size.width;
            let (_, narrower) = super::surface::shown_page_zoom(self.page_zoom, true, width);
            self.page_fit = true;
            if !narrower {
                self.set_page_zoom(super::surface::fit_zoom(width), cx);
            }
            cx.notify();
            return;
        }
        let document = self.document(cx);
        let bounds = self.frame.as_ref().and_then(|frame| {
            super::canvas_export::content_bounds(document, frame).map(|rect| rect.bounds())
        });
        // What fits keeps clear of the Dock at the pane's foot.
        let foot = self.foot_room();
        self.tween_canvas(cx, |view, viewport| match bounds {
            Some(bounds) => {
                let clear = Bounds::new(
                    viewport.origin,
                    gpui::size(
                        viewport.size.width,
                        (viewport.size.height - foot).max(px(1.)),
                    ),
                );
                view.fit(bounds, clear)
            }
            None => view.actual_size(viewport.center(), viewport),
        });
    }

    /// `Shift+2` and **Zoom to it**: shows what is picked, as large as fits up
    /// to 100%, clear of the Dock at the pane's foot. With nothing picked it
    /// does nothing.
    pub(super) fn zoom_to_pick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.canvas.is_none() || self.pdf {
            return;
        }
        let Some(picked) = self.pick_now() else {
            return;
        };
        let frame = self.fresh_frame(window, cx);
        let Some(rect) = self.pick_rect(&frame, &picked, None, cx) else {
            return;
        };
        let foot = self.foot_room();
        self.tween_canvas(cx, |view, viewport| {
            let clear = Bounds::new(
                viewport.origin,
                gpui::size(
                    viewport.size.width,
                    (viewport.size.height - foot).max(px(1.)),
                ),
            );
            view.fit(rect.bounds(), clear)
        });
    }

    /// The wheel scrolls, `Shift`+wheel scrolls sideways, a touchpad pans
    /// by its exact pixels in both directions, and `Ctrl`+wheel zooms a
    /// step a notch around the pointer.
    /// Steps a note page's zoom by whole levels as `notches` add up, in
    /// when positive: the wheel with `Ctrl`, a touchpad's pinch, which
    /// Windows often sends as the same, and a pinch's own events. The page
    /// keeps the caret in view as it reflows.
    pub(super) fn page_zoom_by(&mut self, notches: f32, cx: &mut Context<Self>) {
        self.page_notches += notches;
        let steps = self.page_notches.trunc();
        if steps == 0. {
            return;
        }
        self.page_notches -= steps;
        let zoom = (0..steps.abs() as i32).fold(self.view.zoom(), |zoom, _| {
            super::surface::step_page_zoom(zoom, steps.signum() as i32)
        });
        self.page_fit = false;
        self.set_page_zoom(zoom, cx);
        cx.notify();
    }

    pub(super) fn canvas_wheel(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        self.on_canvas(cx, |canvas, viewport| {
            if command_held(&event.modifiers) {
                canvas.notches += match event.delta {
                    ScrollDelta::Lines(lines) => lines.y / LINES_PER_NOTCH,
                    ScrollDelta::Pixels(pixels) => pixels.y / (WHEEL_LINE * LINES_PER_NOTCH),
                };
                let steps = canvas.notches.trunc();
                canvas.notches -= steps;
                canvas.view.step(steps as i32, event.position, viewport);
                return;
            }
            let mut by = event.delta.pixel_delta(WHEEL_LINE);
            if event.modifiers.shift && by.x == px(0.) {
                by = point(by.y, px(0.));
            }
            canvas.view.pan(by, viewport);
        });
        if command_held(&event.modifiers)
            && let Some(canvas) = &self.canvas
        {
            let zoom = canvas.view.zoom();
            Report::record(cx, |report| report.zoom_steps.push(zoom));
        }
    }

    /// Whether a pinch has started and not ended, so its later events
    /// reach the canvas wherever the pointer has gone.
    pub(super) fn pinching(&self) -> bool {
        self.canvas
            .as_ref()
            .is_some_and(|canvas| canvas.pinch_from.is_some())
    }

    /// A pinch zooms freely around its centre and snaps to the nearest
    /// step when it ends. A cancelled one puts the view back.
    pub(super) fn pinch(&mut self, event: &PinchEvent, cx: &mut Context<Self>) {
        if self.canvas.is_none() {
            // A note page steps its zoom as the pinch goes, one level each
            // time the fingers have spread or closed by `PAGE_PINCH_STEP`.
            match event.phase {
                TouchPhase::Moved => self.page_zoom_by(event.delta / super::PAGE_PINCH_STEP, cx),
                _ => self.page_notches = 0.,
            }
            return;
        }
        self.wheeled = Some(Wheeled::Zoom);
        self.on_canvas(cx, |canvas, viewport| match event.phase {
            TouchPhase::Started => canvas.pinch_from = Some(canvas.view),
            TouchPhase::Moved => {
                canvas.pinch_from.get_or_insert(canvas.view);
                canvas
                    .view
                    .scale(1. + event.delta, event.position, viewport);
            }
            TouchPhase::Ended => {
                canvas.pinch_from = None;
                canvas.view.snap(event.position, viewport);
            }
            TouchPhase::Cancelled => {
                if let Some(from) = canvas.pinch_from.take() {
                    canvas.view = from;
                }
            }
        });
    }
}

#[cfg(test)]
mod fit_first_tests {
    use super::*;

    #[test]
    fn a_never_viewed_note_space_is_fitted_until_measured_or_moved() {
        let fitted = CanvasView::open(None);
        let moved = CanvasView::open(flumen_model::Viewport::new([10., 20.], 2.));
        assert!(FitFirst::Waiting.wants(fitted), "the first paint fits");
        assert_eq!(
            FitFirst::after(Some(fitted), false),
            FitFirst::Fitted(fitted),
            "text still to measure keeps fitting"
        );
        assert!(
            FitFirst::Fitted(fitted).wants(fitted),
            "the next paint fits again"
        );
        assert!(
            !FitFirst::Fitted(fitted).wants(moved),
            "a pan or a zoom stops it"
        );
        assert_eq!(
            FitFirst::after(Some(fitted), true),
            FitFirst::Off,
            "measured, it stops"
        );
        assert_eq!(
            FitFirst::after(None, false),
            FitFirst::Off,
            "an empty note space keeps its inset"
        );
        assert!(!FitFirst::Off.wants(fitted));
        assert_ne!(fitted, moved);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::size;

    #[test]
    fn camera_tween_interpolates_smoothly_and_settles_with_zero_drift() {
        let viewport = Bounds::new(point(px(0.), px(0.)), size(px(800.), px(600.)));
        let from = CanvasView::open(None);
        let mut to = from;
        to.step(4, viewport.center(), viewport);

        let mid = CanvasView::interpolate(from, to, 0.5, viewport);
        assert!(mid.zoom() > from.zoom() && mid.zoom() < to.zoom());

        // Center point in canvas coordinates remains invariant during centered zoom.
        let from_center = from.map(viewport).to_page(viewport.center());
        let mid_center = mid.map(viewport).to_page(viewport.center());
        let to_center = to.map(viewport).to_page(viewport.center());
        assert!((from_center.coords()[0] - mid_center.coords()[0]).abs() < 0.05);
        assert!((from_center.coords()[1] - mid_center.coords()[1]).abs() < 0.05);
        assert!((from_center.coords()[0] - to_center.coords()[0]).abs() < 0.05);

        let t0 = Instant::now();
        let tween = CameraTween {
            from,
            to,
            started: t0,
            duration: motion::CAMERA,
        };
        let (done_view, running) = tween.sample(t0 + motion::CAMERA, viewport);
        assert!(!running);
        assert_eq!(done_view, to);
    }

    #[test]
    fn cancelling_camera_tween_stops_animation_in_place() {
        let viewport = Bounds::new(point(px(0.), px(0.)), size(px(800.), px(600.)));
        let mut canvas = Canvas::open(None);
        let from = canvas.view;
        let mut to = from;
        to.pan(point(px(-200.), px(-100.)), viewport);
        let t0 = Instant::now();
        canvas.tween = Some(CameraTween {
            from,
            to,
            started: t0,
            duration: motion::CAMERA,
        });
        let (moved, running) = canvas.advance_tween(t0 + Duration::from_millis(50), viewport);
        if motion::enabled() {
            assert!(moved);
            assert!(running);
        }
        let mid_view = canvas.view;
        canvas.cancel_tween();
        assert!(canvas.tween.is_none());
        assert_eq!(canvas.view, mid_view);
        assert_eq!(
            canvas.advance_tween(t0 + motion::CAMERA, viewport),
            (false, false)
        );
    }
}
