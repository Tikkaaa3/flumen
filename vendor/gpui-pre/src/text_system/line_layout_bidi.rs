//! Flumen patch (right-to-left text): mixed-direction lines.
//!
//! A platform text system gives a line's glyphs left to right with their x
//! rising (visual order). In a line with right-to-left text (Arabic, Hebrew)
//! their byte indices then fall inside each right-to-left run. Upstream's
//! wrapping, caret and hit-test code walks glyphs assuming byte order, which
//! only holds for left-to-right text. This module serves those calls for
//! lines that are not in byte order; lines that are keep upstream's code,
//! so left-to-right text lays out and paints exactly as before.
//!
//! Wrapping: a mixed line is broken in typing order, each line is shaped on
//! its own (so the platform orders it as Windows would order that line), and
//! the lines are laid end to end in one `LineLayout`. Every wrapped line
//! starts with an invisible marker glyph (a space with no ink) that has the
//! line's first byte index and sits at its left edge, so a `WrapBoundary`
//! still names the line's first byte and its left x, as upstream's callers
//! expect. The paragraph stays left to right: lines are left aligned.

use super::{FontRun, LineLayout, LineWrapper, ShapedGlyph, ShapedRun, WrapBoundary};
use crate::{Pixels, PlatformTextSystem, point, px};
use smallvec::SmallVec;

impl LineLayout {
    /// Whether no glyph's byte index is below the one before it, as in any
    /// line without right-to-left text.
    pub(crate) fn is_byte_ordered(&self) -> bool {
        let mut last = 0;
        self.runs.iter().flat_map(|run| &run.glyphs).all(|glyph| {
            let ordered = glyph.index >= last;
            last = glyph.index;
            ordered
        })
    }
}

/// A cluster as drawn: its first byte, and its left and right x.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Cell {
    pub index: usize,
    pub left: Pixels,
    pub right: Pixels,
}

/// The line's clusters left to right, cut into stretches at the markers
/// that start wrapped lines (and at any other glyph with no width), with
/// the byte where each stretch ends.
fn stretches(layout: &LineLayout) -> Vec<(Vec<Cell>, usize)> {
    let mut cells: Vec<Cell> = Vec::new();
    for glyph in layout.runs.iter().flat_map(|run| &run.glyphs) {
        if cells.last().is_some_and(|cell| cell.index == glyph.index) {
            continue;
        }
        if let Some(cell) = cells.last_mut() {
            cell.right = glyph.position.x;
        }
        cells.push(Cell {
            index: glyph.index,
            left: glyph.position.x,
            right: glyph.position.x,
        });
    }
    if let Some(cell) = cells.last_mut() {
        cell.right = layout.width;
    }
    let mut stretches: Vec<Vec<Cell>> = vec![vec![]];
    for cell in cells {
        if cell.right > cell.left {
            stretches.last_mut().unwrap().push(cell);
        } else if !stretches.last().unwrap().is_empty() {
            stretches.push(vec![]);
        }
    }
    stretches.retain(|cells| !cells.is_empty());
    let starts: Vec<usize> = stretches
        .iter()
        .map(|cells| cells.iter().map(|cell| cell.index).min().unwrap_or(0))
        .collect();
    stretches
        .into_iter()
        .enumerate()
        .map(|(ix, cells)| {
            let first = starts[ix];
            // A stretch ends where the next one in byte order starts.
            let end = starts
                .iter()
                .copied()
                .filter(|start| *start > first)
                .min()
                .unwrap_or(layout.len);
            (cells, end)
        })
        .collect()
}

/// Where a caret at `index` stands in a stretch of clusters (left to
/// right) that covers bytes up to `end`. Between two clusters that touch,
/// it is their shared edge; where the direction changes, it is the trailing
/// edge of the cluster before it in typing order (where it stands after
/// typing that cluster), at the stretch's start the leading edge of the
/// first. A cluster's direction comes from its neighbours in typing order,
/// so a lone right-to-left letter counts as left to right.
fn caret_in(cells: &[Cell], end: usize, index: usize) -> Pixels {
    let mut order: Vec<usize> = (0..cells.len()).collect();
    order.sort_by_key(|&ix| cells[ix].index);
    // The cluster starting at `index`, or the one it falls inside.
    let at = order.partition_point(|&ix| cells[ix].index <= index);
    let next = (index < end).then(|| at.checked_sub(1)).flatten();
    let prev = match next {
        Some(n) if cells[order[n]].index == index => n.checked_sub(1),
        Some(n) => {
            // Inside a cluster: stand at its leading edge.
            return leading(cells, &order, n);
        }
        None => at.checked_sub(1),
    };
    let next = next.filter(|n| cells[order[*n]].index == index);
    match (prev, next) {
        (Some(p), Some(n)) if order[n] == order[p] + 1 => cells[order[n]].left,
        (Some(p), Some(n)) if order[n] + 1 == order[p] => cells[order[n]].right,
        (Some(p), _) => {
            if right_to_left(&order, p) {
                cells[order[p]].left
            } else {
                cells[order[p]].right
            }
        }
        (None, Some(n)) => leading(cells, &order, n),
        (None, None) => px(0.),
    }
}

fn leading(cells: &[Cell], order: &[usize], n: usize) -> Pixels {
    if right_to_left(order, n) {
        cells[order[n]].right
    } else {
        cells[order[n]].left
    }
}

/// Whether the `n`th cluster in typing order runs right to left: its
/// neighbour in typing order stands on the other side of it than in
/// left-to-right text.
fn right_to_left(order: &[usize], n: usize) -> bool {
    let here = order[n];
    if let Some(&before) = n.checked_sub(1).and_then(|p| order.get(p)) {
        if before == here + 1 {
            return true;
        }
        if before + 1 == here {
            return false;
        }
    }
    if let Some(&after) = order.get(n + 1) {
        return after + 1 == here;
    }
    false
}

/// `LineLayout::x_for_index` for a line not in byte order.
pub(crate) fn x_for_index(layout: &LineLayout, index: usize) -> Pixels {
    let stretches = stretches(layout);
    stretches
        .iter()
        .find(|(cells, end)| {
            let start = cells.iter().map(|cell| cell.index).min().unwrap_or(0);
            start <= index && index < *end
        })
        .or(stretches.last())
        .map_or(px(0.), |(cells, end)| caret_in(cells, *end, index))
}

/// `LineLayout::closest_index_for_x` for a line not in byte order: the
/// caret position nearest `x`. Where the direction changes two positions
/// share an x (after "Notes " and after the last Arabic letter both stand
/// at the Arabic word's left edge); then the one that bounds the cluster
/// under `x` wins, as Windows hit-tests it.
pub(crate) fn closest_index_for_x(layout: &LineLayout, x: Pixels) -> usize {
    let mut best = (Pixels::MAX, 0, false);
    for (cells, end) in stretches(layout) {
        // The cluster under `x`, as its first byte and the byte after it.
        let hit = cells
            .iter()
            .find(|cell| cell.left <= x && x < cell.right)
            .map(|cell| {
                let after = cells
                    .iter()
                    .map(|other| other.index)
                    .filter(|other| *other > cell.index)
                    .min()
                    .unwrap_or(end);
                (cell.index, after)
            });
        let indices = cells.iter().map(|cell| cell.index).chain([end]);
        for index in indices {
            let distance = (caret_in(&cells, end, index) - x).abs();
            let bounds_hit = hit.is_some_and(|(first, after)| index == first || index == after);
            let tie = (distance - best.0).abs() < px(0.01);
            if (!tie && distance < best.0) || (tie && bounds_hit && !best.2) {
                best = (distance, index, bounds_hit);
            }
        }
    }
    best.1
}

/// Breaks a line not in byte order to `wrap_width`, in typing order, by
/// the rule upstream's `LineLayout::compute_wrap_boundaries` uses, then
/// lays out each piece on its own and puts the pieces end to end. Returns
/// the new layout and its wrap boundaries, or `None` when the line fits.
pub(crate) fn wrap(
    platform: &dyn PlatformTextSystem,
    text: &str,
    font_size: Pixels,
    runs: &[FontRun],
    unwrapped: &LineLayout,
    wrap_width: Pixels,
    max_lines: Option<usize>,
) -> Option<(LineLayout, SmallVec<[WrapBoundary; 1]>)> {
    // Each cluster's width, in byte order. Glyph x rises left to right, so
    // the gap to the next glyph is a glyph's share of the line.
    let glyphs: Vec<&ShapedGlyph> = unwrapped.runs.iter().flat_map(|run| &run.glyphs).collect();
    let mut clusters: Vec<(usize, Pixels)> = glyphs
        .iter()
        .enumerate()
        .map(|(ix, glyph)| {
            let next = glyphs.get(ix + 1).map_or(unwrapped.width, |g| g.position.x);
            (glyph.index, next - glyph.position.x)
        })
        .collect();
    clusters.sort_by_key(|(index, _)| *index);
    clusters.dedup_by(|b, a| {
        let same = a.0 == b.0;
        if same {
            a.1 += b.1;
        }
        same
    });

    // Line starts, as byte indices, after upstream's rule: break before a
    // word that follows a space, or before any other character that is
    // neither a space nor part of a word; mid-word only when a word alone
    // is wider than the line.
    let mut starts = vec![0usize];
    let mut line_from = 0usize; // index into `clusters` of the current line's start
    let mut candidate: Option<usize> = None;
    let mut first_non_space = false;
    let mut prev_ch = '\0';
    let mut width = px(0.);
    let mut ix = 0;
    while ix < clusters.len() {
        let (index, advance) = clusters[ix];
        let ch = text[index..].chars().next().unwrap_or(' ');
        if ch != '\n' {
            if LineWrapper::is_word_char(ch) {
                if prev_ch == ' ' && ch != ' ' && first_non_space && ix > line_from {
                    candidate = Some(ix);
                }
            } else if ch != ' ' && first_non_space && ix > line_from {
                candidate = Some(ix);
            }
            if ch != ' ' {
                first_non_space = true;
            }
            width += advance;
            if width > wrap_width && ix > line_from {
                if max_lines.is_some_and(|max| starts.len() >= max) {
                    break;
                }
                let at = candidate.take().unwrap_or(ix);
                starts.push(clusters[at].0);
                line_from = at;
                width = clusters[at..=ix].iter().map(|(_, w)| *w).sum();
            }
            prev_ch = ch;
        }
        ix += 1;
    }
    if starts.len() == 1 {
        return None;
    }

    // Each line shaped alone, laid end to end, each but the first led by
    // a marker glyph at its left edge with its first byte.
    let mut layout = LineLayout {
        font_size,
        width: px(0.),
        ascent: unwrapped.ascent,
        descent: unwrapped.descent,
        runs: Vec::new(),
        len: unwrapped.len,
    };
    let mut boundaries = SmallVec::new();
    let paragraph_right_to_left = crate::starts_right_to_left(text);
    for (ix, &start) in starts.iter().enumerate() {
        let end = starts.get(ix + 1).copied().unwrap_or(text.len());
        // The space a line breaks at would stand at a right-to-left line's
        // left edge and push its words in; it goes to the right instead.
        let body = if paragraph_right_to_left && ix + 1 < starts.len() {
            start + text[start..end].trim_end_matches(' ').len()
        } else {
            end
        };
        let mut piece = platform.layout_line_in(
            &text[start..body],
            font_size,
            &clip_runs(runs, start, body),
            paragraph_right_to_left,
        );
        for index in body..end {
            let Some((id, last)) = piece.runs.last().and_then(|run| {
                Some((platform.glyph_for_char(run.font_id, ' ')?, run.font_id))
            }) else {
                break;
            };
            piece.runs.push(ShapedRun {
                font_id: last,
                glyphs: vec![ShapedGlyph {
                    id,
                    position: point(piece.width, px(0.)),
                    index: index - start,
                    is_emoji: false,
                }],
            });
            if let Ok(at) = clusters.binary_search_by_key(&index, |(index, _)| *index) {
                piece.width += clusters[at].1;
            }
        }
        let offset = layout.width;
        if ix > 0 {
            let font_id = piece
                .runs
                .first()
                .map_or_else(|| runs[0].font_id, |run| run.font_id);
            if let Some(space) = platform.glyph_for_char(font_id, ' ') {
                boundaries.push(WrapBoundary {
                    run_ix: layout.runs.len(),
                    glyph_ix: 0,
                });
                layout.runs.push(ShapedRun {
                    font_id,
                    glyphs: vec![ShapedGlyph {
                        id: space,
                        position: point(offset, px(0.)),
                        index: start,
                        is_emoji: false,
                    }],
                });
            } else if !piece.runs.is_empty() {
                boundaries.push(WrapBoundary {
                    run_ix: layout.runs.len(),
                    glyph_ix: 0,
                });
            }
        }
        for mut run in piece.runs {
            for glyph in &mut run.glyphs {
                glyph.index += start;
                glyph.position.x += offset;
            }
            layout.runs.push(run);
        }
        layout.width += piece.width;
        layout.ascent = layout.ascent.max(piece.ascent);
        layout.descent = layout.descent.max(piece.descent);
    }
    Some((layout, boundaries))
}

/// The font runs covering bytes `start..end`, starting at 0.
fn clip_runs(runs: &[FontRun], start: usize, end: usize) -> Vec<FontRun> {
    let mut clipped = Vec::new();
    let mut at = 0;
    for run in runs {
        let (from, to) = (at.max(start), (at + run.len).min(end));
        if from < to {
            clipped.push(FontRun {
                len: to - from,
                font_id: run.font_id,
            });
        }
        at += run.len;
    }
    clipped
}

// Its tests are in the app, crates/flumen/src/rows.rs: this crate's own
// test build needs files its package does not ship.
