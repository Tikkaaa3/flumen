//! What the pointer does on a canvas in text mode: one state machine, as
//! `Gesture` is in draw mode. A click on empty canvas waits for typing
//! to start a box there, a click in a box's text edits it, a drag on empty
//! canvas picks the boxes it covers, the grip or a selection drags them,
//! and the handle on a box's right edge drags its width. Leaving a box
//! whose text is empty removes it. In draw mode the ink tools take the
//! left button, and the lasso's pick is held here, as a marquee's is.

use std::collections::BTreeSet;
use std::rc::Rc;

use flumen_model::{
    BlockKind, BoxId, BoxPlacement, BoxSide, ConnectionId, Document, Edit, InkAnchor, InsertBy,
    LayerItem, MarkSet, ObjectIds, Point as Caret, Rev, Selected, Selection, ShapeId, Stroke,
    StrokeId, StrokeOrigin, StrokePlacement, TextBox,
};
use gpui::{
    App, Context, CursorStyle, KeyDownEvent, KeyUpEvent, Keystroke, MouseButton, MouseDownEvent,
    MouseMoveEvent, Pixels, Point, Window,
};

use super::ink::{OnScreen, Strokes};
use super::layer_menu::MenuKind;
use super::layout::BlockStyle;
use super::motion::Dir;
use super::picks::{Hit, Xform};
use super::shape_link::{self, Node};
use super::surface::{
    BoxPart, CanvasMarks, Drawable, Frame, Handle, InkOn, InkOrigin, PagePoint, PageRect, Shown,
};
use super::{DocumentEditor, ink};

/// How far a press must move, in window pixels, before it drags.
const DRAG_THRESHOLD: f32 = 4.;
/// How far an arrow key moves the pick, in canvas units, and with `Shift`.
const NUDGE: f32 = 10.;
const NUDGE_FAR: f32 = 50.;

#[derive(Clone, PartialEq, Debug)]
pub enum Pointer {
    Idle,
    /// The left button went down on empty canvas and hasn't moved 4 px.
    /// Released there, it is a click and waits as `Pending`. Moved
    /// further, it is a `Marquee`.
    Pressed {
        at: PagePoint,
        down: Point<Pixels>,
    },
    /// A click on empty canvas, with no caret. Typing, a paste, or a
    /// composition starts a box at `at`.
    Pending {
        at: PagePoint,
    },
    /// The caret is in this box.
    Editing {
        textbox: BoxId,
    },
    /// A rectangle dragged from `from` to `to` picks every box wholly
    /// inside it when the button goes up.
    Marquee {
        from: PagePoint,
        to: PagePoint,
    },
    Selected {
        picked: Picked,
    },
    /// The pick follows the pointer from `from` to `to`, once the pointer
    /// has moved 4 px from where it went `down`.
    Moving {
        picked: Picked,
        from: PagePoint,
        to: PagePoint,
        down: Point<Pixels>,
        moved: bool,
        /// The pick to hold once the move ends, when the move carries more
        /// than the pick: what lies inside a dragged frame.
        keep: Option<Picked>,
        /// A press on a box's text: released without moving, it is a click
        /// there, which `release_click` takes.
        click: Option<Click>,
    },
    /// A box's handle follows the pointer: a text box's left or right edge,
    /// a text box's corner, which sets its least height too, or an image
    /// box's corner, whose height follows its width. `width` is what the box
    /// shows and wraps at, `start` its width when the press at `from` took
    /// the handle. `aspect` is an image's height over its width, which a top
    /// corner moves the origin by.
    Resizing {
        textbox: BoxId,
        handle: Handle,
        from: f32,
        start: f32,
        width: f32,
        aspect: f32,
        /// A text box corner's heights: `Tall`'s start, as the box showed then.
        tall: Tall,
        then: Rest,
    },
    /// A connection is picked.
    Line {
        id: ConnectionId,
    },
    /// A handle of box or shape `from` is being dragged to `to`, over the
    /// box or shape and side a drop there would connect to.
    Connecting {
        from: Node,
        side: BoxSide,
        to: PagePoint,
        over: Option<(Node, BoxSide)>,
    },
    /// `Ctrl+L` is making a connection from `from`: `Tab` aims at a box and
    /// `Enter` joins them.
    Aiming {
        from: BoxId,
        target: Option<BoxId>,
    },
    /// `Space` is held with no caret, or the middle button is down, so a
    /// drag pans. `drag` is where the pointer was last while the button
    /// that pans is down.
    Panning {
        by: PanBy,
        drag: Option<Point<Pixels>>,
        then: Rest,
    },
}

/// How tall a text box's corner drag makes it: the box `start` tall when
/// the press at y `from` took the corner, `height` tall now, and never below
/// its `text`'s own height. An edge or an image's corner keeps it as it is.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Tall {
    pub from: f32,
    pub start: f32,
    pub height: f32,
    pub text: f32,
}

impl Tall {
    /// How far the box's top moves when a top corner drags it to `height`:
    /// what the height lost, so its bottom stays put.
    fn rise(self) -> f32 {
        self.start - self.height
    }

    /// The least height a release keeps: the height dragged to, or none when
    /// it is no taller than the text, which then sets it alone.
    pub fn least(self) -> Option<f32> {
        (self.height > self.text + 0.5).then_some(self.height)
    }
}

/// A press on a box's text that may be a click: `writes` when the click
/// puts the caret where it went down, as on a PDF or in the box being
/// written in; otherwise a click picks the box.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Click {
    pub textbox: BoxId,
    pub writes: bool,
}

/// What the pointer goes back to when a resize or a pan ends: the caret's
/// box, or the pick, kept while the gesture ran.
#[derive(Clone, PartialEq, Debug)]
pub enum Rest {
    Idle,
    Editing(BoxId),
    Selected(Picked),
    Line(ConnectionId),
}

impl From<Rest> for Pointer {
    fn from(rest: Rest) -> Pointer {
        match rest {
            Rest::Idle => Pointer::Idle,
            Rest::Editing(textbox) => Pointer::Editing { textbox },
            Rest::Selected(picked) => Pointer::Selected { picked },
            Rest::Line(id) => Pointer::Line { id },
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum PanBy {
    /// The left button drags while `Space` is held.
    Space,
    Middle,
    /// The left button drags while the toolbar's hand is the tool.
    Hand,
}

impl PanBy {
    fn button(self) -> MouseButton {
        match self {
            PanBy::Space | PanBy::Hand => MouseButton::Left,
            PanBy::Middle => MouseButton::Middle,
        }
    }
}

/// Boxes, strokes, shapes, and lines picked together, never none: by a
/// marquee, the lasso, a click, a grip, or a second `Ctrl+A`.
#[derive(Clone, PartialEq, Debug)]
pub struct Picked {
    boxes: BTreeSet<BoxId>,
    strokes: BTreeSet<StrokeId>,
    shapes: BTreeSet<ShapeId>,
    lines: BTreeSet<ConnectionId>,
}

impl Picked {
    #[cfg(test)]
    pub fn new(boxes: BTreeSet<BoxId>, strokes: BTreeSet<StrokeId>) -> Option<Picked> {
        Picked::with(boxes, strokes, BTreeSet::new(), BTreeSet::new())
    }

    pub fn with(
        boxes: BTreeSet<BoxId>,
        strokes: BTreeSet<StrokeId>,
        shapes: BTreeSet<ShapeId>,
        lines: BTreeSet<ConnectionId>,
    ) -> Option<Picked> {
        let empty = boxes.is_empty() && strokes.is_empty() && shapes.is_empty() && lines.is_empty();
        (!empty).then_some(Picked {
            boxes,
            strokes,
            shapes,
            lines,
        })
    }

    pub(super) fn single(textbox: BoxId) -> Picked {
        Picked {
            boxes: BTreeSet::from([textbox]),
            strokes: BTreeSet::new(),
            shapes: BTreeSet::new(),
            lines: BTreeSet::new(),
        }
    }

    /// A pick of lines alone.
    pub fn of_lines(lines: impl IntoIterator<Item = ConnectionId>) -> Option<Picked> {
        Picked::with(
            BTreeSet::new(),
            BTreeSet::new(),
            BTreeSet::new(),
            lines.into_iter().collect(),
        )
    }

    /// What the lasso holds on a note page.
    pub fn of_ink(picked: &ink::Picked) -> Option<Picked> {
        Picked::with(
            BTreeSet::new(),
            picked.ids().iter().copied().collect(),
            picked.shapes().iter().copied().collect(),
            picked.lines().iter().copied().collect(),
        )
    }

    /// The same pick as the lasso keeps it on a note page.
    pub fn as_ink(&self) -> Option<ink::Picked> {
        ink::Picked::of(
            self.strokes.iter().copied().collect(),
            self.shapes.iter().copied().collect(),
            self.lines.iter().copied().collect(),
        )
    }

    /// The pick an object selection names, as undo and redo return one.
    pub fn of(selected: &Selected) -> Option<Picked> {
        match selected {
            Selected::Objects {
                boxes,
                strokes,
                shapes,
                lines,
            } => Picked::with(
                boxes.clone(),
                strokes.clone(),
                shapes.clone(),
                lines.clone(),
            ),
            Selected::Nothing | Selected::Text(_) | Selected::Connection(_) => None,
        }
    }

    pub fn selected(&self) -> Selected {
        Selected::Objects {
            boxes: self.boxes.clone(),
            strokes: self.strokes.clone(),
            shapes: self.shapes.clone(),
            lines: self.lines.clone(),
        }
    }

    pub fn boxes(&self) -> &BTreeSet<BoxId> {
        &self.boxes
    }

    pub fn strokes(&self) -> &BTreeSet<StrokeId> {
        &self.strokes
    }

    pub fn shapes(&self) -> &BTreeSet<ShapeId> {
        &self.shapes
    }

    pub fn lines(&self) -> &BTreeSet<ConnectionId> {
        &self.lines
    }

    /// Whether it holds a shape or a line, which only the drawing tools make.
    pub fn has_drawn(&self) -> bool {
        !self.shapes.is_empty() || !self.lines.is_empty()
    }

    /// Whether it holds boxes and nothing else.
    pub fn only_boxes(&self) -> bool {
        self.strokes.is_empty() && !self.has_drawn()
    }

    pub fn count(&self) -> usize {
        self.boxes.len() + self.strokes.len() + self.shapes.len() + self.lines.len()
    }

    /// The line it is, when it is one line and nothing else.
    pub fn lone_line(&self) -> Option<ConnectionId> {
        let [id] = self.lines.iter().copied().collect::<Vec<_>>()[..] else {
            return None;
        };
        (self.count() == 1).then_some(id)
    }

    /// The same pick without what is locked, or `None` when all of it is.
    pub fn unlocked(self, doc: &Document) -> Option<Picked> {
        Picked::with(
            self.boxes
                .into_iter()
                .filter(|id| !doc.textbox(*id).is_some_and(TextBox::locked))
                .collect(),
            self.strokes
                .into_iter()
                .filter(|id| !doc.stroke(*id).is_some_and(|stroke| stroke.locked()))
                .collect(),
            self.shapes
                .into_iter()
                .filter(|id| !doc.shape(*id).is_some_and(|shape| shape.locked()))
                .collect(),
            self.lines
                .into_iter()
                .filter(|id| !doc.connection(*id).is_some_and(|line| line.locked()))
                .collect(),
        )
    }

    /// Everything in this pick and in `other`.
    pub fn union(mut self, other: Picked) -> Picked {
        self.boxes.extend(other.boxes);
        self.strokes.extend(other.strokes);
        self.shapes.extend(other.shapes);
        self.lines.extend(other.lines);
        self
    }

    /// The ids an edit of what is picked takes.
    pub fn ids(&self) -> ObjectIds {
        ObjectIds {
            boxes: self.boxes.iter().copied().collect(),
            strokes: self.strokes.iter().copied().collect(),
            shapes: self.shapes.iter().copied().collect(),
            lines: self.lines.iter().copied().collect(),
        }
    }

    /// The pointer that holds this pick on a note space: one line is picked
    /// as a line, with its floating bar.
    pub fn rest_pointer(&self) -> Pointer {
        match self.lone_line() {
            Some(id) => Pointer::Line { id },
            None => Pointer::Selected {
                picked: self.clone(),
            },
        }
    }
}

/// What a pick's strokes cover in one frame: the box around those that
/// ride a picked box, which the frame already shows moved, and the box
/// around the rest.
pub struct PickInk {
    frame: Rc<Frame>,
    rev: Rev,
    picked: Picked,
    riding: Option<PageRect>,
    loose: Option<PageRect>,
}

/// What a left press on a canvas lands on.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Under {
    Handle(BoxId, Handle),
    /// A handle a connection starts from.
    Connector(BoxId, BoxSide),
    Grip(BoxId),
    /// One of a shape's connection handles.
    ShapeConnector(ShapeId, BoxSide),
    /// Inside the box around the selection.
    Picked,
    Text(BoxId),
    /// A connection, on bare canvas.
    Line(ConnectionId),
    /// A shape's outline or filled inside, or a stroke.
    Drawn(Hit),
    Empty,
}

impl Under {
    fn textbox(self) -> Option<BoxId> {
        match self {
            Under::Handle(id, _) | Under::Connector(id, _) | Under::Grip(id) | Under::Text(id) => {
                Some(id)
            }
            Under::Picked
            | Under::Line(_)
            | Under::Drawn(_)
            | Under::ShapeConnector(..)
            | Under::Empty => None,
        }
    }
}

impl Pointer {
    pub fn name(&self) -> &'static str {
        match self {
            Pointer::Idle => "idle",
            Pointer::Pressed { .. } => "pressed",
            Pointer::Pending { .. } => "pending",
            Pointer::Editing { .. } => "editing",
            Pointer::Marquee { .. } => "marquee",
            Pointer::Selected { .. } => "selected",
            Pointer::Moving { .. } => "moving",
            Pointer::Resizing { .. } => "resizing",
            Pointer::Line { .. } => "line",
            Pointer::Connecting { .. } => "connecting",
            Pointer::Aiming { .. } => "aiming",
            Pointer::Panning { .. } => "panning",
        }
    }

    /// Where the pointer goes when what it does now is cancelled: back to
    /// the caret's box or the pick it kept, else `Idle`.
    pub fn rest(&self) -> Rest {
        match self {
            Pointer::Editing { textbox } => Rest::Editing(*textbox),
            Pointer::Selected { picked } => Rest::Selected(picked.clone()),
            Pointer::Moving { picked, keep, .. } => {
                Rest::Selected(keep.clone().unwrap_or_else(|| picked.clone()))
            }
            Pointer::Resizing { then, .. } | Pointer::Panning { then, .. } => then.clone(),
            Pointer::Line { id } => Rest::Line(*id),
            Pointer::Aiming { from, .. } => Rest::Selected(Picked::single(*from)),
            Pointer::Idle
            | Pointer::Pressed { .. }
            | Pointer::Pending { .. }
            | Pointer::Connecting { .. }
            | Pointer::Marquee { .. } => Rest::Idle,
        }
    }

    /// The pick, while there is one.
    pub fn picked(&self) -> Option<&Picked> {
        match self {
            Pointer::Selected { picked } | Pointer::Moving { picked, .. } => Some(picked),
            _ => None,
        }
    }

    /// What a move or a resize in progress changes about where boxes show.
    pub fn reshape(&self) -> Reshape {
        match self {
            Pointer::Moving {
                picked, from, to, ..
            } if !picked.boxes.is_empty() => Reshape::Moved {
                boxes: picked.boxes.clone(),
                by: to.from(*from),
            },
            Pointer::Resizing {
                textbox,
                handle,
                start,
                width,
                aspect,
                tall,
                ..
            } => Reshape::Resized {
                textbox: *textbox,
                width: *width,
                height: matches!(handle, Handle::Size { .. }).then_some(tall.height),
                shift: resize_shift(*handle, *start, *width, *aspect, tall.rise()),
            },
            _ => Reshape::Still,
        }
    }
}

/// Where a gesture in progress shows boxes, apart from where they are
/// stored, which a frame is placed for.
#[derive(Clone, PartialEq, Debug)]
pub enum Reshape {
    Still,
    /// A move carries these boxes by `by`.
    Moved {
        boxes: BTreeSet<BoxId>,
        by: [f32; 2],
    },
    /// A resize has dragged this box to `width`, a corner of its text to
    /// `height`, and its origin by `shift` when the left edge or a top corner
    /// moved.
    Resized {
        textbox: BoxId,
        width: f32,
        height: Option<f32>,
        shift: [f32; 2],
    },
}

/// How far a resize from `start` to `width` moves a box's origin: the left
/// edge moves by what the width gained or lost, an image's top edge by what
/// its height did, and a text box's top corner by `rise`, what its height
/// lost, so the opposite side stays put.
pub fn resize_shift(handle: Handle, start: f32, width: f32, aspect: f32, rise: f32) -> [f32; 2] {
    let dx = if handle.left() { start - width } else { 0. };
    let dy = match handle {
        Handle::Corner { top: true, .. } => (start - width) * aspect,
        Handle::Size { top: true, .. } => rise,
        _ => 0.,
    };
    [dx, dy]
}

/// How far what a person sees of a box reaches past its text on the left
/// and the right: `[l, r]` are the edges of its `touch` rectangle, a card's
/// frame or a plain box's text, as the frame shows it `was` wide with its
/// origin at `x` plus `shown_dx`. A resize snaps and shows its guide by
/// that edge, so a card lines up by its frame, as a move does.
pub fn touch_pads([l, _, r, _]: [f32; 4], x: f32, shown_dx: f32, was: f32) -> (f32, f32) {
    (x + shown_dx - l, r - (x + shown_dx + was))
}

/// Where the moving edge of a resize to `width` sits, by what a person sees
/// of the box: past the text by `pads`, with the right edge of the text at
/// `right` for a left handle and its origin at `x` for a right one.
pub fn resize_edge(left: bool, x: f32, right: f32, width: f32, (pad_l, pad_r): (f32, f32)) -> f32 {
    match left {
        true => right - width - pad_l,
        false => x + width + pad_r,
    }
}

impl Reshape {
    /// Where a frame shows a box: carried along by a move in progress, or
    /// at the width a resize in progress has dragged it to.
    pub fn shown(&self, textbox: &TextBox) -> Shown {
        let mut shown = Shown::from(textbox);
        match self {
            Reshape::Moved {
                boxes,
                by: [dx, dy],
            } if boxes.contains(&shown.id) => {
                shown.origin = [shown.origin[0] + dx, shown.origin[1] + dy];
            }
            Reshape::Resized {
                textbox,
                width,
                height,
                shift: [dx, dy],
            } if *textbox == shown.id => {
                shown.width = *width;
                if let Some(height) = height {
                    shown.min_height = Some(*height);
                }
                shown.origin = [shown.origin[0] + dx, shown.origin[1] + dy];
            }
            _ => {}
        }
        shown
    }
}

/// Whether the pointer has moved far enough from where it went down to
/// drag.
fn far(down: Point<Pixels>, at: Point<Pixels>) -> bool {
    let d = at - down;
    f32::from(d.x).hypot(f32::from(d.y)) >= DRAG_THRESHOLD
}

impl DocumentEditor {
    fn pointer(&self) -> Option<&Pointer> {
        self.canvas.as_ref().map(|canvas| &canvas.pointer)
    }

    pub(super) fn set_pointer(&mut self, pointer: Pointer) {
        let dragging = matches!(pointer, Pointer::Moving { .. } | Pointer::Resizing { .. });
        if let Some(canvas) = &mut self.canvas {
            canvas.pointer = pointer;
        }
        if !dragging && self.pick_drag.is_none() {
            self.end_snap();
        }
    }

    /// What edits and history see as selected on a canvas: the pick, else
    /// the caret, else nothing.
    pub(super) fn canvas_selected(&self) -> Selected {
        match self.pointer().map(Pointer::rest) {
            Some(Rest::Selected(picked)) => picked.selected(),
            Some(Rest::Line(id)) => Selected::Connection(id),
            _ => self.selection.map_or(Selected::Nothing, Selected::Text),
        }
    }

    /// Sets the caret and the pointer from what an edit, an undo, or a
    /// redo left selected. A pan in progress keeps panning and goes back
    /// to it afterwards.
    pub(super) fn land_canvas(&mut self, selected: Selected, cx: &Context<Self>) {
        let doc = self.document(cx);
        let (selection, rest) = match &selected {
            Selected::Text(selection) => {
                let textbox = doc.block(selection.head.block).and_then(|b| b.textbox());
                match textbox {
                    Some(textbox) => (Some(*selection), Rest::Editing(textbox)),
                    None => (None, Rest::Idle),
                }
            }
            Selected::Objects { .. } => (
                None,
                Picked::of(&selected).map_or(Rest::Idle, Rest::Selected),
            ),
            Selected::Connection(id) => (None, Rest::Line(*id)),
            Selected::Nothing => (None, Rest::Idle),
        };
        self.selection = selection;
        match self.canvas.as_mut().map(|canvas| &mut canvas.pointer) {
            Some(Pointer::Panning { then, .. }) => *then = rest,
            Some(pointer) => *pointer = rest.into(),
            None => {}
        }
    }

    /// Whether a click waits for typing to start a box.
    pub(super) fn pending(&self) -> Option<PagePoint> {
        match self.pointer() {
            Some(Pointer::Pending { at }) => Some(*at),
            _ => None,
        }
    }

    /// Where a pending click's box will put its first row: centred on the
    /// click, so the text appears where you clicked.
    pub(super) fn pending_row(&self) -> Option<PageRect> {
        let at = self.pending()?;
        let height = f32::from(BlockStyle::of(self.pending_kind).line_height);
        PageRect::around([at.offset([0., -height / 2.]), at.offset([1., height / 2.])])
    }

    /// Starts a box at a pending click with its first text: typed, pasted,
    /// or the start of a composition. One undo step, which typing that
    /// follows joins. False when no click is pending or the text is empty
    /// once cleaned.
    pub(super) fn start_box(
        &mut self,
        text: &str,
        by: InsertBy,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(row) = self.pending_row() else {
            return false;
        };
        let kind = self.pending_kind;
        let marks = if kind.is_code() {
            MarkSet::EMPTY
        } else {
            self.typing_marks.unwrap_or(MarkSet::EMPTY)
        };
        let label = self
            .pending_label
            .take()
            .filter(|(_, at)| self.pending() == Some(*at))
            .map(|(shape, _)| shape);
        let edit = match label {
            Some(shape) => Edit::AddLabel {
                shape,
                text: text.into(),
                marks,
                by,
            },
            None => Edit::AddBox {
                origin: row.origin().coords(),
                text: text.into(),
                kind,
                marks,
                by,
            },
        };
        let committed = self.commit(Selected::Nothing, edit, window, cx);
        if committed {
            self.pending_kind = flumen_model::BlockKind::Paragraph;
            if label.is_none()
                && let Some(&Pointer::Editing { textbox }) = self.pointer()
            {
                self.style_new_box(textbox, cx);
                if super::fit::fits_kind(kind) && !self.pdf {
                    // The design's width is the box's painted frame, its
                    // padding inside it.
                    let [pad, _] = flumen_model::box_pad(
                        self.next_frame(),
                        flumen_model::BoxHolds::Text,
                        false,
                    );
                    let width =
                        super::fit::starting_width(f32::from(self.view.viewport().size.width))
                            - pad * 2.;
                    let (space, now) = (self.space, crate::clock::Clock::now(cx));
                    self.library.update(cx, |library, _| {
                        library.start_fixed_box(space, textbox, width, now)
                    });
                    self.fitted = None;
                    cx.notify();
                } else {
                    self.fit_box(textbox, window, cx);
                }
            }
        }
        committed
    }

    /// What a press at `at` lands on: a box's handle or grip, the box
    /// around the selection, what is drawn, a box's text, or empty canvas.
    /// A box and what is drawn take the press by the one paint order, the
    /// topmost first, except that a picked or written-in box keeps its own
    /// handle and grip, which paint over everything.
    /// `locked` also finds what is locked, which only a right press reaches:
    /// for a left press or a hover a locked object isn't there, and what is
    /// under it is found instead.
    fn under(
        &mut self,
        frame: &Frame,
        at: PagePoint,
        pressed: bool,
        locked: bool,
        cx: &App,
    ) -> Under {
        let doc = self.document(cx);
        // A text box on a PDF keeps no least height, so its corner takes its
        // edge.
        let pdf = self.pdf;
        let sized = move |handle: Handle| match pdf {
            true => handle.widthwise(),
            false => handle,
        };
        // A picked box's handles come before its connection handles, which
        // sit just past them.
        let held_handle = frame.part_at(at, &self.view).and_then(|(ix, part)| {
            let id = frame.boxes()[ix].id;
            let picked = matches!(self.pointer(), Some(Pointer::Selected { picked }) if lone_box(picked) == Some(id));
            match part {
                BoxPart::Handle(handle) if picked && !doc.textbox(id).is_some_and(TextBox::locked) => {
                    Some(Under::Handle(id, sized(handle)))
                }
                _ => None,
            }
        });
        if let Some(handle) = held_handle {
            return handle;
        }
        if let Some((id, side)) = frame.connector_at(at, &self.view, &self.connectable()) {
            return Under::Connector(id, side);
        }
        if let Some((id, side)) = self.shape_handle_at(frame, at, cx) {
            return Under::ShapeConnector(id, side);
        }
        let part = frame
            .part_at(at, &self.view)
            .map(|(ix, part)| (frame.boxes()[ix].id, frame.boxes()[ix].seq, part))
            .filter(|(id, ..)| locked || !doc.textbox(*id).is_some_and(TextBox::locked));
        // A picked box shows its handles only when it is picked alone, so
        // only then do they take a press; in a bigger pick it moves.
        let held = |id: BoxId| match self.pointer() {
            Some(Pointer::Selected { picked }) => lone_box(picked) == Some(id),
            Some(Pointer::Editing { textbox }) => *textbox == id,
            _ => false,
        };
        match part {
            Some((id, _, BoxPart::Handle(handle))) if held(id) => {
                return Under::Handle(id, sized(handle));
            }
            Some((id, _, BoxPart::Grip)) if held(id) => return Under::Grip(id),
            _ => {}
        }
        if self.in_pick(frame, at, cx) {
            return Under::Picked;
        }
        let drawn = self
            .top_drawn_at(frame, at, pressed, locked, cx)
            .filter(|(seq, _)| part.is_none_or(|(_, box_seq, _)| *seq > box_seq));
        match drawn {
            Some((_, Hit::Line(id))) => return Under::Line(id),
            Some((_, hit)) => return Under::Drawn(hit),
            None => {}
        }
        match part {
            // A box that isn't held shows no handles: its edge is its text,
            // and an image's corner is its grip.
            Some((id, _, BoxPart::Handle(Handle::Corner { .. }) | BoxPart::Grip)) => {
                Under::Grip(id)
            }
            Some((
                id,
                _,
                BoxPart::Handle(Handle::Edge { .. } | Handle::Size { .. }) | BoxPart::Text,
            )) => Under::Text(id),
            None => match self.line_at(frame, at, locked, cx) {
                Some(line) => Under::Line(line),
                None => self
                    .frame_at(frame, at, cx)
                    .filter(|(id, _)| {
                        locked || !self.document(cx).shape(*id).is_some_and(|s| s.locked())
                    })
                    .map_or(Under::Empty, |(id, _)| Under::Drawn(Hit::Shape(id))),
            },
        }
    }

    /// A right press on a canvas picks what it lands on, keeping the pick
    /// when it lands on that, and opens the layer menu at the pointer. On
    /// empty canvas, or in the middle of a gesture, it opens nothing.
    pub(super) fn canvas_right_press(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.layer_menu = None;
        cx.notify();
        let menu = |kind| super::layer_menu::EditorMenu {
            at: event.position,
            kind,
        };
        if self.draw.is_some() {
            // In draw mode the lasso's pick is the one to stack.
            if self.pick_now().is_some() {
                self.layer_menu = Some(menu(MenuKind::Items));
            }
            return;
        }
        let Some(pointer) = self.pointer().cloned() else {
            return;
        };
        let resting = matches!(
            pointer,
            Pointer::Idle
                | Pointer::Pending { .. }
                | Pointer::Editing { .. }
                | Pointer::Selected { .. }
                | Pointer::Line { .. }
        );
        if !resting {
            return;
        }
        self.close_label(true, window, cx);
        let frame = self.fresh_frame(window, cx);
        let at = self.view.to_page(event.position);
        let under = self.under(&frame, at, true, true, cx);
        // A press inside the box being typed in keeps its caret or
        // selection, and offers what acts on text.
        if let (Pointer::Editing { textbox }, Under::Text(id)) = (&pointer, &under)
            && textbox == id
            && self.selection.is_some()
        {
            if let Some((spot, affinity)) = frame.hit(at) {
                let caret = Caret {
                    block: frame.id(spot.block),
                    offset: spot.offset,
                };
                if !self.selection_holds(caret, cx) {
                    self.move_head(caret, false, affinity, cx);
                }
            }
            self.layer_menu = Some(menu(MenuKind::Text));
            return;
        }
        let one_box = |editor: &Self, id: BoxId, cx: &App| match editor.pick_now() {
            Some(picked) if picked.boxes.contains(&id) => picked,
            _ => editor.with_groups(Picked::single(id), cx),
        };
        // A locked object isn't picked: its menu unlocks it.
        if let Some(item) = self.locked_item(under, cx) {
            self.leave(&Selected::Nothing, window, cx);
            self.set_pointer(Pointer::Idle);
            self.layer_menu = Some(menu(MenuKind::Locked(item)));
            return;
        }
        let picked = match under {
            Under::Picked => self.pick_now(),
            Under::Drawn(hit) => self.pick_of_hit(hit, cx),
            Under::Line(id) => self.pick_of_hit(Hit::Line(id), cx),
            Under::ShapeConnector(id, _) => self.pick_of_hit(Hit::Shape(id), cx),
            Under::Handle(id, _) | Under::Grip(id) | Under::Text(id) | Under::Connector(id, _) => {
                Some(one_box(self, id, cx))
            }
            Under::Empty => None,
        };
        let Some(picked) = picked else {
            // Empty canvas: a paste from the menu lands where it opened.
            self.leave(&Selected::Nothing, window, cx);
            self.selection = None;
            self.set_pointer(Pointer::Pending { at });
            self.layer_menu = Some(menu(MenuKind::Paste));
            return;
        };
        self.leave(&picked.selected(), window, cx);
        self.set_pointer(picked.rest_pointer());
        let kind = match self.picked_image_block(cx) {
            Some(block) => MenuKind::Image(block),
            None => MenuKind::Items,
        };
        self.layer_menu = Some(menu(kind));
    }

    /// The boxes showing the handles a connection starts from: the one
    /// near the pointer and a lone pick.
    fn connectable(&self) -> Vec<BoxId> {
        let Some(canvas) = &self.canvas else {
            return vec![];
        };
        let held = match &canvas.pointer {
            Pointer::Selected { picked } => super::connect::lone(picked),
            Pointer::Idle
            | Pointer::Pending { .. }
            | Pointer::Editing { .. }
            | Pointer::Line { .. } => None,
            _ => return vec![],
        };
        held.into_iter().chain(canvas.near).collect()
    }

    /// The locked object a right press landed on, which its menu unlocks.
    fn locked_item(&self, under: Under, cx: &App) -> Option<LayerItem> {
        let doc = self.document(cx);
        let item = match under {
            Under::Handle(id, _) | Under::Grip(id) | Under::Text(id) | Under::Connector(id, _) => {
                LayerItem::Box(id)
            }
            Under::Drawn(Hit::Shape(id)) | Under::ShapeConnector(id, _) => LayerItem::Shape(id),
            Under::Drawn(Hit::Stroke(id)) => LayerItem::Stroke(id),
            Under::Drawn(Hit::Line(id)) | Under::Line(id) => LayerItem::Line(id),
            Under::Picked | Under::Empty => return None,
        };
        let locked = match item {
            LayerItem::Box(id) => doc.textbox(id).is_some_and(TextBox::locked),
            LayerItem::Stroke(id) => doc.stroke(id).is_some_and(|s| s.locked()),
            LayerItem::Shape(id) => doc.shape(id).is_some_and(|s| s.locked()),
            LayerItem::Line(id) => doc.connection(id).is_some_and(|l| l.locked()),
        };
        locked.then_some(item)
    }

    /// Whether `at` is inside the box around the pick, if there is one.
    /// A pick that holds a frame takes a press only on what it holds, so a
    /// click inside a picked frame reaches what lies in it.
    fn in_pick(&self, frame: &Frame, at: PagePoint, cx: &App) -> bool {
        let doc = self.document(cx);
        self.pointer()
            .and_then(Pointer::picked)
            .filter(|picked| {
                !picked
                    .shapes()
                    .iter()
                    .any(|id| doc.shape(*id).is_some_and(|shape| shape.kind().is_frame()))
            })
            .and_then(|picked| self.pick_bounds(frame, picked, [0., 0.], cx))
            .is_some_and(|group| group.contains(at))
    }

    /// `picked` with what lies wholly inside each frame it holds, which a
    /// drag of the frame carries, and the pick to hold once the drag ends:
    /// `picked` itself, when the drag carries more.
    fn carry_frames(&mut self, picked: Picked, cx: &App) -> (Picked, Option<Picked>) {
        let Some(frame) = self.frame.clone() else {
            return (picked, None);
        };
        let Some(doc) = self.library.read(cx).shown(self.space) else {
            return (picked, None);
        };
        let rects: Vec<PageRect> = picked
            .shapes()
            .iter()
            .filter_map(|id| doc.shape(*id).filter(|shape| shape.kind().is_frame()))
            .filter_map(|shape| {
                let [l, t, r, b] = super::picks::placed_shape(&frame, shape)?.bounds();
                PageRect::around([PagePoint::new(l, t), PagePoint::new(r, b)])
            })
            .collect();
        if rects.is_empty() {
            return (picked, None);
        }
        let mut carried = picked.clone();
        for rect in rects {
            let boxes = frame
                .boxes()
                .iter()
                .filter(|column| rect.holds(column.touch()))
                .map(|column| column.id)
                .collect();
            let strokes = OnScreen::new(doc, &frame, &self.view, &mut self.inks)
                .held_by(rect)
                .into_iter()
                .collect();
            let (shapes, lines) = self.drawn_in(&frame, rect, cx);
            // What is locked stays where it is.
            let inside = Picked::with(boxes, strokes, shapes, lines).and_then(|p| p.unlocked(doc));
            if let Some(inside) = inside {
                carried = carried.union(inside);
            }
        }
        match carried == picked {
            true => (picked, None),
            false => (carried, Some(picked)),
        }
    }

    /// A double click on what is drawn: on a frame's title it opens the
    /// title's field, and inside a shape it writes the shape's label. A box
    /// over the shape, other than its label, takes the click instead. False
    /// when it lands on neither.
    fn press_twice(
        &mut self,
        frame: &Frame,
        at: PagePoint,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.draw.is_some() {
            return false;
        }
        if let Some((id, true)) = self.frame_at(frame, at, cx) {
            self.open_frame_title(id, window, cx);
            return true;
        }
        let Some((seq, id)) = self.shape_inside(frame, at, cx) else {
            return false;
        };
        let label = flumen_model::shape_label(self.document(cx), id);
        let over = frame
            .part_at(at, &self.view)
            .map(|(ix, _)| &frame.boxes()[ix])
            .filter(|column| column.seq > seq && Some(column.id) != label);
        if over.is_some() {
            return false;
        }
        self.write_label(frame, id, window, cx);
        true
    }

    /// Puts the caret at the end of shape `id`'s label, or, when it has
    /// none, waits for typing to start one in the middle of the shape, as a
    /// click on empty canvas waits to start a box.
    fn write_label(
        &mut self,
        frame: &Frame,
        id: ShapeId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let doc = self.document(cx);
        if let Some(label) = flumen_model::shape_label(doc, id) {
            let Some(last) = doc
                .box_blocks(label)
                .and_then(|blocks| doc.get(blocks.end.checked_sub(1)?))
            else {
                return;
            };
            let end = Caret {
                block: last.id(),
                offset: super::motion::shown_len(last),
            };
            let to = Selected::Text(Selection::caret(end));
            self.leave(&to, window, cx);
            self.land_canvas(to, cx);
            self.reveal = true;
            window.notify_text_input_changed(&self.focus);
            return;
        }
        let Some(placed) = doc
            .shape(id)
            .and_then(|shape| super::picks::placed_shape(frame, shape))
        else {
            return;
        };
        let [x, y] = placed.centre();
        let at = PagePoint::new(x, y);
        self.leave(&Selected::Nothing, window, cx);
        self.set_pointer(Pointer::Pending { at });
        self.pending_label = Some((id, at));
    }

    /// The pick a press on what is drawn takes, whole groups and all.
    fn pick_hit(&mut self, hit: Hit, window: &mut Window, cx: &mut Context<Self>) {
        let Some(picked) = self.pick_of_hit(hit, cx) else {
            return;
        };
        self.leave(&picked.selected(), window, cx);
        self.set_pointer(picked.rest_pointer());
    }

    /// Each picked stroke where it resolves in `frame`, and whether it
    /// rides a picked box, which a move carries it with.
    /// The picked boxes and the boxes whose text holds a picked stroke,
    /// which a move must have shaped to place that ink.
    fn ink_boxes(&self, picked: &Picked, cx: &App) -> Vec<BoxId> {
        let doc = self.document(cx);
        let on_text = picked.strokes.iter().filter_map(|id| {
            let at = doc.stroke(*id)?.anchor().point()?;
            doc.block(at.block)?.textbox()
        });
        picked.boxes.iter().copied().chain(on_text).collect()
    }

    fn picked_ink<'a>(
        &self,
        frame: &Frame,
        picked: &Picked,
        cx: &'a App,
    ) -> Vec<(&'a Stroke, InkOrigin, bool)> {
        let doc = self.document(cx);
        picked
            .strokes
            .iter()
            .filter_map(|id| {
                let stroke = doc.stroke(*id)?;
                let block = match stroke.anchor().point() {
                    Some(at) => frame.index_of(at.block)?,
                    None => 0,
                };
                let origin = frame.ink_origin(ink::spot(stroke.anchor(), block))?;
                let rides = matches!(origin.on, InkOn::Box(ix)
                    if picked.boxes.contains(&frame.boxes()[ix].id));
                Some((stroke, origin, rides))
            })
            .collect()
    }

    /// The box around a pick, with room to spare: its boxes where `frame`
    /// shows them, and its strokes where they resolve, moved by `by` unless
    /// they ride a picked box, as a move in progress shows them. What the
    /// strokes cover is kept while the frame, the document, and the pick
    /// stay the same, so moving the pointer over a canvas with a large pick
    /// doesn't resolve every picked stroke again.
    pub(super) fn pick_bounds(
        &self,
        frame: &Frame,
        picked: &Picked,
        by: [f32; 2],
        cx: &App,
    ) -> Option<PageRect> {
        let rev = self.document(cx).rev();
        let kept = self.canvas.as_ref().map(|canvas| &canvas.pick_ink);
        let cached = kept.and_then(|kept| {
            let kept = kept.borrow();
            let ink = kept.as_ref()?;
            (std::ptr::eq(frame, &*ink.frame) && ink.rev == rev && ink.picked == *picked)
                .then_some((ink.riding, ink.loose))
        });
        let (riding, loose) = cached.unwrap_or_else(|| {
            let (mut riding, mut loose): (Option<PageRect>, Option<PageRect>) = (None, None);
            for (stroke, origin, rides) in self.picked_ink(frame, picked, cx) {
                let all = if rides { &mut riding } else { &mut loose };
                let reach = ink::reach(stroke, origin.at);
                *all = Some(all.map_or(reach, |all| all.union(reach)));
            }
            let current = self.frame.as_ref().filter(|f| std::ptr::eq(frame, &***f));
            if let (Some(kept), Some(current)) = (kept, current) {
                *kept.borrow_mut() = Some(PickInk {
                    frame: current.clone(),
                    rev,
                    picked: picked.clone(),
                    riding,
                    loose,
                });
            }
            (riding, loose)
        });
        let ink = riding
            .into_iter()
            .chain(loose.map(|loose| loose.offset(by)));
        let bounds = frame.group_bounds(|id| picked.boxes.contains(&id), ink);
        if !picked.has_drawn() {
            return bounds;
        }
        // Shapes and lines show where the drag carrying them has gone.
        let drawn = self
            .pick_rect(frame, picked, None, cx)
            .map(|rect| rect.offset(by));
        match (bounds, drawn) {
            (Some(bounds), Some(drawn)) => Some(bounds.union(drawn)),
            (bounds, drawn) => bounds.or(drawn),
        }
    }

    /// Where each picked stroke on the text of a box that isn't picked goes
    /// when the pick moves by `by`: anchored again by the pen-lift rule
    /// against the boxes at their new places, which `frame` shows as a move
    /// in progress does. A stroke on a picked box rides it, and a stroke on
    /// the bare canvas moves its origin, so neither needs one.
    fn placements(
        &self,
        frame: &Frame,
        picked: &Picked,
        by: [f32; 2],
        cx: &App,
    ) -> Vec<StrokePlacement> {
        self.picked_ink(frame, picked, cx)
            .into_iter()
            .filter(|(stroke, _, rides)| !rides && stroke.anchor().point().is_some())
            .filter_map(|(stroke, origin, _)| {
                let at = origin.at.offset(by);
                let points: Vec<PagePoint> =
                    stroke.points().iter().map(|p| at.offset(*p)).collect();
                let (anchor, points) = ink::anchor(frame, Drawable::Canvas, &points)?;
                Some(StrokePlacement {
                    id: stroke.id(),
                    anchor,
                    points,
                })
            })
            .collect()
    }

    /// Every stroke on the text of `boxes` that isn't in `picked`, at the
    /// canvas origin it resolves to in `frame`, which a removal pins it to.
    pub(super) fn kept(
        &self,
        frame: &Frame,
        boxes: &[BoxId],
        picked: &BTreeSet<StrokeId>,
        cx: &Context<Self>,
    ) -> Vec<StrokeOrigin> {
        let doc = self.document(cx);
        boxes
            .iter()
            .flat_map(|id| doc.strokes_in_box(*id))
            .filter(|stroke| !picked.contains(&stroke.id()))
            .filter_map(|stroke| {
                let anchor = stroke.anchor();
                let InkAnchor::Text { block, .. } = anchor else {
                    return None;
                };
                let spot = ink::spot(anchor, frame.index_of(block)?);
                Some(StrokeOrigin {
                    id: stroke.id(),
                    origin: frame.ink_origin(spot)?.at.coords(),
                })
            })
            .collect()
    }

    /// Picks box `textbox` with its group, out of its text.
    pub(super) fn hold_box(&mut self, textbox: BoxId, window: &mut Window, cx: &mut Context<Self>) {
        let picked = self.with_groups(Picked::single(textbox), cx);
        self.leave(&picked.selected(), window, cx);
        if self.document(cx).textbox(textbox).is_some() {
            self.set_pointer(picked.rest_pointer());
        }
    }

    /// Whether every block of a box is blank, whatever its kind.
    fn box_is_blank(&self, textbox: BoxId, cx: &App) -> bool {
        let doc = self.document(cx);
        doc.box_blocks(textbox)
            .is_some_and(|mut blocks| blocks.all(|ix| doc.get(ix).is_some_and(|b| b.is_blank())))
    }

    /// Whether a box holds no text, so leaving it removes it. A code block
    /// or a card shows its frame even with no text, so a placed one stays:
    /// it was put there to be moved and filled later.
    fn box_is_empty(&self, textbox: BoxId, cx: &App) -> bool {
        let doc = self.document(cx);
        if doc.connections().any(|line| {
            line.from().textbox() == Some(textbox) || line.to().textbox() == Some(textbox)
        }) || doc.strokes_in_box(textbox).next().is_some()
            || doc.textbox(textbox).is_some_and(|b| b.group().is_some())
        {
            return false;
        }
        doc.box_blocks(textbox).is_some_and(|mut blocks| {
            blocks.all(|ix| {
                doc.get(ix).is_some_and(|block| {
                    block.text().trim().is_empty()
                        && matches!(
                            block.kind(),
                            BlockKind::Paragraph
                                | BlockKind::Heading(_)
                                | BlockKind::Bulleted
                                | BlockKind::Numbered
                                | BlockKind::Quote
                        )
                })
            })
        })
    }

    /// Takes the caret out of its box as the pointer goes on to `to`. A box
    /// whose text is empty goes with it, its ink pinned where it shows.
    /// The removal joins the step that emptied the box while that step is
    /// still the latest, and its "after" is `to`, so redo lands there.
    pub(super) fn leave(&mut self, to: &Selected, window: &mut Window, cx: &mut Context<Self>) {
        let Some(&Pointer::Editing { textbox }) = self.pointer() else {
            return;
        };
        let doc = self.document(cx);
        if let Selected::Text(selection) = to
            && doc.block(selection.head.block).and_then(|b| b.textbox()) == Some(textbox)
        {
            return;
        }
        let empty = self.box_is_empty(textbox, cx);
        self.selection = None;
        self.marked = None;
        self.drag = None;
        self.set_pointer(Pointer::Idle);
        window.notify_text_input_changed(&self.focus);
        if !empty {
            return;
        }
        let frame = self.frame_shaping([textbox], window, cx);
        let kept = self.kept(&frame, &[textbox], &BTreeSet::new(), cx);
        self.commit(
            to.clone(),
            Edit::RemoveEmptyBox { id: textbox, kept },
            window,
            cx,
        );
    }

    /// A click that writes in a box, once the button is up where it went
    /// `down`: the caret goes there, as a press on the text of the box with
    /// the caret does. Blank space with no text to land on picks the box, or,
    /// with `or_end`, as a double-click does, writes at the end of its text.
    fn click_into(
        &mut self,
        textbox: BoxId,
        down: Point<Pixels>,
        or_end: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let frame = self.fresh_frame(window, cx);
        let at = self.view.to_page(down);
        let doc = self.document(cx);
        let caret = frame
            .hit(at)
            .map(|(spot, _)| Caret {
                block: frame.id(spot.block),
                offset: spot.offset,
            })
            .filter(|caret| doc.block(caret.block).and_then(|b| b.textbox()) == Some(textbox));
        let Some(caret) = caret else {
            self.set_pointer(Pointer::Selected {
                picked: Picked::single(textbox),
            });
            if or_end {
                self.canvas_enter(window, cx);
            }
            return;
        };
        self.leave(&Selected::Text(Selection::caret(caret)), window, cx);
        self.selection = Some(Selection::caret(caret));
        self.set_pointer(Pointer::Editing { textbox });
        // A double-click on a flashcard's face writes in it where it was
        // clicked, as a second click on a face always has.
        let twice = or_end && frame.face_at(at).is_some();
        let event = MouseDownEvent {
            button: MouseButton::Left,
            position: down,
            click_count: if twice { 2 } else { 1 },
            ..Default::default()
        };
        self.press_text(&frame, at, &event, window, cx);
        // The button is already up, so no drag extends what it placed.
        self.drag = None;
        window.notify_text_input_changed(&self.focus);
    }

    /// A click on a box's text, once the button is up where it went `down`,
    /// with the pointer to rest at. A flashcard's face takes it as it always
    /// has, and a click that writes puts the caret there. Otherwise the box
    /// stays picked, and a click on a checkbox ticks it without writing.
    fn release_click(
        &mut self,
        click: Click,
        rest: Pointer,
        down: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let frame = self.fresh_frame(window, cx);
        let at = self.view.to_page(down);
        if click.writes || frame.face_at(at).is_some() {
            self.click_into(click.textbox, down, false, window, cx);
            return;
        }
        self.set_pointer(rest);
        let doc = self.document(cx);
        let check = frame
            .checkbox_at(at)
            .map(|ix| frame.id(ix))
            .filter(|id| doc.block(*id).and_then(|b| b.textbox()) == Some(click.textbox));
        if let Some(block) = check {
            self.toggle_done(block, window, cx);
        }
    }

    /// The box a double-click at `at` writes in: the one under it, when it
    /// is picked and takes a caret.
    fn box_to_write(&self, frame: &Frame, at: PagePoint, cx: &App) -> Option<BoxId> {
        let picked = self.pointer().and_then(Pointer::picked)?;
        let column = &frame.boxes()[frame.box_at(at)?];
        let doc = self.document(cx);
        let unlocked = !doc.textbox(column.id).is_some_and(TextBox::locked);
        (picked.boxes.contains(&column.id) && !column.image && unlocked).then_some(column.id)
    }

    /// A left press on a PDF page, which the PDF pane hands on first. The
    /// marks take it in draw mode, with the text tool, on a double click,
    /// and when it lands on a mark, its handle, or the pick. Anywhere else
    /// the PDF's own text takes it, and the marks let go of their pick.
    /// True when the marks took it.
    pub fn pdf_press(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.canvas.is_none() {
            return false;
        }
        let typing = self.types_notes() || event.click_count >= 2;
        if self.is_drawing() || typing {
            self.mouse_down(event, window, cx);
            return true;
        }
        let frame = self.fresh_frame(window, cx);
        let at = self.view.to_page(event.position);
        let under = self.under(&frame, at, true, false, cx);
        if !matches!(under, Under::Empty) {
            self.mouse_down(event, window, cx);
            return true;
        }
        self.pdf_let_go(window, cx);
        false
    }

    /// Lets go of whatever is picked or written in.
    pub fn pdf_let_go(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.canvas.is_none() {
            return;
        }
        self.close_label(true, window, cx);
        self.leave(&Selected::Nothing, window, cx);
        self.set_pointer(Pointer::Idle);
        cx.notify();
    }

    /// A left press on a canvas. With `Space` held it starts a pan.
    /// Otherwise it takes a box's handle or grip, starts moving the pick,
    /// places the caret in a box's text, or starts a click or a marquee on
    /// empty canvas, leaving the caret's box when it lands elsewhere.
    /// A press on a card box's remove button, which shows while the box is
    /// under the pointer, written in, or picked, removes the box.
    fn press_remove(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.draw.is_some() || self.pdf || event.button != gpui::MouseButton::Left {
            return false;
        }
        if self.canvas.is_none() {
            return false;
        }
        let frame = self.fresh_frame(window, cx);
        let page = self.view.to_page(event.position);
        let Some(id) = self.remove_at(&frame, page) else {
            return false;
        };
        if self.document(cx).textbox(id).is_none_or(TextBox::locked) {
            return false;
        }
        self.leave(&Selected::Nothing, window, cx);
        if self.document(cx).textbox(id).is_some() {
            self.set_pointer(Pointer::Selected {
                picked: Picked::single(id),
            });
            self.delete_picked(window, cx);
        }
        cx.notify();
        true
    }

    /// The box whose remove button is at `page`: a card box's `×`, which
    /// shows while the box is under the pointer, written in, or picked, or
    /// a card alone in a box's, in its strip, always shown.
    pub(super) fn remove_at(&self, frame: &Frame, page: PagePoint) -> Option<BoxId> {
        if self.draw.is_some() || self.pdf {
            return None;
        }
        let canvas = self.canvas.as_ref()?;
        let mut awake: Vec<BoxId> = match &canvas.pointer {
            Pointer::Editing { textbox } => vec![*textbox],
            Pointer::Selected { picked } => picked.boxes.iter().copied().collect(),
            _ => vec![],
        };
        awake.extend(canvas.near);
        let [x, y] = page.coords();
        let at = gpui::point(gpui::px(x), gpui::px(y));
        let reach = gpui::px(super::surface::BOX_REMOVE_REACH);
        let hit = frame.boxes().iter().find(|column| {
            let spot = super::surface::box_remove_spot(column.outline());
            awake.contains(&column.id)
                && column.card()
                && !column.lone_card
                && (at.x - spot.x).abs() <= reach
                && (at.y - spot.y).abs() <= reach
        });
        let card = || {
            let ix = frame.face_close_at(page)?;
            let column = frame
                .boxes()
                .iter()
                .find(|column| column.lone_card && column.blocks.contains(&ix))?;
            Some(column.id)
        };
        hit.map(|column| column.id).or_else(card)
    }

    /// The hand over a box's remove button, as the design's `×` has, so it
    /// reads as a button and not as the box to move.
    pub(super) fn remove_cursor(&self) -> Option<CursorStyle> {
        let canvas = self.canvas.as_ref()?;
        (self.drag.is_none() && !self.hand && canvas.over_remove.is_some())
            .then_some(CursorStyle::PointingHand)
    }

    pub(super) fn canvas_press(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(pointer) = self.pointer().cloned() else {
            return;
        };
        if !matches!(pointer, Pointer::Panning { .. }) && self.press_remove(event, window, cx) {
            return;
        }
        if !matches!(pointer, Pointer::Panning { .. }) && self.press_grip(event, window, cx) {
            return;
        }
        match pointer {
            Pointer::Panning {
                by: PanBy::Space,
                then,
                ..
            } => {
                self.set_pointer(Pointer::Panning {
                    by: PanBy::Space,
                    drag: Some(event.position),
                    then,
                });
                cx.notify();
                return;
            }
            Pointer::Panning { .. } => return,
            // A press ends any gesture whose release never came, and keeps
            // a label being typed.
            pointer => self.set_pointer(pointer.rest().into()),
        }
        self.close_label(true, window, cx);
        self.drag = None;
        let frame = self.fresh_frame(window, cx);
        let at = self.view.to_page(event.position);
        let under = self.under(&frame, at, true, false, cx);
        let pointer = self.pointer().cloned().unwrap_or(Pointer::Idle);
        let caret = frame.hit(at).map(|(spot, _)| Caret {
            block: frame.id(spot.block),
            offset: spot.offset,
        });
        match (under, caret) {
            (Under::Connector(from, side), _) => {
                self.leave(&Selected::Nothing, window, cx);
                self.set_pointer(Pointer::Connecting {
                    from: Node::Box(from),
                    side,
                    to: at,
                    over: None,
                });
            }
            (Under::ShapeConnector(from, side), _) => {
                self.leave(&Selected::Nothing, window, cx);
                self.set_pointer(Pointer::Connecting {
                    from: Node::Shape(from),
                    side,
                    to: at,
                    over: None,
                });
            }
            (Under::Line(id), _) => {
                self.leave(&Selected::Connection(id), window, cx);
                if event.click_count >= 2 {
                    self.pick_hit(Hit::Line(id), window, cx);
                    self.open_label(id, window, cx);
                } else if let Some(picked) = self.pick_of_hit(Hit::Line(id), cx) {
                    // The press goes on to drag the line, as on a shape: a
                    // free end moves with it, an end on a box stays.
                    self.leave(&picked.selected(), window, cx);
                    self.set_pointer(Pointer::Moving {
                        picked,
                        from: at,
                        to: at,
                        down: event.position,
                        moved: false,
                        keep: None,
                        click: None,
                    });
                }
            }
            (Under::Drawn(hit), _) => {
                if event.click_count >= 2 && self.press_twice(&frame, at, window, cx) {
                    cx.notify();
                    return;
                }
                self.pick_hit(hit, window, cx);
                // The press goes on to drag what it picked.
                if let Some(Pointer::Selected { picked }) = self.pointer().cloned() {
                    self.set_pointer(Pointer::Moving {
                        picked,
                        from: at,
                        to: at,
                        down: event.position,
                        moved: false,
                        keep: None,
                        click: None,
                    });
                }
            }
            (Under::Handle(id, handle), _) => {
                let then = match pointer {
                    Pointer::Editing { textbox } if textbox == id => Rest::Editing(id),
                    Pointer::Selected { picked } if picked.boxes.contains(&id) => {
                        Rest::Selected(picked)
                    }
                    _ => {
                        self.leave(&Selected::Nothing, window, cx);
                        Rest::Idle
                    }
                };
                let Some(width) = self.document(cx).textbox(id).map(TextBox::width) else {
                    return;
                };
                let column = frame.boxes().iter().find(|column| column.id == id);
                let aspect = column.map_or(0., |column| aspect_of(column.bounds));
                let tall = column.map_or_else(Tall::default, |column| {
                    let height = f32::from(column.bounds.size.height);
                    Tall {
                        from: at.coords()[1],
                        start: height,
                        height,
                        text: f32::from(column.text_height),
                    }
                });
                self.set_pointer(Pointer::Resizing {
                    textbox: id,
                    handle,
                    from: at.coords()[0],
                    start: width,
                    width,
                    aspect,
                    tall,
                    then,
                });
            }
            (Under::Grip(_) | Under::Picked, _) => {
                // A second click on a picked card writes in it.
                if event.click_count >= 2 && self.picked_card(cx).is_some() {
                    self.canvas_enter(window, cx);
                    return;
                }
                if event.click_count >= 2
                    && matches!(under, Under::Picked)
                    && self.press_twice(&frame, at, window, cx)
                {
                    cx.notify();
                    return;
                }
                // A double-click on a note card or a link card opens it.
                if event.click_count >= 2
                    && let Some(id) = frame.box_at(at).map(|ix| frame.boxes()[ix].id)
                    && self.open_card(id, window, cx)
                {
                    cx.notify();
                    return;
                }
                // A double-click on a picked box writes in it, with the caret
                // where it was clicked. On a checkbox the first click ticked it
                // already, so the second does nothing.
                if event.click_count >= 2
                    && let Some(id) = self.box_to_write(&frame, at, cx)
                {
                    if frame.checkbox_at(at).is_none() {
                        self.click_into(id, event.position, true, window, cx);
                    }
                    cx.notify();
                    return;
                }
                let picked = match (under, pointer) {
                    (Under::Picked, Pointer::Selected { picked }) => picked,
                    (Under::Grip(id), Pointer::Selected { picked })
                        if picked.boxes.contains(&id) =>
                    {
                        picked
                    }
                    (Under::Grip(id), _) => self.with_groups(Picked::single(id), cx),
                    _ => return,
                };
                self.leave(&picked.selected(), window, cx);
                let doc = self.document(cx);
                if picked.boxes.iter().all(|id| doc.textbox(*id).is_none())
                    && picked.strokes.is_empty()
                    && !picked.has_drawn()
                {
                    return;
                }
                // A box picked alone, not a card, which a click flips, nor an
                // image, which takes no caret: a click without a drag ticks a
                // checkbox, and on a PDF it writes in the box as it always did.
                let writes = self.pdf;
                let click = lone_box(&picked)
                    .filter(|_| matches!(under, Under::Picked) && event.click_count <= 1)
                    .filter(|_| self.picked_card(cx).is_none())
                    .filter(|id| {
                        self.frame.as_ref().is_some_and(|frame| {
                            frame
                                .boxes()
                                .iter()
                                .any(|column| column.id == *id && !column.image)
                        })
                    })
                    .map(|textbox| Click { textbox, writes });
                self.set_pointer(Pointer::Moving {
                    picked,
                    from: at,
                    to: at,
                    down: event.position,
                    moved: false,
                    keep: None,
                    click,
                });
            }
            // A press on the text of a box that isn't being written in picks
            // it up, so a drag from anywhere on it moves it. Released where
            // it went down, it is a click, which picks it; a double-click
            // writes in it. A box with nothing written in it yet, such as a
            // card just placed, has no text to select, so a drag moves it even
            // with the caret, and a click puts the caret back. On a PDF a
            // click writes in a box, as it always did.
            (Under::Text(id), _)
                if (pointer != (Pointer::Editing { textbox: id })
                    || (self.box_is_blank(id, cx) && !self.box_is_empty(id, cx)))
                    && event.click_count <= 1
                    && !event.modifiers.shift =>
            {
                let writes = self.pdf || pointer == (Pointer::Editing { textbox: id });
                let picked = self.with_groups(Picked::single(id), cx);
                self.leave(&picked.selected(), window, cx);
                self.set_pointer(Pointer::Moving {
                    picked,
                    from: at,
                    to: at,
                    down: event.position,
                    moved: false,
                    keep: None,
                    click: Some(Click {
                        textbox: id,
                        writes,
                    }),
                });
            }
            (Under::Text(id), Some(caret)) => {
                self.leave(&Selected::Text(Selection::caret(caret)), window, cx);
                if self.selection.is_none() {
                    self.selection = Some(Selection::caret(caret));
                }
                self.set_pointer(Pointer::Editing { textbox: id });
                let frame = self.fresh_frame(window, cx);
                self.press_text(&frame, at, event, window, cx);
            }
            // Blank space inside a box with no text to land on picks the box.
            (Under::Text(id), None) => {
                let picked = Picked::single(id);
                self.leave(&picked.selected(), window, cx);
                self.set_pointer(Pointer::Selected { picked });
            }
            (Under::Empty, _) => {
                if event.click_count >= 2 && self.press_twice(&frame, at, window, cx) {
                    cx.notify();
                    return;
                }
                self.leave(&Selected::Nothing, window, cx);
                self.set_pointer(Pointer::Pressed {
                    at,
                    down: event.position,
                });
            }
        }
        cx.notify();
    }

    /// The pointer moves. A pan pans, a press past 4 px becomes a marquee,
    /// and a marquee, a move, or a resize follows it. With no button down
    /// it notes what the pointer is over, for the cursor and the grip.
    /// Returns whether it took the move, so a text drag goes on to the
    /// editor's own handling.
    pub(super) fn canvas_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(pointer) = self.pointer().cloned() else {
            return false;
        };
        if let Pointer::Panning {
            by,
            drag: Some(last),
            then,
        } = pointer
        {
            self.on_canvas(cx, |canvas, viewport| {
                if event.pressed_button != Some(by.button()) {
                    canvas.pointer = released(by, then);
                    return;
                }
                canvas.view.pan(event.position - last, viewport);
                canvas.pointer = Pointer::Panning {
                    by,
                    drag: Some(event.position),
                    then,
                };
            });
            return true;
        }
        let dragging = matches!(
            pointer,
            Pointer::Pressed { .. }
                | Pointer::Marquee { .. }
                | Pointer::Moving { .. }
                | Pointer::Resizing { .. }
                | Pointer::Connecting { .. }
        );
        if dragging && event.pressed_button != Some(MouseButton::Left) {
            self.canvas_release(window, cx);
            return true;
        }
        let at = self.view.to_page(event.position);
        let next = match pointer {
            Pointer::Pressed { at: from, down } if far(down, event.position) => {
                Pointer::Marquee { from, to: at }
            }
            Pointer::Pressed { .. } => return true,
            Pointer::Marquee { from, .. } => Pointer::Marquee { from, to: at },
            Pointer::Connecting {
                from, side, over, ..
            } => {
                // The target stays while the pointer is within reach of its
                // handles, so it isn't lost on the way out to one. Another
                // box's body or handles take over.
                let from_box = match from {
                    Node::Box(id) => Some(id),
                    Node::Shape(_) => None,
                };
                let over = self.frame.as_ref().and_then(|frame| {
                    frame
                        .drop_target(at, &self.view, from_box)
                        .map(|(id, side)| (Node::Box(id), side))
                        .or_else(|| {
                            let (Node::Box(id), _) = over? else {
                                return None;
                            };
                            Some((Node::Box(id), frame.connector_reach(at, &self.view, id)?))
                        })
                        .or_else(|| {
                            let (id, side) = self.shape_drop(frame, at, from, cx)?;
                            Some((Node::Shape(id), side))
                        })
                });
                Pointer::Connecting {
                    from,
                    side,
                    to: at,
                    over,
                }
            }
            Pointer::Moving {
                picked,
                from,
                down,
                moved: was_moved,
                keep,
                click,
                ..
            } => {
                let moved = was_moved || far(down, event.position);
                let (picked, keep) = match moved && !was_moved {
                    true => self.carry_frames(picked, cx),
                    false => (picked, keep),
                };
                let free = event.modifiers.alt;
                let to = match moved {
                    true => self.snapped_move(&picked, from, at, free, cx),
                    false => from,
                };
                Pointer::Moving {
                    picked,
                    from,
                    to,
                    down,
                    moved,
                    keep,
                    click,
                }
            }
            Pointer::Resizing {
                textbox,
                handle,
                from,
                start,
                width: was,
                aspect,
                tall,
                then,
            } => {
                let widths = handle.widths();
                // A box already narrower than a drag's least, as a short
                // fitted one is, may stay that narrow.
                let least = widths.start().min(start);
                let clamp = |width: f32| width.clamp(least, *widths.end());
                // A card snaps and shows its guide by its frame, as a move
                // and `snap_targets` take it; its padding comes out below.
                let column = self.frame.as_ref().and_then(|frame| {
                    let column = frame.boxes().iter().find(|column| column.id == textbox)?;
                    Some(super::connect::edges(column.touch()))
                });
                let origin = self.document(cx).textbox(textbox).map(TextBox::origin);
                let mut dx = at.coords()[0] - from;
                // A press that hasn't moved 4 px leaves the width alone.
                if was == start
                    && dx.abs() < f32::from(self.view.page_length(gpui::px(DRAG_THRESHOLD)))
                {
                    dx = 0.;
                }
                let left = handle.left();
                let mut width = clamp(if left { start - dx } else { start + dx });
                // The moving edge snaps, as `snap_targets` takes boxes. The
                // frame shows the box as the last move left it, `was` wide.
                if let (Some([l, t, r, b]), Some([x, _])) = (column, origin) {
                    let [shown_dx, _] = resize_shift(handle, start, was, aspect, tall.rise());
                    let pads = touch_pads([l, t, r, b], x, shown_dx, was);
                    let (pad_l, pad_r) = pads;
                    let right = x + start;
                    let one = Picked::single(textbox);
                    let edge_x = resize_edge(left, x, right, width, pads);
                    let edge = PagePoint::new(edge_x, (t + b) / 2.);
                    let free = event.modifiers.alt;
                    let snapped = self.snapped_handle(&one, edge, [true, false], free, cx);
                    let snapped_x = snapped.coords()[0];
                    width = clamp(match left {
                        true => right - (snapped_x + pad_l),
                        false => snapped_x - pad_r - x,
                    });
                    if !free {
                        let rect = match left {
                            true => [right - width - pad_l, t, right + pad_r, b],
                            false => [x - pad_l, t, x + width + pad_r, b],
                        };
                        self.guide_rect(rect);
                    }
                }
                // A text box's corner drags its height too, down to its text's
                // own and no further, and its top with a top corner.
                let tall = match handle {
                    Handle::Size { top, .. } => {
                        let dy = at.coords()[1] - tall.from;
                        let height = if top {
                            tall.start - dy
                        } else {
                            tall.start + dy
                        };
                        Tall {
                            height: height.clamp(tall.text, TextBox::MAX_HEIGHT.max(tall.text)),
                            ..tall
                        }
                    }
                    _ => tall,
                };
                Pointer::Resizing {
                    textbox,
                    handle,
                    from,
                    start,
                    width,
                    aspect,
                    tall,
                    then,
                }
            }
            _ => {
                if event.pressed_button.is_none() && self.draw.is_none() {
                    self.hover(at, cx);
                }
                return false;
            }
        };
        self.set_pointer(next);
        cx.notify();
        true
    }

    /// Notes what the pointer is over with no button down, and draws again
    /// when that changed, for the cursor and the grip and handle shown.
    /// The box it was over stays near while the pointer is within reach of
    /// its connection handles, over empty canvas, a line, or a shape, so
    /// they don't hide on the way out to one. A press there still lands on
    /// what is under it, and so the cursor shows that.
    fn hover(&mut self, at: PagePoint, cx: &mut Context<Self>) {
        let Some(frame) = self.frame.clone() else {
            return;
        };
        let under = self.under(&frame, at, false, false, cx);
        let view = self.view;
        let Some(canvas) = &mut self.canvas else {
            return;
        };
        let near = near_after(under, canvas.near, |id| {
            frame.connector_reach(at, &view, id).is_some()
        });
        let near_shape = self.shape_near_after(&frame, at, near.is_some(), cx);
        let Some(canvas) = &mut self.canvas else {
            return;
        };
        // The remove button shows on the box that is near now.
        let was = std::mem::replace(&mut canvas.near, near);
        let over_remove = self.remove_at(&frame, at);
        let Some(canvas) = &mut self.canvas else {
            return;
        };
        canvas.near = was;
        if canvas.hover != under
            || canvas.near != near
            || canvas.near_shape != near_shape
            || canvas.over_remove != over_remove
        {
            canvas.hover = under;
            canvas.near = near;
            canvas.near_shape = near_shape;
            canvas.over_remove = over_remove;
            cx.notify();
        }
    }

    /// The left button goes up. A click becomes `Pending`, a marquee picks
    /// what it holds, a move or a resize commits as one undo step, and a
    /// `Space` pan waits for the next drag.
    pub(super) fn canvas_release(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pointer) = self.pointer().cloned() else {
            return;
        };
        let next = match pointer {
            Pointer::Panning {
                by: PanBy::Space,
                then,
                ..
            } => Pointer::Panning {
                by: PanBy::Space,
                drag: None,
                then,
            },
            Pointer::Panning {
                by: PanBy::Hand,
                then,
                ..
            } => then.into(),
            Pointer::Pressed { at, .. } => Pointer::Pending { at },
            Pointer::Connecting {
                from,
                side,
                to,
                over,
            } => {
                self.set_pointer(Pointer::Idle);
                match over {
                    Some(over) => self.connect_nodes((from, side), over, window, cx),
                    // Let go on empty canvas, a line opens the menu that
                    // makes what it joins there.
                    None => {
                        self.open_joined_menu(from, side, to, cx);
                    }
                }
                cx.notify();
                return;
            }
            Pointer::Marquee { from, to } => {
                match (self.frame.clone(), PageRect::around([from, to])) {
                    (Some(frame), Some(rect)) => {
                        let boxes = frame
                            .boxes()
                            .iter()
                            .filter(|column| rect.holds(column.touch()))
                            .map(|column| column.id)
                            .collect();
                        let Some(doc) = self.library.read(cx).shown(self.space) else {
                            self.set_pointer(Pointer::Idle);
                            return;
                        };
                        let strokes = OnScreen::new(doc, &frame, &self.view, &mut self.inks)
                            .held_by(rect)
                            .into_iter()
                            .collect();
                        let (shapes, lines) = self.drawn_in(&frame, rect, cx);
                        Picked::with(boxes, strokes, shapes, lines)
                            .and_then(|picked| picked.unlocked(doc))
                            .map_or(Pointer::Idle, |picked| {
                                self.with_groups(picked, cx).rest_pointer()
                            })
                    }
                    _ => Pointer::Idle,
                }
            }
            Pointer::Moving {
                click: Some(click),
                moved: false,
                down,
                picked,
                keep,
                ..
            } => {
                let rest = keep.unwrap_or(picked).rest_pointer();
                self.release_click(click, rest, down, window, cx);
                cx.notify();
                return;
            }
            Pointer::Moving {
                picked,
                from,
                to,
                keep,
                ..
            } => {
                let by = to.from(from);
                let placed = if by == [0., 0.] {
                    vec![]
                } else {
                    let frame = self.frame_shaping(self.ink_boxes(&picked, cx), window, cx);
                    self.placements(&frame, &picked, by, cx)
                };
                // A lone line rests as a line, with its ends to drag.
                self.set_pointer(keep.unwrap_or_else(|| picked.clone()).rest_pointer());
                if by != [0., 0.] && picked.has_drawn() {
                    self.commit_xform(&picked, Xform::Move(by), window, cx);
                    cx.notify();
                    return;
                }
                if by != [0., 0.] {
                    self.begin_input();
                    let edit = Edit::MoveObjects {
                        by,
                        boxes: picked.boxes.iter().copied().collect(),
                        strokes: picked.strokes.iter().copied().collect(),
                        placed,
                    };
                    self.commit(picked.selected(), edit, window, cx);
                } else if let Some(card) = self.picked_card(cx) {
                    // A click on a picked card that didn't move it flips it.
                    self.flip_card(card, cx);
                }
                cx.notify();
                return;
            }
            Pointer::Resizing {
                textbox,
                handle,
                start,
                width,
                aspect,
                tall,
                then,
                ..
            } => {
                self.set_pointer(then.into());
                let origin = self.document(cx).textbox(textbox).map(TextBox::origin);
                let height = (tall.height != tall.start).then(|| tall.least());
                if (width != start || height.is_some())
                    && let Some([x, y]) = origin
                {
                    self.begin_input();
                    let at = self.canvas_selected();
                    let resize = Edit::ResizeBox {
                        id: textbox,
                        width,
                        height,
                    };
                    let edit = match resize_shift(handle, start, width, aspect, tall.rise()) {
                        [0., 0.] => resize,
                        [dx, dy] => Edit::Many {
                            edits: vec![
                                Edit::PlaceObjects {
                                    boxes: vec![BoxPlacement {
                                        id: textbox,
                                        origin: [x + dx, y + dy],
                                    }],
                                    strokes: vec![],
                                    shapes: vec![],
                                    lines: vec![],
                                },
                                resize,
                            ],
                            selected: at.clone(),
                        },
                    };
                    self.commit(at, edit, window, cx);
                }
                cx.notify();
                return;
            }
            pointer => pointer,
        };
        let placed = matches!(next, Pointer::Pending { .. })
            && matches!(self.pending_kind, BlockKind::Card | BlockKind::Code(_));
        self.set_pointer(next);
        if placed {
            // Card and Code place an empty one at the click at once, with
            // the caret in it. Left empty, it stays, as a drawn shape does,
            // so it can be moved before it is filled.
            self.begin_input();
            self.start_box("", InsertBy::Typing, window, cx);
        }
        cx.notify();
    }

    /// `Esc`: drops a pending click, the caret, or the pick, and cancels a
    /// marquee, a move, or a resize. False when there was nothing to drop.
    pub(super) fn canvas_escape(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(pointer) = self.pointer().cloned() else {
            return false;
        };
        match pointer {
            Pointer::Idle | Pointer::Panning { .. } => return false,
            // Out of the text, the box stays picked, as on a whiteboard, so
            // a drag moves it and its handles resize it. An empty one goes.
            Pointer::Editing { textbox } if self.box_is_empty(textbox, cx) => {
                self.leave(&Selected::Nothing, window, cx)
            }
            Pointer::Editing { textbox } => {
                let picked = self.with_groups(Picked::single(textbox), cx);
                self.leave(&picked.selected(), window, cx);
                self.set_pointer(picked.rest_pointer());
            }
            Pointer::Pressed { .. }
            | Pointer::Pending { .. }
            | Pointer::Marquee { .. }
            | Pointer::Connecting { .. }
            | Pointer::Line { .. }
            | Pointer::Selected { .. } => self.set_pointer(Pointer::Idle),
            pointer @ (Pointer::Moving { .. }
            | Pointer::Resizing { .. }
            | Pointer::Aiming { .. }) => self.set_pointer(pointer.rest().into()),
        }
        cx.notify();
        true
    }

    /// `Ctrl+D` drops a pending click, the caret, and the pick, as it turns
    /// draw mode on or off, and forgets what the pointer was over, which
    /// draw mode doesn't show.
    pub(super) fn canvas_draw_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A resize, pan, or move still under way ends where it began, so
        // the caret it would hand back is dropped below with the rest.
        self.cancel_canvas_gesture();
        match self.pointer() {
            Some(
                Pointer::Pending { .. }
                | Pointer::Selected { .. }
                | Pointer::Line { .. }
                | Pointer::Aiming { .. },
            ) => self.set_pointer(Pointer::Idle),
            Some(Pointer::Editing { .. }) => self.leave(&Selected::Nothing, window, cx),
            _ => {}
        }
        if let Some(canvas) = &mut self.canvas {
            canvas.hover = Under::Empty;
            canvas.near = None;
            canvas.near_shape = None;
        }
    }

    /// A left press in draw mode on a canvas. Inside the box around the
    /// pick it moves the pick, as in text mode. Anywhere else the pick goes
    /// and the tool starts: the pen and the lasso anywhere on the canvas,
    /// as the eraser does.
    pub(super) fn canvas_draw_press(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let frame = self.fresh_frame(window, cx);
        let at = self.view.to_page(event.position);
        if self.press_grip(event, window, cx) {
            return;
        }
        let tool = self.draw.as_ref().map(|draw| draw.gesture.tool());
        if let Some(draw) = &mut self.draw {
            draw.fresh = None;
        }
        if tool.is_some_and(ink::Tool::places) {
            self.set_pointer(Pointer::Idle);
        }
        if let Some(Pointer::Selected { picked }) = self.pointer().cloned() {
            if self.in_pick(&frame, at, cx) {
                self.set_pointer(Pointer::Moving {
                    picked,
                    from: at,
                    to: at,
                    down: event.position,
                    moved: false,
                    keep: None,
                    click: None,
                });
                cx.notify();
                return;
            }
            self.set_pointer(Pointer::Idle);
        }
        let Some(doc) = self.library.read(cx).shown(self.space) else {
            return;
        };
        if let Some(draw) = &mut self.draw {
            let mut screen = OnScreen::new(doc, &frame, &self.view, &mut self.inks);
            draw.gesture
                .press(at, frame.drawable_at(at), self.style.eraser, &mut screen);
            if let Some((from, to, radius)) = draw.gesture.erase_step(at) {
                self.erase_drawn(&frame, from, to, radius, cx);
            }
        }
        cx.notify();
    }

    /// The lasso's loop on a canvas picks what it picks on Pages, the
    /// strokes with at least half their points inside, and with them every
    /// box with at least half its area inside, as one pick that the pointer
    /// holds, as a marquee's is.
    pub(super) fn pick_in_loop(&mut self, frame: &Frame, ring: &[PagePoint], cx: &mut App) {
        let Some(&first) = ring.first() else {
            return;
        };
        let Some(doc) = self.library.read(cx).shown(self.space) else {
            return;
        };
        let strokes: BTreeSet<StrokeId> = OnScreen::new(doc, frame, &self.view, &mut self.inks)
            .in_loop(ring)
            .into_iter()
            .collect();
        let (shapes, lines) = self.drawn_in_loop(frame, ring, cx);
        let loop_points: Vec<[f32; 2]> = ring.iter().map(|p| p.from(first)).collect();
        let [x, y] = first.coords();
        let boxes = frame
            .boxes()
            .iter()
            .filter(|column| {
                let b = column.touch();
                let edges = [b.left(), b.top(), b.right(), b.bottom()].map(f32::from);
                ink::half_inside(
                    &loop_points,
                    [edges[0] - x, edges[1] - y, edges[2] - x, edges[3] - y],
                )
            })
            .map(|column| column.id)
            .collect();
        let pointer = Picked::with(boxes, strokes, shapes, lines).map_or(Pointer::Idle, |picked| {
            self.with_groups(picked, cx).rest_pointer()
        });
        self.set_pointer(pointer);
    }

    /// The second `Ctrl+A`, or one with no caret: picks every box and
    /// stroke on the canvas. False when the caret's box isn't wholly
    /// selected yet, so the first `Ctrl+A` selects it.
    pub(super) fn pick_everything(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.canvas.is_none() {
            return false;
        }
        if let (Some(selection), Some((start, end))) = (self.selection, self.scope_ends(cx))
            && selection
                != (Selection {
                    anchor: start,
                    head: end,
                })
        {
            return false;
        }
        // Leaving first, since leaving an empty box removes it, and the pick
        // must hold only what is still there.
        self.leave(&Selected::Nothing, window, cx);
        let doc = self.document(cx);
        let boxes = doc.boxes().map(TextBox::id).collect();
        let strokes = doc.strokes().map(|stroke| stroke.id()).collect();
        let shapes = doc.shapes().map(|shape| shape.id()).collect();
        let lines = doc.connections().map(|line| line.id()).collect();
        let picked = Picked::with(boxes, strokes, shapes, lines).and_then(|p| p.unlocked(doc));
        let Some(picked) = picked else {
            self.set_pointer(Pointer::Idle);
            cx.notify();
            return true;
        };
        self.set_pointer(Pointer::Selected { picked });
        cx.notify();
        true
    }

    /// `Delete` and `Backspace` with a pick remove it as one undo step,
    /// pinning the unpicked ink of removed boxes where it shows.
    pub(super) fn delete_picked(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if let Some(&Pointer::Line { id }) = self.pointer() {
            self.begin_input();
            let edit = Edit::RemoveConnection { id };
            self.commit(Selected::Connection(id), edit, window, cx);
            return true;
        }
        let Some(Pointer::Selected { picked }) = self.pointer().cloned() else {
            return false;
        };
        if picked.has_drawn() {
            return self.delete_drawn(window, cx);
        }
        let boxes: Vec<BoxId> = picked.boxes.iter().copied().collect();
        let frame = self.frame_shaping(boxes.iter().copied(), window, cx);
        let kept = self.kept(&frame, &boxes, &picked.strokes, cx);
        let edit = Edit::RemoveObjects {
            boxes,
            strokes: picked.strokes.iter().copied().collect(),
            kept,
        };
        self.begin_input();
        self.commit(picked.selected(), edit, window, cx);
        true
    }

    /// An arrow key with no caret moves the pick `NUDGE` units in `dir`, or
    /// `NUDGE_FAR`, committed as a drag that far is. With nothing picked it
    /// pans the view.
    pub(super) fn canvas_arrow(
        &mut self,
        dir: [f32; 2],
        far: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.pointer().cloned() {
            Some(Pointer::Selected { picked }) => {
                let step = if far { NUDGE_FAR } else { NUDGE };
                let from = PagePoint::new(0., 0.);
                let (picked, keep) = self.carry_frames(picked, cx);
                self.set_pointer(Pointer::Moving {
                    picked,
                    from,
                    to: from.offset([dir[0] * step, dir[1] * step]),
                    down: Point::default(),
                    moved: true,
                    keep,
                    click: None,
                });
                self.canvas_release(window, cx);
            }
            Some(Pointer::Idle | Pointer::Pending { .. }) => self.pan_by_keys(dir, far, cx),
            _ => {}
        }
    }

    /// Resizes a lone picked box by `by`, committed as a drag of its handle
    /// that far is, within the widths the handle keeps. False when no such
    /// box is picked.
    pub(super) fn resize_pick(
        &mut self,
        by: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.resize_drawn(by, window, cx) {
            return true;
        }
        let Some(Pointer::Selected { picked }) = self.pointer().cloned() else {
            return false;
        };
        let [id] = picked.boxes.iter().copied().collect::<Vec<_>>()[..] else {
            return false;
        };
        let frame = self.fresh_frame(window, cx);
        let Some(column) = frame.boxes().iter().find(|column| column.id == id) else {
            return false;
        };
        let handle = if column.image {
            Handle::Corner {
                left: false,
                top: false,
            }
        } else {
            Handle::Edge { left: false }
        };
        let Some(start) = self.document(cx).textbox(id).map(TextBox::width) else {
            return false;
        };
        let widths = handle.widths();
        let widths = widths.start().min(start)..=*widths.end();
        self.set_pointer(Pointer::Resizing {
            textbox: id,
            handle,
            from: 0.,
            start,
            width: (start + by).clamp(*widths.start(), *widths.end()),
            aspect: 0.,
            tall: Tall::default(),
            then: Rest::Selected(picked),
        });
        self.canvas_release(window, cx);
        true
    }

    /// `Alt+Down` and `Alt+Up` with a lone text box picked on a note space:
    /// its least height grows or shrinks by `by`, committed as a drag of its
    /// bottom corner that far is. Shrunk to its text's own height, it keeps
    /// none. False when no such box is picked, so the key goes on.
    pub(super) fn grow_pick(
        &mut self,
        by: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.pdf || self.draw.is_some() {
            return false;
        }
        let Some(Pointer::Selected { picked }) = self.pointer().cloned() else {
            return false;
        };
        let Some(id) = lone_box(&picked) else {
            return false;
        };
        let frame = self.fresh_frame(window, cx);
        let Some(column) = frame
            .boxes()
            .iter()
            .find(|column| column.id == id && column.holds == flumen_model::BoxHolds::Text)
        else {
            return false;
        };
        let (start, text) = (
            f32::from(column.bounds.size.height),
            f32::from(column.text_height),
        );
        let Some(width) = self.document(cx).textbox(id).map(TextBox::width) else {
            return false;
        };
        self.set_pointer(Pointer::Resizing {
            textbox: id,
            handle: Handle::Size {
                left: false,
                top: false,
            },
            from: 0.,
            start: width,
            width,
            aspect: 0.,
            tall: Tall {
                from: 0.,
                start,
                height: (start + by).clamp(text, TextBox::MAX_HEIGHT.max(text)),
                text,
            },
            then: Rest::Selected(picked),
        });
        self.canvas_release(window, cx);
        true
    }

    /// `Tab` and `Shift+Tab` with no caret pick the box after or before the
    /// pick, in the order their blocks run, or the first with nothing
    /// picked, and show it. `Shift+Tab` with nothing picked goes on to leave
    /// the editor.
    pub(super) fn pick_in_turn(&mut self, dir: Dir, window: &mut Window, cx: &mut Context<Self>) {
        // With nothing to pick, as on an empty note space or an unmarked
        // PDF, the keys go on to the rest of the window.
        let leave = |dir, window: &mut Window, cx: &mut Context<Self>| match dir {
            Dir::Forward => window.focus_next(cx),
            Dir::Back => window.focus_prev(cx),
        };
        // In draw mode, and on a note page, `Tab` walks what is drawn.
        if self.draw.is_some() || self.canvas.is_none() {
            if !self.pick_next_drawn(dir == Dir::Forward, window, cx) {
                leave(dir, window, cx);
            }
            return;
        }
        let frame = self.fresh_frame(window, cx);
        if matches!(self.pointer(), Some(Pointer::Aiming { .. })) {
            self.aim_in_turn(dir == Dir::Forward, &frame, cx);
            return;
        }
        let boxes = frame.boxes();
        // The connections come after the boxes, oldest first, and the shapes
        // after them, in the order they paint.
        let lines = self.canvas_lines(&frame, cx);
        let shapes: Vec<ShapeId> = {
            let doc = self.document(cx);
            let mut shapes: Vec<_> = doc.shapes().collect();
            shapes.sort_by_key(|shape| shape.seq());
            shapes.into_iter().map(|shape| shape.id()).collect()
        };
        let n = boxes.len() + lines.len() + shapes.len();
        let at = match self.pointer() {
            Some(Pointer::Line { id }) => lines
                .iter()
                .position(|line| line.id == *id)
                .map(|ix| boxes.len() + ix),
            pointer => pointer.and_then(Pointer::picked).and_then(|picked| {
                boxes
                    .iter()
                    .position(|column| picked.boxes.contains(&column.id))
                    .or_else(|| {
                        let ix = shapes.iter().position(|id| picked.shapes.contains(id))?;
                        Some(boxes.len() + lines.len() + ix)
                    })
            }),
        };
        let next = match (at, dir) {
            _ if n == 0 => None,
            (None, Dir::Back) => None,
            (None, Dir::Forward) => Some(0),
            // Past the last item, or before the first, the keys go on to
            // the rest of the window: the toolbar, whose rows act on what
            // stays picked.
            (Some(ix), Dir::Forward) if ix + 1 == n => {
                window.focus_next(cx);
                return;
            }
            (Some(0), Dir::Back) => {
                window.focus_prev(cx);
                return;
            }
            (Some(ix), Dir::Forward) => Some(ix + 1),
            (Some(ix), Dir::Back) => Some(ix - 1),
        };
        let Some(next) = next else {
            leave(dir, window, cx);
            return;
        };
        if let Some(shape) = next
            .checked_sub(boxes.len() + lines.len())
            .and_then(|ix| shapes.get(ix))
        {
            if let Some(picked) = self.pick_of_hit(Hit::Shape(*shape), cx) {
                let rect = self.pick_rect(&frame, &picked, None, cx);
                self.set_pointer(Pointer::Selected { picked });
                if let Some(rect) = rect {
                    self.on_canvas(cx, |canvas, viewport| canvas.view.reveal(rect, viewport));
                }
            }
            return;
        }
        if let Some(line) = next.checked_sub(boxes.len()).and_then(|ix| lines.get(ix)) {
            let id = line.id;
            let [x, y] = line.drawn.middle;
            let spot = PagePoint::new(x, y);
            self.set_pointer(Pointer::Line { id });
            self.on_canvas(cx, |canvas, viewport| {
                if let Some(rect) = PageRect::around([spot, spot.offset([1., 1.])]) {
                    canvas.view.reveal(rect, viewport)
                }
            });
            return;
        }
        let (id, bounds) = (boxes[next].id, boxes[next].touch());
        self.set_pointer(Pointer::Selected {
            picked: Picked::single(id),
        });
        self.on_canvas(cx, |canvas, viewport| {
            canvas.view.reveal(PageRect::of(bounds), viewport)
        });
    }

    /// The box picked alone that **Write** and `Enter` put the caret in: one
    /// that holds text, not an image.
    pub(super) fn writable_pick(&self, cx: &App) -> Option<BoxId> {
        let Some(Pointer::Selected { picked }) = self.pointer() else {
            return None;
        };
        let id = lone_box(picked)?;
        let doc = self.document(cx);
        // An image, a note card, or a link card is no text to write in.
        let lone = doc
            .box_blocks(id)?
            .any(|ix| doc.get(ix).is_some_and(|block| block.kind().is_lone()));
        (!lone).then_some(id)
    }

    /// What a screen reader says of box `id` picked alone: its text, a line
    /// at a time, as it says the caret's block.
    pub(super) fn spoken_box(&self, id: BoxId, cx: &App) -> String {
        let doc = self.document(cx);
        doc.box_blocks(id)
            .into_iter()
            .flatten()
            .filter_map(|ix| doc.get(ix))
            .map(|block| self.cards.spoken(block))
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// `Enter` with no caret puts the caret at the end of a lone picked
    /// text box. With nothing picked it waits at the view's centre for
    /// typing to start a box there, as a click on empty canvas does.
    pub(super) fn canvas_enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.pointer().cloned() {
            Some(Pointer::Line { id }) => self.open_label(id, window, cx),
            Some(Pointer::Aiming { .. }) => self.connect_aimed(window, cx),
            Some(Pointer::Idle | Pointer::Pending { .. }) => {
                let at = self.view.to_page(self.view.viewport().center());
                self.set_pointer(Pointer::Pending { at });
            }
            Some(Pointer::Selected { picked }) => {
                let [id] = picked.boxes.iter().copied().collect::<Vec<_>>()[..] else {
                    return;
                };
                // A note card or a link card opens what it shows.
                if self.open_card(id, window, cx) {
                    return;
                }
                let doc = self.document(cx);
                let Some(last) = doc
                    .box_blocks(id)
                    .and_then(|blocks| doc.get(blocks.end.checked_sub(1)?))
                else {
                    return;
                };
                if last.kind().is_image() {
                    return;
                }
                let end = Caret {
                    block: last.id(),
                    offset: super::motion::shown_len(last),
                };
                // Writing needs the editor's keys, which the panel's Write
                // button or a Tab stop may hold.
                window.focus(&self.focus, cx);
                self.land_canvas(Selected::Text(Selection::caret(end)), cx);
                if self
                    .document(cx)
                    .block(end.block)
                    .is_some_and(|b| b.kind() == BlockKind::Card)
                {
                    self.write_in_card(end.block, end.offset, cx);
                }
                self.reveal = true;
                window.notify_text_input_changed(&self.focus);
            }
            _ => return,
        }
        cx.notify();
    }

    /// Any key but those that act on the pick (`Delete`, `Backspace`,
    /// `Esc`, the arrows, `Tab`, `Enter`, and the resize, zoom, undo, and
    /// redo keys) drops the pick, before the key does what it always does.
    /// `Esc` drops it itself, so in draw mode the first `Esc` keeps draw
    /// mode on.
    pub(super) fn canvas_keystroke(&mut self, keystroke: &Keystroke, cx: &mut Context<Self>) {
        // A label's field holds the keys while one is typed.
        if self.labelling() {
            return;
        }
        let line = matches!(self.pointer(), Some(Pointer::Line { .. }));
        let aiming = matches!(self.pointer(), Some(Pointer::Aiming { .. }));
        let card = self.picked_card(cx).is_some();
        let lone = match self.pointer() {
            Some(Pointer::Selected { picked }) => super::connect::lone(picked).is_some(),
            Some(_) if line || aiming => false,
            _ => return,
        };
        let modifiers = keystroke.modifiers;
        let (control, alt) = (modifiers.control, modifiers.alt);
        let plain = !(control || alt);
        let shift = modifiers.shift;
        let keeps = !modifiers.platform
            && match keystroke.key.as_str() {
                // Windows reports `Shift+]` and `Shift+[` as `}` and `{`.
                "d" | "g" | "]" | "[" | "}" | "{" => control && !alt,
                "c" | "x" | "v" if control => true,
                "delete" | "backspace" | "escape" | "tab" | "enter" => !(control || alt),
                "left" | "right" | "up" | "down" => !control || (alt && shift),
                "z" | "y" => control && !alt,
                "=" | "-" | "0" => control && !alt,
                "l" => control && !alt,
                // `Shift+1` fits everything and `Shift+2` zooms to the pick.
                "1" | "2" => shift && plain,
                "!" | "@" => plain,
                // `N` while aiming makes a joined box.
                "n" => aiming && plain && !shift,
                "c" | "a" => line && plain,
                "b" => lone && plain,
                "space" => card && plain,
                _ => false,
            };
        if !keeps {
            let rest = self.pointer().map_or(Rest::Idle, Pointer::rest);
            self.set_pointer(match (aiming, rest) {
                (true, rest) => rest.into(),
                _ => Pointer::Idle,
            });
            cx.notify();
        }
    }

    /// `Space` with no caret holds the pointer ready to pan, and drops a
    /// pending click, as any pan does.
    pub(super) fn canvas_key_down(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let plain = !(keystroke.modifiers.control
            || keystroke.modifiers.alt
            || keystroke.modifiers.platform);
        if keystroke.key != "space" || !plain || self.selection.is_some() {
            return;
        }
        if matches!(
            self.pointer(),
            Some(Pointer::Idle | Pointer::Pending { .. })
        ) {
            self.cancel_camera_tween();
            self.set_pointer(Pointer::Panning {
                by: PanBy::Space,
                drag: None,
                then: Rest::Idle,
            });
            cx.notify();
        }
    }

    pub(super) fn canvas_key_up(&mut self, event: &KeyUpEvent, cx: &mut Context<Self>) {
        if event.keystroke.key != "space" {
            return;
        }
        self.end_space_pan(cx);
    }

    /// Ends a pan that `Space` holds, as `Space` going up does.
    pub(super) fn end_space_pan(&mut self, cx: &mut Context<Self>) {
        if let Some(Pointer::Panning {
            by: PanBy::Space,
            then,
            ..
        }) = self.pointer().cloned()
        {
            self.set_pointer(then.into());
            cx.notify();
        }
    }

    /// On a note space the middle button pans at any time, and the pointer
    /// goes back to the caret or the pick when it goes up. On a note page it
    /// autoscrolls, as a browser does: the press leaves the mark, and the
    /// page scrolls toward the pointer, faster the further it goes.
    pub(super) fn canvas_middle_down(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        if self.canvas.is_none() {
            if !self.pdf {
                self.auto = Some(crate::autoscroll::Autoscroll::start(
                    at,
                    true,
                    |editor: &mut Self| &mut editor.auto,
                    |editor, dx, dy, cx| editor.pan_page_by(-dx, -dy, cx),
                    cx,
                ));
                cx.notify();
            }
            return;
        }
        self.cancel_camera_tween();
        let Some(pointer) = self.pointer() else {
            return;
        };
        let then = pointer.rest();
        self.set_pointer(Pointer::Panning {
            by: PanBy::Middle,
            drag: Some(at),
            then,
        });
        cx.notify();
    }

    /// With the toolbar's hand as the tool, the left button pans, and the
    /// pointer goes back to the caret or the pick when it goes up.
    pub(super) fn canvas_hand_down(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        self.cancel_camera_tween();
        let Some(pointer) = self.pointer() else {
            return;
        };
        let then = pointer.rest();
        self.set_pointer(Pointer::Panning {
            by: PanBy::Hand,
            drag: Some(at),
            then,
        });
        cx.notify();
    }

    /// The middle button went up at `at`: a note space's pan ends. On a
    /// note page, autoscroll held and dragged stops, as a browser's does,
    /// and after a click it keeps going until the next press.
    pub(super) fn canvas_middle_up(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        if self.canvas.is_none() {
            if self.auto.as_ref().is_some_and(|auto| auto.held_away(at)) {
                self.auto = None;
                cx.notify();
            }
            return;
        }
        if let Some(Pointer::Panning {
            by: PanBy::Middle,
            then,
            ..
        }) = self.pointer().cloned()
        {
            self.set_pointer(then.into());
            cx.notify();
        }
    }

    /// Ends any gesture whose button went up where this editor won't see
    /// it.
    pub(super) fn cancel_canvas_gesture(&mut self) {
        if let Some(pointer) = self.pointer().cloned() {
            self.set_pointer(pointer.rest().into());
        }
    }

    /// The cursor: a hand while panning or moving and over a grip or a
    /// selection, a sideways arrow over a text box's handle or while
    /// dragging it, a diagonal one for an image box's corner, and an I-beam
    /// over text.
    pub(super) fn canvas_cursor(&self) -> Option<CursorStyle> {
        let canvas = self.canvas.as_ref()?;
        // GPUI's Windows backend shows the open and closed hands as the
        // arrow, so a hand is the pointing hand, the one Windows has.
        Some(match &canvas.pointer {
            Pointer::Panning { .. } | Pointer::Moving { .. } => CursorStyle::PointingHand,
            Pointer::Resizing { handle, .. } => handle_cursor(*handle),
            Pointer::Connecting { .. } => CursorStyle::Crosshair,
            Pointer::Editing { .. } if self.drag.is_some() => CursorStyle::IBeam,
            Pointer::Pressed { .. } | Pointer::Marquee { .. } => CursorStyle::Arrow,
            _ if self.hand => CursorStyle::PointingHand,
            _ => match canvas.hover {
                Under::Handle(_, handle) => handle_cursor(handle),
                Under::Connector(..) | Under::ShapeConnector(..) => CursorStyle::Crosshair,
                Under::Grip(_) | Under::Picked | Under::Line(_) | Under::Drawn(_) => {
                    CursorStyle::PointingHand
                }
                // Only the box with the caret takes a press as text; any
                // other box is picked up by it.
                Under::Text(id) if canvas.pointer == (Pointer::Editing { textbox: id }) => {
                    CursorStyle::IBeam
                }
                Under::Text(_) => CursorStyle::Arrow,
                Under::Empty => CursorStyle::Arrow,
            },
        })
    }

    /// What the frame paints over the boxes for the pointer: the grip and
    /// handle of the caret's box, the picked boxes, the box being resized,
    /// and the box under the pointer; outlines on picked boxes, and the box
    /// around a pick of more than one thing or of any stroke, which have
    /// no outline of their own; the marquee; and a pending click's caret.
    pub(super) fn canvas_marks(&self, frame: &Frame, cx: &App) -> CanvasMarks {
        let Some(canvas) = &self.canvas else {
            return CanvasMarks::default();
        };
        let mut marks = CanvasMarks::default();
        let mut hover = false;
        match &canvas.pointer {
            Pointer::Idle => hover = true,
            Pointer::Pending { at } => {
                marks.pending = Some(*at);
                hover = true;
            }
            // Writing in a box shows no handles, as on a whiteboard; its
            // edges still resize it.
            Pointer::Editing { textbox } => {
                hover = self.drag.is_none();
                marks.editing = Some(*textbox);
            }
            Pointer::Marquee { from, to } => marks.marquee = PageRect::around([*from, *to]),
            Pointer::Selected { picked } | Pointer::Moving { picked, .. } => {
                marks.picked = picked.boxes.iter().copied().collect();
                // One box alone shows its handles; a bigger pick has the
                // box around it instead.
                if picked.only_boxes() && picked.boxes.len() == 1 {
                    marks.handles = marks.picked.clone();
                }
                let by = match canvas.pointer {
                    Pointer::Moving { from, to, .. } => to.from(from),
                    _ => [0., 0.],
                };
                if picked.only_boxes() && picked.boxes.len() > 1 {
                    marks.group = self.pick_bounds(frame, picked, by, cx);
                }
                hover = matches!(canvas.pointer, Pointer::Selected { .. });
            }
            Pointer::Resizing { textbox, .. } => marks.handles.push(*textbox),
            Pointer::Line { .. } => hover = true,
            Pointer::Connecting { from, over, .. } => {
                let mut handles_of = |node: Node, lit: Option<BoxSide>| match node {
                    Node::Box(id) => marks.connectors.push(id),
                    Node::Shape(id) => {
                        if let Some(shape) = self.document(cx).shape(id)
                            && let Some(placed) = super::picks::placed_shape(frame, shape)
                        {
                            marks
                                .shape_handles
                                .push((shape_link::handles(&placed, &self.view), lit));
                        }
                    }
                };
                handles_of(*from, None);
                if let Some((node, side)) = *over {
                    handles_of(node, Some(side));
                }
                marks.target = match *over {
                    Some((Node::Box(id), side)) => Some((id, Some(side))),
                    _ => None,
                };
            }
            Pointer::Aiming { from, target } => {
                marks.picked.push(*from);
                marks.target = target.map(|id| (id, None));
            }
            Pointer::Pressed { .. } | Pointer::Panning { .. } => {}
        }
        if self.draw.is_none() {
            marks.connectors.extend(self.connectable());
            if let Some(id) = self.shape_showing_handles(cx)
                && let Some(shape) = self.document(cx).shape(id)
                && let Some(placed) = super::picks::placed_shape(frame, shape)
            {
                marks
                    .shape_handles
                    .push((shape_link::handles(&placed, &self.view), None));
            }
        }
        if hover && let Some(id) = canvas.near {
            marks.outlined.push(id);
            marks.hovered = Some(id);
        }
        marks.remove_lit = canvas.over_remove.filter(|_| self.drag.is_none());
        if let Pointer::Selected { picked } = &canvas.pointer {
            marks.outlined.extend(picked.boxes.iter().copied());
        }
        marks
    }
}

/// The box that shows as hovered once the pointer is over `under`: the box
/// it is on, else the box that was near while `in_reach` of its connection
/// handles, else none.
fn near_after(
    under: Under,
    near: Option<BoxId>,
    in_reach: impl Fn(BoxId) -> bool,
) -> Option<BoxId> {
    under.textbox().or_else(|| near.filter(|id| in_reach(*id)))
}

/// The box a pick holds when it is that box and nothing else.
fn lone_box(picked: &Picked) -> Option<BoxId> {
    let [id] = picked.boxes.iter().copied().collect::<Vec<_>>()[..] else {
        return None;
    };
    picked.only_boxes().then_some(id)
}

fn handle_cursor(handle: Handle) -> CursorStyle {
    match handle {
        Handle::Edge { .. } => CursorStyle::ResizeLeftRight,
        Handle::Corner { left, top } | Handle::Size { left, top } if left == top => {
            CursorStyle::ResizeUpLeftDownRight
        }
        Handle::Corner { .. } | Handle::Size { .. } => CursorStyle::ResizeUpRightDownLeft,
    }
}

/// A box's height over its width, as an image's corner drag keeps it.
fn aspect_of(bounds: gpui::Bounds<Pixels>) -> f32 {
    let width = f32::from(bounds.size.width);
    match width > 0. {
        true => f32::from(bounds.size.height) / width,
        false => 0.,
    }
}

/// The pointer once the button that pans is up: still ready while `Space`
/// is held, else back to what the pan kept.
fn released(by: PanBy, then: Rest) -> Pointer {
    match by {
        PanBy::Space => Pointer::Panning {
            by: PanBy::Space,
            drag: None,
            then,
        },
        PanBy::Middle | PanBy::Hand => then.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_resize_snaps_a_card_by_its_frame_and_a_plain_box_by_its_text() {
        // A card 200 wide at x 100, its frame 16 past its text each side.
        let card = touch_pads([84., 0., 316., 50.], 100., 0., 200.);
        assert_eq!(card, (16., 16.));
        assert_eq!(
            resize_edge(false, 100., 300., 240., card),
            356.,
            "right: the frame's edge"
        );
        assert_eq!(
            resize_edge(true, 100., 300., 240., card),
            44.,
            "left: the frame's edge"
        );
        let plain = touch_pads([100., 0., 300., 50.], 100., 0., 200.);
        assert_eq!(plain, (0., 0.), "a plain box by its text, as before");
        assert_eq!(resize_edge(false, 100., 300., 240., plain), 340.);
        // A left-handle drag already under way shows the box moved left.
        assert_eq!(
            touch_pads([44., 0., 316., 50.], 100., -40., 240.),
            (16., 16.)
        );
    }
    use gpui::{point, px};

    fn bx(n: u8) -> BoxId {
        BoxId::from_bytes(&[n; 16]).unwrap()
    }

    #[test]
    fn a_box_stays_near_within_reach_of_its_handles_until_another_takes_over() {
        let (a, b) = (bx(1), bx(2));
        let reach = |inside: bool| move |id: BoxId| inside && id == a;
        assert_eq!(near_after(Under::Text(a), None, reach(false)), Some(a));
        for gap in [
            Under::Empty,
            Under::Line(ConnectionId::from_bytes(&[3; 16]).unwrap()),
            Under::Picked,
        ] {
            assert_eq!(
                near_after(gap, Some(a), reach(true)),
                Some(a),
                "{gap:?} in the gap out to a handle keeps the box near"
            );
            assert_eq!(
                near_after(gap, Some(a), reach(false)),
                None,
                "{gap:?} out of reach lets it go"
            );
        }
        assert_eq!(
            near_after(Under::Connector(a, BoxSide::Top), Some(a), reach(true)),
            Some(a)
        );
        assert_eq!(
            near_after(Under::Grip(b), Some(a), reach(true)),
            Some(b),
            "another box's grip wins over the reach"
        );
        assert_eq!(
            near_after(Under::Text(b), Some(a), reach(true)),
            Some(b),
            "and so does its text"
        );
        assert_eq!(near_after(Under::Empty, None, reach(true)), None);
    }

    #[test]
    fn a_pick_is_never_empty_and_round_trips_through_selected() {
        assert_eq!(Picked::new(BTreeSet::new(), BTreeSet::new()), None);
        let picked = Picked::new(BTreeSet::from([bx(1), bx(2)]), BTreeSet::new()).unwrap();
        assert_eq!(Picked::of(&picked.selected()), Some(picked.clone()));
        assert_eq!(Picked::of(&Selected::Nothing), None);
        assert_eq!(
            Pointer::Moving {
                picked: picked.clone(),
                from: PagePoint::new(0., 0.),
                to: PagePoint::new(5., 5.),
                down: point(px(0.), px(0.)),
                moved: true,
                keep: None,
                click: None,
            }
            .rest(),
            Rest::Selected(picked),
            "a cancelled move goes back to its pick"
        );
    }

    #[test]
    fn a_drag_starts_four_pixels_from_its_press() {
        let down = point(px(100.), px(100.));
        assert!(!far(down, point(px(103.), px(102.))), "3.6 px");
        assert!(far(down, point(px(100.), px(96.))), "4 px");
    }

    #[test]
    fn a_move_or_a_resize_in_progress_shows_its_box_moved_or_rewrapped() {
        let textbox = TextBox::from_stored(
            bx(1),
            flumen_model::SpaceId::from_bytes(&[9; 16]).unwrap(),
            [10., 20.],
            320.,
            4,
        )
        .unwrap();
        let moving = Pointer::Moving {
            picked: Picked::single(bx(1)),
            from: PagePoint::new(0., 0.),
            to: PagePoint::new(-15., 30.5),
            down: point(px(0.), px(0.)),
            moved: true,
            keep: None,
            click: None,
        };
        assert_eq!(moving.reshape().shown(&textbox).origin, [-5., 50.5]);
        let other = Pointer::Moving {
            picked: Picked::single(bx(2)),
            from: PagePoint::new(0., 0.),
            to: PagePoint::new(-15., 30.5),
            down: point(px(0.), px(0.)),
            moved: true,
            keep: None,
            click: None,
        };
        assert_eq!(
            other.reshape().shown(&textbox).origin,
            [10., 20.],
            "not picked"
        );
        let resizing = Pointer::Resizing {
            textbox: bx(1),
            handle: Handle::Edge { left: false },
            from: 330.,
            start: 320.,
            width: 140.,
            aspect: 0.,
            tall: Tall::default(),
            then: Rest::Idle,
        };
        assert_eq!(resizing.reshape().shown(&textbox).width, 140.);
        assert_eq!(resizing.reshape().shown(&textbox).origin, [10., 20.]);
        let from_left = Pointer::Resizing {
            textbox: bx(1),
            handle: Handle::Edge { left: true },
            from: 10.,
            start: 320.,
            width: 300.,
            aspect: 0.,
            tall: Tall::default(),
            then: Rest::Idle,
        };
        let shown = from_left.reshape().shown(&textbox);
        assert_eq!(
            (shown.origin, shown.width),
            ([30., 20.], 300.),
            "the left edge moves and the right stays at 330"
        );
        let top_left = Pointer::Resizing {
            textbox: bx(1),
            handle: Handle::Corner {
                left: true,
                top: true,
            },
            from: 10.,
            start: 320.,
            width: 160.,
            aspect: 0.5,
            tall: Tall::default(),
            then: Rest::Idle,
        };
        assert_eq!(
            top_left.reshape().shown(&textbox).origin,
            [170., 100.],
            "an image's top-left corner keeps its bottom-right corner"
        );
        let tall = |height| Tall {
            from: 20.,
            start: 60.,
            height,
            text: 40.,
        };
        let corner = Pointer::Resizing {
            textbox: bx(1),
            handle: Handle::Size {
                left: true,
                top: true,
            },
            from: 10.,
            start: 320.,
            width: 300.,
            aspect: 0.,
            tall: tall(90.),
            then: Rest::Idle,
        };
        let shown = corner.reshape().shown(&textbox);
        assert_eq!(
            (shown.origin, shown.width, shown.min_height),
            ([30., -10.], 300., Some(90.)),
            "a text box's top-left corner keeps its bottom-right corner, and it shows its new height"
        );
        assert_eq!(
            tall(90.).least(),
            Some(90.),
            "taller than its text, it keeps it"
        );
        assert_eq!(
            tall(40.).least(),
            None,
            "dragged to its text's height, it keeps none"
        );
        assert_eq!(Pointer::Idle.reshape(), Reshape::Still);
        assert_eq!(Reshape::Still.shown(&textbox), Shown::from(&textbox));
    }
}
