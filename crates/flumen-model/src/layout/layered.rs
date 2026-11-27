//! The layered layout of one connected part, in the layout's own frame:
//! layers run down (y), the order within a layer runs right (x).
//!
//! 1. Cycles are broken by a depth-first search from the nodes nothing
//!    points to, in the order given, turning each line that points back up
//!    the search.
//! 2. Layers by longest path, then each node moved within its slack toward
//!    the side with more lines, which shortens lines (a box that only feeds
//!    one deep box sits just above it, not at the top).
//! 3. A line over several layers gets a placeholder in each layer between,
//!    so the order and the coordinates leave room for it, and for its
//!    label where that sits beside a layer's boxes. A gap between two
//!    layers is as long as the labels in it need.
//! 4. Crossings: sweeps down and up ordering each layer by the barycenter
//!    of its neighbours, each followed by swaps of neighbours that cut
//!    crossings, keeping the best order seen, from a few first orders.
//! 5. Coordinates: sweeps that pull each node toward the weighted mean of
//!    its neighbours (placeholder lines weigh most, so long lines run
//!    straight), each layer placed exactly as close to those wishes as the
//!    gaps allow by isotonic regression, which never overlaps two boxes. A
//!    placeholder stands where the editor will draw its line, which leaves
//!    its box from an end spread along the side when the side has more.
//! 6. Seating, when asked for: the editor draws a long line as one curve
//!    between its two boxes, so where it passes a layer is set by those
//!    boxes, not by where its placeholder was ordered. Each placeholder is
//!    set on its line, and where the order leaves a line no room there (a
//!    run of boxes between two lines that pass closer together than the
//!    boxes are wide), the layer is ordered again from the drawing.

use super::Rect;

/// The furthest apart two line ends on one side of a box sit, as the editor
/// spreads them.
const SPREAD_GAP: f32 = 48.;
/// The room a label keeps before and after it along its line.
const LABEL_ROOM: f32 = 40.;
/// The most vertices a part may have for more than one first order to be
/// tried.
const MAX_RESTART: usize = 600;

/// The most placeholders made; longer lines past it go without, so a huge
/// or odd input stays quick and small.
const MAX_DUMMIES: usize = 20_000;
/// The most ordering sweeps.
const MAX_SWEEPS: usize = 24;
/// Sweeps without a better order before stopping.
const PATIENCE: usize = 6;
/// Coordinate sweeps, each one down and one up.
const PLACE_SWEEPS: usize = 8;
/// The most times the placeholders are set on their lines after the sweeps.
const SETTLE_ROUNDS: usize = 12;

pub(super) struct Placed {
    /// Each node's rectangle, its top-left at its layer's top.
    pub rects: Vec<Rect>,
    pub layers: Vec<usize>,
}

/// One box to place.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Item {
    /// Across and along.
    pub size: [f32; 2],
    /// Where lines meet it across, from its centre.
    pub port: f32,
    /// How long the side its lines sit on is: its own width, or the width
    /// of the box the boxes beside it are placed by.
    pub side: f32,
}

/// One line between two boxes.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Line {
    pub from: usize,
    pub to: usize,
    /// Its label's size, across and along.
    pub label: Option<[f32; 2]>,
}

/// One node of the layered graph: a box, or a placeholder for a long line.
struct Vertex {
    width: f32,
    height: f32,
    dummy: bool,
    layer: usize,
    up: Vec<usize>,
    down: Vec<usize>,
    /// For a placeholder: the boxes at the upper and lower ends of its line,
    /// and the line's number.
    chain: Option<(usize, usize, usize)>,
    /// Where lines meet it across, from its centre: off centre for a box
    /// with boxes placed beside it, whose lines meet the box they sit by.
    port: f32,
    /// How long the side its lines sit on is.
    side: f32,
    /// For a box: the box at the far end of each line that leaves it
    /// upward, and of each that leaves it downward, with the line's number.
    far_up: Vec<(usize, usize)>,
    far_down: Vec<(usize, usize)>,
    /// For a placeholder: the least room it keeps across, for its line's
    /// label.
    room: f32,
}

/// Lays out `items` joined by `lines`. `extra[l]` is added to the gap
/// after layer `l`, for the room a caller found the lines there need.
/// `seat` sets every long line's lane where the line is drawn, and orders a
/// layer again where the order found leaves a line no room.
pub(super) fn lay_out(
    items: &[Item],
    lines: &[Line],
    gap_x: f32,
    gap_y: f32,
    extra: &[f32],
    seat: bool,
) -> Placed {
    let n = items.len();
    if n == 0 {
        return Placed {
            rects: Vec::new(),
            layers: Vec::new(),
        };
    }
    let sizes: Vec<[f32; 2]> = items.iter().map(|item| item.size).collect();
    let dag = acyclic(n, lines);
    let pairs: Vec<(usize, usize)> = dag.iter().map(|&(a, b, _)| (a, b)).collect();
    let layer = layers(n, &pairs);
    let mut vs: Vec<Vertex> = (0..n)
        .map(|i| Vertex {
            width: sizes[i][0],
            height: sizes[i][1],
            dummy: false,
            layer: layer[i],
            up: Vec::new(),
            down: Vec::new(),
            chain: None,
            port: items[i].port,
            side: items[i].side,
            far_up: Vec::new(),
            far_down: Vec::new(),
            room: 0.,
        })
        .collect();
    let depth = layer.iter().copied().max().unwrap_or(0) + 1;
    // The room each gap needs along the flow for the labels in it.
    let mut label_gap = vec![0f32; depth];
    // Shortest lines first, so the budget goes to the many short ones.
    let mut by_span = dag.clone();
    by_span.sort_by_key(|&(a, b, _)| layer[b] - layer[a]);
    let mut dummies = 0;
    for (a, b, e) in by_span {
        let span = layer[b] - layer[a];
        // A label sits at its line's middle: in the gap between two layers
        // when the line passes an odd number of gaps, else beside the boxes
        // of the layer in the middle.
        let label = lines[e].label;
        let middle = layer[a] + layer[b];
        if let Some([_, along]) = label
            && middle % 2 == 1
        {
            let gap = &mut label_gap[middle / 2];
            *gap = gap.max(along + 2. * LABEL_ROOM);
        }
        vs[a].far_down.push((b, e));
        vs[b].far_up.push((a, e));
        if span > 1 && dummies + span - 1 > MAX_DUMMIES {
            continue;
        }
        let mut prev = a;
        for l in layer[a] + 1..layer[b] {
            let d = vs.len();
            let room = match label {
                Some([across, _]) if l * 2 == middle => across,
                _ => 0.,
            };
            vs.push(Vertex {
                width: 0.,
                height: 0.,
                dummy: true,
                layer: l,
                up: vec![prev],
                down: Vec::new(),
                chain: Some((a, b, e)),
                port: 0.,
                side: 0.,
                far_up: Vec::new(),
                far_down: Vec::new(),
                room,
            });
            vs[prev].down.push(d);
            prev = d;
            dummies += 1;
        }
        vs[prev].down.push(b);
        vs[b].up.push(prev);
    }
    let order = best_order(&vs, n, depth);
    // Layer bands: as tall as the tallest box in them, the boxes along
    // their top.
    let mut band = vec![0f32; depth];
    for i in 0..n {
        band[layer[i]] = band[layer[i]].max(sizes[i][1]);
    }
    let mut top = vec![0f32; depth];
    for l in 1..depth {
        let more = extra
            .get(l - 1)
            .copied()
            .filter(|m| m.is_finite())
            .unwrap_or(0.);
        top[l] = top[l - 1] + band[l - 1] + gap_y.max(label_gap[l - 1]) + more.max(0.);
    }
    let x = match seat {
        true => seated(&vs, order, gap_x, &top, &band),
        false => coordinates(&vs, &order, gap_x, &top, &band, false).0,
    };
    let left = (0..n)
        .map(|i| x[i] - sizes[i][0] / 2.)
        .fold(f32::INFINITY, f32::min);
    let rects = (0..n)
        .map(|i| {
            Rect::new(
                x[i] - sizes[i][0] / 2. - left,
                top[layer[i]],
                sizes[i][0],
                sizes[i][1],
            )
        })
        .collect();
    Placed {
        rects,
        layers: layer,
    }
}

/// The lines, each with its number, with each one that closes a cycle
/// turned round, and self loops left out.
fn acyclic(n: usize, lines: &[Line]) -> Vec<(usize, usize, usize)> {
    let edges: Vec<(usize, usize)> = lines.iter().map(|line| (line.from, line.to)).collect();
    let mut out: Vec<Vec<(usize, usize)>> = vec![Vec::new(); n];
    let mut has_in = vec![false; n];
    for (e, &(a, b)) in edges.iter().enumerate() {
        if a != b {
            out[a].push((b, e));
            has_in[b] = true;
        }
    }
    let mut flip = vec![false; edges.len()];
    // 0 not seen, 1 on the search path, 2 done.
    let mut state = vec![0u8; n];
    let starts = (0..n).filter(|&i| !has_in[i]).chain(0..n);
    for start in starts {
        if state[start] != 0 {
            continue;
        }
        let mut stack: Vec<(usize, usize)> = vec![(start, 0)];
        state[start] = 1;
        while let Some(&mut (v, ref mut next)) = stack.last_mut() {
            if let Some(&(w, e)) = out[v].get(*next) {
                *next += 1;
                match state[w] {
                    0 => {
                        state[w] = 1;
                        stack.push((w, 0));
                    }
                    1 => flip[e] = true,
                    _ => {}
                }
            } else {
                state[v] = 2;
                stack.pop();
            }
        }
    }
    edges
        .iter()
        .enumerate()
        .filter(|(_, (a, b))| a != b)
        .map(|(e, &(a, b))| if flip[e] { (b, a, e) } else { (a, b, e) })
        .collect()
}

/// Each node's layer: longest path from the top, then nodes moved within
/// their slack to shorten lines.
fn layers(n: usize, dag: &[(usize, usize)]) -> Vec<usize> {
    let mut preds: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut succs: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut indeg = vec![0usize; n];
    for &(a, b) in dag {
        succs[a].push(b);
        preds[b].push(a);
        indeg[b] += 1;
    }
    let mut topo = Vec::with_capacity(n);
    let mut queue: std::collections::VecDeque<usize> = (0..n).filter(|&i| indeg[i] == 0).collect();
    while let Some(v) = queue.pop_front() {
        topo.push(v);
        for &w in &succs[v] {
            indeg[w] -= 1;
            if indeg[w] == 0 {
                queue.push_back(w);
            }
        }
    }
    let mut layer = vec![0i64; n];
    for &v in &topo {
        for &w in &succs[v] {
            layer[w] = layer[w].max(layer[v] + 1);
        }
    }
    let bottom = layer.iter().copied().max().unwrap_or(0);
    for _ in 0..4 {
        let mut moved = false;
        for &v in topo.iter().rev() {
            let (ins, outs) = (preds[v].len(), succs[v].len());
            if ins == outs {
                continue;
            }
            let lo = preds[v].iter().map(|&u| layer[u] + 1).max();
            let hi = succs[v].iter().map(|&w| layer[w] - 1).min();
            let to = match outs > ins {
                true => hi.unwrap_or(bottom),
                false => lo.unwrap_or(0),
            };
            // Only within the slack, which the move keeps.
            let to = to.max(lo.unwrap_or(i64::MIN)).min(hi.unwrap_or(i64::MAX));
            if to != layer[v] {
                layer[v] = to;
                moved = true;
            }
        }
        if !moved {
            break;
        }
    }
    let least = layer.iter().copied().min().unwrap_or(0);
    layer.iter().map(|&l| (l - least) as usize).collect()
}

/// A first order: a depth-first walk down from the boxes in the order
/// given, so a box's children sit together. `turned` walks each box's
/// children last first, and `long_first` walks the lines that pass over
/// layers before the short ones; each gives another place to start from.
fn first_order(
    vs: &[Vertex],
    n: usize,
    depth: usize,
    turned: bool,
    long_first: bool,
) -> Vec<Vec<usize>> {
    let mut order: Vec<Vec<usize>> = vec![Vec::new(); depth];
    let mut seen = vec![false; vs.len()];
    let starts = (0..n).filter(|&i| vs[i].up.is_empty()).chain(0..vs.len());
    for start in starts {
        if seen[start] {
            continue;
        }
        let mut stack = vec![start];
        while let Some(v) = stack.pop() {
            if seen[v] {
                continue;
            }
            seen[v] = true;
            order[vs[v].layer].push(v);
            let mut next: Vec<usize> = vs[v].down.clone();
            if long_first {
                // Stable, so lines of one kind keep the order given.
                next.sort_by_key(|&w| !vs[w].dummy);
            }
            if !turned {
                next.reverse();
            }
            for w in next {
                if !seen[w] {
                    stack.push(w);
                }
            }
        }
    }
    order
}

/// The order with the fewest crossings found from a few first orders. The
/// first wins a tie, so a drawing with no crossings keeps the order given.
fn best_order(vs: &[Vertex], n: usize, depth: usize) -> Vec<Vec<usize>> {
    let mut best: Option<(u64, Vec<Vec<usize>>)> = None;
    for (turned, long_first) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut order = first_order(vs, n, depth, turned, long_first);
        let count = reduce_crossings(vs, &mut order);
        if best.as_ref().is_none_or(|(least, _)| count < *least) {
            best = Some((count, order));
        }
        if count == 0 || vs.len() > MAX_RESTART {
            break;
        }
    }
    best.map(|b| b.1).unwrap_or_default()
}

/// Where each vertex sits in its layer.
fn positions(vs: &[Vertex], order: &[Vec<usize>]) -> Vec<usize> {
    let mut pos = vec![0; vs.len()];
    for layer in order {
        for (k, &v) in layer.iter().enumerate() {
            pos[v] = k;
        }
    }
    pos
}

/// Crossings between layer `l` and the one below it, by counting
/// inversions with a Fenwick tree.
fn crossings_below(vs: &[Vertex], order: &[Vec<usize>], pos: &[usize], l: usize) -> u64 {
    let Some(lower) = order.get(l + 1) else {
        return 0;
    };
    let mut ends: Vec<usize> = Vec::new();
    for &v in &order[l] {
        let start = ends.len();
        ends.extend(vs[v].down.iter().map(|&w| pos[w]));
        ends[start..].sort_unstable();
    }
    let size = lower.len();
    let mut tree = vec![0u64; size + 1];
    let mut count = 0u64;
    for (seen, &p) in ends.iter().enumerate() {
        // Ends already seen to the right of p cross this line.
        let mut at = p + 1;
        let mut not_greater = 0u64;
        while at > 0 {
            not_greater += tree[at];
            at &= at - 1;
        }
        count += seen as u64 - not_greater;
        let mut at = p + 1;
        while at <= size {
            tree[at] += 1;
            at += at & at.wrapping_neg();
        }
    }
    count
}

fn total_crossings(vs: &[Vertex], order: &[Vec<usize>], pos: &[usize]) -> u64 {
    (0..order.len())
        .map(|l| crossings_below(vs, order, pos, l))
        .sum()
}

/// Crossings between the lines of `u` and of `v` while `u` sits left of
/// `v`, both up and down.
fn pair_crossings(vs: &[Vertex], pos: &[usize], u: usize, v: usize) -> u64 {
    let mut count = 0;
    for (a, b) in [(&vs[u].up, &vs[v].up), (&vs[u].down, &vs[v].down)] {
        for &x in a {
            for &y in b {
                if pos[x] > pos[y] {
                    count += 1;
                }
            }
        }
    }
    count
}

/// Orders the layers to cut crossings, and gives how many are left.
fn reduce_crossings(vs: &[Vertex], order: &mut [Vec<usize>]) -> u64 {
    let mut pos = positions(vs, order);
    let mut best = order.to_vec();
    let mut best_count = total_crossings(vs, order, &pos);
    let mut since_better = 0;
    let big = vs.len() > 4_000;
    let sweeps = if big { 6 } else { MAX_SWEEPS };
    for sweep in 0..sweeps {
        if best_count == 0 {
            break;
        }
        let down = sweep % 2 == 0;
        let layers: Vec<usize> = match down {
            true => (1..order.len()).collect(),
            false => (0..order.len().saturating_sub(1)).rev().collect(),
        };
        for l in layers {
            sort_layer(vs, &mut order[l], &mut pos, down);
        }
        transpose(vs, order, &mut pos, if big { 1 } else { 4 });
        let count = total_crossings(vs, order, &pos);
        if count < best_count {
            best_count = count;
            best = order.to_vec();
            since_better = 0;
        } else {
            since_better += 1;
            if since_better >= PATIENCE {
                break;
            }
        }
    }
    order.clone_from_slice(&best);
    best_count
}

/// Orders one layer by the barycenter of its neighbours in the layer above
/// (`down`) or below. A vertex with no such neighbour keeps its slot.
fn sort_layer(vs: &[Vertex], layer: &mut [usize], pos: &mut [usize], down: bool) {
    let mut movable: Vec<(f32, usize)> = layer
        .iter()
        .filter_map(|&v| {
            let near = if down { &vs[v].up } else { &vs[v].down };
            (!near.is_empty()).then(|| {
                let sum: usize = near.iter().map(|&u| pos[u]).sum();
                (sum as f32 / near.len() as f32, v)
            })
        })
        .collect();
    movable.sort_by(|a, b| a.0.total_cmp(&b.0).then(pos[a.1].cmp(&pos[b.1])));
    let mut next = movable.into_iter().map(|m| m.1);
    for slot in layer.iter_mut() {
        let near = if down { &vs[*slot].up } else { &vs[*slot].down };
        if !near.is_empty()
            && let Some(v) = next.next()
        {
            *slot = v;
        }
    }
    for (k, &v) in layer.iter().enumerate() {
        pos[v] = k;
    }
}

/// Swaps neighbours in each layer while that cuts crossings.
fn transpose(vs: &[Vertex], order: &mut [Vec<usize>], pos: &mut [usize], rounds: usize) {
    for _ in 0..rounds {
        let mut better = false;
        for layer in order.iter_mut() {
            for k in 1..layer.len() {
                let (u, v) = (layer[k - 1], layer[k]);
                if pair_crossings(vs, pos, v, u) < pair_crossings(vs, pos, u, v) {
                    layer.swap(k - 1, k);
                    pos[u] = k;
                    pos[v] = k - 1;
                    better = true;
                }
            }
        }
        if !better {
            break;
        }
    }
}

/// The weight of a line piece between two vertices: placeholders weigh
/// most, so long lines run straight.
fn weight(vs: &[Vertex], a: usize, b: usize) -> f32 {
    match (vs[a].dummy, vs[b].dummy) {
        (true, true) => 8.,
        (false, false) => 1.,
        _ => 2.,
    }
}

/// How much more a box that leads on counts than one that ends a line,
/// when two want the same place: the main line of a pipeline keeps its
/// place and the side branch moves aside.
const LEADS_ON: f32 = 100.;

/// Where the editor's curve from `(xs, ys)` down to `(xt, yt)` is across at
/// height `y`: it leaves and enters straight down, its pull 0.4 of the
/// distance, between 30 and 160.
fn curve_x(xs: f32, ys: f32, xt: f32, yt: f32, y: f32) -> f32 {
    if yt <= ys {
        return (xs + xt) / 2.;
    }
    let reach = ((xt - xs).hypot(yt - ys) * 0.4).clamp(30., 160.);
    let (c1, c2) = (ys + reach, yt - reach);
    let at = |t: f32| {
        let u = 1. - t;
        u * u * u * ys + 3. * u * u * t * c1 + 3. * u * t * t * c2 + t * t * t * yt
    };
    // The curve's height only grows along it here, so halve toward `y`.
    let (mut lo, mut hi) = (0f32, 1f32);
    for _ in 0..24 {
        let mid = (lo + hi) / 2.;
        if at(mid) < y {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let t = (lo + hi) / 2.;
    let s = t * t * (3. - 2. * t);
    xs + (xt - xs) * s
}

/// Each vertex's centre across, and its lane: where it should stand and
/// how wide. A placeholder stands where its line will be drawn: centred on
/// the curve between its two boxes as it crosses the placeholder's layer,
/// as wide as the curve's run across that layer, so the boxes beside it
/// leave the curve room. A box's lane is its own place and width.
///
/// The sweeps leave each layer placed from where the others were at the
/// time, and a box that moves afterwards takes its lines with it, so a
/// placeholder can end up beside its line. `settle` sets every placeholder
/// on its line as drawn at the end, and moves the boxes beside it only as
/// far as its lane needs, until nothing moves.
fn coordinates(
    vs: &[Vertex],
    order: &[Vec<usize>],
    gap: f32,
    top: &[f32],
    band: &[f32],
    settle: bool,
) -> (Vec<f32>, Vec<(f32, f32)>) {
    let mut x = vec![0f32; vs.len()];
    // How far from the middle of its side the end of the line from `v` to
    // `far` sits: the editor spreads the ends on one side along it, in the
    // order of where their other ends are.
    let spread = |x: &[f32], v: usize, line: usize, down: bool| -> f32 {
        let ends = if down { &vs[v].far_down } else { &vs[v].far_up };
        if ends.len() < 2 || ends.len() > 64 {
            return 0.;
        }
        let at = |u: usize| x[u] + vs[u].port;
        let Some(&(far, _)) = ends.iter().find(|end| end.1 == line) else {
            return 0.;
        };
        let rank = ends
            .iter()
            .filter(|&&(u, e)| at(u) < at(far) || (at(u) == at(far) && e < line))
            .count();
        let count = ends.len() as f32;
        let gap = (vs[v].side / (count + 1.)).min(SPREAD_GAP);
        (rank as f32 - (count - 1.) / 2.) * gap
    };
    // A placeholder's wish and width from where its boxes are now.
    let slot = |x: &[f32], v: usize| -> (f32, f32) {
        let Some((s, t, line)) = vs[v].chain else {
            return (x[v], vs[v].width);
        };
        let (ys, yt) = (top[vs[s].layer] + vs[s].height, top[vs[t].layer]);
        let l = vs[v].layer;
        let xs = x[s] + vs[s].port + spread(x, s, line, true);
        let xt = x[t] + vs[t].port + spread(x, t, line, false);
        let a = curve_x(xs, ys, xt, yt, top[l]);
        let b = curve_x(xs, ys, xt, yt, top[l] + band[l]);
        ((a + b) / 2., (a - b).abs().max(vs[v].room))
    };
    let sep = |widths: &[f32], layer: &[usize], k: usize| {
        let (a, b) = (layer[k - 1], layer[k]);
        let g = match (vs[a].dummy, vs[b].dummy) {
            (true, true) => gap / 4.,
            (false, false) => gap,
            _ => gap / 2.,
        };
        (widths[k - 1] + widths[k]) / 2. + g
    };
    // Start packed and centred.
    for layer in order {
        let widths: Vec<f32> = layer.iter().map(|&v| vs[v].width).collect();
        let mut at = 0.;
        for (k, &v) in layer.iter().enumerate() {
            if k > 0 {
                at += sep(&widths, layer, k);
            }
            x[v] = at;
        }
        for &v in layer {
            x[v] -= at / 2.;
        }
    }
    let place = |x: &mut Vec<f32>, l: usize, up: bool| {
        let layer = &order[l];
        let mut widths = Vec::with_capacity(layer.len());
        let wishes: Vec<(f32, f32)> = layer
            .iter()
            .map(|&v| {
                if vs[v].dummy {
                    let (at, width) = slot(x, v);
                    widths.push(width);
                    return (at, 8. * LEADS_ON);
                }
                widths.push(vs[v].width);
                let near = if up { &vs[v].up } else { &vs[v].down };
                let further = |u: usize| if up { &vs[u].up } else { &vs[u].down };
                // A neighbour that leads on further is the one to line up
                // with; ones that end count only when none leads on.
                let any_leads = near.iter().any(|&u| !further(u).is_empty());
                let (mut sum, mut total) = (0., 0.);
                for &u in near {
                    if any_leads && further(u).is_empty() {
                        continue;
                    }
                    let w = weight(vs, u, v);
                    // A long line's end sits off the middle of its side
                    // when the side has other ends too, so the box lines up
                    // with the placeholder from that end, not its middle.
                    let off = match vs[u].chain {
                        Some((.., line)) => spread(x, v, line, !up),
                        None => 0.,
                    };
                    sum += w * (x[u] + vs[u].port - off);
                    total += w;
                }
                // So does a box that leads on itself, against one that ends.
                let own = if up { &vs[v].down } else { &vs[v].up };
                let lead = if own.is_empty() { 1. } else { LEADS_ON };
                match total > 0. {
                    true => (sum / total - vs[v].port, total * lead),
                    false => (x[v], 1e-3),
                }
            })
            .collect();
        let gaps: Vec<f32> = (1..layer.len()).map(|k| sep(&widths, layer, k)).collect();
        let placed = fit(&wishes, &gaps);
        for (k, &v) in layer.iter().enumerate() {
            x[v] = placed[k];
        }
    };
    for _ in 0..PLACE_SWEEPS {
        for l in 1..order.len() {
            place(&mut x, l, true);
        }
        for l in (0..order.len().saturating_sub(1)).rev() {
            place(&mut x, l, false);
        }
    }
    for _ in 0..if settle { SETTLE_ROUNDS } else { 0 } {
        let mut moved = 0f32;
        for layer in order
            .iter()
            .filter(|layer| layer.iter().any(|&v| vs[v].dummy))
        {
            let mut widths = Vec::with_capacity(layer.len());
            let wishes: Vec<(f32, f32)> = layer
                .iter()
                .map(|&v| {
                    let (at, width) = slot(&x, v);
                    widths.push(width);
                    (at, if vs[v].dummy { 8. * LEADS_ON } else { 1. })
                })
                .collect();
            let gaps: Vec<f32> = (1..layer.len()).map(|k| sep(&widths, layer, k)).collect();
            let placed = fit(&wishes, &gaps);
            for (k, &v) in layer.iter().enumerate() {
                moved = moved.max((placed[k] - x[v]).abs());
                x[v] = placed[k];
            }
        }
        if moved < 0.5 {
            break;
        }
    }
    let lanes = (0..vs.len()).map(|v| slot(&x, v)).collect();
    (x, lanes)
}

/// How close a line may come to a box it passes before its lane counts as
/// lost: the editor's check flags 6, and the layout's own 8.
const LANE_CLEAR: f32 = 10.;
/// The most rounds of ordering layers again from the drawing.
const RESEATS: usize = 3;
/// The most steps the search for one layer's order may take; a layer that
/// would need more keeps its order.
const MAX_RESEAT_WORK: usize = 2_000_000;

/// One order with its coordinates, and how good it is: the lines that
/// would run through or close by a box they pass, the crossings, and how
/// far the placeholders stand from their lines.
#[derive(Clone)]
struct Seating {
    /// Whether every place is a number, and the drawing is no more than
    /// half as wide again, or twice as far out, as it was before the lanes
    /// were set (see `seated`).
    sane: bool,
    lost: usize,
    crossings: u64,
    off: f32,
    order: Vec<Vec<usize>>,
    x: Vec<f32>,
    lanes: Vec<(f32, f32)>,
}

impl Seating {
    fn new(
        vs: &[Vertex],
        order: Vec<Vec<usize>>,
        gap: f32,
        top: &[f32],
        band: &[f32],
        plain: (f32, f32),
    ) -> Self {
        let (x, lanes) = coordinates(vs, &order, gap, top, band, true);
        // A lane on its line keeps half a gap from the boxes beside it.
        let clear = (gap / 2.).min(LANE_CLEAR) * 0.99;
        let (mut lost, mut off) = (0, 0f32);
        for layer in &order {
            for &d in layer.iter().filter(|&&d| vs[d].dummy) {
                let (at, width) = lanes[d];
                off += (x[d] - at).abs();
                let hit = layer.iter().any(|&b| {
                    !vs[b].dummy && (x[b] - at).abs() < (vs[b].width + width) / 2. + clear
                });
                if hit {
                    lost += 1;
                }
            }
        }
        let crossings = total_crossings(vs, &order, &positions(vs, &order));
        let (wide, far) = extent(vs, &x);
        let sane = wide.is_finite()
            && wide <= 1.5 * plain.0 + 2_000.
            && far <= 2. * plain.1 + 10_000.
            && lanes
                .iter()
                .all(|lane| lane.0.is_finite() && lane.1.is_finite());
        Seating {
            sane,
            lost,
            crossings,
            off,
            order,
            x,
            lanes,
        }
    }

    fn better_than(&self, other: &Seating) -> bool {
        (!self.sane, self.lost, self.crossings)
            .cmp(&(!other.sane, other.lost, other.crossings))
            .then(self.off.total_cmp(&other.off))
            .is_lt()
    }
}

/// How wide the boxes at `x` are together, and how far the furthest vertex
/// is from 0. Infinite when a place isn't a number.
fn extent(vs: &[Vertex], x: &[f32]) -> (f32, f32) {
    if x.iter().any(|at| !at.is_finite()) {
        return (f32::INFINITY, f32::INFINITY);
    }
    let (mut left, mut right) = (f32::INFINITY, f32::NEG_INFINITY);
    for (v, at) in vs.iter().zip(x).filter(|(v, _)| !v.dummy) {
        left = left.min(at - v.width / 2.);
        right = right.max(at + v.width / 2.);
    }
    let far = x.iter().fold(0f32, |far, at| far.max(at.abs()));
    ((right - left).max(0.), far)
}

/// Crossings between the lines of `u` and of `v` while `u` sits left of
/// `v`, with the layer above (`up`) and with the layer below (`down`).
fn crossings_beside(
    vs: &[Vertex],
    pos: &[usize],
    u: usize,
    v: usize,
    (up, down): (bool, bool),
) -> u64 {
    let mut count = 0;
    for (a, b, counted) in [(&vs[u].up, &vs[v].up, up), (&vs[u].down, &vs[v].down, down)] {
        if counted {
            for &x in a {
                count += b.iter().filter(|&&y| pos[x] > pos[y]).count() as u64;
            }
        }
    }
    count
}

/// Each vertex's centre across, with every long line's lane where the line
/// is drawn.
///
/// An order with no crossings can still ask for lanes that can't be: a run
/// of boxes between two placeholders whose lines pass closer together than
/// the boxes are wide. The coordinates then leave both lanes off their
/// lines, and the lines run through the boxes. When that happens, the
/// layers with placeholders are ordered again from the drawing, once from
/// the first layer down and once from the last layer up, each is given
/// coordinates, and the better goes on to the next round. The best of all
/// rounds stays: fewest lines without a lane, then fewest crossings, then
/// lanes nearest their lines.
///
/// Setting lanes on their lines doesn't always settle. A lane is as wide
/// as its line runs across the layer, so where layers are close together
/// or a box is very tall, a wide lane pushes the boxes beside it apart,
/// which moves the lines' ends and widens the lanes again, without end. A
/// drawing that went that way (a place that isn't a number, or boxes half
/// as far apart again or twice as far out as before the lanes were set)
/// is never kept: the order found first then keeps the coordinates it had
/// without any of this.
fn seated(vs: &[Vertex], order: Vec<Vec<usize>>, gap: f32, top: &[f32], band: &[f32]) -> Vec<f32> {
    let before = coordinates(vs, &order, gap, top, band, false).0;
    let plain = extent(vs, &before);
    let mut best = Seating::new(vs, order, gap, top, band, plain);
    if !best.sane {
        return before;
    }
    if best.lost == 0 || vs.len() > MAX_RESTART {
        return best.x;
    }
    let mut seen = vec![best.order.clone()];
    let mut from = best.clone();
    for _ in 0..RESEATS {
        let mut found: Option<Seating> = None;
        for down in [true, false] {
            let next = reseat(vs, &from, gap, down);
            if seen.contains(&next) {
                continue;
            }
            seen.push(next.clone());
            let next = Seating::new(vs, next, gap, top, band, plain);
            if found.as_ref().is_none_or(|f| next.better_than(f)) {
                found = Some(next);
            }
        }
        let Some(found) = found else { break };
        if !found.sane {
            break;
        }
        if found.better_than(&best) {
            best = found.clone();
        }
        if best.lost == 0 && best.crossings == 0 {
            break;
        }
        from = found;
    }
    best.x
}

/// The order of `from` with each layer that has placeholders ordered again
/// from the drawing: down the layers (or up them, when `down` is false)
/// and then back. On the way out a layer counts its crossings with the
/// layer just ordered only, since the next layer follows it; on the way
/// back with both its neighbours, so nothing the way out won is given up.
fn reseat(vs: &[Vertex], from: &Seating, gap: f32, down: bool) -> Vec<Vec<usize>> {
    let mut order = from.order.clone();
    let mut pos = positions(vs, &order);
    let depth = order.len();
    let out: Vec<usize> = match down {
        true => (0..depth).collect(),
        false => (0..depth).rev().collect(),
    };
    let passes = [
        (out.clone(), (down, !down)),
        (out.into_iter().rev().collect(), (true, true)),
    ];
    for (layers, sides) in passes {
        for l in layers {
            if let Some(next) = reseat_layer(vs, &order[l], &pos, from, gap, sides) {
                for (k, &v) in next.iter().enumerate() {
                    pos[v] = k;
                }
                order[l] = next;
            }
        }
    }
    order
}

/// One layer ordered from the drawing: its placeholders by where their
/// lines pass, and its boxes around them in the order they have. A run of
/// boxes between two lanes is never longer than the room between them.
/// Among the orders that keep to that, the one with the fewest crossings
/// between a box's lines and the long lines (with the layer above, the
/// layer below, or both, as `sides` says), then the one that moves the
/// boxes least. `None` when the layer has no placeholder, or is too big to
/// search.
fn reseat_layer(
    vs: &[Vertex],
    layer: &[usize],
    pos: &[usize],
    from: &Seating,
    gap: f32,
    sides: (bool, bool),
) -> Option<Vec<usize>> {
    let (x, lanes) = (&from.x, &from.lanes);
    let boxes: Vec<usize> = layer.iter().copied().filter(|&v| !vs[v].dummy).collect();
    // The placeholders by where their lines pass; two at one place keep
    // the order they had.
    let mut holders: Vec<usize> = layer.iter().copied().filter(|&v| vs[v].dummy).collect();
    if holders.is_empty() {
        return None;
    }
    holders.sort_by(|&a, &b| lanes[a].0.total_cmp(&lanes[b].0).then(pos[a].cmp(&pos[b])));
    let (k, m) = (boxes.len(), holders.len());
    if k == 0 {
        return Some(holders);
    }
    let lines: usize = boxes
        .iter()
        .map(|&b| vs[b].up.len() + vs[b].down.len())
        .sum();
    let work = k
        .saturating_mul(k)
        .saturating_add(lines)
        .saturating_mul(m + 1);
    if work > MAX_RESEAT_WORK {
        return None;
    }
    // Room `i` is left of lane `i`; the last is right of them all. Each
    // runs from half a gap past the lane before it to half a gap short of
    // its own.
    let from_x = |i: usize| match i {
        0 => f32::NEG_INFINITY,
        _ => lanes[holders[i - 1]].0 + lanes[holders[i - 1]].1 / 2. + gap / 2.,
    };
    let to_x = |i: usize| match holders.get(i) {
        Some(&d) => lanes[d].0 - lanes[d].1 / 2. - gap / 2.,
        None => f32::INFINITY,
    };
    // What box `j` costs in room `i`: the crossings of its lines with the
    // long lines, and how far it would move to stand there.
    let cost: Vec<Vec<(u64, f32)>> = (0..k)
        .map(|j| {
            let b = boxes[j];
            let (at, half) = (x[b], vs[b].width / 2.);
            // Right of no lane first, then of one more with each room.
            let mut crossings: u64 = holders
                .iter()
                .map(|&d| crossings_beside(vs, pos, b, d, sides))
                .sum();
            (0..=m)
                .map(|i| {
                    if i > 0 {
                        let d = holders[i - 1];
                        crossings = crossings + crossings_beside(vs, pos, d, b, sides)
                            - crossings_beside(vs, pos, b, d, sides);
                    }
                    let moved = (from_x(i) - (at - half)).max(at + half - to_x(i));
                    (crossings, moved.max(0.))
                })
                .collect()
        })
        .collect();
    type Cost = (u64, f32);
    const NONE: Cost = (u64::MAX, f32::INFINITY);
    let less = |a: Cost, b: Cost| a.0 < b.0 || (a.0 == b.0 && a.1.total_cmp(&b.1).is_lt());
    // least[j][i]: the least for boxes 0..=j with box j the last in room i,
    // and the first box of that room's run.
    let mut least = vec![vec![(NONE, 0usize); m + 1]; k];
    // upto[j][i]: the least with box j in room i or one before it, and
    // that room.
    let mut upto = vec![vec![(NONE, 0usize); m + 1]; k];
    for j in 0..k {
        for i in 0..=m {
            let room = to_x(i) - from_x(i);
            let (mut run, mut sum): (f32, Cost) = (0., (0, 0.));
            // The run a..=j in room i, growing back from j.
            for a in (0..=j).rev() {
                run += vs[boxes[a]].width + if a < j { gap } else { 0. };
                if run > room {
                    break;
                }
                sum = (sum.0 + cost[a][i].0, sum.1 + cost[a][i].1);
                let before = match (a, i) {
                    (0, _) => (0, 0.),
                    (_, 0) => continue,
                    _ => upto[a - 1][i - 1].0,
                };
                if before == NONE {
                    continue;
                }
                let all = (before.0 + sum.0, before.1 + sum.1);
                if less(all, least[j][i].0) {
                    least[j][i] = (all, a);
                }
            }
            upto[j][i] = match i > 0 && !less(least[j][i].0, upto[j][i - 1].0) {
                true => upto[j][i - 1],
                false => (least[j][i].0, i),
            };
        }
    }
    let (total, mut room) = upto[k - 1][m];
    if total == NONE {
        return None;
    }
    // Back from the last box: which boxes stand in which room.
    let mut room_of = vec![0usize; k];
    let mut j = k;
    while j > 0 {
        let first = least[j - 1][room].1;
        for slot in &mut room_of[first..j] {
            *slot = room;
        }
        j = first;
        if j > 0 {
            room = upto[j - 1][room.checked_sub(1)?].1;
        }
    }
    let mut out = Vec::with_capacity(layer.len());
    let mut next = 0;
    for i in 0..=m {
        while next < k && room_of[next] == i {
            out.push(boxes[next]);
            next += 1;
        }
        if let Some(&d) = holders.get(i) {
            out.push(d);
        }
    }
    (out.len() == layer.len()).then_some(out)
}

/// The positions closest to `wishes` (value, weight), in least squares,
/// that keep each one at least its gap after the one before: isotonic
/// regression by pooling adjacent violators, on positions less the gaps.
fn fit(wishes: &[(f32, f32)], gaps: &[f32]) -> Vec<f32> {
    let mut offset = vec![0f32; wishes.len()];
    for k in 1..wishes.len() {
        offset[k] = offset[k - 1] + gaps[k - 1];
    }
    // Pools of (mean, weight, count).
    let mut pools: Vec<(f32, f32, usize)> = Vec::new();
    for (k, &(want, w)) in wishes.iter().enumerate() {
        pools.push((want - offset[k], w, 1));
        while pools.len() > 1 {
            let (m2, w2, c2) = pools[pools.len() - 1];
            let (m1, w1, c1) = pools[pools.len() - 2];
            if m1 <= m2 {
                break;
            }
            let w = w1 + w2;
            pools.pop();
            if let Some(last) = pools.last_mut() {
                *last = ((m1 * w1 + m2 * w2) / w, w, c1 + c2);
            }
        }
    }
    let mut out = Vec::with_capacity(wishes.len());
    for (mean, _, count) in pools {
        for _ in 0..count {
            out.push(mean + offset[out.len()]);
        }
    }
    out
}
