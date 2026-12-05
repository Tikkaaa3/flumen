//! Automatic layout for a note space: boxes placed in layers along a
//! direction, from their measured sizes, so an agent gives no x or y.
//!
//! The work is a layered (Sugiyama) layout, in `layered`: cycles broken,
//! layers assigned, crossings cut by sweeps and swaps, then coordinates that
//! keep lines short and straight. This file does what sits around it: boxes
//! placed beside another (`below`, `rightOf`, ...) move with that box as one
//! unit, pinned boxes stay where they are and the rest goes around them,
//! separate parts of the diagram sit side by side, and each line gets the
//! sides it should leave and enter by.
//!
//! The sides are checked against the drawing: `routes` draws every line as
//! the editor will (ends spread along a shared side, a curve, the label at
//! its middle) and counts what the editor's check would report. A line at
//! fault takes the sides that leave the least wrong, lines running back
//! against the flow first, and the layers where a label has no room are
//! moved apart and the drawing laid out again, keeping the best.
//!
//! The editor draws a line over several layers as one curve, so where it
//! passes a layer follows from where its two boxes are. When the drawing
//! as first ordered has anything wrong, it is laid out a second way, with
//! each layer ordered again from where those lines really pass (`layered`,
//! seating), and the better of the two is kept.
//!
//! Everything is pure and deterministic: the same request gives the same
//! result, bit for bit.

mod layered;
mod routes;
#[cfg(test)]
mod tests;

use std::collections::HashMap;

pub use crate::connection::BoxSide as Side;

/// The gap between two boxes side by side in one layer.
pub const GAP_ACROSS: f32 = 100.;
/// The gap between one layer and the next.
pub const GAP_LAYERS: f32 = 180.;
/// The gap a box placed beside another keeps from it when none is given.
pub const RELATIVE_GAP: f32 = 60.;
/// The most lines a request may have for its lines to be checked against
/// each other and the labels; with more they only keep clear of boxes.
pub const CHECKED_LINES: usize = routes::MAX_LINES;

/// The way the lines run: from the first layer toward the last.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum Direction {
    #[default]
    Down,
    Right,
    Up,
    Left,
}

/// Where a box sits beside its anchor, on the page (not along the
/// direction): `Below` is always further down.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Beside {
    Below,
    RightOf,
    Above,
    LeftOf,
}

/// A box placed beside another box: centred on it across, `gap` away
/// (`RELATIVE_GAP` when `None`). Boxes placed on the same side of one anchor
/// stack outward.
#[derive(Clone, PartialEq, Debug)]
pub struct Relative {
    pub beside: Beside,
    pub of: String,
    pub gap: Option<f32>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct LayoutNode {
    pub key: String,
    pub width: f32,
    pub height: f32,
    /// Its top-left corner, kept as it is.
    pub pinned: Option<(f32, f32)>,
    /// Placed beside another box instead of on its own. Ignored on a pinned
    /// box, and when the anchor is missing or the anchors run in a circle.
    pub relative: Option<Relative>,
}

impl LayoutNode {
    pub fn new(key: impl Into<String>, width: f32, height: f32) -> LayoutNode {
        LayoutNode {
            key: key.into(),
            width,
            height,
            pinned: None,
            relative: None,
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct LayoutEdge {
    pub from: String,
    pub to: String,
    /// How wide and tall its label shows, when it has one. The label sits
    /// at the middle of the line, so the layout leaves it room and keeps
    /// other lines off it.
    pub label: Option<(f32, f32)>,
    /// A side the caller chose, which the layout keeps and works around.
    pub from_side: Option<Side>,
    pub to_side: Option<Side>,
}

impl LayoutEdge {
    pub fn new(from: impl Into<String>, to: impl Into<String>) -> LayoutEdge {
        LayoutEdge {
            from: from.into(),
            to: to.into(),
            label: None,
            from_side: None,
            to_side: None,
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct LayoutRequest {
    pub nodes: Vec<LayoutNode>,
    pub edges: Vec<LayoutEdge>,
    pub direction: Direction,
    /// The gap across, between boxes in one layer.
    pub gap_x: f32,
    /// The gap along the direction, between layers.
    pub gap_y: f32,
    /// Rectangles, `[x, y, width, height]`, that the boxes laid out keep
    /// clear of as they do of pinned boxes, but that no line reaches and
    /// that aren't checked or given back: what lies far from a local edit
    /// on a big note space, so that edit costs the same at any size.
    pub obstacles: Vec<[f32; 4]>,
}

impl LayoutRequest {
    /// A request with the default gaps.
    pub fn new(nodes: Vec<LayoutNode>, edges: Vec<LayoutEdge>, direction: Direction) -> Self {
        LayoutRequest {
            nodes,
            edges,
            direction,
            gap_x: GAP_ACROSS,
            gap_y: GAP_LAYERS,
            obstacles: Vec::new(),
        }
    }
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct LayoutResult {
    /// Each node's top-left corner, one per node in the order given. With no
    /// pinned node the drawing starts at (0, 0); with pinned nodes it is in
    /// their coordinates.
    pub positions: Vec<(String, f32, f32)>,
    /// For each edge whose two ends exist, by its index in the request: the
    /// side it leaves its `from` box by and the side it enters `to` by.
    pub sides: Vec<(usize, Side, Side)>,
}

/// Lays out `req`. Never panics: sizes that aren't usable numbers become 1,
/// gaps that aren't the defaults, pins that aren't finite are dropped, edges
/// to keys that don't exist are left out, and a repeated key is a box of its
/// own that edges don't reach (they reach the first). A label of no usable
/// size counts as none.
///
/// With up to 200 lines and 300 boxes, every line is drawn as the editor
/// draws it and checked against the boxes, the other lines, and the labels,
/// and its sides and the gaps between layers are chosen to leave the least
/// wrong. A bigger drawing only keeps its lines clear of boxes.
pub fn lay_out(req: &LayoutRequest) -> LayoutResult {
    Layout::new(req).run()
}

/// A rectangle by its top-left corner and size.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub(crate) struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn new(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect { x, y, w, h }
    }
    pub fn right(&self) -> f32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }
    pub fn centre(&self) -> [f32; 2] {
        [self.x + self.w / 2., self.y + self.h / 2.]
    }
    pub fn shift(&self, [dx, dy]: [f32; 2]) -> Rect {
        Rect::new(self.x + dx, self.y + dy, self.w, self.h)
    }
    /// Whether the two come closer than `margin` (touching at `margin` is
    /// fine).
    pub fn near(&self, other: &Rect, margin: f32) -> bool {
        self.x < other.right() + margin
            && other.x < self.right() + margin
            && self.y < other.bottom() + margin
            && other.y < self.bottom() + margin
    }
    /// `near` with a margin of its own on each axis.
    pub fn near_by(&self, other: &Rect, [mx, my]: [f32; 2]) -> bool {
        self.x < other.right() + mx
            && other.x < self.right() + mx
            && self.y < other.bottom() + my
            && other.y < self.bottom() + my
    }
    pub fn grow(&self, by: f32) -> Rect {
        Rect::new(
            self.x - by,
            self.y - by,
            (self.w + 2. * by).max(0.),
            (self.h + 2. * by).max(0.),
        )
    }
    pub fn union(&self, other: &Rect) -> Rect {
        let (x, y) = (self.x.min(other.x), self.y.min(other.y));
        Rect::new(
            x,
            y,
            self.right().max(other.right()) - x,
            self.bottom().max(other.bottom()) - y,
        )
    }
    /// The middle of one side.
    pub fn side_point(&self, side: Side) -> [f32; 2] {
        let [cx, cy] = self.centre();
        match side {
            Side::Top => [cx, self.y],
            Side::Right => [self.right(), cy],
            Side::Bottom => [cx, self.bottom()],
            Side::Left => [self.x, cy],
        }
    }
}

fn bounds(rects: impl IntoIterator<Item = Rect>) -> Option<Rect> {
    rects.into_iter().reduce(|a, b| a.union(&b))
}

/// The biggest size or gap taken; more is clamped to it.
const MAX_SIZE: f32 = 100_000.;
/// A pin further out than this is dropped.
const MAX_PIN: f32 = 10_000_000.;
/// The most boxes a drawing may have for its lines to be checked against
/// each other (and `routes::MAX_LINES` lines); a bigger one only keeps its
/// lines clear of boxes.
const MAX_CHECKED: usize = 300;
/// The most pairs of lines compared piece by piece over all the rounds;
/// past it the best round so far stands.
const MAX_WORK: usize = 60_000;
/// The most times a drawing is laid out again with more room between the
/// layers where a label had none.
const ROUNDS: usize = 5;
/// How much of the gap between layers each of those rounds adds.
const GROW: f32 = 0.4;

fn clean_size(raw: f32) -> f32 {
    match raw.is_finite() {
        true => raw.clamp(1., MAX_SIZE),
        false => 1.,
    }
}

fn clean_gap(raw: f32, default: f32) -> f32 {
    match raw.is_finite() && raw >= 0. {
        true => raw.min(MAX_SIZE),
        false => default,
    }
}

impl Direction {
    /// The way the layers run on the page.
    fn flow(self) -> [f32; 2] {
        match self {
            Direction::Down => [0., 1.],
            Direction::Up => [0., -1.],
            Direction::Right => [1., 0.],
            Direction::Left => [-1., 0.],
        }
    }

    /// The way across the layers on the page, which the order within a
    /// layer runs.
    fn across(self) -> [f32; 2] {
        match self {
            Direction::Down | Direction::Up => [1., 0.],
            Direction::Right | Direction::Left => [0., 1.],
        }
    }

    /// The side a line leaves by toward the next layer, and the side it
    /// enters the next layer by.
    fn flow_sides(self) -> (Side, Side) {
        match self {
            Direction::Down => (Side::Bottom, Side::Top),
            Direction::Up => (Side::Top, Side::Bottom),
            Direction::Right => (Side::Right, Side::Left),
            Direction::Left => (Side::Left, Side::Right),
        }
    }

    /// The sides facing further across and back across.
    fn across_sides(self) -> (Side, Side) {
        match self {
            Direction::Down | Direction::Up => (Side::Right, Side::Left),
            Direction::Right | Direction::Left => (Side::Bottom, Side::Top),
        }
    }

    /// A rectangle from the layout's own frame (layers down, order to the
    /// right) to the page.
    fn to_page(self, r: Rect) -> Rect {
        match self {
            Direction::Down => r,
            Direction::Up => Rect::new(r.x, -r.y - r.h, r.w, r.h),
            Direction::Right => Rect::new(r.y, r.x, r.h, r.w),
            Direction::Left => Rect::new(-r.y - r.h, r.x, r.h, r.w),
        }
    }

    /// A size on the page as (across, along) in the layout's frame.
    fn to_frame(self, [w, h]: [f32; 2]) -> [f32; 2] {
        match self {
            Direction::Down | Direction::Up => [w, h],
            Direction::Right | Direction::Left => [h, w],
        }
    }
}

fn dot(a: [f32; 2], b: [f32; 2]) -> f32 {
    a[0] * b[0] + a[1] * b[1]
}

/// One round of laying out: what is wrong with it, where each box is, and
/// each line's sides.
type Round = (routes::Faults, Vec<Rect>, Vec<(usize, Side, Side)>);

/// What every round of laying out starts from.
struct Plan {
    /// The units that aren't pinned.
    free: Vec<usize>,
    /// Each edge between two free units, by their places in `free`.
    unit_edges: Vec<Option<(usize, usize)>>,
    /// The parts no edge joins, each as places in `free`.
    comps: Vec<Vec<usize>>,
    /// The part each free unit is in.
    comp_of: Vec<usize>,
    comp_lines: Vec<Vec<layered::Line>>,
    comp_items: Vec<Vec<layered::Item>>,
    has_fixed: bool,
    /// Whether the drawing is small enough to check line against line.
    checked: bool,
}

/// One way of laying the drawing out, checked.
struct Attempt {
    faults: routes::Faults,
    rects: Vec<Rect>,
    sides: Vec<(usize, Side, Side)>,
    /// For each label with no room: its part, and the gap between two
    /// layers it sits in (the gap after layer `gap - 1`).
    crowded: Vec<(usize, usize)>,
    /// How many pairs of lines were compared piece by piece.
    work: usize,
}

/// One box, or a box with the boxes placed beside it, which move as one.
struct Unit {
    /// Its nodes, the anchor first, with their places relative to the
    /// unit's top-left corner.
    members: Vec<(usize, [f32; 2])>,
    size: [f32; 2],
    /// Where its top-left corner is on the page, once known.
    at: Option<[f32; 2]>,
}

struct Layout<'a> {
    req: &'a LayoutRequest,
    gap_x: f32,
    gap_y: f32,
    sizes: Vec<[f32; 2]>,
    /// Each edge's two node indices, when both exist.
    edges: Vec<Option<(usize, usize)>>,
    /// The unit each node is in.
    unit_of: Vec<usize>,
    units: Vec<Unit>,
    /// Where each box of a pinned unit was placed on the page, exactly, so
    /// a box beside a pinned box isn't moved a hair by way of its unit's
    /// corner.
    fixed_at: HashMap<usize, [f32; 2]>,
    /// The request's obstacles that are usable.
    obstacles: Vec<Rect>,
}

impl<'a> Layout<'a> {
    fn new(req: &'a LayoutRequest) -> Layout<'a> {
        let gap_x = clean_gap(req.gap_x, GAP_ACROSS);
        let gap_y = clean_gap(req.gap_y, GAP_LAYERS);
        let sizes: Vec<[f32; 2]> = req
            .nodes
            .iter()
            .map(|n| [clean_size(n.width), clean_size(n.height)])
            .collect();
        let mut index: HashMap<&str, usize> = HashMap::new();
        for (i, node) in req.nodes.iter().enumerate() {
            index.entry(node.key.as_str()).or_insert(i);
        }
        let edges = req
            .edges
            .iter()
            .map(|e| Some((*index.get(e.from.as_str())?, *index.get(e.to.as_str())?)))
            .collect();
        let obstacles = req
            .obstacles
            .iter()
            .filter(|[x, y, ..]| {
                x.is_finite() && y.is_finite() && x.abs() < MAX_PIN && y.abs() < MAX_PIN
            })
            .map(|&[x, y, w, h]| Rect::new(x, y, clean_size(w), clean_size(h)))
            .collect();
        let mut layout = Layout {
            req,
            gap_x,
            gap_y,
            sizes,
            edges,
            unit_of: Vec::new(),
            units: Vec::new(),
            fixed_at: HashMap::new(),
            obstacles,
        };
        layout.make_units(&index);
        layout
    }

    fn pin(&self, i: usize) -> Option<[f32; 2]> {
        let (x, y) = self.req.nodes[i].pinned?;
        (x.is_finite() && y.is_finite() && x.abs() < MAX_PIN && y.abs() < MAX_PIN).then_some([x, y])
    }

    /// Groups each box placed beside another with its anchor, and places
    /// the members of each group around its anchor. Pinned groups are
    /// placed on the page here, kept clear of every pinned box.
    fn make_units(&mut self, index: &HashMap<&str, usize>) {
        let n = self.req.nodes.len();
        let mut anchor: Vec<Option<(usize, Beside, f32)>> = (0..n)
            .map(|i| {
                let node = &self.req.nodes[i];
                let rel = node.relative.as_ref()?;
                if self.pin(i).is_some() {
                    return None;
                }
                let of = *index.get(rel.of.as_str())?;
                let gap = rel
                    .gap
                    .map(|g| clean_gap(g, RELATIVE_GAP))
                    .unwrap_or(RELATIVE_GAP);
                (of != i).then_some((of, rel.beside, gap))
            })
            .collect();
        // Break circles: in each circle of anchors, the node first in the
        // order given is placed on its own. Each node is walked once.
        let mut state = vec![0u8; n];
        for i in 0..n {
            let mut path = Vec::new();
            let mut at = i;
            while state[at] == 0 {
                state[at] = 1;
                path.push(at);
                match anchor[at] {
                    Some((next, ..)) => at = next,
                    None => break,
                }
            }
            if state[at] == 1
                && anchor[at].is_some()
                && let Some(start) = path.iter().position(|&p| p == at)
                && let Some(&first) = path[start..].iter().min()
            {
                anchor[first] = None;
            }
            for p in path {
                state[p] = 2;
            }
        }
        // Each node's group, by the box at the end of its anchors, and how
        // many steps away it is; a node's anchor is settled before it.
        let mut roots: Vec<Option<(usize, usize)>> = vec![None; n];
        for i in 0..n {
            let mut path = Vec::new();
            let mut at = i;
            let (root, mut depth) = loop {
                if let Some(known) = roots[at] {
                    break known;
                }
                match anchor[at] {
                    Some((next, ..)) => {
                        path.push(at);
                        at = next;
                    }
                    None => {
                        roots[at] = Some((at, 0));
                        break (at, 0);
                    }
                }
            };
            for &p in path.iter().rev() {
                depth += 1;
                roots[p] = Some((root, depth));
            }
        }
        let depths: Vec<usize> = roots.iter().map(|r| r.map_or(0, |r| r.1)).collect();
        let roots: Vec<usize> = (0..n).map(|i| roots[i].map_or(i, |r| r.0)).collect();
        let mut groups: Vec<(usize, Vec<usize>)> = Vec::new();
        let mut group_of_root: HashMap<usize, usize> = HashMap::new();
        for (i, &r) in roots.iter().enumerate() {
            let g = *group_of_root.entry(r).or_insert_with(|| {
                groups.push((r, Vec::new()));
                groups.len() - 1
            });
            if i != r {
                groups[g].1.push(i);
            }
        }
        // Pinned boxes are where they are; every relative box of a pinned
        // group keeps clear of them.
        let mut fixed: Vec<Rect> = (0..n)
            .filter_map(|i| {
                let [x, y] = self.pin(i)?;
                (roots[i] == i).then(|| Rect::new(x, y, self.sizes[i][0], self.sizes[i][1]))
            })
            .chain(self.obstacles.iter().copied())
            .collect();
        self.unit_of = vec![0; n];
        for (root, mut rest) in groups {
            rest.sort_by_key(|&i| (depths[i], i));
            let origin = self.pin(root).unwrap_or([0., 0.]);
            let pinned = self.pin(root).is_some();
            let mut placed: HashMap<usize, Rect> = HashMap::new();
            let root_rect = Rect::new(
                origin[0],
                origin[1],
                self.sizes[root][0],
                self.sizes[root][1],
            );
            placed.insert(root, root_rect);
            let mut order = vec![root];
            let mut mine = vec![root_rect];
            for i in rest {
                let Some((of, beside, gap)) = anchor[i] else {
                    continue;
                };
                let a = placed[&of];
                let [w, h] = self.sizes[i];
                let [acx, acy] = a.centre();
                let mut r = match beside {
                    Beside::Below => Rect::new(acx - w / 2., a.bottom() + gap, w, h),
                    Beside::Above => Rect::new(acx - w / 2., a.y - gap - h, w, h),
                    Beside::RightOf => Rect::new(a.right() + gap, acy - h / 2., w, h),
                    Beside::LeftOf => Rect::new(a.x - gap - w, acy - h / 2., w, h),
                };
                let others: Vec<Rect> = match pinned {
                    true => mine.iter().chain(fixed.iter()).copied().collect(),
                    false => mine.clone(),
                };
                r = push_out(r, &others, beside, gap);
                placed.insert(i, r);
                order.push(i);
                mine.push(r);
            }
            let bbox = bounds(mine.iter().copied()).unwrap_or_default();
            let u = self.units.len();
            let members = order
                .iter()
                .map(|&i| {
                    self.unit_of[i] = u;
                    (i, [placed[&i].x - bbox.x, placed[&i].y - bbox.y])
                })
                .collect();
            if pinned {
                fixed.extend(mine.iter().skip(1).copied());
                for &i in &order {
                    self.fixed_at.insert(i, [placed[&i].x, placed[&i].y]);
                }
            }
            self.units.push(Unit {
                members,
                size: [bbox.w, bbox.h],
                at: pinned.then_some([bbox.x, bbox.y]),
            });
        }
    }

    fn run(mut self) -> LayoutResult {
        let dir = self.req.direction;
        let free: Vec<usize> = (0..self.units.len())
            .filter(|&u| self.units[u].at.is_none())
            .collect();
        // Edges between two free units, which the layered layout sees.
        let mut local = vec![usize::MAX; self.units.len()];
        for (k, &u) in free.iter().enumerate() {
            local[u] = k;
        }
        let unit_edges: Vec<Option<(usize, usize)>> = self
            .edges
            .iter()
            .map(|e| {
                let (a, b) = (*e)?;
                let (ua, ub) = (self.unit_of[a], self.unit_of[b]);
                (ua != ub && local[ua] != usize::MAX && local[ub] != usize::MAX)
                    .then_some((local[ua], local[ub]))
            })
            .collect();
        // Parts of the diagram that no edge joins, each laid out on its own.
        let mut parts = Parts::new(free.len());
        for &(a, b) in unit_edges.iter().flatten() {
            parts.join(a, b);
        }
        let mut comps: Vec<Vec<usize>> = Vec::new();
        let mut comp_of_root: HashMap<usize, usize> = HashMap::new();
        for k in 0..free.len() {
            let r = parts.root(k);
            let c = *comp_of_root.entry(r).or_insert_with(|| {
                comps.push(Vec::new());
                comps.len() - 1
            });
            comps[c].push(k);
        }
        let mut comp_of = vec![0; free.len()];
        let mut slot = vec![0; free.len()];
        for (c, members) in comps.iter().enumerate() {
            for (s, &k) in members.iter().enumerate() {
                comp_of[k] = c;
                slot[k] = s;
            }
        }
        let mut comp_lines: Vec<Vec<layered::Line>> = vec![Vec::new(); comps.len()];
        for (e, ends) in unit_edges.iter().enumerate() {
            let Some((a, b)) = *ends else { continue };
            comp_lines[comp_of[a]].push(layered::Line {
                from: slot[a],
                to: slot[b],
                label: self.label(e).map(|size| dir.to_frame(size)),
            });
        }
        let comp_items: Vec<Vec<layered::Item>> = comps
            .iter()
            .map(|members| {
                members
                    .iter()
                    .map(|&k| {
                        let unit = &self.units[free[k]];
                        // Lines meet a unit at its first box, the anchor.
                        let (anchor, [dx, dy]) = unit.members[0];
                        let [w, h] = self.sizes[anchor];
                        let centre = [
                            dx + w / 2. - unit.size[0] / 2.,
                            dy + h / 2. - unit.size[1] / 2.,
                        ];
                        layered::Item {
                            size: dir.to_frame(unit.size),
                            port: dot(centre, dir.across()),
                            side: dir.to_frame([w, h])[0],
                        }
                    })
                    .collect()
            })
            .collect();
        let lines = self.edges.iter().flatten().count();
        let plan = Plan {
            has_fixed: self.units.iter().any(|u| u.at.is_some()) || !self.obstacles.is_empty(),
            // A drawing small enough has its lines drawn as the editor
            // draws them and checked, its sides changed where that leaves
            // less wrong, and its layers moved apart where a label has no
            // room.
            checked: lines <= routes::MAX_LINES && self.sizes.len() <= MAX_CHECKED,
            free,
            unit_edges,
            comps,
            comp_of,
            comp_lines,
            comp_items,
        };
        let rounds = if plan.checked { ROUNDS } else { 1 };
        // More room after each layer of each part, found round by round.
        let mut extra: Vec<Vec<f32>> = vec![Vec::new(); plan.comps.len()];
        let mut best: Option<Round> = None;
        let mut work = 0;
        for round in 0..rounds {
            // First as the layers were ordered. When that leaves anything
            // wrong, again with every long line's lane set where the line
            // is drawn, and the better of the two goes on. A drawing too
            // big to check is laid out the second way alone.
            let mut tried = self.attempt(&plan, &extra, !plan.checked);
            work += tried.work;
            if plan.checked && tried.faults.rank() != [0; 3] && work <= MAX_WORK {
                let seated = self.attempt(&plan, &extra, true);
                work += seated.work;
                // Never a drawing with a place that isn't a number, which
                // nothing can be checked against.
                let whole = seated
                    .rects
                    .iter()
                    .all(|r| r.x.is_finite() && r.y.is_finite());
                if whole && seated.faults.rank() < tried.faults.rank() {
                    tried = seated;
                }
            }
            if best
                .as_ref()
                .is_none_or(|(least, ..)| tried.faults.rank() < least.rank())
            {
                best = Some((tried.faults, tried.rects, tried.sides));
            }
            if round + 1 == rounds || tried.crowded.is_empty() || work > MAX_WORK {
                break;
            }
            let mut grew = false;
            for (c, gap) in tried.crowded {
                if extra[c].len() < gap {
                    extra[c].resize(gap, 0.);
                }
                let more = &mut extra[c][gap - 1];
                // Once a round for each gap, however many labels are in it.
                let target = (round + 1) as f32 * self.gap_y * GROW;
                if *more < target {
                    *more = target;
                    grew = true;
                }
            }
            if !grew {
                break;
            }
        }
        let (_, rects, sides) = best.unwrap_or_default();
        let positions = self
            .req
            .nodes
            .iter()
            .zip(&rects)
            .map(|(node, r)| (node.key.clone(), r.x, r.y))
            .collect();
        LayoutResult { positions, sides }
    }

    /// Lays the drawing out once, with `extra` room after each layer of
    /// each part, and checks it. `seat` sets every long line's lane where
    /// the line is drawn (see `layered`).
    fn attempt(&mut self, plan: &Plan, extra: &[Vec<f32>], seat: bool) -> Attempt {
        let dir = self.req.direction;
        let Plan {
            free,
            unit_edges,
            comps,
            comp_of,
            ..
        } = plan;
        for &u in free {
            self.units[u].at = None;
        }
        // Each part in the layout's frame, then on the page.
        let mut layer_of = vec![0usize; self.units.len()];
        let laid: Vec<Vec<Rect>> = comps
            .iter()
            .enumerate()
            .map(|(c, members)| {
                let placed = layered::lay_out(
                    &plan.comp_items[c],
                    &plan.comp_lines[c],
                    self.gap_x,
                    self.gap_y,
                    &extra[c],
                    seat,
                );
                for (s, &k) in members.iter().enumerate() {
                    layer_of[free[k]] = placed.layers[s];
                }
                placed.rects
            })
            .collect();
        if plan.has_fixed {
            self.place_around_fixed(comps, free, &laid);
        } else {
            self.pack(comps, free, &laid);
        }
        let rects = self.node_rects();
        let mut wires = Vec::new();
        let mut wire_edges = Vec::new();
        for (e, ends) in self.edges.iter().enumerate() {
            let Some((a, b)) = *ends else { continue };
            let (ua, ub) = (self.unit_of[a], self.unit_of[b]);
            let (flow_out, flow_in) = dir.flow_sides();
            let mut back_line = false;
            let preferred = if a == b {
                (dir.across_sides().0, flow_in)
            } else if unit_edges[e].is_some() {
                if layer_of[ua] < layer_of[ub] {
                    (flow_out, flow_in)
                } else if layer_of[ua] > layer_of[ub] {
                    // A line turned round to break a cycle runs back
                    // along the room its placeholders kept; a pair of
                    // lines both ways spread side by side on the shared
                    // sides.
                    back_line = true;
                    (flow_in, flow_out)
                } else {
                    facing(&rects[a], &rects[b])
                }
            } else {
                natural(dir, &rects[a], &rects[b])
            };
            let edge = &self.req.edges[e];
            let (out, back) = (
                edge.from_side.unwrap_or(preferred.0),
                edge.to_side.unwrap_or(preferred.1),
            );
            wires.push(routes::Wire {
                a,
                b,
                out,
                back,
                label: self.label(e),
                preferred: (out, back),
                kept: (edge.from_side.is_some(), edge.to_side.is_some()),
                back_line,
            });
            wire_edges.push(e);
        }
        if !plan.checked {
            // Too big to check line against line: only clear of boxes.
            let sides = wires
                .iter()
                .zip(&wire_edges)
                .map(|(wire, &e)| {
                    let (out, back) = match wire.a == wire.b || wire.kept != (false, false) {
                        true => (wire.out, wire.back),
                        false => clear_sides(&rects, wire.a, wire.b, wire.preferred),
                    };
                    (e, out, back)
                })
                .collect();
            return Attempt {
                faults: routes::Faults::default(),
                rects,
                sides,
                crowded: Vec::new(),
                work: 0,
            };
        }
        let mut scene = routes::Scene::new(&rects, wires);
        // The labels with no room, before any side changes: more room
        // between their layers is the other way to clear them.
        let crowded: Vec<(usize, [f32; 2])> = scene
            .crowded_labels()
            .into_iter()
            .filter_map(|w| Some((w, scene.label_centre(w)?)))
            .collect();
        scene.refine();
        let faults = scene.faults();
        let sides = wire_edges
            .iter()
            .zip(scene.sides())
            .map(|(&e, (out, back))| (e, out, back))
            .collect();
        let work = scene.work;
        // Each part's layers along the flow, on the page.
        let flow = dir.flow();
        let mut bands: Vec<Vec<(f32, f32)>> = vec![Vec::new(); comps.len()];
        for (k, &u) in free.iter().enumerate() {
            let band = &mut bands[comp_of[k]];
            if band.len() <= layer_of[u] {
                band.resize(layer_of[u] + 1, (f32::INFINITY, f32::NEG_INFINITY));
            }
            let Some(at) = self.units[u].at else { continue };
            let size = self.units[u].size;
            let (p, q) = (dot(at, flow), dot([at[0] + size[0], at[1] + size[1]], flow));
            let slot = &mut band[layer_of[u]];
            *slot = (slot.0.min(p.min(q)), slot.1.max(p.max(q)));
        }
        // The gap between two layers each crowded label sits in.
        let crowded = crowded
            .into_iter()
            .filter_map(|(w, centre)| {
                let (a, _) = unit_edges[wire_edges[w]]?;
                let c = comp_of[a];
                let along = dot(centre, flow);
                let gap = (1..bands[c].len())
                    .find(|&l| bands[c][l - 1].1 <= along && along <= bands[c][l].0)?;
                Some((c, gap))
            })
            .collect();
        Attempt {
            faults,
            rects,
            sides,
            crowded,
            work,
        }
    }

    /// The size of edge `e`'s label, when it has one of a usable size.
    fn label(&self, e: usize) -> Option<[f32; 2]> {
        let (w, h) = self.req.edges.get(e)?.label?;
        (w.is_finite() && h.is_finite() && w > 0. && h > 0.)
            .then(|| [w.min(MAX_SIZE), h.min(MAX_SIZE)])
    }

    /// Every node's rectangle on the page, once every unit is placed.
    fn node_rects(&self) -> Vec<Rect> {
        let mut rects = vec![Rect::default(); self.sizes.len()];
        for unit in &self.units {
            let at = unit.at.unwrap_or([0., 0.]);
            for &(i, [dx, dy]) in &unit.members {
                rects[i] = Rect::new(at[0] + dx, at[1] + dy, self.sizes[i][0], self.sizes[i][1]);
            }
        }
        // A pinned box, and a box beside one, comes back exactly where it
        // was placed, not by way of its unit's corner, which rounding can
        // move by a hair.
        for (i, rect) in rects.iter_mut().enumerate() {
            if let Some([x, y]) = self.pin(i).or_else(|| self.fixed_at.get(&i).copied()) {
                rect.x = x;
                rect.y = y;
            }
        }
        rects
    }

    /// Lays the parts out in rows across the direction, wrapping so the
    /// whole stays roughly square, with the drawing's corner at (0, 0).
    fn pack(&mut self, comps: &[Vec<usize>], free: &[usize], laid: &[Vec<Rect>]) {
        let dir = self.req.direction;
        let gap = self.gap_x * 1.5;
        let boxes: Vec<Rect> = laid
            .iter()
            .map(|rects| bounds(rects.iter().copied()).unwrap_or_default())
            .collect();
        let area: f32 = boxes.iter().map(|b| (b.w + gap) * (b.h + gap)).sum();
        let widest = boxes.iter().map(|b| b.w).fold(0., f32::max);
        let limit = widest.max(area.sqrt() * 1.6);
        let (mut x, mut y, mut row) = (0f32, 0f32, 0f32);
        let mut page: Vec<(usize, Rect)> = Vec::new();
        for (c, b) in boxes.iter().enumerate() {
            if x > 0. && x + b.w > limit {
                y += row + self.gap_y;
                x = 0.;
                row = 0.;
            }
            let shift = [x - b.x, y - b.y];
            for (s, &k) in comps[c].iter().enumerate() {
                page.push((free[k], dir.to_page(laid[c][s].shift(shift))));
            }
            x += b.w + gap;
            row = row.max(b.h);
        }
        let Some(all) = bounds(page.iter().map(|(_, r)| *r)) else {
            return;
        };
        for (u, r) in page {
            self.units[u].at = Some([r.x - all.x, r.y - all.y]);
        }
    }

    /// Places each part next to the pinned boxes its lines reach (after
    /// them along the flow when lines come from them), then tries a few
    /// places near that, each moved the least way that keeps it clear of
    /// every box placed so far, and keeps the one whose lines can all run
    /// clear of other boxes, nearest the first.
    fn place_around_fixed(&mut self, comps: &[Vec<usize>], free: &[usize], laid: &[Vec<Rect>]) {
        let dir = self.req.direction;
        let (flow, across) = (dir.flow(), dir.across());
        // Half a gap from every box placed: across, and between layers.
        let margin = [
            across[0] * self.gap_x / 2. + flow[0].abs() * self.gap_y / 2.,
            across[1] * self.gap_x / 2. + flow[1].abs() * self.gap_y / 2.,
        ];
        // Every node placed so far, on the page.
        let mut known: Vec<Option<Rect>> = vec![None; self.sizes.len()];
        for unit in &self.units {
            if let Some(at) = unit.at {
                for &(i, [dx, dy]) in &unit.members {
                    let [x, y] = self
                        .fixed_at
                        .get(&i)
                        .copied()
                        .unwrap_or([at[0] + dx, at[1] + dy]);
                    known[i] = Some(Rect::new(x, y, self.sizes[i][0], self.sizes[i][1]));
                }
            }
        }
        for (c, members) in comps.iter().enumerate() {
            // The part on the page with its corner at (0, 0), by unit and by
            // node.
            let page: Vec<Rect> = laid[c].iter().map(|r| dir.to_page(*r)).collect();
            let Some(b) = bounds(page.iter().copied()) else {
                continue;
            };
            let page: Vec<Rect> = page.iter().map(|r| r.shift([-b.x, -b.y])).collect();
            let mut mine: HashMap<usize, Rect> = HashMap::new();
            for (s, &k) in members.iter().enumerate() {
                for &(i, [dx, dy]) in &self.units[free[k]].members {
                    mine.insert(
                        i,
                        Rect::new(
                            page[s].x + dx,
                            page[s].y + dy,
                            self.sizes[i][0],
                            self.sizes[i][1],
                        ),
                    );
                }
            }
            let mut after: Vec<f32> = Vec::new();
            let mut before: Vec<f32> = Vec::new();
            let mut cross: Vec<f32> = Vec::new();
            // Lines with an end in this part and the other end placed.
            let mut lines: Vec<(usize, usize)> = Vec::new();
            for &(a, b) in self.edges.iter().flatten() {
                if a == b {
                    continue;
                }
                let (pa, pb) = (mine.get(&a), mine.get(&b));
                if pa.is_some() && pb.is_some() {
                    lines.push((a, b));
                }
                let (here, there, from_there) = match (pa, pb, known[a], known[b]) {
                    (Some(here), None, _, Some(there)) => (*here, there, false),
                    (None, Some(here), Some(there), _) => (*here, there, true),
                    _ => continue,
                };
                lines.push((a, b));
                let reach =
                    (dot([here.w, here.h], flow).abs() + dot([there.w, there.h], flow).abs()) / 2.
                        + self.gap_y;
                let t = dot(there.centre(), flow) - dot(here.centre(), flow);
                match from_there {
                    true => after.push(t + reach),
                    false => before.push(t - reach),
                }
                cross.push(dot(there.centre(), across) - dot(here.centre(), across));
            }
            let obstacles: Vec<Rect> = known
                .iter()
                .flatten()
                .chain(&self.obstacles)
                .copied()
                .collect();
            let all = bounds(obstacles.iter().copied()).unwrap_or_default();
            let ideal = if cross.is_empty() {
                // Nothing joins it to the pinned boxes: beside them, across.
                match dir {
                    Direction::Down | Direction::Up => [all.right() + self.gap_x * 1.5, all.y],
                    Direction::Right | Direction::Left => [all.x, all.bottom() + self.gap_x * 1.5],
                }
            } else {
                let along = match (after.is_empty(), before.is_empty()) {
                    (false, _) => after.iter().copied().fold(f32::MIN, f32::max),
                    (true, false) => before.iter().copied().fold(f32::MAX, f32::min),
                    (true, true) => 0.,
                };
                let side = cross.iter().sum::<f32>() / cross.len() as f32;
                [
                    flow[0] * along + across[0] * side,
                    flow[1] * along + across[1] * side,
                ]
            };
            // Places to try: pushed along the flow from the ideal place and
            // from places beside it, and pushed the other three ways.
            let step = (dot([b.w, b.h], across).abs() + self.gap_x) / 2.;
            let mut tries: Vec<[f32; 2]> = Vec::new();
            for k in [0., -1., 1., -2., 2.] {
                let start = [
                    ideal[0] + across[0] * step * k,
                    ideal[1] + across[1] * step * k,
                ];
                tries.push(push_block(&page, &obstacles, start, flow, margin));
            }
            for way in [across, [-across[0], -across[1]], [-flow[0], -flow[1]]] {
                tries.push(push_block(&page, &obstacles, ideal, way, margin));
            }
            // And beside the boxes it hangs from, at their level.
            let level = (self.gap_y + dot([b.w, b.h], flow).abs())
                * if after.is_empty() { -1. } else { 1. };
            let beside = [ideal[0] - flow[0] * level, ideal[1] - flow[1] * level];
            for way in [across, [-across[0], -across[1]]] {
                tries.push(push_block(&page, &obstacles, beside, way, margin));
            }
            let others: Vec<(usize, Rect)> = known
                .iter()
                .enumerate()
                .filter_map(|(i, r)| Some((i, (*r)?)))
                .collect();
            let mut best: Option<([f32; 2], (usize, f32))> = None;
            for at in tries {
                // How far it moved, going back against the flow counting
                // double, since its lines would then run backward.
                let off = [at[0] - ideal[0], at[1] - ideal[1]];
                let along = dot(off, flow);
                let moved = dot(off, across).abs() + along.abs() * if along < 0. { 2. } else { 1. };
                let placed: Vec<(usize, Rect)> =
                    mine.iter().map(|(&i, r)| (i, r.shift(at))).collect();
                let rect_of = |i: usize| {
                    placed
                        .iter()
                        .chain(&others)
                        .find(|(j, _)| *j == i)
                        .map(|(_, r)| *r)
                };
                let mut stuck = 0;
                for &(a, b) in &lines {
                    let (Some(ra), Some(rb)) = (rect_of(a), rect_of(b)) else {
                        continue;
                    };
                    let reach = ra.union(&rb).grow(200.);
                    let rest: Vec<Rect> = placed
                        .iter()
                        .chain(&others)
                        .filter(|(j, r)| *j != a && *j != b && r.near(&reach, 0.))
                        .map(|(_, r)| *r)
                        .chain(
                            self.obstacles
                                .iter()
                                .filter(|r| r.near(&reach, 0.))
                                .copied(),
                        )
                        .collect();
                    if !Side::ALL.iter().any(|&out| {
                        Side::ALL.iter().any(|&back| {
                            let points = curve(ra.side_point(out), out, rb.side_point(back), back);
                            !blocked(&points, &ra, &rb, &rest)
                        })
                    }) {
                        stuck += 1;
                    }
                }
                let score = (stuck, moved);
                if best.is_none_or(|(_, s)| score.0 < s.0 || (score.0 == s.0 && score.1 < s.1)) {
                    best = Some((at, score));
                }
            }
            let at = best.map(|b| b.0).unwrap_or(ideal);
            for (s, &k) in members.iter().enumerate() {
                let r = page[s].shift(at);
                self.units[free[k]].at = Some([r.x, r.y]);
            }
            for (i, r) in mine {
                known[i] = Some(r.shift(at));
            }
        }
    }
}

/// The sides of two boxes that face each other, as the editor picks them.
fn facing(from: &Rect, to: &Rect) -> (Side, Side) {
    let ([ax, ay], [bx, by]) = (from.centre(), to.centre());
    let (dx, dy) = (bx - ax, by - ay);
    if dx.abs() >= dy.abs() {
        match dx >= 0. {
            true => (Side::Right, Side::Left),
            false => (Side::Left, Side::Right),
        }
    } else {
        match dy >= 0. {
            true => (Side::Bottom, Side::Top),
            false => (Side::Top, Side::Bottom),
        }
    }
}

/// The sides a line between two boxes takes when the layout didn't place
/// them in layers: along the flow when one is wholly after the other along
/// it, else the sides that face each other.
fn natural(dir: Direction, a: &Rect, b: &Rect) -> (Side, Side) {
    let f = dir.flow();
    let span = |r: &Rect| {
        let (p, q) = (dot([r.x, r.y], f), dot([r.right(), r.bottom()], f));
        (p.min(q), p.max(q))
    };
    let ((a0, a1), (b0, b1)) = (span(a), span(b));
    let (out, back) = dir.flow_sides();
    if b0 >= a1 {
        (out, back)
    } else if b1 <= a0 {
        (back, out)
    } else {
        facing(a, b)
    }
}

/// Moves `r` along `beside` until it is `gap` clear of every rectangle in
/// `others`.
fn push_out(mut r: Rect, others: &[Rect], beside: Beside, gap: f32) -> Rect {
    // A box set exactly `gap` from another can read as a hair closer after
    // rounding; that isn't a clash.
    const SLACK: f32 = 0.01;
    // It only ever moves further out, so each rectangle it is pushed past
    // stays behind it for good: one step per rectangle. One it was pushed
    // past is never looked at again, so a step that rounding on far-out
    // places leaves a hair short can't use up the steps of the others.
    let mut passed = vec![false; others.len()];
    for _ in 0..others.len() {
        let Some(at) =
            (0..others.len()).find(|&k| !passed[k] && r.near(&others[k], (gap - SLACK).max(0.)))
        else {
            break;
        };
        passed[at] = true;
        let o = &others[at];
        match beside {
            Beside::Below => r.y = r.y.max(o.bottom() + gap),
            Beside::Above => r.y = r.y.min(o.y - gap - r.h),
            Beside::RightOf => r.x = r.x.max(o.right() + gap),
            Beside::LeftOf => r.x = r.x.min(o.x - gap - r.w),
        }
    }
    r
}

/// The most steps `push_block` takes before it jumps past everything.
const MAX_PUSHES: usize = 4_000;

/// Where a group of rectangles, shifted by `start`, comes to rest when
/// pushed along `way` (a unit step on one axis) until each is `margin`
/// clear of every obstacle.
fn push_block(
    rects: &[Rect],
    obstacles: &[Rect],
    start: [f32; 2],
    way: [f32; 2],
    margin: [f32; 2],
) -> [f32; 2] {
    let Some(block) = bounds(rects.iter().copied()) else {
        return start;
    };
    let mut at = start;
    for _ in 0..MAX_PUSHES {
        let moved = block.shift(at);
        let mut need = 0f32;
        'find: for o in obstacles.iter().filter(|o| moved.near_by(o, margin)) {
            for r in rects {
                let r = r.shift(at);
                if r.near_by(o, margin) {
                    need = match way {
                        [x, _] if x > 0. => o.right() + margin[0] - r.x,
                        [x, _] if x < 0. => r.right() + margin[0] - o.x,
                        [_, y] if y > 0. => o.bottom() + margin[1] - r.y,
                        _ => r.bottom() + margin[1] - o.y,
                    };
                    break 'find;
                }
            }
        }
        if need <= 0. {
            return at;
        }
        // Never a step too small to make progress on large coordinates.
        let need = need.max(1.);
        at = [at[0] + way[0] * need, at[1] + way[1] * need];
    }
    // Past every obstacle at once.
    let all = bounds(obstacles.iter().copied()).unwrap_or_default();
    let b = block.shift(at);
    let need = match way {
        [x, _] if x > 0. => all.right() + margin[0] - b.x,
        [x, _] if x < 0. => b.right() + margin[0] - all.x,
        [_, y] if y > 0. => all.bottom() + margin[1] - b.y,
        _ => b.bottom() + margin[1] - all.y,
    }
    .max(0.);
    [at[0] + way[0] * need, at[1] + way[1] * need]
}

/// Connected parts, by union and find.
struct Parts(Vec<usize>);

impl Parts {
    fn new(n: usize) -> Parts {
        Parts((0..n).collect())
    }
    fn root(&mut self, mut i: usize) -> usize {
        while self.0[i] != i {
            self.0[i] = self.0[self.0[i]];
            i = self.0[i];
        }
        i
    }
    fn join(&mut self, a: usize, b: usize) {
        let (ra, rb) = (self.root(a), self.root(b));
        // The smaller index leads, so parts keep the order given.
        let (lo, hi) = (ra.min(rb), ra.max(rb));
        self.0[hi] = lo;
    }
}

/// How the editor draws a curved line: a cubic that leaves straight out of
/// each side, its pull 0.4 of the distance, between 30 and 160.
pub(crate) fn curve(from: [f32; 2], out: Side, to: [f32; 2], back: Side) -> Vec<[f32; 2]> {
    const SEGMENTS: usize = 24;
    let reach = ((to[0] - from[0]).hypot(to[1] - from[1]) * 0.4).clamp(30., 160.);
    let pull = |at: [f32; 2], side: Side| {
        let [x, y] = side.outward();
        [at[0] + x * reach, at[1] + y * reach]
    };
    let (a, b, c, d) = (from, pull(from, out), pull(to, back), to);
    (0..=SEGMENTS)
        .map(|k| {
            let t = k as f32 / SEGMENTS as f32;
            let u = 1. - t;
            let weigh = |i: usize| {
                u * u * u * a[i] + 3. * u * u * t * b[i] + 3. * u * t * t * c[i] + t * t * t * d[i]
            };
            [weigh(0), weigh(1)]
        })
        .collect()
}

/// How far from other boxes a line should keep, so it doesn't look like it
/// clips them (the editor's check flags 6).
const CLEAR: f32 = 8.;

/// Whether the segment from `a` to `b` touches `r`.
pub(crate) fn segment_hits(a: [f32; 2], b: [f32; 2], r: &Rect) -> bool {
    // Liang-Barsky clipping against the rectangle.
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let (mut t0, mut t1) = (0f32, 1f32);
    for (p, q) in [
        (-dx, a[0] - r.x),
        (dx, r.right() - a[0]),
        (-dy, a[1] - r.y),
        (dy, r.bottom() - a[1]),
    ] {
        if p == 0. {
            if q < 0. {
                return false;
            }
        } else {
            let t = q / p;
            if p < 0. {
                t0 = t0.max(t);
            } else {
                t1 = t1.min(t);
            }
            if t0 > t1 {
                return false;
            }
        }
    }
    true
}

/// Whether a line through `points` from box `a` to box `b` runs through
/// any of `others`, or back through `a` or `b`.
fn blocked(points: &[[f32; 2]], a: &Rect, b: &Rect, others: &[Rect]) -> bool {
    let Some(span) = bounds(points.windows(2).map(|p| {
        Rect::new(
            p[0][0].min(p[1][0]),
            p[0][1].min(p[1][1]),
            (p[0][0] - p[1][0]).abs(),
            (p[0][1] - p[1][1]).abs(),
        )
    })) else {
        return false;
    };
    let own = [a.grow(-2.), b.grow(-2.)];
    own.iter()
        .chain(
            others
                .iter()
                .map(|r| r.grow(CLEAR))
                .collect::<Vec<_>>()
                .iter(),
        )
        .any(|r| r.near(&span, 0.) && points.windows(2).any(|p| segment_hits(p[0], p[1], r)))
}

fn length(points: &[[f32; 2]]) -> f32 {
    points
        .windows(2)
        .map(|p| (p[1][0] - p[0][0]).hypot(p[1][1] - p[0][1]))
        .sum()
}

/// `preferred` when its line runs clear of every other box, else the
/// shortest pair of sides whose line does, else `preferred` still.
fn clear_sides(rects: &[Rect], a: usize, b: usize, preferred: (Side, Side)) -> (Side, Side) {
    let (ra, rb) = (rects[a], rects[b]);
    // Only boxes near the two can be in the way of a line between them.
    let reach = ra.union(&rb).grow(200.);
    let others: Vec<Rect> = rects
        .iter()
        .enumerate()
        .filter(|&(i, r)| i != a && i != b && r.near(&reach, 0.))
        .map(|(_, r)| *r)
        .collect();
    let route =
        |(out, back): (Side, Side)| curve(ra.side_point(out), out, rb.side_point(back), back);
    if !blocked(&route(preferred), &ra, &rb, &others) {
        return preferred;
    }
    let mut best: Option<((Side, Side), f32)> = None;
    for out in Side::ALL {
        for back in Side::ALL {
            let pair = (out, back);
            if pair == preferred {
                continue;
            }
            let points = route(pair);
            if blocked(&points, &ra, &rb, &others) {
                continue;
            }
            let len = length(&points);
            if best.is_none_or(|(_, l)| len < l) {
                best = Some((pair, len));
            }
        }
    }
    best.map(|b| b.0).unwrap_or(preferred)
}
