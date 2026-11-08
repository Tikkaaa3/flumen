//! The editor for one Pages Space. One entity edits the whole document. It
//! reads the blocks from `Library` every frame and keeps no copy.

mod element;
mod input;
mod layout;
mod motion;
mod surface;

use std::collections::HashSet;
use std::rc::Rc;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use focus_model::{
    BlockId, DeleteBy, Document, Edit, InsertBy, Mark, MarkSet, Point as Caret, Selection, SpaceId,
    Timestamp,
};
use gpui::{
    App, Bounds, ClipboardItem, Context, CursorStyle, Entity, FocusHandle, Focusable, KeyBinding,
    MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Point, ScrollEvent, Window, actions, div,
    point, prelude::*, px,
};

use crate::report::{Measured, Report};
use crate::shell::AppLibrary;
use crate::theme::Theme;
use element::DocumentElement;
use layout::{Affinity, BlockLayout, BlockStyle, Cache, Key};
use motion::{Dir, Unit};
use surface::{Frame, Metrics, Placed, Spot, Surface};

const CONTEXT: &str = "Editor";
const MAX_COLUMN: Pixels = px(720.);
const MIN_COLUMN: Pixels = px(240.);
const SIDE_MARGIN: Pixels = px(32.);
const TOP_MARGIN: Pixels = px(24.);
/// Shaping all 200 blocks of a 20-page document cold takes about 82 ms, so
/// a frame shapes what is on screen and then at most this much more.
const MEASURE_BUDGET: Duration = Duration::from_millis(3);
/// Room kept between a revealed caret and the viewport edge.
const REVEAL_MARGIN: Pixels = px(24.);
const WHEEL_LINE: Pixels = px(26.);
/// How much of the mouse's distance past the viewport edge a drag scrolls
/// per frame.
const DRAG_SCROLL: f32 = 0.25;

/// What the first frame shaped and how long that took, for
/// `--exit-after-first-frame`.
pub static FIRST_FRAME_SHAPING: OnceLock<(usize, Duration)> = OnceLock::new();

actions!(
    editor,
    [
        Left,
        Right,
        Up,
        Down,
        WordLeft,
        WordRight,
        Home,
        End,
        DocumentStart,
        DocumentEnd,
        SelectLeft,
        SelectRight,
        SelectUp,
        SelectDown,
        SelectWordLeft,
        SelectWordRight,
        SelectHome,
        SelectEnd,
        SelectDocumentStart,
        SelectDocumentEnd,
        SelectAll,
        Backspace,
        Delete,
        DeleteWordBack,
        DeleteWordForward,
        Newline,
        ToggleDone,
        Bold,
        Italic,
        InlineCode,
        Copy,
        Cut,
        Paste,
        Undo,
        Redo,
    ]
);

pub fn bind_keys(cx: &mut App) {
    let context = Some(CONTEXT);
    cx.bind_keys([
        KeyBinding::new("left", Left, context),
        KeyBinding::new("right", Right, context),
        KeyBinding::new("up", Up, context),
        KeyBinding::new("down", Down, context),
        KeyBinding::new("ctrl-left", WordLeft, context),
        KeyBinding::new("ctrl-right", WordRight, context),
        KeyBinding::new("home", Home, context),
        KeyBinding::new("end", End, context),
        KeyBinding::new("ctrl-home", DocumentStart, context),
        KeyBinding::new("ctrl-end", DocumentEnd, context),
        KeyBinding::new("shift-left", SelectLeft, context),
        KeyBinding::new("shift-right", SelectRight, context),
        KeyBinding::new("shift-up", SelectUp, context),
        KeyBinding::new("shift-down", SelectDown, context),
        KeyBinding::new("ctrl-shift-left", SelectWordLeft, context),
        KeyBinding::new("ctrl-shift-right", SelectWordRight, context),
        KeyBinding::new("shift-home", SelectHome, context),
        KeyBinding::new("shift-end", SelectEnd, context),
        KeyBinding::new("ctrl-shift-home", SelectDocumentStart, context),
        KeyBinding::new("ctrl-shift-end", SelectDocumentEnd, context),
        KeyBinding::new("ctrl-a", SelectAll, context),
        KeyBinding::new("backspace", Backspace, context),
        KeyBinding::new("delete", Delete, context),
        KeyBinding::new("ctrl-backspace", DeleteWordBack, context),
        KeyBinding::new("ctrl-delete", DeleteWordForward, context),
        KeyBinding::new("enter", Newline, context),
        KeyBinding::new("ctrl-enter", ToggleDone, context),
        KeyBinding::new("ctrl-b", Bold, context),
        KeyBinding::new("ctrl-i", Italic, context),
        KeyBinding::new("ctrl-`", InlineCode, context),
        KeyBinding::new("ctrl-c", Copy, context),
        KeyBinding::new("ctrl-x", Cut, context),
        KeyBinding::new("ctrl-v", Paste, context),
        KeyBinding::new("ctrl-z", Undo, context),
        KeyBinding::new("ctrl-y", Redo, context),
        KeyBinding::new("ctrl-shift-z", Redo, context),
    ]);
}

/// The scroll position as a distance below the top of a block's text, so
/// estimates replaced above the viewport never move the text being read.
#[derive(Clone, Copy, PartialEq, Debug)]
struct ScrollAnchor {
    block: BlockId,
    offset: Pixels,
}

/// The first pass over a document that shapes every block.
struct Measuring {
    started: Instant,
    shaping: Duration,
    passes: u32,
}

/// A mouse drag that extends the selection by the unit its click chose.
struct Drag {
    unit: DragUnit,
    /// The unit under the first click, which the selection always keeps.
    first: (Caret, Caret),
    /// The mouse in window coordinates.
    position: Point<Pixels>,
}

#[derive(Clone, Copy, PartialEq)]
enum DragUnit {
    Char,
    Word,
    Block,
}

pub struct DocumentEditor {
    library: Entity<AppLibrary>,
    space: SpaceId,
    focus: FocusHandle,
    selection: Selection,
    affinity: Affinity,
    /// The x Up and Down aim for, kept across vertical moves.
    goal_x: Option<Pixels>,
    /// The IME composition. Its text is real document text in one block.
    marked: Option<(Caret, Caret)>,
    /// Set by a mark shortcut with a collapsed caret: the marks the next
    /// typed text takes. Any caret move or edit clears them.
    typing_marks: Option<MarkSet>,
    drag: Option<Drag>,
    layouts: Cache,
    surface: Surface,
    /// The last placement, for hit-testing and IME bounds.
    frame: Option<Rc<Frame>>,
    viewport: Bounds<Pixels>,
    scroll: ScrollAnchor,
    /// Set by edits and caret moves: the next frame scrolls the caret into
    /// view.
    reveal: bool,
    /// Window position of the frame's origin, set every prepaint.
    origin: Point<Pixels>,
    measuring: Option<Measuring>,
    /// When the input being handled reached the editor.
    input_at: Option<Instant>,
    /// Inputs that changed the document and wait for the frame that draws
    /// them, for `--report-latency`.
    undrawn: Vec<Instant>,
}

impl DocumentEditor {
    /// The document must be in memory. `Library` never evicts one, so it
    /// stays there for the editor's life.
    pub fn new(library: Entity<AppLibrary>, space: SpaceId, cx: &mut Context<Self>) -> Self {
        let start = library
            .read(cx)
            .document(space)
            .expect("the editor opens a loaded document")
            .start();
        DocumentEditor {
            library,
            space,
            focus: cx.focus_handle(),
            selection: Selection::caret(start),
            affinity: Affinity::Downstream,
            goal_x: None,
            marked: None,
            typing_marks: None,
            drag: None,
            layouts: Cache::default(),
            surface: Surface::Column {
                width: MAX_COLUMN,
                top: TOP_MARGIN,
            },
            frame: None,
            viewport: Bounds::default(),
            scroll: ScrollAnchor {
                block: start.block,
                offset: -TOP_MARGIN,
            },
            reveal: false,
            origin: Point::default(),
            measuring: Some(Measuring {
                started: Instant::now(),
                shaping: Duration::ZERO,
                passes: 0,
            }),
            input_at: None,
            undrawn: vec![],
        }
    }

    /// Stamps an input as it reaches the editor, so the latency includes
    /// the edit work.
    fn begin_input(&mut self) {
        self.input_at = Some(Instant::now());
    }

    /// Called while drawing a frame. GPUI runs next-frame callbacks when the
    /// following frame starts, so each edit drawn now is timed from its input
    /// to then.
    fn time_drawn_inputs(&mut self, window: &mut Window, cx: &App) {
        if self.undrawn.is_empty() || !cx.has_global::<Report>() {
            self.undrawn.clear();
            return;
        }
        let inputs = std::mem::take(&mut self.undrawn);
        window.on_next_frame(move |_, cx| {
            Report::record(cx, |report| {
                report
                    .latencies
                    .extend(inputs.iter().map(|input| input.elapsed()));
            });
        });
    }

    pub fn space(&self) -> SpaceId {
        self.space
    }

    fn document<'a>(&self, cx: &'a App) -> &'a Document {
        self.library
            .read(cx)
            .document(self.space)
            .expect("the editor's document stays loaded")
    }

    fn key(&self, block: BlockId, rev: focus_model::Rev, cx: &App) -> Key {
        Key {
            rev,
            width: self.column_width(),
            theme: *cx.global::<Theme>(),
            marked: self
                .marked
                .filter(|(start, _)| start.block == block)
                .map(|(start, end)| start.offset..end.offset),
        }
    }

    fn column_width(&self) -> Pixels {
        match self.surface {
            Surface::Column { width, .. } => width,
        }
    }

    /// Lays the document out for a viewport. Blocks on screen, and the
    /// caret's block when it must be revealed, are shaped now. Others keep
    /// a fresh layout or an estimate, and up to `MEASURE_BUDGET` of them are
    /// shaped per pass until none is left.
    fn prepare(
        &mut self,
        viewport: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Rc<Frame> {
        self.viewport = viewport;
        let column = (viewport.size.width - SIDE_MARGIN * 2.).clamp(MIN_COLUMN, MAX_COLUMN);
        self.surface = Surface::Column {
            width: column,
            top: TOP_MARGIN,
        };
        let library = self.library.clone();
        let document = library
            .read(cx)
            .document(self.space)
            .expect("the editor's document stays loaded");
        let blocks: Vec<_> = document.iter().collect();
        let keys: Vec<Key> = blocks
            .iter()
            .map(|(block, rev)| self.key(block.id(), *rev, cx))
            .collect();
        let mut metrics: Vec<Metrics> = blocks
            .iter()
            .zip(&keys)
            .map(
                |((block, _), key)| match self.layouts.fresh(block.id(), key) {
                    Some(layout) => Metrics::Measured(layout),
                    None => Metrics::Estimated {
                        style: BlockStyle::of(block.kind()),
                        height: self
                            .layouts
                            .stale_height(block.id())
                            .unwrap_or_else(|| layout::estimate(block, column)),
                    },
                },
            )
            .collect();
        let markers = document.markers();
        let place = |metrics: &[Metrics], surface: &Surface| {
            surface.place(
                blocks
                    .iter()
                    .zip(metrics)
                    .zip(&markers)
                    .map(|(((block, _), metrics), marker)| Placed {
                        id: block.id(),
                        metrics: metrics.clone(),
                        marker: *marker,
                    })
                    .collect(),
            )
        };
        let caret = document.index_of(self.selection.head.block);
        let drag_scroll = self.drag_scroll(viewport);
        let anchor = match document.index_of(self.scroll.block) {
            Some(ix) => (ix, self.scroll.offset + drag_scroll),
            None => (caret.unwrap_or(0), px(0.)),
        };
        let started = Instant::now();
        let mut shaped = 0;
        let mut frame = place(&metrics, &self.surface);
        loop {
            let top = frame.text_top(anchor.0).unwrap_or_default() + anchor.1;
            let mut needed: Vec<usize> = frame
                .visible(top, top + viewport.size.height)
                .map(|piece| piece.block)
                .filter(|ix| frame.blocks[*ix].layout().is_none())
                .collect();
            if let Some(ix) = caret
                && frame.blocks[ix].layout().is_none()
            {
                needed.push(ix);
            }
            if needed.is_empty() {
                break;
            }
            for ix in needed {
                metrics[ix] =
                    Metrics::Measured(self.layouts.shape(blocks[ix].0, keys[ix].clone(), window));
                shaped += 1;
            }
            frame = place(&metrics, &self.surface);
        }
        let _ = FIRST_FRAME_SHAPING.set((shaped, started.elapsed()));

        let budget = Instant::now() + MEASURE_BUDGET;
        let mut pending = false;
        let mut background = 0;
        for ix in 0..metrics.len() {
            if matches!(metrics[ix], Metrics::Measured(_)) {
                continue;
            }
            if Instant::now() >= budget {
                pending = true;
                break;
            }
            metrics[ix] =
                Metrics::Measured(self.layouts.shape(blocks[ix].0, keys[ix].clone(), window));
            background += 1;
        }
        if background > 0 {
            frame = place(&metrics, &self.surface);
        }
        shaped += background;
        self.track_measuring(shaped, started.elapsed(), pending, metrics.len(), cx);

        let mut top = frame.text_top(anchor.0).unwrap_or_default() + anchor.1;
        if self.reveal
            && let Some(rect) = self.caret_rect(&frame)
        {
            let height = viewport.size.height;
            if rect.top() - REVEAL_MARGIN < top {
                top = rect.top() - REVEAL_MARGIN;
            } else if rect.bottom() + REVEAL_MARGIN > top + height {
                top = rect.bottom() + REVEAL_MARGIN - height;
            }
        }
        self.reveal = false;
        let top = top.clamp(px(0.), (frame.height - viewport.size.height).max(px(0.)));
        let (ix, offset) = frame.anchor_at(top);
        self.scroll = ScrollAnchor {
            block: frame.blocks[ix].id,
            offset,
        };
        let left = ((viewport.size.width - frame.width) / 2.).max(px(0.));
        self.origin = point(viewport.left() + left, viewport.top() - top);

        if self.layouts.len() > frame.blocks.len() {
            let live: HashSet<BlockId> = frame.blocks.iter().map(|placed| placed.id).collect();
            self.layouts.retain(|id| live.contains(&id));
        }
        let frame = Rc::new(frame);
        self.frame = Some(frame.clone());
        if drag_scroll != px(0.) {
            self.extend_drag(cx);
        }
        if pending || drag_scroll != px(0.) {
            let editor = cx.entity();
            window.on_next_frame(move |_, cx| editor.update(cx, |_, cx| cx.notify()));
        }
        frame
    }

    fn track_measuring(
        &mut self,
        shaped: usize,
        took: Duration,
        pending: bool,
        blocks: usize,
        cx: &mut Context<Self>,
    ) {
        let Some(measuring) = &mut self.measuring else {
            return;
        };
        measuring.passes += 1;
        if shaped > 0 {
            measuring.shaping += took;
        }
        if pending {
            return;
        }
        let measured = Measured {
            blocks,
            shaping: measuring.shaping,
            passes: measuring.passes,
            wall: measuring.started.elapsed(),
        };
        self.measuring = None;
        Report::record(cx, |report| {
            report.measured.get_or_insert(measured);
        });
    }

    /// A frame that matches the document now. Key handlers call it, since
    /// an edit since the last paint may have changed the blocks.
    fn fresh_frame(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Rc<Frame> {
        self.prepare(self.viewport, window, cx)
    }

    /// A block's layout from `frame`, shaped now when it was only estimated.
    fn layout_of(
        &mut self,
        frame: &Frame,
        ix: usize,
        window: &mut Window,
        cx: &App,
    ) -> Rc<BlockLayout> {
        if let Some(layout) = frame.blocks[ix].layout() {
            return layout.clone();
        }
        let (block, rev) = self
            .document(cx)
            .iter()
            .nth(ix)
            .expect("a fresh frame has the document's blocks");
        let key = self.key(block.id(), rev, cx);
        self.layouts.shape(block, key, window)
    }

    fn caret_rect(&self, frame: &Frame) -> Option<Bounds<Pixels>> {
        let head = Spot {
            block: frame.index_of(self.selection.head.block)?,
            offset: self.selection.head.offset,
        };
        frame.caret_rect(head, self.affinity)
    }

    /// The caret, or the selection's rectangles, in frame coordinates.
    fn selection_geometry(
        &self,
        frame: &Frame,
        cx: &App,
    ) -> (Option<Bounds<Pixels>>, Vec<Bounds<Pixels>>) {
        if self.selection.is_caret() {
            return (self.caret_rect(frame), vec![]);
        }
        let spot = |point: Caret| {
            Some(Spot {
                block: frame.index_of(point.block)?,
                offset: point.offset,
            })
        };
        let rects = self
            .document(cx)
            .range(self.selection.anchor, self.selection.head)
            .and_then(|range| Some(frame.selection_rects(spot(range.start())?, spot(range.end())?)))
            .unwrap_or_default();
        (None, rects)
    }

    /// Moves the head, and the anchor too unless `select`. Every caret move
    /// ends here.
    fn move_head(&mut self, head: Caret, select: bool, affinity: Affinity, cx: &mut Context<Self>) {
        self.selection = if select {
            Selection {
                anchor: self.selection.anchor,
                head,
            }
        } else {
            Selection::caret(head)
        };
        self.affinity = affinity;
        self.goal_x = None;
        self.marked = None;
        self.typing_marks = None;
        self.reveal = true;
        cx.notify();
    }

    /// The one path from a user intent to `Library`. Every key, mouse, and
    /// IME edit ends here. Only the editor is notified: the shell and the
    /// Spaces list don't show document content, so a keystroke doesn't
    /// render them again.
    fn apply(
        &mut self,
        edit: impl FnOnce(&Document, Selection) -> Option<Edit>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let (space, at) = (self.space, self.selection);
        let selection = self.library.update(cx, |library, _| {
            let edit = edit(library.document(space)?, at)?;
            library.edit(space, at, edit, Timestamp::now())
        });
        let Some(selection) = selection else {
            self.input_at = None;
            return false;
        };
        self.landed(selection, window, cx);
        true
    }

    /// The caret after an edit, an undo, or a redo.
    fn landed(&mut self, selection: Selection, window: &mut Window, cx: &mut Context<Self>) {
        self.undrawn.extend(self.input_at.take());
        self.selection = selection;
        self.affinity = Affinity::Downstream;
        self.goal_x = None;
        self.marked = None;
        self.typing_marks = None;
        self.reveal = true;
        window.notify_text_input_changed(&self.focus);
        cx.notify();
    }

    fn history(&mut self, redo: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.begin_input();
        let space = self.space;
        let restored = self.library.update(cx, |library, _| {
            let now = Timestamp::now();
            let selection = if redo {
                library.redo(space, now)
            } else {
                library.undo(space, now)
            }?;
            let doc = library.document(space)?;
            let clamp = |point| doc.clamp(point).unwrap_or(doc.start());
            Some(Selection {
                anchor: clamp(selection.anchor),
                head: clamp(selection.head),
            })
        });
        match restored {
            Some(selection) => {
                self.marked = None;
                self.landed(selection, window, cx);
            }
            None => self.input_at = None,
        }
    }

    /// With a selection, toggles `mark` over it. With a caret, toggles it in
    /// the marks the next typed text takes.
    fn toggle_mark(&mut self, mark: Mark, window: &mut Window, cx: &mut Context<Self>) {
        if self.selection.is_caret() {
            let marks = self
                .typing_marks
                .unwrap_or_else(|| self.document(cx).inherited_marks(self.selection.head));
            self.typing_marks = Some(marks.with(mark, !marks.contains(mark)));
            return;
        }
        self.begin_input();
        self.apply(
            |doc, at| {
                Some(Edit::ToggleMark {
                    range: doc.range(at.anchor, at.head)?,
                    mark,
                })
            },
            window,
            cx,
        );
    }

    fn toggle_done(&mut self, block: BlockId, window: &mut Window, cx: &mut Context<Self>) {
        self.begin_input();
        self.apply(|_, _| Some(Edit::ToggleDone { block }), window, cx);
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        let doc = self.document(cx);
        if let Some(range) = doc.range(self.selection.anchor, self.selection.head)
            && !range.is_empty()
        {
            let text = doc.text_in(range);
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        if self.selection.is_caret() {
            return;
        }
        self.copy(&Copy, window, cx);
        self.delete(Dir::Back, Unit::Grapheme, window, cx);
    }

    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        self.begin_input();
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            let target = (self.selection.anchor, self.selection.head);
            self.insert(target, &text, InsertBy::Paste, window, cx);
        }
    }

    /// Replaces `target` with typed, composed, or pasted text, which takes
    /// the marks of the character before it.
    fn insert(
        &mut self,
        target: (Caret, Caret),
        text: &str,
        by: InsertBy,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let typing_marks = self.typing_marks;
        self.apply(
            |doc, _| {
                let range = doc.range(target.0, target.1)?;
                Some(Edit::Insert {
                    range,
                    text: text.into(),
                    marks: typing_marks.unwrap_or_else(|| doc.inherited_marks(range.start())),
                    by,
                })
            },
            window,
            cx,
        )
    }

    /// Backspace and Delete: the selection if there is one, else one
    /// grapheme or word. Backspace at a block start has its own edit, which
    /// turns a list item into a paragraph or joins a paragraph to the block
    /// above.
    fn delete(&mut self, dir: Dir, unit: Unit, window: &mut Window, cx: &mut Context<Self>) {
        self.begin_input();
        self.apply(
            |doc, at| {
                let range = doc.range(at.anchor, at.head)?;
                if !range.is_empty() {
                    return Some(Edit::Delete {
                        range,
                        by: DeleteBy::Selection,
                    });
                }
                if dir == Dir::Back && at.head.offset == 0 {
                    return Some(Edit::BackspaceAtStart {
                        block: at.head.block,
                    });
                }
                let by = match unit {
                    Unit::Grapheme => DeleteBy::Char,
                    Unit::Word => DeleteBy::Word,
                };
                let range = motion::delete_range(doc, at.head, dir, unit)?;
                Some(Edit::Delete { range, by })
            },
            window,
            cx,
        );
    }

    fn newline(&mut self, _: &Newline, window: &mut Window, cx: &mut Context<Self>) {
        self.begin_input();
        self.apply(
            |doc, at| {
                Some(Edit::Break {
                    range: doc.range(at.anchor, at.head)?,
                })
            },
            window,
            cx,
        );
    }

    fn horizontal(&mut self, dir: Dir, unit: Unit, select: bool, cx: &mut Context<Self>) {
        let doc = self.document(cx);
        let head = match doc.range(self.selection.anchor, self.selection.head) {
            Some(range) if !select && !range.is_empty() && unit == Unit::Grapheme => match dir {
                Dir::Back => range.start(),
                Dir::Forward => range.end(),
            },
            _ => motion::horizontal(doc, self.selection.head, dir, unit),
        };
        self.move_head(head, select, Affinity::Downstream, cx);
    }

    fn vertical(&mut self, dir: Dir, select: bool, window: &mut Window, cx: &mut Context<Self>) {
        let frame = self.fresh_frame(window, cx);
        let Some(block) = frame.index_of(self.selection.head.block) else {
            return;
        };
        let at = Spot {
            block,
            offset: self.selection.head.offset,
        };
        let current = self.layout_of(&frame, block, window, cx);
        let goal = self.goal_x.unwrap_or_else(|| {
            let row = current.row_of(at.offset, self.affinity);
            current.x_for(row, at.offset) + current.style.inset
        });
        let affinity = self.affinity;
        let mut layout = |ix: usize| self.layout_of(&frame, ix, window, cx);
        let (spot, affinity) =
            motion::vertical(at, affinity, goal, dir, frame.blocks.len(), &mut layout);
        let head = Caret {
            block: frame.blocks[spot.block].id,
            offset: spot.offset,
        };
        self.move_head(head, select, affinity, cx);
        self.goal_x = Some(goal);
    }

    fn row_edge(&mut self, dir: Dir, select: bool, window: &mut Window, cx: &mut Context<Self>) {
        let frame = self.fresh_frame(window, cx);
        let Some(block) = frame.index_of(self.selection.head.block) else {
            return;
        };
        let layout = self.layout_of(&frame, block, window, cx);
        let (offset, affinity) =
            motion::row_edge(&layout, self.selection.head.offset, self.affinity, dir);
        let head = Caret {
            block: self.selection.head.block,
            offset,
        };
        self.move_head(head, select, affinity, cx);
    }

    fn document_edge(&mut self, dir: Dir, select: bool, cx: &mut Context<Self>) {
        let doc = self.document(cx);
        let head = match dir {
            Dir::Back => doc.start(),
            Dir::Forward => doc.end(),
        };
        self.move_head(head, select, Affinity::Downstream, cx);
    }

    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        let doc = self.document(cx);
        let (start, end) = (doc.start(), doc.end());
        self.move_head(end, false, Affinity::Downstream, cx);
        self.selection.anchor = start;
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        let Some(frame) = self.frame.clone() else {
            return;
        };
        if let Some(ix) = frame.checkbox_at(event.position - self.origin) {
            if event.click_count <= 1 {
                self.toggle_done(frame.blocks[ix].id, window, cx);
            }
            return;
        }
        let Some((spot, affinity)) = frame.hit(event.position - self.origin) else {
            return;
        };
        let at = Caret {
            block: frame.blocks[spot.block].id,
            offset: spot.offset,
        };
        let unit = match event.click_count {
            0 | 1 => DragUnit::Char,
            2 => DragUnit::Word,
            _ => DragUnit::Block,
        };
        if unit == DragUnit::Char && event.modifiers.shift {
            self.move_head(at, true, affinity, cx);
            self.drag = Some(Drag {
                unit,
                first: (self.selection.anchor, self.selection.anchor),
                position: event.position,
            });
            return;
        }
        let first = self.unit_at(at, unit, cx);
        self.move_head(first.1, false, affinity, cx);
        self.selection.anchor = first.0;
        self.drag = Some(Drag {
            unit,
            first,
            position: event.position,
        });
    }

    /// The start and end of the word or block around `at`.
    fn unit_at(&self, at: Caret, unit: DragUnit, cx: &App) -> (Caret, Caret) {
        let text = self.document(cx).block(at.block).map_or("", |b| b.text());
        let (start, end) = match unit {
            DragUnit::Char => (at.offset, at.offset),
            DragUnit::Word => motion::word_at(text, at.offset),
            DragUnit::Block => (0, text.len() as u32),
        };
        let caret = |offset| Caret {
            block: at.block,
            offset,
        };
        (caret(start), caret(end))
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some(drag) = &mut self.drag else {
            return;
        };
        if event.pressed_button != Some(MouseButton::Left) {
            self.drag = None;
            return;
        }
        drag.position = event.position;
        self.extend_drag(cx);
    }

    fn mouse_up(&mut self, cx: &mut Context<Self>) {
        if self.drag.take().is_some() {
            cx.notify();
        }
    }

    /// Extends the selection to the unit under the mouse, keeping the unit
    /// the drag started on.
    fn extend_drag(&mut self, cx: &mut Context<Self>) {
        let (Some(drag), Some(frame)) = (&self.drag, &self.frame) else {
            return;
        };
        let Some((spot, affinity)) = frame.hit(drag.position - self.origin) else {
            return;
        };
        let at = Caret {
            block: frame.blocks[spot.block].id,
            offset: spot.offset,
        };
        let (first, unit) = (drag.first, drag.unit);
        let (start, end) = self.unit_at(at, unit, cx);
        let doc = self.document(cx);
        let before = doc
            .range(first.0, start)
            .is_some_and(|range| range.start() == start && start != first.0);
        let (anchor, head) = if before {
            (first.1, start)
        } else {
            (first.0, end)
        };
        self.move_head(head, true, affinity, cx);
        self.selection.anchor = anchor;
    }

    /// How far to scroll this frame while a drag holds the mouse past the
    /// top or bottom of the viewport.
    fn drag_scroll(&self, viewport: Bounds<Pixels>) -> Pixels {
        let Some(drag) = &self.drag else {
            return px(0.);
        };
        let y = drag.position.y;
        if y < viewport.top() {
            (y - viewport.top()) * DRAG_SCROLL
        } else if y > viewport.bottom() {
            (y - viewport.bottom()) * DRAG_SCROLL
        } else {
            px(0.)
        }
    }

    fn scroll_wheel(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        self.scroll.offset -= event.delta.pixel_delta(WHEEL_LINE).y;
        cx.notify();
    }
}

impl Render for DocumentEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .size_full()
            .overflow_hidden()
            .cursor(CursorStyle::IBeam)
            .on_action(
                cx.listener(|e, _: &Left, _, cx| {
                    e.horizontal(Dir::Back, Unit::Grapheme, false, cx)
                }),
            )
            .on_action(cx.listener(|e, _: &Right, _, cx| {
                e.horizontal(Dir::Forward, Unit::Grapheme, false, cx)
            }))
            .on_action(
                cx.listener(|e, _: &WordLeft, _, cx| {
                    e.horizontal(Dir::Back, Unit::Word, false, cx)
                }),
            )
            .on_action(cx.listener(|e, _: &WordRight, _, cx| {
                e.horizontal(Dir::Forward, Unit::Word, false, cx)
            }))
            .on_action(cx.listener(|e, _: &SelectLeft, _, cx| {
                e.horizontal(Dir::Back, Unit::Grapheme, true, cx)
            }))
            .on_action(cx.listener(|e, _: &SelectRight, _, cx| {
                e.horizontal(Dir::Forward, Unit::Grapheme, true, cx)
            }))
            .on_action(cx.listener(|e, _: &SelectWordLeft, _, cx| {
                e.horizontal(Dir::Back, Unit::Word, true, cx)
            }))
            .on_action(cx.listener(|e, _: &SelectWordRight, _, cx| {
                e.horizontal(Dir::Forward, Unit::Word, true, cx)
            }))
            .on_action(cx.listener(|e, _: &Up, w, cx| e.vertical(Dir::Back, false, w, cx)))
            .on_action(cx.listener(|e, _: &Down, w, cx| e.vertical(Dir::Forward, false, w, cx)))
            .on_action(cx.listener(|e, _: &SelectUp, w, cx| e.vertical(Dir::Back, true, w, cx)))
            .on_action(
                cx.listener(|e, _: &SelectDown, w, cx| e.vertical(Dir::Forward, true, w, cx)),
            )
            .on_action(cx.listener(|e, _: &Home, w, cx| e.row_edge(Dir::Back, false, w, cx)))
            .on_action(cx.listener(|e, _: &End, w, cx| e.row_edge(Dir::Forward, false, w, cx)))
            .on_action(cx.listener(|e, _: &SelectHome, w, cx| e.row_edge(Dir::Back, true, w, cx)))
            .on_action(cx.listener(|e, _: &SelectEnd, w, cx| e.row_edge(Dir::Forward, true, w, cx)))
            .on_action(
                cx.listener(|e, _: &DocumentStart, _, cx| e.document_edge(Dir::Back, false, cx)),
            )
            .on_action(
                cx.listener(|e, _: &DocumentEnd, _, cx| e.document_edge(Dir::Forward, false, cx)),
            )
            .on_action(
                cx.listener(|e, _: &SelectDocumentStart, _, cx| {
                    e.document_edge(Dir::Back, true, cx)
                }),
            )
            .on_action(cx.listener(|e, _: &SelectDocumentEnd, _, cx| {
                e.document_edge(Dir::Forward, true, cx)
            }))
            .on_action(cx.listener(Self::select_all))
            .on_action(
                cx.listener(|e, _: &Backspace, w, cx| e.delete(Dir::Back, Unit::Grapheme, w, cx)),
            )
            .on_action(
                cx.listener(|e, _: &Delete, w, cx| e.delete(Dir::Forward, Unit::Grapheme, w, cx)),
            )
            .on_action(
                cx.listener(|e, _: &DeleteWordBack, w, cx| e.delete(Dir::Back, Unit::Word, w, cx)),
            )
            .on_action(cx.listener(|e, _: &DeleteWordForward, w, cx| {
                e.delete(Dir::Forward, Unit::Word, w, cx)
            }))
            .on_action(cx.listener(Self::newline))
            .on_action(cx.listener(|e, _: &ToggleDone, w, cx| {
                let block = e.selection.head.block;
                e.toggle_done(block, w, cx)
            }))
            .on_action(cx.listener(|e, _: &Bold, w, cx| e.toggle_mark(Mark::Bold, w, cx)))
            .on_action(cx.listener(|e, _: &Italic, w, cx| e.toggle_mark(Mark::Italic, w, cx)))
            .on_action(cx.listener(|e, _: &InlineCode, w, cx| e.toggle_mark(Mark::Code, w, cx)))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(|e, _: &Undo, w, cx| e.history(false, w, cx)))
            .on_action(cx.listener(|e, _: &Redo, w, cx| e.history(true, w, cx)))
            .child(DocumentElement {
                editor: cx.entity(),
            })
    }
}

impl Focusable for DocumentEditor {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}
