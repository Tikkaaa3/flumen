//! Draw mode: what the pointer does while it draws, how a drawn stroke
//! becomes stored points, and the tessellated paths painting reuses.

use std::collections::HashMap;
use std::f32::consts::TAU;
use std::rc::Rc;
use std::time::{Duration, Instant};

use focus_model::{Document, InkAnchor, InkColor, InkWidth, Stroke, StrokeId};
use gpui::{Path, PathBuilder, Pixels, Point, point, px};

use super::surface::{Frame, InkOrigin, InkSpot, PagePoint, PageRect, Spot, ViewMap};

/// How far a simplified stroke may stray from the drawn one, in page
/// units.
pub const SIMPLIFY_TOLERANCE: f32 = 0.4;
/// The sides of the polygon a one-point stroke paints as.
const DOT_SIDES: usize = 12;
/// How long one frame may spend making paths for strokes coming into view.
/// The rest wait for the next frame, so opening a sheet with thousands of
/// strokes fills it in over a few frames instead of stalling one.
pub const TESSELLATE_BUDGET: Duration = Duration::from_millis(1);

/// Each stroke's path at zoom 1 in page units from its anchor's origin,
/// with the width and points it was made from. A path is made again only
/// when those change, as a lasso move or an undo of one does.
#[derive(Default)]
pub struct InkCache {
    paths: HashMap<StrokeId, Tessellated>,
}

struct Tessellated {
    width: InkWidth,
    points: Vec<[f32; 2]>,
    path: Rc<Path<Pixels>>,
}

impl InkCache {
    pub fn path(&mut self, stroke: &Stroke) -> Rc<Path<Pixels>> {
        if let Some(path) = self.cached(stroke) {
            return path;
        }
        let path = Rc::new(tessellate(stroke.points(), stroke.width()));
        let cached = Tessellated {
            width: stroke.width(),
            points: stroke.points().to_vec(),
            path: path.clone(),
        };
        self.paths.insert(stroke.id(), cached);
        path
    }

    /// The stroke's path when it is made already and still current.
    fn cached(&self, stroke: &Stroke) -> Option<Rc<Path<Pixels>>> {
        self.paths
            .get(&stroke.id())
            .filter(|cached| cached.width == stroke.width() && cached.points == stroke.points())
            .map(|cached| cached.path.clone())
    }

    pub fn len(&self) -> usize {
        self.paths.len()
    }

    pub fn retain(&mut self, keep: impl Fn(StrokeId) -> bool) {
        self.paths.retain(|id, _| keep(*id));
    }
}

/// A stroke as `PathBuilder::stroke` draws it. One point is a dot: a
/// filled polygon as wide as the stroke, since a stroke of one point has
/// no length to draw.
pub fn tessellate(points: &[[f32; 2]], width: InkWidth) -> Path<Pixels> {
    let at = |[x, y]: [f32; 2]| point(px(x), px(y));
    let width = width.page_units();
    let built = if let [[x, y]] = points {
        let r = width / 2.;
        let ring: Vec<Point<Pixels>> = (0..DOT_SIDES)
            .map(|k| {
                let angle = TAU * k as f32 / DOT_SIDES as f32;
                at([x + r * angle.cos(), y + r * angle.sin()])
            })
            .collect();
        let mut builder = PathBuilder::fill();
        builder.add_polygon(&ring, true);
        builder.build()
    } else {
        let mut builder = PathBuilder::stroke(px(width));
        let mut points = points.iter().copied();
        if let Some(first) = points.next() {
            builder.move_to(at(first));
        }
        for next in points {
            builder.line_to(at(next));
        }
        builder.build()
    };
    built.unwrap_or_else(|_| Path::new(Point::default()))
}

/// What the pointer does in draw mode.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tool {
    Pen,
    Eraser,
    Lasso,
}

/// The ink the pen draws with. It lasts for the editor's life, so it
/// survives leaving draw mode.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct PenStyle {
    pub width: InkWidth,
    pub color: InkColor,
}

impl Default for PenStyle {
    fn default() -> PenStyle {
        PenStyle {
            width: InkWidth::Medium,
            color: InkColor::Ink,
        }
    }
}

/// Draw mode, on from `Ctrl+D` until `Ctrl+D` or `Esc`. It starts with the
/// pen. The keyboard still edits text at the caret.
pub struct Draw {
    pub gesture: Gesture,
    /// Whether the pointer was over a sheet at its last move, so the
    /// cursor changes when that changes.
    pub over_sheet: bool,
}

impl Draw {
    pub fn new() -> Draw {
        Draw {
            gesture: Gesture::Idle(Tool::Pen),
            over_sheet: false,
        }
    }
}

/// What the pointer is doing with the tool it holds. Each gesture belongs
/// to one tool, so the tool is read from the gesture and can't disagree
/// with it.
#[derive(Clone, PartialEq, Debug)]
pub enum Gesture {
    /// The button is up and nothing is selected.
    Idle(Tool),
    /// The pen is down.
    Drawing(Live),
    /// The eraser is down. The strokes it has touched are hidden until it
    /// lifts and removes them.
    Erasing(Erase),
    /// The lasso is drawing its loop.
    Looping(Live),
    /// The lasso's strokes, with the button up.
    Selected(Picked),
    /// The selection follows the pointer from `from` to `to`.
    Moving {
        picked: Picked,
        from: PagePoint,
        to: PagePoint,
    },
}

/// What a gesture asks about the strokes on screen.
pub trait Strokes {
    /// The strokes the eraser touches moving from `from` to `to`.
    fn under(&mut self, from: PagePoint, to: PagePoint) -> Vec<StrokeId>;
    /// The strokes with at least half their points inside the loop.
    fn in_loop(&mut self, ring: &[PagePoint]) -> Vec<StrokeId>;
    /// Whether `at` is inside the selection's box.
    fn in_box(&mut self, picked: &Picked, at: PagePoint) -> bool;
}

/// What a finished gesture asks the document to do.
#[derive(Clone, PartialEq, Debug)]
pub enum Done {
    Stroke(Live),
    Erase(Vec<StrokeId>),
    /// Move the strokes by `by` page units and anchor each again.
    Move {
        ids: Vec<StrokeId>,
        by: [f32; 2],
    },
}

impl Gesture {
    pub fn tool(&self) -> Tool {
        match self {
            Gesture::Idle(tool) => *tool,
            Gesture::Drawing(_) => Tool::Pen,
            Gesture::Erasing(_) => Tool::Eraser,
            Gesture::Looping(_) | Gesture::Selected(_) | Gesture::Moving { .. } => Tool::Lasso,
        }
    }

    /// The selection, while there is one.
    pub fn picked(&self) -> Option<&Picked> {
        match self {
            Gesture::Selected(picked) | Gesture::Moving { picked, .. } => Some(picked),
            _ => None,
        }
    }

    /// How far the selection has moved, while it moves.
    pub fn shift(&self) -> [f32; 2] {
        match self {
            Gesture::Moving { from, to, .. } => to.from(*from),
            _ => [0., 0.],
        }
    }

    /// The strokes to hide while the eraser is down.
    pub fn erasing(&self) -> &[StrokeId] {
        match self {
            Gesture::Erasing(erase) => &erase.hit,
            _ => &[],
        }
    }

    /// Takes another tool, dropping any selection.
    pub fn choose(&mut self, tool: Tool) {
        *self = Gesture::Idle(tool);
    }

    /// Drops a gesture in progress without its effect. A move goes back to
    /// its selection.
    pub fn cancel(&mut self) {
        let tool = self.tool();
        *self = match std::mem::replace(self, Gesture::Idle(tool)) {
            Gesture::Moving { picked, .. } | Gesture::Selected(picked) => Gesture::Selected(picked),
            _ => Gesture::Idle(tool),
        };
    }

    /// The button goes down at `at`, over sheet `page` if any. Inside the
    /// selection's box it starts a move; anywhere else the selection goes.
    /// The pen and the lasso start only on a sheet, the eraser anywhere.
    pub fn press(&mut self, at: PagePoint, page: Option<usize>, strokes: &mut impl Strokes) {
        self.cancel();
        if let Gesture::Selected(picked) = self
            && strokes.in_box(picked, at)
        {
            let picked = picked.clone();
            *self = Gesture::Moving {
                picked,
                from: at,
                to: at,
            };
            return;
        }
        *self = match (self.tool(), page) {
            (Tool::Pen, Some(page)) => Gesture::Drawing(Live::new(page, at)),
            (Tool::Lasso, Some(page)) => Gesture::Looping(Live::new(page, at)),
            (Tool::Eraser, _) => {
                let mut erase = Erase {
                    last: at,
                    hit: vec![],
                };
                erase.touch(strokes.under(at, at));
                Gesture::Erasing(erase)
            }
            (tool, None) => Gesture::Idle(tool),
        };
    }

    /// The pointer moves to `at` with the button down.
    pub fn drag(&mut self, at: PagePoint, strokes: &mut impl Strokes) {
        match self {
            Gesture::Drawing(live) | Gesture::Looping(live) => live.push(at),
            Gesture::Erasing(erase) => {
                let from = std::mem::replace(&mut erase.last, at);
                erase.touch(strokes.under(from, at));
            }
            Gesture::Moving { to, .. } => *to = at,
            Gesture::Idle(_) | Gesture::Selected(_) => {}
        }
    }

    /// The button goes up. A loop selects what it holds, and a move keeps
    /// its strokes selected.
    pub fn release(&mut self, strokes: &mut impl Strokes) -> Option<Done> {
        let tool = self.tool();
        let (rest, done) = match std::mem::replace(self, Gesture::Idle(tool)) {
            Gesture::Drawing(live) => (Gesture::Idle(tool), Some(Done::Stroke(live))),
            Gesture::Erasing(erase) => (
                Gesture::Idle(tool),
                (!erase.hit.is_empty()).then_some(Done::Erase(erase.hit)),
            ),
            Gesture::Looping(live) => {
                let rest = Picked::new(strokes.in_loop(&live.points))
                    .map_or(Gesture::Idle(tool), Gesture::Selected);
                (rest, None)
            }
            Gesture::Moving { picked, from, to } => {
                let by = to.from(from);
                let done = (by != [0., 0.]).then(|| Done::Move {
                    ids: picked.ids().to_vec(),
                    by,
                });
                (Gesture::Selected(picked), done)
            }
            rest => (rest, None),
        };
        *self = rest;
        done
    }

    /// Drops the selection and returns it, as `Delete` does.
    pub fn take_selection(&mut self) -> Option<Picked> {
        let Gesture::Selected(picked) = self else {
            return None;
        };
        let picked = picked.clone();
        *self = Gesture::Idle(Tool::Lasso);
        Some(picked)
    }

    /// `Esc`: cancels a gesture in progress, else drops the selection.
    /// `false` when there was neither, so draw mode ends.
    pub fn escape(&mut self) -> bool {
        match self {
            Gesture::Idle(_) => false,
            Gesture::Selected(_) => {
                self.take_selection();
                true
            }
            _ => {
                self.cancel();
                true
            }
        }
    }
}

/// A non-empty set of strokes the lasso holds.
#[derive(Clone, PartialEq, Debug)]
pub struct Picked(Vec<StrokeId>);

impl Picked {
    pub fn new(ids: Vec<StrokeId>) -> Option<Picked> {
        (!ids.is_empty()).then_some(Picked(ids))
    }

    pub fn ids(&self) -> &[StrokeId] {
        &self.0
    }
}

/// The eraser's drag: where the pointer was last, and every stroke it has
/// touched, in the order touched.
#[derive(Clone, PartialEq, Debug)]
pub struct Erase {
    last: PagePoint,
    hit: Vec<StrokeId>,
}

impl Erase {
    fn touch(&mut self, ids: Vec<StrokeId>) {
        for id in ids {
            if !self.hit.contains(&id) {
                self.hit.push(id);
            }
        }
    }
}

/// A stroke being drawn, or the lasso's loop, in page units on the sheet
/// where it started.
#[derive(Clone, PartialEq, Debug)]
pub struct Live {
    pub page: usize,
    pub points: Vec<PagePoint>,
}

impl Live {
    fn new(page: usize, at: PagePoint) -> Live {
        Live {
            page,
            points: vec![at],
        }
    }

    pub fn push(&mut self, at: PagePoint) {
        if self.points.last() != Some(&at) {
            self.points.push(at);
        }
    }
}

/// How near the eraser's path a stroke's centre line must come, in page
/// units: about 6 screen pixels at the usual zoom.
pub const ERASER_RADIUS: f32 = 6.;
/// How far the selection's box reaches past its strokes' points, in page
/// units.
const SELECTION_PAD: f32 = 6.;

/// The strokes on the sheets a view shows, found the first time someone
/// asks, so a pen stroke never looks for them.
pub struct OnScreen<'a> {
    doc: &'a Document,
    frame: &'a Frame,
    view: &'a ViewMap,
    inks: &'a mut InkCache,
    keep: &'a [StrokeId],
    until: Option<Instant>,
    deferred: bool,
    shown: Option<Vec<Shown<'a>>>,
}

/// A stroke on screen, with where its anchor resolves and its cached path.
pub struct Shown<'a> {
    pub stroke: &'a Stroke,
    pub origin: InkOrigin,
    pub path: Rc<Path<Pixels>>,
}

impl<'a> OnScreen<'a> {
    pub fn new(
        doc: &'a Document,
        frame: &'a Frame,
        view: &'a ViewMap,
        inks: &'a mut InkCache,
    ) -> OnScreen<'a> {
        OnScreen {
            doc,
            frame,
            view,
            inks,
            keep: &[],
            until: None,
            deferred: false,
            shown: None,
        }
    }

    /// Makes new paths only until `until`, for painting, but always at least
    /// one, so a slow scan can't starve the strokes after it. A stroke
    /// without one is left out, and `deferred` says so. Hit tests never set
    /// this, so the eraser and the lasso always see every stroke.
    pub fn until(mut self, until: Instant) -> OnScreen<'a> {
        self.until = Some(until);
        self
    }

    /// True when `shown` left out strokes whose paths ran past the budget.
    pub fn deferred(&self) -> bool {
        self.deferred
    }

    /// Always resolves `ids` with their paths, outside the budget, and when
    /// their anchors are on sheets out of view, so a selection shows whole
    /// and keeps showing after its old place scrolls away during a move.
    pub fn keeping(mut self, ids: &'a [StrokeId]) -> OnScreen<'a> {
        self.keep = ids;
        self
    }

    /// The strokes in paint order. Only the blocks on the sheets in view
    /// are asked for strokes, and a stroke whose block isn't measured or
    /// settled waits, as its text does.
    pub fn shown(&mut self) -> &[Shown<'a>] {
        let OnScreen {
            doc,
            frame,
            view,
            inks,
            keep,
            until,
            deferred,
            shown,
        } = self;
        shown.get_or_insert_with(|| {
            let pages = frame.pages_in(view);
            let mut strokes = vec![];
            let mut built = false;
            for ix in frame.blocks_on(pages.clone()) {
                for stroke in doc.strokes_in(frame.id(ix)) {
                    let Some(origin) = frame.ink_origin(spot(stroke.anchor(), ix)) else {
                        continue;
                    };
                    if pages.contains(&origin.page) {
                        let late = until.is_some_and(|until| Instant::now() >= until);
                        let path = match inks.cached(stroke) {
                            Some(path) => path,
                            None if built && late => {
                                *deferred = true;
                                continue;
                            }
                            None => {
                                built = true;
                                inks.path(stroke)
                            }
                        };
                        strokes.push(Shown {
                            stroke,
                            origin,
                            path,
                        });
                    }
                }
            }
            for id in keep.iter() {
                if strokes.iter().any(|shown| shown.stroke.id() == *id) {
                    continue;
                }
                let Some(stroke) = doc.stroke(*id) else {
                    continue;
                };
                let Some(ix) = frame.index_of(stroke.anchor().point().block) else {
                    continue;
                };
                if let Some(origin) = frame.ink_origin(spot(stroke.anchor(), ix)) {
                    let path = inks.path(stroke);
                    strokes.push(Shown {
                        stroke,
                        origin,
                        path,
                    });
                }
            }
            strokes.sort_by_key(|shown| shown.stroke.seq());
            strokes
        })
    }

    /// The box around the selection's points, moved by `by`, or `None`
    /// when none of them is on screen.
    pub fn selection_box(&mut self, picked: &Picked, by: [f32; 2]) -> Option<PageRect> {
        let points = self
            .shown()
            .iter()
            .filter(|shown| picked.ids().contains(&shown.stroke.id()))
            .flat_map(|shown| {
                let at = shown.origin.at.offset(by);
                shown.stroke.points().iter().map(move |p| at.offset(*p))
            });
        Some(PageRect::around(points)?.grow(SELECTION_PAD))
    }
}

/// A rectangle as `[left, top, right, bottom]`.
type Edges = [f32; 4];

fn edges(path: &Path<Pixels>) -> Edges {
    let b = path.bounds;
    [b.left(), b.top(), b.right(), b.bottom()].map(f32::from)
}

fn overlap(a: Edges, b: Edges) -> bool {
    a[0] <= b[2] && b[0] <= a[2] && a[1] <= b[3] && b[1] <= a[3]
}

impl Strokes for OnScreen<'_> {
    fn under(&mut self, from: PagePoint, to: PagePoint) -> Vec<StrokeId> {
        let r = ERASER_RADIUS;
        self.shown()
            .iter()
            .filter(|shown| {
                let (a, b) = (from.from(shown.origin.at), to.from(shown.origin.at));
                let reach = [
                    a[0].min(b[0]) - r,
                    a[1].min(b[1]) - r,
                    a[0].max(b[0]) + r,
                    a[1].max(b[1]) + r,
                ];
                overlap(edges(&shown.path), reach) && touches(shown.stroke.points(), a, b, r)
            })
            .map(|shown| shown.stroke.id())
            .collect()
    }

    fn in_loop(&mut self, ring: &[PagePoint]) -> Vec<StrokeId> {
        let Some(&first) = ring.first() else {
            return vec![];
        };
        let ring: Vec<[f32; 2]> = ring.iter().map(|p| p.from(first)).collect();
        self.shown()
            .iter()
            .filter(|shown| {
                let [dx, dy] = shown.origin.at.from(first);
                let points: Vec<[f32; 2]> = shown
                    .stroke
                    .points()
                    .iter()
                    .map(|[x, y]| [x + dx, y + dy])
                    .collect();
                mostly_inside(&ring, &points)
            })
            .map(|shown| shown.stroke.id())
            .collect()
    }

    fn in_box(&mut self, picked: &Picked, at: PagePoint) -> bool {
        self.selection_box(picked, [0., 0.])
            .is_some_and(|rect| rect.contains(at))
    }
}

/// A stored anchor as the frame knows it, with its block by index.
pub fn spot(anchor: InkAnchor, block: usize) -> InkSpot {
    match anchor {
        InkAnchor::Text { at, .. } => InkSpot::Text(Spot { block, offset: at }),
        InkAnchor::Margin { at, .. } => InkSpot::Margin(Spot { block, offset: at }),
    }
}

/// Anchors points drawn on sheet `page` by the rule a new stroke follows,
/// and gives them relative to the anchor's origin.
pub fn anchor(
    frame: &Frame,
    page: usize,
    points: &[PagePoint],
) -> Option<(InkAnchor, Vec<[f32; 2]>)> {
    let bounds = PageRect::around(points.iter().copied())?;
    let spot = frame.anchor_ink(page, bounds)?;
    let origin = frame.ink_origin(spot)?;
    let anchor = match spot {
        InkSpot::Text(at) => InkAnchor::Text {
            block: frame.id(at.block),
            at: at.offset,
        },
        InkSpot::Margin(at) => InkAnchor::Margin {
            block: frame.id(at.block),
            at: at.offset,
        },
    };
    Some((anchor, points.iter().map(|p| p.from(origin.at)).collect()))
}

/// Whether the polyline `points` comes within `radius` of the segment
/// `a`-`b`. One point is a dot.
pub fn touches(points: &[[f32; 2]], a: [f32; 2], b: [f32; 2], radius: f32) -> bool {
    match points {
        [dot] => distance(*dot, a, b) <= radius,
        _ => points
            .windows(2)
            .any(|s| between(s[0], s[1], a, b) <= radius),
    }
}

/// The shortest distance between the segments `p`-`q` and `a`-`b`.
fn between(p: [f32; 2], q: [f32; 2], a: [f32; 2], b: [f32; 2]) -> f32 {
    let left = |o: [f32; 2], u: [f32; 2], v: [f32; 2]| {
        (u[0] - o[0]) * (v[1] - o[1]) - (u[1] - o[1]) * (v[0] - o[0]) > 0.
    };
    if left(a, b, p) != left(a, b, q) && left(p, q, a) != left(p, q, b) {
        return 0.;
    }
    distance(p, a, b)
        .min(distance(q, a, b))
        .min(distance(a, p, q))
        .min(distance(b, p, q))
}

/// Even-odd: whether `p` is inside the polygon `ring`, which closes from
/// its last point to its first.
pub fn inside(ring: &[[f32; 2]], p: [f32; 2]) -> bool {
    let Some(&last) = ring.last() else {
        return false;
    };
    let mut odd = false;
    let mut prev = last;
    for &next in ring {
        if (next[1] > p[1]) != (prev[1] > p[1]) {
            let x = next[0] + (p[1] - next[1]) * (prev[0] - next[0]) / (prev[1] - next[1]);
            if p[0] < x {
                odd = !odd;
            }
        }
        prev = next;
    }
    odd
}

/// Whether at least half of `points` are inside `ring`.
pub fn mostly_inside(ring: &[[f32; 2]], points: &[[f32; 2]]) -> bool {
    let n = points.iter().filter(|p| inside(ring, **p)).count();
    !points.is_empty() && 2 * n >= points.len()
}

/// Ramer-Douglas-Peucker: the fewest of `points`, ends kept, that stay
/// within `tolerance` of the polyline they replace.
pub fn simplify(points: &[[f32; 2]], tolerance: f32) -> Vec<[f32; 2]> {
    if points.len() < 3 {
        return points.to_vec();
    }
    let mut keep = vec![false; points.len()];
    keep[0] = true;
    keep[points.len() - 1] = true;
    let mut spans = vec![(0, points.len() - 1)];
    while let Some((first, last)) = spans.pop() {
        let far = (first + 1..last)
            .map(|ix| (ix, distance(points[ix], points[first], points[last])))
            .max_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((ix, d)) = far
            && d > tolerance
        {
            keep[ix] = true;
            spans.push((first, ix));
            spans.push((ix, last));
        }
    }
    points
        .iter()
        .zip(keep)
        .filter_map(|(point, keep)| keep.then_some(*point))
        .collect()
}

/// From `p` to the segment `a`-`b`, or to `a` when the segment is a point,
/// as on a closed stroke whose ends meet.
fn distance(p: [f32; 2], a: [f32; 2], b: [f32; 2]) -> f32 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let length = dx * dx + dy * dy;
    let t = if length == 0. {
        0.
    } else {
        (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / length).clamp(0., 1.)
    };
    let (x, y) = (a[0] + t * dx - p[0], a[1] + t * dy - p[1]);
    (x * x + y * y).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;
    use focus_model::{BlockId, SpaceId};

    fn bounds(path: &Path<Pixels>) -> [f32; 4] {
        let b = path.bounds;
        [b.left(), b.top(), b.right(), b.bottom()].map(|v| (f32::from(v) * 100.).round() / 100.)
    }

    #[test]
    fn a_stroke_is_as_wide_as_its_width_and_a_dot_is_a_disc() {
        let line = tessellate(&[[0., 0.], [10., 0.]], InkWidth::Medium);
        assert_eq!(
            bounds(&line),
            [0., -1.5, 10., 1.5],
            "butt ends, 3 units wide"
        );
        let dot = tessellate(&[[5., 5.]], InkWidth::Bold);
        assert_eq!(bounds(&dot), [2., 2., 8., 8.], "a 12-gon of radius 3");
        assert_eq!(dot.vertices.len(), 30, "ten triangles");
    }

    fn stroke(points: Vec<[f32; 2]>, width: InkWidth) -> Stroke {
        Stroke::from_stored(
            StrokeId::from_bytes(&[1; 16]).unwrap(),
            SpaceId::from_bytes(&[2; 16]).unwrap(),
            InkAnchor::Text {
                block: BlockId::from_bytes(&[3; 16]).unwrap(),
                at: 0,
            },
            width,
            InkColor::Ink,
            0,
            points,
        )
        .unwrap()
    }

    #[test]
    fn the_cache_makes_a_path_again_only_when_points_or_width_change() {
        let mut cache = InkCache::default();
        let first = cache.path(&stroke(vec![[0., 0.], [10., 0.]], InkWidth::Medium));
        let again = cache.path(&stroke(vec![[0., 0.], [10., 0.]], InkWidth::Medium));
        assert!(
            Rc::ptr_eq(&first, &again),
            "the same stroke reuses its path"
        );
        let moved = cache.path(&stroke(vec![[0., 5.], [10., 5.]], InkWidth::Medium));
        assert_eq!(bounds(&moved), [0., 3.5, 10., 6.5], "new points");
        let wider = cache.path(&stroke(vec![[0., 5.], [10., 5.]], InkWidth::Bold));
        assert_eq!(bounds(&wider), [0., 2., 10., 8.], "a new width");
        assert_eq!(cache.len(), 1, "one entry per stroke");
    }

    #[test]
    fn simplifying_keeps_corners_and_drops_points_within_tolerance() {
        let wobbly = [[0., 0.], [5., 0.25], [10., -0.2], [10.2, 5.], [10., 10.]];
        assert_eq!(
            simplify(&wobbly, 0.4),
            vec![[0., 0.], [10., -0.2], [10., 10.]],
            "the 0.25 bump goes, the corner stays"
        );
        assert_eq!(
            simplify(&wobbly, 0.1),
            vec![[0., 0.], [5., 0.25], [10., -0.2], [10.2, 5.], [10., 10.]],
            "nothing is within 0.1"
        );
    }

    #[test]
    fn a_closed_loop_keeps_its_far_side() {
        let square = [[0., 0.], [10., 0.], [10., 10.], [0., 10.], [0., 0.]];
        assert_eq!(simplify(&square, 0.4), square.to_vec());
    }

    #[test]
    fn the_eraser_touches_a_stroke_whose_line_comes_within_its_radius() {
        let line = [[0., 0.], [20., 0.]];
        let touched = |a: [f32; 2], b: [f32; 2]| touches(&line, a, b, 6.);
        assert_eq!(
            [
                touched([10., -5.], [10., -7.]),
                touched([10., -7.], [10., -9.]),
                touched([5., -20.], [5., 20.]),
                touched([25., 3.], [30., 3.]),
                touched([26., 3.], [30., 3.]),
            ],
            [true, false, true, true, false],
            "5 above the line, 7 above it, a path crossing it with both ends 20 away, \
             5.83 past its end, 6.71 past its end"
        );
        assert_eq!(
            [
                touches(&[[0., 0.]], [3., 4.], [3., 4.], 6.),
                touches(&[[0., 0.]], [5., 4.], [5., 4.], 6.),
            ],
            [true, false],
            "a dot 5 away and 6.40 away"
        );
    }

    fn id(n: u8) -> StrokeId {
        StrokeId::from_bytes(&[n; 16]).unwrap()
    }

    fn at(x: f32, y: f32) -> PagePoint {
        PagePoint::new(x, y)
    }

    /// Strokes 1, 2, and 3. To the eraser they are upright lines at x 10,
    /// 20, and 30. To the lasso each is one point on y 0 at that x, and a
    /// selection's box reaches 5 past its points.
    struct Columns;

    impl Strokes for Columns {
        fn under(&mut self, from: PagePoint, to: PagePoint) -> Vec<StrokeId> {
            let [x0, _] = from.from(at(0., 0.));
            let [x1, _] = to.from(at(0., 0.));
            (1..=3)
                .filter(|n| {
                    let x = 10. * *n as f32;
                    x0.min(x1) <= x && x <= x0.max(x1)
                })
                .map(|n| id(n as u8))
                .collect()
        }

        fn in_loop(&mut self, ring: &[PagePoint]) -> Vec<StrokeId> {
            let ring: Vec<[f32; 2]> = ring.iter().map(|p| p.from(at(0., 0.))).collect();
            (1..=3u8)
                .filter(|n| mostly_inside(&ring, &[[10. * *n as f32, 0.]]))
                .map(id)
                .collect()
        }

        fn in_box(&mut self, picked: &Picked, at_: PagePoint) -> bool {
            let [x, y] = at_.from(at(0., 0.));
            let xs: Vec<f32> = (1..=3u8)
                .filter(|n| picked.ids().contains(&id(*n)))
                .map(|n| 10. * n as f32)
                .collect();
            let (lo, hi) = (xs[0] - 5., xs[xs.len() - 1] + 5.);
            lo <= x && x <= hi && y.abs() <= 5.
        }
    }

    #[test]
    fn a_concave_loop_holds_what_its_inside_holds() {
        let c = [
            [0., 0.],
            [30., 0.],
            [30., 10.],
            [10., 10.],
            [10., 20.],
            [30., 20.],
            [30., 30.],
            [0., 30.],
        ];
        assert_eq!(
            [
                [5., 15.],
                [20., 15.],
                [20., 5.],
                [20., 25.],
                [35., 5.],
                [-1., 15.]
            ]
            .map(|p| inside(&c, p)),
            [true, false, true, true, false, false],
            "the spine, the mouth of the C, the two arms, right of it, left of it"
        );
        assert!(
            mostly_inside(&c, &[[20., 5.], [20., 25.], [20., 15.], [40., 40.]]),
            "two of four points is half"
        );
        assert!(
            !mostly_inside(&c, &[[20., 5.], [20., 15.], [40., 40.]]),
            "one of three is less"
        );
        assert!(
            !mostly_inside(&[[0., 0.], [9., 9.]], &[[1., 1.]]),
            "a loop of two points holds nothing"
        );
    }

    fn lasso(ids: &[u8]) -> Gesture {
        let mut gesture = Gesture::Idle(Tool::Lasso);
        let lo = 10. * ids[0] as f32 - 5.;
        let hi = 10. * ids[ids.len() - 1] as f32 + 5.;
        gesture.press(at(lo, -5.), Some(0), &mut Columns);
        for p in [at(hi, -5.), at(hi, 5.), at(lo, 5.)] {
            gesture.drag(p, &mut Columns);
        }
        assert_eq!(gesture.release(&mut Columns), None);
        gesture
    }

    fn selected(ids: &[u8]) -> Gesture {
        Gesture::Selected(Picked::new(ids.iter().map(|n| id(*n)).collect()).unwrap())
    }

    #[test]
    fn the_lasso_selects_moves_and_lets_go() {
        let mut gesture = lasso(&[1, 2]);
        assert_eq!(gesture, selected(&[1, 2]), "a loop around x 5 to 25");

        gesture.press(at(15., 0.), Some(0), &mut Columns);
        gesture.drag(at(18., 40.), &mut Columns);
        assert_eq!(gesture.shift(), [3., 40.], "moving, live");
        assert_eq!(gesture.picked(), Some(&Picked(vec![id(1), id(2)])));
        assert_eq!(
            gesture.release(&mut Columns),
            Some(Done::Move {
                ids: vec![id(1), id(2)],
                by: [3., 40.]
            })
        );
        assert_eq!(gesture, selected(&[1, 2]), "still selected after the move");

        gesture.press(at(24., 1.), Some(0), &mut Columns);
        assert_eq!(
            gesture.release(&mut Columns),
            None,
            "a click inside moves nothing"
        );
        assert_eq!(gesture, selected(&[1, 2]));

        gesture.press(at(24., 1.), Some(0), &mut Columns);
        gesture.drag(at(30., 30.), &mut Columns);
        assert!(gesture.escape(), "Esc cancels the move");
        assert_eq!(gesture, selected(&[1, 2]));
        assert!(gesture.escape(), "a second Esc drops the selection");
        assert_eq!(gesture, Gesture::Idle(Tool::Lasso));
        assert!(!gesture.escape(), "a third leaves draw mode");
    }

    #[test]
    fn a_click_outside_a_tool_change_or_delete_drops_the_selection() {
        let mut gesture = lasso(&[2, 3]);
        gesture.press(at(50., 0.), Some(0), &mut Columns);
        assert!(
            matches!(gesture, Gesture::Looping(_)),
            "a press outside starts a new loop"
        );
        assert_eq!(gesture.release(&mut Columns), None);
        assert_eq!(gesture, Gesture::Idle(Tool::Lasso), "which held nothing");

        let mut gesture = lasso(&[2, 3]);
        gesture.press(at(50., 0.), None, &mut Columns);
        assert_eq!(gesture, Gesture::Idle(Tool::Lasso), "a press on the desk");

        let mut gesture = lasso(&[1, 3]);
        gesture.choose(Tool::Pen);
        assert_eq!(gesture, Gesture::Idle(Tool::Pen), "another tool");

        let mut gesture = lasso(&[3, 3]);
        assert_eq!(gesture.take_selection(), Some(Picked(vec![id(3)])));
        assert_eq!(gesture, Gesture::Idle(Tool::Lasso), "Delete took it");
        assert_eq!(gesture.take_selection(), None, "and there is none left");
    }

    #[test]
    fn one_eraser_drag_hides_what_it_touches_and_removes_it_on_release() {
        let mut gesture = Gesture::Idle(Tool::Pen);
        gesture.choose(Tool::Eraser);
        gesture.press(at(5., 0.), None, &mut Columns);
        assert_eq!(gesture.erasing(), &[] as &[StrokeId], "a press on the desk");
        gesture.drag(at(15., 0.), &mut Columns);
        gesture.drag(at(25., 0.), &mut Columns);
        gesture.drag(at(12., 0.), &mut Columns);
        assert_eq!(gesture.erasing(), &[id(1), id(2)], "hidden while it drags");
        assert_eq!(
            gesture.release(&mut Columns),
            Some(Done::Erase(vec![id(1), id(2)]))
        );
        assert_eq!(gesture, Gesture::Idle(Tool::Eraser));
        gesture.press(at(32., 0.), Some(0), &mut Columns);
        assert_eq!(
            gesture.release(&mut Columns),
            None,
            "a drag that touched nothing"
        );
    }

    #[test]
    fn esc_cancels_a_gesture_and_then_leaves() {
        let mut gesture = Gesture::Idle(Tool::Eraser);
        gesture.press(at(10., 0.), Some(0), &mut Columns);
        assert!(gesture.escape(), "the drag is cancelled");
        assert_eq!(gesture, Gesture::Idle(Tool::Eraser));
        assert_eq!(gesture.release(&mut Columns), None, "and its strokes stay");
        assert!(!gesture.escape(), "nothing left, so draw mode ends");
        let mut pen = Gesture::Idle(Tool::Pen);
        pen.press(at(1., 1.), None, &mut Columns);
        assert_eq!(
            pen,
            Gesture::Idle(Tool::Pen),
            "the pen starts only on a sheet"
        );
        pen.press(at(1., 1.), Some(2), &mut Columns);
        pen.drag(at(4., 5.), &mut Columns);
        assert_eq!(
            pen.release(&mut Columns),
            Some(Done::Stroke(Live {
                page: 2,
                points: vec![at(1., 1.), at(4., 5.)]
            }))
        );
    }

    #[test]
    fn a_dot_stays_a_dot() {
        assert_eq!(simplify(&[[3., 4.]], 0.4), vec![[3., 4.]]);
        assert_eq!(
            simplify(&[[3., 4.], [3.1, 4.]], 0.4),
            vec![[3., 4.], [3.1, 4.]]
        );
    }
}
