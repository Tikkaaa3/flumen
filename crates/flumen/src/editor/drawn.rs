//! Shapes on screen: where a shape sits on the page, the paths that paint
//! it, kept between frames, and what a press lands on.

use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use flumen_model::{BoxSide, Look, Shape, ShapeId, ShapeKind};
use gpui::{Path, PathBuilder, Pixels, Point, point, px};

use super::sketch::{self, Polyline, Sketch};

/// Above this many shapes in view, each paints as a plain outline: the
/// wobble takes many times the vertices and can't be seen at that density.
pub const PLAIN_ABOVE: usize = 400;
/// How long one frame may spend sketching shapes coming into view. A shape
/// that waits paints plain until its turn comes.
pub const SKETCH_BUDGET: Duration = Duration::from_millis(4);

/// A shape's box on the page, in page units: its top-left corner before it
/// is turned, its size, and its turn about the box's centre.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Placed {
    pub at: [f32; 2],
    pub size: [f32; 2],
    pub angle: f32,
}

impl Placed {
    pub fn centre(&self) -> [f32; 2] {
        [
            self.at[0] + self.size[0] / 2.,
            self.at[1] + self.size[1] / 2.,
        ]
    }

    /// From the box's own square axes to the page.
    fn to_page(self, [x, y]: [f32; 2]) -> [f32; 2] {
        let [cx, cy] = self.centre();
        let (sin, cos) = self.angle.sin_cos();
        [cx + x * cos - y * sin, cy + x * sin + y * cos]
    }

    /// From the page to the box's own square axes, from its centre.
    pub fn to_box(self, [x, y]: [f32; 2]) -> [f32; 2] {
        let [cx, cy] = self.centre();
        let (dx, dy) = (x - cx, y - cy);
        let (sin, cos) = self.angle.sin_cos();
        [dx * cos + dy * sin, -dx * sin + dy * cos]
    }

    /// The box's corners on the page, clockwise from its top left.
    pub fn corners(&self) -> [[f32; 2]; 4] {
        let [w, h] = self.size.map(|side| side / 2.);
        [[-w, -h], [w, -h], [w, h], [-w, h]].map(|corner| self.to_page(corner))
    }

    /// The box around the turned shape, as left, top, right, and bottom.
    pub fn bounds(&self) -> [f32; 4] {
        self.corners().iter().fold(
            [f32::MAX, f32::MAX, f32::MIN, f32::MIN],
            |[l, t, r, b], [x, y]| [l.min(*x), t.min(*y), r.max(*x), b.max(*y)],
        )
    }

    /// The middle of one side, where a line's end sits.
    pub fn side_point(&self, side: BoxSide) -> [f32; 2] {
        let [w, h] = self.size.map(|side| side / 2.);
        self.to_page(match side {
            BoxSide::Top => [0., -h],
            BoxSide::Right => [w, 0.],
            BoxSide::Bottom => [0., h],
            BoxSide::Left => [-w, 0.],
        })
    }

    /// A point on the outline at one side, `along` page units from the
    /// side's middle, left to right on the top and bottom and top to bottom
    /// on the left and right, before the turn. It stays within the side, and
    /// follows the outline of an ellipse or a diamond.
    pub fn side_point_along(&self, kind: ShapeKind, side: BoxSide, along: f32) -> [f32; 2] {
        let [w, h] = self.size.map(|side| side / 2.);
        let across = match side {
            BoxSide::Top | BoxSide::Bottom => w,
            BoxSide::Left | BoxSide::Right => h,
        };
        let deep = match side {
            BoxSide::Top | BoxSide::Bottom => h,
            BoxSide::Left | BoxSide::Right => w,
        };
        let u = along.clamp(-across, across);
        let ratio = if across > 0. { u / across } else { 0. };
        let out = match kind {
            ShapeKind::Rectangle | ShapeKind::Frame => deep,
            ShapeKind::Ellipse => deep * (1. - ratio * ratio).max(0.).sqrt(),
            ShapeKind::Diamond => deep * (1. - ratio.abs()),
        };
        self.to_page(match side {
            BoxSide::Top => [u, -out],
            BoxSide::Right => [out, u],
            BoxSide::Bottom => [u, out],
            BoxSide::Left => [-out, u],
        })
    }

    /// How far along one side, as `side_point_along` measures, `at` lies.
    pub fn along_side(&self, side: BoxSide, at: [f32; 2]) -> f32 {
        let [x, y] = self.to_box(at);
        match side {
            BoxSide::Top | BoxSide::Bottom => x,
            BoxSide::Left | BoxSide::Right => y,
        }
    }

    /// How long one side is, before the turn.
    pub fn side_length(&self, side: BoxSide) -> f32 {
        match side {
            BoxSide::Top | BoxSide::Bottom => self.size[0],
            BoxSide::Left | BoxSide::Right => self.size[1],
        }
    }

    /// The side nearest `at`, which a dropped arrow enters by.
    pub fn nearest_side(&self, at: [f32; 2]) -> BoxSide {
        let far = |side| {
            let [x, y] = self.side_point(side);
            (x - at[0]).hypot(y - at[1])
        };
        BoxSide::ALL
            .into_iter()
            .min_by(|a, b| far(*a).total_cmp(&far(*b)))
            .unwrap_or(BoxSide::Right)
    }

    /// Whether `at` is inside the shape's outline, grown by `reach`.
    pub fn holds(&self, kind: ShapeKind, at: [f32; 2], reach: f32) -> bool {
        let [x, y] = self.to_box(at);
        let [w, h] = self.size.map(|side| side / 2. + reach);
        match kind {
            ShapeKind::Rectangle | ShapeKind::Frame => x.abs() <= w && y.abs() <= h,
            ShapeKind::Diamond => x.abs() / w + y.abs() / h <= 1.,
            ShapeKind::Ellipse => (x / w).powi(2) + (y / h).powi(2) <= 1.,
        }
    }

    /// Whether `at` is within `reach` of the shape's outline.
    pub fn on_outline(&self, kind: ShapeKind, at: [f32; 2], reach: f32) -> bool {
        if !self.holds(kind, at, reach) {
            return false;
        }
        let inner = Placed {
            size: self.size.map(|side| (side - reach * 2.).max(0.)),
            at: [self.at[0] + reach, self.at[1] + reach],
            ..*self
        };
        inner.size[0] <= 0. || inner.size[1] <= 0. || !inner.holds(kind, at, 0.)
    }
}

/// The paths that paint one shape, from the top-left corner of its box.
pub struct ShapeMarks {
    pub solid: Option<Rc<Path<Pixels>>>,
    pub hatch: Option<Rc<Path<Pixels>>>,
    pub outline: Rc<Path<Pixels>>,
}

/// What a kept shape's paths were made from.
#[derive(Clone, Copy, PartialEq)]
struct Key {
    kind: ShapeKind,
    size: [f32; 2],
    angle: f32,
    look: Look,
}

impl Key {
    fn of(kind: ShapeKind, placed: &Placed, look: Look) -> Key {
        Key {
            kind,
            size: placed.size,
            angle: placed.angle,
            look,
        }
    }
}

#[derive(Default)]
struct Kept {
    full: Option<(Key, Rc<ShapeMarks>)>,
    plain: Option<(Key, Rc<ShapeMarks>)>,
}

/// Each shape's paths, made again only when its shape changes. It holds no
/// shapes of another document, since an editor shows one note.
#[derive(Default)]
pub struct ShapeCache {
    kept: HashMap<ShapeId, Kept>,
}

impl ShapeCache {
    /// The paths of `shape` placed at `placed`. `plain` asks for the plain
    /// outline. A sketch not made yet waits while `sketch_until` has passed,
    /// and the plain paths stand in, with `deferred` set.
    pub fn marks(
        &mut self,
        shape: &Shape,
        placed: &Placed,
        plain: bool,
        sketch_until: Option<Instant>,
        deferred: &mut bool,
    ) -> Rc<ShapeMarks> {
        let key = Key::of(shape.kind(), placed, shape.look());
        let kept = self.kept.entry(shape.id()).or_default();
        if !plain {
            if let Some((made, marks)) = &kept.full
                && *made == key
            {
                return marks.clone();
            }
            if sketch_until.is_none_or(|until| Instant::now() < until) {
                let marks = Rc::new(make_marks(&sketch_of(shape, placed, false), &shape.look()));
                kept.full = Some((key, marks.clone()));
                return marks;
            }
            *deferred = true;
        }
        if let Some((made, marks)) = &kept.plain
            && *made == key
        {
            return marks.clone();
        }
        let marks = Rc::new(make_marks(&sketch_of(shape, placed, true), &shape.look()));
        kept.plain = Some((key, marks.clone()));
        marks
    }

    pub fn retain(&mut self, keep: impl Fn(ShapeId) -> bool) {
        self.kept.retain(|id, _| keep(*id));
    }

    pub fn len(&self) -> usize {
        self.kept.len()
    }
}

/// The lines a shape draws at `placed`.
pub fn sketch_of(shape: &Shape, placed: &Placed, plain: bool) -> Sketch {
    sketch::shape_sketch(
        shape.kind(),
        placed.size,
        placed.angle,
        &shape.look(),
        sketch::seed_of(shape.id().to_bytes()),
        plain,
    )
}

/// The paths that paint `sketch` at `look`'s width.
pub fn make_marks(sketch: &Sketch, look: &Look) -> ShapeMarks {
    let width = look.width.page_units();
    let outline = stroked(&sketch.outline, width);
    let hatch = (!sketch.hatch.is_empty()).then(|| stroked(&sketch.hatch, (width * 0.5).max(0.75)));
    let solid = sketch.solid.as_deref().map(filled);
    ShapeMarks {
        solid: solid.map(Rc::new),
        hatch: hatch.map(Rc::new),
        outline: Rc::new(outline),
    }
}

fn at([x, y]: [f32; 2]) -> Point<Pixels> {
    point(px(x), px(y))
}

/// Every line of `lines` stroked at `width`, as one path.
pub fn stroked(lines: &[Polyline], width: f32) -> Path<Pixels> {
    let mut builder = PathBuilder::stroke(px(width));
    for line in lines {
        let mut points = line.iter().copied();
        if let Some(first) = points.next() {
            builder.move_to(at(first));
        }
        for next in points {
            builder.line_to(at(next));
        }
    }
    builder
        .build()
        .unwrap_or_else(|_| Path::new(Point::default()))
}

/// The inside of the closed ring `ring`.
pub fn filled(ring: &[[f32; 2]]) -> Path<Pixels> {
    let mut builder = PathBuilder::fill();
    let points: Vec<Point<Pixels>> = ring.iter().copied().map(at).collect();
    builder.add_polygon(&points, true);
    builder
        .build()
        .unwrap_or_else(|_| Path::new(Point::default()))
}

/// A pen stroke whose width changes along it: `widths` holds one full width
/// per point. Each piece is a band between the points' own cross-lines, so
/// the bands meet without a gap at any bend.
pub fn paced(points: &[[f32; 2]], widths: &[f32]) -> Path<Pixels> {
    let mut path = Path::new(points.first().copied().map(at).unwrap_or_default());
    let n = points.len();
    if n < 2 || widths.len() != n {
        return path;
    }
    let normal = |ix: usize| {
        let (a, b) = (points[ix.saturating_sub(1)], points[(ix + 1).min(n - 1)]);
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let length = dx.hypot(dy);
        if length > 0. {
            [-dy / length, dx / length]
        } else {
            [0., 0.]
        }
    };
    let edge = |ix: usize, side: f32| {
        let [nx, ny] = normal(ix);
        let half = widths[ix] / 2. * side;
        at([points[ix][0] + nx * half, points[ix][1] + ny * half])
    };
    let inside = (point(0., 1.), point(0., 1.), point(0., 1.));
    for ix in 0..n - 1 {
        let (a, b, c, d) = (
            edge(ix, 1.),
            edge(ix + 1, 1.),
            edge(ix + 1, -1.),
            edge(ix, -1.),
        );
        path.push_triangle((a, b, c), inside);
        path.push_triangle((a, c, d), inside);
    }
    path
}

/// How wide a speed-varied pen draws at each of `points`, against its set
/// width: a slow pen a little wider, a fast one thinner, and never a jump
/// from one point to the next.
pub fn pace_of(points: &[[f32; 2]]) -> Vec<f32> {
    /// How far apart pointer samples are, in page units, at full speed.
    const FAST: f32 = 18.;
    let mut pace = Vec::with_capacity(points.len());
    let mut last = 1.1f32;
    for (ix, point) in points.iter().enumerate() {
        let (from, to) = match points.get(ix + 1) {
            Some(next) => (point, next),
            // The last point goes on at the speed it came in at.
            None => (ix.checked_sub(1).map_or(point, |back| &points[back]), point),
        };
        let speed = ((to[0] - from[0]).hypot(to[1] - from[1]) / FAST).min(1.);
        let want = 1.25 - 0.65 * speed;
        last += (want - last) * 0.3;
        pace.push(last);
    }
    pace
}

#[cfg(test)]
mod tests {
    use super::*;

    fn placed(angle: f32) -> Placed {
        Placed {
            at: [10., 20.],
            size: [100., 40.],
            angle,
        }
    }

    fn near(a: [f32; 2], b: [f32; 2]) -> bool {
        (a[0] - b[0]).abs() < 0.01 && (a[1] - b[1]).abs() < 0.01
    }

    #[test]
    fn a_side_point_turns_with_the_shape() {
        assert!(near(placed(0.).side_point(BoxSide::Right), [110., 40.]));
        let turned = placed(std::f32::consts::FRAC_PI_2);
        assert!(near(turned.side_point(BoxSide::Right), [60., 90.]));
        assert!(near(turned.side_point(BoxSide::Top), [80., 40.]));
    }

    #[test]
    fn the_box_around_a_turned_shape_holds_its_corners() {
        let [l, t, r, b] = placed(std::f32::consts::FRAC_PI_2).bounds();
        assert!(near([l, t], [40., -10.]), "{l} {t}");
        assert!(near([r, b], [80., 90.]), "{r} {b}");
    }

    #[test]
    fn a_press_finds_the_inside_and_the_outline_of_each_kind() {
        let p = placed(0.);
        assert!(p.holds(ShapeKind::Rectangle, [11., 21.], 0.));
        assert!(
            !p.holds(ShapeKind::Diamond, [11., 21.], 0.),
            "the corner is outside"
        );
        assert!(p.holds(ShapeKind::Diamond, [60., 40.], 0.));
        assert!(!p.holds(ShapeKind::Ellipse, [11., 21.], 0.));
        assert!(p.on_outline(ShapeKind::Rectangle, [10., 40.], 3.));
        assert!(
            !p.on_outline(ShapeKind::Rectangle, [60., 40.], 3.),
            "the middle"
        );
    }

    #[test]
    fn a_turned_shape_is_found_where_it_shows() {
        let p = placed(std::f32::consts::FRAC_PI_2);
        assert!(
            p.holds(ShapeKind::Rectangle, [60., -5.], 0.),
            "along its long side"
        );
        assert!(
            !p.holds(ShapeKind::Rectangle, [20., 40.], 0.),
            "where it was"
        );
    }

    #[test]
    fn a_stroke_thins_where_the_pen_moves_fast() {
        let slow: Vec<[f32; 2]> = (0..20).map(|k| [k as f32 * 0.5, 0.]).collect();
        let fast: Vec<[f32; 2]> = (0..20).map(|k| [k as f32 * 30., 0.]).collect();
        let (slow, fast) = (pace_of(&slow), pace_of(&fast));
        assert!(slow[19] > 1.15, "{}", slow[19]);
        assert!(fast[19] < 0.7, "{}", fast[19]);
        let step = fast
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0., f32::max);
        assert!(step < 0.25, "no sudden jump: {step}");
    }

    #[test]
    fn a_paced_stroke_is_a_band_of_two_triangles_a_piece() {
        let path = paced(&[[0., 0.], [10., 0.], [20., 0.]], &[2., 4., 2.]);
        assert_eq!(path.vertices.len(), 12);
        let bounds = path.bounds;
        assert!((f32::from(bounds.size.height) - 4.).abs() < 0.01);
    }
}
