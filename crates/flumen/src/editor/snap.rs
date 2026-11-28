//! Snapping on a note space: while a pick moves or resizes, its edges and
//! its centre snap to those of the items near it, and a guide shows each
//! line they meet on. With the dot grid showing, what doesn't meet an item
//! snaps to the grid. `Alt` held turns snapping off.

use gpui::{App, px};

use super::DocumentEditor;
use super::connect;
use super::draw_prefs;
use super::picks::placed_shape;
use super::pointer::Picked;
use super::surface::{Frame, PagePoint};

/// How near, in screen pixels, an edge must come to another to snap.
pub const SNAP_REACH: f32 = 6.;
/// How far apart the dot grid's dots are, in page units.
pub const GRID: f32 = 20.;

/// A box's left, top, right, and bottom edges, in page units.
pub type Edges = [f32; 4];

/// A line two items meet on, from `from` to `to` along it, in page units.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Guide {
    /// A line down the page at x `at`, or across it at y `at`.
    pub down: bool,
    pub at: f32,
    pub from: f32,
    pub to: f32,
}

/// What a snap does: how far it carries the pick, and the guides it shows.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Snapped {
    pub by: [f32; 2],
    pub guides: Vec<Guide>,
}

/// The lines along one axis a box can meet on: its two edges and its middle.
fn lines([l, t, r, b]: Edges, down: bool) -> [f32; 3] {
    match down {
        true => [l, (l + r) / 2., r],
        false => [t, (t + b) / 2., b],
    }
}

/// The nearest of `targets` to any of `own`, within `reach`, as how far
/// `own` must move to meet it.
fn nearest(own: &[f32], targets: impl Iterator<Item = f32> + Clone, reach: f32) -> Option<f32> {
    let mut best: Option<f32> = None;
    for line in own {
        for target in targets.clone() {
            let off = target - line;
            if off.abs() <= reach && best.is_none_or(|b| off.abs() < b.abs()) {
                best = Some(off);
            }
        }
    }
    best
}

/// How far a grid snap moves `value` to the nearest dot line.
fn to_grid(value: f32, grid: f32) -> f32 {
    (value / grid).round() * grid - value
}

/// The guides `moved` shows against `others` along one axis: one for each
/// line of it another item shares, from the furthest end to the furthest.
fn guides_along(moved: Edges, others: &[Edges], down: bool) -> Vec<Guide> {
    let mut guides: Vec<Guide> = vec![];
    let across = |[l, t, r, b]: Edges| if down { (t, b) } else { (l, r) };
    for line in lines(moved, down) {
        let mut span: Option<(f32, f32)> = None;
        for other in others {
            if lines(*other, down).iter().any(|at| (at - line).abs() < 0.5) {
                let (a, b) = across(*other);
                let (c, d) = across(moved);
                let (lo, hi) = (a.min(c), b.max(d));
                span = Some(span.map_or((lo, hi), |(x, y)| (x.min(lo), y.max(hi))));
            }
        }
        if let Some((from, to)) = span
            && !guides.iter().any(|guide| (guide.at - line).abs() < 0.5)
        {
            guides.push(Guide {
                down,
                at: line,
                from,
                to,
            });
        }
    }
    guides
}

fn moved_by([l, t, r, b]: Edges, [dx, dy]: [f32; 2]) -> Edges {
    [l + dx, t + dy, r + dx, b + dy]
}

/// Snaps a pick being moved, whose box would be `moving`, against the boxes
/// of `others`: each axis to the nearest line within `reach`, or else to
/// the grid when there is one.
pub fn snap_move(moving: Edges, others: &[Edges], reach: f32, grid: Option<f32>) -> Snapped {
    let mut by = [0., 0.];
    for (axis, down) in [(0, true), (1, false)] {
        let own = lines(moving, down);
        let targets = others.iter().flat_map(|other| lines(*other, down));
        by[axis] = match nearest(&own, targets, reach) {
            Some(off) => off,
            None => grid.map_or(0., |grid| to_grid(own[0], grid)),
        };
    }
    let moved = moved_by(moving, by);
    let mut guides = guides_along(moved, others, true);
    guides.extend(guides_along(moved, others, false));
    Snapped { by, guides }
}

/// Snaps the point a resize drags to: along x when the drag moves a left
/// or right edge, along y when it moves a top or bottom one. `rect` is the
/// box the resize gives with the point where it is, which the guides are
/// drawn for.
pub fn snap_point(
    at: [f32; 2],
    moves: [bool; 2],
    others: &[Edges],
    reach: f32,
    grid: Option<f32>,
) -> [f32; 2] {
    let mut out = at;
    for (axis, down) in [(0, true), (1, false)] {
        if !moves[axis] {
            continue;
        }
        let targets = others.iter().flat_map(|other| lines(*other, down));
        out[axis] += match nearest(&[at[axis]], targets, reach) {
            Some(off) => off,
            None => grid.map_or(0., |grid| to_grid(at[axis], grid)),
        };
    }
    out
}

/// The guides a box `rect` shows against `others`, once placed.
pub fn guides_for(rect: Edges, others: &[Edges]) -> Vec<Guide> {
    let mut guides = guides_along(rect, others, true);
    guides.extend(guides_along(rect, others, false));
    guides
}

/// What a drag snaps against, found once as it starts: the box of what it
/// carries and the boxes of everything else in view.
pub struct SnapFrom {
    pub start: Edges,
    pub others: Vec<Edges>,
}

impl DocumentEditor {
    /// How near, in page units, an edge must come to another to snap.
    fn snap_reach(&self) -> f32 {
        f32::from(self.view.page_length(px(SNAP_REACH)))
    }

    /// The grid's spacing while what moves on a note space snaps to it.
    pub(super) fn grid_step(&self, cx: &App) -> Option<f32> {
        (self.canvas.is_some() && draw_prefs::snap(cx)).then_some(GRID)
    }

    /// The dot grid's spacing while it shows on a note space. A PDF's pages
    /// show none.
    pub(super) fn dot_step(&self, cx: &App) -> Option<f32> {
        (self.canvas.is_some() && !self.pdf && draw_prefs::dots(cx)).then_some(GRID)
    }

    /// The boxes of the boxes and shapes in view, apart from `picked`'s,
    /// which a drag snaps to: a text box by what it shows, a card's frame
    /// or a plain box's text, as the box around a pick takes it.
    fn snap_targets(&self, frame: &Frame, picked: &Picked, cx: &App) -> Vec<Edges> {
        let view = connect::edges(self.view.page_bounds());
        let seen = |[l, t, r, b]: Edges| {
            let reach = (view[2] - view[0]).max(view[3] - view[1]);
            r >= view[0] - reach
                && l <= view[2] + reach
                && b >= view[1] - reach
                && t <= view[3] + reach
        };
        let doc = self.document(cx);
        let boxes = frame
            .boxes()
            .iter()
            .filter(|column| !picked.boxes().contains(&column.id))
            .map(|column| connect::edges(column.touch()));
        let shapes = doc
            .shapes()
            .filter(|shape| !picked.shapes().contains(&shape.id()))
            .filter_map(|shape| Some(placed_shape(frame, shape)?.bounds()));
        boxes.chain(shapes).filter(|edges| seen(*edges)).collect()
    }

    /// Where a move of `picked` from `from` to the pointer at `at` lands
    /// once snapped, noting the guides it shows. `free` is `Alt` held.
    pub(super) fn snapped_move(
        &mut self,
        picked: &Picked,
        from: PagePoint,
        at: PagePoint,
        free: bool,
        cx: &App,
    ) -> PagePoint {
        if free {
            self.set_guides(vec![]);
            return at;
        }
        if self
            .canvas
            .as_ref()
            .is_some_and(|canvas| canvas.snap.is_none())
        {
            let Some(frame) = self.frame.clone() else {
                return at;
            };
            let Some(start) = self.pick_rect(&frame, picked, None, cx) else {
                return at;
            };
            let [l, t] = start.origin().coords();
            let snap = SnapFrom {
                start: [
                    l,
                    t,
                    l + f32::from(start.width()),
                    t + f32::from(start.height()),
                ],
                others: self.snap_targets(&frame, picked, cx),
            };
            if let Some(canvas) = &mut self.canvas {
                canvas.snap = Some(snap);
            }
        }
        let (reach, grid) = (self.snap_reach(), self.grid_step(cx));
        let Some(snap) = self.canvas.as_ref().and_then(|canvas| canvas.snap.as_ref()) else {
            return at;
        };
        let [dx, dy] = at.from(from);
        let [l, t, r, b] = snap.start;
        let moving = [l + dx, t + dy, r + dx, b + dy];
        let snapped = snap_move(moving, &snap.others, reach, grid);
        self.set_guides(snapped.guides);
        let [x, y] = at.coords();
        PagePoint::new(x + snapped.by[0], y + snapped.by[1])
    }

    /// Where the dragged handle of a resize lands once snapped: `moves`
    /// says which of its coordinates the handle moves.
    pub(super) fn snapped_handle(
        &mut self,
        picked: &Picked,
        at: PagePoint,
        moves: [bool; 2],
        free: bool,
        cx: &App,
    ) -> PagePoint {
        if free || moves == [false, false] {
            self.set_guides(vec![]);
            return at;
        }
        if self
            .canvas
            .as_ref()
            .is_some_and(|canvas| canvas.snap.is_none())
        {
            let Some(frame) = self.frame.clone() else {
                return at;
            };
            let snap = SnapFrom {
                start: [0.; 4],
                others: self.snap_targets(&frame, picked, cx),
            };
            if let Some(canvas) = &mut self.canvas {
                canvas.snap = Some(snap);
            }
        }
        let (reach, grid) = (self.snap_reach(), self.grid_step(cx));
        let Some(snap) = self.canvas.as_ref().and_then(|canvas| canvas.snap.as_ref()) else {
            return at;
        };
        let [x, y] = snap_point(at.coords(), moves, &snap.others, reach, grid);
        PagePoint::new(x, y)
    }

    /// Shows the guides a resized box `rect` meets.
    pub(super) fn guide_rect(&mut self, rect: Edges) {
        let guides = self
            .canvas
            .as_ref()
            .and_then(|canvas| canvas.snap.as_ref())
            .map(|snap| guides_for(rect, &snap.others))
            .unwrap_or_default();
        self.set_guides(guides);
    }

    fn set_guides(&mut self, guides: Vec<Guide>) {
        if let Some(canvas) = &mut self.canvas {
            canvas.guides = guides;
        }
    }

    /// `Ctrl+'` shows or hides the dot grid on every note space.
    pub(super) fn toggle_grid(&mut self, cx: &mut gpui::Context<Self>) {
        if self.canvas.is_none() {
            return;
        }
        let on = !draw_prefs::dots(cx);
        draw_prefs::set_dots(on, cx);
        cx.notify();
    }

    /// Turns snapping to the grid on or off on every note space.
    pub(super) fn toggle_snap(&mut self, cx: &mut gpui::Context<Self>) {
        if self.canvas.is_none() {
            return;
        }
        let on = !draw_prefs::snap(cx);
        draw_prefs::set_snap(on, cx);
        cx.notify();
    }

    /// Forgets what a drag snapped against, as it ends.
    pub(super) fn end_snap(&mut self) {
        if let Some(canvas) = &mut self.canvas {
            canvas.snap = None;
            canvas.guides.clear();
        }
    }

    /// The guides to paint, while a drag lines things up.
    pub(super) fn guides(&self) -> &[Guide] {
        self.canvas.as_ref().map_or(&[], |canvas| &canvas.guides)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OTHER: Edges = [100., 100., 200., 160.];

    #[test]
    fn a_moved_edge_near_another_snaps_to_it_and_shows_a_guide() {
        // The moving box's left edge comes 3 units from the other's.
        let snapped = snap_move([103., 300., 153., 340.], &[OTHER], 6., None);
        assert_eq!(snapped.by, [-3., 0.]);
        let guide = snapped
            .guides
            .iter()
            .find(|g| g.down && g.at == 100.)
            .unwrap();
        // The guide runs from the top of the higher box to the bottom of the
        // lower one.
        assert_eq!((guide.from, guide.to), (100., 340.));
    }

    #[test]
    fn centres_snap_to_centres() {
        // A box whose middle is 2 units below the other's middle.
        let snapped = snap_move([400., 122., 460., 142.], &[OTHER], 6., None);
        assert_eq!(snapped.by, [0., -2.]);
        assert!(snapped.guides.iter().any(|g| !g.down && g.at == 130.));
    }

    #[test]
    fn far_from_everything_nothing_snaps_without_the_grid() {
        let snapped = snap_move([400., 400., 450., 450.], &[OTHER], 6., None);
        assert_eq!(snapped, Snapped::default());
    }

    #[test]
    fn with_the_grid_the_corner_snaps_to_a_dot() {
        let snapped = snap_move([407., 395., 457., 445.], &[OTHER], 6., Some(GRID));
        assert_eq!(snapped.by, [-7., 5.]);
        assert!(snapped.guides.is_empty(), "the grid shows no guide");
    }

    #[test]
    fn a_resize_snaps_only_the_edges_it_moves() {
        let at = snap_point([197., 303.], [true, false], &[OTHER], 6., None);
        assert_eq!(at, [200., 303.]);
        let at = snap_point([197., 303.], [true, true], &[OTHER], 6., Some(GRID));
        assert_eq!(at, [200., 300.]);
    }
}
