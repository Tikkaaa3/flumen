//! Checks a canvas's layout as the editor lays it out: how tall each box
//! is, how wide a box's text runs, and where lines and their labels run
//! into boxes or each other. The AI apps' tools report these so a model can
//! fix a diagram it can't see.

use std::collections::HashMap;

use flumen_model::{BoxId, ConnectionId, Document, ShapeId, ShapeKind, shape_label};
use gpui::WindowTextSystem;

use super::canvas_export::measure_label_width;
use super::connect::{self, Edges};
use super::drawings::{place_box, place_document};
use super::drawn::Placed;
use super::picks::placed_shape;
use super::surface::{Frame, LINE_LABEL_HEIGHT, LINE_LABEL_PAD};

/// How far inside a box's outline a line must reach to count as running
/// through it, so one that only grazes its border doesn't.
const GRAZE: f32 = 2.;
/// How close outside a box's border a line may pass before it reads as
/// clipping the box, a near miss.
pub const NEAR: f32 = 6.;
/// Two lines this close side by side, or closer, read as one.
const SIDE_BY_SIDE: f32 = 3.;
/// How far two lines must run side by side to be reported.
pub const ALONG: f32 = 30.;
/// The steepest turn between two lines' segments that still counts as
/// running side by side: the sine of 10 degrees.
const PARALLEL: f32 = 0.17;
/// How far apart the points tested along a line are, so a straight
/// segment can't step over a shape.
const STEP: f32 = 4.;
/// How far from an end two lines share they may run together, as lines
/// fanning out of one side of a box do.
const FAN: f32 = 40.;

/// Where a line or its label runs into something it shouldn't.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Crossing {
    /// A line runs through a box that isn't at either of its ends, or, with
    /// `near`, passes within `NEAR` of its border.
    Through {
        line: ConnectionId,
        node: BoxId,
        near: bool,
    },
    /// A line's label sits on a box.
    LabelOnNode { line: ConnectionId, node: BoxId },
    /// Two lines' labels sit on each other.
    LabelsMeet { a: ConnectionId, b: ConnectionId },
    /// A line's label sits on a shape's outline, which runs through its
    /// words. The shapes at the line's own ends count too.
    LabelOnShape { line: ConnectionId, shape: ShapeId },
    /// A shape's label runs out past the shape's outline, or wraps onto
    /// another row because the shape is too narrow for it.
    LabelOverflow { shape: ShapeId, label: BoxId },
    /// A line runs through a shape that isn't at either of its ends and
    /// isn't around either of them.
    ThroughShape { line: ConnectionId, shape: ShapeId },
    /// A line runs along a shape's outline, within `NEAR` of it on either
    /// side, for `ALONG` or more, so it reads as part of the outline. The
    /// shapes at its ends don't count; a band around an end does.
    AlongShape { line: ConnectionId, shape: ShapeId },
    /// A line runs under another line's label, which paints over it, or,
    /// with `near`, passes within `NEAR` of the label, so it looks like it
    /// touches it.
    LineOverLabel {
        line: ConnectionId,
        other: ConnectionId,
        near: bool,
    },
    /// Two lines run along each other, `SIDE_BY_SIDE` apart or closer, for
    /// `ALONG` or more.
    LinesOverlap { a: ConnectionId, b: ConnectionId },
    /// Two lines cross each other, first at `at` (rounded), more than `FAN`
    /// from an end they share.
    LinesCross {
        a: ConnectionId,
        b: ConnectionId,
        at: [i32; 2],
    },
}

/// A canvas as the editor lays it out.
pub struct CanvasCheck {
    /// Each box's outer height, matching `Column::outline()`.
    pub heights: HashMap<BoxId, f32>,
    pub crossings: Vec<Crossing>,
    /// Each line's drawn route, as points along it.
    pub routes: HashMap<ConnectionId, Vec<[f32; 2]>>,
}

/// Lays `document` out once and checks it.
pub fn check_canvas(document: &Document, text_system: &WindowTextSystem) -> CanvasCheck {
    let frame = place_document(document, text_system);
    let heights = frame
        .boxes()
        .iter()
        .map(|column| (column.id, f32::from(column.outline().size.height)))
        .collect();
    let mut routes = connect::line_routes(&frame, document);
    routes.sort_by_key(|route| route.id);
    let crossings = crossings(&frame, document, &routes, |label| {
        measure_label_width(label, text_system) + f32::from(LINE_LABEL_PAD) * 2.
    });
    let routes = routes
        .into_iter()
        .map(|route| (route.id, route.samples))
        .collect();
    CanvasCheck {
        heights,
        crossings,
        routes,
    }
}

/// Each box's outer height, as `check_canvas` gives it, and how wide its
/// widest row of text runs, as `measure_box` gives it, from one layout of
/// the note and without the crossing checks, which cost far more on a big
/// canvas.
pub fn box_sizes(
    document: &Document,
    text_system: &WindowTextSystem,
) -> (HashMap<BoxId, f32>, HashMap<BoxId, f32>) {
    let frame = place_document(document, text_system);
    let heights = frame
        .boxes()
        .iter()
        .map(|column| (column.id, f32::from(column.outline().size.height)))
        .collect();
    let widest = frame
        .boxes()
        .iter()
        .map(|column| (column.id, widest_row(document, &frame, column)))
        .collect();
    (heights, widest)
}

/// How wide `column`'s widest row runs on `frame`, its block's insets
/// included, as a box that fits its text counts it. Zero for a box with a
/// panel (a card, code, a callout, a table) or an image, which keeps its
/// width.
fn widest_row(document: &Document, frame: &Frame, column: &super::surface::Column) -> f32 {
    let mut widest = 0f32;
    for ix in column.blocks.clone() {
        let Some(block) = document.block(frame.id(ix)) else {
            return 0.;
        };
        if !super::fit::fits_kind(block.kind()) {
            return 0.;
        }
        let Some(layout) = frame.layout(ix) else {
            continue;
        };
        let style = &layout.style;
        for row in 0..layout.rows().len() {
            widest = widest.max(f32::from(
                layout.text_width(row) + style.inset + style.right,
            ));
        }
    }
    widest
}

/// How wide and tall a line's label shows, as `check_canvas` counts it, or
/// `None` for a line with no label.
pub fn line_label_size(label: &str, text_system: &WindowTextSystem) -> Option<(f32, f32)> {
    (!label.is_empty()).then(|| {
        (
            measure_label_width(label, text_system) + f32::from(LINE_LABEL_PAD) * 2.,
            f32::from(LINE_LABEL_HEIGHT),
        )
    })
}

/// How wide box `id`'s widest row runs and how tall its text is, as the
/// editor lays it out, without any least height the box keeps. Zero when the box isn't on the canvas.
pub fn measure_box(document: &Document, id: BoxId, text_system: &WindowTextSystem) -> [f32; 2] {
    let frame = place_document(document, text_system);
    let Some(column) = frame.boxes().iter().find(|column| column.id == id) else {
        return [0., 0.];
    };
    let widest = column
        .blocks
        .clone()
        .filter_map(|block| frame.layout(block))
        .flat_map(|layout| (0..layout.rows().len()).map(|row| f32::from(layout.text_width(row))))
        .fold(0., f32::max);
    [widest, f32::from(column.text_height)]
}

/// `measure_box` from box `id`'s own text alone, which costs no more as the
/// note grows, so a label is measured again as it is typed.
pub fn measure_lone_box(
    document: &Document,
    id: BoxId,
    text_system: &WindowTextSystem,
) -> [f32; 2] {
    let Some(frame) = place_box(document, id, text_system) else {
        return [0., 0.];
    };
    let Some(column) = frame.boxes().first() else {
        return [0., 0.];
    };
    let widest = column
        .blocks
        .clone()
        .filter_map(|block| frame.layout(block))
        .flat_map(|layout| (0..layout.rows().len()).map(|row| f32::from(layout.text_width(row))))
        .fold(0., f32::max);
    [widest, f32::from(column.text_height)]
}

/// What runs into what on `frame`, with `routes` its lines as drawn, in
/// id order, and `label_width` giving how wide a line's label shows.
///
/// Each pair of things is first tested by the boxes around them, grown by
/// more than any test below reaches, so on a big note space only what is
/// near each line is tested point by point.
fn crossings(
    frame: &Frame,
    doc: &Document,
    routes: &[connect::Route],
    label_width: impl Fn(&str) -> f32,
) -> Vec<Crossing> {
    let mut boxes: Vec<(BoxId, Edges)> = frame
        .boxes()
        .iter()
        .map(|column| (column.id, connect::edges(column.outline())))
        .collect();
    boxes.sort_by_key(|(id, _)| *id);
    // A frame lies under what it holds by design, so it runs into nothing.
    let mut shapes: Vec<(ShapeId, Placed, ShapeKind)> = doc
        .shapes()
        .filter(|shape| !shape.kind().is_frame())
        .filter_map(|shape| Some((shape.id(), placed_shape(frame, shape)?, shape.kind())))
        .collect();
    shapes.sort_by_key(|(id, ..)| *id);
    // Around each shape, turned or not, with room for every reach below.
    let shape_bounds: Vec<Edges> = shapes
        .iter()
        .map(|(_, placed, _)| grow(placed.bounds(), REACH))
        .collect();
    let route_bounds: Vec<Edges> = routes
        .iter()
        .map(|route| grow(bounds_of(&route.samples), REACH))
        .collect();
    // A label node can run past a small shape's side, where a line leaves it.
    let labels_of: HashMap<BoxId, ShapeId> = doc
        .shapes()
        .filter_map(|shape| Some((shape_label(doc, shape.id())?, shape.id())))
        .collect();

    let mut found = Vec::new();
    for (shape, placed, kind) in &shapes {
        if let Some(label) = shape_label(doc, *shape)
            && label_overflows(frame, doc, label, placed, *kind)
        {
            found.push(Crossing::LabelOverflow {
                shape: *shape,
                label,
            });
        }
    }

    // Each label as it shows, halfway along its line.
    let tall = f32::from(LINE_LABEL_HEIGHT) / 2.;
    let labels: Vec<(ConnectionId, Edges)> = routes
        .iter()
        .filter(|route| !route.label.is_empty())
        .map(|route| {
            let half = label_width(&route.label) / 2.;
            let [x, y] = route.middle;
            (route.id, [x - half, y - tall, x + half, y + tall])
        })
        .collect();

    for (rx, route) in routes.iter().enumerate() {
        let around = route_bounds[rx];
        let segments: Vec<([f32; 2], [f32; 2])> = route
            .samples
            .windows(2)
            .map(|pair| (pair[0], pair[1]))
            .collect();
        let enters = |edges: Edges| segments.iter().any(|(a, b)| segment_meets(*a, *b, edges));
        let (Some(first), Some(last)) = (route.samples.first(), route.samples.last()) else {
            continue;
        };
        for (node, edges) in &boxes {
            if route.ends.contains(&Some(*node)) || !may_meet(around, *edges) {
                continue;
            }
            let inside = grow(*edges, -GRAZE);
            // A label on a shape at one of the line's ends may run past the
            // shape where the line leaves it; past that, the line may not
            // run over it.
            if let Some(shape) = labels_of.get(node)
                && route.shapes.contains(&Some(*shape))
            {
                let anchors: Vec<[f32; 2]> = [(0, *first), (1, *last)]
                    .into_iter()
                    .filter(|(end, _)| route.shapes[*end] == Some(*shape))
                    .map(|(_, at)| at)
                    .collect();
                let clear = |at: [f32; 2]| {
                    anchors
                        .iter()
                        .all(|anchor| (at[0] - anchor[0]).hypot(at[1] - anchor[1]) > NEAR)
                };
                let over = segments.iter().any(|(a, b)| {
                    part_in(*a, *b, inside).is_some_and(|(p, q)| clear(p) || clear(q))
                });
                if over {
                    found.push(Crossing::Through {
                        line: route.id,
                        node: *node,
                        near: false,
                    });
                }
                continue;
            }
            let near = if enters(inside) {
                false
            } else if enters(grow(*edges, NEAR)) {
                true
            } else {
                continue;
            };
            found.push(Crossing::Through {
                line: route.id,
                node: *node,
                near,
            });
        }
        for (sx, (shape, placed, kind)) in shapes.iter().enumerate() {
            // A band or frame around one of its ends is meant to hold it.
            if !may_meet(around, shape_bounds[sx])
                || route.shapes.contains(&Some(*shape))
                || placed.holds(*kind, *first, NEAR)
                || placed.holds(*kind, *last, NEAR)
            {
                continue;
            }
            if points_along(&route.samples).any(|at| placed.holds(*kind, at, -GRAZE)) {
                found.push(Crossing::ThroughShape {
                    line: route.id,
                    shape: *shape,
                });
            }
        }
        for (sx, (shape, placed, kind)) in shapes.iter().enumerate() {
            if !may_meet(around, shape_bounds[sx])
                || route.shapes.contains(&Some(*shape))
                || found.contains(&Crossing::ThroughShape {
                    line: route.id,
                    shape: *shape,
                })
            {
                continue;
            }
            if along_outline(&route.samples, |at| placed.on_outline(*kind, at, NEAR)) >= ALONG {
                found.push(Crossing::AlongShape {
                    line: route.id,
                    shape: *shape,
                });
            }
        }
        for (other, label) in &labels {
            if *other == route.id || !may_meet(around, *label) {
                continue;
            }
            let near = if enters(grow(*label, -GRAZE)) {
                false
            } else if enters(grow(*label, NEAR)) {
                true
            } else {
                continue;
            };
            found.push(Crossing::LineOverLabel {
                line: route.id,
                other: *other,
                near,
            });
        }
    }

    for (ix, (line, label)) in labels.iter().enumerate() {
        for (node, edges) in &boxes {
            if meet(*label, *edges) {
                found.push(Crossing::LabelOnNode {
                    line: *line,
                    node: *node,
                });
            }
        }
        for (other, edges) in &labels[..ix] {
            if meet(*label, *edges) {
                found.push(Crossing::LabelsMeet {
                    a: *other,
                    b: *line,
                });
            }
        }
        for (sx, (shape, placed, kind)) in shapes.iter().enumerate() {
            // Every point over the label is tested against the outline, so
            // only a shape near it is.
            if may_meet(*label, shape_bounds[sx])
                && points_in(grow(*label, -GRAZE)).any(|at| placed.on_outline(*kind, at, GRAZE))
            {
                found.push(Crossing::LabelOnShape {
                    line: *line,
                    shape: *shape,
                });
            }
        }
    }

    for (ix, a) in routes.iter().enumerate() {
        for (b, around) in routes[ix + 1..].iter().zip(&route_bounds[ix + 1..]) {
            if !may_meet(route_bounds[ix], *around) {
                continue;
            }
            if side_by_side(&a.samples, &b.samples) >= ALONG {
                found.push(Crossing::LinesOverlap { a: a.id, b: b.id });
            } else if let Some([x, y]) = cross_point(&a.samples, &b.samples) {
                found.push(Crossing::LinesCross {
                    a: a.id,
                    b: b.id,
                    at: [x.round() as i32, y.round() as i32],
                });
            }
        }
    }
    found
}

/// How far past a line or a shape the boxes around them reach, for the
/// first test of a pair: more than any test reaches (`NEAR` past a turned
/// outline, `SIDE_BY_SIDE` between lines).
const REACH: f32 = NEAR * 2. + SIDE_BY_SIDE + 1.;

/// The box around `points`, as `[l, t, r, b]`.
fn bounds_of(points: &[[f32; 2]]) -> Edges {
    points.iter().fold(
        [f32::MAX, f32::MAX, f32::MIN, f32::MIN],
        |[l, t, r, b], [x, y]| [l.min(*x), t.min(*y), r.max(*x), b.max(*y)],
    )
}

/// Whether the boxes `a` and `b` touch or overlap at all: the first,
/// cheap test of a pair.
fn may_meet(a: Edges, b: Edges) -> bool {
    a[0] <= b[2] && b[0] <= a[2] && a[1] <= b[3] && b[1] <= a[3]
}

/// `edges` grown by `by` on every side, or shrunk when `by` is negative.
fn grow([l, t, r, b]: Edges, by: f32) -> Edges {
    [l - by, t - by, r + by, b + by]
}

/// Whether shape label `label` runs out past its shape's outline, or wraps
/// onto more rows than its text has lines.
fn label_overflows(
    frame: &Frame,
    doc: &Document,
    label: BoxId,
    placed: &Placed,
    kind: ShapeKind,
) -> bool {
    let Some(column) = frame.boxes().iter().find(|column| column.id == label) else {
        return false;
    };
    let [l, t, r, b] = connect::edges(column.bounds);
    let out = [[l, t], [r, t], [r, b], [l, b]]
        .into_iter()
        .any(|corner| !placed.holds(kind, corner, 1.));
    let wraps = column.blocks.clone().any(|ix| {
        let lines = doc
            .get(ix)
            .map_or(1, |block| block.text().lines().count().max(1));
        frame
            .layout(ix)
            .is_some_and(|layout| layout.rows().len() > lines)
    });
    out || wraps
}

/// The points along the line through `samples`, no more than `STEP` apart.
fn points_along(samples: &[[f32; 2]]) -> impl Iterator<Item = [f32; 2]> + '_ {
    let first = samples.first().copied().into_iter();
    first.chain(samples.windows(2).flat_map(|pair| {
        let (a, b) = (pair[0], pair[1]);
        let steps = ((b[0] - a[0]).hypot(b[1] - a[1]) / STEP).ceil().max(1.) as usize;
        (1..=steps).map(move |n| {
            let t = n as f32 / steps as f32;
            [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
        })
    }))
}

/// The longest stretch of the line through `samples` whose points are all
/// `close` to an outline.
fn along_outline(samples: &[[f32; 2]], close: impl Fn([f32; 2]) -> bool) -> f32 {
    let (mut longest, mut run) = (0f32, 0f32);
    let mut last: Option<[f32; 2]> = None;
    for at in points_along(samples) {
        if close(at) {
            if let Some(prev) = last {
                run += (at[0] - prev[0]).hypot(at[1] - prev[1]);
            }
            last = Some(at);
            longest = longest.max(run);
        } else {
            run = 0.;
            last = None;
        }
    }
    longest
}

/// How far the lines through `a` and `b` run side by side: parallel, and
/// `SIDE_BY_SIDE` apart or closer. Near an end the two share, where lines
/// that leave one side of a box fan out, they don't count.
fn side_by_side(a: &[[f32; 2]], b: &[[f32; 2]]) -> f32 {
    let shared = shared_ends(a, b);
    let mut along = 0.;
    for pair in a.windows(2) {
        let (p, q) = (pair[0], pair[1]);
        let length = (q[0] - p[0]).hypot(q[1] - p[1]);
        let mid = [(p[0] + q[0]) / 2., (p[1] + q[1]) / 2.];
        let fanning = shared
            .iter()
            .any(|end| (mid[0] - end[0]).hypot(mid[1] - end[1]) < FAN);
        if length < 1e-3 || fanning {
            continue;
        }
        let u = [(q[0] - p[0]) / length, (q[1] - p[1]) / length];
        // How far a point is across the segment's line, and along it.
        let across = |r: [f32; 2]| ((r[0] - p[0]) * u[1] - (r[1] - p[1]) * u[0]).abs();
        let on = |r: [f32; 2]| (r[0] - p[0]) * u[0] + (r[1] - p[1]) * u[1];
        for other in b.windows(2) {
            let (m, n) = (other[0], other[1]);
            let reach = (n[0] - m[0]).hypot(n[1] - m[1]);
            if reach < 1e-3 {
                continue;
            }
            let turn = (u[0] * (n[1] - m[1]) - u[1] * (n[0] - m[0])).abs() / reach;
            if turn > PARALLEL || across(m) > SIDE_BY_SIDE || across(n) > SIDE_BY_SIDE {
                continue;
            }
            let (lo, hi) = (on(m).min(on(n)), on(m).max(on(n)));
            along += (hi.min(length) - lo.max(0.)).max(0.);
        }
    }
    along
}

/// The ends the lines through `a` and `b` share, as lines that leave one
/// side of a box do.
fn shared_ends(a: &[[f32; 2]], b: &[[f32; 2]]) -> Vec<[f32; 2]> {
    let ends = |line: &[[f32; 2]]| [line.first().copied(), line.last().copied()];
    ends(a)
        .into_iter()
        .flatten()
        .filter(|end| {
            ends(b)
                .into_iter()
                .flatten()
                .any(|other| (end[0] - other[0]).hypot(end[1] - other[1]) < 0.5)
        })
        .collect()
}

/// Where the lines through `a` and `b` first cross each other, along `a`,
/// leaving out the first `FAN` from an end they share, where lines that
/// leave one side of a box fan out.
fn cross_point(a: &[[f32; 2]], b: &[[f32; 2]]) -> Option<[f32; 2]> {
    let shared = shared_ends(a, b);
    let cross = |u: [f32; 2], v: [f32; 2]| u[0] * v[1] - u[1] * v[0];
    for pair in a.windows(2) {
        let (p, q) = (pair[0], pair[1]);
        let d = [q[0] - p[0], q[1] - p[1]];
        for other in b.windows(2) {
            let (m, n) = (other[0], other[1]);
            let e = [n[0] - m[0], n[1] - m[1]];
            let denom = cross(d, e);
            if denom.abs() < 1e-6 {
                continue;
            }
            let w = [m[0] - p[0], m[1] - p[1]];
            let (t, s) = (cross(w, e) / denom, cross(w, d) / denom);
            if !(0. ..=1.).contains(&t) || !(0. ..=1.).contains(&s) {
                continue;
            }
            let at = [p[0] + d[0] * t, p[1] + d[1] * t];
            if shared
                .iter()
                .all(|end| (at[0] - end[0]).hypot(at[1] - end[1]) >= FAN)
            {
                return Some(at);
            }
        }
    }
    None
}

/// Whether two boxes overlap by more than a unit each way.
/// Points over the box `[l, t, r, b]`, its border included, no further
/// apart than `STEP`, so a shape's outline can't pass between them.
fn points_in([l, t, r, b]: Edges) -> impl Iterator<Item = [f32; 2]> {
    let steps = |from: f32, to: f32| {
        let count = ((to - from).max(0.) / STEP).ceil().max(1.) as usize;
        (0..=count).map(move |n| from + (to - from) * n as f32 / count as f32)
    };
    steps(l, r).flat_map(move |x| steps(t, b).map(move |y| [x, y]))
}

fn meet(a: Edges, b: Edges) -> bool {
    a[2].min(b[2]) - a[0].max(b[0]) > 1. && a[3].min(b[3]) - a[1].max(b[1]) > 1.
}

/// Whether the segment from `a` to `b` enters the box `[l, t, r, b]`.
fn segment_meets(a: [f32; 2], b: [f32; 2], edges: Edges) -> bool {
    part_in(a, b, edges).is_some()
}

/// The part of the segment from `a` to `b` inside the box `[l, t, r, b]`,
/// if it enters it.
fn part_in(
    a: [f32; 2],
    b: [f32; 2],
    [left, top, right, bottom]: Edges,
) -> Option<([f32; 2], [f32; 2])> {
    if left >= right || top >= bottom {
        return None;
    }
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let (mut lo, mut hi) = (0f32, 1f32);
    for (p, q) in [
        (-dx, a[0] - left),
        (dx, right - a[0]),
        (-dy, a[1] - top),
        (dy, bottom - a[1]),
    ] {
        if p == 0. {
            if q < 0. {
                return None;
            }
        } else {
            let t = q / p;
            match p < 0. {
                true => lo = lo.max(t),
                false => hi = hi.min(t),
            }
            if lo > hi {
                return None;
            }
        }
    }
    let at = |t: f32| [a[0] + dx * t, a[1] + dy * t];
    Some((at(lo), at(hi)))
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, OnceLock};

    use flumen_model::{
        BoxSide, CanvasEdgeEndSpec, CanvasEdgeSpec, CanvasNodeSpec, CanvasOps, CanvasShapeSpec,
        CanvasShapeUpdate, CanvasSpec, Change, Head, LabelAt, Library, LineStyle, Look, ShapeKind,
        ShapeLabel, Snapshot, Timestamp,
    };
    use gpui::TextSystem;

    use super::*;

    fn text_system() -> WindowTextSystem {
        static TEXT_SYSTEM: OnceLock<Arc<TextSystem>> = OnceLock::new();
        let text_system = TEXT_SYSTEM
            .get_or_init(|| Arc::new(TextSystem::new(crate::platform::text_system())))
            .clone();
        WindowTextSystem::new(text_system)
    }

    fn node(key: &str, x: f32) -> CanvasNodeSpec {
        CanvasNodeSpec {
            fill: None,
            key: Some(key.into()),
            x,
            y: 0.,
            width: 200.,
            height: None,
            border: None,
            markdown: key.into(),
            layer: None,
            image: None,
            alt: String::new(),
            card: None,
        }
    }

    fn end(id: &str, side: BoxSide) -> CanvasEdgeEndSpec {
        CanvasEdgeEndSpec::Target {
            id: id.into(),
            side,
            prefer_shape: false,
        }
    }

    #[test]
    fn a_line_over_a_box_and_its_label_on_it_are_found() {
        let text = text_system();
        let measure = |doc: &Document, id: BoxId| measure_box(doc, id, &text);
        let now = Timestamp::from_millis(1000);
        let mut lib = Library::open(Snapshot::default(), Vec::<Vec<Change>>::new(), now);
        let spec = CanvasSpec {
            nodes: vec![node("a", 0.), node("b", 300.), node("c", 600.)],
            shapes: vec![CanvasShapeSpec {
                title: String::new(),
                key: Some("db".into()),
                kind: ShapeKind::Rectangle,
                x: 0.,
                y: 300.,
                width: 400.,
                height: 200.,
                angle: 0.,
                look: Look::default(),
                layer: None,
                label: Some(ShapeLabel {
                    markdown: "Backend services".into(),
                    at: LabelAt::Middle,
                }),
            }],
            edges: vec![CanvasEdgeSpec {
                key: None,
                from: end("a", BoxSide::Right),
                from_head: Head::None,
                to: end("c", BoxSide::Left),
                to_head: Head::Arrow,
                label: "skips b".into(),
                line: LineStyle::Straight,
                look: Look::default(),
                layer: None,
            }],
        };
        let created = lib
            .create_ai_canvas(Some("Check"), spec, "ai", &[], &measure, now)
            .unwrap();
        let doc = lib.shown(created.space_id).unwrap();
        let b = created.node_ids[1].1;
        let line = created.edge_ids[0].1;
        let check = check_canvas(doc, &text);
        assert!(check.crossings.contains(&Crossing::Through {
            line,
            node: b,
            near: false
        }));
        assert!(
            check
                .crossings
                .contains(&Crossing::LabelOnNode { line, node: b })
        );
        assert_eq!(check.crossings.len(), 2, "{:?}", check.crossings);

        // The label's text is centred on its shape.
        let (_, label) = created.shape_labels[0];
        let [wide, tall] = measure_box(doc, label, &text);
        let [x, y] = doc.textbox(label).unwrap().origin();
        assert!(wide > 40. && tall > 10.);
        assert!((x + wide / 2. - 200.).abs() < 1., "{x} {wide}");
        assert!((y + tall / 2. - 400.).abs() < 1., "{y} {tall}");
    }

    /// A node `key` at `x`, `y`, 200 wide, with a border.
    fn node_at(key: &str, x: f32, y: f32) -> CanvasNodeSpec {
        CanvasNodeSpec {
            fill: None,
            y,
            border: Some(flumen_model::Tint::Text),
            ..node(key, x)
        }
    }

    fn shape_spec(
        key: &str,
        kind: ShapeKind,
        at: [f32; 2],
        size: [f32; 2],
        label: &str,
    ) -> CanvasShapeSpec {
        CanvasShapeSpec {
            title: String::new(),
            key: Some(key.into()),
            kind,
            x: at[0],
            y: at[1],
            width: size[0],
            height: size[1],
            angle: 0.,
            look: Look::default(),
            layer: None,
            label: (!label.is_empty()).then(|| ShapeLabel {
                markdown: label.into(),
                at: LabelAt::Middle,
            }),
        }
    }

    /// A line from `from` to `to`, each `(key, side, on a shape)`.
    fn line_spec(
        from: (&str, BoxSide, bool),
        to: (&str, BoxSide, bool),
        style: LineStyle,
        label: &str,
    ) -> CanvasEdgeSpec {
        let end = |(id, side, shape): (&str, BoxSide, bool)| CanvasEdgeEndSpec::Target {
            id: id.into(),
            side,
            prefer_shape: shape,
        };
        CanvasEdgeSpec {
            key: None,
            from: end(from),
            from_head: Head::None,
            to: end(to),
            to_head: Head::Arrow,
            label: label.into(),
            line: style,
            look: Look::default(),
            layer: None,
        }
    }

    /// Makes `spec` a Space and checks it.
    fn checked(
        spec: CanvasSpec,
    ) -> (
        Library<Vec<Vec<Change>>>,
        flumen_model::CreatedCanvas,
        Vec<Crossing>,
    ) {
        let text = text_system();
        let measure = |doc: &Document, id: BoxId| measure_box(doc, id, &text);
        let now = Timestamp::from_millis(1000);
        let mut lib = Library::open(Snapshot::default(), Vec::<Vec<Change>>::new(), now);
        let created = lib
            .create_ai_canvas(Some("Check"), spec, "ai", &[], &measure, now)
            .unwrap();
        let crossings = check_canvas(lib.shown(created.space_id).unwrap(), &text).crossings;
        (lib, created, crossings)
    }

    const R: BoxSide = BoxSide::Right;
    const L: BoxSide = BoxSide::Left;
    const T: BoxSide = BoxSide::Top;
    const B: BoxSide = BoxSide::Bottom;

    #[test]
    fn a_clean_diagram_reports_nothing() {
        let (_, _, crossings) = checked(CanvasSpec {
            nodes: vec![
                node_at("a", 0., 0.),
                node_at("b", 400., 0.),
                node_at("c", 800., 0.),
                node_at("d", 400., 300.),
                node_at("e", 400., 600.),
                node_at("f", 800., 400.),
            ],
            shapes: vec![
                shape_spec(
                    "zone",
                    ShapeKind::Rectangle,
                    [-40., -60.],
                    [1080., 160.],
                    "",
                ),
                shape_spec("ok", ShapeKind::Diamond, [0., 300.], [200., 120.], "Ok?"),
                shape_spec(
                    "db",
                    ShapeKind::Ellipse,
                    [800., 600.],
                    [200., 120.],
                    "Store",
                ),
            ],
            edges: vec![
                line_spec(("a", R, false), ("b", L, false), LineStyle::Curve, "asks"),
                line_spec(
                    ("b", R, false),
                    ("c", L, false),
                    LineStyle::Straight,
                    "passes",
                ),
                line_spec(("a", B, false), ("ok", T, true), LineStyle::Curve, ""),
                line_spec(("ok", R, true), ("d", L, false), LineStyle::Elbow, "yes"),
                // A fan of curves out of one side.
                line_spec(("d", R, false), ("f", L, false), LineStyle::Curve, ""),
                line_spec(("d", B, false), ("e", T, false), LineStyle::Curve, ""),
                line_spec(("d", R, false), ("db", L, true), LineStyle::Curve, ""),
            ],
        });
        assert_eq!(crossings, vec![], "a clean diagram stays clean");
    }

    #[test]
    fn a_line_back_across_its_own_shapes_label_is_found() {
        // Out of the diamond's right corner to a node behind it on the left:
        // the line runs back across the diamond and its label.
        let (_, created, crossings) = checked(CanvasSpec {
            nodes: vec![node_at("back", 0., 43.)],
            shapes: vec![shape_spec(
                "s",
                ShapeKind::Diamond,
                [300., 0.],
                [180., 120.],
                "In stock?",
            )],
            edges: vec![line_spec(
                ("s", R, true),
                ("back", R, false),
                LineStyle::Straight,
                "",
            )],
        });
        let (_, label) = created.shape_labels[0];
        let line = created.edge_ids[0].1;
        assert_eq!(
            crossings,
            vec![Crossing::Through {
                line,
                node: label,
                near: false
            }]
        );

        // On a shape wide enough the line clears its label.
        let (_, _, crossings) = checked(CanvasSpec {
            nodes: vec![node_at("up", 0., -300.)],
            shapes: vec![shape_spec(
                "s",
                ShapeKind::Rectangle,
                [0., 0.],
                [300., 100.],
                "In stock?",
            )],
            edges: vec![line_spec(
                ("s", T, true),
                ("up", B, false),
                LineStyle::Straight,
                "",
            )],
        });
        assert_eq!(crossings, vec![]);
    }

    /// A label is plain text, and a box away from a shape has a bold title.
    /// A label its moved shape left behind is measured as the label it is.
    #[test]
    fn a_moved_shape_keeps_its_labels_size_and_place() {
        let text = text_system();
        let measure = |doc: &Document, id: BoxId| measure_box(doc, id, &text);
        let now = Timestamp::from_millis(2000);
        for kind in [ShapeKind::Rectangle, ShapeKind::Ellipse, ShapeKind::Diamond] {
            let (mut lib, created, _) = checked(CanvasSpec {
                nodes: vec![],
                shapes: vec![shape_spec(
                    "ask",
                    kind,
                    [0., 0.],
                    [100., 60.],
                    "Warm minimum?",
                )],
                edges: vec![],
            });
            let (shape, label) = created.shape_labels[0];
            // The label's width, and where it sits on its shape.
            let placed = |lib: &Library<Vec<Vec<Change>>>| {
                let doc = lib.shown(created.space_id).unwrap();
                let node = doc.textbox(label).unwrap();
                let at = doc.shape(shape).unwrap().at();
                let [x, y] = node.origin();
                (node.width(), [x - at[0], y - at[1]])
            };
            let before = placed(&lib);
            for width in [None, Some(40.)] {
                let ops = CanvasOps {
                    update_shapes: vec![CanvasShapeUpdate {
                        id: shape,
                        x: Some(5000. + width.unwrap_or(0.)),
                        y: Some(5000.),
                        width,
                        height: None,
                        angle: None,
                        look: None,
                        layer: None,
                        label: None,
                        title: None,
                    }],
                    ..CanvasOps::default()
                };
                lib.apply_ai_canvas_ops(created.space_id, "ai", None, ops, &measure, now)
                    .unwrap();
                let (wide, [x, y]) = placed(&lib);
                assert_eq!(wide, before.0, "{kind:?} {width:?}");
                assert!(
                    (x - before.1[0]).abs() < 1. && (y - before.1[1]).abs() < 1.,
                    "{kind:?} {width:?}: {x} {y}, not {before:?}"
                );
            }
        }
    }

    #[test]
    fn a_line_along_a_shapes_outline_is_found() {
        // `a` to `c` runs level; the rectangle's top edge sits `below` under it.
        let spec = |top: f32| CanvasSpec {
            nodes: vec![node_at("a", 0., 0.), node_at("c", 800., 0.)],
            shapes: vec![shape_spec(
                "s",
                ShapeKind::Rectangle,
                [300., top],
                [200., 100.],
                "",
            )],
            edges: vec![line_spec(
                ("a", R, false),
                ("c", L, false),
                LineStyle::Straight,
                "",
            )],
        };
        let (lib, created, _) = checked(spec(500.));
        let doc = lib.shown(created.space_id).unwrap();
        let frame = place_document(doc, &text_system());
        let row = connect::line_routes(&frame, doc)[0].samples[0][1];
        let (_, created, crossings) = checked(spec(row + 4.));
        let (line, shape) = (created.edge_ids[0].1, created.shape_ids[0].1);
        assert_eq!(crossings, vec![Crossing::AlongShape { line, shape }]);
        // Clear of the outline by more than `NEAR`, it is fine.
        let (_, _, crossings) = checked(spec(row + NEAR + 4.));
        assert_eq!(crossings, vec![]);
        // Crossing an outline straight through isn't running along it.
        let (_, _, crossings) = checked(CanvasSpec {
            nodes: vec![node_at("a", 0., 0.), node_at("c", 0., 600.)],
            shapes: vec![shape_spec(
                "band",
                ShapeKind::Rectangle,
                [-100., 250.],
                [400., 100.],
                "",
            )],
            edges: vec![line_spec(
                ("a", B, false),
                ("c", T, false),
                LineStyle::Straight,
                "",
            )],
        });
        assert!(
            crossings
                .iter()
                .all(|c| !matches!(c, Crossing::AlongShape { .. })),
            "{crossings:?}"
        );
    }

    #[test]
    fn a_label_too_big_for_its_diamond_overflows() {
        // The AI tools grow a shape to fit its label, so a diamond given too
        // small grows, and only a label longer than a box may be wide still
        // runs past its shape.
        let long = "Payment".repeat(40);
        let (_, created, crossings) = checked(CanvasSpec {
            shapes: vec![
                shape_spec("long", ShapeKind::Diamond, [0., 0.], [120., 70.], &long),
                shape_spec(
                    "small",
                    ShapeKind::Diamond,
                    [6000., 0.],
                    [120., 70.],
                    "Payment accepted?",
                ),
                shape_spec(
                    "roomy",
                    ShapeKind::Diamond,
                    [7000., 0.],
                    [240., 140.],
                    "Paid?",
                ),
            ],
            ..CanvasSpec::default()
        });
        let (shape, label) = created.shape_labels[0];
        assert_eq!(crossings, vec![Crossing::LabelOverflow { shape, label }]);
    }

    #[test]
    fn a_line_through_a_shape_between_its_ends_is_found() {
        let (_, created, crossings) = checked(CanvasSpec {
            nodes: vec![node_at("a", 0., 0.), node_at("c", 700., 0.)],
            shapes: vec![
                shape_spec("gate", ShapeKind::Diamond, [350., -40.], [160., 110.], ""),
                // A band around `a` is meant to hold it.
                shape_spec("band", ShapeKind::Rectangle, [-40., -40.], [300., 140.], ""),
            ],
            edges: vec![line_spec(
                ("a", R, false),
                ("c", L, false),
                LineStyle::Straight,
                "",
            )],
        });
        let line = created.edge_ids[0].1;
        let gate = created.shape_ids[0].1;
        assert_eq!(
            crossings,
            vec![Crossing::ThroughShape { line, shape: gate }]
        );
    }

    #[test]
    fn a_label_on_a_shapes_outline_is_found() {
        // Two shapes 60 apart: the label, halfway along the line between
        // them, is wider than the gap, so both outlines run through it.
        let spec = |gap: f32| CanvasSpec {
            nodes: vec![],
            shapes: vec![
                shape_spec("a", ShapeKind::Rectangle, [0., 0.], [200., 100.], ""),
                shape_spec(
                    "b",
                    ShapeKind::Rectangle,
                    [200. + gap, 0.],
                    [200., 100.],
                    "",
                ),
            ],
            edges: vec![line_spec(
                ("a", R, true),
                ("b", L, true),
                LineStyle::Straight,
                "a long label here",
            )],
        };
        let (_, created, crossings) = checked(spec(60.));
        let line = created.edge_ids[0].1;
        for (_, shape) in &created.shape_ids {
            assert!(
                crossings.contains(&Crossing::LabelOnShape {
                    line,
                    shape: *shape
                }),
                "{crossings:?}"
            );
        }
        // With room for the label between them, nothing is reported.
        let (_, _, crossings) = checked(spec(400.));
        assert_eq!(crossings, vec![]);
    }

    #[test]
    fn a_line_under_another_lines_label_is_found() {
        let (_, created, crossings) = checked(CanvasSpec {
            nodes: vec![
                node_at("a", 0., 0.),
                node_at("c", 800., 0.),
                node_at("t", 400., -400.),
                node_at("u", 400., 400.),
            ],
            edges: vec![
                line_spec(
                    ("a", R, false),
                    ("c", L, false),
                    LineStyle::Straight,
                    "a long label",
                ),
                line_spec(("t", B, false), ("u", T, false), LineStyle::Straight, ""),
            ],
            ..CanvasSpec::default()
        });
        let (across, down) = (created.edge_ids[0].1, created.edge_ids[1].1);
        // The two lines cross in an X too, under the label.
        let [under, Crossing::LinesCross { a, b, at }] = crossings.as_slice() else {
            panic!("{crossings:?}");
        };
        assert_eq!(
            *under,
            Crossing::LineOverLabel {
                line: down,
                other: across,
                near: false,
            }
        );
        assert_eq!((*a, *b), (across.min(down), across.max(down)));
        assert_eq!(at[0], 500);
    }

    #[test]
    fn a_line_that_skims_another_lines_label_is_a_near_miss() {
        // `a` to `c` carries a label at its middle; `e` to `f` runs level
        // with it, `over` units above the line.
        let spec = |over: f32| CanvasSpec {
            nodes: vec![
                node_at("a", 0., 0.),
                node_at("c", 800., 0.),
                node_at("e", -600., -over),
                node_at("f", 1400., -over),
            ],
            edges: vec![
                line_spec(
                    ("a", R, false),
                    ("c", L, false),
                    LineStyle::Straight,
                    "a long label",
                ),
                line_spec(("e", R, false), ("f", L, false), LineStyle::Straight, ""),
            ],
            ..CanvasSpec::default()
        };
        let tall = f32::from(LINE_LABEL_HEIGHT) / 2.;
        let label_meets = |crossings: &[Crossing]| -> Vec<bool> {
            crossings
                .iter()
                .filter_map(|c| match c {
                    Crossing::LineOverLabel { near, .. } => Some(*near),
                    _ => None,
                })
                .collect()
        };
        // 4 units above the label's top edge reads as touching it.
        let (_, _, crossings) = checked(spec(tall + 4.));
        assert_eq!(label_meets(&crossings), [true], "{crossings:?}");
        // Past `NEAR` it is clear.
        let (_, _, crossings) = checked(spec(tall + NEAR + 3.));
        assert_eq!(label_meets(&crossings), Vec::<bool>::new(), "{crossings:?}");
    }

    #[test]
    fn lines_on_one_trunk_overlap() {
        let (_, created, crossings) = checked(CanvasSpec {
            nodes: vec![
                node_at("a", 0., 0.),
                node_at("b", 500., 300.),
                node_at("c", 500., 600.),
            ],
            edges: vec![
                line_spec(("a", R, false), ("b", L, false), LineStyle::Elbow, ""),
                line_spec(("a", R, false), ("c", L, false), LineStyle::Elbow, ""),
            ],
            ..CanvasSpec::default()
        });
        let (a, b) = (created.edge_ids[0].1, created.edge_ids[1].1);
        let (a, b) = (a.min(b), a.max(b));
        assert_eq!(crossings, vec![Crossing::LinesOverlap { a, b }]);
        assert!(side_by_side(&[[0., 0.], [100., 0.]], &[[20., 2.], [80., 2.]]) == 60.);
        assert!(side_by_side(&[[0., 0.], [100., 0.]], &[[20., 5.], [80., 5.]]) == 0.);
        assert!(side_by_side(&[[0., 0.], [100., 0.]], &[[50., -50.], [50., 50.]]) == 0.);
    }

    #[test]
    fn lines_that_cross_in_an_x_are_found() {
        let (_, created, crossings) = checked(CanvasSpec {
            nodes: vec![
                node_at("a", 0., 0.),
                node_at("b", 800., 400.),
                node_at("c", 0., 400.),
                node_at("d", 800., 0.),
            ],
            edges: vec![
                line_spec(("a", R, false), ("b", L, false), LineStyle::Straight, ""),
                line_spec(("c", R, false), ("d", L, false), LineStyle::Curve, ""),
            ],
            ..CanvasSpec::default()
        });
        let (one, two) = (created.edge_ids[0].1, created.edge_ids[1].1);
        let (a, b) = (one.min(two), one.max(two));
        let [cross] = crossings.as_slice() else {
            panic!("{crossings:?}");
        };
        let Crossing::LinesCross { a: x, b: y, at } = *cross else {
            panic!("{cross:?}");
        };
        assert_eq!((x, y), (a, b));
        // The two meet halfway between the columns, halfway down.
        assert!(
            (at[0] - 500).abs() < 40 && (at[1] - 220).abs() < 60,
            "{at:?}"
        );

        // Lines that only fan out of one side of a box don't cross.
        assert_eq!(
            cross_point(&[[0., 0.], [100., 0.]], &[[0., 0.], [10., 1.], [100., 80.]]),
            None
        );
        assert_eq!(
            cross_point(&[[0., 0.], [100., 100.]], &[[0., 100.], [100., 0.]]),
            Some([50., 50.])
        );
        assert_eq!(
            cross_point(&[[0., 0.], [100., 0.]], &[[0., 10.], [100., 10.]]),
            None
        );
    }

    #[test]
    fn a_line_that_skims_a_box_is_a_near_miss() {
        let spec = |y: f32| CanvasSpec {
            nodes: vec![
                node_at("a", 0., 0.),
                node_at("c", 800., 0.),
                node_at("b", 400., y),
            ],
            edges: vec![line_spec(
                ("a", R, false),
                ("c", L, false),
                LineStyle::Straight,
                "",
            )],
            ..CanvasSpec::default()
        };
        // Where the line runs: the middle of `a`'s border.
        let (lib, created, _) = checked(spec(500.));
        let doc = lib.shown(created.space_id).unwrap();
        let frame = place_document(doc, &text_system());
        let row = connect::line_routes(&frame, doc)[0].samples[0][1];
        // `b`'s card sits 20 units above its text.
        let (_, created, crossings) = checked(spec(row + 20. + 4.));
        let (line, b) = (created.edge_ids[0].1, created.node_ids[2].1);
        assert_eq!(
            crossings,
            vec![Crossing::Through {
                line,
                node: b,
                near: true
            }]
        );
        let (_, _, crossings) = checked(spec(row + 20. + NEAR + 3.));
        assert_eq!(crossings, vec![]);
    }

    #[test]
    fn lines_start_on_a_boxs_border_and_arrows_stop_short_of_it() {
        let (lib, created, _) = checked(CanvasSpec {
            nodes: vec![
                node_at("c", 300., 300.),
                node_at("t", 300., 0.),
                node_at("b", 300., 600.),
                node_at("l", -100., 300.),
                node_at("r", 700., 300.),
            ],
            edges: vec![
                line_spec(("c", T, false), ("t", B, false), LineStyle::Straight, ""),
                line_spec(("c", B, false), ("b", T, false), LineStyle::Straight, ""),
                line_spec(("c", L, false), ("l", R, false), LineStyle::Straight, ""),
                line_spec(("c", R, false), ("r", L, false), LineStyle::Straight, ""),
            ],
            ..CanvasSpec::default()
        });
        let doc = lib.shown(created.space_id).unwrap();
        let frame = place_document(doc, &text_system());
        let outline = |key: usize| {
            let id = created.node_ids[key].1;
            let column = frame.boxes().iter().find(|column| column.id == id).unwrap();
            connect::edges(column.outline())
        };
        let routes = connect::line_routes(&frame, doc);
        let route = |ix: usize| {
            let id = created.edge_ids[ix].1;
            routes.iter().find(|route| route.id == id).unwrap()
        };
        let near =
            |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).abs() < 0.01 && (a[1] - b[1]).abs() < 0.01;
        for (ix, (out, back), target) in [
            (0, (T, B), 1),
            (1, (B, T), 2),
            (2, (L, R), 3),
            (3, (R, L), 4),
        ] {
            let samples = &route(ix).samples;
            let start = connect::side_point(outline(0), out);
            assert!(
                near(samples[0], start),
                "{out:?}: {:?} vs {start:?}",
                samples[0]
            );
            let [dx, dy] = back.outward();
            let [x, y] = connect::side_point(outline(target), back);
            let tip = [x + dx * connect::HEAD_GAP, y + dy * connect::HEAD_GAP];
            let end = *samples.last().unwrap();
            assert!(near(end, tip), "{back:?}: {end:?} vs {tip:?}");
        }
    }

    #[test]
    fn a_segment_meets_a_box_it_enters_and_not_one_it_passes() {
        let unit = [0., 0., 10., 10.];
        assert!(segment_meets([-5., 5.], [15., 5.], unit));
        assert!(segment_meets([5., 5.], [6., 6.], unit));
        assert!(segment_meets([-5., -5.], [15., 15.], unit));
        assert!(!segment_meets([-5., 12.], [15., 12.], unit));
        assert!(!segment_meets([-5., 5.], [-1., 5.], unit));
        assert!(!segment_meets([12., -5.], [12., 15.], unit));
        assert!(!segment_meets([-5., 0.], [0., -5.], unit));
    }

    #[test]
    fn boxes_meet_only_when_they_overlap_past_a_unit() {
        assert!(meet([0., 0., 10., 10.], [5., 5., 15., 15.]));
        assert!(!meet([0., 0., 10., 10.], [9.5, 0., 20., 10.]));
        assert!(!meet([0., 0., 10., 10.], [0., 12., 10., 20.]));
    }
}
