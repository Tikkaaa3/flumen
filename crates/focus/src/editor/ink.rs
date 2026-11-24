//! Draw mode: what the pointer does while it draws, how a drawn stroke
//! becomes stored points, and the tessellated paths painting reuses.

use std::collections::{HashMap, HashSet};
use std::f32::consts::TAU;
use std::rc::Rc;
use std::time::{Duration, Instant};

use focus_model::{
    BoxId, ConnectionId, Document, InkAnchor, InkColor, InkWidth, LineStyle, Look, PenKind, Rev,
    ShapeId, ShapeKind, Stroke, StrokeCut, StrokeId,
};
use gpui::{Bounds, Path, PathBuilder, Pixels, Point, point, px};

use super::layout::BlockLayout;
use super::surface::{
    Drawable, Frame, InkInView, InkMark, InkOn, InkOrigin, InkSpot, PagePoint, PageRect, Spot,
    ViewMap,
};

/// How far a simplified stroke may stray from the drawn one, in page
/// units.
pub const SIMPLIFY_TOLERANCE: f32 = 0.4;
/// The sides of the polygon a one-point stroke paints as.
const DOT_SIDES: usize = 12;
/// How long one frame may spend making paths for strokes coming into view.
/// The rest wait for the next frame, so opening a sheet with thousands of
/// strokes fills it in over a few frames instead of stalling one.
pub const TESSELLATE_BUDGET: Duration = Duration::from_millis(1);
/// The most vertices a canvas frame paints the full paths of. Past it, the
/// strokes in view paint as coarse paths and dots.
pub const VERTEX_BUDGET: usize = 60_000;
/// A stroke that covers less than this many screen pixels across paints as
/// a dot when the full paths are over budget.
const DOT_BELOW: f32 = 2.;
/// While the strokes that paint as paths still take more than
/// `VERTEX_BUDGET` vertices, the smallest of them up to this size paint as
/// dots too.
const DOT_AT_MOST: f32 = 4.;
/// Below this zoom a canvas is far out: its text paints as bars, and a
/// stroke up to `DOT_FAR_MOST` across may paint as a dot.
pub const FAR_BELOW: f32 = 0.4;
/// Far out, the smallest strokes up to this size paint as dots while the
/// paths are still over budget, so the budget holds however much ink is in
/// view.
const DOT_FAR_MOST: f32 = 32.;
/// A dot's vertices when it paints as a square among paths.
const DOT_VERTICES: usize = 6;

/// Each stroke's path at zoom 1 in page units from its anchor's origin,
/// with the width and points it was made from. A path is made again only
/// when those change, as a lasso move or an undo of one does. On a canvas
/// it also keeps each stroke's coarse path, at the coarseness it was last
/// painted at, and what the ink resolves to.
#[derive(Default)]
pub struct InkCache {
    paths: HashMap<StrokeId, Tessellated>,
    coarse: HashMap<StrokeId, (i32, Tessellated)>,
    canvas: CanvasInks,
}

struct Tessellated {
    width: InkWidth,
    pen: PenKind,
    points: Vec<[f32; 2]>,
    pace: Vec<f32>,
    path: Rc<Path<Pixels>>,
}

impl InkCache {
    pub fn path(&mut self, stroke: &Stroke) -> Rc<Path<Pixels>> {
        if let Some(path) = self.cached(stroke) {
            return path;
        }
        let path = Rc::new(stroke_path(stroke, stroke.points()));
        let cached = Tessellated::of(stroke, path.clone());
        self.paths.insert(stroke.id(), cached);
        path
    }

    /// The stroke's path when it is made already and still current.
    fn cached(&self, stroke: &Stroke) -> Option<Rc<Path<Pixels>>> {
        self.paths
            .get(&stroke.id())
            .filter(|cached| cached.made_from(stroke))
            .map(|cached| cached.path.clone())
    }

    /// The stroke's coarse path for zoom step `step`, made now if `make`,
    /// else only when it is made already.
    fn coarse(&mut self, stroke: &Stroke, step: i32, make: bool) -> Option<Rc<Path<Pixels>>> {
        let kept = self.coarse_at(stroke).filter(|(at, _)| *at == step);
        if let Some((_, path)) = kept {
            return Some(path);
        }
        if !make {
            return None;
        }
        let points = simplify(stroke.points(), coarse_tolerance(step));
        let path = Rc::new(stroke_path(stroke, &points));
        let made = Tessellated::of(stroke, path.clone());
        self.coarse.insert(stroke.id(), (step, made));
        Some(path)
    }

    /// The stroke's coarse path for whatever step it was made for, while
    /// it is still current.
    fn coarse_at(&self, stroke: &Stroke) -> Option<(i32, Rc<Path<Pixels>>)> {
        self.coarse
            .get(&stroke.id())
            .filter(|(_, made)| made.made_from(stroke))
            .map(|(step, made)| (*step, made.path.clone()))
    }

    pub fn len(&self) -> usize {
        self.paths.len().max(self.coarse.len())
    }

    pub fn retain(&mut self, keep: impl Fn(StrokeId) -> bool) {
        self.paths.retain(|id, _| keep(*id));
        self.coarse.retain(|id, _| keep(*id));
    }
}

impl Tessellated {
    fn of(stroke: &Stroke, path: Rc<Path<Pixels>>) -> Tessellated {
        Tessellated {
            width: stroke.width(),
            pen: stroke.pen(),
            points: stroke.points().to_vec(),
            pace: stroke.look().pace.clone(),
            path,
        }
    }

    fn made_from(&self, stroke: &Stroke) -> bool {
        self.width == stroke.width()
            && self.pen == stroke.pen()
            && self.points == stroke.points()
            && self.pace == stroke.look().pace
    }
}

/// How wide a stroke's line is drawn: a highlighter's is wider than its
/// width setting says.
pub fn drawn_width(stroke: &Stroke) -> f32 {
    stroke.width().page_units() * stroke.pen().spread()
}

/// The path of `stroke` along `points`, which are its own or a coarser line
/// through them. A speed-varied stroke keeps its widths only along its own
/// points.
fn stroke_path(stroke: &Stroke, points: &[[f32; 2]]) -> Path<Pixels> {
    let pace = &stroke.look().pace;
    if !pace.is_empty() && pace.len() == points.len() {
        let full = drawn_width(stroke);
        let widths: Vec<f32> = pace.iter().map(|p| p * full).collect();
        return super::drawn::paced(points, &widths);
    }
    tessellate_at(points, drawn_width(stroke))
}

/// How a frame paints the ink in view: every stroke's full path, or on a
/// canvas over `VERTEX_BUDGET`, coarse paths. Either way, a canvas over it
/// shows its smallest strokes as dots, as `dot_below` picks them.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Drawing {
    Full,
    /// Each path simplified for the canvas zoom step nearest the zoom, at
    /// `coarse_tolerance(step)`.
    Coarse {
        step: i32,
    },
}

impl Drawing {
    fn coarse(zoom: f32) -> Drawing {
        Drawing::Coarse {
            step: (zoom.log2() * 8.).round() as i32,
        }
    }
}

/// How far a coarse path for zoom step `step`, at 2^(step/8), may stray
/// from its stroke, in page units: 0.4 units divided by the zoom, so 0.4
/// screen pixels.
pub fn coarse_tolerance(step: i32) -> f32 {
    SIMPLIFY_TOLERANCE / 2f32.powf(step as f32 / 8.)
}

/// How many screen pixels across what a stroke covers is at `zoom`.
fn across(stroke: &Stroke, zoom: f32) -> f32 {
    let [l, t, r, b] = stroke.bounds();
    ((r - l).max(b - t) + drawn_width(stroke)) * zoom
}

/// The size in screen pixels under which a stroke in view paints as a dot,
/// when the full paths in view are over budget: `DOT_BELOW`, or larger, a
/// quarter pixel at a time up to `DOT_AT_MOST`, or far out `DOT_FAR_MOST`,
/// while the full paths of the strokes still painting as paths and
/// `DOT_VERTICES` for each dot take more than `VERTEX_BUDGET`.
fn dot_below<'a>(strokes: impl Iterator<Item = &'a Stroke>, zoom: f32) -> f32 {
    let most = match zoom < FAR_BELOW {
        true => DOT_FAR_MOST,
        false => DOT_AT_MOST,
    };
    let mut saved = vec![0usize; ((most - DOT_BELOW) * 4.) as usize];
    let mut painted = 0;
    for stroke in strokes {
        let across = across(stroke, zoom);
        if across < DOT_BELOW {
            painted += DOT_VERTICES;
            continue;
        }
        let full = full_vertices(stroke);
        painted += full;
        if let Some(n) = saved.get_mut(((across - DOT_BELOW) * 4.) as usize) {
            *n += full.saturating_sub(DOT_VERTICES);
        }
    }
    let mut below = DOT_BELOW;
    for n in saved {
        if painted <= VERTEX_BUDGET {
            break;
        }
        painted -= n;
        below += 0.25;
    }
    below
}

/// The vertices of a stroke's full path, as `tessellate` makes it: six a
/// segment, or ten triangles for a dot.
fn full_vertices(stroke: &Stroke) -> usize {
    match stroke.points().len() {
        0 | 1 => 3 * (DOT_SIDES - 2),
        n => 6 * (n - 1),
    }
}

/// A stroke where one frame resolves it, and what its path covers there.
#[derive(Clone, Copy)]
struct Resolved {
    id: StrokeId,
    origin: InkOrigin,
    reach: PageRect,
}

/// What a canvas's ink resolves to, kept between frames: each text box's
/// strokes and ink bounds, and the strokes on the bare canvas.
#[derive(Default)]
struct CanvasInks {
    boxes: HashMap<BoxId, BoxInk>,
    /// Every stroke on the bare canvas in seq order, for the document's ink
    /// revision. Their places come from their anchors alone.
    loose: Option<(Rev, Vec<Resolved>)>,
}

/// One box's ink: every stroke on its text where it resolves, in seq
/// order, and the box's ink bounds, its text joined with what those
/// strokes cover. Kept while the box's placed bounds, the shaped layout of
/// each of its blocks, and the ink revision of each of its blocks are the
/// same, so a stroke changes only its own box's ink.
struct BoxInk {
    index: usize,
    text: Bounds<Pixels>,
    layouts: Vec<Option<Rc<BlockLayout>>>,
    inks: Vec<Option<Rev>>,
    bounds: PageRect,
    strokes: Vec<Resolved>,
}

impl CanvasInks {
    /// Box `ix` of `frame`'s ink, made again when what it came from changed.
    fn of_box(&mut self, doc: &Document, frame: &Frame, ix: usize) -> &BoxInk {
        let column = &frame.boxes()[ix];
        let ids = column.blocks.clone().map(|block| frame.id(block));
        let layouts = column.blocks.clone().map(|block| frame.layout(block));
        let fresh = self.boxes.get(&column.id).is_some_and(|kept| {
            kept.index == ix
                && kept.text == column.bounds
                && kept.layouts.len() == column.blocks.len()
                && kept.layouts.iter().zip(layouts).all(|(a, b)| match (a, b) {
                    (Some(a), Some(b)) => Rc::ptr_eq(a, b),
                    (None, None) => true,
                    _ => false,
                })
                && kept
                    .inks
                    .iter()
                    .zip(ids)
                    .all(|(a, id)| *a == doc.ink_rev_in(id))
        });
        if !fresh {
            if self.boxes.len() > frame.boxes().len() {
                let live: HashSet<BoxId> = frame.boxes().iter().map(|column| column.id).collect();
                self.boxes.retain(|id, _| live.contains(id));
            }
            let mut strokes: Vec<(u64, Resolved)> = vec![];
            for block in column.blocks.clone() {
                for stroke in doc.strokes_in(frame.id(block)) {
                    if let Some(origin) = frame.ink_origin(spot(stroke.anchor(), block)) {
                        let resolved = Resolved {
                            id: stroke.id(),
                            origin,
                            reach: reach(stroke, origin.at),
                        };
                        strokes.push((stroke.seq(), resolved));
                    }
                }
            }
            strokes.sort_by_key(|(seq, _)| *seq);
            let bounds = strokes
                .iter()
                .fold(PageRect::of(column.bounds), |all, (_, s)| {
                    all.union(s.reach)
                });
            let kept = BoxInk {
                index: ix,
                text: column.bounds,
                layouts: column
                    .blocks
                    .clone()
                    .map(|block| frame.layout(block).cloned())
                    .collect(),
                inks: column
                    .blocks
                    .clone()
                    .map(|block| doc.ink_rev_in(frame.id(block)))
                    .collect(),
                bounds,
                strokes: strokes.into_iter().map(|(_, s)| s).collect(),
            };
            self.boxes.insert(column.id, kept);
        }
        &self.boxes[&column.id]
    }

    /// Every stroke on the bare canvas, made again when any stroke changed.
    fn loose(&mut self, doc: &Document, frame: &Frame) -> &[Resolved] {
        if self
            .loose
            .as_ref()
            .is_none_or(|(rev, _)| *rev != doc.ink_rev())
        {
            let mut strokes: Vec<(u64, Resolved)> = doc
                .strokes()
                .filter(|stroke| matches!(stroke.anchor(), InkAnchor::Canvas { .. }))
                .filter_map(|stroke| {
                    let origin = frame.ink_origin(spot(stroke.anchor(), 0))?;
                    let resolved = Resolved {
                        id: stroke.id(),
                        origin,
                        reach: reach(stroke, origin.at),
                    };
                    Some((stroke.seq(), resolved))
                })
                .collect();
            strokes.sort_by_key(|(seq, _)| *seq);
            let strokes = strokes.into_iter().map(|(_, s)| s).collect();
            self.loose = Some((doc.ink_rev(), strokes));
        }
        self.loose.as_ref().map_or(&[], |(_, strokes)| strokes)
    }
}

/// What a stroke's path covers at `origin`: its points' box grown by half
/// its width.
pub fn reach(stroke: &Stroke, origin: PagePoint) -> PageRect {
    let widest = stroke.look().pace.iter().copied().fold(1f32, f32::max);
    PageRect::from_edges(origin, stroke.bounds()).grow(drawn_width(stroke) * widest / 2.)
}

/// The strokes whose paths meet `rect` on a canvas, with where each
/// resolves: those on the text of each box whose ink bounds meet it, so a
/// stroke reaching in from a box out of view still shows, then those on
/// the bare canvas, each tested by its own bounds. Each group is in seq
/// order.
fn canvas_ink<'a>(
    doc: &'a Document,
    frame: &Frame,
    inks: &mut CanvasInks,
    rect: PageRect,
) -> Vec<(&'a Stroke, InkOrigin)> {
    let mut found = vec![];
    let mut take = |resolved: &[Resolved]| {
        for s in resolved.iter().filter(|s| s.reach.meets(rect)) {
            if let Some(stroke) = doc.stroke(s.id) {
                found.push((stroke, s.origin));
            }
        }
    };
    for ix in 0..frame.boxes().len() {
        let ink = inks.of_box(doc, frame, ix);
        if ink.bounds.meets(rect) {
            take(&ink.strokes);
        }
    }
    take(inks.loose(doc, frame));
    found
}

/// A stroke as `PathBuilder::stroke` draws it. One point is a dot: a
/// filled polygon as wide as the stroke, since a stroke of one point has
/// no length to draw.
#[cfg(test)]
pub fn tessellate(points: &[[f32; 2]], width: InkWidth) -> Path<Pixels> {
    tessellate_at(points, width.page_units())
}

/// A line of `width` page units through `points`, as `tessellate` draws it.
pub fn tessellate_at(points: &[[f32; 2]], width: f32) -> Path<Pixels> {
    let at = |[x, y]: [f32; 2]| point(px(x), px(y));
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
    Highlighter,
    Eraser,
    StrokeEraser,
    Lasso,
    Rectangle,
    Diamond,
    Ellipse,
    /// Drags out a frame, on a note space only.
    Frame,
    Line,
    Arrow,
}

impl Tool {
    /// How the tool erases, when it is an eraser.
    pub fn erases(self) -> Option<EraseBy> {
        match self {
            Tool::Eraser => Some(EraseBy::Part),
            Tool::StrokeEraser => Some(EraseBy::Stroke),
            _ => None,
        }
    }

    /// The shape the tool draws, when it draws one.
    pub fn shape(self) -> Option<ShapeKind> {
        match self {
            Tool::Rectangle => Some(ShapeKind::Rectangle),
            Tool::Diamond => Some(ShapeKind::Diamond),
            Tool::Ellipse => Some(ShapeKind::Ellipse),
            Tool::Frame => Some(ShapeKind::Frame),
            _ => None,
        }
    }

    /// Whether the tool draws a line or an arrow.
    pub fn draws_line(self) -> bool {
        matches!(self, Tool::Line | Tool::Arrow)
    }

    /// Whether a press with this tool places a new shape or line.
    pub fn places(self) -> bool {
        self.shape().is_some() || self.draws_line()
    }

    /// Whether the tool draws ink with a pen.
    pub fn inks(self) -> bool {
        matches!(self, Tool::Pen | Tool::Highlighter)
    }
}

/// What an eraser takes: the part of a stroke it passes over, or every
/// stroke it touches, whole.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum EraseBy {
    Part,
    Stroke,
}

impl EraseBy {
    fn tool(self) -> Tool {
        match self {
            EraseBy::Part => Tool::Eraser,
            EraseBy::Stroke => Tool::StrokeEraser,
        }
    }
}

/// The ink a pen or the highlighter draws with.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct PenStyle {
    pub width: InkWidth,
    pub color: InkColor,
    /// In percent.
    pub opacity: u8,
}

impl Default for PenStyle {
    fn default() -> PenStyle {
        PenStyle {
            width: InkWidth::Medium,
            color: InkColor::Ink,
            opacity: 100,
        }
    }
}

/// What the draw tools draw and erase with. The pen and the highlighter each
/// keep their own ink, the shape and line tools share one look, and the
/// erasers one size, so that sizing one leaves the others. It is the same in
/// every note and survives a restart.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct DrawStyle {
    pub pen: PenStyle,
    pub highlighter: PenStyle,
    pub eraser: InkWidth,
    /// The look of a new shape, line, or arrow.
    pub look: Look,
    /// How a new line or arrow runs between its ends.
    pub line: LineStyle,
    /// Whether the pen's width varies with its speed, for new strokes.
    pub speed: bool,
}

impl Default for DrawStyle {
    fn default() -> DrawStyle {
        DrawStyle {
            pen: PenStyle::default(),
            highlighter: PenStyle {
                width: InkWidth::Bold,
                color: InkColor::Tint(focus_model::Tint::Tag(focus_model::TagColor::Yellow)),
                opacity: 40,
            },
            eraser: InkWidth::Medium,
            look: Look::default(),
            line: LineStyle::Straight,
            speed: true,
        }
    }
}

impl DrawStyle {
    /// The width the settings panel shows and sets while `tool` is the tool:
    /// the erasers' size for an eraser, a pen's own width, or the shapes'.
    pub fn width(&mut self, tool: Tool) -> &mut InkWidth {
        match tool {
            Tool::Eraser | Tool::StrokeEraser => &mut self.eraser,
            Tool::Pen | Tool::Lasso => &mut self.pen.width,
            Tool::Highlighter => &mut self.highlighter.width,
            _ => &mut self.look.width,
        }
    }
}

/// Draw mode, on from `Ctrl+D` until `Ctrl+D` or `Esc`. It starts with the
/// pen. The keyboard still edits text at the caret.
pub struct Draw {
    pub gesture: Gesture,
    /// Whether the pointer was where a stroke may start at its last move,
    /// so the cursor changes when that changes.
    pub over_drawable: bool,
    /// The shape or line just drawn, picked until the next one is started.
    pub fresh: Option<super::pointer::Picked>,
    /// What an eraser that is down has touched besides ink: shapes and lines
    /// go whole, when it lifts.
    pub erased_shapes: Vec<ShapeId>,
    pub erased_lines: Vec<ConnectionId>,
}

impl Draw {
    pub fn new(tool: Tool) -> Draw {
        Draw {
            gesture: Gesture::Idle(tool),
            over_drawable: false,
            fresh: None,
            erased_shapes: vec![],
            erased_lines: vec![],
        }
    }
}

/// A shape or line being dragged out. `shift` holds its sides equal or its
/// angle to steps of 15 degrees.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Draft {
    pub tool: Tool,
    pub on: Drawable,
    pub from: PagePoint,
    pub to: PagePoint,
    pub shift: bool,
}

impl Draft {
    /// Where the drag ends, with `Shift`'s rule applied.
    pub fn end(&self) -> PagePoint {
        let [dx, dy] = self.to.from(self.from);
        if !self.shift {
            return self.to;
        }
        if self.tool.draws_line() {
            let length = dx.hypot(dy);
            let step = std::f32::consts::PI / 12.;
            let angle = (dy.atan2(dx) / step).round() * step;
            return self
                .from
                .offset([length * angle.cos(), length * angle.sin()]);
        }
        let side = dx.abs().max(dy.abs());
        self.from.offset([side * dx.signum(), side * dy.signum()])
    }

    /// The box the drag spans, for a shape, once it is at least a few units
    /// across.
    pub fn rect(&self) -> Option<PageRect> {
        let rect = PageRect::around([self.from, self.end()])?;
        (f32::from(rect.width()) >= 4. || f32::from(rect.height()) >= 4.).then_some(rect)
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
    /// An eraser is down. The strokes it has touched show as what it leaves
    /// of them until it lifts and leaves that.
    Erasing(Erase),
    /// The lasso is drawing its loop.
    Looping(Live),
    /// A shape or a line is being dragged out.
    Shaping(Draft),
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
    /// The strokes an eraser of `radius` touches moving from `from` to
    /// `to`.
    fn under(&mut self, from: PagePoint, to: PagePoint, radius: f32) -> Vec<Touched<'_>>;
    /// The strokes with at least half their points inside the loop.
    fn in_loop(&mut self, ring: &[PagePoint]) -> Vec<StrokeId>;
    /// Whether `at` is inside the selection's box.
    fn in_box(&mut self, picked: &Picked, at: PagePoint) -> bool;
}

/// A stroke the eraser touches, as the screen shows it.
pub struct Touched<'s> {
    pub id: StrokeId,
    pub origin: PagePoint,
    pub points: &'s [[f32; 2]],
    /// It shows as a dot, which stands for all of it, so it goes whole.
    pub dot: bool,
}

/// What a finished gesture asks the document to do.
#[derive(Clone, PartialEq, Debug)]
pub enum Done {
    Stroke(Live),
    Shape(Draft),
    Erase(Vec<StrokeId>),
    Cut(Vec<StrokeCut>),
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
            Gesture::Drawing(live) => live.tool,
            Gesture::Shaping(draft) => draft.tool,
            Gesture::Erasing(erase) => erase.by.tool(),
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

    /// What an eraser that is down leaves of the strokes it has touched,
    /// which show that way until it lifts.
    pub fn cuts(&self) -> &[StrokeCut] {
        match self {
            Gesture::Erasing(erase) => &erase.cuts,
            _ => &[],
        }
    }

    /// Where an eraser that is down goes next and how far it reaches.
    pub fn erase_step(&self, to: PagePoint) -> Option<(PagePoint, PagePoint, f32)> {
        match self {
            Gesture::Erasing(erase) => Some((erase.last, to, erase.radius())),
            _ => None,
        }
    }

    /// The size of an eraser that is down.
    pub fn erasing(&self) -> Option<InkWidth> {
        match self {
            Gesture::Erasing(erase) => Some(erase.size),
            _ => None,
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

    /// The button goes down at `at`, where a stroke may start `on`, if
    /// anywhere. Inside the selection's box it starts a move; anywhere else
    /// the selection goes. The pen and the lasso start only where a stroke
    /// may, an eraser anywhere, keeping the size `eraser` until it lifts.
    pub fn press(
        &mut self,
        at: PagePoint,
        on: Option<Drawable>,
        eraser: InkWidth,
        strokes: &mut impl Strokes,
    ) {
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
        let tool = self.tool();
        *self = match (tool, tool.erases(), on) {
            (_, Some(by), _) => {
                let mut erase = Erase {
                    by,
                    size: eraser,
                    last: at,
                    cuts: vec![],
                };
                erase.touch(at, at, strokes.under(at, at, erase.radius()));
                Gesture::Erasing(erase)
            }
            (Tool::Pen | Tool::Highlighter, _, Some(on)) => {
                Gesture::Drawing(Live::new(on, at, tool))
            }
            (Tool::Lasso, _, Some(on)) => Gesture::Looping(Live::new(on, at, tool)),
            (tool, _, Some(on)) if tool.places() => Gesture::Shaping(Draft {
                tool,
                on,
                from: at,
                to: at,
                shift: false,
            }),
            (tool, _, _) => Gesture::Idle(tool),
        };
    }

    /// The pointer moves to `at` with the button down.
    pub fn drag(&mut self, at: PagePoint, strokes: &mut impl Strokes) {
        match self {
            Gesture::Drawing(live) | Gesture::Looping(live) => live.push(at),
            Gesture::Erasing(erase) => {
                let from = std::mem::replace(&mut erase.last, at);
                erase.touch(from, at, strokes.under(from, at, erase.radius()));
            }
            Gesture::Moving { to, .. } => *to = at,
            Gesture::Shaping(draft) => draft.to = at,
            Gesture::Idle(_) | Gesture::Selected(_) => {}
        }
    }

    /// The button goes up. A loop selects what it holds, and a move keeps
    /// its strokes selected.
    pub fn release(&mut self, strokes: &mut impl Strokes) -> Option<Done> {
        let tool = self.tool();
        let (rest, done) = match std::mem::replace(self, Gesture::Idle(tool)) {
            Gesture::Drawing(live) => (Gesture::Idle(tool), Some(Done::Stroke(live))),
            Gesture::Shaping(draft) => (Gesture::Idle(tool), Some(Done::Shape(draft))),
            Gesture::Erasing(Erase { by, cuts, .. }) => {
                let done = match by {
                    _ if cuts.is_empty() => None,
                    EraseBy::Stroke => Some(Done::Erase(cuts.iter().map(|cut| cut.id).collect())),
                    EraseBy::Part => Some(Done::Cut(cuts)),
                };
                (Gesture::Idle(tool), done)
            }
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

/// A non-empty set of what the lasso holds on a note page.
#[derive(Clone, PartialEq, Debug)]
pub struct Picked {
    strokes: Vec<StrokeId>,
    shapes: Vec<ShapeId>,
    lines: Vec<ConnectionId>,
}

impl Picked {
    pub fn new(ids: Vec<StrokeId>) -> Option<Picked> {
        Picked::of(ids, vec![], vec![])
    }

    pub fn of(
        strokes: Vec<StrokeId>,
        shapes: Vec<ShapeId>,
        lines: Vec<ConnectionId>,
    ) -> Option<Picked> {
        let picked = Picked {
            strokes,
            shapes,
            lines,
        };
        (!picked.strokes.is_empty() || !picked.shapes.is_empty() || !picked.lines.is_empty())
            .then_some(picked)
    }

    pub fn ids(&self) -> &[StrokeId] {
        &self.strokes
    }

    pub fn shapes(&self) -> &[ShapeId] {
        &self.shapes
    }

    pub fn lines(&self) -> &[ConnectionId] {
        &self.lines
    }
}

/// An eraser's drag: how it erases, its size, where the pointer was last, and what
/// it leaves so far of each stroke it has cut, in the order first cut,
/// with the pieces relative to the stroke's anchor's origin. The stroke
/// eraser leaves nothing of any stroke it touches.
#[derive(Clone, PartialEq, Debug)]
pub struct Erase {
    by: EraseBy,
    size: InkWidth,
    last: PagePoint,
    cuts: Vec<StrokeCut>,
}

impl Erase {
    fn radius(&self) -> f32 {
        eraser_radius(self.size)
    }

    /// Erases what the pointer passed over moving from `from` to `to`
    /// from the strokes it touched. Cutting the pieces left so far by each
    /// step leaves what cutting the stroke by the whole path would, since
    /// what goes is the union of what each step covers.
    fn touch(&mut self, from: PagePoint, to: PagePoint, touched: Vec<Touched>) {
        let radius = self.radius();
        for touched in touched {
            let at = self.cuts.iter().position(|cut| cut.id == touched.id);
            let whole = self.by == EraseBy::Stroke || touched.dot;
            let path = [from.from(touched.origin), to.from(touched.origin)];
            match (at, whole) {
                (Some(at), true) => self.cuts[at].pieces.clear(),
                (None, true) => self.cuts.push(StrokeCut {
                    id: touched.id,
                    pieces: vec![],
                }),
                (Some(at), false) => {
                    let pieces = &mut self.cuts[at].pieces;
                    *pieces = pieces
                        .iter()
                        .flat_map(|piece| {
                            focus_model::cut(piece, &path, radius)
                                .unwrap_or_else(|| vec![piece.clone()])
                        })
                        .collect();
                }
                (None, false) => {
                    if let Some(pieces) = focus_model::cut(touched.points, &path, radius) {
                        self.cuts.push(StrokeCut {
                            id: touched.id,
                            pieces,
                        });
                    }
                }
            }
        }
    }
}

/// A stroke being drawn, or the lasso's loop, in page units, on the sheet
/// where it started or on a canvas.
#[derive(Clone, PartialEq, Debug)]
pub struct Live {
    pub on: Drawable,
    pub points: Vec<PagePoint>,
    /// The tool drawing it.
    pub tool: Tool,
}

impl Live {
    fn new(on: Drawable, at: PagePoint, tool: Tool) -> Live {
        Live {
            on,
            points: vec![at],
            tool,
        }
    }

    pub fn push(&mut self, at: PagePoint) {
        if self.points.last() != Some(&at) {
            self.points.push(at);
        }
    }
}

/// How near an eraser's path a stroke's centre line must come, in page
/// units, at each of the toolbar's three sizes. Medium is about 6 screen
/// pixels at the usual zoom.
pub fn eraser_radius(size: InkWidth) -> f32 {
    match size {
        InkWidth::Fine => 3.,
        InkWidth::Medium => 6.,
        InkWidth::Bold => 12.,
    }
}
/// How far the selection's box reaches past its strokes' points, in page
/// units.
const SELECTION_PAD: f32 = 6.;

/// The strokes a view shows, found the first time someone asks, so a pen
/// stroke never looks for them.
pub struct OnScreen<'a> {
    doc: &'a Document,
    frame: &'a Frame,
    view: &'a ViewMap,
    inks: &'a mut InkCache,
    keep: &'a [StrokeId],
    budget: Option<Duration>,
    deferred: bool,
    drawing: Drawing,
    painted: Painted,
    shown: Option<Vec<Shown<'a>>>,
    /// The box around the shapes and lines of a pick, which a press inside
    /// moves with its strokes.
    pick_extra: Option<PageRect>,
}

/// A stroke on screen, with where its anchor resolves and what paints it.
pub struct Shown<'a> {
    pub stroke: &'a Stroke,
    pub origin: InkOrigin,
    pub mark: InkMark,
}

/// What a painting `OnScreen` drew, for `--report-ink`.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Painted {
    /// The strokes in view, and of those the ones painted at all.
    pub in_view: usize,
    pub painted: usize,
    pub dots: usize,
    /// The vertices the full paths in view would take, and those the paths
    /// painted take.
    pub full_vertices: usize,
    pub vertices: usize,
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
            budget: None,
            deferred: false,
            drawing: Drawing::Full,
            painted: Painted::default(),
            shown: None,
            pick_extra: None,
        }
    }

    /// A press inside this box also counts as inside the pick.
    pub fn with_pick_extra(mut self, extra: Option<PageRect>) -> OnScreen<'a> {
        self.pick_extra = extra;
        self
    }

    /// Makes new paths for at most `budget` from the first one, for
    /// painting, and always at least one. Finding the strokes in view comes
    /// before it and doesn't count, or a slow find would leave room for one
    /// path a frame. A stroke whose path waits paints with another path it
    /// has, made for another drawing, or else is left out, and `deferred`
    /// says so. On a canvas whose full paths in view are over
    /// `VERTEX_BUDGET`, painting uses coarse paths. Which strokes show as
    /// dots there doesn't depend on this, so the eraser touches a dot the
    /// way it paints.
    pub fn budget(mut self, budget: Duration) -> OnScreen<'a> {
        self.budget = Some(budget);
        self
    }

    /// True when `shown` painted strokes with other paths than its drawing
    /// asks for, or left them out, because making theirs ran past the
    /// budget.
    pub fn deferred(&self) -> bool {
        self.deferred
    }

    /// The drawing `shown` used.
    pub fn drawing(&self) -> Drawing {
        self.drawing
    }

    /// What `shown` painted.
    pub fn painted(&self) -> Painted {
        self.painted
    }

    /// Always resolves `ids` with their paths, outside the budget, and when
    /// their anchors are on sheets out of view, so a selection shows whole
    /// and keeps showing after its old place scrolls away during a move.
    pub fn keeping(mut self, ids: &'a [StrokeId]) -> OnScreen<'a> {
        self.keep = ids;
        self
    }

    /// The strokes in paint order. On Pages only the blocks on the sheets
    /// in view are asked for strokes. On a canvas only the boxes whose ink
    /// bounds meet the view are, and every stroke on the bare canvas is
    /// tested by its bounds. A stroke whose block isn't measured or settled
    /// waits, as its text does.
    pub fn shown(&mut self) -> &[Shown<'a>] {
        let OnScreen {
            doc,
            frame,
            view,
            inks,
            keep,
            budget,
            deferred,
            drawing,
            painted,
            shown,
            ..
        } = self;
        shown.get_or_insert_with(|| {
            let in_view = frame.ink_in_view(view);
            let on_canvas = matches!(in_view, InkInView::Bounds(_));
            let found: Vec<(&'a Stroke, InkOrigin)> = match in_view {
                InkInView::Sheets(pages) => {
                    let mut found = vec![];
                    for ix in frame.blocks_on(pages.clone()) {
                        for stroke in doc.strokes_in(frame.id(ix)) {
                            if let Some(origin) = frame.ink_origin(spot(stroke.anchor(), ix))
                                && matches!(origin.on, InkOn::Sheet(page) if pages.contains(&page))
                            {
                                found.push((stroke, origin));
                            }
                        }
                    }
                    found
                }
                InkInView::Bounds(rect) => canvas_ink(doc, frame, &mut inks.canvas, rect),
            };
            painted.in_view = found.len();
            painted.full_vertices = found.iter().map(|(stroke, _)| full_vertices(stroke)).sum();
            let mut dots_below = 0.;
            if on_canvas && painted.full_vertices > VERTEX_BUDGET {
                dots_below = dot_below(found.iter().map(|(stroke, _)| *stroke), view.zoom());
                if budget.is_some() {
                    *drawing = Drawing::coarse(view.zoom());
                }
            }
            let mut strokes = vec![];
            let mut until: Option<Instant> = None;
            let mut may_make = || match (*budget, until) {
                (None, _) => true,
                (Some(budget), None) => {
                    until = Some(Instant::now() + budget);
                    true
                }
                (Some(_), Some(until)) => Instant::now() < until,
            };
            for (stroke, origin) in found {
                let dot = across(stroke, view.zoom()) < dots_below;
                let wanted = match *drawing {
                    _ if dot => Some(InkMark::Dot(reach(stroke, origin.at))),
                    Drawing::Coarse { step } => inks
                        .coarse(stroke, step, false)
                        .or_else(|| inks.coarse(stroke, step, may_make()))
                        .map(InkMark::Path),
                    Drawing::Full => inks
                        .cached(stroke)
                        .or_else(|| may_make().then(|| inks.path(stroke)))
                        .map(InkMark::Path),
                };
                let mark = match wanted {
                    Some(mark) => mark,
                    None => {
                        *deferred = true;
                        let other = inks.coarse_at(stroke).map(|(_, path)| path);
                        match other.or_else(|| inks.cached(stroke)) {
                            Some(path) => InkMark::Path(path),
                            None => continue,
                        }
                    }
                };
                painted.painted += 1;
                match &mark {
                    InkMark::Dot(_) => painted.dots += 1,
                    InkMark::Path(path) => painted.vertices += path.vertices.len(),
                }
                strokes.push(Shown {
                    stroke,
                    origin,
                    mark,
                });
            }
            let found: HashSet<StrokeId> = match keep.is_empty() {
                true => HashSet::new(),
                false => strokes.iter().map(|shown| shown.stroke.id()).collect(),
            };
            for id in keep.iter() {
                if found.contains(id) {
                    continue;
                }
                let Some(stroke) = doc.stroke(*id) else {
                    continue;
                };
                if let Some(origin) = origin_of(frame, stroke.anchor()) {
                    let mark = InkMark::Path(inks.path(stroke));
                    strokes.push(Shown {
                        stroke,
                        origin,
                        mark,
                    });
                }
            }
            strokes.sort_by_key(|shown| shown.stroke.seq());
            strokes
        })
    }

    /// The strokes whose paths lie wholly inside `rect` on a canvas, as a
    /// marquee picks them. None on Pages.
    pub fn held_by(&mut self, rect: PageRect) -> Vec<StrokeId> {
        canvas_ink(self.doc, self.frame, &mut self.inks.canvas, rect)
            .into_iter()
            .filter(|(stroke, origin)| rect.encloses(reach(stroke, origin.at)))
            .map(|(stroke, _)| stroke.id())
            .collect()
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
        let strokes = PageRect::around(points).map(|rect| rect.grow(SELECTION_PAD));
        match (strokes, self.pick_extra.map(|rect| rect.offset(by))) {
            (Some(a), Some(b)) => Some(a.union(b)),
            (a, b) => a.or(b),
        }
    }
}

/// A rectangle as `[left, top, right, bottom]`.
type Edges = [f32; 4];

/// What a stroke's path covers, from its anchor's origin.
fn edges(stroke: &Stroke) -> Edges {
    let [l, t, r, b] = stroke.bounds();
    let w = stroke.width().page_units() / 2.;
    [l - w, t - w, r + w, b + w]
}

fn overlap(a: Edges, b: Edges) -> bool {
    a[0] <= b[2] && b[0] <= a[2] && a[1] <= b[3] && b[1] <= a[3]
}

impl Strokes for OnScreen<'_> {
    fn under(&mut self, from: PagePoint, to: PagePoint, r: f32) -> Vec<Touched<'_>> {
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
                // A dot is erased where it shows, over all its stroke covers.
                if let InkMark::Dot(dot) = shown.mark {
                    return PageRect::around([from, to])
                        .is_some_and(|swept| swept.grow(r).meets(dot));
                }
                overlap(edges(shown.stroke), reach) && touches(shown.stroke.points(), a, b, r)
            })
            .map(|shown| Touched {
                id: shown.stroke.id(),
                origin: shown.origin.at,
                points: shown.stroke.points(),
                dot: matches!(shown.mark, InkMark::Dot(_)),
            })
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

/// A stored anchor as the frame knows it, with its block by index, which a
/// `Canvas` anchor doesn't use.
pub fn spot(anchor: InkAnchor, block: usize) -> InkSpot {
    match anchor {
        InkAnchor::Text { at, .. } => InkSpot::Text(Spot { block, offset: at }),
        InkAnchor::Margin { at, .. } => InkSpot::Margin(Spot { block, offset: at }),
        InkAnchor::Canvas { origin: [x, y] } => InkSpot::Canvas(PagePoint::new(x, y)),
    }
}

/// Where a stored anchor resolves in `frame`, finding its block by id.
/// `None` while its text isn't placed.
pub fn origin_of(frame: &Frame, anchor: InkAnchor) -> Option<InkOrigin> {
    let block = match anchor.point() {
        Some(at) => frame.index_of(at.block)?,
        None => 0,
    };
    frame.ink_origin(spot(anchor, block))
}

/// Anchors points drawn `on` a sheet or a canvas by the rule a new stroke
/// follows, and gives them relative to the anchor's origin. On a canvas a
/// stroke whose bounds touch no row of a box stays where it is, from its
/// first point.
pub fn anchor(
    frame: &Frame,
    on: Drawable,
    points: &[PagePoint],
) -> Option<(InkAnchor, Vec<[f32; 2]>)> {
    let bounds = PageRect::around(points.iter().copied())?;
    let spot = match on {
        Drawable::Sheet(page) => frame.anchor_ink(page, bounds)?,
        Drawable::Canvas => frame
            .anchor_on_canvas(bounds)
            .unwrap_or(InkSpot::Canvas(points[0])),
    };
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
        InkSpot::Canvas(at) => InkAnchor::Canvas {
            origin: at.coords(),
        },
    };
    Some((anchor, points.iter().map(|p| p.from(origin.at)).collect()))
}

/// Anchors a shape or a line whose box on the page is `rect`, drawn `on` a
/// sheet or a canvas, by the rule a stroke follows. A shape on a canvas that
/// touches a box's text stays on the bare canvas: only ink rides a box.
pub fn anchor_box(frame: &Frame, on: Drawable, rect: PageRect) -> Option<(InkAnchor, PagePoint)> {
    let spot = match on {
        Drawable::Sheet(page) => frame.anchor_ink(page, rect)?,
        Drawable::Canvas => InkSpot::Canvas(rect.origin()),
    };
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
        InkSpot::Canvas(at) => InkAnchor::Canvas {
            origin: at.coords(),
        },
    };
    Some((anchor, origin.at))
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

/// The cells across and down a box that `half_inside` samples.
const AREA_GRID: usize = 16;

/// Whether at least half the area of the box `[left, top, right, bottom]`
/// is inside `ring`, by the even-odd rule `inside` uses, measured at the
/// centres of a 16 by 16 grid of cells.
pub fn half_inside(ring: &[[f32; 2]], [l, t, r, b]: [f32; 4]) -> bool {
    let n = AREA_GRID as f32;
    let held = (0..AREA_GRID * AREA_GRID)
        .filter(|k| {
            let (i, j) = ((k % AREA_GRID) as f32, (k / AREA_GRID) as f32);
            let p = [l + (r - l) * (i + 0.5) / n, t + (b - t) * (j + 0.5) / n];
            inside(ring, p)
        })
        .count();
    2 * held >= AREA_GRID * AREA_GRID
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
    use crate::editor::layout::{BlockStyle, Row};
    use crate::editor::surface::{CanvasView, Metrics, Placed, place_canvas};
    use focus_model::{
        BlockId, BlockKind, Change, Edit, InsertBy, Layout, Library, MarkSet, Marker, Page,
        Selected, Snapshot, SpaceId, Timestamp, UiState, Viewport,
    };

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
    fn far_out_dots_grow_until_the_paths_fit_the_budget() {
        // 2,000 twelve-point rings 26 units across: 132,000 vertices of
        // full paths, more than twice the budget.
        let ring: Vec<[f32; 2]> = (0..12)
            .map(|k| {
                let a = k as f32 * std::f32::consts::TAU / 11.;
                [13. + 13. * a.cos(), 13. + 13. * a.sin()]
            })
            .collect();
        let rings = vec![stroke(ring, InkWidth::Medium); 2000];
        assert_eq!(rings.iter().map(full_vertices).sum::<usize>(), 132_000);
        let near = dot_below(rings.iter(), 0.5);
        assert!(
            near <= DOT_AT_MOST,
            "at 50% a ring of 14 pixels keeps its shape: {near}"
        );
        let below = dot_below(rings.iter(), 0.25);
        assert!(
            below > 27.5 * 0.25,
            "at 25% every ring, 6.9 pixels across, paints as a dot: {below}"
        );
        let mut many = rings.clone();
        let line = stroke(vec![[0., 0.], [400., 0.]], InkWidth::Medium);
        many.extend(std::iter::repeat_n(line, 10));
        assert!(
            dot_below(many.iter(), 0.25) < 101.5 * 0.25,
            "a line 100 pixels long keeps its shape far out"
        );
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
    /// 20, and 30 from y -20 to 20, touched by a move across their x. To
    /// the lasso each is one point on y 0 at that x, and a selection's box
    /// reaches 5 past its points.
    struct Columns;

    const COLUMNS: [[[f32; 2]; 2]; 3] = [
        [[10., -20.], [10., 20.]],
        [[20., -20.], [20., 20.]],
        [[30., -20.], [30., 20.]],
    ];

    impl Strokes for Columns {
        fn under(&mut self, from: PagePoint, to: PagePoint, _: f32) -> Vec<Touched<'_>> {
            let [x0, _] = from.from(at(0., 0.));
            let [x1, _] = to.from(at(0., 0.));
            (1..=3u8)
                .filter(|n| {
                    let x = 10. * *n as f32;
                    x0.min(x1) <= x && x <= x0.max(x1)
                })
                .map(|n| Touched {
                    id: id(n),
                    origin: at(0., 0.),
                    points: &COLUMNS[n as usize - 1],
                    dot: false,
                })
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

    /// Strokes at the page's origin, touched by a move that comes within the
    /// eraser's radius of their points. The lasso picks none of them.
    struct Lines(Vec<(StrokeId, Vec<[f32; 2]>)>);

    impl Strokes for Lines {
        fn under(&mut self, from: PagePoint, to: PagePoint, radius: f32) -> Vec<Touched<'_>> {
            let (a, b) = (from.from(at(0., 0.)), to.from(at(0., 0.)));
            self.0
                .iter()
                .filter(|(_, points)| touches(points, a, b, radius))
                .map(|(id, points)| Touched {
                    id: *id,
                    origin: at(0., 0.),
                    points,
                    dot: false,
                })
                .collect()
        }

        fn in_loop(&mut self, _: &[PagePoint]) -> Vec<StrokeId> {
            vec![]
        }

        fn in_box(&mut self, _: &Picked, _: PagePoint) -> bool {
            false
        }
    }

    #[test]
    fn a_width_sizes_the_erasers_while_one_is_the_tool_and_else_the_pen() {
        let mut style = DrawStyle::default();
        *style.width(Tool::StrokeEraser) = InkWidth::Bold;
        assert_eq!(
            (style.pen.width, style.eraser),
            (InkWidth::Medium, InkWidth::Bold),
            "bold with the stroke eraser"
        );
        assert_eq!(
            *style.width(Tool::Eraser),
            InkWidth::Bold,
            "both erasers share it"
        );
        *style.width(Tool::Pen) = InkWidth::Fine;
        assert_eq!(
            (style.pen.width, style.eraser),
            (InkWidth::Fine, InkWidth::Bold),
            "fine with the pen"
        );
        *style.width(Tool::Lasso) = InkWidth::Medium;
        assert_eq!(
            (style.pen.width, style.eraser),
            (InkWidth::Medium, InkWidth::Bold),
            "medium with the lasso"
        );
    }

    #[test]
    fn an_erasers_size_sets_how_much_of_a_line_it_cuts_away() {
        for (size, ends) in [(InkWidth::Fine, [47., 53.]), (InkWidth::Bold, [38., 62.])] {
            let mut line = Lines(vec![(id(1), vec![[0., 0.], [100., 0.]])]);
            let mut gesture = Gesture::Idle(Tool::Eraser);
            gesture.press(at(50., -20.), None, size, &mut line);
            gesture.drag(at(50., 20.), &mut line);
            assert_eq!(
                gesture.release(&mut line),
                Some(Done::Cut(vec![StrokeCut {
                    id: id(1),
                    pieces: vec![
                        vec![[0., 0.], [ends[0], 0.]],
                        vec![[ends[1], 0.], [100., 0.]]
                    ],
                }])),
                "a {size:?} eraser down across x 50"
            );
        }
    }

    #[test]
    fn each_step_of_a_drag_cuts_what_is_left_as_the_whole_path_would() {
        let mut line = Lines(vec![(id(1), vec![[0., 0.], [100., 0.]])]);
        let mut gesture = Gesture::Idle(Tool::Eraser);
        gesture.press(at(30., -20.), None, InkWidth::Medium, &mut line);
        gesture.drag(at(30., 20.), &mut line);
        let cut = |pieces: Vec<Vec<[f32; 2]>>| StrokeCut { id: id(1), pieces };
        assert_eq!(
            gesture.cuts(),
            [cut(vec![
                vec![[0., 0.], [24., 0.]],
                vec![[36., 0.], [100., 0.]]
            ])],
            "down across x 30"
        );
        gesture.drag(at(70., 20.), &mut line);
        gesture.drag(at(70., -20.), &mut line);
        let three = cut(vec![
            vec![[0., 0.], [24., 0.]],
            vec![[36., 0.], [64., 0.]],
            vec![[76., 0.], [100., 0.]],
        ]);
        assert_eq!(
            gesture.cuts(),
            std::slice::from_ref(&three),
            "along y 20, which misses, and back up across x 70, which cuts the piece left              right of 36, as cutting the line by the whole path does"
        );
        assert_eq!(
            gesture.release(&mut Lines(vec![])),
            Some(Done::Cut(vec![three])),
            "the release leaves what the drag cut, without the screen"
        );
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

    #[test]
    fn a_loop_holds_a_box_when_half_its_area_is_inside() {
        let square = [[0., 0.], [60., 0.], [60., 100.], [0., 100.]];
        let box_at = |left: f32| [left, 10., left + 100., 50.];
        assert_eq!(
            [box_at(-40.), box_at(10.), box_at(14.), box_at(200.)].map(|b| half_inside(&square, b)),
            [true, true, false, false],
            "a loop from x 0 to 60 holds 60% of a box 100 wide from -40, half of one from 10, \
             46% of one from 14, and none of one from 200"
        );
        let ring = [
            [0., 0.],
            [100., 0.],
            [100., 100.],
            [0., 100.],
            [0., 0.],
            [50., 50.],
        ];
        assert!(
            half_inside(&ring, [0., 0., 100., 100.]),
            "a loop drawn round and closed back to its start holds the box under it"
        );
    }

    fn lasso(ids: &[u8]) -> Gesture {
        let mut gesture = Gesture::Idle(Tool::Lasso);
        let lo = 10. * ids[0] as f32 - 5.;
        let hi = 10. * ids[ids.len() - 1] as f32 + 5.;
        gesture.press(
            at(lo, -5.),
            Some(Drawable::Sheet(0)),
            InkWidth::Medium,
            &mut Columns,
        );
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

        gesture.press(
            at(15., 0.),
            Some(Drawable::Sheet(0)),
            InkWidth::Medium,
            &mut Columns,
        );
        gesture.drag(at(18., 40.), &mut Columns);
        assert_eq!(gesture.shift(), [3., 40.], "moving, live");
        assert_eq!(gesture.picked(), Picked::new(vec![id(1), id(2)]).as_ref());
        assert_eq!(
            gesture.release(&mut Columns),
            Some(Done::Move {
                ids: vec![id(1), id(2)],
                by: [3., 40.]
            })
        );
        assert_eq!(gesture, selected(&[1, 2]), "still selected after the move");

        gesture.press(
            at(24., 1.),
            Some(Drawable::Sheet(0)),
            InkWidth::Medium,
            &mut Columns,
        );
        assert_eq!(
            gesture.release(&mut Columns),
            None,
            "a click inside moves nothing"
        );
        assert_eq!(gesture, selected(&[1, 2]));

        gesture.press(
            at(24., 1.),
            Some(Drawable::Sheet(0)),
            InkWidth::Medium,
            &mut Columns,
        );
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
        gesture.press(
            at(50., 0.),
            Some(Drawable::Sheet(0)),
            InkWidth::Medium,
            &mut Columns,
        );
        assert!(
            matches!(gesture, Gesture::Looping(_)),
            "a press outside starts a new loop"
        );
        assert_eq!(gesture.release(&mut Columns), None);
        assert_eq!(gesture, Gesture::Idle(Tool::Lasso), "which held nothing");

        let mut gesture = lasso(&[2, 3]);
        gesture.press(at(50., 0.), None, InkWidth::Medium, &mut Columns);
        assert_eq!(gesture, Gesture::Idle(Tool::Lasso), "a press on the desk");

        let mut gesture = lasso(&[1, 3]);
        gesture.choose(Tool::Pen);
        assert_eq!(gesture, Gesture::Idle(Tool::Pen), "another tool");

        let mut gesture = lasso(&[3, 3]);
        assert_eq!(gesture.take_selection(), Picked::new(vec![id(3)]));
        assert_eq!(gesture, Gesture::Idle(Tool::Lasso), "Delete took it");
        assert_eq!(gesture.take_selection(), None, "and there is none left");
    }

    #[test]
    fn one_stroke_eraser_drag_hides_what_it_touches_and_removes_it_on_release() {
        let mut gesture = Gesture::Idle(Tool::Pen);
        gesture.choose(Tool::StrokeEraser);
        gesture.press(at(5., 0.), None, InkWidth::Medium, &mut Columns);
        assert_eq!(gesture.cuts(), [], "a press on the desk");
        gesture.drag(at(15., 0.), &mut Columns);
        gesture.drag(at(25., 0.), &mut Columns);
        gesture.drag(at(12., 0.), &mut Columns);
        let whole = |n| StrokeCut {
            id: id(n),
            pieces: vec![],
        };
        assert_eq!(
            gesture.cuts(),
            [whole(1), whole(2)],
            "hidden whole while it drags"
        );
        assert_eq!(
            gesture.release(&mut Columns),
            Some(Done::Erase(vec![id(1), id(2)]))
        );
        assert_eq!(gesture, Gesture::Idle(Tool::StrokeEraser));
        gesture.press(
            at(32., 0.),
            Some(Drawable::Sheet(0)),
            InkWidth::Medium,
            &mut Columns,
        );
        assert_eq!(
            gesture.release(&mut Columns),
            None,
            "a drag that touched nothing"
        );
    }

    #[test]
    fn one_eraser_drag_cuts_what_it_passes_over_along_its_whole_path() {
        let split = |x: f32| StrokeCut {
            id: id((x / 10.) as u8),
            pieces: vec![vec![[x, -20.], [x, -6.]], vec![[x, 6.], [x, 20.]]],
        };
        let mut gesture = Gesture::Idle(Tool::Pen);
        gesture.choose(Tool::Eraser);
        gesture.press(at(5., 0.), None, InkWidth::Medium, &mut Columns);
        gesture.drag(at(15., 0.), &mut Columns);
        assert_eq!(
            gesture.cuts(),
            [split(10.)],
            "column 1 shows cut while the drag is past it"
        );
        gesture.drag(at(25., 0.), &mut Columns);
        gesture.drag(at(12., 0.), &mut Columns);
        assert_eq!(
            gesture.release(&mut Columns),
            Some(Done::Cut(vec![split(10.), split(20.)])),
            "each column loses 6 either side of the path across it"
        );
        assert_eq!(gesture, Gesture::Idle(Tool::Eraser));

        gesture.press(
            at(30., 0.),
            Some(Drawable::Sheet(0)),
            InkWidth::Medium,
            &mut Columns,
        );
        assert_eq!(
            gesture.release(&mut Columns),
            Some(Done::Cut(vec![split(30.)])),
            "a press without moving cuts a circle out"
        );
        gesture.press(
            at(32., 0.),
            Some(Drawable::Sheet(0)),
            InkWidth::Medium,
            &mut Columns,
        );
        assert_eq!(
            gesture.release(&mut Columns),
            None,
            "a drag that touched nothing"
        );
    }

    #[test]
    fn esc_cancels_a_gesture_and_then_leaves() {
        let mut gesture = Gesture::Idle(Tool::Eraser);
        gesture.press(
            at(10., 0.),
            Some(Drawable::Sheet(0)),
            InkWidth::Medium,
            &mut Columns,
        );
        assert!(gesture.escape(), "the drag is cancelled");
        assert_eq!(gesture, Gesture::Idle(Tool::Eraser));
        assert_eq!(gesture.release(&mut Columns), None, "and its strokes stay");
        assert!(!gesture.escape(), "nothing left, so draw mode ends");
        let mut pen = Gesture::Idle(Tool::Pen);
        pen.press(at(1., 1.), None, InkWidth::Medium, &mut Columns);
        assert_eq!(
            pen,
            Gesture::Idle(Tool::Pen),
            "the pen starts only on a sheet"
        );
        pen.press(
            at(1., 1.),
            Some(Drawable::Sheet(2)),
            InkWidth::Medium,
            &mut Columns,
        );
        pen.drag(at(4., 5.), &mut Columns);
        assert_eq!(
            pen.release(&mut Columns),
            Some(Done::Stroke(Live {
                on: Drawable::Sheet(2),
                points: vec![at(1., 1.), at(4., 5.)],
                tool: Tool::Pen,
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

    /// Places every box of a canvas with one row per block, ten units a
    /// byte, at the box's origin.
    fn canvas_frame(doc: &Document) -> Frame {
        let mut runs: Vec<(super::super::surface::Shown, std::ops::Range<usize>)> = vec![];
        let mut placed = vec![];
        for (ix, (block, _)) in doc.iter().enumerate() {
            let len = block.text().len() as u32;
            let row = Row {
                line: 0,
                bytes: 0..len,
                stops: (0..=len).map(|b| (b, px(10. * b as f32))).collect(),
            };
            let style = BlockStyle::of(BlockKind::Paragraph);
            placed.push(Placed {
                id: block.id(),
                metrics: Metrics::Measured(Rc::new(BlockLayout::from_rows(vec![row], style))),
                marker: Marker::None,
                spare: false,
            });
            let textbox = doc.textbox(block.textbox().unwrap()).unwrap();
            match runs.last_mut() {
                Some((shown, run)) if shown.id == textbox.id() => run.end = ix + 1,
                _ => runs.push((textbox.into(), ix..ix + 1)),
            }
        }
        place_canvas(placed, runs)
    }

    fn seqs(screen: &mut OnScreen) -> Vec<u64> {
        screen
            .shown()
            .iter()
            .map(|shown| shown.stroke.seq())
            .collect()
    }

    #[test]
    fn a_pen_lift_on_a_canvas_anchors_to_box_text_or_where_the_stroke_starts() {
        let mut library = Library::open(
            Snapshot {
                spaces: vec![],
                ui: UiState::new(Page::Spaces, None),
                open_document: None,
                ..Snapshot::default()
            },
            Vec::<Vec<Change>>::new(),
            Timestamp::from_millis(0),
        );
        let space = library.create_space(Layout::Canvas, Timestamp::from_millis(1));
        let edit = Edit::AddBox {
            origin: [100., 50.],
            text: "abcd".into(),
            kind: focus_model::BlockKind::Paragraph,
            marks: MarkSet::EMPTY,
            by: InsertBy::Paste,
        };
        library
            .edit(space, Selected::Nothing, edit, Timestamp::from_millis(2))
            .unwrap();
        let doc = library.document(space).unwrap();
        let frame = canvas_frame(doc);
        let block = doc.get(0).unwrap().id();
        assert_eq!(
            anchor(
                &frame,
                Drawable::Canvas,
                &[at(115., 60.), at(125., 62.), at(119., 70.)]
            ),
            Some((
                InkAnchor::Text { block, at: 2 },
                vec![[-5., 10.], [5., 12.], [-1., 20.]]
            )),
            "over the row, centred at x 120, the third character's edge, 20 into the box"
        );
        assert_eq!(
            anchor(&frame, Drawable::Canvas, &[at(150., 60.), at(170., 90.)]),
            Some((
                InkAnchor::Canvas {
                    origin: [150., 60.]
                },
                vec![[0., 0.], [20., 30.]]
            )),
            "right of the row's end at x 140 is blank canvas, though inside the box"
        );
    }

    #[test]
    fn a_canvas_shows_the_ink_whose_bounds_meet_the_view_wherever_it_is_anchored() {
        let mut library = Library::open(
            Snapshot {
                spaces: vec![],
                ui: UiState::new(Page::Spaces, None),
                open_document: None,
                ..Snapshot::default()
            },
            Vec::<Vec<Change>>::new(),
            Timestamp::from_millis(0),
        );
        let space = library.create_space(Layout::Canvas, Timestamp::from_millis(1));
        let edit = |library: &mut Library<_>, edit: Edit| {
            library
                .edit(space, Selected::Nothing, edit, Timestamp::from_millis(2))
                .unwrap();
        };
        for y in [0., 100.] {
            let text = "abcd".into();
            let (marks, by) = (MarkSet::EMPTY, InsertBy::Paste);
            let origin = [0., y];
            edit(
                &mut library,
                Edit::AddBox {
                    origin,
                    text,
                    kind: focus_model::BlockKind::Paragraph,
                    marks,
                    by,
                },
            );
        }
        let stroke = |anchor, points| Edit::AddStroke {
            anchor,
            width: InkWidth::Medium,
            color: InkColor::Ink,
            points,
        };
        let canvas = |x, y| InkAnchor::Canvas { origin: [x, y] };
        edit(
            &mut library,
            stroke(canvas(600., 0.), vec![[0., 0.], [10., 10.]]),
        );
        edit(&mut library, stroke(canvas(5000., 5000.), vec![[0., 0.]]));
        let doc = library.document(space).unwrap().clone();
        let frame = canvas_frame(&doc);
        let viewport = Bounds::new(point(px(0.), px(0.)), gpui::size(px(400.), px(200.)));
        let view = CanvasView::open(Viewport::new([400., -50.], 1.)).map(viewport);
        let mut inks = InkCache::default();
        assert_eq!(
            // The two boxes took paint orders 0 and 1, which strokes share.
            seqs(&mut OnScreen::new(&doc, &frame, &view, &mut inks)),
            [2],
            "the view from x 400 to 800 shows the stroke at 600 and not the one at 5000"
        );

        let first = doc.get(0).unwrap().id();
        let text = InkAnchor::Text {
            block: first,
            at: 1,
        };
        edit(&mut library, stroke(text, vec![[0., 5.], [480., 5.]]));
        let doc = library.document(space).unwrap().clone();
        assert_eq!(
            seqs(&mut OnScreen::new(&doc, &frame, &view, &mut inks)),
            [2, 4],
            "a stroke on the first box's text reaches into view past the box's edge at x 320, \
             though the box's ink bounds were kept from before it"
        );
        assert_eq!(
            OnScreen::new(&doc, &frame, &view, &mut inks).shown()[1].origin,
            InkOrigin {
                on: InkOn::Box(0),
                at: at(10., 0.)
            },
            "it resolves on its text, 10 units in"
        );
    }

    #[test]
    fn a_stroke_the_eraser_touched_is_cut_after_it_leaves_the_view() {
        let mut library = Library::open(
            Snapshot {
                spaces: vec![],
                ui: UiState::new(Page::Spaces, None),
                open_document: None,
                ..Snapshot::default()
            },
            Vec::<Vec<Change>>::new(),
            Timestamp::from_millis(0),
        );
        let space = library.create_space(Layout::Canvas, Timestamp::from_millis(1));
        let edit = Edit::AddStroke {
            anchor: InkAnchor::Canvas { origin: [50., 50.] },
            width: InkWidth::Medium,
            color: InkColor::Ink,
            points: vec![[0., 0.], [40., 0.]],
        };
        library
            .edit(space, Selected::Nothing, edit, Timestamp::from_millis(2))
            .unwrap();
        let doc = library.document(space).unwrap().clone();
        let frame = canvas_frame(&doc);
        let viewport = Bounds::new(point(px(0.), px(0.)), gpui::size(px(400.), px(200.)));
        let view = |x| CanvasView::open(Viewport::new([x, 0.], 1.)).map(viewport);
        let (here, away) = (view(0.), view(5000.));
        let mut inks = InkCache::default();
        let mut gesture = Gesture::Idle(Tool::Eraser);
        let on = Some(Drawable::Canvas);
        gesture.press(
            at(70., 40.),
            on,
            InkWidth::Medium,
            &mut OnScreen::new(&doc, &frame, &here, &mut inks),
        );
        gesture.drag(
            at(70., 60.),
            &mut OnScreen::new(&doc, &frame, &here, &mut inks),
        );
        assert_eq!(
            gesture.release(&mut OnScreen::new(&doc, &frame, &away, &mut inks)),
            Some(Done::Cut(vec![StrokeCut {
                id: doc.strokes().next().unwrap().id(),
                pieces: vec![vec![[0., 0.], [14., 0.]], vec![[26., 0.], [40., 0.]]],
            }])),
            "released with the view panned 5,000 units away, the line loses 6 either side of x 70"
        );
    }

    /// 1,000 twelve-point rings 26 units across, centred on (13, 13), on a
    /// canvas seen at 25%: 66,000 vertices of full paths, over the budget.
    fn far_out_rings() -> (Document, Frame, ViewMap) {
        let mut library = Library::open(
            Snapshot {
                spaces: vec![],
                ui: UiState::new(Page::Spaces, None),
                open_document: None,
                ..Snapshot::default()
            },
            Vec::<Vec<Change>>::new(),
            Timestamp::from_millis(0),
        );
        let space = library.create_space(Layout::Canvas, Timestamp::from_millis(1));
        let ring: Vec<[f32; 2]> = (0..12)
            .map(|k| {
                let a = k as f32 * std::f32::consts::TAU / 11.;
                [13. + 13. * a.cos(), 13. + 13. * a.sin()]
            })
            .collect();
        for _ in 0..1000 {
            let edit = Edit::AddStroke {
                anchor: InkAnchor::Canvas { origin: [0., 0.] },
                width: InkWidth::Medium,
                color: InkColor::Ink,
                points: ring.clone(),
            };
            library
                .edit(space, Selected::Nothing, edit, Timestamp::from_millis(2))
                .unwrap();
        }
        let doc = library.document(space).unwrap().clone();
        let frame = canvas_frame(&doc);
        let viewport = Bounds::new(point(px(0.), px(0.)), gpui::size(px(400.), px(200.)));
        let view = CanvasView::open(Viewport::new([-100., -100.], 0.25)).map(viewport);
        (doc, frame, view)
    }

    #[test]
    fn far_out_the_eraser_takes_a_dot_where_it_shows() {
        let (doc, frame, view) = far_out_rings();
        let mut inks = InkCache::default();
        let mut screen = OnScreen::new(&doc, &frame, &view, &mut inks).budget(TESSELLATE_BUDGET);
        assert!(
            screen
                .shown()
                .iter()
                .all(|shown| matches!(shown.mark, InkMark::Dot(_))),
            "at 25% every ring, 6.9 pixels across, paints as a dot"
        );
        let touched = screen.under(at(13., 13.), at(13., 13.), 6.);
        assert_eq!(
            (touched.len(), touched.iter().all(|touched| touched.dot)),
            (1000, true),
            "a touch at the centre of the dots touches them as dots, 13 units from every              ring's line"
        );
    }

    #[test]
    fn far_out_a_drag_takes_the_dots_it_touches_whole_while_it_drags_and_on_release() {
        let (doc, frame, view) = far_out_rings();
        let mut inks = InkCache::default();
        let whole: Vec<StrokeCut> = doc
            .strokes()
            .map(|stroke| StrokeCut {
                id: stroke.id(),
                pieces: vec![],
            })
            .collect();
        for (from, to, what) in [
            (at(26., 13.), at(26., 14.), "on a ring's line"),
            (at(13., 13.), at(13., 14.), "at the dots' centre"),
        ] {
            let mut gesture = Gesture::Idle(Tool::Eraser);
            let on = Some(Drawable::Canvas);
            gesture.press(
                from,
                on,
                InkWidth::Medium,
                &mut OnScreen::new(&doc, &frame, &view, &mut inks),
            );
            gesture.drag(to, &mut OnScreen::new(&doc, &frame, &view, &mut inks));
            assert_eq!(
                gesture.cuts(),
                whole,
                "{what}, painting shows every ring gone"
            );
            let done = gesture.release(&mut OnScreen::new(&doc, &frame, &view, &mut inks));
            assert_eq!(
                done,
                Some(Done::Cut(whole.clone())),
                "{what}, the release takes them whole"
            );
        }
    }
}
