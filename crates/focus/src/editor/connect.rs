//! Connections on a canvas: the curve each one draws, which is kept until a
//! box at one of its ends moves, picking one under the pointer, making one
//! from the keyboard, and the floating bar that changes what is picked.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use focus_model::{
    BoxId, BoxSide, Connection, ConnectionChange, ConnectionId, Document, Edit, Head, Rev,
    Selected, Tint,
};
use gpui::{
    AnyElement, App, Bounds, Context, Entity, Focusable, Hsla, Path, PathBuilder, Pixels, Role,
    SharedString, Subscription, Window, div, point, prelude::*, px,
};

use super::DocumentEditor;
use super::pointer::{Picked, Pointer};
use super::surface::{Frame, PagePoint, PageRect};
use crate::clock::Clock;
use crate::keys;
use crate::platform::{CAPTION_FONT, UI_FONT};
use crate::replay::probe;
use crate::text_field::{Cancelled, Submitted, TextField};
use crate::theme::Theme;

/// How wide a connection is drawn, in canvas units.
const LINE_WIDTH: f32 = 1.75;
/// Straight pieces a curve is drawn and hit-tested with.
const SEGMENTS: usize = 24;
/// How far a curve runs straight out of its side, at least and at most.
const REACH: std::ops::RangeInclusive<f32> = 30.0..=160.0;
/// An arrowhead's length and half its width, in canvas units.
const HEAD_LENGTH: f32 = 11.;
const HEAD_HALF: f32 = 5.;
/// How near a press must land to a connection, in screen pixels.
const HIT_REACH: Pixels = px(6.);
/// About how wide a label's character is, in canvas units, for its hit area.
const LABEL_CHAR: f32 = 7.;
const LABEL_HEIGHT: f32 = 20.;
/// How wide the floating bar is, and how far above what it serves it sits.
const BAR_WIDTH: Pixels = px(372.);
const BAR_HEIGHT: Pixels = px(36.);
/// Clears a connection's label.
const BAR_GAP: Pixels = px(20.);
/// Clears the grip and the top handle of a picked box.
const BOX_BAR_GAP: Pixels = px(40.);
const BAR_EDGE: Pixels = px(8.);
const SWATCH: Pixels = px(18.);

/// The four arrowhead settings, in the order the bar shows them.
const HEADS: [(Head, Head, &str, &str); 4] = [
    (Head::None, Head::None, "\u{2014}", "No arrowheads"),
    (Head::None, Head::Arrow, "\u{2192}", "Arrowhead at the end"),
    (
        Head::Arrow,
        Head::None,
        "\u{2190}",
        "Arrowhead at the start",
    ),
    (
        Head::Arrow,
        Head::Arrow,
        "\u{2194}",
        "Arrowheads at both ends",
    ),
];

/// A box's left, top, right, and bottom edges.
pub type Edges = [f32; 4];

pub fn edges(bounds: Bounds<Pixels>) -> Edges {
    [bounds.left(), bounds.top(), bounds.right(), bounds.bottom()].map(f32::from)
}

/// The middle of a box's side.
pub fn side_point([l, t, r, b]: Edges, side: BoxSide) -> [f32; 2] {
    match side {
        BoxSide::Top => [(l + r) / 2., t],
        BoxSide::Right => [r, (t + b) / 2.],
        BoxSide::Bottom => [(l + r) / 2., b],
        BoxSide::Left => [l, (t + b) / 2.],
    }
}

/// The side of a box nearest `at`, which a dropped connection enters by.
pub fn nearest_side(edges: Edges, at: [f32; 2]) -> BoxSide {
    let distance = |side| {
        let [x, y] = side_point(edges, side);
        (x - at[0]).hypot(y - at[1])
    };
    BoxSide::ALL
        .into_iter()
        .min_by(|a, b| distance(*a).total_cmp(&distance(*b)))
        .unwrap_or(BoxSide::Right)
}

/// The sides two boxes face each other by, which a connection made from the
/// keyboard uses.
pub fn facing(from: Edges, to: Edges) -> (BoxSide, BoxSide) {
    let centre = |[l, t, r, b]: Edges| [(l + r) / 2., (t + b) / 2.];
    let ([ax, ay], [bx, by]) = (centre(from), centre(to));
    let (dx, dy) = (bx - ax, by - ay);
    if dx.abs() >= dy.abs() {
        match dx >= 0. {
            true => (BoxSide::Right, BoxSide::Left),
            false => (BoxSide::Left, BoxSide::Right),
        }
    } else {
        match dy >= 0. {
            true => (BoxSide::Bottom, BoxSide::Top),
            false => (BoxSide::Top, BoxSide::Bottom),
        }
    }
}

fn opposite(side: BoxSide) -> BoxSide {
    match side {
        BoxSide::Top => BoxSide::Bottom,
        BoxSide::Right => BoxSide::Left,
        BoxSide::Bottom => BoxSide::Top,
        BoxSide::Left => BoxSide::Right,
    }
}

/// A cubic curve that leaves `from` straight out of its side and enters `to`
/// straight into its side.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Curve([[f32; 2]; 4]);

impl Curve {
    pub fn new(from: [f32; 2], out: BoxSide, to: [f32; 2], back: BoxSide) -> Curve {
        let reach =
            ((to[0] - from[0]).hypot(to[1] - from[1]) * 0.4).clamp(*REACH.start(), *REACH.end());
        let pull = |at: [f32; 2], side: BoxSide| {
            let [x, y] = side.outward();
            [at[0] + x * reach, at[1] + y * reach]
        };
        Curve([from, pull(from, out), pull(to, back), to])
    }

    pub fn at(&self, t: f32) -> [f32; 2] {
        let [a, b, c, d] = self.0;
        let u = 1. - t;
        let weigh = |k: usize| {
            u * u * u * a[k] + 3. * u * u * t * b[k] + 3. * u * t * t * c[k] + t * t * t * d[k]
        };
        [weigh(0), weigh(1)]
    }

    fn samples(&self) -> Vec<[f32; 2]> {
        (0..=SEGMENTS)
            .map(|k| self.at(k as f32 / SEGMENTS as f32))
            .collect()
    }
}

/// How far `at` is from the line through `points`.
pub fn distance_to(points: &[[f32; 2]], at: [f32; 2]) -> f32 {
    points
        .windows(2)
        .map(|pair| {
            let ([ax, ay], [bx, by]) = (pair[0], pair[1]);
            let (dx, dy) = (bx - ax, by - ay);
            let length = dx * dx + dy * dy;
            let t = match length > 0. {
                true => (((at[0] - ax) * dx + (at[1] - ay) * dy) / length).clamp(0., 1.),
                false => 0.,
            };
            (ax + t * dx - at[0]).hypot(ay + t * dy - at[1])
        })
        .fold(f32::INFINITY, f32::min)
}

/// A connection's shape in canvas units.
pub struct Drawn {
    pub path: Path<Pixels>,
    pub samples: Vec<[f32; 2]>,
    /// Where its label sits.
    pub middle: [f32; 2],
    pub bounds: Edges,
}

impl Drawn {
    fn of(curve: Curve, heads: (Head, Head)) -> Drawn {
        let samples = curve.samples();
        let at = |[x, y]: [f32; 2]| point(px(x), px(y));
        let mut builder = PathBuilder::stroke(px(LINE_WIDTH));
        builder.move_to(at(samples[0]));
        for sample in &samples[1..] {
            builder.line_to(at(*sample));
        }
        let mut path = builder
            .build()
            .unwrap_or_else(|_| Path::new(Default::default()));
        let last = samples.len() - 1;
        if heads.0 == Head::Arrow {
            add_head(&mut path, samples[0], samples[1]);
        }
        if heads.1 == Head::Arrow {
            add_head(&mut path, samples[last], samples[last - 1]);
        }
        let fold = |pick: fn(f32, f32) -> f32, k: usize| {
            samples
                .iter()
                .map(|sample| sample[k])
                .reduce(pick)
                .unwrap_or(0.)
        };
        let pad = HEAD_LENGTH;
        Drawn {
            path,
            middle: curve.at(0.5),
            bounds: [
                fold(f32::min, 0) - pad,
                fold(f32::min, 1) - pad,
                fold(f32::max, 0) + pad,
                fold(f32::max, 1) + pad,
            ],
            samples,
        }
    }

    pub fn start(&self) -> [f32; 2] {
        self.samples[0]
    }

    pub fn end(&self) -> [f32; 2] {
        self.samples[self.samples.len() - 1]
    }
}

/// An arrowhead with its tip on `tip`, pointing away from `before`.
fn add_head(path: &mut Path<Pixels>, tip: [f32; 2], before: [f32; 2]) {
    let (dx, dy) = (tip[0] - before[0], tip[1] - before[1]);
    let length = dx.hypot(dy);
    if length <= 0. {
        return;
    }
    let (ux, uy) = (dx / length, dy / length);
    let base = [tip[0] - ux * HEAD_LENGTH, tip[1] - uy * HEAD_LENGTH];
    let corner = |side: f32| {
        point(
            px(base[0] - uy * HEAD_HALF * side),
            px(base[1] + ux * HEAD_HALF * side),
        )
    };
    let mut builder = PathBuilder::fill();
    builder.add_polygon(
        &[point(px(tip[0]), px(tip[1])), corner(1.), corner(-1.)],
        true,
    );
    if let Ok(head) = builder.build() {
        path.bounds = path.bounds.union(&head.bounds);
        path.vertices.extend(head.vertices);
    }
}

/// What a kept curve was built from.
#[derive(Clone, Copy, PartialEq)]
struct Shape {
    from: Edges,
    to: Edges,
    sides: (BoxSide, BoxSide),
    heads: (Head, Head),
}

/// One connection as a frame shows it.
#[derive(Clone)]
pub struct Line {
    pub id: ConnectionId,
    pub seq: u64,
    pub tint: Tint,
    pub label: SharedString,
    pub drawn: Rc<Drawn>,
}

/// The lines of one frame of one revision of the document.
type KeptLines = (Rc<Frame>, Rev, Rc<Vec<Line>>);

/// Every connection's curve. A curve is built again only when a box at one
/// of its ends moved or changed size, so dragging a box costs the curves
/// that touch it.
#[derive(Default)]
pub struct Curves {
    kept: RefCell<HashMap<ConnectionId, (Shape, Rc<Drawn>)>>,
    /// The lines of the last frame and document asked about.
    lines: RefCell<Option<KeptLines>>,
}

impl Curves {
    /// The connections of `doc` where `frame` shows their boxes, oldest
    /// first, with one whose box `frame` doesn't hold left out.
    fn lines(&self, frame: &Rc<Frame>, doc: &Document) -> Rc<Vec<Line>> {
        if let Some((kept, rev, lines)) = &*self.lines.borrow()
            && Rc::ptr_eq(kept, frame)
            && *rev == doc.rev()
        {
            return lines.clone();
        }
        let boxes: HashMap<BoxId, Edges> = frame
            .boxes()
            .iter()
            .map(|column| (column.id, edges(column.bounds)))
            .collect();
        let mut kept = self.kept.borrow_mut();
        kept.retain(|id, _| doc.connection(*id).is_some());
        let mut lines: Vec<Line> = doc
            .connections()
            .filter_map(|connection| {
                let (from, to) = (connection.from(), connection.to());
                let shape = Shape {
                    from: *boxes.get(&from.textbox)?,
                    to: *boxes.get(&to.textbox)?,
                    sides: (from.side, to.side),
                    heads: (from.head, to.head),
                };
                let drawn = match kept.get(&connection.id()) {
                    Some((was, drawn)) if *was == shape => drawn.clone(),
                    _ => {
                        let drawn = Rc::new(Drawn::of(curve_of(&shape), shape.heads));
                        kept.insert(connection.id(), (shape, drawn.clone()));
                        drawn
                    }
                };
                Some(line_of(connection, drawn))
            })
            .collect();
        lines.sort_by_key(|line| (line.seq, line.id));
        let lines = Rc::new(lines);
        *self.lines.borrow_mut() = Some((frame.clone(), doc.rev(), lines.clone()));
        lines
    }
}

fn curve_of(shape: &Shape) -> Curve {
    Curve::new(
        side_point(shape.from, shape.sides.0),
        shape.sides.0,
        side_point(shape.to, shape.sides.1),
        shape.sides.1,
    )
}

fn line_of(connection: &Connection, drawn: Rc<Drawn>) -> Line {
    Line {
        id: connection.id(),
        seq: connection.seq(),
        tint: connection.tint(),
        label: connection.label().to_owned().into(),
        drawn,
    }
}

/// What the frame paints for one connection.
pub struct LinePaint {
    pub drawn: Rc<Drawn>,
    pub color: Hsla,
    pub label: SharedString,
    pub picked: bool,
}

/// The label being typed, in the floating bar.
pub struct LabelEdit {
    id: ConnectionId,
    field: Entity<TextField>,
    _events: [Subscription; 3],
}

impl DocumentEditor {
    /// The connections as the last painted frame shows them.
    pub(super) fn canvas_lines(&self, frame: &Frame, cx: &App) -> Rc<Vec<Line>> {
        let (Some(canvas), Some(current)) = (&self.canvas, &self.frame) else {
            return Rc::default();
        };
        if !std::ptr::eq(frame, &**current) {
            return Rc::default();
        }
        canvas.curves.lines(current, self.document(cx))
    }

    /// The connection a press at `at` lands on: its curve or its label,
    /// the newest first.
    pub(super) fn line_at(&self, frame: &Frame, at: PagePoint, cx: &App) -> Option<ConnectionId> {
        let [x, y] = at.coords();
        let reach = f32::from(self.view.page_length(HIT_REACH));
        self.canvas_lines(frame, cx)
            .iter()
            .rev()
            .find(|line| {
                let [l, t, r, b] = line.drawn.bounds;
                let [mx, my] = line.drawn.middle;
                let half = line.label.chars().count() as f32 * LABEL_CHAR / 2.;
                let on_label = !line.label.is_empty()
                    && (x - mx).abs() <= half
                    && (y - my).abs() <= LABEL_HEIGHT / 2.;
                let near = x >= l - reach && x <= r + reach && y >= t - reach && y <= b + reach;
                on_label || (near && distance_to(&line.drawn.samples, [x, y]) <= reach)
            })
            .map(|line| line.id)
    }

    /// What the frame paints for the connections in view, and the line a
    /// connection being made shows.
    pub(super) fn line_paints(
        &self,
        frame: &Frame,
        theme: &Theme,
        cx: &App,
    ) -> (Vec<LinePaint>, Option<Rc<Drawn>>) {
        let Some(canvas) = &self.canvas else {
            return (vec![], None);
        };
        let shown = self.view.page_bounds();
        let view = edges(shown);
        let picked = match canvas.pointer {
            Pointer::Line { id } => Some(id),
            _ => None,
        };
        let paints = self
            .canvas_lines(frame, cx)
            .iter()
            .filter(|line| {
                let [l, t, r, b] = line.drawn.bounds;
                r >= view[0] && l <= view[2] && b >= view[1] && t <= view[3]
            })
            .map(|line| LinePaint {
                drawn: line.drawn.clone(),
                color: theme.tint(line.tint),
                label: line.label.clone(),
                picked: picked == Some(line.id),
            })
            .collect();
        (paints, self.line_preview(frame))
    }

    /// The curve from a connection's start to where it would land.
    fn line_preview(&self, frame: &Frame) -> Option<Rc<Drawn>> {
        let bounds_of = |id: BoxId| {
            frame
                .boxes()
                .iter()
                .find(|column| column.id == id)
                .map(|column| edges(column.bounds))
        };
        let (from, out, to, back) = match self.canvas.as_ref()?.pointer {
            Pointer::Connecting {
                from,
                side,
                to,
                over,
            } => {
                let start = side_point(bounds_of(from)?, side);
                match over {
                    Some((target, back)) => {
                        (start, side, side_point(bounds_of(target)?, back), back)
                    }
                    None => (start, side, to.coords(), opposite(side)),
                }
            }
            Pointer::Aiming {
                from,
                target: Some(target),
            } => {
                let (a, b) = (bounds_of(from)?, bounds_of(target)?);
                let (out, back) = facing(a, b);
                (side_point(a, out), out, side_point(b, back), back)
            }
            _ => return None,
        };
        Some(Rc::new(Drawn::of(
            Curve::new(from, out, to, back),
            (Head::None, Head::Arrow),
        )))
    }

    /// `Ctrl+L` with one box picked starts a connection from it, aimed at
    /// the box nearest it. `Tab` aims at the next one and `Enter` connects.
    pub(super) fn connect_pick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Pointer::Selected { picked }) = self.canvas.as_ref().map(|c| c.pointer.clone())
        else {
            return;
        };
        let ([from], true) = (
            &picked.boxes().iter().copied().collect::<Vec<_>>()[..],
            picked.strokes().is_empty(),
        ) else {
            return;
        };
        let from = *from;
        let frame = self.fresh_frame(window, cx);
        let Some(start) = frame.boxes().iter().find(|column| column.id == from) else {
            return;
        };
        let [ax, ay] = side_point(edges(start.bounds), BoxSide::Top);
        let target = frame
            .boxes()
            .iter()
            .filter(|column| column.id != from)
            .min_by(|a, b| {
                let far = |column: &&super::surface::Column| {
                    let [x, y] = side_point(edges(column.bounds), BoxSide::Top);
                    (x - ax).hypot(y - ay)
                };
                far(a).total_cmp(&far(b))
            })
            .map(|column| column.id);
        if target.is_none() {
            return;
        }
        if let Some(canvas) = &mut self.canvas {
            canvas.pointer = Pointer::Aiming { from, target };
        }
        cx.notify();
    }

    /// `Tab` while aiming moves to the next box, or the one before, leaving
    /// out the box the connection starts from.
    pub(super) fn aim_in_turn(&mut self, forward: bool, frame: &Frame, cx: &mut Context<Self>) {
        let Some(Pointer::Aiming { from, target }) =
            self.canvas.as_ref().map(|canvas| canvas.pointer.clone())
        else {
            return;
        };
        let others: Vec<BoxId> = frame
            .boxes()
            .iter()
            .map(|column| column.id)
            .filter(|id| *id != from)
            .collect();
        if others.is_empty() {
            return;
        }
        let n = others.len();
        let at = target.and_then(|target| others.iter().position(|id| *id == target));
        let next = match (at, forward) {
            (Some(ix), true) => (ix + 1) % n,
            (Some(ix), false) => (ix + n - 1) % n,
            (None, _) => 0,
        };
        let bounds = frame
            .boxes()
            .iter()
            .find(|column| column.id == others[next])
            .map(|column| column.bounds);
        if let Some(canvas) = &mut self.canvas {
            canvas.pointer = Pointer::Aiming {
                from,
                target: Some(others[next]),
            };
        }
        if let Some(bounds) = bounds {
            self.on_canvas(cx, |canvas, viewport| {
                canvas.view.reveal(PageRect::of(bounds), viewport)
            });
        }
    }

    /// `Enter` while aiming joins the two boxes by the sides that face each
    /// other.
    pub(super) fn connect_aimed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Pointer::Aiming {
            from,
            target: Some(target),
        }) = self.canvas.as_ref().map(|canvas| canvas.pointer.clone())
        else {
            return;
        };
        let frame = self.fresh_frame(window, cx);
        let bounds_of = |id: BoxId| {
            frame
                .boxes()
                .iter()
                .find(|column| column.id == id)
                .map(|column| edges(column.bounds))
        };
        let (Some(a), Some(b)) = (bounds_of(from), bounds_of(target)) else {
            return;
        };
        let (out, back) = facing(a, b);
        self.add_connection((from, out), (target, back), window, cx);
    }

    pub(super) fn add_connection(
        &mut self,
        from: (BoxId, BoxSide),
        to: (BoxId, BoxSide),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.begin_input();
        let edit = Edit::AddConnection { from, to };
        self.commit(Selected::Nothing, edit, window, cx);
    }

    fn change_line(
        &mut self,
        id: ConnectionId,
        change: ConnectionChange,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.begin_input();
        let edit = Edit::ChangeConnection { id, change };
        self.commit(Selected::Connection(id), edit, window, cx);
    }

    /// The connection picked now.
    fn picked_line<'a>(&self, cx: &'a App) -> Option<&'a Connection> {
        match self.canvas.as_ref()?.pointer {
            Pointer::Line { id } => self.document_connection(id, cx),
            _ => None,
        }
    }

    fn document_connection<'a>(&self, id: ConnectionId, cx: &'a App) -> Option<&'a Connection> {
        self.library.read(cx).document(self.space)?.connection(id)
    }

    /// The box picked now, when it is the whole pick.
    fn lone_box(&self) -> Option<BoxId> {
        match &self.canvas.as_ref()?.pointer {
            Pointer::Selected { picked } => lone(picked),
            _ => None,
        }
    }

    /// `C` steps a picked connection's colour, or a picked box's border.
    pub(super) fn step_tint(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(line) = self.picked_line(cx) {
            let (id, tint) = (line.id(), line.tint().next());
            self.change_line(id, ConnectionChange::Tint(tint), window, cx);
        }
    }

    /// `A` steps a picked connection's arrowheads.
    pub(super) fn step_heads(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(line) = self.picked_line(cx) else {
            return;
        };
        let (id, now) = (line.id(), (line.from().head, line.to().head));
        let at = HEADS
            .iter()
            .position(|(from, to, ..)| (*from, *to) == now)
            .unwrap_or(0);
        let (from, to, ..) = HEADS[(at + 1) % HEADS.len()];
        self.change_line(id, ConnectionChange::Heads { from, to }, window, cx);
    }

    /// `B` steps a picked box's border: none, then each colour in turn.
    pub(super) fn step_border(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.lone_box() else {
            return;
        };
        let now = self
            .document(cx)
            .textbox(id)
            .and_then(|textbox| textbox.border());
        let border = match now {
            None => Some(Tint::ALL[0]),
            Some(tint) if tint == Tint::ALL[Tint::ALL.len() - 1] => None,
            Some(tint) => Some(tint.next()),
        };
        self.set_border(id, border, window, cx);
    }

    fn set_border(
        &mut self,
        id: BoxId,
        border: Option<Tint>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.begin_input();
        let at = self.canvas_selected();
        self.commit(at, Edit::SetBorder { id, border }, window, cx);
    }

    /// Opens the label's field in the floating bar, which holds the keys
    /// until `Enter` keeps what it says or `Esc` leaves the label as it was.
    pub(super) fn open_label(
        &mut self,
        id: ConnectionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(label) = self
            .document_connection(id, cx)
            .map(|line| line.label().to_owned())
        else {
            return;
        };
        let field = cx.new(|cx| {
            let mut field = TextField::new("Label", cx)
                .named("Connection label")
                .compact();
            field.set_text(&label, cx);
            field
        });
        let events = [
            cx.subscribe_in(&field, window, |editor, _, _: &Submitted, window, cx| {
                editor.close_label(true, window, cx)
            }),
            cx.subscribe_in(&field, window, |editor, _, _: &Cancelled, window, cx| {
                editor.close_label(false, window, cx)
            }),
            // Keys that moved on stay where they went, such as another field.
            cx.on_blur(&field.focus_handle(cx), window, |editor, _, cx| {
                editor.keep_label(cx);
                cx.notify();
            }),
        ];
        window.focus(&field.focus_handle(cx), cx);
        if let Some(canvas) = &mut self.canvas {
            canvas.label = Some(LabelEdit {
                id,
                field,
                _events: events,
            });
        }
        cx.notify();
    }

    /// Whether a label is being typed, when the keys belong to its field.
    pub(super) fn labelling(&self) -> bool {
        self.canvas
            .as_ref()
            .is_some_and(|canvas| canvas.label.is_some())
    }

    /// Closes the label's field, keeping what it says when `keep`, and gives
    /// the keys back to the editor.
    pub(super) fn close_label(&mut self, keep: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = self.canvas.as_mut().and_then(|canvas| canvas.label.take()) else {
            return;
        };
        window.focus(&self.focus, cx);
        let text = edit.field.read(cx).text().to_owned();
        let same = self
            .document_connection(edit.id, cx)
            .is_none_or(|line| line.label() == focus_model::clean_label(&text));
        if keep && !same {
            self.change_line(edit.id, ConnectionChange::Label(text), window, cx);
        }
        cx.notify();
    }

    /// Keeps what the label's field says and closes it, without moving the
    /// keys: they have left the field, or its note is closing.
    pub fn keep_label(&mut self, cx: &mut App) {
        let Some(edit) = self.canvas.as_mut().and_then(|canvas| canvas.label.take()) else {
            return;
        };
        let text = edit.field.read(cx).text().to_owned();
        let same = self
            .document_connection(edit.id, cx)
            .is_none_or(|line| line.label() == focus_model::clean_label(&text));
        if same {
            return;
        }
        self.begin_input();
        let (space, id, now) = (self.space, edit.id, Clock::now(cx));
        let change = ConnectionChange::Label(text);
        let at = Selected::Connection(id);
        self.library.update(cx, |library, _| {
            library.edit(space, at, Edit::ChangeConnection { id, change }, now)
        });
    }

    /// The bar above a picked connection or box, which holds its colour, its
    /// arrowheads and label or its border, and delete. It hides while the
    /// pick moves.
    pub(super) fn floating_bar(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.draw.is_some() {
            return None;
        }
        let frame = self.frame.clone()?;
        if let Some(line) = self.picked_line(cx) {
            let (id, tint) = (line.id(), line.tint());
            let heads = (line.from().head, line.to().head);
            let middle = self
                .canvas_lines(&frame, cx)
                .iter()
                .find(|line| line.id == id)?
                .drawn
                .middle;
            let at = PagePoint::new(middle[0], middle[1]);
            let swatches: Vec<AnyElement> = Tint::ALL
                .into_iter()
                .enumerate()
                .map(|(ix, each)| {
                    swatch("line-tint", ix, each, tint == each, theme)
                        .on_click(cx.listener(move |editor, _, window, cx| {
                            editor.change_line(id, ConnectionChange::Tint(each), window, cx)
                        }))
                        .into_any_element()
                })
                .collect();
            let arrows: Vec<AnyElement> = HEADS
                .into_iter()
                .enumerate()
                .map(|(ix, (from, to, glyph, name))| {
                    text_button("line-heads", ix, glyph, name, heads == (from, to), theme)
                        .on_click(cx.listener(move |editor, _, window, cx| {
                            let change = ConnectionChange::Heads { from, to };
                            editor.change_line(id, change, window, cx)
                        }))
                        .into_any_element()
                })
                .collect();
            let label: AnyElement = match self.canvas.as_ref().and_then(|c| c.label.as_ref()) {
                Some(edit) => div()
                    .w(px(120.))
                    .child(edit.field.clone())
                    .into_any_element(),
                None => text_button("line-label", 0, "Label", "Label (Enter)", false, theme)
                    .on_click(
                        cx.listener(move |editor, _, window, cx| editor.open_label(id, window, cx)),
                    )
                    .into_any_element(),
            };
            let delete = text_button("line-delete", 0, "\u{E74D}", "Delete (Del)", false, theme)
                .font_family(CAPTION_FONT)
                .on_click(cx.listener(move |editor, _, window, cx| {
                    editor.begin_input();
                    let edit = Edit::RemoveConnection { id };
                    editor.commit(Selected::Connection(id), edit, window, cx);
                }));
            let row = swatches
                .into_iter()
                .chain([divider(theme)])
                .chain(arrows)
                .chain([divider(theme), label, delete.into_any_element()]);
            return Some(self.place_bar(at, BAR_GAP, "Connection settings", row, theme));
        }
        let id = self.lone_box()?;
        let column = frame.boxes().iter().find(|column| column.id == id)?;
        let [x, top] = side_point(edges(column.bounds), BoxSide::Top);
        let border = self.document(cx).textbox(id)?.border();
        let none = text_button(
            "box-border-none",
            0,
            "\u{2205}",
            "No border",
            border.is_none(),
            theme,
        )
        .on_click(cx.listener(move |editor, _, window, cx| editor.set_border(id, None, window, cx)))
        .into_any_element();
        let swatches: Vec<AnyElement> = Tint::ALL
            .into_iter()
            .enumerate()
            .map(|(ix, each)| {
                swatch("box-border", ix, each, border == Some(each), theme)
                    .on_click(cx.listener(move |editor, _, window, cx| {
                        editor.set_border(id, Some(each), window, cx)
                    }))
                    .into_any_element()
            })
            .collect();
        let picked = Picked::new([id].into(), Default::default())?;
        let delete = text_button("box-delete", 0, "\u{E74D}", "Delete (Del)", false, theme)
            .font_family(CAPTION_FONT)
            .on_click(cx.listener(move |editor, _, window, cx| {
                if let Some(canvas) = &mut editor.canvas {
                    canvas.pointer = Pointer::Selected {
                        picked: picked.clone(),
                    };
                }
                editor.delete_picked(window, cx);
            }));
        let row = [none]
            .into_iter()
            .chain(swatches)
            .chain([divider(theme), delete.into_any_element()]);
        let at = PagePoint::new(x, top);
        Some(self.place_bar(at, BOX_BAR_GAP, "Box settings", row, theme))
    }

    /// The bar centred above `at`, kept inside the view, and below `at` when
    /// there is no room above it.
    fn place_bar(
        &self,
        at: PagePoint,
        gap: Pixels,
        name: &'static str,
        row: impl Iterator<Item = AnyElement>,
        theme: &Theme,
    ) -> AnyElement {
        let view = self.view.viewport();
        let spot = self.view.to_window(at) - view.origin;
        let room = (view.size.width - BAR_WIDTH - BAR_EDGE).max(BAR_EDGE);
        let left = (spot.x - BAR_WIDTH / 2.).clamp(BAR_EDGE, room);
        let above = spot.y - BAR_HEIGHT - gap;
        let top = if above >= BAR_EDGE {
            above
        } else {
            spot.y + gap
        };
        div()
            .id("floating-bar")
            .role(Role::Toolbar)
            .aria_label(name)
            .absolute()
            .left(left)
            .top(top)
            .h(BAR_HEIGHT)
            .flex()
            .items_center()
            .gap(px(3.))
            .px(px(6.))
            .rounded(px(8.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface)
            .shadow_sm()
            .cursor_default()
            .occlude()
            .children(row)
            .into_any_element()
    }
}

/// The box a pick is, when it holds that box and nothing else.
pub(super) fn lone(picked: &Picked) -> Option<BoxId> {
    let boxes: Vec<BoxId> = picked.boxes().iter().copied().collect();
    match boxes[..] {
        [id] if picked.strokes().is_empty() => Some(id),
        _ => None,
    }
}

fn divider(theme: &Theme) -> AnyElement {
    div()
        .flex_none()
        .w(px(1.))
        .h(px(18.))
        .mx(px(3.))
        .bg(theme.border)
        .into_any_element()
}

/// A colour's button. Its name is what a screen reader says.
fn swatch(
    probe_name: &'static str,
    ix: usize,
    tint: Tint,
    lit: bool,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let ring = if lit { theme.accent } else { theme.border };
    keys::tab_stop(
        keys::keep_keys_on_click(div().id((probe_name, ix))),
        Role::Button,
        tint_name(tint),
        theme,
    )
    .relative()
    .flex_none()
    .size(SWATCH)
    .rounded_full()
    .border_2()
    .border_color(ring)
    .bg(theme.tint(tint))
    .child(probe(probe_name, ix))
}

fn tint_name(tint: Tint) -> &'static str {
    match tint {
        Tint::Text => "Text colour",
        Tint::Tag(color) => match color {
            focus_model::TagColor::Red => "Red",
            focus_model::TagColor::Orange => "Orange",
            focus_model::TagColor::Yellow => "Yellow",
            focus_model::TagColor::Green => "Green",
            focus_model::TagColor::Teal => "Teal",
            focus_model::TagColor::Blue => "Blue",
            focus_model::TagColor::Purple => "Purple",
            focus_model::TagColor::Pink => "Pink",
        },
    }
}

fn text_button(
    probe_name: &'static str,
    ix: usize,
    text: &'static str,
    name: &'static str,
    lit: bool,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let hover = theme.hover;
    keys::tab_stop(
        keys::keep_keys_on_click(div().id((probe_name, ix))),
        Role::Button,
        name,
        theme,
    )
    .relative()
    .flex()
    .flex_none()
    .items_center()
    .justify_center()
    .h(px(26.))
    .min_w(px(26.))
    .px(px(5.))
    .rounded(px(6.))
    .font_family(UI_FONT)
    .text_size(px(13.))
    .text_color(if lit { theme.text } else { theme.muted })
    .when(lit, |button| button.bg(theme.selected))
    .when(!lit, |button| button.hover(move |s| s.bg(hover)))
    .child(text)
    .child(probe(probe_name, ix))
}

#[cfg(test)]
mod tests {
    use super::*;

    const LEFT: Edges = [0., 0., 100., 40.];
    const RIGHT: Edges = [300., 100., 400., 140.];

    #[test]
    fn a_side_point_is_the_middle_of_that_edge() {
        assert_eq!(side_point(LEFT, BoxSide::Top), [50., 0.]);
        assert_eq!(side_point(LEFT, BoxSide::Right), [100., 20.]);
        assert_eq!(side_point(LEFT, BoxSide::Bottom), [50., 40.]);
        assert_eq!(side_point(LEFT, BoxSide::Left), [0., 20.]);
    }

    #[test]
    fn a_curve_starts_and_ends_on_its_sides_and_leaves_straight_out() {
        let from = side_point(LEFT, BoxSide::Right);
        let to = side_point(RIGHT, BoxSide::Left);
        let curve = Curve::new(from, BoxSide::Right, to, BoxSide::Left);
        assert_eq!(curve.at(0.), from);
        assert_eq!(curve.at(1.), to);
        let near = curve.at(0.01);
        assert!(near[0] > from[0], "it leaves to the right");
        assert!((near[1] - from[1]).abs() < 0.1, "and level with the side");
        let back = curve.at(0.99);
        assert!(back[0] < to[0], "it comes in from the left");
    }

    #[test]
    fn boxes_face_each_other_along_their_longer_gap() {
        assert_eq!(facing(LEFT, RIGHT), (BoxSide::Right, BoxSide::Left));
        assert_eq!(facing(RIGHT, LEFT), (BoxSide::Left, BoxSide::Right));
        let below = [0., 300., 100., 340.];
        assert_eq!(facing(LEFT, below), (BoxSide::Bottom, BoxSide::Top));
        assert_eq!(facing(below, LEFT), (BoxSide::Top, BoxSide::Bottom));
    }

    #[test]
    fn a_drop_enters_by_the_side_nearest_the_pointer() {
        assert_eq!(nearest_side(RIGHT, [310., 120.]), BoxSide::Left);
        assert_eq!(nearest_side(RIGHT, [350., 136.]), BoxSide::Bottom);
    }

    #[test]
    fn distance_is_to_the_nearest_piece_of_the_line() {
        let line = [[0., 0.], [10., 0.], [10., 10.]];
        assert_eq!(distance_to(&line, [5., 3.]), 3.);
        assert_eq!(distance_to(&line, [14., 5.]), 4.);
        assert_eq!(distance_to(&line, [-3., -4.]), 5.);
    }
}
