//! Connections on a canvas: the curve each one draws, which is kept until a
//! box at one of its ends moves, picking one under the pointer, making one
//! from the keyboard, and the floating bar that changes what is picked.

use crate::i18n::{tr, tx};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use flumen_model::{
    BoxId, BoxSide, Connection, ConnectionChange, ConnectionId, Dash, Document, Edit, End, EndAt,
    Head, InkColor, InkWidth, LineStyle, Rev, Rough, Selected, Shape, ShapeId, ShapeKind, Tint,
};
use gpui::{
    AnyElement, App, Bounds, Context, Entity, Focusable, Hsla, Path, PathBuilder, Pixels, Role,
    SharedString, Subscription, Window, div, point, prelude::*, px,
};

use super::DocumentEditor;
use super::drawn::{self, Placed};
use super::ink;
use super::picks::PickPreview;
use super::pointer::{Picked, Pointer};
use super::shape_link::Node;
use super::sketch;
use super::surface::{Frame, InkOn, PagePoint, PageRect};
use crate::clock::Clock;
use crate::keys;
use crate::platform::UI_FONT;
use crate::replay::probe;
use crate::text_field::{Cancelled, Submitted, TextField};
use crate::theme::Theme;

/// Straight pieces a curve is drawn and hit-tested with.
const SEGMENTS: usize = 24;
/// How far a curve runs straight out of its side, at least and at most.
const REACH: std::ops::RangeInclusive<f32> = 30.0..=160.0;
/// An arrowhead's length and half its width, in canvas units.
const HEAD_LENGTH: f32 = 11.;
/// How far an arrowhead's tip stops outside a box's border, so it never
/// touches the text inside.
pub const HEAD_GAP: f32 = 2.;
const HEAD_HALF: f32 = 5.;
/// How near a press must land to a connection, in screen pixels.
const HIT_REACH: Pixels = px(8.);
/// About how wide a label's character is, in canvas units, for its hit area.
const LABEL_CHAR: f32 = 7.;
const LABEL_HEIGHT: f32 = 20.;
/// How wide the floating bar is, and how far above what it serves it sits.
const BAR_WIDTH: Pixels = px(372.);
const BAR_HEIGHT: Pixels = px(36.);
/// Clears a connection's label.
pub(super) const BAR_GAP: Pixels = px(20.);
const BAR_EDGE: Pixels = px(8.);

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

/// Where lines attach on a box: its drawn border, the outline its border
/// and pick outline follow, not the text inside it.
pub fn box_edges(column: &super::surface::Column) -> Edges {
    edges(column.outline())
}

/// Where a line's end on a box's `side` sits: the middle of that side of
/// its border, with an arrowhead's tip `HEAD_GAP` out from it.
pub fn box_end(edges: Edges, side: BoxSide, head: Head) -> [f32; 2] {
    box_end_along(edges, side, head, 0.)
}

/// `box_end`, `along` page units from the side's middle: rightward on the
/// top and bottom, downward on the left and right, kept on the side.
fn box_end_along(edges: Edges, side: BoxSide, head: Head, along: f32) -> [f32; 2] {
    let [l, t, r, b] = edges;
    let [x, y] = match side_point(edges, side) {
        [x, y] if matches!(side, BoxSide::Top | BoxSide::Bottom) => {
            [(x + along).clamp(l.min(r), r.max(l)), y]
        }
        [x, y] => [x, (y + along).clamp(t.min(b), b.max(t))],
    };
    match head {
        Head::Arrow => {
            let [dx, dy] = side.outward();
            [x + dx * HEAD_GAP, y + dy * HEAD_GAP]
        }
        Head::None => [x, y],
    }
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

/// A line's shape in page units.
pub struct Drawn {
    pub path: Rc<Path<Pixels>>,
    pub samples: Vec<[f32; 2]>,
    /// Where its label sits.
    pub middle: [f32; 2],
    pub bounds: Edges,
    /// Where its bend handle sits: the point it bends through, or its middle
    /// while it runs unbent.
    pub knee: [f32; 2],
    /// Where the bend handle sits once the line is straightened again.
    pub rest: [f32; 2],
}

/// The look a line's path depends on.
#[derive(Clone, Copy, PartialEq)]
pub struct LineLook {
    pub line: LineStyle,
    pub width: InkWidth,
    pub dash: Dash,
    pub rough: Rough,
    pub seed: u64,
    /// Where it bends through, from the middle of its ends.
    pub bend: Option<[f32; 2]>,
}

/// The way out of the end of a line toward its other end, for a free end,
/// which has no side of its own.
fn free_side(from: [f32; 2], to: [f32; 2]) -> BoxSide {
    let (dx, dy) = (to[0] - from[0], to[1] - from[1]);
    match (dx.abs() >= dy.abs(), dx >= 0., dy >= 0.) {
        (true, true, _) => BoxSide::Right,
        (true, false, _) => BoxSide::Left,
        (false, _, true) => BoxSide::Bottom,
        (false, _, false) => BoxSide::Top,
    }
}

/// The corners of an elbowed line: out of each end along its side, then
/// across at the middle.
fn elbow_points(from: EndSpot, to: EndSpot) -> Vec<[f32; 2]> {
    const OUT: f32 = 24.;
    let out_side = from.side.unwrap_or_else(|| free_side(from.at, to.at));
    let back_side = to.side.unwrap_or_else(|| free_side(to.at, from.at));
    let stub = |at: [f32; 2], side: BoxSide| {
        let [x, y] = side.outward();
        [at[0] + x * OUT, at[1] + y * OUT]
    };
    let (a, b) = (stub(from.at, out_side), stub(to.at, back_side));
    let across = |side: BoxSide| matches!(side, BoxSide::Left | BoxSide::Right);
    let mut points = vec![from.at, a];
    match (across(out_side), across(back_side)) {
        (true, true) => {
            let mid = (a[0] + b[0]) / 2.;
            points.extend([[mid, a[1]], [mid, b[1]]]);
        }
        (false, false) => {
            let mid = (a[1] + b[1]) / 2.;
            points.extend([[a[0], mid], [b[0], mid]]);
        }
        (true, false) => points.push([b[0], a[1]]),
        (false, true) => points.push([a[0], b[1]]),
    }
    points.extend([b, to.at]);
    points
}

/// The middle of the straight run between two points, which a line's bend
/// is measured from.
pub fn chord_middle(a: [f32; 2], b: [f32; 2]) -> [f32; 2] {
    [(a[0] + b[0]) / 2., (a[1] + b[1]) / 2.]
}

/// The point a line from `a` to `b` bent by `bend` runs through.
pub fn bend_through(a: [f32; 2], b: [f32; 2], bend: [f32; 2]) -> [f32; 2] {
    let [mx, my] = chord_middle(a, b);
    [mx + bend[0], my + bend[1]]
}

/// A smooth curve from `a` to `b` through `through`: the quadratic whose
/// middle is `through`, so its control point is twice that less the middle
/// of the ends. Each end leaves toward the control point, which the
/// arrowheads follow.
fn bent_points(a: [f32; 2], b: [f32; 2], through: [f32; 2]) -> Vec<[f32; 2]> {
    let mid = chord_middle(a, b);
    let c = [2. * through[0] - mid[0], 2. * through[1] - mid[1]];
    (0..=SEGMENTS)
        .map(|k| {
            let t = k as f32 / SEGMENTS as f32;
            let u = 1. - t;
            let weigh = |i: usize| u * u * a[i] + 2. * u * t * c[i] + t * t * b[i];
            [weigh(0), weigh(1)]
        })
        .collect()
}

/// Whether a line in `style` takes a bend: an elbowed one keeps its corners.
pub fn bends(style: LineStyle) -> bool {
    style != LineStyle::Elbow
}

/// The points a line from `from` to `to` runs through in `style`, bent
/// through the point `bend` puts it when it has one.
fn route(from: EndSpot, to: EndSpot, style: LineStyle, bend: Option<[f32; 2]>) -> Vec<[f32; 2]> {
    if let Some(bend) = bend.filter(|_| bends(style)) {
        return bent_points(from.at, to.at, bend_through(from.at, to.at, bend));
    }
    match style {
        LineStyle::Straight => vec![from.at, to.at],
        LineStyle::Elbow => elbow_points(from, to),
        LineStyle::Curve => Curve::new(
            from.at,
            from.side.unwrap_or_else(|| free_side(from.at, to.at)),
            to.at,
            to.side.unwrap_or_else(|| free_side(to.at, from.at)),
        )
        .samples(),
    }
}

/// The middle of a line along its length.
fn halfway(points: &[[f32; 2]]) -> [f32; 2] {
    let total: f32 = points
        .windows(2)
        .map(|w| (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]))
        .sum();
    let mut left = total / 2.;
    for pair in points.windows(2) {
        let length = (pair[1][0] - pair[0][0]).hypot(pair[1][1] - pair[0][1]);
        if length >= left && length > 0. {
            let t = left / length;
            return [
                pair[0][0] + (pair[1][0] - pair[0][0]) * t,
                pair[0][1] + (pair[1][1] - pair[0][1]) * t,
            ];
        }
        left -= length;
    }
    points[0]
}

impl Drawn {
    /// A line being dragged out with a line tool.
    pub fn draft_line(from: EndSpot, to: EndSpot, heads: (Head, Head), look: LineLook) -> Drawn {
        Drawn::line(from, to, heads, look)
    }

    /// A line from `from` to `to` in `look`, with `heads` at its ends.
    fn line(from: EndSpot, to: EndSpot, heads: (Head, Head), look: LineLook) -> Drawn {
        let samples = route(from, to, look.line, look.bend);
        let full = flumen_model::Look {
            width: look.width,
            dash: look.dash,
            rough: look.rough,
            ..flumen_model::Look::default()
        };
        let lines = sketch::line_sketch(&samples, &full, look.seed, false);
        let width = look.width.line_units();
        let mut path = drawn::stroked(&lines, width);
        let last = samples.len() - 1;
        if heads.0 == Head::Arrow {
            add_head(&mut path, samples[0], samples[1], width);
        }
        if heads.1 == Head::Arrow {
            add_head(&mut path, samples[last], samples[last - 1], width);
        }
        let fold = |pick: fn(f32, f32) -> f32, k: usize| {
            samples
                .iter()
                .map(|sample| sample[k])
                .reduce(pick)
                .unwrap_or(0.)
        };
        let pad = head_length(width);
        let middle = halfway(&samples);
        let (knee, rest) = match look.bend.filter(|_| bends(look.line)) {
            Some(bend) => (
                bend_through(from.at, to.at, bend),
                halfway(&route(from, to, look.line, None)),
            ),
            None => (middle, middle),
        };
        Drawn {
            path: Rc::new(path),
            middle,
            knee,
            rest,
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

/// A line of a note, drawn for a Markdown or visual canvas export.
pub struct ExportLine {
    pub seq: u64,
    /// The block whose text it follows, on a note page.
    pub block: Option<flumen_model::BlockId>,
    pub lines: Vec<sketch::Polyline>,
    /// Each arrowhead, a closed ring.
    pub heads: Vec<[[f32; 2]; 3]>,
    pub width: f32,
    pub color: InkColor,
    pub opacity: u8,
    pub label: String,
    pub middle: [f32; 2],
}

/// Every line of `doc` where `frame` puts it, for a drawing image.
pub fn export_lines(frame: &Frame, doc: &Document) -> Vec<ExportLine> {
    let boxes: HashMap<BoxId, Edges> = frame
        .boxes()
        .iter()
        .map(|column| (column.id, box_edges(column)))
        .collect();
    let shapes: HashMap<ShapeId, Placed> = doc
        .shapes()
        .filter_map(|shape| Some((shape.id(), super::picks::placed_shape(frame, shape)?)))
        .collect();
    let (placed, spots) = placed_lines(frame, doc, &boxes, &shapes);
    placed
        .into_iter()
        .zip(spots)
        .filter_map(|(line, spots)| {
            let [from, to] = spots?;
            let look = line.look();
            let key = LineLook {
                line: line.line(),
                width: look.width,
                dash: look.dash,
                rough: look.rough,
                seed: sketch::seed_of(line.id().to_bytes()),
                bend: line.bend(),
            };
            let heads = (line.from().head, line.to().head);
            let drawn = Drawn::line(from, to, heads, key);
            let width = look.width.line_units();
            let samples = &drawn.samples;
            let last = samples.len() - 1;
            let rings = [
                (heads.0 == Head::Arrow).then(|| head_ring(samples[0], samples[1], width)),
                (heads.1 == Head::Arrow)
                    .then(|| head_ring(samples[last], samples[last - 1], width)),
            ];
            Some(ExportLine {
                seq: line.seq(),
                block: line.anchor().point().map(|at| at.block),
                lines: sketch::line_sketch(samples, &look, key.seed, false),
                heads: rings.into_iter().flatten().flatten().collect(),
                width,
                color: look.stroke,
                opacity: look.opacity,
                label: line.label().to_owned(),
                middle: drawn.middle,
            })
        })
        .collect()
}

/// One line of a note as `frame` routes it, for checking a layout.
pub struct Route {
    pub id: ConnectionId,
    /// The boxes its ends sit on, which it may touch.
    pub ends: [Option<BoxId>; 2],
    /// The shapes its ends sit on.
    pub shapes: [Option<ShapeId>; 2],
    /// The points it runs through, on the page.
    pub samples: Vec<[f32; 2]>,
    /// Where its label sits.
    pub middle: [f32; 2],
    pub label: String,
}

/// Every line of `doc` where `frame` puts it, routed as the editor draws it.
pub fn line_routes(frame: &Frame, doc: &Document) -> Vec<Route> {
    let boxes: HashMap<BoxId, Edges> = frame
        .boxes()
        .iter()
        .map(|column| (column.id, box_edges(column)))
        .collect();
    let shapes: HashMap<ShapeId, Placed> = doc
        .shapes()
        .filter_map(|shape| Some((shape.id(), super::picks::placed_shape(frame, shape)?)))
        .collect();
    let on_box = |end: End| match end.at {
        EndAt::Box { textbox, .. } => Some(textbox),
        _ => None,
    };
    let on_shape = |end: End| match end.at {
        EndAt::Shape { shape, .. } => Some(shape),
        _ => None,
    };
    let (placed, spots) = placed_lines(frame, doc, &boxes, &shapes);
    placed
        .into_iter()
        .zip(spots)
        .filter_map(|(line, spots)| {
            let [from, to] = spots?;
            let samples = route(from, to, line.line(), line.bend());
            Some(Route {
                id: line.id(),
                ends: [on_box(line.from()), on_box(line.to())],
                shapes: [on_shape(line.from()), on_shape(line.to())],
                middle: halfway(&samples),
                samples,
                label: line.label().to_owned(),
            })
        })
        .collect()
}

fn shape_kind(doc: &Document, id: ShapeId) -> ShapeKind {
    doc.shape(id).map_or(ShapeKind::Rectangle, Shape::kind)
}

/// The lines of `doc` whose anchor `frame` places, and where their ends sit.
fn placed_lines<'a>(
    frame: &Frame,
    doc: &'a Document,
    boxes: &HashMap<BoxId, Edges>,
    shapes: &HashMap<ShapeId, Placed>,
) -> (Vec<&'a Connection>, Vec<Option<[EndSpot; 2]>>) {
    let (placed, ends): (Vec<&Connection>, Vec<LineEnds>) = doc
        .connections()
        .filter_map(|line| {
            let origin = ink::origin_of(frame, line.anchor())?.at.coords();
            Some((line, (line.id(), [line.from(), line.to()], origin)))
        })
        .unzip();
    let spots = place_ends(&ends, &|id| shape_kind(doc, id), boxes, shapes);
    (placed, spots)
}

/// The three corners of an arrowhead, or `None` where the line has no
/// direction.
fn head_ring(tip: [f32; 2], before: [f32; 2], width: f32) -> Option<[[f32; 2]; 3]> {
    let (dx, dy) = (tip[0] - before[0], tip[1] - before[1]);
    let length = dx.hypot(dy);
    if length <= 0. {
        return None;
    }
    let (ux, uy) = (dx / length, dy / length);
    let long = head_length(width);
    let half = HEAD_HALF * long / HEAD_LENGTH;
    let base = [tip[0] - ux * long, tip[1] - uy * long];
    let corner = |side: f32| [base[0] - uy * half * side, base[1] + ux * half * side];
    Some([tip, corner(1.), corner(-1.)])
}

/// How long an arrowhead is on a line of `width`: a thin line's has always
/// been `HEAD_LENGTH` long, and wider lines take larger heads.
fn head_length(width: f32) -> f32 {
    HEAD_LENGTH + (width - 1.75).max(0.) * 2.2
}

/// An arrowhead with its tip on `tip`, pointing away from `before`.
fn add_head(path: &mut Path<Pixels>, tip: [f32; 2], before: [f32; 2], width: f32) {
    let (dx, dy) = (tip[0] - before[0], tip[1] - before[1]);
    let length = dx.hypot(dy);
    if length <= 0. {
        return;
    }
    let (ux, uy) = (dx / length, dy / length);
    let long = head_length(width);
    let half = HEAD_HALF * long / HEAD_LENGTH;
    let base = [tip[0] - ux * long, tip[1] - uy * long];
    let corner = |side: f32| {
        point(
            px(base[0] - uy * half * side),
            px(base[1] + ux * half * side),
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

/// Where one end of a line resolves in a frame: the point, and the side it
/// leaves by when it sits on a box or a shape.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct EndSpot {
    pub at: [f32; 2],
    pub side: Option<BoxSide>,
}

/// What a kept line was built from.
#[derive(Clone, Copy, PartialEq)]
struct LineKey {
    from: EndSpot,
    to: EndSpot,
    heads: (Head, Head),
    look: LineLook,
}

/// One line as a frame shows it.
#[derive(Clone)]
pub struct Line {
    pub id: ConnectionId,
    pub seq: u64,
    pub color: InkColor,
    pub opacity: u8,
    pub label: SharedString,
    pub drawn: Rc<Drawn>,
    /// Where it paints: a sheet of a note page, or over the boxes of a note
    /// space.
    pub on: InkOn,
}

/// The lines of one frame of one revision of the document.
type KeptLines = (Rc<Frame>, Rev, Rc<Vec<Line>>);

/// Every line's path. A path is built again only when one of its ends moved
/// or its look changed, so dragging a box costs the lines that touch it.
#[derive(Default)]
pub struct Curves {
    kept: RefCell<HashMap<ConnectionId, (LineKey, Rc<Drawn>)>>,
    /// The lines of the last frame and document asked about, with no pick
    /// being moved.
    lines: RefCell<Option<KeptLines>>,
}

/// Where a line's end sits in `frame`, or `None` while what it sits on isn't
/// shown.
fn end_spot(
    end: End,
    origin: [f32; 2],
    boxes: &HashMap<BoxId, Edges>,
    shapes: &HashMap<ShapeId, Placed>,
) -> Option<EndSpot> {
    Some(match end.at {
        EndAt::Box { textbox, side } => EndSpot {
            at: box_end(*boxes.get(&textbox)?, side, end.head),
            side: Some(side),
        },
        EndAt::Shape { shape, side } => EndSpot {
            at: shapes.get(&shape)?.side_point(side),
            side: Some(side),
        },
        EndAt::Free { at: [x, y] } => EndSpot {
            at: [origin[0] + x, origin[1] + y],
            side: None,
        },
    })
}

/// The furthest apart, in page units, two line ends on one side sit.
const SPREAD_GAP: f32 = 48.;

/// A side of a box or a shape that line ends sit on.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Seat {
    Box(BoxId, BoxSide),
    Shape(ShapeId, BoxSide),
}

fn seat(end: End) -> Option<Seat> {
    match end.at {
        EndAt::Box { textbox, side } => Some(Seat::Box(textbox, side)),
        EndAt::Shape { shape, side } => Some(Seat::Shape(shape, side)),
        EndAt::Free { .. } => None,
    }
}

/// One line's ends to place: its id, its two ends, and where its anchor
/// resolves.
type LineEnds = (ConnectionId, [End; 2], [f32; 2]);

/// Where each line's two ends sit, in the order given, or `None` for a line
/// whose box or shape isn't shown. Ends that share one side of a box or a
/// shape are spread along it, at most `SPREAD_GAP` apart, in the order of
/// where their other ends are, so lines leaving one side don't meet at its
/// middle and don't cross each other on the way out.
fn place_ends(
    lines: &[LineEnds],
    kind_of: &dyn Fn(ShapeId) -> ShapeKind,
    boxes: &HashMap<BoxId, Edges>,
    shapes: &HashMap<ShapeId, Placed>,
) -> Vec<Option<[EndSpot; 2]>> {
    let mut spots: Vec<Option<[EndSpot; 2]>> = lines
        .iter()
        .map(|(_, [from, to], origin)| {
            Some([
                end_spot(*from, *origin, boxes, shapes)?,
                end_spot(*to, *origin, boxes, shapes)?,
            ])
        })
        .collect();
    let mut seats: HashMap<Seat, Vec<(usize, usize)>> = HashMap::new();
    for (index, (_, ends, _)) in lines.iter().enumerate() {
        if spots[index].is_none() {
            continue;
        }
        for (which, end) in ends.iter().enumerate() {
            if let Some(seat) = seat(*end) {
                seats.entry(seat).or_default().push((index, which));
            }
        }
    }
    for (seat, held) in seats {
        if held.len() < 2 {
            continue;
        }
        let (side, length) = match seat {
            Seat::Box(id, side) => {
                let Some([l, t, r, b]) = boxes.get(&id).copied() else {
                    continue;
                };
                let length = match side {
                    BoxSide::Top | BoxSide::Bottom => r - l,
                    BoxSide::Left | BoxSide::Right => b - t,
                };
                (side, length)
            }
            Seat::Shape(id, side) => {
                let Some(placed) = shapes.get(&id) else {
                    continue;
                };
                (side, placed.side_length(side))
            }
        };
        // Where along the side each end's other end lies, which orders them.
        let mut ranked: Vec<(f32, ConnectionId, usize, usize)> = held
            .iter()
            .filter_map(|&(index, which)| {
                let other = spots[index]?[1 - which].at;
                let along = match seat {
                    Seat::Box(..) => match side {
                        BoxSide::Top | BoxSide::Bottom => other[0],
                        BoxSide::Left | BoxSide::Right => other[1],
                    },
                    Seat::Shape(id, _) => shapes.get(&id)?.along_side(side, other),
                };
                Some((along, lines[index].0, index, which))
            })
            .collect();
        ranked.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)).then(a.3.cmp(&b.3)));
        let count = ranked.len() as f32;
        let gap = (length / (count + 1.)).min(SPREAD_GAP);
        for (rank, &(_, _, index, which)) in ranked.iter().enumerate() {
            let along = (rank as f32 - (count - 1.) / 2.) * gap;
            let end = lines[index].1[which];
            let at = match seat {
                Seat::Box(id, side) => boxes
                    .get(&id)
                    .map(|edges| box_end_along(*edges, side, end.head, along)),
                Seat::Shape(id, side) => shapes
                    .get(&id)
                    .map(|placed| placed.side_point_along(kind_of(id), side, along)),
            };
            if let (Some(at), Some(spot)) = (at, spots[index].as_mut()) {
                spot[which].at = at;
            }
        }
    }
    spots
}

impl Curves {
    /// The lines of `doc` as `frame` shows them, oldest first, with one whose
    /// box, shape, or anchor `frame` doesn't hold left out. A line a pick's
    /// drag carries shows where the drag has taken it.
    fn lines(
        &self,
        frame: &Rc<Frame>,
        doc: &Document,
        preview: Option<&PickPreview>,
    ) -> Rc<Vec<Line>> {
        if doc.connections().len() == 0 {
            return Rc::default();
        }
        if preview.is_none()
            && let Some((kept, rev, lines)) = &*self.lines.borrow()
            && Rc::ptr_eq(kept, frame)
            && *rev == doc.rev()
        {
            return lines.clone();
        }
        let boxes: HashMap<BoxId, Edges> = frame
            .boxes()
            .iter()
            .map(|column| (column.id, box_edges(column)))
            .collect();
        let shapes: HashMap<ShapeId, Placed> = doc
            .shapes()
            .filter_map(|shape| {
                let placed = super::picks::placed_shape(frame, shape)?;
                let placed = preview.map_or(placed, |preview| preview.shape(shape.id(), placed));
                Some((shape.id(), placed))
            })
            .collect();
        let mut kept = self.kept.borrow_mut();
        kept.retain(|id, _| doc.connection(*id).is_some());
        // Each line's ends, carried by a drag in progress.
        let (placed, ends): (Vec<(&Connection, InkOn)>, Vec<LineEnds>) = doc
            .connections()
            .filter_map(|connection| {
                let origin = ink::origin_of(frame, connection.anchor())?;
                let end = |end: End, from_end: bool| {
                    preview.map_or(end, |preview| {
                        preview.line_end(connection.id(), end, origin.at, from_end)
                    })
                };
                let ends = [end(connection.from(), true), end(connection.to(), false)];
                Some((
                    (connection, origin.on),
                    (connection.id(), ends, origin.at.coords()),
                ))
            })
            .unzip();
        let spots = place_ends(&ends, &|id| shape_kind(doc, id), &boxes, &shapes);
        let mut lines: Vec<Line> = placed
            .into_iter()
            .zip(spots)
            .filter_map(|((connection, on), spots)| {
                let [from_spot, to_spot] = spots?;
                let (from, to) = (connection.from(), connection.to());
                let look = connection.look();
                let key = LineKey {
                    from: from_spot,
                    to: to_spot,
                    heads: (from.head, to.head),
                    look: LineLook {
                        line: connection.line(),
                        width: look.width,
                        dash: look.dash,
                        rough: look.rough,
                        seed: sketch::seed_of(connection.id().to_bytes()),
                        bend: preview.map_or(connection.bend(), |preview| {
                            preview.line_bend(connection.id(), connection.bend())
                        }),
                    },
                };
                let drawn = match kept.get(&connection.id()) {
                    Some((was, drawn)) if *was == key => drawn.clone(),
                    _ => {
                        let drawn = Rc::new(Drawn::line(key.from, key.to, key.heads, key.look));
                        kept.insert(connection.id(), (key, drawn.clone()));
                        drawn
                    }
                };
                Some(line_of(connection, drawn, on))
            })
            .collect();
        lines.sort_by_key(|line| (line.seq, line.id));
        let lines = Rc::new(lines);
        if preview.is_none() {
            *self.lines.borrow_mut() = Some((frame.clone(), doc.rev(), lines.clone()));
        }
        lines
    }
}

fn line_of(connection: &Connection, drawn: Rc<Drawn>, on: InkOn) -> Line {
    let look = connection.look();
    Line {
        id: connection.id(),
        seq: connection.seq(),
        color: look.stroke,
        opacity: look.opacity,
        label: connection.label().to_owned().into(),
        drawn,
        on,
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
    id: Labelled,
    field: Entity<TextField>,
    _events: [Subscription; 3],
    /// The label reaches the note when the field closes, so a Windows
    /// session end waits while it is open.
    _held: crate::platform::HeldInput,
}

/// What a label's field writes: a connection's label, or a frame's title.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Labelled {
    Line(ConnectionId),
    Frame(ShapeId),
}

impl DocumentEditor {
    /// The connections as the last painted frame shows them.
    pub(super) fn canvas_lines(&self, frame: &Frame, cx: &App) -> Rc<Vec<Line>> {
        let Some(current) = &self.frame else {
            return Rc::default();
        };
        if !std::ptr::eq(frame, &**current) {
            return Rc::default();
        }
        self.curves.lines(current, self.document(cx), None)
    }

    /// The lines as the pick being dragged shows them, or as they are.
    pub(super) fn lines_now(&self, frame: &Frame, cx: &App) -> Rc<Vec<Line>> {
        let preview = self.pick_preview(cx);
        let Some(current) = &self.frame else {
            return Rc::default();
        };
        if !std::ptr::eq(frame, &**current) {
            return Rc::default();
        }
        self.curves
            .lines(current, self.document(cx), preview.as_ref())
    }

    /// The connection a press at `at` lands on: its curve or its label,
    /// the newest first.
    /// `locked` also looks at locked lines, which only a right press
    /// reaches.
    pub(super) fn line_at(
        &self,
        frame: &Frame,
        at: PagePoint,
        locked: bool,
        cx: &App,
    ) -> Option<ConnectionId> {
        let [x, y] = at.coords();
        let reach = f32::from(self.view.page_length(HIT_REACH));
        let doc = self.document(cx);
        self.canvas_lines(frame, cx)
            .iter()
            .rev()
            .filter(|line| locked || doc.connection(line.id).is_none_or(|l| !l.locked()))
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
            .lines_now(frame, cx)
            .iter()
            .filter(|line| {
                let [l, t, r, b] = line.drawn.bounds;
                r >= view[0] && l <= view[2] && b >= view[1] && t <= view[3]
            })
            .map(|line| LinePaint {
                drawn: line.drawn.clone(),
                color: theme.ink(line.color),
                label: line.label.clone(),
                picked: picked == Some(line.id),
            })
            .collect();
        (paints, self.line_preview(frame, cx))
    }

    /// The curve from a connection's start to where it would land.
    fn line_preview(&self, frame: &Frame, cx: &App) -> Option<Rc<Drawn>> {
        let bounds_of = |id: BoxId| {
            frame
                .boxes()
                .iter()
                .find(|column| column.id == id)
                .map(box_edges)
        };
        let end_of = |node: Node, side: BoxSide, head: Head| match node {
            Node::Box(id) => Some(box_end(bounds_of(id)?, side, head)),
            Node::Shape(id) => self.shape_side(frame, id, side, cx),
        };
        let (from, out, to, back) = match self.canvas.as_ref()?.pointer {
            Pointer::Connecting {
                from,
                side,
                to,
                over,
            } => {
                let start = end_of(from, side, Head::None)?;
                match over {
                    Some((target, back)) => {
                        let end = end_of(target, back, Head::Arrow)?;
                        (start, side, end, back)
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
                let ends = (box_end(a, out, Head::None), box_end(b, back, Head::Arrow));
                (ends.0, out, ends.1, back)
            }
            _ => return None,
        };
        Some(Rc::new(Drawn::line(
            EndSpot {
                at: from,
                side: Some(out),
            },
            EndSpot {
                at: to,
                side: Some(back),
            },
            (Head::None, Head::Arrow),
            LineLook {
                line: LineStyle::Curve,
                width: InkWidth::Fine,
                dash: Dash::Solid,
                rough: Rough::None,
                seed: 0,
                bend: None,
            },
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
        // With no other box to aim at it still aims, so `N` can make one.
        if let Some(canvas) = &mut self.canvas {
            canvas.pointer = Pointer::Aiming { from, target };
        }
        cx.notify();
    }

    /// What a screen reader is told while `Ctrl+L` aims: from which box, at
    /// which, and the keys. `None` when nothing aims.
    pub(super) fn aim_status(&self, cx: &App) -> Option<SharedString> {
        let Some(Pointer::Aiming { from, target }) = self.canvas.as_ref().map(|c| &c.pointer)
        else {
            return None;
        };
        let name = |id: BoxId| {
            let spoken = self.spoken_box(id, cx);
            match spoken.trim() {
                "" => tr("empty box").to_owned(),
                words => trcf!("quoted name", "\u{201c}{name}\u{201d}", name = words),
            }
        };
        Some(
            match target {
                Some(to) => trf!(
                    "Joining a line. From: {from}. To: {to}. Tab for the next box, Enter joins them; N makes a new box, F a new flashcard, Esc stops.",
                    from = name(*from),
                    to = name(*to)
                ),
                None => trf!(
                    "Joining a line. From: {from}. No other box to join it to; N makes a new box, F a new flashcard, Esc stops.",
                    from = name(*from)
                ),
            }
            .into(),
        )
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
            .map(|column| column.touch());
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
                .map(box_edges)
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
    pub(super) fn picked_line<'a>(&self, cx: &'a App) -> Option<&'a Connection> {
        match self.canvas.as_ref()?.pointer {
            Pointer::Line { id } => self.document_connection(id, cx),
            _ => None,
        }
    }

    fn document_connection<'a>(&self, id: ConnectionId, cx: &'a App) -> Option<&'a Connection> {
        self.library.read(cx).shown(self.space)?.connection(id)
    }

    /// The box picked now, when it is the whole pick.
    pub(super) fn lone_box(&self) -> Option<BoxId> {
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
        self.open_field(Labelled::Line(id), &label, window, cx);
    }

    /// Opens the title's field over a frame's title, which holds the keys
    /// as a connection's label's field does.
    pub(super) fn open_frame_title(
        &mut self,
        id: ShapeId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(title) = self
            .document(cx)
            .shape(id)
            .filter(|shape| shape.kind().is_frame())
            .map(|shape| shape.title().to_owned())
        else {
            return;
        };
        self.open_field(Labelled::Frame(id), &title, window, cx);
    }

    /// The frame whose title's field is open.
    pub(super) fn renaming_frame(&self) -> Option<ShapeId> {
        match self.canvas.as_ref()?.label.as_ref()?.id {
            Labelled::Frame(id) => Some(id),
            Labelled::Line(_) => None,
        }
    }

    fn open_field(
        &mut self,
        id: Labelled,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let field = cx.new(|cx| {
            let mut field = match id {
                Labelled::Line(_) => TextField::new(tx("Label"), cx).named(tx("Connection label")),
                Labelled::Frame(_) => TextField::new(tx("Title"), cx).named(tx("Frame title")),
            }
            .compact();
            field.set_text(text, cx);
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
                _held: crate::platform::HeldInput::new(),
            });
        }
        cx.notify();
    }

    /// Whether a label or an image's alt text is being typed, when the keys
    /// belong to its field.
    pub(super) fn labelling(&self) -> bool {
        self.writing_alt()
            || self.writing_link()
            || self
                .canvas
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
        if keep && let Some(change) = self.field_edit(edit.id, text, cx) {
            self.begin_input();
            let at = match edit.id {
                Labelled::Line(id) => Selected::Connection(id),
                Labelled::Frame(_) => self.canvas_selected(),
            };
            self.commit(at, change, window, cx);
        }
        cx.notify();
    }

    /// The edit that keeps what a field says, when it changes anything.
    fn field_edit(&self, id: Labelled, text: String, cx: &App) -> Option<Edit> {
        match id {
            Labelled::Line(id) => {
                let same = self
                    .document_connection(id, cx)
                    .is_none_or(|line| line.label() == flumen_model::clean_label(&text));
                let change = ConnectionChange::Label(text);
                (!same).then_some(Edit::ChangeConnection { id, change })
            }
            Labelled::Frame(id) => {
                let same = self
                    .document(cx)
                    .shape(id)
                    .is_none_or(|shape| shape.title() == flumen_model::clean_frame_title(&text));
                (!same).then_some(Edit::SetFrameTitle { id, title: text })
            }
        }
    }

    /// Keeps what the label's field says and closes it, without moving the
    /// keys: they have left the field, or its note is closing.
    pub fn keep_label(&mut self, cx: &mut App) {
        self.keep_alt(cx);
        let Some(edit) = self.canvas.as_mut().and_then(|canvas| canvas.label.take()) else {
            return;
        };
        let text = edit.field.read(cx).text().to_owned();
        let Some(change) = self.field_edit(edit.id, text, cx) else {
            return;
        };
        self.begin_input();
        let (space, now) = (self.space, Clock::now(cx));
        let at = match edit.id {
            Labelled::Line(id) => Selected::Connection(id),
            Labelled::Frame(_) => self.canvas_selected(),
        };
        self.library
            .update(cx, |library, _| library.edit(space, at, change, now));
    }

    /// The field over a connection's label while it is typed, centred on
    /// the line's middle, where the label paints.
    fn line_label_field(&self, frame: &Frame, theme: &Theme, cx: &App) -> Option<AnyElement> {
        let edit = self.canvas.as_ref()?.label.as_ref()?;
        let Labelled::Line(id) = edit.id else {
            return None;
        };
        let field = edit.field.clone();
        let lines = self.canvas_lines(frame, cx);
        let middle = lines.iter().find(|line| line.id == id)?.drawn.middle;
        let spot =
            self.view.to_window(PagePoint::new(middle[0], middle[1])) - self.view.viewport().origin;
        let width = px(180.);
        Some(
            div()
                .id("line-label-field")
                .absolute()
                .left(spot.x - width / 2.)
                .top(spot.y - px(15.))
                .w(width)
                .rounded(px(6.))
                .border_1()
                .border_color(theme.border)
                .bg(theme.surface)
                .shadow_sm()
                .occlude()
                .child(field)
                .child(probe("line-label-field", 0))
                .into_any_element(),
        )
    }

    /// The field over a frame's title while it is renamed, where the title
    /// paints.
    fn frame_title_field(&self, theme: &Theme, cx: &App) -> Option<AnyElement> {
        let id = self.renaming_frame()?;
        let field = self.canvas.as_ref()?.label.as_ref()?.field.clone();
        let frame = self.frame.clone()?;
        let placed = super::picks::placed_shape(&frame, self.document(cx).shape(id)?)?;
        let [l, t, ..] = placed.bounds();
        let at = PagePoint::new(l, t - f32::from(super::surface::LINE_LABEL_HEIGHT) - 4.);
        let spot = self.view.to_window(at) - self.view.viewport().origin;
        Some(
            div()
                .id("frame-title")
                .absolute()
                .left(spot.x)
                .top(spot.y)
                .w(px(200.))
                .rounded(px(6.))
                .border_1()
                .border_color(theme.border)
                .bg(theme.surface)
                .shadow_sm()
                .occlude()
                .child(field)
                .child(probe("frame-title", 0))
                .into_any_element(),
        )
    }

    /// What floats over a note space's pick: a line's label's field or a
    /// frame's title's while it is typed, or an image's alt text's. A
    /// picked box has no bar of its own; the settings panel holds its look,
    /// and the right-click menu and `Del` delete it. On Pages, the bar
    /// above a picked image holds its alt text.
    pub(super) fn floating_bar(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.draw.is_some() {
            return None;
        }
        if let Some(field) = self.frame_title_field(theme, cx) {
            return Some(field);
        }
        let frame = self.frame.clone()?;
        // A line's colour and arrowheads are in the settings panel; only
        // its label's field shows, on the line itself.
        if let Some(field) = self.line_label_field(&frame, theme, cx) {
            return Some(field);
        }
        if self.picked_line(cx).is_some() {
            return None;
        }
        if self.canvas.is_none() {
            return self.page_image_bar(&frame, theme, cx);
        }
        self.canvas_alt_field(&frame, theme, cx)
    }

    /// The bar centred above `at`, kept inside the view, and below `at` when
    /// there is no room above it.
    pub(super) fn place_bar(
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
        [id] if picked.only_boxes() => Some(id),
        _ => None,
    }
}

pub(super) fn text_button(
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

    fn box_id(n: u8) -> BoxId {
        BoxId::from_bytes(&[n; 16]).unwrap()
    }

    fn line_id(n: u8) -> ConnectionId {
        ConnectionId::from_bytes(&[n; 16]).unwrap()
    }

    fn joined(n: u8, from: (u8, BoxSide), to: (u8, BoxSide)) -> LineEnds {
        let end = |(id, side): (u8, BoxSide)| End::on_box(box_id(id), side, Head::None);
        (line_id(n), [end(from), end(to)], [0., 0.])
    }

    #[test]
    fn lines_leaving_one_side_spread_along_it_in_the_order_of_their_other_ends() {
        // One box on the left, joined from its right side to three boxes
        // stacked on the right, listed out of order.
        let boxes = HashMap::from([
            (box_id(1), [0., 0., 100., 200.]),
            (box_id(2), [300., 0., 400., 40.]),
            (box_id(3), [300., 100., 400., 140.]),
            (box_id(4), [300., 200., 400., 240.]),
        ]);
        let lines = [
            joined(1, (1, BoxSide::Right), (4, BoxSide::Left)),
            joined(2, (1, BoxSide::Right), (2, BoxSide::Left)),
            joined(3, (1, BoxSide::Right), (3, BoxSide::Left)),
        ];
        let spots = place_ends(&lines, &|_| ShapeKind::Rectangle, &boxes, &HashMap::new());
        let starts: Vec<[f32; 2]> = spots.iter().map(|s| s.unwrap()[0].at).collect();
        // The top line goes to the top box, and they sit a gap apart around
        // the middle of the side.
        assert_eq!(starts[1], [100., 100. - SPREAD_GAP]);
        assert_eq!(starts[2], [100., 100.]);
        assert_eq!(starts[0], [100., 100. + SPREAD_GAP]);
        // An end alone on its side stays at the middle.
        assert_eq!(spots[0].unwrap()[1].at, [300., 220.]);
    }

    #[test]
    fn a_short_side_spreads_its_ends_evenly_within_it() {
        let boxes = HashMap::from([
            (box_id(1), [0., 0., 100., 30.]),
            (box_id(2), [300., 0., 400., 30.]),
        ]);
        let lines = [
            joined(1, (1, BoxSide::Right), (2, BoxSide::Left)),
            joined(2, (1, BoxSide::Right), (2, BoxSide::Top)),
        ];
        let spots = place_ends(&lines, &|_| ShapeKind::Rectangle, &boxes, &HashMap::new());
        for spot in &spots {
            let [x, y] = spot.unwrap()[0].at;
            assert_eq!(x, 100.);
            assert!((0. ..=30.).contains(&y), "{y} stays on the side");
        }
        assert_ne!(spots[0].unwrap()[0].at, spots[1].unwrap()[0].at);
    }

    #[test]
    fn a_shape_side_spreads_along_its_outline() {
        let placed = Placed {
            at: [0., 0.],
            size: [100., 100.],
            angle: 0.,
        };
        // On an ellipse an end off the middle sits on the curve, inside the
        // box's edge.
        let [x, y] = placed.side_point_along(ShapeKind::Ellipse, BoxSide::Top, 30.);
        assert!((x - 80.).abs() < 0.01);
        assert!((y - 10.).abs() < 0.01, "{y}");
        let [_, y] = placed.side_point_along(ShapeKind::Rectangle, BoxSide::Top, 30.);
        assert_eq!(y, 0.);
    }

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
    fn a_bent_line_runs_through_its_bend_and_an_elbow_ignores_it() {
        let free = |at| EndSpot { at, side: None };
        let (from, to) = (free([0., 0.]), free([100., 0.]));
        let bend = Some([0., 40.]);
        for style in [LineStyle::Straight, LineStyle::Curve] {
            let points = route(from, to, style, bend);
            assert_eq!(points[0], [0., 0.]);
            assert_eq!(points[points.len() - 1], [100., 0.]);
            assert_eq!(points[SEGMENTS / 2], [50., 40.], "it runs through the bend");
            // Each end leaves toward the bend, so an arrowhead points along it.
            assert!(points[1][1] > 0. && points[points.len() - 2][1] > 0.);
        }
        assert_eq!(
            route(from, to, LineStyle::Elbow, bend),
            route(from, to, LineStyle::Elbow, None)
        );

        let look = LineLook {
            line: LineStyle::Straight,
            width: InkWidth::Fine,
            dash: Dash::Solid,
            rough: Rough::None,
            seed: 0,
            bend,
        };
        let drawn = Drawn::line(from, to, (Head::None, Head::Arrow), look);
        assert_eq!(drawn.knee, [50., 40.], "the handle sits on the bend");
        assert_eq!(drawn.rest, [50., 0.], "and goes back to the middle");
        assert!(
            (drawn.middle[1] - 40.).abs() < 0.5,
            "the label sits on the curve"
        );
        let unbent = LineLook { bend: None, ..look };
        let straight = Drawn::line(from, to, (Head::None, Head::Arrow), unbent);
        assert_eq!((straight.knee, straight.rest), ([50., 0.], [50., 0.]));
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
