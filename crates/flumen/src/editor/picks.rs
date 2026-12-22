//! What a pick does on both kinds of note: where it shows, the handles that
//! resize and turn it, and the commands that act on it. A pick holds boxes,
//! strokes, shapes, and lines. On a note space the pointer keeps it, and on
//! a note page the draw row's lasso does.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use flumen_model::{
    BoxId, BoxPlacement, ConnectionId, Document, Edit, End, EndAt, FRAME_TITLE, Fill, GroupId,
    Head, InkAnchor, LayerItem, Layout, LinePlacement, LineStyle, Look, LookChange, NewLine,
    NewShape, ObjectIds, Paste, Reorder, Selected, Shape, ShapeId, ShapeKind, ShapePlacement,
    SpaceId, Stroke, StrokeId, StrokeLook, StrokePlacement,
};
use gpui::{
    App, ClipboardItem, Context, CursorStyle, MouseDownEvent, MouseMoveEvent, Pixels, Window,
    point, px,
};

use super::DocumentEditor;
use super::connect::{Drawn, EndSpot, LineLook};
use super::drawn::{self, Placed, ShapeMarks};
use super::ink::{self, Draft, Gesture, Tool};
use super::pointer::{Picked, Pointer};
use super::sketch;
use super::surface::{
    self, Drawable, FRAME_FILL_ALPHA, FRAME_TITLE_SIZE, Frame, FramePaint, InkMark, InkOn,
    PagePoint, PageRect, PlacedInk,
};
use crate::clock::Clock;
use crate::theme::Theme;

/// How near a handle a press must land, in screen pixels.
const GRIP_REACH: f32 = 7.;
/// How far inside its frame a press still takes a handle, in screen pixels.
const GRIP_INSIDE: f32 = 2.;
/// How far above the pick its turn handle sits, in screen pixels.
const TURN_GAP: f32 = 22.;
/// How far above a labelled line's label its bend handle sits, in screen
/// pixels past the label's top.
const BEND_ABOVE_LABEL: f32 = 7.;

/// How near a line's straight middle a bend handle dropped straightens the
/// line, in screen pixels.
const STRAIGHTEN_REACH: f32 = 6.;
/// How near an outline or a line a press must land, in screen pixels.
const HIT_REACH: f32 = 8.;
/// The smallest a resize leaves a shape, in page units.
const SMALLEST: f32 = 4.;
/// How far a pasted or duplicated copy lands from what it copies.
const COPY_OFFSET: f32 = 16.;
/// A new shape placed from the keyboard, in page units.
const KEY_SHAPE: [f32; 2] = [160., 100.];
/// What the clipboard says while it holds a drawing, so a later copy in
/// another app is pasted as what it is.
const CLIP_MARK: &str = "flumen-drawing";

/// What a press lands on among what is drawn.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Hit {
    Shape(ShapeId),
    Stroke(StrokeId),
    Line(ConnectionId),
}

/// A move, a resize, or a turn of a pick.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Xform {
    Move([f32; 2]),
    Scale { pivot: [f32; 2], sx: f32, sy: f32 },
    Turn { pivot: [f32; 2], angle: f32 },
}

impl Xform {
    pub fn point(&self, [x, y]: [f32; 2]) -> [f32; 2] {
        match *self {
            Xform::Move([dx, dy]) => [x + dx, y + dy],
            Xform::Scale { pivot, sx, sy } => [
                pivot[0] + (x - pivot[0]) * sx,
                pivot[1] + (y - pivot[1]) * sy,
            ],
            Xform::Turn { pivot, angle } => {
                let (sin, cos) = angle.sin_cos();
                let (dx, dy) = (x - pivot[0], y - pivot[1]);
                [
                    pivot[0] + dx * cos - dy * sin,
                    pivot[1] + dx * sin + dy * cos,
                ]
            }
        }
    }

    /// Where a direction goes: a move leaves it, a resize scales it, and a
    /// turn turns it, as a line's bend follows its ends.
    pub fn vector(&self, [x, y]: [f32; 2]) -> [f32; 2] {
        match *self {
            Xform::Move(_) => [x, y],
            Xform::Scale { sx, sy, .. } => [x * sx, y * sy],
            Xform::Turn { angle, .. } => {
                let (sin, cos) = angle.sin_cos();
                [x * cos - y * sin, x * sin + y * cos]
            }
        }
    }

    /// Where a shape goes: its centre follows the transform, a resize scales
    /// its sides, and a turn adds to its angle.
    pub fn placed(&self, shape: Placed) -> Placed {
        let [cx, cy] = self.point(shape.centre());
        let (size, angle) = match *self {
            Xform::Move(_) => (shape.size, shape.angle),
            Xform::Scale { sx, sy, .. } => (
                [
                    (shape.size[0] * sx.abs()).max(SMALLEST),
                    (shape.size[1] * sy.abs()).max(SMALLEST),
                ],
                shape.angle,
            ),
            Xform::Turn { angle, .. } => (shape.size, shape.angle + angle),
        };
        Placed {
            at: [cx - size[0] / 2., cy - size[1] / 2.],
            size,
            angle,
        }
    }
}

/// A pick being carried by a drag, as a frame shows it.
pub struct PickPreview {
    picked: Picked,
    xform: Xform,
    /// The end of a line being dragged, and where it is now.
    end: Option<(ConnectionId, bool, [f32; 2])>,
    /// The line whose bend handle is dragged, and the bend it shows.
    bend: Option<(ConnectionId, Option<[f32; 2]>)>,
}

impl PickPreview {
    /// Where shape `id` shows, from where it is placed now.
    pub fn shape(&self, id: ShapeId, placed: Placed) -> Placed {
        if self.picked.shapes().contains(&id) {
            self.xform.placed(placed)
        } else {
            placed
        }
    }

    /// The end of line `id` as it shows, with a free end carried by the drag.
    /// `origin` is where the line's anchor resolves.
    pub fn line_end(&self, id: ConnectionId, end: End, origin: PagePoint, from_end: bool) -> End {
        if let Some((line, from, to)) = self.end
            && line == id
            && from == from_end
        {
            return End {
                at: EndAt::Free {
                    at: PagePoint::new(to[0], to[1]).from(origin),
                },
                head: end.head,
            };
        }
        match end.at {
            EndAt::Free { at } if self.picked.lines().contains(&id) => {
                let page = origin.offset(at).coords();
                let moved = self.xform.point(page);
                End {
                    at: EndAt::Free {
                        at: PagePoint::new(moved[0], moved[1]).from(origin),
                    },
                    head: end.head,
                }
            }
            _ => end,
        }
    }

    /// The bend line `id` shows: the one its handle is dragged to, or its
    /// own carried round by a turn or a resize of the pick.
    pub fn line_bend(&self, id: ConnectionId, bend: Option<[f32; 2]>) -> Option<[f32; 2]> {
        match self.bend {
            Some((line, dragged)) if line == id => dragged,
            _ if self.picked.lines().contains(&id) => bend.map(|bend| self.xform.vector(bend)),
            _ => bend,
        }
    }

    /// The strokes the drag carries.
    pub fn carries_stroke(&self, id: StrokeId) -> bool {
        self.picked.strokes().contains(&id)
    }

    pub fn xform(&self) -> Xform {
        self.xform
    }
}

/// A shape's box on the page in `frame`, or `None` while its text isn't
/// placed.
pub fn placed_shape(frame: &Frame, shape: &Shape) -> Option<Placed> {
    let origin = ink::origin_of(frame, shape.anchor())?;
    let [x, y] = origin.at.offset(shape.at()).coords();
    Some(Placed {
        at: [x, y],
        size: shape.size(),
        angle: shape.angle(),
    })
}

fn rect_of([l, t, r, b]: [f32; 4]) -> Option<PageRect> {
    PageRect::around([PagePoint::new(l, t), PagePoint::new(r, b)])
}

/// A handle of the frame around a pick.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Grip {
    /// A corner, clockwise from the top left.
    Corner(usize),
    /// The middle of a side, clockwise from the top.
    Side(usize),
    Turn,
    /// One end of a lone line, `true` for its start.
    End(ConnectionId, bool),
    /// The middle of a lone line, which bends it.
    Bend(BendGrip),
}

/// A lone line's bend handle, in page units.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct BendGrip {
    pub id: ConnectionId,
    /// The middle of its two ends, which its bend is measured from.
    pub mid: [f32; 2],
    /// Where the handle sits: the point the line bends through.
    pub knee: [f32; 2],
    /// Where the handle sits once the line is straight again.
    pub rest: [f32; 2],
    /// Where the handle shows and takes a press: on the knee, or just above
    /// the label when the line has one, so it never covers the words.
    pub at: [f32; 2],
}

/// The handle of the frame nearest a press, dragged.
#[derive(Clone, PartialEq, Debug)]
pub struct PickDrag {
    picked: Picked,
    grip: Grip,
    start: PageRect,
    from: PagePoint,
    to: PagePoint,
    shift: bool,
}

impl PickDrag {
    fn xform(&self) -> Xform {
        let [l, t, r, b] = edges(self.start);
        let ([fx, fy], [tx, ty]) = (self.from.coords(), self.to.coords());
        let (cx, cy) = ((l + r) / 2., (t + b) / 2.);
        let scale = |pivot: [f32; 2], along_x: bool, along_y: bool, shift: bool| {
            let ratio = |to: f32, from: f32, pivot: f32| {
                let span = from - pivot;
                if span.abs() < 0.001 {
                    return 1.;
                }
                let ratio = (to - pivot) / span;
                if ratio.abs() < 0.05 {
                    0.05f32.copysign(ratio)
                } else {
                    ratio
                }
            };
            let mut sx = if along_x { ratio(tx, fx, pivot[0]) } else { 1. };
            let mut sy = if along_y { ratio(ty, fy, pivot[1]) } else { 1. };
            if shift && along_x && along_y {
                let most = sx.abs().max(sy.abs());
                sx = most.copysign(sx);
                sy = most.copysign(sy);
            }
            Xform::Scale { pivot, sx, sy }
        };
        match self.grip {
            Grip::Corner(0) => scale([r, b], true, true, self.shift),
            Grip::Corner(1) => scale([l, b], true, true, self.shift),
            Grip::Corner(2) => scale([l, t], true, true, self.shift),
            Grip::Corner(_) => scale([r, t], true, true, self.shift),
            Grip::Side(0) => scale([cx, b], false, true, false),
            Grip::Side(1) => scale([l, cy], true, false, false),
            Grip::Side(2) => scale([cx, t], false, true, false),
            Grip::Side(_) => scale([r, cy], true, false, false),
            Grip::Turn => {
                let turn = |[x, y]: [f32; 2]| (y - cy).atan2(x - cx);
                let angle = turn([tx, ty]) - turn([fx, fy]);
                let step = std::f32::consts::PI / 12.;
                Xform::Turn {
                    pivot: [cx, cy],
                    angle: if self.shift {
                        (angle / step).round() * step
                    } else {
                        angle
                    },
                }
            }
            Grip::End(..) | Grip::Bend(_) => Xform::Move([0., 0.]),
        }
    }
}

fn edges(rect: PageRect) -> [f32; 4] {
    let [l, t] = rect.origin().coords();
    [
        l,
        t,
        l + f32::from(rect.width()),
        t + f32::from(rect.height()),
    ]
}

/// The frame painted around a pick, in page units.
pub struct PickFrame {
    pub rect: PageRect,
    /// Whether it may be turned: only drawings may, and no text or image.
    pub turns: bool,
    /// A lone line shows its two ends instead of a frame's handles.
    pub ends: Option<(ConnectionId, [f32; 2], [f32; 2])>,
    /// And the handle at its middle that bends it, unless it is elbowed.
    pub bend: Option<BendGrip>,
}

/// One copied object of the clipboard, placed from the corner of what was
/// copied.
#[derive(Clone)]
pub struct Clip {
    /// Each box, where it sits from the copy's corner, and its paint order.
    boxes: Vec<(BoxId, [f32; 2], u64)>,
    strokes: Vec<ClipStroke>,
    shapes: Vec<ClipShape>,
    lines: Vec<ClipLine>,
    /// The copy's size, which a paste centres on the pointer.
    size: [f32; 2],
    /// The note it was copied from and where its corner was there, which
    /// a paste there with the pointer off the view lands beside.
    from: (SpaceId, PagePoint),
    /// How many times it has been pasted beside what it copies, so each
    /// paste lands a step further on.
    pasted: u32,
}

#[derive(Clone)]
struct ClipStroke {
    order: u64,
    points: Vec<[f32; 2]>,
    width: flumen_model::InkWidth,
    color: flumen_model::InkColor,
    look: StrokeLook,
    group: Option<u32>,
}

#[derive(Clone)]
struct ClipShape {
    order: u64,
    source: ShapeId,
    kind: ShapeKind,
    at: [f32; 2],
    size: [f32; 2],
    angle: f32,
    look: Look,
    title: String,
    group: Option<u32>,
}

#[derive(Clone)]
struct ClipLine {
    order: u64,
    from: End,
    to: End,
    line: LineStyle,
    look: Look,
    bend: Option<[f32; 2]>,
    group: Option<u32>,
}

thread_local! {
    /// The drawing `Ctrl+C` copied last, in every note of the window.
    static CLIP: RefCell<Option<Clip>> = const { RefCell::new(None) };
    /// The look `Ctrl+Alt+C` copied last.
    static STYLE: RefCell<Option<Look>> = const { RefCell::new(None) };
}

/// Counts what went into `CLIP`, so a picture still being read for the
/// clipboard can tell that something newer was copied.
static COPIES: AtomicU64 = AtomicU64::new(0);

/// Puts `clip` in `CLIP`, and returns the turn it is.
fn keep(clip: Clip) -> u64 {
    CLIP.with(|slot| *slot.borrow_mut() = Some(clip));
    COPIES.fetch_add(1, Ordering::Relaxed) + 1
}

/// Whether what `keep` gave `turn` for is still the last thing copied.
pub(super) fn still_last(turn: u64) -> bool {
    COPIES.load(Ordering::Relaxed) == turn
}

/// The room "Frame selection" leaves around what it frames, in page units.
const FRAME_PAD: f32 = 24.;

/// About how wide a frame's title shows, in page units, which a press on it
/// is measured against: the label's glyphs average a little over half its
/// size.
fn title_width(title: &str) -> Pixels {
    FRAME_TITLE_SIZE * 0.56 * title.chars().count() as f32
}

/// What another app gets for `clip`: its boxes' text in paint order, a
/// blank line between boxes, or the mark alone for a drawing.
fn clip_text(doc: &Document, clip: &Clip) -> String {
    let mut boxes = clip.boxes.clone();
    boxes.sort_by_key(|(_, _, order)| *order);
    let text = boxes
        .iter()
        .filter_map(|(id, ..)| {
            let lines: Vec<&str> = doc
                .box_blocks(*id)?
                .filter_map(|ix| doc.get(ix).map(|block| block.text()))
                .collect();
            Some(lines.join("\n"))
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    match text.trim().is_empty() {
        true => CLIP_MARK.into(),
        false => text,
    }
}

/// Numbers the groups among `groups`, so copies of one group share a new one.
fn group_number(numbers: &mut HashMap<GroupId, u32>, group: Option<GroupId>) -> Option<u32> {
    let next = numbers.len() as u32;
    group.map(|group| *numbers.entry(group).or_insert(next))
}

impl DocumentEditor {
    /// What is picked now: the shape or line just drawn, the pointer's pick
    /// on a note space, or the lasso's on a note page.
    pub(super) fn pick_now(&self) -> Option<Picked> {
        if let Some(fresh) = self.draw.as_ref().and_then(|draw| draw.fresh.clone()) {
            return Some(fresh);
        }
        match &self.canvas {
            Some(canvas) => match &canvas.pointer {
                Pointer::Selected { picked } | Pointer::Moving { picked, .. } => {
                    Some(picked.clone())
                }
                Pointer::Line { id } => Picked::of_lines([*id]),
                _ => None,
            },
            None => self
                .draw
                .as_ref()?
                .gesture
                .picked()
                .and_then(Picked::of_ink),
        }
    }

    /// The pick as an edit's selection: what is picked on a note space, the
    /// caret on a note page.
    fn pick_selected(&self) -> Selected {
        match self.canvas {
            Some(_) => self.canvas_selected(),
            None => self.selection.map_or(Selected::Nothing, Selected::Text),
        }
    }

    /// The drag carrying the pick, while there is one.
    pub(super) fn pick_preview(&self, _cx: &App) -> Option<PickPreview> {
        if let Some(drag) = &self.pick_drag {
            let end = match drag.grip {
                Grip::End(id, from) => Some((id, from, drag.to.coords())),
                _ => None,
            };
            return Some(PickPreview {
                picked: drag.picked.clone(),
                xform: drag.xform(),
                end,
                bend: self.drag_bend(drag),
            });
        }
        let picked = self.pick_now()?;
        let by = match self.canvas.as_ref().map(|canvas| &canvas.pointer) {
            Some(Pointer::Moving { from, to, .. }) => to.from(*from),
            Some(_) => return None,
            None => self.draw.as_ref()?.gesture.shift(),
        };
        (by != [0., 0.]).then_some(PickPreview {
            picked,
            xform: Xform::Move(by),
            end: None,
            bend: None,
        })
    }

    /// The bend a dragged bend handle gives its line: through where the
    /// handle is now, or none when it is back by the line's straight middle.
    fn drag_bend(&self, drag: &PickDrag) -> Option<(ConnectionId, Option<[f32; 2]>)> {
        let Grip::Bend(grip) = drag.grip else {
            return None;
        };
        let [dx, dy] = drag.to.from(drag.from);
        let through = [grip.knee[0] + dx, grip.knee[1] + dy];
        let reach = f32::from(self.view.page_length(px(STRAIGHTEN_REACH)));
        let near = |[x, y]: [f32; 2]| (through[0] - x).hypot(through[1] - y) <= reach;
        let bend = (!near(grip.mid) && !near(grip.rest))
            .then(|| [through[0] - grip.mid[0], through[1] - grip.mid[1]]);
        Some((grip.id, bend))
    }

    /// The box around `picked` in `frame`, as the drag carrying it shows it.
    pub(super) fn pick_rect(
        &self,
        frame: &Frame,
        picked: &Picked,
        preview: Option<&PickPreview>,
        cx: &App,
    ) -> Option<PageRect> {
        let doc = self.document(cx);
        let mut all: Option<PageRect> = None;
        let mut add = |rect: PageRect| {
            all = Some(all.map_or(rect, |all| all.union(rect)));
        };
        let carried = |rect: PageRect| match preview {
            Some(preview) => {
                let [l, t, r, b] = edges(rect);
                let corners = [[l, t], [r, t], [r, b], [l, b]]
                    .map(|corner| preview.xform.point(corner))
                    .map(|[x, y]| PagePoint::new(x, y));
                PageRect::around(corners).unwrap_or(rect)
            }
            None => rect,
        };
        // A move places the boxes it carries where they show, so the frame
        // already has them, and the ink on their text, moved: carried again
        // they would count twice and stretch the box around the pick.
        let placed_moved = matches!(
            self.canvas.as_ref().map(|canvas| &canvas.pointer),
            Some(Pointer::Moving { .. })
        );
        for column in frame.boxes() {
            if picked.boxes().contains(&column.id) {
                let rect = PageRect::of(column.touch());
                add(if placed_moved { rect } else { carried(rect) });
            }
        }
        for id in picked.strokes() {
            if let Some(stroke) = doc.stroke(*id)
                && let Some(origin) = ink::origin_of(frame, stroke.anchor())
            {
                let rect = ink::reach(stroke, origin.at);
                let on_box = matches!(origin.on, InkOn::Box(ix)
                    if picked.boxes().contains(&frame.boxes()[ix].id));
                add(if placed_moved && on_box {
                    rect
                } else {
                    carried(rect)
                });
            }
        }
        for id in picked.shapes() {
            if let Some(shape) = doc.shape(*id)
                && let Some(placed) = placed_shape(frame, shape)
            {
                let placed = preview.map_or(placed, |preview| preview.shape(*id, placed));
                if let Some(rect) = rect_of(placed.bounds()) {
                    add(rect);
                }
            }
        }
        if !picked.lines().is_empty() {
            for line in self.lines_now(frame, cx).iter() {
                if picked.lines().contains(&line.id)
                    && let Some(rect) = rect_of(line.drawn.bounds)
                {
                    add(rect);
                }
            }
        }
        all
    }

    /// The frame to paint around the pick.
    pub(super) fn pick_frame(&self, frame: &Frame, cx: &App) -> Option<PickFrame> {
        // Boxes alone keep the handles a box has always had.
        let picked = self.pick_now().filter(|picked| !picked.only_boxes())?;
        let preview = self.pick_preview(cx);
        let rect = self.pick_rect(frame, &picked, preview.as_ref(), cx)?;
        let lone = picked.lone_line().and_then(|id| {
            let lines = self.lines_now(frame, cx);
            let line = lines.iter().find(|line| line.id == id)?;
            Some((id, line.drawn.clone()))
        });
        let ends = lone
            .as_ref()
            .map(|(id, drawn)| (*id, drawn.start(), drawn.end()));
        let doc = self.document(cx);
        let bend = lone.and_then(|(id, drawn)| {
            let line = doc.connection(id)?;
            let lift = match line.label().is_empty() {
                true => 0.,
                // The label is in canvas units, the gap above it on screen.
                false => {
                    f32::from(super::surface::LINE_LABEL_HEIGHT) / 2.
                        + f32::from(self.view.page_length(px(BEND_ABOVE_LABEL)))
                }
            };
            super::connect::bends(line.line()).then(|| BendGrip {
                id,
                mid: super::connect::chord_middle(drawn.start(), drawn.end()),
                knee: drawn.knee,
                rest: drawn.rest,
                at: [drawn.knee[0], drawn.knee[1] - lift],
            })
        });
        let framed = picked
            .shapes()
            .iter()
            .any(|id| doc.shape(*id).is_some_and(|shape| shape.kind().is_frame()));
        // Everything picked turns: shapes, lines, and ink about the pick's
        // centre, and a box's text and an image travel round it upright,
        // as text has no angle.
        Some(PickFrame {
            rect,
            turns: !framed,
            ends,
            bend,
        })
    }

    /// The handle under `at`, if the pick shows one there.
    fn grip_at(&self, frame: &Frame, at: PagePoint, cx: &App) -> Option<Grip> {
        let shown = self.pick_frame(frame, cx)?;
        let reach = f32::from(self.view.page_length(px(GRIP_REACH)));
        let [x, y] = at.coords();
        let near = |[gx, gy]: [f32; 2]| (gx - x).hypot(gy - y) <= reach;
        if let Some((id, start, end)) = shown.ends {
            return match (near(start), near(end)) {
                (true, _) => Some(Grip::End(id, true)),
                (_, true) => Some(Grip::End(id, false)),
                _ => shown.bend.filter(|bend| near(bend.at)).map(Grip::Bend),
            };
        }
        let [l, t, r, b] = edges(shown.rect);
        let (cx_, cy) = ((l + r) / 2., (t + b) / 2.);
        let above = f32::from(self.view.page_length(px(TURN_GAP)));
        if shown.turns && near([cx_, t - above]) {
            return Some(Grip::Turn);
        }
        // A press well inside the frame moves the pick.
        let inset = f32::from(self.view.page_length(px(GRIP_INSIDE)));
        if x > l + inset && x < r - inset && y > t + inset && y < b - inset {
            return None;
        }
        if let Some(corner) = [[l, t], [r, t], [r, b], [l, b]].into_iter().position(near) {
            return Some(Grip::Corner(corner));
        }
        [[cx_, t], [r, cy], [cx_, b], [l, cy]]
            .into_iter()
            .position(near)
            .map(Grip::Side)
    }

    /// The cursor over a handle of the pick.
    pub(super) fn grip_cursor(
        &self,
        frame: &Frame,
        at: PagePoint,
        cx: &App,
    ) -> Option<CursorStyle> {
        if let Some(drag) = &self.pick_drag {
            return Some(grip_cursor(drag.grip));
        }
        self.grip_at(frame, at, cx).map(grip_cursor)
    }

    /// A press on a handle of the pick starts dragging it. True when it did.
    pub(super) fn press_grip(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(picked) = self.pick_now() else {
            return false;
        };
        let frame = self.fresh_frame(window, cx);
        let at = self.view.to_page(event.position);
        let Some(grip) = self.grip_at(&frame, at, cx) else {
            return false;
        };
        // A double click on a bent line's middle straightens it. On a line
        // that runs straight it does what a double click on a line does.
        if let Grip::Bend(bend) = grip
            && event.click_count >= 2
        {
            let bent = self
                .document(cx)
                .connection(bend.id)
                .is_some_and(|line| line.bend().is_some());
            if !bent {
                return false;
            }
            let edit = Edit::BendLine {
                id: bend.id,
                bend: None,
            };
            self.edit_ink(edit, window, cx);
            return true;
        }
        let Some(start) = self.pick_rect(&frame, &picked, None, cx) else {
            return false;
        };
        self.pick_drag = Some(PickDrag {
            picked,
            grip,
            start,
            from: at,
            to: at,
            shift: event.modifiers.shift,
        });
        cx.notify();
        true
    }

    /// Follows a handle with the button down. True while one is dragged.
    pub(super) fn drag_grip(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.pick_drag.is_none() {
            return false;
        }
        if event.pressed_button != Some(gpui::MouseButton::Left) {
            self.release_grip(window, cx);
            return true;
        }
        let at = self.view.to_page(event.position);
        let Some((picked, grip)) = self.pick_drag.as_ref().map(|d| (d.picked.clone(), d.grip))
        else {
            return true;
        };
        let moves = match grip {
            Grip::Corner(_) => [true, true],
            Grip::Side(0 | 2) => [false, true],
            Grip::Side(_) => [true, false],
            Grip::Turn | Grip::End(..) | Grip::Bend(_) => [false, false],
        };
        let at = self.snapped_handle(&picked, at, moves, event.modifiers.alt, cx);
        if let Some(drag) = &mut self.pick_drag {
            drag.to = at;
            drag.shift = event.modifiers.shift;
        }
        if moves != [false, false]
            && let Some(drag) = &self.pick_drag
        {
            let xform = drag.xform();
            let [l, t, r, b] = edges(drag.start);
            let corners = [[l, t], [r, b]].map(|corner| xform.point(corner));
            let rect = [
                corners[0][0].min(corners[1][0]),
                corners[0][1].min(corners[1][1]),
                corners[0][0].max(corners[1][0]),
                corners[0][1].max(corners[1][1]),
            ];
            self.guide_rect(rect);
        }
        cx.notify();
        true
    }

    /// The button comes up on a dragged handle: the resize, turn, or new end
    /// of a line is kept as one undo step. True when a handle was dragged.
    pub(super) fn release_grip(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(drag) = self.pick_drag.take() else {
            return false;
        };
        self.end_snap();
        cx.notify();
        if drag.from == drag.to {
            return true;
        }
        match drag.grip {
            Grip::End(id, from_end) => self.drop_line_end(id, from_end, drag.to, window, cx),
            Grip::Bend(_) => {
                if let Some((id, bend)) = self.drag_bend(&drag)
                    && self.document(cx).connection(id).map(|line| line.bend()) != Some(bend)
                {
                    self.edit_ink(Edit::BendLine { id, bend }, window, cx);
                }
            }
            _ => self.commit_xform(&drag.picked, drag.xform(), window, cx),
        }
        true
    }

    /// Drops one end of a line at `at`: on the shape or box under it, at the
    /// side nearest, or free there.
    fn drop_line_end(
        &mut self,
        id: ConnectionId,
        from_end: bool,
        at: PagePoint,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let frame = self.fresh_frame(window, cx);
        let doc = self.document(cx);
        let Some(line) = doc.connection(id) else {
            return;
        };
        let (anchor, from, to) = (line.anchor(), line.from().at, line.to().at);
        let Some(origin) = ink::origin_of(&frame, anchor) else {
            return;
        };
        let other = if from_end { to } else { from };
        let target = self.end_target(&frame, at, other, cx);
        let dropped = target.unwrap_or(EndAt::Free {
            at: at.from(origin.at),
        });
        let (from, to) = if from_end {
            (dropped, to)
        } else {
            (from, dropped)
        };
        let placement = LinePlacement {
            id,
            anchor,
            from,
            to,
            bend: line.bend(),
        };
        self.edit_ink(place_lines(vec![placement]), window, cx);
    }

    /// What a line's end dropped at `at` lands on, leaving out what its other
    /// end sits on.
    fn end_target(&self, frame: &Frame, at: PagePoint, other: EndAt, cx: &App) -> Option<EndAt> {
        // The topmost box or shape under the end, by the one paint order.
        let doc = self.document(cx);
        let spot = at.coords();
        let shape = doc
            .shapes()
            .filter(|shape| !matches!(other, EndAt::Shape { shape: id, .. } if id == shape.id()))
            .filter_map(|shape| {
                let placed = placed_shape(frame, shape)?;
                placed.holds(shape.kind(), spot, 8.).then(|| {
                    let end = EndAt::Shape {
                        shape: shape.id(),
                        side: placed.nearest_side(spot),
                    };
                    (shape.seq(), end)
                })
            })
            .max_by_key(|(seq, _)| *seq);
        let column = frame
            .boxes()
            .iter()
            .filter(|column| {
                PageRect::of(column.touch()).grow(8.).contains(at)
                    && !matches!(other, EndAt::Box { textbox, .. } if textbox == column.id)
            })
            .max_by_key(|column| column.seq)
            .map(|column| {
                let side =
                    super::connect::nearest_side(super::connect::edges(column.touch()), spot);
                let end = EndAt::Box {
                    textbox: column.id,
                    side,
                };
                (column.seq, end)
            });
        match (shape, column) {
            (Some(shape), Some(column)) => Some(if shape.0 > column.0 {
                shape.1
            } else {
                column.1
            }),
            (shape, column) => shape.or(column).map(|(_, end)| end),
        }
    }

    /// Gives `picked` the place `xform` takes it to, as one undo step.
    pub(super) fn commit_xform(
        &mut self,
        picked: &Picked,
        xform: Xform,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let frame = self.fresh_frame(window, cx);
        let doc = self.document(cx);
        let drawable = |at: PagePoint| match self.canvas {
            Some(_) => Drawable::Canvas,
            None => Drawable::Sheet(frame.sheet_near(at)),
        };
        let mut boxes = vec![];
        let mut resized = vec![];
        for id in picked.boxes() {
            let Some(textbox) = doc.textbox(*id) else {
                continue;
            };
            // A turn carries a box by its centre, so it stays upright where
            // its middle lands.
            let [x, y] = match xform {
                Xform::Turn { .. } => {
                    let height = frame
                        .boxes()
                        .iter()
                        .find(|column| column.id == *id)
                        .map_or(0., |column| f32::from(column.bounds.size.height));
                    let [ox, oy] = textbox.origin();
                    let half = [textbox.width() / 2., height / 2.];
                    let [cx_, cy] = xform.point([ox + half[0], oy + half[1]]);
                    [cx_ - half[0], cy - half[1]]
                }
                _ => xform.point(textbox.origin()),
            };
            boxes.push(BoxPlacement {
                id: *id,
                origin: [x, y],
            });
            if let Xform::Scale { sx, sy, .. } = xform {
                // A least height scales as the width does; the text still
                // sets a box that keeps none.
                resized.push(Edit::ResizeBox {
                    id: *id,
                    width: textbox.width() * sx.abs(),
                    height: textbox.min_height().map(|h| Some(h * sy.abs())),
                });
            }
        }
        let mut strokes = vec![];
        for id in picked.strokes() {
            let Some(stroke) = doc.stroke(*id) else {
                continue;
            };
            let Some(origin) = ink::origin_of(&frame, stroke.anchor()) else {
                continue;
            };
            // Ink on a picked box's text rides the box.
            let rides = matches!(origin.on, InkOn::Box(ix)
                if picked.boxes().contains(&frame.boxes()[ix].id));
            if rides {
                continue;
            }
            let points: Vec<PagePoint> = stroke
                .points()
                .iter()
                .map(|p| origin.at.offset(*p).coords())
                .map(|p| xform.point(p))
                .map(|[x, y]| PagePoint::new(x, y))
                .collect();
            let on = drawable(points[0]);
            if let Some((anchor, points)) = ink::anchor(&frame, on, &points) {
                strokes.push(StrokePlacement {
                    id: *id,
                    anchor,
                    points,
                });
            }
        }
        let mut shapes = vec![];
        for id in picked.shapes() {
            let Some(shape) = doc.shape(*id) else {
                continue;
            };
            let Some(placed) = placed_shape(&frame, shape) else {
                continue;
            };
            let placed = xform.placed(placed);
            let Some(rect) = rect_of(placed.bounds()) else {
                continue;
            };
            let [cx_, cy] = placed.centre();
            let on = drawable(PagePoint::new(cx_, cy));
            let Some((anchor, origin)) = ink::anchor_box(&frame, on, rect) else {
                continue;
            };
            shapes.push(ShapePlacement {
                id: *id,
                anchor,
                at: PagePoint::new(placed.at[0], placed.at[1]).from(origin),
                size: placed.size,
                angle: placed.angle,
            });
        }
        let mut lines = vec![];
        for id in picked.lines() {
            let Some(line) = doc.connection(*id) else {
                continue;
            };
            let Some(origin) = ink::origin_of(&frame, line.anchor()) else {
                continue;
            };
            let moved = |end: EndAt| match end {
                EndAt::Free { at } => {
                    let [x, y] = xform.point(origin.at.offset(at).coords());
                    Some(PagePoint::new(x, y))
                }
                _ => None,
            };
            let (from, to) = (moved(line.from().at), moved(line.to().at));
            let spots: Vec<PagePoint> = [from, to].into_iter().flatten().collect();
            let anchor_origin = match PageRect::around(spots.iter().copied()) {
                Some(rect) => ink::anchor_box(&frame, drawable(spots[0]), rect),
                None => Some((line.anchor(), origin.at)),
            };
            let Some((anchor, at)) = anchor_origin else {
                continue;
            };
            let free = |spot: Option<PagePoint>, end: EndAt| match spot {
                Some(spot) => EndAt::Free { at: spot.from(at) },
                None => end,
            };
            lines.push(LinePlacement {
                id: *id,
                anchor,
                from: free(from, line.from().at),
                to: free(to, line.to().at),
                bend: line.bend().map(|bend| xform.vector(bend)),
            });
        }
        let mut edits = vec![Edit::PlaceObjects {
            boxes,
            strokes,
            shapes,
            lines,
        }];
        edits.extend(resized);
        let selected = self.pick_selected();
        self.edit_ink(Edit::Many { edits, selected }, window, cx);
    }

    /// What the pointer lands on among what is drawn, the newest first: a
    /// line, a stroke, a shape's outline, or the inside of a filled shape.
    /// `strokes` also looks at the ink, which a hover skips.
    pub(super) fn drawn_at(
        &mut self,
        frame: &Frame,
        at: PagePoint,
        strokes: bool,
        cx: &App,
    ) -> Option<Hit> {
        self.top_drawn_at(frame, at, strokes, false, cx)
            .map(|(_, hit)| hit)
    }

    /// The newest frame whose edge or title is under `at`, and whether it is
    /// the title. A frame's inside is the canvas under it, which a press
    /// goes through.
    pub(super) fn frame_at(
        &self,
        frame: &Frame,
        at: PagePoint,
        cx: &App,
    ) -> Option<(ShapeId, bool)> {
        let reach = f32::from(self.view.page_length(px(HIT_REACH)));
        let spot = at.coords();
        let doc = self.document(cx);
        doc.shapes()
            .filter(|shape| shape.kind().is_frame())
            .filter_map(|shape| {
                let placed = placed_shape(frame, shape)?;
                let rect = rect_of(placed.bounds())?;
                let band = surface::frame_title_band(rect.bounds(), title_width(shape.title()));
                let title = band.contains(&point(px(spot[0]), px(spot[1])));
                let edge = placed.on_outline(ShapeKind::Frame, spot, reach);
                (title || edge).then_some((shape.seq(), shape.id(), title))
            })
            .max_by_key(|(seq, ..)| *seq)
            .map(|(_, id, title)| (id, title))
    }

    /// The newest shape, other than a frame, whose inside holds `at`, filled
    /// or not, with its place in the paint order.
    pub(super) fn shape_inside(
        &self,
        frame: &Frame,
        at: PagePoint,
        cx: &App,
    ) -> Option<(u64, ShapeId)> {
        self.document(cx)
            .shapes()
            .filter(|shape| !shape.kind().is_frame())
            .filter_map(|shape| {
                let placed = placed_shape(frame, shape)?;
                let inside = placed.holds(shape.kind(), at.coords(), 0.);
                inside.then_some((shape.seq(), shape.id()))
            })
            .max_by_key(|(seq, _)| *seq)
    }

    /// The frames as the canvas paints them, where a drag in progress
    /// carries them, oldest first.
    pub(super) fn frames_now(&self, frame: &Frame, theme: &Theme, cx: &App) -> Vec<FramePaint> {
        let doc = self.document(cx);
        let preview = self.pick_preview(cx);
        let renaming = self.renaming_frame();
        let mut frames: Vec<(u64, FramePaint)> = doc
            .shapes()
            .filter(|shape| shape.kind().is_frame())
            .filter_map(|shape| {
                let placed = placed_shape(frame, shape)?;
                let placed = preview
                    .as_ref()
                    .map_or(placed, |preview| preview.shape(shape.id(), placed));
                let rect = rect_of(placed.bounds())?;
                let look = shape.look();
                let alpha = f32::from(look.opacity) / 100.;
                let inside = |color| theme.ink(color).opacity(alpha * FRAME_FILL_ALPHA);
                let size = [rect.width(), rect.height()].map(f32::from);
                let fill = match look.fill {
                    Fill::None => surface::frame_tint(look, theme),
                    _ => Some(match look.shown_gradient() {
                        Some(g) => {
                            surface::gradient(g.dir, size, inside(look.fill_color), inside(g.to))
                        }
                        None => inside(look.fill_color).into(),
                    }),
                };
                Some((
                    shape.seq(),
                    FramePaint {
                        rect: rect.bounds(),
                        title: shape.title().to_owned().into(),
                        edge: theme.ink(look.stroke).opacity(alpha),
                        fill,
                        renaming: renaming == Some(shape.id()),
                    },
                ))
            })
            .collect();
        frames.sort_by_key(|(seq, _)| *seq);
        frames.into_iter().map(|(_, paint)| paint).collect()
    }

    /// Puts a frame around what is picked, with room to spare, and picks
    /// the frame. A note space only.
    pub(super) fn frame_pick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.document(cx).layout() != Layout::Canvas {
            return;
        }
        let Some(picked) = self.pick_now() else {
            return;
        };
        let frame = self.fresh_frame(window, cx);
        let Some(rect) = self.pick_rect(&frame, &picked, None, cx) else {
            return;
        };
        let rect = rect.grow(FRAME_PAD);
        let edit = Edit::AddShape(NewShape {
            kind: ShapeKind::Frame,
            anchor: InkAnchor::Canvas { origin: [0., 0.] },
            at: rect.origin().coords(),
            size: [f32::from(rect.width()), f32::from(rect.height())],
            angle: 0.,
            look: Look::frame(),
            title: FRAME_TITLE.to_owned(),
        });
        if let Some(framed) = self.adding(edit, window, cx) {
            self.hold_pick(framed, cx);
        }
    }

    /// The topmost thing drawn under the pointer, as `drawn_at` finds it,
    /// with its place in the paint order.
    /// `locked` also looks at what is locked, which only a right press
    /// reaches.
    pub(super) fn top_drawn_at(
        &mut self,
        frame: &Frame,
        at: PagePoint,
        strokes: bool,
        locked: bool,
        cx: &App,
    ) -> Option<(u64, Hit)> {
        let reach = f32::from(self.view.page_length(px(HIT_REACH)));
        let spot = at.coords();
        let doc = self.library.read(cx).shown(self.space)?;
        let mut best: Option<(u64, Hit)> = None;
        let mut offer = |seq: u64, hit: Hit| {
            if best.is_none_or(|(top, _)| seq >= top) {
                best = Some((seq, hit));
            }
        };
        let shapes = doc
            .shapes()
            .filter(|shape| !shape.kind().is_frame())
            .filter(|shape| locked || !shape.locked());
        for shape in shapes {
            let Some(placed) = placed_shape(frame, shape) else {
                continue;
            };
            let [l, t, r, b] = placed.bounds();
            if spot[0] < l - reach
                || spot[0] > r + reach
                || spot[1] < t - reach
                || spot[1] > b + reach
            {
                continue;
            }
            let filled = shape.look().fill != flumen_model::Fill::None;
            let on = placed.on_outline(shape.kind(), spot, reach)
                || (filled && placed.holds(shape.kind(), spot, 0.));
            if on {
                offer(shape.seq(), Hit::Shape(shape.id()));
            }
        }
        for line in self.lines_now(frame, cx).iter() {
            let [l, t, r, b] = line.drawn.bounds;
            let near = spot[0] >= l - reach
                && spot[0] <= r + reach
                && spot[1] >= t - reach
                && spot[1] <= b + reach;
            let open = locked || doc.connection(line.id).is_none_or(|line| !line.locked());
            if open && near && super::connect::distance_to(&line.drawn.samples, spot) <= reach {
                offer(line.seq, Hit::Line(line.id));
            }
        }
        if strokes {
            for stroke in doc.strokes().filter(|stroke| locked || !stroke.locked()) {
                let Some(origin) = ink::origin_of(frame, stroke.anchor()) else {
                    continue;
                };
                let rect = ink::reach(stroke, origin.at).grow(reach);
                if !rect.contains(at) {
                    continue;
                }
                let from = at.from(origin.at);
                if ink::touches(
                    stroke.points(),
                    from,
                    from,
                    reach + ink::drawn_width(stroke) / 2.,
                ) {
                    offer(stroke.seq(), Hit::Stroke(stroke.id()));
                }
            }
        }
        best
    }

    /// `hit` with everything grouped with it.
    pub(super) fn pick_of_hit(&self, hit: Hit, cx: &App) -> Option<Picked> {
        let doc = self.document(cx);
        let group = match hit {
            Hit::Shape(id) => doc.shape(id)?.group(),
            Hit::Stroke(id) => doc.stroke(id)?.group(),
            Hit::Line(id) => doc.connection(id)?.group(),
        };
        match group {
            Some(group) => Some(members(doc, group)),
            None => Picked::with(
                BTreeSet::new(),
                match hit {
                    Hit::Stroke(id) => BTreeSet::from([id]),
                    _ => BTreeSet::new(),
                },
                match hit {
                    Hit::Shape(id) => BTreeSet::from([id]),
                    _ => BTreeSet::new(),
                },
                match hit {
                    Hit::Line(id) => BTreeSet::from([id]),
                    _ => BTreeSet::new(),
                },
            ),
        }
    }

    /// `picked` with the whole of every group it touches.
    /// What is locked stays out, unless all of it is.
    pub(super) fn with_groups(&self, picked: Picked, cx: &App) -> Picked {
        let whole = self.whole_groups(picked, cx);
        whole.clone().unlocked(self.document(cx)).unwrap_or(whole)
    }

    fn whole_groups(&self, picked: Picked, cx: &App) -> Picked {
        let doc = self.document(cx);
        let groups: BTreeSet<GroupId> = picked
            .boxes()
            .iter()
            .filter_map(|id| doc.textbox(*id)?.group())
            .chain(
                picked
                    .strokes()
                    .iter()
                    .filter_map(|id| doc.stroke(*id)?.group()),
            )
            .chain(
                picked
                    .shapes()
                    .iter()
                    .filter_map(|id| doc.shape(*id)?.group()),
            )
            .chain(
                picked
                    .lines()
                    .iter()
                    .filter_map(|id| doc.connection(*id)?.group()),
            )
            .collect();
        groups
            .into_iter()
            .fold(picked, |picked, group| picked.union(members(doc, group)))
    }

    /// The shapes and lines wholly inside `rect`, as a marquee picks them.
    pub(super) fn drawn_in(
        &self,
        frame: &Frame,
        rect: PageRect,
        cx: &App,
    ) -> (BTreeSet<ShapeId>, BTreeSet<ConnectionId>) {
        let doc = self.document(cx);
        let shapes = doc
            .shapes()
            .filter(|shape| {
                placed_shape(frame, shape)
                    .and_then(|placed| rect_of(placed.bounds()))
                    .is_some_and(|bounds| rect.encloses(bounds))
            })
            .map(Shape::id)
            .collect();
        let lines = self
            .lines_now(frame, cx)
            .iter()
            .filter(|line| rect_of(line.drawn.bounds).is_some_and(|b| rect.encloses(b)))
            .map(|line| line.id)
            .collect();
        (shapes, lines)
    }

    /// The shapes and lines with at least half of them inside the lasso's
    /// loop.
    pub(super) fn drawn_in_loop(
        &self,
        frame: &Frame,
        ring: &[PagePoint],
        cx: &App,
    ) -> (BTreeSet<ShapeId>, BTreeSet<ConnectionId>) {
        let doc = self.document(cx);
        let loop_points: Vec<[f32; 2]> = ring.iter().map(|at| at.coords()).collect();
        let shapes = doc
            .shapes()
            .filter(|shape| {
                placed_shape(frame, shape)
                    .is_some_and(|placed| ink::half_inside(&loop_points, placed.bounds()))
            })
            .map(Shape::id)
            .collect();
        let lines = self
            .lines_now(frame, cx)
            .iter()
            .filter(|line| ink::mostly_inside(&loop_points, &line.drawn.samples))
            .map(|line| line.id)
            .collect();
        (shapes, lines)
    }

    /// The box around the shapes and lines the lasso holds on a note page,
    /// which a press inside moves with its strokes.
    pub(super) fn pick_extra(&self, frame: &Frame, cx: &App) -> Option<PageRect> {
        let picked = self.draw.as_ref()?.gesture.picked()?;
        let drawn = Picked::with(
            BTreeSet::new(),
            BTreeSet::new(),
            picked.shapes().iter().copied().collect(),
            picked.lines().iter().copied().collect(),
        )?;
        self.pick_rect(frame, &drawn, None, cx)
    }

    /// The shapes and lines the eraser passing from `from` to `to` touches
    /// go whole when it lifts. Ink is the gesture's own.
    pub(super) fn erase_drawn(
        &mut self,
        frame: &Frame,
        from: PagePoint,
        to: PagePoint,
        radius: f32,
        cx: &App,
    ) {
        let Some(doc) = self.library.read(cx).shown(self.space) else {
            return;
        };
        let (a, b) = (from.coords(), to.coords());
        let touched: Vec<ShapeId> = doc
            .shapes()
            .filter(|shape| {
                placed_shape(frame, shape).is_some_and(|placed| {
                    let steps =
                        (((b[0] - a[0]).hypot(b[1] - a[1]) / radius.max(1.)) as usize).max(1);
                    (0..=steps).any(|k| {
                        let t = k as f32 / steps as f32;
                        let spot = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
                        placed.on_outline(shape.kind(), spot, radius)
                            || (shape.look().fill != flumen_model::Fill::None
                                && placed.holds(shape.kind(), spot, 0.))
                    })
                })
            })
            .map(Shape::id)
            .collect();
        let lines: Vec<ConnectionId> = self
            .lines_now(frame, cx)
            .iter()
            .filter(|line| {
                let samples = &line.drawn.samples;
                [a, b]
                    .iter()
                    .any(|spot| super::connect::distance_to(samples, *spot) <= radius)
            })
            .map(|line| line.id)
            .collect();
        if let Some(draw) = &mut self.draw {
            for id in touched {
                if !draw.erased_shapes.contains(&id) {
                    draw.erased_shapes.push(id);
                }
            }
            for id in lines {
                if !draw.erased_lines.contains(&id) {
                    draw.erased_lines.push(id);
                }
            }
        }
    }

    /// The shapes and lines in view, each with its seq, as `PlacedInk`, with
    /// the shape or line being dragged out on top.
    pub(super) fn placed_drawn(
        &mut self,
        frame: &Frame,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<(u64, PlacedInk)> {
        let preview = self.pick_preview(cx);
        let Some(doc) = self.library.read(cx).shown(self.space) else {
            return Vec::new();
        };
        let erased: (&[ShapeId], &[ConnectionId]) = self
            .draw
            .as_ref()
            .map_or((&[], &[]), |draw| (&draw.erased_shapes, &draw.erased_lines));
        let view = {
            let bounds = self.view.page_bounds();
            [bounds.left(), bounds.top(), bounds.right(), bounds.bottom()].map(f32::from)
        };
        let meets =
            |[l, t, r, b]: [f32; 4]| r >= view[0] && l <= view[2] && b >= view[1] && t <= view[3];
        // Frames paint on their own, under everything, from the overlay.
        let shown: Vec<(&Shape, Placed, InkOn)> = doc
            .shapes()
            .filter(|shape| !erased.0.contains(&shape.id()) && !shape.kind().is_frame())
            .filter_map(|shape| {
                let origin = ink::origin_of(frame, shape.anchor())?;
                let placed = placed_shape(frame, shape)?;
                let carried = preview
                    .as_ref()
                    .is_some_and(|preview| preview.picked.shapes().contains(&shape.id()));
                let placed = preview
                    .as_ref()
                    .map_or(placed, |preview| preview.shape(shape.id(), placed));
                let on = match (carried, origin.on) {
                    (true, InkOn::Sheet(_)) => {
                        let [x, y] = placed.centre();
                        InkOn::Sheet(frame.sheet_near(PagePoint::new(x, y)))
                    }
                    (_, on) => on,
                };
                meets(placed.bounds()).then_some((shape, placed, on))
            })
            .collect();
        let plain = shown.len() > drawn::PLAIN_ABOVE;
        let until = Instant::now() + drawn::SKETCH_BUDGET;
        let mut deferred = false;
        let mut out: Vec<(u64, PlacedInk)> = Vec::with_capacity(shown.len() * 2);
        for (shape, placed, on) in &shown {
            let marks = self
                .shape_cache
                .marks(shape, placed, plain, Some(until), &mut deferred);
            let origin = PagePoint::new(placed.at[0], placed.at[1]);
            push_marks(
                &mut out,
                shape.seq(),
                *on,
                origin,
                &marks,
                &shape.look(),
                placed.size,
                theme,
            );
        }
        if deferred {
            let editor = cx.entity();
            window.on_next_frame(move |_, cx| editor.update(cx, |_, cx| cx.notify()));
        }
        if self.shape_cache.len() > doc.shapes().len() {
            self.shape_cache.retain(|id| doc.shape(id).is_some());
        }
        let picked_line = match self.canvas.as_ref().map(|canvas| &canvas.pointer) {
            Some(Pointer::Line { id }) => Some(*id),
            _ => None,
        };
        for line in self.lines_now(frame, cx).iter() {
            if erased.1.contains(&line.id) || !meets(line.drawn.bounds) {
                continue;
            }
            let color = match picked_line == Some(line.id) {
                true => theme.accent,
                false => theme
                    .ink(line.color)
                    .opacity(f32::from(line.opacity) / 100.),
            };
            out.push((
                line.seq,
                PlacedInk {
                    seq: line.seq,
                    on: line.on,
                    origin: PagePoint::new(0., 0.),
                    mark: InkMark::Path(line.drawn.path.clone()),
                    color,
                    gradient: None,
                },
            ));
        }
        if let Some(draw) = &self.draw
            && let Gesture::Shaping(draft) = &draw.gesture
        {
            self.place_draft(draft, theme, &mut out);
        }
        out
    }

    /// The look a new shape or line drawn now takes.
    fn draft_look(&self) -> Look {
        self.style.look
    }

    /// The shape or line being dragged out, as it would land.
    fn place_draft(&self, draft: &Draft, theme: &Theme, out: &mut Vec<(u64, PlacedInk)>) {
        let look = self.draft_look();
        let top = u64::MAX;
        let on = InkOn::from(draft.on);
        if let Some(kind) = draft.tool.shape() {
            let look = match kind.is_frame() {
                true => Look::frame(),
                false => look,
            };
            let Some(rect) = draft.rect() else {
                return;
            };
            let size = [f32::from(rect.width()), f32::from(rect.height())];
            let sketched = sketch::shape_sketch(kind, size, 0., &look, 7, false);
            let marks = drawn::make_marks(&sketched, &look);
            push_marks(out, top, on, rect.origin(), &marks, &look, size, theme);
            return;
        }
        let end = draft.end();
        let heads = match draft.tool {
            Tool::Arrow => (Head::None, Head::Arrow),
            _ => (Head::None, Head::None),
        };
        let drawn = Drawn::draft_line(
            EndSpot {
                at: draft.from.coords(),
                side: None,
            },
            EndSpot {
                at: end.coords(),
                side: None,
            },
            heads,
            LineLook {
                line: self.style.line,
                width: look.width,
                dash: look.dash,
                rough: look.rough,
                seed: 7,
                bend: None,
            },
        );
        out.push((
            top,
            PlacedInk {
                seq: top,
                on,
                origin: PagePoint::new(0., 0.),
                mark: InkMark::Path(drawn.path.clone()),
                color: theme
                    .ink(look.stroke)
                    .opacity(f32::from(look.opacity) / 100.),
                gradient: None,
            },
        ));
    }

    /// Adds what a finished drag of a shape or line tool drew, and picks it
    /// until the next one is started.
    pub(super) fn add_drafted(
        &mut self,
        draft: Draft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let frame = self.fresh_frame(window, cx);
        let look = self.draft_look();
        let edit = if let Some(kind) = draft.tool.shape() {
            let Some(rect) = draft.rect() else {
                return;
            };
            let Some((anchor, origin)) = ink::anchor_box(&frame, draft.on, rect) else {
                return;
            };
            let (look, title) = match kind.is_frame() {
                true => (Look::frame(), FRAME_TITLE.to_owned()),
                false => (look, String::new()),
            };
            Edit::AddShape(NewShape {
                kind,
                anchor,
                at: rect.origin().from(origin),
                size: [f32::from(rect.width()), f32::from(rect.height())].map(|side| side.max(4.)),
                angle: 0.,
                look,
                title,
            })
        } else {
            let end = draft.end();
            let Some(rect) = PageRect::around([draft.from, end]) else {
                return;
            };
            if draft.from.from(end).iter().all(|v| v.abs() < 4.) {
                return;
            }
            let Some((anchor, origin)) = ink::anchor_box(&frame, draft.on, rect) else {
                return;
            };
            let free = |spot: PagePoint| EndAt::Free {
                at: spot.from(origin),
            };
            let from_at = self
                .end_target(&frame, draft.from, EndAt::Free { at: [0., 0.] }, cx)
                .unwrap_or(free(draft.from));
            let to_at = self
                .end_target(&frame, end, from_at, cx)
                .unwrap_or(free(end));
            Edit::AddLine(NewLine {
                anchor,
                from: End {
                    at: from_at,
                    head: Head::None,
                },
                to: End {
                    at: to_at,
                    head: match draft.tool {
                        Tool::Arrow => Head::Arrow,
                        _ => Head::None,
                    },
                },
                line: self.style.line,
                look,
                bend: None,
            })
        };
        self.add_and_pick(edit, window, cx);
    }

    /// Applies an edit that adds objects and picks them as the shape just
    /// drawn. With the toolbar's lock on, the tool stays. Otherwise the
    /// pointer goes back to Select, as on a whiteboard: on a note space draw
    /// mode ends with the shape picked, and on a page the lasso holds it.
    fn add_and_pick(&mut self, edit: Edit, window: &mut Window, cx: &mut Context<Self>) {
        let Some(picked) = self.adding(edit, window, cx) else {
            return;
        };
        // A page's and a PDF page's rows have no shape tools to go back to,
        // so there the tool stays, as the lock keeps it.
        if self.keep_tool || self.pdf || self.canvas.is_none() {
            if let Some(draw) = &mut self.draw {
                draw.fresh = Some(picked);
            }
        } else {
            self.draw = None;
            self.drag = None;
            self.resizing = None;
            self.hold_pick(picked, cx);
        }
        cx.notify();
    }

    /// Applies an edit that adds objects and returns what it picks. The
    /// caret stays on a note page, and a note space has none.
    fn adding(
        &mut self,
        edit: Edit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Picked> {
        self.begin_input();
        let (space, now) = (self.space, Clock::now(cx));
        let at = self.pick_selected();
        let selected = self
            .library
            .update(cx, |library, _| library.edit(space, at.clone(), edit, now))?;
        let picked = Picked::of(&selected);
        let landing = match self.canvas {
            Some(_) => Selected::Nothing,
            None => at,
        };
        self.land(Some(landing), window, cx);
        self.reveal = false;
        picked
    }

    /// `Enter` with a shape tool places a shape of the usual size at the
    /// middle of the view.
    pub(super) fn place_by_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(tool) = self.draw.as_ref().map(|draw| draw.gesture.tool()) else {
            return false;
        };
        if !tool.places() {
            return false;
        }
        let centre = self.view.to_page(self.view.viewport().center());
        let [w, h] = KEY_SHAPE;
        let from = centre.offset([-w / 2., -h / 2.]);
        let to = centre.offset([w / 2., h / 2.]);
        let frame = self.fresh_frame(window, cx);
        let Some(on) = frame.drawable_at(centre) else {
            return false;
        };
        let draft = Draft {
            tool,
            on,
            from,
            to,
            shift: false,
        };
        self.add_drafted(draft, window, cx);
        true
    }

    /// Everything the arrows, `Delete`, and the panel's buttons act on, as
    /// the ids an edit takes.
    fn pick_ids(&self) -> Option<ObjectIds> {
        self.pick_now().map(|picked| picked.ids())
    }

    /// Moves the pick by an arrow key. True when there was one to move.
    pub(super) fn nudge_pick(
        &mut self,
        dir: [f32; 2],
        far: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(picked) = self.pick_now().filter(|picked| picked.has_drawn()) else {
            return false;
        };
        let step = if far { 50. } else { 10. };
        let by = [dir[0] * step, dir[1] * step];
        self.commit_xform(&picked, Xform::Move(by), window, cx);
        true
    }

    /// Resizes the pick from its top-left corner by `by` units across, keeping
    /// its shape. True when there was a drawn pick to resize.
    pub(super) fn resize_drawn(
        &mut self,
        by: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(picked) = self.pick_now().filter(|picked| picked.has_drawn()) else {
            return false;
        };
        let frame = self.fresh_frame(window, cx);
        let Some(rect) = self.pick_rect(&frame, &picked, None, cx) else {
            return false;
        };
        let width = f32::from(rect.width()).max(1.);
        let scale = ((width + by) / width).max(0.1);
        let xform = Xform::Scale {
            pivot: rect.origin().coords(),
            sx: scale,
            sy: scale,
        };
        self.commit_xform(&picked, xform, window, cx);
        true
    }

    /// `Delete` on a pick of shapes, lines, or a fresh drawing. True when it
    /// removed something.
    pub(super) fn delete_drawn(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(picked) = self.pick_now().filter(|picked| picked.has_drawn()) else {
            return false;
        };
        let boxes: Vec<BoxId> = picked.boxes().iter().copied().collect();
        let frame = self.frame_shaping(boxes.iter().copied(), window, cx);
        let strokes: BTreeSet<StrokeId> = picked.strokes().iter().copied().collect();
        let kept = self.pinned_ink(&frame, &boxes, &strokes, cx);
        let mut edits = vec![];
        if !boxes.is_empty() || !strokes.is_empty() {
            edits.push(Edit::RemoveObjects {
                boxes,
                strokes: strokes.into_iter().collect(),
                kept,
            });
        }
        edits.push(Edit::RemoveDrawn {
            shapes: picked.shapes().iter().copied().collect(),
            lines: picked.lines().iter().copied().collect(),
        });
        if let Some(draw) = &mut self.draw {
            draw.fresh = None;
            if self.canvas.is_none() {
                draw.gesture.take_selection();
            }
        }
        let selected = match self.canvas {
            Some(_) => Selected::Nothing,
            None => self.pick_selected(),
        };
        self.edit_ink(Edit::Many { edits, selected }, window, cx);
        true
    }

    /// `Ctrl+D` with something picked makes a copy beside it. False with
    /// nothing picked, which leaves the key to draw mode.
    pub(super) fn duplicate_pick(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(picked) = self.pick_now() else {
            return false;
        };
        let frame = self.fresh_frame(window, cx);
        let Some(rect) = self.pick_rect(&frame, &picked, None, cx) else {
            return false;
        };
        let clip = self.clip_of(&frame, &picked, rect, cx);
        let at = rect.origin().offset([COPY_OFFSET, COPY_OFFSET]);
        self.paste_clip(&clip, at, &frame, window, cx);
        true
    }

    /// Copies the box the caret is in, from its right-click menu: the box
    /// is picked, as `Esc` picks it, and duplicated.
    pub(super) fn duplicate_caret_box(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(&Pointer::Editing { textbox }) = self.canvas.as_ref().map(|c| &c.pointer) else {
            return;
        };
        self.hold_box(textbox, window, cx);
        self.duplicate_pick(window, cx);
    }

    /// `Ctrl+C` with boxes or something drawn picked: the copies keep
    /// everything a duplicate does, a box's colour, width, and text with
    /// its marks among it. The clipboard holds the boxes' plain text for
    /// other apps. False leaves the key to text.
    pub(super) fn copy_pick(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(clip) = self.clip_now(window, cx) else {
            return false;
        };
        let text = clip_text(self.document(cx), &clip);
        keep(clip);
        crate::replay::write_clipboard(
            ClipboardItem::new_string_with_metadata(text, CLIP_MARK.into()),
            cx,
        );
        true
    }

    /// `Ctrl+C` with one picture's box picked and nothing else: the clipboard
    /// holds the picture, for any app, with a mark that lets a paste here
    /// copy the box as it is. False leaves the key to the rest.
    pub(super) fn copy_box_picture(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.canvas.is_none() {
            return false;
        }
        let Some(image) = self.picked_image(cx) else {
            return false;
        };
        let Some(clip) = self.clip_now(window, cx) else {
            return false;
        };
        self.copy_image(image, Some(keep(clip)), cx);
        true
    }

    /// What is picked, as copies to paste.
    fn clip_now(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Clip> {
        let picked = self
            .pick_now()
            .filter(|picked| picked.has_drawn() || !picked.boxes().is_empty())?;
        let frame = self.fresh_frame(window, cx);
        let rect = self.pick_rect(&frame, &picked, None, cx)?;
        Some(self.clip_of(&frame, &picked, rect, cx))
    }

    /// `Ctrl+X` with something drawn picked. Boxes alone are left to the
    /// rest: a box pastes from the note it is in, which a cut empties.
    pub(super) fn cut_pick(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.pick_now().is_some_and(|picked| picked.has_drawn()) {
            return false;
        }
        self.copy_pick(window, cx) && self.delete_drawn(window, cx)
    }

    /// `Ctrl+V` while the clipboard holds boxes or a drawing copied here. It
    /// lands centred on the pointer; with the pointer off the view, a step
    /// past what it copies in the same note, or in the middle of the view
    /// in another. A box copies from the note it is in, so in another note
    /// only the drawing lands, and with nothing else its text pastes as
    /// text does. False leaves the key to text and images.
    pub(super) fn paste_pick(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let ours = crate::replay::holds_box_picture(cx)
            || crate::replay::read_clipboard(cx).is_some_and(|item| {
                item.metadata().is_some_and(|mark| mark == CLIP_MARK)
                    || item.text().is_some_and(|text| text == CLIP_MARK)
            });
        let Some(mut clip) = CLIP.with(|slot| slot.borrow().clone()).filter(|_| ours) else {
            return false;
        };
        let doc = self.document(cx);
        clip.boxes.retain(|(id, ..)| doc.textbox(*id).is_some());
        let kept: HashSet<BoxId> = clip.boxes.iter().map(|(id, ..)| *id).collect();
        let lands = |end: &End| match end.at {
            EndAt::Box { textbox, .. } => kept.contains(&textbox),
            _ => true,
        };
        clip.lines
            .retain(|line| lands(&line.from) && lands(&line.to));
        if clip.boxes.is_empty()
            && clip.strokes.is_empty()
            && clip.shapes.is_empty()
            && clip.lines.is_empty()
        {
            return false;
        }
        let frame = self.fresh_frame(window, cx);
        let viewport = self.view.viewport();
        let [w, h] = clip.size;
        let at = match self.pointer.filter(|at| viewport.contains(at)) {
            Some(pointer) => self.view.to_page(pointer).offset([-w / 2., -h / 2.]),
            None if clip.from.0 == self.space => {
                let step = COPY_OFFSET * (clip.pasted + 1) as f32;
                clip.from.1.offset([step, step])
            }
            None => self
                .view
                .to_page(viewport.center())
                .offset([-w / 2., -h / 2.]),
        };
        CLIP.with(|slot| {
            if let Some(kept) = slot.borrow_mut().as_mut() {
                kept.pasted += 1;
            }
        });
        self.paste_clip(&clip, at, &frame, window, cx);
        true
    }

    /// `picked` as copies placed from the corner of `rect`.
    fn clip_of(&self, frame: &Frame, picked: &Picked, rect: PageRect, cx: &App) -> Clip {
        let doc = self.document(cx);
        let corner = rect.origin();
        let mut numbers: HashMap<GroupId, u32> = HashMap::new();
        let boxes = picked
            .boxes()
            .iter()
            .filter_map(|id| {
                let textbox = doc.textbox(*id)?;
                let [x, y] = textbox.origin();
                Some((*id, PagePoint::new(x, y).from(corner), textbox.seq()))
            })
            .collect();
        let strokes = picked
            .strokes()
            .iter()
            .filter_map(|id| {
                let stroke = doc.stroke(*id)?;
                let origin = ink::origin_of(frame, stroke.anchor())?;
                Some(ClipStroke {
                    order: stroke.seq(),
                    points: stroke
                        .points()
                        .iter()
                        .map(|p| origin.at.offset(*p).from(corner))
                        .collect(),
                    width: stroke.width(),
                    color: stroke.color(),
                    look: stroke.look().clone(),
                    group: group_number(&mut numbers, stroke.group()),
                })
            })
            .collect();
        let shapes: Vec<ClipShape> = picked
            .shapes()
            .iter()
            .filter_map(|id| {
                let shape = doc.shape(*id)?;
                let placed = placed_shape(frame, shape)?;
                Some(ClipShape {
                    order: shape.seq(),
                    source: *id,
                    kind: shape.kind(),
                    at: PagePoint::new(placed.at[0], placed.at[1]).from(corner),
                    size: placed.size,
                    angle: placed.angle,
                    look: shape.look(),
                    title: shape.title().to_owned(),
                    group: group_number(&mut numbers, shape.group()),
                })
            })
            .collect();
        let lines = picked
            .lines()
            .iter()
            .filter_map(|id| {
                let line = doc.connection(*id)?;
                let origin = ink::origin_of(frame, line.anchor())?;
                let drawn = self.lines_now(frame, cx);
                let shown = drawn.iter().find(|shown| shown.id == *id)?;
                // An end on something outside the copy lands free, where it
                // shows now.
                let copied = |end: End, spot: [f32; 2]| End {
                    at: match end.at {
                        EndAt::Shape { shape, .. } if picked.shapes().contains(&shape) => end.at,
                        EndAt::Box { textbox, .. } if picked.boxes().contains(&textbox) => end.at,
                        EndAt::Free { at } => EndAt::Free {
                            at: origin.at.offset(at).from(corner),
                        },
                        _ => EndAt::Free {
                            at: PagePoint::new(spot[0], spot[1]).from(corner),
                        },
                    },
                    head: end.head,
                };
                Some(ClipLine {
                    order: line.seq(),
                    from: copied(line.from(), shown.drawn.start()),
                    to: copied(line.to(), shown.drawn.end()),
                    line: line.line(),
                    look: line.look(),
                    bend: line.bend(),
                    group: group_number(&mut numbers, line.group()),
                })
            })
            .collect();
        Clip {
            boxes,
            strokes,
            shapes,
            lines,
            size: [f32::from(rect.width()), f32::from(rect.height())],
            from: (self.space, corner),
            pasted: 0,
        }
    }

    /// Adds the copies in `clip` with the corner of what was copied at `at`,
    /// and picks them.
    fn paste_clip(
        &mut self,
        clip: &Clip,
        at: PagePoint,
        frame: &Frame,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let on = match self.canvas {
            Some(_) => Drawable::Canvas,
            None => Drawable::Sheet(frame.sheet_near(at)),
        };
        // Everything anchors around the copy's own box, so it stays together.
        let Some(rect) = PageRect::around([at, at.offset(clip.size)]) else {
            return;
        };
        let Some((anchor, origin)) = ink::anchor_box(frame, on, rect) else {
            return;
        };
        let from = |spot: [f32; 2]| at.offset(spot).from(origin);
        let paste = Paste {
            boxes: clip
                .boxes
                .iter()
                .map(|(id, spot, order)| flumen_model::PastedBox {
                    source: *id,
                    origin: at.offset(*spot).coords(),
                    group: None,
                    order: *order,
                })
                .collect(),
            strokes: clip
                .strokes
                .iter()
                .map(|stroke| flumen_model::PastedStroke {
                    anchor,
                    width: stroke.width,
                    color: stroke.color,
                    points: stroke.points.iter().map(|p| from(*p)).collect(),
                    look: stroke.look.clone(),
                    group: stroke.group,
                    order: stroke.order,
                })
                .collect(),
            shapes: clip
                .shapes
                .iter()
                .map(|shape| flumen_model::PastedShape {
                    source: shape.source,
                    shape: NewShape {
                        kind: shape.kind,
                        anchor,
                        at: from(shape.at),
                        size: shape.size,
                        angle: shape.angle,
                        look: shape.look,
                        title: shape.title.clone(),
                    },
                    group: shape.group,
                    order: shape.order,
                })
                .collect(),
            lines: clip
                .lines
                .iter()
                .map(|line| {
                    let moved = |end: End| End {
                        at: match end.at {
                            EndAt::Free { at: spot } => EndAt::Free { at: from(spot) },
                            on => on,
                        },
                        head: end.head,
                    };
                    flumen_model::PastedLine {
                        line: NewLine {
                            anchor,
                            from: moved(line.from),
                            to: moved(line.to),
                            line: line.line,
                            look: line.look,
                            bend: line.bend,
                        },
                        group: line.group,
                        order: line.order,
                    }
                })
                .collect(),
        };
        let Some(picked) = self.adding(Edit::PasteObjects(paste), window, cx) else {
            return;
        };
        self.hold_pick(picked, cx);
    }

    /// Makes `picked` the pick, as the kind of note keeps one.
    pub(super) fn hold_pick(&mut self, picked: Picked, cx: &mut Context<Self>) {
        if let Some(draw) = &mut self.draw {
            draw.fresh = None;
        }
        match &mut self.canvas {
            Some(canvas) => canvas.pointer = picked.rest_pointer(),
            None => {
                if let Some(draw) = &mut self.draw {
                    draw.gesture = picked
                        .as_ink()
                        .map_or(Gesture::Idle(Tool::Lasso), Gesture::Selected);
                }
            }
        }
        cx.notify();
    }

    /// Changes one setting of what is picked.
    pub(super) fn change_look(
        &mut self,
        change: LookChange,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(objects) = self.pick_ids() {
            self.edit_ink(Edit::SetLook { objects, change }, window, cx);
        }
    }

    /// Bring to front, bring forward, send backward, and send to back. On a
    /// canvas a step forward or back passes the nearest thing the pick
    /// overlaps, so every step changes what shows, and with nothing there to
    /// pass it does nothing.
    pub(super) fn reorder_pick(
        &mut self,
        dir: Reorder,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(picked) = self.pick_now() else {
            return;
        };
        let step = matches!(dir, Reorder::Forward | Reorder::Backward);
        let mut objects = picked.ids();
        let mut mine: HashSet<LayerItem> = layer_items_of(&picked);
        // The ink on a picked box's text goes with it, so what was drawn on
        // the box stays where it was against the box.
        if self.canvas.is_some() {
            let frame = self.fresh_frame(window, cx);
            for id in self.ink_on_boxes(&frame, picked.boxes(), cx) {
                if mine.insert(LayerItem::Stroke(id)) {
                    objects.strokes.push(id);
                }
            }
            if step {
                let items = self.layer_items(&frame, cx);
                let dir = match step_past(&items, &mine, dir == Reorder::Forward) {
                    Some(item) if dir == Reorder::Forward => Reorder::Above(item),
                    Some(item) => Reorder::Below(item),
                    None => return,
                };
                self.edit_ink(Edit::Reorder { objects, dir }, window, cx);
                return;
            }
        }
        self.edit_ink(Edit::Reorder { objects, dir }, window, cx);
    }

    /// The strokes anchored to the text of any of `boxes`.
    fn ink_on_boxes(&self, frame: &Frame, boxes: &BTreeSet<BoxId>, cx: &App) -> Vec<StrokeId> {
        if boxes.is_empty() {
            return vec![];
        }
        self.document(cx)
            .strokes()
            .filter(|stroke| {
                ink::origin_of(frame, stroke.anchor()).is_some_and(|at| {
                    matches!(at.on, InkOn::Box(ix)
                        if frame.boxes().get(ix).is_some_and(|column| boxes.contains(&column.id)))
                })
            })
            .map(|stroke| stroke.id())
            .collect()
    }

    /// Everything on the canvas with a place in the paint order, with its
    /// `seq` and the box it shows in. Ink on a box's text has its own place,
    /// as bare ink does.
    fn layer_items(&self, frame: &Frame, cx: &App) -> Vec<(u64, LayerItem, PageRect)> {
        let doc = self.document(cx);
        let mut items: Vec<(u64, LayerItem, PageRect)> = frame
            .boxes()
            .iter()
            .map(|column| {
                let rect = PageRect::of(column.outline());
                (column.seq, LayerItem::Box(column.id), rect)
            })
            .collect();
        let origin = PagePoint::new(0., 0.);
        for shape in doc.shapes() {
            if let Some(placed) = placed_shape(frame, shape) {
                let rect = PageRect::from_edges(origin, placed.bounds());
                items.push((shape.seq(), LayerItem::Shape(shape.id()), rect));
            }
        }
        for line in self.lines_now(frame, cx).iter() {
            let rect = PageRect::from_edges(origin, line.drawn.bounds);
            items.push((line.seq, LayerItem::Line(line.id), rect));
        }
        for stroke in doc.strokes() {
            let Some(at) = ink::origin_of(frame, stroke.anchor()) else {
                continue;
            };
            let rect = ink::reach(stroke, at.at);
            items.push((stroke.seq(), LayerItem::Stroke(stroke.id()), rect));
        }
        items
    }

    /// `Ctrl+G` groups what is picked.
    pub(super) fn group_pick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(picked) = self.pick_now().filter(|picked| picked.count() > 1) else {
            return;
        };
        let objects = picked.ids();
        self.edit_ink(Edit::GroupObjects { objects }, window, cx);
    }

    /// `Ctrl+Shift+L` locks what is picked in place, whole groups and all,
    /// and lets go of it, since a locked object can't be picked.
    pub(super) fn lock_pick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.canvas.is_none() {
            return;
        }
        let Some(picked) = self.pick_now() else {
            return;
        };
        let objects = self.whole_groups(picked, cx).ids();
        self.edit_ink(
            Edit::LockObjects {
                objects,
                locked: true,
            },
            window,
            cx,
        );
        self.set_pointer(Pointer::Idle);
        cx.notify();
    }

    /// Unlocks a locked object and the rest of its group, and picks them.
    pub(super) fn unlock_item(
        &mut self,
        item: LayerItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (boxes, strokes, shapes, lines) = match item {
            LayerItem::Box(id) => (
                BTreeSet::from([id]),
                BTreeSet::new(),
                BTreeSet::new(),
                BTreeSet::new(),
            ),
            LayerItem::Stroke(id) => (
                BTreeSet::new(),
                BTreeSet::from([id]),
                BTreeSet::new(),
                BTreeSet::new(),
            ),
            LayerItem::Shape(id) => (
                BTreeSet::new(),
                BTreeSet::new(),
                BTreeSet::from([id]),
                BTreeSet::new(),
            ),
            LayerItem::Line(id) => (
                BTreeSet::new(),
                BTreeSet::new(),
                BTreeSet::new(),
                BTreeSet::from([id]),
            ),
        };
        let Some(one) = Picked::with(boxes, strokes, shapes, lines) else {
            return;
        };
        let picked = self.whole_groups(one, cx);
        let edit = Edit::LockObjects {
            objects: picked.ids(),
            locked: false,
        };
        self.begin_input();
        self.commit(picked.selected(), edit, window, cx);
        self.set_pointer(picked.rest_pointer());
        cx.notify();
    }

    /// `Ctrl+Shift+G` takes what is picked out of its groups.
    pub(super) fn ungroup_pick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(objects) = self.pick_ids() {
            self.edit_ink(Edit::UngroupObjects { objects }, window, cx);
        }
    }

    /// The box each picked object or group shows in, as one unit each.
    fn pick_units(&self, frame: &Frame, picked: &Picked, cx: &App) -> Vec<(Picked, PageRect)> {
        let doc = self.document(cx);
        let mut groups: HashMap<GroupId, Picked> = HashMap::new();
        let mut alone: Vec<Picked> = vec![];
        let mut sort = |group: Option<GroupId>, one: Option<Picked>| {
            let Some(one) = one else {
                return;
            };
            match group {
                Some(group) => {
                    let joined = match groups.remove(&group) {
                        Some(held) => held.union(one),
                        None => one,
                    };
                    groups.insert(group, joined);
                }
                None => alone.push(one),
            }
        };
        for id in picked.boxes() {
            let group = doc.textbox(*id).and_then(|textbox| textbox.group());
            sort(
                group,
                Picked::with([*id].into(), [].into(), [].into(), [].into()),
            );
        }
        for id in picked.strokes() {
            let group = doc.stroke(*id).and_then(Stroke::group);
            sort(
                group,
                Picked::with([].into(), [*id].into(), [].into(), [].into()),
            );
        }
        for id in picked.shapes() {
            let group = doc.shape(*id).and_then(Shape::group);
            sort(
                group,
                Picked::with([].into(), [].into(), [*id].into(), [].into()),
            );
        }
        for id in picked.lines() {
            let group = doc.connection(*id).and_then(|line| line.group());
            sort(
                group,
                Picked::with([].into(), [].into(), [].into(), [*id].into()),
            );
        }
        alone
            .into_iter()
            .chain(groups.into_values())
            .filter_map(|unit| {
                let rect = self.pick_rect(frame, &unit, None, cx)?;
                Some((unit, rect))
            })
            .collect()
    }

    /// Lines the picked objects up along one edge or centre of the pick.
    pub(super) fn align_pick(&mut self, align: Align, window: &mut Window, cx: &mut Context<Self>) {
        let Some(picked) = self.pick_now() else {
            return;
        };
        let frame = self.fresh_frame(window, cx);
        let Some(all) = self.pick_rect(&frame, &picked, None, cx) else {
            return;
        };
        let [al, at, ar, ab] = edges(all);
        for (unit, rect) in self.pick_units(&frame, &picked, cx) {
            let [l, t, r, b] = edges(rect);
            let by = match align {
                Align::Left => [al - l, 0.],
                Align::Centre => [(al + ar) / 2. - (l + r) / 2., 0.],
                Align::Right => [ar - r, 0.],
                Align::Top => [0., at - t],
                Align::Middle => [0., (at + ab) / 2. - (t + b) / 2.],
                Align::Bottom => [0., ab - b],
            };
            if by != [0., 0.] {
                self.commit_xform(&unit, Xform::Move(by), window, cx);
            }
        }
    }

    /// Spreads the picked objects evenly between the outermost two.
    pub(super) fn spread_pick(
        &mut self,
        across: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(picked) = self.pick_now() else {
            return;
        };
        let frame = self.fresh_frame(window, cx);
        let mut units = self.pick_units(&frame, &picked, cx);
        if units.len() < 3 {
            return;
        }
        let axis = usize::from(!across);
        units.sort_by(|a, b| edges(a.1)[axis].total_cmp(&edges(b.1)[axis]));
        let start = |rect: PageRect| edges(rect)[axis];
        let end = |rect: PageRect| edges(rect)[axis + 2];
        let total: f32 = units
            .iter()
            .map(|(_, rect)| end(*rect) - start(*rect))
            .sum();
        let span = end(units[units.len() - 1].1) - start(units[0].1);
        let gap = (span - total) / (units.len() - 1) as f32;
        let mut place = start(units[0].1);
        let last = units.len() - 1;
        for (ix, (unit, rect)) in units.into_iter().enumerate() {
            let by = place - start(rect);
            place += end(rect) - start(rect) + gap;
            if ix == 0 || ix == last || by.abs() < 0.01 {
                continue;
            }
            let by = if across { [by, 0.] } else { [0., by] };
            self.commit_xform(&unit, Xform::Move(by), window, cx);
        }
    }

    /// `Ctrl+Alt+C` keeps the look of what is picked.
    pub(super) fn copy_style(&mut self, cx: &mut Context<Self>) {
        let Some(picked) = self.pick_now() else {
            return;
        };
        let doc = self.document(cx);
        let look = picked
            .shapes()
            .iter()
            .find_map(|id| doc.shape(*id).map(Shape::look))
            .or_else(|| {
                picked
                    .lines()
                    .iter()
                    .find_map(|id| doc.connection(*id).map(|line| line.look()))
            })
            .or_else(|| {
                picked.strokes().iter().find_map(|id| {
                    let stroke = doc.stroke(*id)?;
                    Some(Look {
                        stroke: stroke.color(),
                        width: stroke.width(),
                        opacity: stroke.opacity(),
                        ..Look::default()
                    })
                })
            });
        if let Some(look) = look {
            STYLE.with(|style| *style.borrow_mut() = Some(look));
        }
    }

    /// `Ctrl+Alt+V` gives what is picked the look kept by `Ctrl+Alt+C`.
    pub(super) fn paste_style(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(look) = STYLE.with(|style| *style.borrow()) {
            self.change_look(LookChange::All(look), window, cx);
        }
    }
    /// `Tab` in draw mode, or on a note page, picks the next shape or line
    /// in paint order. True when there was one to pick.
    pub(super) fn pick_next_drawn(
        &mut self,
        forward: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let frame = self.fresh_frame(window, cx);
        let doc = self.document(cx);
        let mut order: Vec<(u64, Hit)> = doc
            .shapes()
            .map(|shape| (shape.seq(), Hit::Shape(shape.id())))
            .chain(
                self.lines_now(&frame, cx)
                    .iter()
                    .map(|line| (line.seq, Hit::Line(line.id))),
            )
            .collect();
        order.sort_by_key(|(seq, _)| *seq);
        if order.is_empty() {
            return false;
        }
        let now = self.pick_now();
        let at = now.as_ref().and_then(|picked| {
            order.iter().position(|(_, hit)| match hit {
                Hit::Shape(id) => picked.shapes().contains(id),
                Hit::Line(id) => picked.lines().contains(id),
                Hit::Stroke(_) => false,
            })
        });
        let n = order.len();
        let next = match (at, forward) {
            (Some(ix), true) => (ix + 1) % n,
            (Some(ix), false) => (ix + n - 1) % n,
            (None, true) => 0,
            (None, false) => n - 1,
        };
        let Some(picked) = self.pick_of_hit(order[next].1, cx) else {
            return false;
        };
        self.hold_pick(picked, cx);
        true
    }

    /// The ink on `boxes` that a removal pins to the canvas.
    fn pinned_ink(
        &self,
        frame: &Frame,
        boxes: &[BoxId],
        picked: &BTreeSet<StrokeId>,
        cx: &mut Context<Self>,
    ) -> Vec<flumen_model::StrokeOrigin> {
        self.kept(frame, boxes, picked, cx)
    }
}

/// An edit that moves only lines.
fn place_lines(lines: Vec<LinePlacement>) -> Edit {
    Edit::PlaceObjects {
        boxes: vec![],
        strokes: vec![],
        shapes: vec![],
        lines,
    }
}

/// Where the panel's align buttons line a pick up.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Align {
    Left,
    Centre,
    Right,
    Top,
    Middle,
    Bottom,
}

fn grip_cursor(grip: Grip) -> CursorStyle {
    match grip {
        Grip::Corner(0 | 2) => CursorStyle::ResizeUpLeftDownRight,
        Grip::Corner(_) => CursorStyle::ResizeUpRightDownLeft,
        Grip::Side(0 | 2) => CursorStyle::ResizeUpDown,
        Grip::Side(_) => CursorStyle::ResizeLeftRight,
        Grip::Turn | Grip::End(..) | Grip::Bend(_) => CursorStyle::Crosshair,
    }
}

/// Everything in `group`.
fn members(doc: &Document, group: GroupId) -> Picked {
    let boxes = doc
        .boxes()
        .filter(|textbox| textbox.group() == Some(group))
        .map(|textbox| textbox.id())
        .collect();
    let strokes = doc
        .strokes()
        .filter(|stroke| stroke.group() == Some(group))
        .map(Stroke::id)
        .collect();
    let shapes = doc
        .shapes()
        .filter(|shape| shape.group() == Some(group))
        .map(Shape::id)
        .collect();
    let lines = doc
        .connections()
        .filter(|line| line.group() == Some(group))
        .map(|line| line.id())
        .collect();
    Picked::with(boxes, strokes, shapes, lines).expect("a group has members")
}

/// What `picked` holds, as paint-order items.
fn layer_items_of(picked: &Picked) -> HashSet<LayerItem> {
    let boxes = picked.boxes().iter().map(|id| LayerItem::Box(*id));
    let strokes = picked.strokes().iter().map(|id| LayerItem::Stroke(*id));
    let shapes = picked.shapes().iter().map(|id| LayerItem::Shape(*id));
    let lines = picked.lines().iter().map(|id| LayerItem::Line(*id));
    boxes.chain(strokes).chain(shapes).chain(lines).collect()
}

/// What a step forward (or back) of `picked` passes: the nearest thing
/// above its topmost member (or under its lowest) whose box meets one of
/// its members' boxes. `None` when nothing overlapping lies that way.
pub(super) fn step_past(
    items: &[(u64, LayerItem, PageRect)],
    picked: &HashSet<LayerItem>,
    forward: bool,
) -> Option<LayerItem> {
    let mine: Vec<&(u64, LayerItem, PageRect)> = items
        .iter()
        .filter(|(_, item, _)| picked.contains(item))
        .collect();
    let top = mine.iter().map(|(seq, _, _)| *seq).max()?;
    let bottom = mine.iter().map(|(seq, _, _)| *seq).min()?;
    let passable = items.iter().filter(|(seq, item, rect)| {
        let beyond = if forward { *seq > top } else { *seq < bottom };
        beyond && !picked.contains(item) && mine.iter().any(|(_, _, own)| own.meets(*rect))
    });
    let next = if forward {
        passable.min_by_key(|(seq, _, _)| *seq)
    } else {
        passable.max_by_key(|(seq, _, _)| *seq)
    };
    next.map(|(_, item, _)| *item)
}

/// Pushes the paths that paint a shape of `size`, its inside under its
/// outline.
#[expect(clippy::too_many_arguments, reason = "one argument per part of a mark")]
fn push_marks(
    out: &mut Vec<(u64, PlacedInk)>,
    seq: u64,
    on: InkOn,
    origin: PagePoint,
    marks: &ShapeMarks,
    look: &Look,
    size: [f32; 2],
    theme: &Theme,
) {
    let alpha = f32::from(look.opacity) / 100.;
    let mut push = |path: &std::rc::Rc<gpui::Path<gpui::Pixels>>,
                    color: gpui::Hsla,
                    gradient: Option<gpui::Background>| {
        out.push((
            seq,
            PlacedInk {
                seq,
                on,
                origin,
                mark: InkMark::Path(path.clone()),
                color: color.opacity(alpha),
                gradient,
            },
        ));
    };
    let fill = theme.ink(look.fill_color);
    if let Some(solid) = &marks.solid {
        let gradient = look.shown_gradient().map(|g| {
            let to = theme.ink(g.to).opacity(alpha);
            surface::gradient(g.dir, size, fill.opacity(alpha), to)
        });
        push(solid, fill, gradient);
    }
    if let Some(hatch) = &marks.hatch {
        push(hatch, fill, None);
    }
    push(&marks.outline, theme.ink(look.stroke), None);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square() -> Placed {
        Placed {
            at: [0., 0.],
            size: [100., 100.],
            angle: 0.,
        }
    }

    #[test]
    fn a_move_carries_a_shape_and_keeps_its_size() {
        let moved = Xform::Move([10., -5.]).placed(square());
        assert_eq!((moved.at, moved.size), ([10., -5.], [100., 100.]));
    }

    #[test]
    fn a_scale_keeps_its_pivot_still_and_scales_each_side() {
        let xform = Xform::Scale {
            pivot: [0., 0.],
            sx: 2.,
            sy: 0.5,
        };
        assert_eq!(xform.point([0., 0.]), [0., 0.]);
        assert_eq!(xform.point([10., 10.]), [20., 5.]);
        let scaled = xform.placed(square());
        assert_eq!((scaled.at, scaled.size), ([0., 0.], [200., 50.]));
    }

    #[test]
    fn a_flip_still_leaves_a_shape_positive_sides() {
        let xform = Xform::Scale {
            pivot: [100., 0.],
            sx: -1.,
            sy: 1.,
        };
        let flipped = xform.placed(square());
        assert_eq!(flipped.size, [100., 100.]);
        assert_eq!(flipped.at, [100., 0.], "it lands across the pivot");
    }

    #[test]
    fn a_turn_goes_about_the_pivot_and_adds_to_the_angle() {
        let xform = Xform::Turn {
            pivot: [50., 50.],
            angle: std::f32::consts::FRAC_PI_2,
        };
        let [x, y] = xform.point([100., 50.]);
        assert!((x - 50.).abs() < 0.01 && (y - 100.).abs() < 0.01, "{x} {y}");
        let turned = xform.placed(square());
        assert_eq!(turned.at, [0., 0.], "turned about its own centre");
        assert!((turned.angle - std::f32::consts::FRAC_PI_2).abs() < 1e-6);
    }

    #[test]
    fn a_bend_turns_and_scales_with_its_line_and_a_move_keeps_it() {
        assert_eq!(Xform::Move([30., -5.]).vector([10., 20.]), [10., 20.]);
        let scale = Xform::Scale {
            pivot: [50., 50.],
            sx: 2.,
            sy: -0.5,
        };
        assert_eq!(scale.vector([10., 20.]), [20., -10.]);
        let turn = Xform::Turn {
            pivot: [50., 50.],
            angle: std::f32::consts::FRAC_PI_2,
        };
        let [x, y] = turn.vector([10., 0.]);
        assert!(x.abs() < 1e-5 && (y - 10.).abs() < 1e-5, "{x} {y}");
    }

    fn drag(grip: Grip, from: [f32; 2], to: [f32; 2], shift: bool) -> Xform {
        PickDrag {
            picked: Picked::with(
                BTreeSet::new(),
                BTreeSet::new(),
                BTreeSet::from([ShapeId::from_bytes(&[1; 16]).unwrap()]),
                BTreeSet::new(),
            )
            .unwrap(),
            grip,
            start: rect_of([0., 0., 100., 50.]).unwrap(),
            from: PagePoint::new(from[0], from[1]),
            to: PagePoint::new(to[0], to[1]),
            shift,
        }
        .xform()
    }

    #[test]
    fn a_corner_scales_from_the_opposite_corner() {
        let Xform::Scale { pivot, sx, sy } = drag(Grip::Corner(2), [100., 50.], [200., 75.], false)
        else {
            panic!("a corner scales");
        };
        assert_eq!(pivot, [0., 0.]);
        assert_eq!((sx, sy), (2., 1.5));
    }

    #[test]
    fn shift_keeps_a_corners_scale_even() {
        let Xform::Scale { sx, sy, .. } = drag(Grip::Corner(2), [100., 50.], [200., 75.], true)
        else {
            panic!("a corner scales");
        };
        assert_eq!((sx, sy), (2., 2.));
    }

    #[test]
    fn a_side_scales_one_way_only() {
        let Xform::Scale { pivot, sx, sy } = drag(Grip::Side(1), [100., 25.], [150., 90.], false)
        else {
            panic!("a side scales");
        };
        assert_eq!(pivot, [0., 25.]);
        assert_eq!((sx, sy), (1.5, 1.));
    }

    #[test]
    fn a_turn_handle_follows_the_pointer_and_shift_snaps_it() {
        let Xform::Turn { pivot, angle } = drag(Grip::Turn, [50., -20.], [120., 25.], false) else {
            panic!("the handle turns");
        };
        assert_eq!(pivot, [50., 25.]);
        assert!(
            (angle - std::f32::consts::FRAC_PI_2).abs() < 0.01,
            "{angle}"
        );
        let Xform::Turn { angle, .. } = drag(Grip::Turn, [50., -20.], [100., -14.], true) else {
            panic!("the handle turns");
        };
        let step = std::f32::consts::PI / 12.;
        assert!(
            ((angle / step).round() * step - angle).abs() < 1e-5,
            "{angle}"
        );
    }
}

#[cfg(test)]
mod step_tests {
    use super::*;

    fn rect(l: f32, t: f32, r: f32, b: f32) -> PageRect {
        PageRect::from_edges(PagePoint::new(0., 0.), [l, t, r, b])
    }

    #[test]
    fn a_step_passes_the_nearest_overlapping_thing_and_skips_the_rest() {
        let shape = |n: u8| LayerItem::Shape(ShapeId::from_bytes(&[n; 16]).unwrap());
        // a at the bottom, far off to the side f, then b and c over a.
        let items = vec![
            (0, shape(1), rect(0., 0., 200., 200.)),
            (1, shape(2), rect(1000., 0., 1100., 100.)),
            (2, shape(3), rect(100., 100., 300., 300.)),
            (3, shape(4), rect(150., 150., 350., 350.)),
        ];
        let only = |item| HashSet::from([item]);
        assert_eq!(
            step_past(&items, &only(shape(1)), true),
            Some(shape(3)),
            "forward skips the far shape and passes b"
        );
        assert_eq!(
            step_past(&items, &only(shape(4)), true),
            None,
            "nothing above c"
        );
        assert_eq!(
            step_past(&items, &only(shape(4)), false),
            Some(shape(3)),
            "back passes b, the nearest under c"
        );
        assert_eq!(
            step_past(&items, &only(shape(2)), false),
            None,
            "the far shape overlaps nothing under it"
        );
    }
}
