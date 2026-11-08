//! Where block rows go on screen. M2b adds a `Pages` variant here, and
//! nothing outside this file matches on `Surface`.

use std::ops::Range;
use std::rc::Rc;

use focus_model::{BlockId, Marker};
use gpui::{Bounds, Pixels, Point, point, px, size};

use super::layout::{Affinity, BlockLayout, BlockStyle};

pub const CARET_WIDTH: Pixels = px(1.5);
const CHECKBOX: Pixels = px(14.);
/// How far a selection reaches past a row it continues from, so a selected
/// line break or empty block shows.
const BREAK_WIDTH: Pixels = px(6.);

pub enum Surface {
    /// One continuous column of `width`, starting `top` below the frame's
    /// origin.
    Column { width: Pixels, top: Pixels },
}

/// What a frame knows about a block's size.
#[derive(Clone)]
pub enum Metrics {
    Measured(Rc<BlockLayout>),
    /// Not shaped yet. `height` is a guess at the text's height.
    Estimated {
        style: BlockStyle,
        height: Pixels,
    },
}

/// A block as one frame sees it.
pub struct Placed {
    pub id: BlockId,
    pub metrics: Metrics,
    pub marker: Marker,
}

impl Placed {
    pub fn layout(&self) -> Option<&Rc<BlockLayout>> {
        match &self.metrics {
            Metrics::Measured(layout) => Some(layout),
            Metrics::Estimated { .. } => None,
        }
    }

    pub fn style(&self) -> &BlockStyle {
        match &self.metrics {
            Metrics::Measured(layout) => &layout.style,
            Metrics::Estimated { style, .. } => style,
        }
    }

    fn text_height(&self) -> Pixels {
        match &self.metrics {
            Metrics::Measured(layout) => layout.text_height(),
            Metrics::Estimated { height, .. } => *height,
        }
    }
}

/// Rows of one block that sit together on screen. In a column each block is
/// one piece. A surface that cuts blocks makes several pieces of one block,
/// so every query below loops over pieces. An estimated block's piece has
/// no rows.
#[derive(Clone, PartialEq, Debug)]
pub struct Piece {
    pub block: usize,
    pub rows: Range<usize>,
    /// The top-left of the first row's line box, at the block's left edge,
    /// in frame coordinates.
    pub origin: Point<Pixels>,
    pub height: Pixels,
}

/// One placement of the whole document.
pub struct Frame {
    pub blocks: Vec<Placed>,
    /// In flow order, which is also top to bottom.
    pub pieces: Vec<Piece>,
    pub width: Pixels,
    pub height: Pixels,
}

/// A caret position by block index, as the frame knows blocks.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Spot {
    pub block: usize,
    pub offset: u32,
}

impl Surface {
    pub fn place(&self, blocks: Vec<Placed>) -> Frame {
        match self {
            Surface::Column { width, top } => {
                let mut y = *top;
                let mut pieces = Vec::with_capacity(blocks.len());
                for (ix, placed) in blocks.iter().enumerate() {
                    let style = placed.style();
                    y += style.before + style.pad;
                    let height = placed.text_height();
                    pieces.push(Piece {
                        block: ix,
                        rows: 0..placed.layout().map_or(0, |layout| layout.rows().len()),
                        origin: point(px(0.), y),
                        height,
                    });
                    y += height + style.pad;
                }
                Frame {
                    blocks,
                    pieces,
                    width: *width,
                    height: y + *top,
                }
            }
        }
    }
}

impl Frame {
    pub fn pieces_of(&self, block: usize) -> impl Iterator<Item = &Piece> + '_ {
        let first = self.pieces.partition_point(|piece| piece.block < block);
        self.pieces[first..]
            .iter()
            .take_while(move |piece| piece.block == block)
    }

    /// The top of a block's first row, which scroll anchors measure from.
    pub fn text_top(&self, block: usize) -> Option<Pixels> {
        self.pieces_of(block).next().map(|piece| piece.origin.y)
    }

    /// The block whose span, its space above included, holds `y`, and how
    /// far `y` is below that block's text top.
    pub fn anchor_at(&self, y: Pixels) -> (usize, Pixels) {
        let piece = self
            .pieces
            .iter()
            .rev()
            .find(|piece| {
                let style = self.blocks[piece.block].style();
                piece.origin.y - style.before - style.pad <= y
            })
            .or(self.pieces.first());
        match piece {
            Some(piece) => (piece.block, y - piece.origin.y),
            None => (0, y),
        }
    }

    /// The top-left of `row`'s text, from the piece that holds it.
    fn row_origin(&self, block: usize, row: usize) -> Option<Point<Pixels>> {
        let layout = self.blocks.get(block)?.layout()?;
        let piece = self
            .pieces_of(block)
            .find(|piece| piece.rows.contains(&row))?;
        Some(point(
            piece.origin.x + layout.style.inset,
            piece.origin.y + layout.line_height() * (row - piece.rows.start) as f32,
        ))
    }

    pub fn caret_rect(&self, at: Spot, affinity: Affinity) -> Option<Bounds<Pixels>> {
        let layout = self.blocks.get(at.block)?.layout()?;
        let row = layout.row_of(at.offset, affinity);
        let origin = self.row_origin(at.block, row)?;
        Some(Bounds::new(
            point(origin.x + layout.x_for(row, at.offset), origin.y),
            size(CARET_WIDTH, layout.line_height()),
        ))
    }

    /// One rectangle per selected row fragment, top to bottom.
    pub fn selection_rects(&self, start: Spot, end: Spot) -> Vec<Bounds<Pixels>> {
        let mut rects = vec![];
        for piece in &self.pieces {
            if piece.block < start.block || piece.block > end.block {
                continue;
            }
            let Some(layout) = self.blocks[piece.block].layout() else {
                continue;
            };
            let from = if piece.block == start.block {
                start.offset
            } else {
                0
            };
            let to = if piece.block == end.block {
                end.offset
            } else {
                u32::MAX
            };
            for row in piece.rows.clone() {
                let bytes = &layout.rows()[row].bytes;
                let lo = from.max(bytes.start);
                let hi = to.min(bytes.end);
                let continues = to > bytes.end;
                if lo > hi || (lo == hi && !continues) || from > bytes.end {
                    continue;
                }
                let origin = point(
                    piece.origin.x + layout.style.inset,
                    piece.origin.y + layout.line_height() * (row - piece.rows.start) as f32,
                );
                let left = layout.x_for(row, lo);
                let right = layout.x_for(row, hi) + if continues { BREAK_WIDTH } else { px(0.) };
                rects.push(Bounds::new(
                    point(origin.x + left, origin.y),
                    size(right - left, layout.line_height()),
                ));
            }
        }
        rects
    }

    /// The caret position nearest a frame point: the row under it, or the
    /// nearest measured row when it falls between or beyond pieces.
    pub fn hit(&self, at: Point<Pixels>) -> Option<(Spot, Affinity)> {
        let mut best: Option<(&Piece, &BlockLayout, usize, Pixels)> = None;
        for piece in &self.pieces {
            let Some(layout) = self.blocks[piece.block].layout() else {
                continue;
            };
            let top = piece.origin.y;
            if piece.rows.is_empty() {
                continue;
            }
            let height = layout.line_height();
            let bottom = top + piece.height;
            let (row, distance) = if at.y < top {
                (piece.rows.start, top - at.y)
            } else if at.y >= bottom {
                (piece.rows.end - 1, at.y - bottom)
            } else {
                let ix = ((at.y - top) / height).floor() as usize;
                (piece.rows.start + ix.min(piece.rows.len() - 1), px(0.))
            };
            if best.is_none_or(|(_, _, _, d)| distance < d) {
                best = Some((piece, layout, row, distance));
            }
            if top > at.y {
                break;
            }
        }
        let (piece, layout, row, _) = best?;
        let x = at.x - piece.origin.x - layout.style.inset;
        let (offset, affinity) = layout.offset_at(row, x);
        Some((
            Spot {
                block: piece.block,
                offset,
            },
            affinity,
        ))
    }

    /// The checkbox of a checklist block, on its first row.
    pub fn checkbox(&self, block: usize) -> Option<Bounds<Pixels>> {
        let placed = self.blocks.get(block)?;
        if !matches!(placed.marker, Marker::Check { .. }) {
            return None;
        }
        let piece = self.pieces_of(block).find(|piece| piece.rows.start == 0)?;
        let height = placed.style().line_height;
        Some(Bounds::new(
            point(
                piece.origin.x + px(4.),
                piece.origin.y + (height - CHECKBOX) / 2.,
            ),
            size(CHECKBOX, CHECKBOX),
        ))
    }

    /// The checklist block whose checkbox is at `at`, with a little slack.
    pub fn checkbox_at(&self, at: Point<Pixels>) -> Option<usize> {
        let piece = self
            .pieces
            .iter()
            .rev()
            .find(|piece| piece.rows.start == 0 && piece.origin.y <= at.y + CHECKBOX)?;
        self.checkbox(piece.block)
            .filter(|bounds| bounds.dilate(px(3.)).contains(&at))
            .map(|_| piece.block)
    }

    /// The pieces that overlap `top..bottom`, measured or not.
    pub fn visible(&self, top: Pixels, bottom: Pixels) -> impl Iterator<Item = &Piece> + '_ {
        self.pieces.iter().filter(move |piece| {
            let pad = self.blocks[piece.block].style().pad;
            piece.origin.y + piece.height + pad >= top && piece.origin.y - pad <= bottom
        })
    }

    pub fn index_of(&self, id: BlockId) -> Option<usize> {
        self.blocks.iter().position(|placed| placed.id == id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::layout::Row;
    use focus_model::BlockKind;

    fn id(n: u8) -> BlockId {
        BlockId::from_bytes(&[n; 16]).unwrap()
    }

    /// Rows of ten pixels per byte, wrapped at the given byte offsets.
    fn layout(kind: BlockKind, len: u32, wraps: &[u32]) -> Metrics {
        let mut starts = vec![0];
        starts.extend_from_slice(wraps);
        let rows = starts
            .iter()
            .enumerate()
            .map(|(ix, &start)| {
                let end = starts.get(ix + 1).copied().unwrap_or(len);
                Row {
                    line: 0,
                    bytes: start..end,
                    stops: (start..=end)
                        .map(|b| (b, px(10. * (b - start) as f32)))
                        .collect(),
                }
            })
            .collect();
        Metrics::Measured(Rc::new(BlockLayout::from_rows(rows, BlockStyle::of(kind))))
    }

    fn column(blocks: Vec<(u8, Metrics, Marker)>) -> Frame {
        Surface::Column {
            width: px(300.),
            top: px(10.),
        }
        .place(
            blocks
                .into_iter()
                .map(|(n, metrics, marker)| Placed {
                    id: id(n),
                    metrics,
                    marker,
                })
                .collect(),
        )
    }

    /// A paragraph of 6 bytes wrapped at 3, an empty checklist item, and a
    /// paragraph of 2 bytes. Paragraph rows are 26 px with 8 px before;
    /// list rows are 26 px with 4 px before and a 28 px inset.
    fn frame() -> Frame {
        column(vec![
            (1, layout(BlockKind::Paragraph, 6, &[3]), Marker::None),
            (
                2,
                layout(BlockKind::Check { done: false }, 0, &[]),
                Marker::Check { done: false },
            ),
            (3, layout(BlockKind::Paragraph, 2, &[]), Marker::None),
        ])
    }

    fn spot(block: usize, offset: u32) -> Spot {
        Spot { block, offset }
    }

    #[test]
    fn a_column_stacks_one_piece_per_block() {
        let frame = frame();
        assert_eq!(
            frame.pieces,
            vec![
                Piece {
                    block: 0,
                    rows: 0..2,
                    origin: point(px(0.), px(18.)),
                    height: px(52.),
                },
                Piece {
                    block: 1,
                    rows: 0..1,
                    origin: point(px(0.), px(74.)),
                    height: px(26.),
                },
                Piece {
                    block: 2,
                    rows: 0..1,
                    origin: point(px(0.), px(108.)),
                    height: px(26.),
                },
            ]
        );
        assert_eq!(frame.height, px(144.), "last row end plus the top margin");
    }

    #[test]
    fn an_estimated_block_takes_its_guess_and_answers_no_queries() {
        let frame = column(vec![
            (1, layout(BlockKind::Paragraph, 2, &[]), Marker::None),
            (
                2,
                Metrics::Estimated {
                    style: BlockStyle::of(BlockKind::Paragraph),
                    height: px(78.),
                },
                Marker::None,
            ),
            (3, layout(BlockKind::Paragraph, 2, &[]), Marker::None),
        ]);
        let tops: Vec<(Range<usize>, Pixels)> = frame
            .pieces
            .iter()
            .map(|piece| (piece.rows.clone(), piece.origin.y))
            .collect();
        assert_eq!(
            tops,
            vec![(0..1, px(18.)), (0..0, px(52.)), (0..1, px(138.))],
            "the guess pushes the next block down"
        );
        assert_eq!(frame.caret_rect(spot(1, 0), Affinity::Downstream), None);
        assert_eq!(
            frame.hit(point(px(25.), px(80.))),
            Some((spot(0, 2), Affinity::Downstream)),
            "a point over a guess goes to the nearest measured row"
        );
    }

    #[test]
    fn anchors_name_the_block_whose_span_holds_a_point() {
        let frame = frame();
        assert_eq!(
            frame.anchor_at(px(0.)),
            (0, px(-18.)),
            "above the first block"
        );
        assert_eq!(frame.anchor_at(px(60.)), (0, px(42.)));
        assert_eq!(
            frame.anchor_at(px(71.)),
            (1, px(-3.)),
            "in the space above a block"
        );
        assert_eq!(frame.anchor_at(px(500.)), (2, px(392.)));
        assert_eq!(frame.text_top(1), Some(px(74.)));
    }

    #[test]
    fn carets_sit_on_their_row_and_side_of_a_wrap() {
        let frame = frame();
        let rect = |s, a| frame.caret_rect(s, a).map(|b| (b.origin.x, b.origin.y));
        assert_eq!(
            rect(spot(0, 1), Affinity::Downstream),
            Some((px(10.), px(18.)))
        );
        assert_eq!(
            rect(spot(0, 3), Affinity::Downstream),
            Some((px(0.), px(44.)))
        );
        assert_eq!(
            rect(spot(0, 3), Affinity::Upstream),
            Some((px(30.), px(18.)))
        );
        assert_eq!(
            rect(spot(1, 0), Affinity::Downstream),
            Some((px(28.), px(74.))),
            "after the checkbox inset"
        );
        assert_eq!(rect(spot(5, 0), Affinity::Downstream), None, "no block");
    }

    #[test]
    fn hits_find_the_nearest_row() {
        let frame = frame();
        let hit = |x: f32, y: f32| frame.hit(point(px(x), px(y)));
        assert_eq!(hit(12., 20.), Some((spot(0, 1), Affinity::Downstream)));
        assert_eq!(hit(500., 20.), Some((spot(0, 3), Affinity::Upstream)));
        assert_eq!(hit(500., 50.), Some((spot(0, 6), Affinity::Downstream)));
        assert_eq!(
            hit(0., 0.),
            Some((spot(0, 0), Affinity::Downstream)),
            "above everything"
        );
        assert_eq!(
            hit(100., 73.),
            Some((spot(1, 0), Affinity::Downstream)),
            "in the gap above a block"
        );
        assert_eq!(
            hit(25., 900.),
            Some((spot(2, 2), Affinity::Downstream)),
            "below everything"
        );
    }

    #[test]
    fn selections_cover_each_row_and_mark_breaks() {
        let frame = frame();
        let rects: Vec<(f32, f32, f32)> = frame
            .selection_rects(spot(0, 2), spot(2, 1))
            .iter()
            .map(|b| (b.origin.x.into(), b.origin.y.into(), b.size.width.into()))
            .collect();
        assert_eq!(
            rects,
            vec![
                (20., 18., 16.),
                (0., 44., 36.),
                (28., 74., 6.),
                (0., 108., 10.),
            ],
            "the wrap and both block ends reach past their row"
        );
        assert_eq!(
            frame.selection_rects(spot(0, 4), spot(0, 4)),
            vec![],
            "an empty selection"
        );
    }

    #[test]
    fn checkboxes_hit_on_their_first_row() {
        let frame = frame();
        assert_eq!(frame.checkbox_at(point(px(10.), px(86.))), Some(1));
        assert_eq!(
            frame.checkbox_at(point(px(10.), px(78.))),
            Some(1),
            "just above the box"
        );
        assert_eq!(
            frame.checkbox_at(point(px(60.), px(86.))),
            None,
            "on the text"
        );
        assert_eq!(
            frame.checkbox_at(point(px(10.), px(20.))),
            None,
            "a paragraph"
        );
    }
}
