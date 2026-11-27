//! Lines as the editor draws them, so the layout can check its own work
//! and pick the sides that cross the least.
//!
//! The editor spreads the ends that share one side of a box along it, draws
//! a curve between the two ends, and sets the label at the curve's middle.
//! Its check then reports a line through a box, a line under another line's
//! label, a label on a box or on another label, two lines on top of each
//! other, and two lines that cross. `Scene` draws the same lines and counts
//! the same faults, a little more strictly, and `refine` changes the sides
//! of the lines at fault while that helps.
//!
//! The drawing is copied from `crates/flumen/src/editor/connect.rs`
//! (`place_ends`, `Curve`, `halfway`) and the faults from
//! `crates/flumen/src/editor/canvas_check.rs`, since flumen-model can't depend
//! on the editor; if either changes, this should follow.

use super::{Rect, Side, curve, segment_hits};

/// How far out from its side the tip of an arrowhead sits.
const HEAD_GAP: f32 = 2.;
/// The furthest apart two line ends on one side sit.
const SPREAD_GAP: f32 = 48.;
/// How far inside a box or a label a line must reach to hide under it.
const GRAZE: f32 = 2.;
/// How close a line may pass before it reads as touching: the editor's 6,
/// and one more for rounding.
const NEAR: f32 = 7.;
/// Two lines this close side by side read as one, when they run so for
/// `ALONG` or more.
const SIDE_BY_SIDE: f32 = 3.;
const ALONG: f32 = 30.;
/// The sine of the steepest turn between two pieces that still run side by
/// side.
const PARALLEL: f32 = 0.17;
/// How far from an end two lines share they may cross or run together.
const FAN: f32 = 40.;

/// The most lines a drawing may have for its sides to be refined; more
/// keep the sides they were given, so a huge input stays quick.
pub(super) const MAX_LINES: usize = 200;
/// The most pairs of lines compared piece by piece while refining one
/// drawing.
const MAX_WORK: usize = 30_000;
/// The most times every line at fault is tried again.
const PASSES: usize = 4;
/// The most line ends on the sides a line would use for it to be tried
/// there: a side that crowded has no room to spread them, and every try
/// draws all of them again.
const MAX_SHARED: usize = 48;

/// One line to draw, from box `a` to box `b`.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Wire {
    pub a: usize,
    pub b: usize,
    pub out: Side,
    pub back: Side,
    /// The size of its label, when it has one.
    pub label: Option<[f32; 2]>,
    /// The sides the layout would give it with nothing in the way.
    pub preferred: (Side, Side),
    /// Whether each side is the caller's own, which stays.
    pub kept: (bool, bool),
    /// Whether it runs back against the flow.
    pub back_line: bool,
}

/// What is wrong with a drawing: what the editor's check reports as a
/// fault, and what it calls minor, which is near misses and pairs of lines
/// that cross.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub(super) struct Faults {
    pub major: u32,
    pub near: u32,
    pub cross: u32,
}

impl Faults {
    /// Worst first: faults, then minor ones of either kind, then crossings,
    /// which show more than a near miss.
    pub fn rank(&self) -> [u32; 3] {
        [self.major, self.near + self.cross, self.cross]
    }

    fn add(&mut self, other: Faults) {
        self.major += other.major;
        self.near += other.near;
        self.cross += other.cross;
    }

    fn none(&self) -> bool {
        *self == Faults::default()
    }
}

#[derive(Clone, PartialEq, Debug, Default)]
struct Drawn {
    ends: [[f32; 2]; 2],
    points: Vec<[f32; 2]>,
    /// The box around its points.
    span: Rect,
    label: Option<Rect>,
    length: f32,
}

fn side_index(side: Side) -> usize {
    match side {
        Side::Top => 0,
        Side::Right => 1,
        Side::Bottom => 2,
        Side::Left => 3,
    }
}

fn span_of(points: &[[f32; 2]]) -> Rect {
    let mut lo = [f32::INFINITY; 2];
    let mut hi = [f32::NEG_INFINITY; 2];
    for p in points {
        for k in 0..2 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    Rect::new(lo[0], lo[1], hi[0] - lo[0], hi[1] - lo[1])
}

fn length_of(points: &[[f32; 2]]) -> f32 {
    points
        .windows(2)
        .map(|p| (p[1][0] - p[0][0]).hypot(p[1][1] - p[0][1]))
        .sum()
}

/// The middle of a line along its length, where its label sits.
fn halfway(points: &[[f32; 2]], total: f32) -> [f32; 2] {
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
    points.first().copied().unwrap_or([0., 0.])
}

/// Every line of a drawing as the editor draws it.
pub(super) struct Scene<'a> {
    rects: &'a [Rect],
    pub wires: Vec<Wire>,
    /// The line ends on each side of each box, by box and side: the line,
    /// and which of its ends.
    seats: Vec<Vec<(usize, usize)>>,
    drawn: Vec<Drawn>,
    /// How many pairs of lines have been compared piece by piece.
    pub work: usize,
}

impl<'a> Scene<'a> {
    pub fn new(rects: &'a [Rect], wires: Vec<Wire>) -> Scene<'a> {
        let mut scene = Scene {
            rects,
            seats: vec![Vec::new(); rects.len() * 4],
            drawn: vec![Drawn::default(); wires.len()],
            wires,
            work: 0,
        };
        for w in 0..scene.wires.len() {
            for which in 0..2 {
                let seat = scene.seat(w, which);
                scene.seats[seat].push((w, which));
            }
        }
        for w in 0..scene.wires.len() {
            let wire = scene.wires[w];
            scene.drawn[w].ends = [
                scene.rects[wire.a].side_point(wire.out),
                scene.end_at(wire.b, wire.back, 0., true),
            ];
        }
        for seat in 0..scene.seats.len() {
            scene.spread(seat);
        }
        for w in 0..scene.wires.len() {
            scene.draw(w);
        }
        scene
    }

    fn seat(&self, w: usize, which: usize) -> usize {
        let wire = &self.wires[w];
        match which {
            0 => wire.a * 4 + side_index(wire.out),
            _ => wire.b * 4 + side_index(wire.back),
        }
    }

    /// Where an end sits on `side` of box `at`, `along` from its middle.
    /// The far end of a line has an arrowhead, whose tip stops short.
    fn end_at(&self, at: usize, side: Side, along: f32, arrow: bool) -> [f32; 2] {
        let r = &self.rects[at];
        let [x, y] = r.side_point(side);
        // Kept on the side; `max` then `min` so no odd number can panic.
        let [x, y] = match side {
            Side::Top | Side::Bottom => [(x + along).max(r.x).min(r.right()), y],
            Side::Left | Side::Right => [x, (y + along).max(r.y).min(r.bottom())],
        };
        match arrow {
            true => {
                let [dx, dy] = side.outward();
                [x + dx * HEAD_GAP, y + dy * HEAD_GAP]
            }
            false => [x, y],
        }
    }

    /// Sets the ends on one side of one box: spread along it, in the order
    /// of where their other ends are. Gives the lines whose end moved.
    fn spread(&mut self, seat: usize) -> Vec<usize> {
        let held = &self.seats[seat];
        let (at, side) = (seat / 4, Side::ALL[seat % 4]);
        let upright = matches!(side, Side::Left | Side::Right);
        let mut ranked: Vec<(f32, usize, usize)> = held
            .iter()
            .map(|&(w, which)| {
                let wire = &self.wires[w];
                // Where the other end's side is, before any spreading.
                let other = match which {
                    0 => self.rects[wire.b].side_point(wire.back),
                    _ => self.rects[wire.a].side_point(wire.out),
                };
                (other[upright as usize], w, which)
            })
            .collect();
        ranked.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
        let count = ranked.len() as f32;
        let r = &self.rects[at];
        let length = if upright { r.h } else { r.w };
        let gap = match ranked.len() > 1 {
            true => (length / (count + 1.)).min(SPREAD_GAP),
            false => 0.,
        };
        let mut moved = Vec::new();
        for (rank, &(_, w, which)) in ranked.iter().enumerate() {
            let along = (rank as f32 - (count - 1.) / 2.) * gap;
            let end = self.end_at(at, side, along, which == 1);
            if self.drawn[w].ends[which] != end {
                self.drawn[w].ends[which] = end;
                moved.push(w);
            }
        }
        moved
    }

    fn draw(&mut self, w: usize) {
        let wire = self.wires[w];
        let [from, to] = self.drawn[w].ends;
        let points = curve(from, wire.out, to, wire.back);
        let length = length_of(&points);
        let label = wire.label.map(|[lw, lh]| {
            let [x, y] = halfway(&points, length);
            Rect::new(x - lw / 2., y - lh / 2., lw, lh)
        });
        self.drawn[w] = Drawn {
            ends: [from, to],
            span: span_of(&points),
            points,
            label,
            length,
        };
    }

    /// The sides every line has now.
    pub fn sides(&self) -> Vec<(Side, Side)> {
        self.wires.iter().map(|w| (w.out, w.back)).collect()
    }

    /// Gives line `w` other sides, and draws again every line whose end
    /// that moves. Gives those lines.
    fn set_sides(&mut self, w: usize, (out, back): (Side, Side)) -> Vec<usize> {
        let before = [self.seat(w, 0), self.seat(w, 1)];
        for (which, seat) in before.into_iter().enumerate() {
            self.seats[seat].retain(|&held| held != (w, which));
        }
        self.wires[w].out = out;
        self.wires[w].back = back;
        let after = [self.seat(w, 0), self.seat(w, 1)];
        for (which, seat) in after.into_iter().enumerate() {
            self.seats[seat].push((w, which));
            self.seats[seat].sort_unstable();
        }
        // Its own ends first, in case it sits alone on a side.
        let wire = self.wires[w];
        self.drawn[w].ends = [
            self.rects[wire.a].side_point(out),
            self.end_at(wire.b, back, 0., true),
        ];
        let mut moved = vec![w];
        for seat in before.into_iter().chain(after) {
            moved.extend(self.spread(seat));
        }
        moved.sort_unstable();
        moved.dedup();
        for &m in &moved {
            self.draw(m);
        }
        moved
    }

    /// The lines with an end on any side line `w` has an end on, or would
    /// have with `sides`: the ones a change of sides can move.
    fn touched(&self, w: usize, (out, back): (Side, Side)) -> Vec<usize> {
        let wire = &self.wires[w];
        let seats = [
            self.seat(w, 0),
            self.seat(w, 1),
            wire.a * 4 + side_index(out),
            wire.b * 4 + side_index(back),
        ];
        let mut all: Vec<usize> = seats
            .iter()
            .flat_map(|&seat| self.seats[seat].iter().map(|held| held.0))
            .collect();
        all.push(w);
        all.sort_unstable();
        all.dedup();
        all
    }

    /// What is wrong with line `w` on its own: it runs through or close by
    /// a box, or its label sits on one.
    fn alone(&self, w: usize) -> Faults {
        let (wire, drawn) = (&self.wires[w], &self.drawn[w]);
        let mut faults = Faults::default();
        let hits = |r: &Rect| {
            r.near(&drawn.span, 0.) && drawn.points.windows(2).any(|p| segment_hits(p[0], p[1], r))
        };
        let reach = drawn.span.grow(NEAR);
        for (i, r) in self.rects.iter().enumerate() {
            if !r.near(&reach, 0.) {
                continue;
            }
            if i == wire.a || i == wire.b {
                // Back through a box it starts or ends on.
                if wire.a != wire.b && hits(&r.grow(-GRAZE)) {
                    faults.major += 1;
                }
            } else if hits(&r.grow(-GRAZE)) {
                faults.major += 1;
            } else if hits(&r.grow(NEAR)) {
                faults.near += 1;
            }
        }
        if let Some(label) = &drawn.label {
            let reach = label.grow(NEAR);
            for r in self.rects.iter().filter(|r| r.near(&reach, 0.)) {
                if meet(label, r, 1.) {
                    faults.major += 1;
                } else if meet(&reach, r, 1.) {
                    faults.near += 1;
                }
            }
        }
        faults
    }

    /// What is wrong between lines `i` and `j`: one runs under or close by
    /// the other's label, their labels meet, they run on top of each other,
    /// or they cross.
    fn pair(&mut self, i: usize, j: usize) -> Faults {
        let (a, b) = (&self.drawn[i], &self.drawn[j]);
        let mut faults = Faults::default();
        let reach = |d: &Drawn| match &d.label {
            Some(label) => d.span.union(label).grow(NEAR),
            None => d.span.grow(NEAR),
        };
        if !reach(a).near(&reach(b), 0.) {
            return faults;
        }
        self.work += 1;
        for (line, other) in [(a, b), (b, a)] {
            let Some(label) = &other.label else { continue };
            let enters = |r: &Rect| {
                r.near(&line.span, 0.)
                    && line.points.windows(2).any(|p| segment_hits(p[0], p[1], r))
            };
            if enters(&label.grow(-GRAZE)) {
                faults.major += 1;
            } else if enters(&label.grow(NEAR)) {
                faults.near += 1;
            }
        }
        if let (Some(la), Some(lb)) = (&a.label, &b.label) {
            if meet(la, lb, 1.) {
                faults.major += 1;
            } else if meet(&la.grow(NEAR / 2.), &lb.grow(NEAR / 2.), 1.) {
                faults.near += 1;
            }
        }
        if a.span.grow(SIDE_BY_SIDE).near(&b.span, 0.) {
            // Only the pieces of each that reach the other's box can meet.
            let close = |line: &Drawn, other: &Drawn| -> Vec<[[f32; 2]; 2]> {
                let reach = other.span.grow(SIDE_BY_SIDE);
                line.points
                    .windows(2)
                    .filter(|p| piece_box(p[0], p[1]).near(&reach, 0.))
                    .map(|p| [p[0], p[1]])
                    .collect()
            };
            let (pa, pb) = (close(a, b), close(b, a));
            let shared = shared_ends(&a.points, &b.points);
            if side_by_side(&pa, &pb, &shared) >= ALONG {
                faults.major += 1;
            } else if crosses(&pa, &pb, &shared) {
                faults.cross += 1;
            }
        }
        faults
    }

    /// Everything wrong that involves any of `lines`, each pair counted
    /// once.
    fn faults_of(&mut self, lines: &[usize]) -> Faults {
        let mut faults = Faults::default();
        let mut inside = vec![false; self.wires.len()];
        for &i in lines {
            inside[i] = true;
        }
        for &i in lines {
            faults.add(self.alone(i));
            let others: Vec<usize> = (0..self.wires.len())
                .filter(|&j| j != i && !(inside[j] && j < i))
                .collect();
            for j in others {
                let found = self.pair(i, j);
                faults.add(found);
            }
        }
        faults
    }

    /// Everything wrong with the drawing.
    pub fn faults(&mut self) -> Faults {
        let all: Vec<usize> = (0..self.wires.len()).collect();
        self.faults_of(&all)
    }

    /// Whether line `w` is part of anything wrong.
    fn at_fault(&mut self, w: usize) -> bool {
        if !self.alone(w).none() {
            return true;
        }
        (0..self.wires.len()).any(|j| j != w && !self.pair(w, j).none())
    }

    /// The lines whose label something is wrong with: another line runs
    /// under or close by it, or it sits on a box or on another label.
    pub fn crowded_labels(&self) -> Vec<usize> {
        let mut crowded = vec![false; self.wires.len()];
        for (i, crowded) in crowded.iter_mut().enumerate() {
            let Some(label) = self.drawn[i].label else {
                continue;
            };
            let reach = label.grow(NEAR);
            if self
                .rects
                .iter()
                .any(|r| r.near(&reach, 0.) && meet(&reach, r, 1.))
            {
                *crowded = true;
            }
            for j in 0..self.wires.len() {
                if j == i || !self.drawn[j].span.near(&reach, 0.) {
                    continue;
                }
                let other = &self.drawn[j];
                let under = other
                    .points
                    .windows(2)
                    .any(|p| segment_hits(p[0], p[1], &reach));
                let meets = other
                    .label
                    .is_some_and(|theirs| meet(&reach, &theirs.grow(NEAR / 2.), 1.));
                if under || meets {
                    *crowded = true;
                }
            }
        }
        (0..self.wires.len()).filter(|&i| crowded[i]).collect()
    }

    /// Where line `w`'s label sits, when it has one.
    pub fn label_centre(&self, w: usize) -> Option<[f32; 2]> {
        self.drawn[w].label.map(|label| label.centre())
    }

    /// Changes the sides of the lines at fault, one at a time, while that
    /// leaves less wrong: fewer faults first, then fewer near misses and
    /// crossings. Lines that run back against the flow are tried
    /// first, so they are the ones that move out of the way. A line with
    /// nothing wrong keeps its sides, and so does a side the caller gave.
    /// Last, a line that was moved goes back to the sides the layout would
    /// give it, or to sides nearer those, where that leaves no more wrong:
    /// what it moved for may have been cleared by a later move.
    pub fn refine(&mut self) {
        if self.wires.len() > MAX_LINES {
            return;
        }
        let mut order: Vec<usize> = (0..self.wires.len()).collect();
        order.sort_by_key(|&w| (!self.wires[w].back_line, w));
        for _ in 0..PASSES {
            let mut changed = false;
            for &w in &order {
                if self.work > MAX_WORK {
                    return;
                }
                let wire = self.wires[w];
                if wire.a == wire.b || (wire.kept.0 && wire.kept.1) || !self.at_fault(w) {
                    continue;
                }
                changed |= self.improve(w, false);
            }
            if !changed {
                break;
            }
        }
        for _ in 0..PASSES {
            let mut changed = false;
            for &w in &order {
                if self.work > MAX_WORK {
                    return;
                }
                let wire = self.wires[w];
                if wire.a == wire.b || (wire.out, wire.back) == wire.preferred {
                    continue;
                }
                changed |= self.improve(w, true);
            }
            if !changed {
                break;
            }
        }
    }

    /// Tries every pair of sides for line `w` and keeps the one that leaves
    /// the least wrong. With `tidy`, sides nearer the ones the layout would
    /// give are worth taking for no less wrong, too. Gives whether it
    /// changed.
    fn improve(&mut self, w: usize, tidy: bool) -> bool {
        let wire = self.wires[w];
        let now = (wire.out, wire.back);
        let direct = {
            let (a, b) = (self.rects[wire.a].centre(), self.rects[wire.b].centre());
            (b[0] - a[0]).hypot(b[1] - a[1])
        };
        // What each try changes, against the drawing as it is: faults, near
        // misses, and crossings more (or fewer), then how far it leaves the
        // sides the layout would give, then its length.
        type Score = ([i64; 3], u8, f32);
        // 0 on the sides the layout would give, 1 on others, and 2 when a
        // line with the flow would start out of the side lines come in by,
        // or end in the side they leave by: it reads as going backward.
        let away = |sides: (Side, Side)| match sides == wire.preferred {
            true => 0,
            false if wire.back_line => 1,
            false => 1 + (sides.0 == wire.preferred.1 || sides.1 == wire.preferred.0) as u8,
        };
        let better = |a: &Score, b: &Score| {
            a.0.cmp(&b.0)
                .then(a.1.cmp(&b.1))
                .then(a.2.total_cmp(&b.2))
                .is_lt()
        };
        let own_length = self.drawn[w].length;
        let mut best: ((Side, Side), Score) = (now, ([0; 3], away(now), own_length));
        for out in Side::ALL {
            for back in Side::ALL {
                let sides = (out, back);
                if sides == now || (wire.kept.0 && out != now.0) || (wire.kept.1 && back != now.1) {
                    continue;
                }
                if self.work > MAX_WORK {
                    break;
                }
                let touched = self.touched(w, sides);
                if touched.len() > MAX_SHARED {
                    continue;
                }
                let before = self.faults_of(&touched);
                self.set_sides(w, sides);
                let after = self.faults_of(&touched);
                let length = self.drawn[w].length;
                self.set_sides(w, now);
                let (after, before) = (after.rank(), before.rank());
                let change = [0, 1, 2].map(|k| after[k] as i64 - before[k] as i64);
                // A long way round is only worth it to clear a fault.
                if length > direct * 2.5 + 400. && change[0] >= 0 {
                    continue;
                }
                let score = (change, away(sides), length);
                // Only for less wrong, or back to the sides the layout
                // would give (or nearer them) when that costs nothing.
                let nearer = sides == wire.preferred || (tidy && score.1 < best.1.1);
                let worth = score.0 < [0; 3] || (score.0 == [0; 3] && nearer);
                if worth && better(&score, &best.1) {
                    best = (sides, score);
                }
            }
        }
        if best.0 == now {
            return false;
        }
        self.set_sides(w, best.0);
        true
    }
}

/// Whether two rectangles overlap by more than `by` each way.
fn meet(a: &Rect, b: &Rect, by: f32) -> bool {
    a.right().min(b.right()) - a.x.max(b.x) > by && a.bottom().min(b.bottom()) - a.y.max(b.y) > by
}

/// The ends two lines share, as lines that leave one point do.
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

/// The box around one piece of a line.
fn piece_box(p: [f32; 2], q: [f32; 2]) -> Rect {
    Rect::new(
        p[0].min(q[0]),
        p[1].min(q[1]),
        (p[0] - q[0]).abs(),
        (p[1] - q[1]).abs(),
    )
}

/// How far two lines, as their pieces, run side by side: parallel, and
/// `SIDE_BY_SIDE` apart or closer. `shared` is the ends the two share.
fn side_by_side(a: &[[[f32; 2]; 2]], b: &[[[f32; 2]; 2]], shared: &[[f32; 2]]) -> f32 {
    let mut along = 0.;
    for pair in a {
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
        let across = |r: [f32; 2]| ((r[0] - p[0]) * u[1] - (r[1] - p[1]) * u[0]).abs();
        let on = |r: [f32; 2]| (r[0] - p[0]) * u[0] + (r[1] - p[1]) * u[1];
        for other in b {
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

/// Whether two lines, as their pieces, cross further than `FAN` from an
/// end they share.
fn crosses(a: &[[[f32; 2]; 2]], b: &[[[f32; 2]; 2]], shared: &[[f32; 2]]) -> bool {
    let cross = |u: [f32; 2], v: [f32; 2]| u[0] * v[1] - u[1] * v[0];
    for pair in a {
        let (p, q) = (pair[0], pair[1]);
        let d = [q[0] - p[0], q[1] - p[1]];
        for other in b {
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
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
impl Scene<'_> {
    /// The points line `w` runs through.
    pub fn points(&self, w: usize) -> &[[f32; 2]] {
        &self.drawn[w].points
    }

    /// Where line `w`'s label shows.
    pub fn label_rect(&self, w: usize) -> Option<Rect> {
        self.drawn[w].label
    }
}
