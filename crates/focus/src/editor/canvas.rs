//! The editor on a canvas: which blocks each box holds, shaping what the
//! view shows, and moving the view. What the pointer does is in
//! `pointer.rs`.

use std::cell::RefCell;
use std::collections::HashSet;
use std::ops::Range;
use std::rc::Rc;
use std::time::{Duration, Instant};

use focus_model::{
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
use crate::report::{
    BoxLine, CanvasReport, CanvasSnapshot, ConnectionLine, ConnectorsLine, Report, StrokeLine,
};

/// How long the view must stay still before it is saved.
const VIEW_SAVE_DELAY: Duration = Duration::from_millis(500);
/// How far an arrow key pans, in window pixels, and with `Shift`.
const PAN_STEP: f32 = 40.;
const PAN_FAR: f32 = 200.;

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
    /// Saves the view once it has stayed still for `VIEW_SAVE_DELAY`. A new
    /// move replaces it, which cancels the old wait.
    save: Option<Task<()>>,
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
}

impl Canvas {
    pub fn open(saved: Option<Viewport>) -> Canvas {
        Canvas {
            view: CanvasView::open(saved),
            pointer: Pointer::Idle,
            hover: Under::Empty,
            near: None,
            save: None,
            notches: 0.,
            pinch_from: None,
            placed: None,
            pick_ink: RefCell::new(None),
            label: None,
        }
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
        for (ix, (block, _)) in blocks.iter().enumerate() {
            let textbox = block
                .textbox()
                .and_then(|id| document.textbox(id))
                .expect("every block of a canvas is in a box it holds");
            match runs.last_mut() {
                Some((last, run)) if last.id == textbox.id() => run.end = ix + 1,
                _ => runs.push((reshape.shown(textbox), ix..ix + 1)),
            }
        }
        let mut rooms = vec![surface::box_room(px(0.)); blocks.len()];
        for (shown, run) in &runs {
            rooms[run.clone()].fill(surface::box_room(px(shown.width)));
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
            .document(self.space)
            .expect("the editor's document stays loaded");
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
        let canvas = self
            .canvas
            .as_mut()
            .expect("a canvas editor has a canvas view");
        let before = canvas.view;
        canvas.view.clamp(viewport);
        let clamped = canvas.view != before;
        let canvas = &*canvas;
        let mut view = canvas.view.map(viewport);
        let reshape = canvas.pointer.reshape();
        let library = self.library.clone();
        let document = library
            .read(cx)
            .document(self.space)
            .expect("the editor's document stays loaded");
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
                if self.centre
                    && let Some(ix) = frame.box_of(at.block)
                {
                    canvas.view.centre(frame.boxes()[ix].bounds, viewport);
                }
                // A box taller or wider than the view, centred, can still
                // leave the caret out of it.
                canvas.view.reveal(rect, viewport);
                revealed = canvas.view != before;
                view = canvas.view.map(viewport);
            }
            self.reveal = false;
            self.centre = false;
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
        let pending = !frame.measured();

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
            let took: Duration = started.elapsed();
            let _ = FIRST_FRAME_SHAPING.set((shaped, took));
            self.track_measuring(shaped, took, pending, &frame, cx);
            self.observe_canvas(&frame, cx);
            self.observe_faces(&frame, cx);
            if revealed {
                self.view_moved(cx);
            }
            self.wants_next_frame = pending || self.cards.animating();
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
        let spot = |point: focus_model::Point| {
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
        let box_seq = |id| document.textbox(id).map_or(0, focus_model::TextBox::seq);
        let lines = self.canvas_lines(frame, cx);
        let connections: Vec<ConnectionLine> = lines
            .iter()
            .filter_map(|line| {
                let connection = document.connection(line.id)?;
                let (from, to) = (connection.from(), connection.to());
                let end = |end: focus_model::End| match end.at {
                    focus_model::EndAt::Box { textbox, side } => (box_seq(textbox), side.key()),
                    focus_model::EndAt::Shape { side, .. } => (0, side.key()),
                    focus_model::EndAt::Free { .. } => (0, "free"),
                };
                let (from_end, to_end) = (end(from), end(to));
                Some(ConnectionLine {
                    seq: line.seq,
                    from: (from_end.0, from_end.1, from.head.key()),
                    to: (to_end.0, to_end.1, to.head.key()),
                    tint: connection.tint().key(),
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
            .filter_map(|textbox| Some((textbox.seq(), textbox.border()?.key())))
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
    /// the result. A view that moved is saved once it stays still, and
    /// drops a pending click, as any pan or zoom does.
    pub(super) fn on_canvas(
        &mut self,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut Canvas, Bounds<Pixels>),
    ) {
        let viewport = self.view.viewport();
        let Some(canvas) = &mut self.canvas else {
            return;
        };
        let before = canvas.view;
        change(canvas, viewport);
        if canvas.view != before {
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
        let (space, Some(view)) = (self.space, canvas.view.saved()) else {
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
        self.on_canvas(cx, |canvas, viewport| match steps {
            Some(steps) => canvas.view.step(steps, viewport.center(), viewport),
            None => canvas.view.actual_size(viewport.center(), viewport),
        });
    }

    /// The pane column's Fit: shows every box at the largest step that
    /// holds them all, never above 100%. An empty canvas goes to 100%.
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
        let bounds = self.frame.as_ref().and_then(|frame| {
            frame
                .boxes()
                .iter()
                .map(|column| column.bounds)
                .reduce(|all, bounds| all.union(&bounds))
        });
        self.on_canvas(cx, |canvas, viewport| match bounds {
            Some(bounds) => canvas.view.fit(bounds, viewport),
            None => canvas.view.actual_size(viewport.center(), viewport),
        });
    }

    /// The wheel scrolls, `Shift`+wheel scrolls sideways, a touchpad pans
    /// by its exact pixels in both directions, and `Ctrl`+wheel zooms a
    /// step a notch around the pointer.
    pub(super) fn canvas_wheel(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        self.on_canvas(cx, |canvas, viewport| {
            if event.modifiers.control {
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
        if event.modifiers.control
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
        if self.canvas.is_some() {
            self.wheeled = Some(Wheeled::Zoom);
        }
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
