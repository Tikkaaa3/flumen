//! Where block rows go on A4 sheets, and the one mapping from page units to
//! the window. Nothing outside this file knows the sheet size, the margins,
//! the gap, the desk, or the zoom.

use std::fmt;
use std::num::NonZeroUsize;
use std::ops::Range;
use std::rc::Rc;

use focus_model::{BlockId, Marker};
use gpui::{
    Bounds, ContentMask, Corners, Hsla, Path, PathVertex, Pixels, Point, ShapedLine, SharedString,
    Size, TextRun, Window, black, fill, font, point, px, size,
};

use super::layout::{Affinity, BlockLayout, BlockStyle, label_ink};
use super::painter::{self, Ink, Place};
use crate::platform::UI_FONT;
use crate::theme::Theme;

/// Screen pixels, so the caret stays visible on a shrunk page.
const CARET_WIDTH: Pixels = px(1.5);
const CHECKBOX: Pixels = px(14.);
/// How far a selection reaches past a row it continues from, so a selected
/// line break or empty block shows.
const BREAK_WIDTH: Pixels = px(6.);
const PANEL_RADIUS: Pixels = px(6.);
/// The least desk that shows left and right of the sheet, in screen pixels.
const DESK_SIDE: Pixels = px(16.);
/// The zoom moves in steps of 1/40, so a resize drag rasterizes glyphs at a
/// bounded set of sizes.
const ZOOM_STEPS: f32 = 40.;
/// Room kept between a revealed caret and the viewport edge, in screen
/// pixels.
const REVEAL_MARGIN: Pixels = px(24.);

/// A sheet and its margins, in page units: 1 unit is 1 CSS px at 96 dpi.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Paper {
    size: Size<Pixels>,
    /// The same on all four sides.
    margin: Pixels,
    /// Desk between two sheets.
    gap: Pixels,
    /// Desk above the first sheet and below the last.
    desk: Pixels,
}

/// 210 x 297 mm with 20 mm margins, rounded to whole units.
const A4: Paper = Paper {
    size: Size {
        width: px(794.),
        height: px(1123.),
    },
    margin: px(76.),
    gap: px(24.),
    desk: px(24.),
};

impl Paper {
    fn top(&self, page: usize) -> Pixels {
        self.desk + (self.size.height + self.gap) * page as f32
    }

    fn content_top(&self, page: usize) -> Pixels {
        self.top(page) + self.margin
    }

    fn content_bottom(&self, page: usize) -> Pixels {
        self.top(page) + self.size.height - self.margin
    }

    fn text_width(&self) -> Pixels {
        self.size.width - self.margin * 2.
    }

    fn sheet(&self, page: usize) -> Bounds<Pixels> {
        Bounds::new(point(px(0.), self.top(page)), self.size)
    }

    /// The page whose sheet, or the gap below it, holds `y`.
    fn page_at(&self, y: Pixels, pages: usize) -> usize {
        let page = ((y - self.desk) / (self.size.height + self.gap)).floor();
        (page.max(0.) as usize).min(pages.saturating_sub(1))
    }

    /// The page whose sheet holds `y`, or the page after the gap that
    /// holds it.
    fn page_or_next(&self, y: Pixels, pages: usize) -> usize {
        self.page_at(y + self.gap, pages)
    }
}

pub struct Surface {
    paper: Paper,
}

impl Surface {
    pub fn a4() -> Surface {
        Surface { paper: A4 }
    }

    /// The width every block is shaped at.
    pub fn text_width(&self) -> Pixels {
        self.paper.text_width()
    }

    /// The mapping for a viewport: the largest zoom up to 1 that fits the
    /// sheet with `DESK_SIDE` on both sides, in 1/40 steps, at the top.
    pub fn view(&self, viewport: Bounds<Pixels>) -> ViewMap {
        let fit = (viewport.size.width - DESK_SIDE * 2.) / self.paper.size.width;
        let zoom = ((fit.min(1.) * ZOOM_STEPS).floor() / ZOOM_STEPS).max(1. / ZOOM_STEPS);
        ViewMap {
            viewport,
            zoom,
            width: self.paper.size.width,
            top: px(0.),
        }
    }

    /// Breaks every block's rows onto sheets, line by line. A row fits when
    /// its line box fits, plus `before` and `pad` when it is the block's
    /// first row and `pad` when it is the last. `before` collapses at a
    /// sheet top.
    pub fn place(&self, blocks: Vec<Placed>) -> Frame {
        let paper = self.paper;
        let mut pieces = Vec::with_capacity(blocks.len() + blocks.len() / 4);
        let mut page = 0;
        let mut y = paper.content_top(0);
        let mut at_top = true;
        let mut frontier = None;
        for (ix, placed) in blocks.iter().enumerate() {
            if frontier.is_none() && matches!(placed.metrics, Metrics::Estimated { .. }) {
                frontier = Some((ix, y));
            }
            let style = placed.style();
            let height = style.line_height;
            let count = placed.rows();
            let mut start = 0;
            let mut top = None;
            for row in 0..count {
                let mut above = if row == 0 {
                    (if at_top { px(0.) } else { style.before }) + style.pad
                } else {
                    px(0.)
                };
                let below = if row + 1 == count { style.pad } else { px(0.) };
                if !at_top && y + above + height + below > paper.content_bottom(page) {
                    if let Some(origin) = top.take() {
                        pieces.push(Piece {
                            block: ix,
                            page,
                            rows: start..row,
                            origin,
                        });
                    }
                    page += 1;
                    y = paper.content_top(page);
                    start = row;
                    above = if row == 0 { style.pad } else { px(0.) };
                }
                y += above;
                top.get_or_insert(point(paper.margin, y));
                y += height + below;
                at_top = false;
            }
            if let Some(origin) = top {
                pieces.push(Piece {
                    block: ix,
                    page,
                    rows: start..count,
                    origin,
                });
            }
        }
        let pages = page + 1;
        Frame {
            blocks,
            pieces,
            paper,
            pages,
            height: paper.top(pages - 1) + paper.size.height + paper.desk,
            frontier,
        }
    }
}

/// What a frame knows about a block's size.
#[derive(Clone)]
pub enum Metrics {
    Measured(Rc<BlockLayout>),
    /// Shaped before, but its text changed since. Placed with the old row
    /// count until it is shaped again.
    Stale {
        style: BlockStyle,
        rows: NonZeroUsize,
    },
    /// Never shaped. The row count is a guess.
    Estimated {
        style: BlockStyle,
        rows: NonZeroUsize,
    },
}

/// A block as one frame sees it.
pub struct Placed {
    pub id: BlockId,
    pub metrics: Metrics,
    pub marker: Marker,
}

impl Placed {
    fn layout(&self) -> Option<&Rc<BlockLayout>> {
        match &self.metrics {
            Metrics::Measured(layout) => Some(layout),
            Metrics::Stale { .. } | Metrics::Estimated { .. } => None,
        }
    }

    fn style(&self) -> &BlockStyle {
        match &self.metrics {
            Metrics::Measured(layout) => &layout.style,
            Metrics::Stale { style, .. } | Metrics::Estimated { style, .. } => style,
        }
    }

    /// Real rows, or the guess a stale or estimated block is placed with.
    fn rows(&self) -> usize {
        match &self.metrics {
            Metrics::Measured(layout) => layout.rows().len(),
            Metrics::Stale { rows, .. } | Metrics::Estimated { rows, .. } => rows.get(),
        }
    }
}

/// Rows of one block that sit together on one sheet. A block cut by a page
/// break has a piece on each sheet. The rows of a stale or estimated block
/// are its guess.
#[derive(Clone, PartialEq, Debug)]
struct Piece {
    block: usize,
    page: usize,
    rows: Range<usize>,
    /// The top-left of the first row's line box, at the block's left edge.
    origin: Point<Pixels>,
}

/// One placement of the whole document on sheets, in page units. x = 0 is
/// the sheet's left edge and y = 0 the top of the desk above the first
/// sheet.
pub struct Frame {
    blocks: Vec<Placed>,
    /// In flow order, which is also top to bottom.
    pieces: Vec<Piece>,
    paper: Paper,
    pages: usize,
    height: Pixels,
    /// The first block that was never measured, and the y where its space
    /// begins. A stale block doesn't count.
    frontier: Option<(usize, Pixels)>,
}

/// A measured row on a sheet: its piece, its block's layout, its index in
/// that layout, and its line box from the text's left edge to the row's
/// end.
type SheetRow<'a> = (&'a Piece, &'a BlockLayout, usize, Bounds<Pixels>);

/// A caret position by block index, as the frame knows blocks.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Spot {
    pub block: usize,
    pub offset: u32,
}

/// A point in page units. Only `ViewMap` makes one from a window point.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct PagePoint(Point<Pixels>);

impl PagePoint {
    pub fn offset(self, by: [f32; 2]) -> PagePoint {
        PagePoint(point(self.0.x + px(by[0]), self.0.y + px(by[1])))
    }

    /// How far this point is from `origin`, as a stroke stores it.
    pub fn from(self, origin: PagePoint) -> [f32; 2] {
        [
            f32::from(self.0.x - origin.0.x),
            f32::from(self.0.y - origin.0.y),
        ]
    }

    #[cfg(test)]
    pub fn new(x: f32, y: f32) -> PagePoint {
        PagePoint(point(px(x), px(y)))
    }
}

/// A rectangle in page units. Only `ViewMap` turns one into window pixels.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct PageRect(Bounds<Pixels>);

impl PageRect {
    /// The smallest rectangle holding every point, or `None` for none.
    pub fn around(points: impl IntoIterator<Item = PagePoint>) -> Option<PageRect> {
        let mut points = points.into_iter();
        let first = points.next()?.0;
        let (mut min, mut max) = (first, first);
        for PagePoint(p) in points {
            min = point(min.x.min(p.x), min.y.min(p.y));
            max = point(max.x.max(p.x), max.y.max(p.y));
        }
        Some(PageRect(Bounds::from_corners(min, max)))
    }

    pub fn origin(self) -> PagePoint {
        PagePoint(self.0.origin)
    }

    /// This rectangle with `by` more on every side.
    pub fn grow(self, by: f32) -> PageRect {
        PageRect(self.0.dilate(px(by)))
    }

    pub fn contains(self, at: PagePoint) -> bool {
        self.0.contains(&at.0)
    }
}

/// What a stroke attaches to, by block index.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum InkSpot {
    /// Follows the character at the spot.
    Text(Spot),
    /// Follows the row that holds the spot, beside the text area.
    Margin(Spot),
}

/// Where an anchor resolves in one frame: the sheet its ink is clipped to
/// and the origin its points are measured from.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct InkOrigin {
    pub page: usize,
    pub at: PagePoint,
}

/// The scroll position. `Row` puts the viewport top `dy` below the line-box
/// top of the block's visual row `row`, so it means the same thing in any
/// piece of a block, and estimates replaced above it never move it.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum ScrollAnchor {
    /// The top of the frame, where a document opens.
    Start,
    Row {
        block: BlockId,
        row: usize,
        dy: Pixels,
    },
}

/// Where PageUp or PageDown puts the caret.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Landing {
    At(Spot, Affinity),
    /// The target is above the first row.
    Start,
    /// The target is below the last row.
    End,
    /// The row nearest the target belongs to a block that isn't measured.
    /// Shape it, place again, and ask again.
    Measure(usize),
}

/// The page the page indicator shows. The count is known once every block
/// is measured.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct PageNumber {
    /// From 0.
    pub page: usize,
    of: Option<usize>,
}

impl fmt::Display for PageNumber {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.of {
            Some(pages) => write!(f, "Page {} of {}", self.page + 1, pages),
            None => write!(f, "Page {}", self.page + 1),
        }
    }
}

/// A stroke resolved for one frame: its sheet, its anchor's origin, and its
/// path at zoom 1 in page units from that origin. Painted in the order
/// given, over the sheet's text and clipped to the sheet.
pub struct PlacedInk {
    pub page: usize,
    pub origin: PagePoint,
    pub path: Rc<Path<Pixels>>,
    pub color: Hsla,
}

/// What the frame paints on top of the text.
pub struct Overlay {
    pub caret: Option<(Spot, Affinity)>,
    pub selection: Option<(Spot, Spot)>,
    /// The IME composition, inside one block.
    pub composition: Option<(usize, Range<u32>)>,
}

impl Frame {
    pub fn len(&self) -> usize {
        self.blocks.len()
    }

    pub fn id(&self, block: usize) -> BlockId {
        self.blocks[block].id
    }

    pub fn index_of(&self, id: BlockId) -> Option<usize> {
        self.blocks.iter().position(|placed| placed.id == id)
    }

    pub fn layout(&self, block: usize) -> Option<&Rc<BlockLayout>> {
        self.blocks.get(block)?.layout()
    }

    pub fn height(&self) -> Pixels {
        self.height
    }

    pub fn pages(&self) -> usize {
        self.pages
    }

    pub fn frontier(&self) -> Option<usize> {
        self.frontier.map(|(block, _)| block)
    }

    /// Whether every block is measured and none is stale, so every break
    /// and the page count are final.
    pub fn measured(&self) -> bool {
        self.blocks.iter().all(|placed| placed.layout().is_some())
    }

    /// The page under the view's centre line. A centre in a gap counts as
    /// the page below it.
    pub fn page_number(&self, view: &ViewMap) -> PageNumber {
        let centre = view.top + view.height() / 2.;
        PageNumber {
            page: self.paper.page_or_next(centre, self.pages),
            of: self.measured().then_some(self.pages),
        }
    }

    /// Where each page's text starts: the block and the byte offset of the
    /// page's first row. `None` until every block is measured.
    pub fn page_starts(&self) -> Option<Vec<Spot>> {
        if !self.measured() {
            return None;
        }
        let mut starts: Vec<Spot> = vec![];
        for piece in &self.pieces {
            if starts.len() > piece.page {
                continue;
            }
            let layout = self.blocks[piece.block].layout()?;
            starts.push(Spot {
                block: piece.block,
                offset: layout.rows()[piece.rows.start].bytes.start,
            });
        }
        Some(starts)
    }

    /// The page a caret is drawn on, from 0.
    pub fn page_of(&self, at: Spot, affinity: Affinity) -> Option<usize> {
        let row = self
            .blocks
            .get(at.block)?
            .layout()?
            .row_of(at.offset, affinity);
        self.pieces_of(at.block)
            .find(|piece| piece.rows.contains(&row))
            .map(|piece| piece.page)
    }

    /// Whether a block sits above the frontier, so its place is final.
    fn settled_block(&self, block: usize) -> bool {
        self.frontier.is_none_or(|(frontier, _)| block < frontier)
    }

    /// The y above which every break is final.
    pub fn settled(&self) -> Pixels {
        self.frontier.map_or(self.height, |(_, y)| y)
    }

    /// The top that shows as much of `desired` as the settle rule allows:
    /// the view's bottom never goes below `settled`.
    pub fn settle(&self, desired: Pixels, height: Pixels) -> Pixels {
        desired.min(self.settled() - height).max(px(0.))
    }

    /// The stale blocks with a piece in `top..bottom`.
    pub fn stale_in(&self, top: Pixels, bottom: Pixels) -> Vec<usize> {
        let mut blocks: Vec<usize> = self
            .visible(top, bottom)
            .map(|piece| piece.block)
            .filter(|&ix| matches!(self.blocks[ix].metrics, Metrics::Stale { .. }))
            .collect();
        blocks.dedup();
        blocks
    }

    /// The blocks with a piece in `top..bottom` that are not measured.
    pub fn unmeasured_in(&self, top: Pixels, bottom: Pixels) -> Vec<usize> {
        let mut blocks: Vec<usize> = self
            .visible(top, bottom)
            .map(|piece| piece.block)
            .filter(|&ix| self.blocks[ix].layout().is_none())
            .collect();
        blocks.dedup();
        blocks
    }

    fn pieces_of(&self, block: usize) -> impl Iterator<Item = &Piece> + '_ {
        let first = self.pieces.partition_point(|piece| piece.block < block);
        self.pieces[first..]
            .iter()
            .take_while(move |piece| piece.block == block)
    }

    fn line_height(&self, piece: &Piece) -> Pixels {
        self.blocks[piece.block].style().line_height
    }

    fn piece_height(&self, piece: &Piece) -> Pixels {
        self.line_height(piece) * piece.rows.len() as f32
    }

    /// The pieces that overlap `top..bottom`, with a code block's padding.
    fn visible(&self, top: Pixels, bottom: Pixels) -> impl Iterator<Item = &Piece> + '_ {
        let first = self.pieces.partition_point(|piece| {
            let pad = self.blocks[piece.block].style().pad;
            piece.origin.y + self.piece_height(piece) + pad < top
        });
        self.pieces[first..].iter().take_while(move |piece| {
            piece.origin.y - self.blocks[piece.block].style().pad <= bottom
        })
    }

    /// The top of `row` of `block`, from the piece that holds it. A row
    /// past the block's end resolves on its last row.
    fn row_top(&self, block: usize, row: usize) -> Option<Pixels> {
        let height = self.blocks.get(block)?.style().line_height;
        let mut last = None;
        for piece in self.pieces_of(block) {
            if piece.rows.contains(&row) {
                return Some(piece.origin.y + height * (row - piece.rows.start) as f32);
            }
            last = Some(piece);
        }
        let piece = last?;
        Some(piece.origin.y + height * (piece.rows.len() - 1) as f32)
    }

    /// The anchor that resolves to `y`: the last row in flow order whose top
    /// is at or above `y`, or the first row when `y` is above every row. So
    /// a `y` in a margin, a gap, or the space above a block belongs to the
    /// row above it.
    pub fn capture(&self, y: Pixels) -> ScrollAnchor {
        if y <= px(0.) {
            return ScrollAnchor::Start;
        }
        let after = self.pieces.partition_point(|piece| piece.origin.y <= y);
        let Some(piece) = self.pieces.get(after.saturating_sub(1)) else {
            return ScrollAnchor::Start;
        };
        let height = self.line_height(piece);
        let below = ((y - piece.origin.y) / height).floor().max(0.) as usize;
        let k = below.min(piece.rows.len() - 1);
        ScrollAnchor::Row {
            block: self.blocks[piece.block].id,
            row: piece.rows.start + k,
            dy: y - (piece.origin.y + height * k as f32),
        }
    }

    /// The viewport top an anchor names, or `None` when its block is gone.
    pub fn resolve(&self, anchor: ScrollAnchor) -> Option<Pixels> {
        match anchor {
            ScrollAnchor::Start => Some(px(0.)),
            ScrollAnchor::Row { block, row, dy } => {
                Some(self.row_top(self.index_of(block)?, row)? + dy)
            }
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

    fn caret_bounds(&self, at: Spot, affinity: Affinity) -> Option<Bounds<Pixels>> {
        let layout = self.blocks.get(at.block)?.layout()?;
        let row = layout.row_of(at.offset, affinity);
        let origin = self.row_origin(at.block, row)?;
        Some(Bounds::new(
            point(origin.x + layout.x_for(row, at.offset), origin.y),
            size(CARET_WIDTH, layout.line_height()),
        ))
    }

    pub fn caret_rect(&self, at: Spot, affinity: Affinity) -> Option<PageRect> {
        self.caret_bounds(at, affinity).map(PageRect)
    }

    /// The box around a range's carets, for the IME candidate window. It
    /// spans a page gap when the range crosses a break.
    pub fn range_bounds(&self, start: Spot, end: Option<Spot>) -> Option<PageRect> {
        let start = self.caret_bounds(start, Affinity::Downstream)?;
        let end = end
            .and_then(|end| self.caret_bounds(end, Affinity::Upstream))
            .unwrap_or(start);
        let left = start.left().min(end.left());
        let right = start.left().max(end.left()).max(left + px(1.));
        let bottom = start.bottom().max(end.bottom());
        Some(PageRect(Bounds::new(
            point(left, start.top()),
            size(right - left, bottom - start.top()),
        )))
    }

    /// One rectangle per selected row fragment of `piece`.
    fn selection_rects(&self, piece: &Piece, start: Spot, end: Spot) -> Vec<Bounds<Pixels>> {
        let mut rects = vec![];
        if piece.block < start.block || piece.block > end.block {
            return rects;
        }
        let Some(layout) = self.blocks[piece.block].layout() else {
            return rects;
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
        rects
    }

    /// The row nearest `y` among `pieces`, which are in flow order: the row
    /// under it, or the nearer of the rows around a margin or a gap.
    fn nearest_row<'a>(
        &self,
        pieces: impl Iterator<Item = &'a Piece>,
        y: Pixels,
    ) -> Option<(&'a Piece, usize)> {
        let mut best: Option<(&Piece, usize, Pixels)> = None;
        for piece in pieces {
            let top = piece.origin.y;
            let bottom = top + self.piece_height(piece);
            let (row, distance) = if y < top {
                (piece.rows.start, top - y)
            } else if y >= bottom {
                (piece.rows.end - 1, y - bottom)
            } else {
                let ix = ((y - top) / self.line_height(piece)).floor() as usize;
                (piece.rows.start + ix.min(piece.rows.len() - 1), px(0.))
            };
            if best.is_none_or(|(_, _, d)| distance < d) {
                best = Some((piece, row, distance));
            }
            if top > y {
                break;
            }
        }
        best.map(|(piece, row, _)| (piece, row))
    }

    /// The caret position nearest a point: the row under it, or the nearest
    /// measured row when it falls between or beyond pieces, in a margin or
    /// in a gap between sheets.
    pub fn hit(&self, at: PagePoint) -> Option<(Spot, Affinity)> {
        let at = at.0;
        let measured = self
            .pieces
            .iter()
            .filter(|piece| self.blocks[piece.block].layout().is_some());
        let (piece, row) = self.nearest_row(measured, at.y)?;
        let layout = self.blocks[piece.block].layout()?;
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

    /// Where a caret lands `distance` below the middle of its row, or above
    /// it when `distance` is negative, aiming at `goal_x` from the block's
    /// left edge as Up and Down do. The target row is the one nearest that
    /// y, measured or not, so the caret never lands on a distant measured
    /// row while the near one is only a guess.
    pub fn landing(
        &self,
        from: Spot,
        affinity: Affinity,
        goal_x: Pixels,
        distance: Pixels,
    ) -> Landing {
        let Some(caret) = self.caret_bounds(from, affinity) else {
            return Landing::Measure(from.block);
        };
        let y = caret.top() + caret.size.height / 2. + distance;
        let Some((piece, row)) = self.nearest_row(self.pieces.iter(), y) else {
            return Landing::Start;
        };
        let Some(layout) = self.blocks[piece.block].layout() else {
            return Landing::Measure(piece.block);
        };
        if self.pieces.first().is_some_and(|first| y < first.origin.y) {
            return Landing::Start;
        }
        if self
            .pieces
            .last()
            .is_some_and(|last| y >= last.origin.y + self.piece_height(last))
        {
            return Landing::End;
        }
        let (offset, affinity) = layout.offset_at(row, goal_x - layout.style.inset);
        Landing::At(
            Spot {
                block: piece.block,
                offset,
            },
            affinity,
        )
    }

    /// The checkbox of a measured checklist block, on its first row.
    fn checkbox(&self, block: usize) -> Option<Bounds<Pixels>> {
        let placed = self.blocks.get(block)?;
        if !matches!(placed.marker, Marker::Check { .. }) {
            return None;
        }
        let layout = placed.layout()?;
        let piece = self.pieces_of(block).next()?;
        Some(Bounds::new(
            point(
                piece.origin.x + px(4.),
                piece.origin.y + (layout.line_height() - CHECKBOX) / 2.,
            ),
            size(CHECKBOX, CHECKBOX),
        ))
    }

    /// The checklist block whose checkbox is at `at`, with a little slack.
    pub fn checkbox_at(&self, at: PagePoint) -> Option<usize> {
        let at = at.0;
        let piece = self
            .pieces
            .iter()
            .rev()
            .find(|piece| piece.rows.start == 0 && piece.origin.y <= at.y + CHECKBOX)?;
        self.checkbox(piece.block)
            .filter(|bounds| bounds.dilate(px(3.)).contains(&at))
            .map(|_| piece.block)
    }

    /// The sheet under `at`, not counting the desk around and between them.
    pub fn sheet_at(&self, at: PagePoint) -> Option<usize> {
        let page = self.paper.page_at(at.0.y, self.pages);
        let sheet = self.paper.sheet(page);
        let inside = at.0.x >= sheet.left()
            && at.0.x < sheet.right()
            && at.0.y >= sheet.top()
            && at.0.y < sheet.bottom();
        inside.then_some(page)
    }

    /// The sheet under `at`, or the one above the gap or desk that holds
    /// it.
    pub fn sheet_near(&self, at: PagePoint) -> usize {
        self.paper.page_at(at.0.y, self.pages)
    }

    /// The sheets `view` shows any part of.
    pub fn pages_in(&self, view: &ViewMap) -> Range<usize> {
        let first = self.paper.page_at(view.top, self.pages);
        let last = self.paper.page_at(view.top + view.height(), self.pages);
        first..last + 1
    }

    /// The blocks with a piece on any of `pages`.
    pub fn blocks_on(&self, pages: Range<usize>) -> Range<usize> {
        let from = self
            .pieces
            .partition_point(|piece| piece.page < pages.start);
        let to = self.pieces.partition_point(|piece| piece.page < pages.end);
        match (
            self.pieces.get(from),
            to.checked_sub(1).map(|ix| &self.pieces[ix]),
        ) {
            (Some(first), Some(last)) if from < to => first.block..last.block + 1,
            _ => 0..0,
        }
    }

    /// A point given from a sheet's top-left corner, as `--replay` names
    /// one, or `None` past the last sheet.
    pub fn sheet_point(&self, page: usize, x: f32, y: f32) -> Option<PagePoint> {
        (page < self.pages).then(|| {
            let sheet = self.paper.sheet(page);
            PagePoint(point(sheet.left() + px(x), sheet.top() + px(y)))
        })
    }

    /// `at` measured from the top-left corner of sheet `page`, as
    /// `--report-ink` prints it.
    pub fn on_sheet(&self, page: usize, at: PagePoint) -> [f32; 2] {
        at.from(PagePoint(self.paper.sheet(page).origin))
    }

    /// The measured, settled rows on sheet `page` in flow order, each with
    /// its piece and its line box from the text's left edge to the row's
    /// end.
    fn sheet_rows(&self, page: usize) -> impl Iterator<Item = SheetRow<'_>> + '_ {
        let from = self.pieces.partition_point(|piece| piece.page < page);
        let to = self.pieces.partition_point(|piece| piece.page <= page);
        self.pieces[from..to]
            .iter()
            .filter(|piece| self.settled_block(piece.block))
            .filter_map(|piece| Some((piece, self.blocks[piece.block].layout()?.as_ref())))
            .flat_map(|(piece, layout)| {
                piece.rows.clone().map(move |row| {
                    let height = layout.line_height();
                    let end = layout.rows()[row].stops.last().map_or(px(0.), |(_, x)| *x);
                    let line = Bounds::new(
                        point(
                            piece.origin.x + layout.style.inset,
                            piece.origin.y + height * (row - piece.rows.start) as f32,
                        ),
                        size(end, height),
                    );
                    (piece, layout, row, line)
                })
            })
    }

    /// The row on sheet `page` nearest `y`, by its line box. A tie goes to
    /// the row above.
    fn nearest_on_sheet(&self, page: usize, y: Pixels) -> Option<SheetRow<'_>> {
        let distance = |line: &Bounds<Pixels>| {
            if y < line.top() {
                line.top() - y
            } else if y > line.bottom() {
                y - line.bottom()
            } else {
                px(0.)
            }
        };
        let mut best: Option<(SheetRow<'_>, Pixels)> = None;
        for found in self.sheet_rows(page) {
            let d = distance(&found.3);
            if best.as_ref().is_none_or(|(_, b)| d < *b) {
                best = Some((found, d));
            }
        }
        best.map(|(found, _)| found)
    }

    /// What a stroke drawn on sheet `page` with `bounds` attaches to: the
    /// character nearest the centre when the bounds touch a row's line box
    /// there, else the first character of the row nearest the centre. A
    /// sheet without measured rows uses the last measured row.
    pub fn anchor_ink(&self, page: usize, bounds: PageRect) -> Option<InkSpot> {
        let bounds = bounds.0;
        let centre = bounds.center();
        let over_text = self
            .sheet_rows(page)
            .any(|(.., line)| line.intersects(&bounds));
        let Some((piece, layout, row, line)) = self.nearest_on_sheet(page, centre.y) else {
            let piece = self
                .pieces
                .iter()
                .rev()
                .find(|piece| self.blocks[piece.block].layout().is_some())?;
            let layout = self.blocks[piece.block].layout()?;
            return Some(InkSpot::Margin(Spot {
                block: piece.block,
                offset: layout.rows()[piece.rows.end - 1].bytes.start,
            }));
        };
        let at = |offset| Spot {
            block: piece.block,
            offset,
        };
        let bytes = &layout.rows()[row].bytes;
        if !over_text {
            return Some(InkSpot::Margin(at(bytes.start)));
        }
        // A wrapping row's end is the next row's first character, so it
        // would put the origin on the next row, maybe on the next sheet.
        let wraps = layout
            .rows()
            .get(row + 1)
            .is_some_and(|next| next.line == layout.rows()[row].line);
        let x = centre.x - line.left();
        let offset = layout.rows()[row]
            .stops
            .iter()
            .filter(|(byte, _)| !wraps || *byte < bytes.end)
            .min_by(|(_, a), (_, b)| {
                f32::from((*a - x).abs()).total_cmp(&f32::from((*b - x).abs()))
            })
            .map_or(bytes.start, |(byte, _)| *byte);
        Some(InkSpot::Text(at(offset)))
    }

    /// Where an anchor resolves: for `Text`, the caret's x at the
    /// character's leading edge and the top of its row's line box; for
    /// `Margin`, the text area's left edge and the top of the row that
    /// holds the spot. `None` while the block isn't measured or sits at or
    /// below the frontier, so ink waits for its text like the text does.
    pub fn ink_origin(&self, spot: InkSpot) -> Option<InkOrigin> {
        let (InkSpot::Text(at) | InkSpot::Margin(at)) = spot;
        if !self.settled_block(at.block) {
            return None;
        }
        let layout = self.blocks.get(at.block)?.layout()?;
        let row = layout.row_of(at.offset, Affinity::Downstream);
        let piece = self
            .pieces_of(at.block)
            .find(|piece| piece.rows.contains(&row))?;
        let top = piece.origin.y + layout.line_height() * (row - piece.rows.start) as f32;
        let x = match spot {
            InkSpot::Text(_) => piece.origin.x + layout.style.inset + layout.x_for(row, at.offset),
            InkSpot::Margin(_) => self.paper.margin,
        };
        Some(InkOrigin {
            page: piece.page,
            at: PagePoint(point(x, top)),
        })
    }

    /// A code block's background on one piece: padded and rounded at the
    /// block's real ends, square and flush where a page break cuts it.
    fn code_panel(&self, piece: &Piece) -> Option<(Bounds<Pixels>, bool, bool)> {
        let layout = self.blocks[piece.block].layout()?;
        let pad = layout.style.pad;
        if pad <= px(0.) {
            return None;
        }
        let first = piece.rows.start == 0;
        let last = piece.rows.end == layout.rows().len();
        let above = if first { pad } else { px(0.) };
        let below = if last { pad } else { px(0.) };
        let bounds = Bounds::new(
            point(piece.origin.x, piece.origin.y - above),
            size(
                self.paper.text_width(),
                above + self.piece_height(piece) + below,
            ),
        );
        Some((bounds, first, last))
    }

    /// Paints the desk, the sheets in view, and on each sheet its code
    /// panels, inline-code backgrounds, selection, text, and the ink in
    /// view, then the caret.
    /// Stale and estimated pieces paint as empty paper, and so does every
    /// piece at or below the frontier, whose place can still move.
    pub fn paint(
        &self,
        view: &ViewMap,
        overlay: &Overlay,
        ink: &[PlacedInk],
        theme: &Theme,
        window: &mut Window,
    ) {
        window.paint_quad(fill(view.viewport, theme.desk));
        let (top, bottom) = (view.top, view.top + view.height());
        for page in self.pages_in(view) {
            let sheet = view.rect(self.paper.sheet(page));
            window.paint_quad(fill(sheet, theme.surface));
            let from = self.pieces.partition_point(|piece| piece.page < page);
            let to = self.pieces.partition_point(|piece| piece.page <= page);
            let pieces: Vec<&Piece> = self.pieces[from..to]
                .iter()
                .filter(|piece| {
                    let pad = self.blocks[piece.block].style().pad;
                    self.settled_block(piece.block)
                        && piece.origin.y + self.piece_height(piece) + pad >= top
                        && piece.origin.y - pad <= bottom
                })
                .collect();
            window.with_content_mask(Some(ContentMask { bounds: sheet }), |window| {
                self.paint_sheet(&pieces, view, overlay, theme, window);
                for ink in ink.iter().filter(|ink| ink.page == page) {
                    let bounds = ink.path.bounds;
                    let origin = ink.origin.0;
                    if origin.y + bounds.bottom() >= top && origin.y + bounds.top() <= bottom {
                        window.paint_path(view.path(origin, &ink.path), ink.color);
                    }
                }
            });
        }
        if let Some((at, affinity)) = overlay.caret
            && self.settled_block(at.block)
            && let Some(caret) = self.caret_bounds(at, affinity)
        {
            let mut caret = view.rect(caret);
            caret.size.width = CARET_WIDTH;
            window.paint_quad(fill(caret, theme.accent));
        }
    }

    fn paint_sheet(
        &self,
        pieces: &[&Piece],
        view: &ViewMap,
        overlay: &Overlay,
        theme: &Theme,
        window: &mut Window,
    ) {
        let radius = PANEL_RADIUS * view.zoom;
        for piece in pieces {
            if let Some((bounds, first, last)) = self.code_panel(piece) {
                let round = |yes: bool| if yes { radius } else { px(0.) };
                let corners = Corners {
                    top_left: round(first),
                    top_right: round(first),
                    bottom_right: round(last),
                    bottom_left: round(last),
                };
                window.paint_quad(fill(view.rect(bounds), theme.chrome).corner_radii(corners));
            }
        }
        for piece in pieces {
            self.paint_rows(piece, view, window, |row, layout, at, window| {
                painter::backgrounds(layout.ink(row), at, theme.selected, window);
            });
        }
        if let Some((start, end)) = overlay.selection {
            for piece in pieces {
                for rect in self.selection_rects(piece, start, end) {
                    window.paint_quad(fill(view.rect(rect), theme.selection));
                }
            }
        }
        for piece in pieces {
            let Some(layout) = self.blocks[piece.block].layout() else {
                continue;
            };
            if piece.rows.start == 0 {
                self.paint_marker(piece, view, theme, window);
            }
            let composition = overlay
                .composition
                .as_ref()
                .filter(|(block, _)| *block == piece.block);
            let text = if layout.muted() {
                theme.muted
            } else {
                theme.text
            };
            self.paint_rows(piece, view, window, |row, layout, at, window| {
                let bytes = &layout.rows()[row].bytes;
                let underline = composition.and_then(|(_, range)| {
                    let lo = range.start.max(bytes.start);
                    let hi = range.end.min(bytes.end);
                    (lo < hi).then(|| layout.x_for(row, lo)..layout.x_for(row, hi))
                });
                let ink = Ink {
                    text,
                    strike: theme.muted,
                    underline,
                };
                painter::text(layout.ink(row), layout.style.font_size, at, &ink, window);
            });
        }
    }

    /// Calls `paint` for each measured row of `piece` near the view, with
    /// the row's place on screen.
    fn paint_rows(
        &self,
        piece: &Piece,
        view: &ViewMap,
        window: &mut Window,
        mut paint: impl FnMut(usize, &BlockLayout, Place, &mut Window),
    ) {
        let Some(layout) = self.blocks[piece.block].layout() else {
            return;
        };
        let height = layout.line_height();
        let (top, bottom) = (view.top - height, view.top + view.height() + height);
        for (k, row) in piece.rows.clone().enumerate() {
            let y = piece.origin.y + height * k as f32;
            if y + height < top || y > bottom {
                continue;
            }
            let at = Place {
                origin: view.point(point(piece.origin.x + layout.style.inset, y)),
                line_height: height,
                zoom: view.zoom,
            };
            paint(row, layout, at, window);
        }
    }

    fn paint_marker(&self, piece: &Piece, view: &ViewMap, theme: &Theme, window: &mut Window) {
        let placed = &self.blocks[piece.block];
        let style = placed.style();
        let height = style.line_height;
        let at = piece.origin;
        match placed.marker {
            Marker::None => {}
            Marker::Bullet => {
                let dot = px(6.);
                let bounds = Bounds::new(
                    point(at.x + px(10.), at.y + (height - dot) / 2.),
                    size(dot, dot),
                );
                window.paint_quad(
                    fill(view.rect(bounds), theme.text).corner_radii(dot / 2. * view.zoom),
                );
            }
            Marker::Number(n) => {
                let line = label(format!("{n}.").into(), style.font_size, window);
                let x = at.x + style.inset - px(6.) - line.width;
                let place = Place {
                    origin: view.point(point(x, at.y)),
                    line_height: height,
                    zoom: view.zoom,
                };
                paint_label(&line, style.font_size, place, theme.muted, window);
            }
            Marker::Check { done } => {
                let Some(bounds) = self.checkbox(piece.block) else {
                    return;
                };
                let screen = view.rect(bounds);
                let radius = px(3.) * view.zoom;
                if done {
                    window.paint_quad(fill(screen, theme.accent).corner_radii(radius));
                    let tick = label("\u{2713}".into(), px(12.), window);
                    let x = bounds.left() + (bounds.size.width - tick.width) / 2.;
                    let place = Place {
                        origin: view.point(point(x, bounds.top())),
                        line_height: bounds.size.height,
                        zoom: view.zoom,
                    };
                    paint_label(&tick, px(12.), place, theme.surface, window);
                } else {
                    window.paint_quad(
                        fill(screen, theme.surface)
                            .corner_radii(radius)
                            .border_widths(px(1.5) * view.zoom)
                            .border_color(theme.muted),
                    );
                }
            }
        }
    }
}

fn paint_label(line: &ShapedLine, font_size: Pixels, at: Place, color: Hsla, window: &mut Window) {
    let ink = Ink {
        text: color,
        strike: color,
        underline: None,
    };
    painter::text(
        &label_ink(line, at.line_height),
        font_size,
        at,
        &ink,
        window,
    );
}

fn label(text: SharedString, font_size: Pixels, window: &Window) -> ShapedLine {
    let run = TextRun {
        len: text.len(),
        font: font(UI_FONT),
        color: black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window
        .text_system()
        .shape_line(text, font_size, &[run], None)
}

/// The one mapping between page units and window pixels: the zoom, the
/// sheet centred in the viewport, and the page-unit y at the viewport top.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct ViewMap {
    viewport: Bounds<Pixels>,
    zoom: f32,
    /// The sheet width, in page units.
    width: Pixels,
    top: Pixels,
}

impl ViewMap {
    pub fn at(self, top: Pixels) -> ViewMap {
        ViewMap { top, ..self }
    }

    pub fn viewport(&self) -> Bounds<Pixels> {
        self.viewport
    }

    pub fn zoom(&self) -> f32 {
        self.zoom
    }

    /// The top that puts `after` where `before` is on screen now.
    pub fn follow(&self, before: PageRect, after: PageRect) -> Pixels {
        self.top + after.0.top() - before.0.top()
    }

    /// The viewport's height in page units.
    pub fn height(&self) -> Pixels {
        self.viewport.size.height / self.zoom
    }

    /// A screen distance, such as a wheel step, in page units.
    pub fn page_length(&self, screen: Pixels) -> Pixels {
        screen / self.zoom
    }

    pub fn to_page(self, at: Point<Pixels>) -> PagePoint {
        PagePoint(point(
            (at.x - self.left()) / self.zoom,
            (at.y - self.viewport.top()) / self.zoom + self.top,
        ))
    }

    pub fn to_screen(self, rect: PageRect) -> Bounds<Pixels> {
        self.rect(rect.0)
    }

    pub fn to_window(self, at: PagePoint) -> Point<Pixels> {
        self.point(at.0)
    }

    /// Whether `at` is in the viewport, `REVEAL_MARGIN` from its top and
    /// bottom edges.
    pub fn shows(&self, at: PagePoint) -> bool {
        let margin = self.page_length(REVEAL_MARGIN);
        at.0.y >= self.top + margin && at.0.y <= self.top + self.height() - margin
    }

    /// The top that puts `at` in the middle of the viewport.
    pub fn centred_on(&self, at: PagePoint) -> Pixels {
        at.0.y - self.height() / 2.
    }

    /// The top that shows `caret` with `REVEAL_MARGIN` to spare, moving as
    /// little as possible from this view's top.
    pub fn reveal(&self, caret: PageRect) -> Pixels {
        let margin = self.page_length(REVEAL_MARGIN);
        let caret = caret.0;
        if caret.top() - margin < self.top {
            caret.top() - margin
        } else if caret.bottom() + margin > self.top + self.height() {
            caret.bottom() + margin - self.height()
        } else {
            self.top
        }
    }

    fn left(&self) -> Pixels {
        self.viewport.left() + (self.viewport.size.width - self.width * self.zoom) / 2.
    }

    fn point(&self, at: Point<Pixels>) -> Point<Pixels> {
        point(
            self.left() + at.x * self.zoom,
            self.viewport.top() + (at.y - self.top) * self.zoom,
        )
    }

    fn rect(&self, rect: Bounds<Pixels>) -> Bounds<Pixels> {
        Bounds::new(
            self.point(rect.origin),
            size(rect.size.width * self.zoom, rect.size.height * self.zoom),
        )
    }

    /// `path`, in page units from `origin`, in window pixels: one multiply
    /// and add per coordinate.
    fn path(&self, origin: Point<Pixels>, path: &Path<Pixels>) -> Path<Pixels> {
        let zoom = self.zoom;
        let at = self.point(origin);
        let map = |p: Point<Pixels>| point(at.x + p.x * zoom, at.y + p.y * zoom);
        let mut out = Path::new(map(path.bounds.origin));
        out.vertices = path
            .vertices
            .iter()
            .map(|vertex| PathVertex {
                xy_position: map(vertex.xy_position),
                st_position: vertex.st_position,
                content_mask: Default::default(),
            })
            .collect();
        out.bounds = Bounds::new(
            map(path.bounds.origin),
            size(
                path.bounds.size.width * zoom,
                path.bounds.size.height * zoom,
            ),
        );
        out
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

    /// A 300 x 196 sheet with 20 margins, 10 of gap and 10 of desk: text
    /// starts at y 30 + 206 per page and ends at 186 + 206 per page, so a
    /// page holds exactly six 26-unit rows.
    fn small() -> Surface {
        Surface {
            paper: Paper {
                size: size(px(300.), px(196.)),
                margin: px(20.),
                gap: px(10.),
                desk: px(10.),
            },
        }
    }

    /// `rows` rows of two bytes each, ten units per byte.
    fn layout(kind: BlockKind, rows: u32) -> Metrics {
        let rows = (0..rows)
            .map(|ix| Row {
                line: 0,
                bytes: ix * 2..ix * 2 + 2,
                stops: vec![
                    (ix * 2, px(0.)),
                    (ix * 2 + 1, px(10.)),
                    (ix * 2 + 2, px(20.)),
                ],
            })
            .collect();
        Metrics::Measured(Rc::new(BlockLayout::from_rows(rows, BlockStyle::of(kind))))
    }

    fn guess(kind: BlockKind, rows: usize) -> Metrics {
        Metrics::Estimated {
            style: BlockStyle::of(kind),
            rows: NonZeroUsize::new(rows).unwrap(),
        }
    }

    fn place(blocks: Vec<(Metrics, Marker)>) -> Frame {
        small().place(
            blocks
                .into_iter()
                .enumerate()
                .map(|(ix, (metrics, marker))| Placed {
                    id: id(ix as u8 + 1),
                    metrics,
                    marker,
                })
                .collect(),
        )
    }

    fn paragraph(rows: u32) -> (Metrics, Marker) {
        (layout(BlockKind::Paragraph, rows), Marker::None)
    }

    fn pieces(frame: &Frame) -> Vec<(usize, usize, Range<usize>, f32)> {
        frame
            .pieces
            .iter()
            .map(|p| (p.block, p.page, p.rows.clone(), p.origin.y.into()))
            .collect()
    }

    fn spot(block: usize, offset: u32) -> Spot {
        Spot { block, offset }
    }

    fn at(x: f32, y: f32) -> PagePoint {
        PagePoint(point(px(x), px(y)))
    }

    #[test]
    fn a_block_too_long_for_a_sheet_continues_on_the_next() {
        let frame = place(vec![paragraph(8), paragraph(1)]);
        assert_eq!(
            pieces(&frame),
            vec![(0, 0, 0..6, 30.), (0, 1, 6..8, 236.), (1, 1, 0..1, 296.)],
            "six rows fill the first sheet; the paragraph after keeps its space before"
        );
        assert_eq!(frame.pages(), 2);
        assert_eq!(
            frame.height(),
            px(422.),
            "the second sheet ends at 412, then desk"
        );
    }

    #[test]
    fn space_before_collapses_at_a_sheet_top() {
        let frame = place(vec![paragraph(6), paragraph(1)]);
        assert_eq!(pieces(&frame), vec![(0, 0, 0..6, 30.), (1, 1, 0..1, 236.)]);
    }

    #[test]
    fn an_exact_fill_makes_no_empty_sheet() {
        let frame = place(vec![paragraph(6)]);
        assert_eq!(frame.pages(), 1);
        assert_eq!(frame.height(), px(216.));
    }

    #[test]
    fn a_code_block_pads_and_rounds_only_its_real_ends() {
        let frame = place(vec![
            paragraph(4),
            (layout(BlockKind::Code, 5), Marker::None),
        ]);
        assert_eq!(
            pieces(&frame),
            vec![(0, 0, 0..4, 30.), (1, 0, 0..1, 150.), (1, 1, 1..5, 236.)],
            "a 22-unit row after 8 before and 8 pad fits at 150; the next would end at 194"
        );
        let panels: Vec<(f32, f32, f32, bool, bool)> = frame
            .pieces
            .iter()
            .filter_map(|piece| frame.code_panel(piece))
            .map(|(b, first, last)| {
                (
                    b.top().into(),
                    b.size.height.into(),
                    b.size.width.into(),
                    first,
                    last,
                )
            })
            .collect();
        assert_eq!(
            panels,
            vec![
                (142., 30., 260., true, false),
                (236., 96., 260., false, true)
            ],
            "pad above the first row and below the last, none at the cut"
        );
    }

    #[test]
    fn an_estimate_spreads_over_sheets_and_answers_no_queries() {
        let frame = place(vec![
            paragraph(2),
            (guess(BlockKind::Paragraph, 7), Marker::None),
            paragraph(1),
        ]);
        assert_eq!(
            pieces(&frame),
            vec![
                (0, 0, 0..2, 30.),
                (1, 0, 0..3, 90.),
                (1, 1, 3..7, 236.),
                (2, 1, 0..1, 348.)
            ]
        );
        assert_eq!(frame.frontier(), Some(1));
        assert_eq!(frame.settled(), px(82.), "where the guess's space begins");
        assert_eq!(frame.caret_rect(spot(1, 0), Affinity::Downstream), None);
        assert_eq!(
            frame.hit(at(33., 100.)),
            Some((spot(0, 3), Affinity::Downstream)),
            "a point over a guess goes to the nearest measured row"
        );
        assert_eq!(frame.unmeasured_in(px(0.), px(100.)), vec![1]);
    }

    #[test]
    fn every_style_fits_on_an_a4_sheet() {
        let height = A4.size.height - A4.margin * 2.;
        for kind in [
            BlockKind::Paragraph,
            BlockKind::Heading(focus_model::HeadingLevel::One),
            BlockKind::Heading(focus_model::HeadingLevel::Two),
            BlockKind::Heading(focus_model::HeadingLevel::Three),
            BlockKind::Bulleted,
            BlockKind::Numbered,
            BlockKind::Check { done: false },
            BlockKind::Code,
        ] {
            let style = BlockStyle::of(kind);
            assert!(
                style.before + style.pad * 2. + style.line_height < height,
                "{kind:?}"
            );
        }
    }

    #[test]
    fn hits_in_a_gap_go_to_the_nearer_row() {
        let frame = place(vec![paragraph(8)]);
        assert_eq!(
            frame.hit(at(5., 210.)),
            Some((spot(0, 10), Affinity::Downstream)),
            "24 below row 5, 26 above row 6"
        );
        assert_eq!(
            frame.hit(at(5., 225.)),
            Some((spot(0, 12), Affinity::Downstream))
        );
        assert_eq!(
            frame.hit(at(500., 270.)),
            Some((spot(0, 16), Affinity::Downstream)),
            "past the row end, in the right margin"
        );
    }

    #[test]
    fn carets_and_selections_cross_a_break() {
        let frame = place(vec![paragraph(8)]);
        let rect = |offset, affinity| {
            frame
                .caret_rect(spot(0, offset), affinity)
                .map(|r| (f32::from(r.0.left()), f32::from(r.0.top())))
        };
        assert_eq!(rect(12, Affinity::Downstream), Some((20., 236.)));
        assert_eq!(rect(12, Affinity::Upstream), Some((40., 160.)));
        let rects: Vec<(f32, f32, f32)> = frame
            .pieces
            .iter()
            .flat_map(|piece| frame.selection_rects(piece, spot(0, 11), spot(0, 13)))
            .map(|b| (b.left().into(), b.top().into(), b.size.width.into()))
            .collect();
        assert_eq!(
            rects,
            vec![(30., 160., 16.), (20., 236., 10.)],
            "one row on each sheet, the first reaching past its end"
        );
    }

    #[test]
    fn a_checkbox_shows_only_on_a_measured_first_piece() {
        let check = Marker::Check { done: false };
        let frame = place(vec![
            paragraph(4),
            (layout(BlockKind::Check { done: false }, 3), check),
        ]);
        assert_eq!(
            pieces(&frame),
            vec![(0, 0, 0..4, 30.), (1, 0, 0..1, 138.), (1, 1, 1..3, 236.)]
        );
        assert_eq!(frame.checkbox_at(at(30., 151.)), Some(1));
        assert_eq!(frame.checkbox_at(at(30., 249.)), None, "the second piece");
        let guessed = place(vec![(guess(BlockKind::Check { done: false }, 1), check)]);
        assert_eq!(guessed.checkbox_at(at(30., 43.)), None, "an estimate");
    }

    fn stale(rows: usize) -> (Metrics, Marker) {
        let metrics = Metrics::Stale {
            style: BlockStyle::of(BlockKind::Paragraph),
            rows: NonZeroUsize::new(rows).unwrap(),
        };
        (metrics, Marker::None)
    }

    #[test]
    fn the_view_stops_where_breaks_stop_being_final() {
        let frame = place(vec![
            paragraph(14),
            (guess(BlockKind::Paragraph, 3), Marker::None),
        ]);
        assert_eq!(
            frame.settled(),
            px(494.),
            "after the third sheet's second row"
        );
        assert_eq!(frame.settle(px(600.), px(200.)), px(294.));
        assert_eq!(frame.settle(px(100.), px(200.)), px(100.), "above it");
        assert_eq!(
            frame.settle(px(600.), px(900.)),
            px(0.),
            "a view taller than the measured part starts at the top"
        );
        let edited = place(vec![paragraph(2), stale(3), paragraph(2)]);
        assert_eq!(edited.frontier(), None, "a stale block is not a guess");
        assert_eq!(edited.settled(), edited.height());
        assert_eq!(edited.stale_in(px(0.), px(100.)), vec![1]);
        assert_eq!(edited.unmeasured_in(px(0.), px(100.)), vec![1]);
    }

    fn row(block: u8, row: usize, dy: f32) -> ScrollAnchor {
        ScrollAnchor::Row {
            block: id(block),
            row,
            dy: px(dy),
        }
    }

    #[test]
    fn anchors_round_trip_in_every_piece_margin_and_gap() {
        let frame = place(vec![paragraph(14)]);
        assert_eq!(
            pieces(&frame),
            vec![(0, 0, 0..6, 30.), (0, 1, 6..12, 236.), (0, 2, 12..14, 442.)]
        );
        let cases = [
            (0., ScrollAnchor::Start, "the frame top"),
            (12., row(1, 0, -18.), "the top margin"),
            (40., row(1, 0, 10.), "the first piece"),
            (
                200.,
                row(1, 5, 40.),
                "the bottom margin, after the row above it",
            ),
            (211., row(1, 5, 51.), "the gap"),
            (300., row(1, 8, 12.), "the second piece"),
            (470., row(1, 13, 2.), "the third piece"),
        ];
        for (y, anchor, what) in cases {
            assert_eq!(frame.capture(px(y)), anchor, "{what}");
            assert_eq!(frame.resolve(anchor), Some(px(y)), "{what} round trips");
        }
    }

    #[test]
    fn an_anchor_stays_on_its_row_when_the_text_above_grows() {
        let before = place(vec![paragraph(1), paragraph(14)]);
        let anchor = before.capture(px(470.));
        assert_eq!(anchor, row(2, 11, 2.));
        let after = place(vec![paragraph(4), paragraph(14)]);
        assert_eq!(
            after.resolve(anchor),
            Some(px(548.)),
            "row 11 is now the fifth row of the third sheet"
        );
        assert_eq!(
            after.resolve(row(2, 40, 2.)),
            Some(px(650.)),
            "past the end"
        );
        assert_eq!(after.resolve(row(9, 0, 0.)), None, "a deleted block");
    }

    #[test]
    fn a_page_move_lands_on_the_row_nearest_its_target() {
        let frame = place(vec![paragraph(14)]);
        let land = |from, distance| {
            frame.landing(spot(0, from), Affinity::Downstream, px(10.), px(distance))
        };
        assert_eq!(
            land(0, 170.),
            Landing::At(spot(0, 13), Affinity::Downstream),
            "row 0's middle is 43, so the target 213 is in the gap: 27 below row 5, 23 above row 6"
        );
        assert_eq!(
            land(0, 157.),
            Landing::At(spot(0, 11), Affinity::Downstream),
            "the target 200 is in the bottom margin, 14 below row 5"
        );
        assert_eq!(
            land(26, -206.),
            Landing::At(spot(0, 15), Affinity::Downstream),
            "from row 13 on the third sheet back to row 7 on the second"
        );
        assert_eq!(land(0, -100.), Landing::Start, "above the first row");
        assert_eq!(land(26, 500.), Landing::End, "below the last row");
    }

    #[test]
    fn a_page_move_into_a_guess_measures_it_first() {
        let guessed = place(vec![
            paragraph(2),
            (guess(BlockKind::Paragraph, 7), Marker::None),
            paragraph(1),
        ]);
        let land = |frame: &Frame, from: Spot, distance| {
            frame.landing(from, Affinity::Downstream, px(10.), px(distance))
        };
        assert_eq!(
            land(&guessed, spot(0, 0), 200.),
            Landing::Measure(1),
            "the target 243 is on the guess's second sheet"
        );
        assert_eq!(
            land(&guessed, spot(2, 0), -211.),
            Landing::Measure(1),
            "the target 150 is nearer the guess than row 1 of block 0"
        );
        assert_eq!(
            guessed.hit(at(30., 150.)),
            Some((spot(0, 3), Affinity::Downstream)),
            "where a click there goes"
        );
        assert_eq!(
            land(&guessed, spot(1, 0), 100.),
            Landing::Measure(1),
            "a caret in a guess"
        );
        let measured = place(vec![paragraph(2), paragraph(7), paragraph(1)]);
        assert_eq!(
            land(&measured, spot(0, 0), 200.),
            Landing::At(spot(1, 7), Affinity::Downstream),
            "once measured, the target is row 3 of block 1"
        );
    }

    #[test]
    fn the_page_number_follows_the_view_centre() {
        let frame = place(vec![paragraph(14)]);
        let shown = |top: f32| {
            let view = ViewMap {
                viewport: Bounds::new(point(px(0.), px(0.)), size(px(300.), px(100.))),
                zoom: 1.,
                width: px(300.),
                top: px(top),
            };
            frame.page_number(&view).to_string()
        };
        assert_eq!(
            shown(0.),
            "Page 1 of 3",
            "the centre 50 is on the first sheet"
        );
        assert_eq!(shown(150.), "Page 1 of 3", "the centre 200 is still on it");
        assert_eq!(shown(160.), "Page 2 of 3", "the centre 210 is in the gap");
        assert_eq!(shown(250.), "Page 2 of 3");
        assert_eq!(
            shown(365.),
            "Page 3 of 3",
            "the centre 415 is in the second gap"
        );
        assert_eq!(shown(600.), "Page 3 of 3", "the desk below the last sheet");
        let guessed = place(vec![
            paragraph(8),
            (guess(BlockKind::Paragraph, 2), Marker::None),
        ]);
        let view = ViewMap {
            viewport: Bounds::new(point(px(0.), px(0.)), size(px(300.), px(100.))),
            zoom: 1.,
            width: px(300.),
            top: px(200.),
        };
        assert_eq!(
            guessed.page_number(&view).to_string(),
            "Page 2",
            "no count while a block is a guess"
        );
        assert_eq!(
            place(vec![paragraph(2), stale(1)])
                .page_number(&view)
                .to_string(),
            "Page 1",
            "nor while one is stale"
        );
    }

    #[test]
    fn pages_start_at_their_first_row_once_everything_is_measured() {
        let frame = place(vec![paragraph(8), paragraph(5), paragraph(2)]);
        assert_eq!(
            pieces(&frame),
            vec![
                (0, 0, 0..6, 30.),
                (0, 1, 6..8, 236.),
                (1, 1, 0..3, 296.),
                (1, 2, 3..5, 442.),
                (2, 2, 0..2, 502.)
            ]
        );
        assert_eq!(
            frame.page_starts(),
            Some(vec![spot(0, 0), spot(0, 12), spot(1, 6)]),
            "the second and third pages start inside a block"
        );
        assert_eq!(frame.page_of(spot(0, 12), Affinity::Upstream), Some(0));
        assert_eq!(
            frame.page_of(spot(0, 12), Affinity::Downstream),
            Some(1),
            "the same offset on the row that starts the next page"
        );
        assert_eq!(frame.page_of(spot(2, 4), Affinity::Downstream), Some(2));
        let guessed = place(vec![
            paragraph(8),
            (guess(BlockKind::Paragraph, 2), Marker::None),
        ]);
        assert_eq!(guessed.page_starts(), None);
    }

    fn origin(frame: &Frame, spot: InkSpot) -> Option<(usize, f32, f32)> {
        frame
            .ink_origin(spot)
            .map(|o| (o.page, o.at.0.x.into(), o.at.0.y.into()))
    }

    fn bulleted(rows: u32) -> (Metrics, Marker) {
        (layout(BlockKind::Bulleted, rows), Marker::Bullet)
    }

    #[test]
    fn ink_origins_follow_the_piece_that_holds_their_row() {
        let frame = place(vec![paragraph(4), bulleted(3)]);
        assert_eq!(
            pieces(&frame),
            vec![(0, 0, 0..4, 30.), (1, 0, 0..1, 138.), (1, 1, 1..3, 236.)]
        );
        assert_eq!(
            origin(&frame, InkSpot::Text(spot(1, 3))),
            Some((1, 58., 236.)),
            "row 1 of the bullet is on the second sheet: 20 margin, 28 inset, 10 into the row"
        );
        assert_eq!(
            origin(&frame, InkSpot::Text(spot(1, 2))),
            Some((1, 48., 236.)),
            "a row's first character, where the row before wraps"
        );
        assert_eq!(
            origin(&frame, InkSpot::Text(spot(1, 1))),
            Some((0, 58., 138.)),
            "the first piece"
        );
        assert_eq!(
            origin(&frame, InkSpot::Margin(spot(1, 5))),
            Some((1, 20., 262.)),
            "the text area's left edge, beside the row holding byte 5"
        );
        let guessed = place(vec![
            paragraph(2),
            (guess(BlockKind::Paragraph, 2), Marker::None),
            paragraph(1),
        ]);
        assert_eq!(origin(&guessed, InkSpot::Text(spot(1, 0))), None, "a guess");
        assert_eq!(
            origin(&guessed, InkSpot::Text(spot(2, 0))),
            None,
            "a measured block below the frontier"
        );
    }

    #[test]
    fn a_sheet_lists_its_rows_with_their_line_boxes() {
        let frame = place(vec![paragraph(4), bulleted(3)]);
        let rows = |page| -> Vec<(Spot, [f32; 4])> {
            frame
                .sheet_rows(page)
                .map(|(piece, layout, row, b)| {
                    let start = spot(piece.block, layout.rows()[row].bytes.start);
                    let line = [b.left(), b.top(), b.size.width, b.size.height];
                    (start, line.map(f32::from))
                })
                .collect()
        };
        assert_eq!(
            rows(1),
            vec![
                (spot(1, 2), [48., 236., 20., 26.]),
                (spot(1, 4), [48., 262., 20., 26.])
            ]
        );
        assert_eq!(
            rows(0).len(),
            5,
            "four paragraph rows and the bullet's first"
        );
        assert_eq!(rows(0)[4], (spot(1, 0), [48., 138., 20., 26.]));
        assert_eq!(frame.sheet_at(at(100., 300.)), Some(1));
        assert_eq!(frame.sheet_at(at(100., 210.)), None, "the gap");
        assert_eq!(frame.sheet_at(at(-1., 100.)), None, "the desk left of it");
        assert_eq!(frame.pages_in(&view(200., 100.)), 0..2);
        assert_eq!(frame.blocks_on(1..2), 1..2);
        assert_eq!(frame.blocks_on(0..2), 0..2);
    }

    fn view(top: f32, height: f32) -> ViewMap {
        ViewMap {
            viewport: Bounds::new(point(px(0.), px(0.)), size(px(300.), px(height))),
            zoom: 1.,
            width: px(300.),
            top: px(top),
        }
    }

    fn rect(left: f32, top: f32, right: f32, bottom: f32) -> PageRect {
        PageRect(Bounds::from_corners(
            point(px(left), px(top)),
            point(px(right), px(bottom)),
        ))
    }

    #[test]
    fn a_stroke_over_text_follows_the_character_at_its_centre() {
        let frame = place(vec![paragraph(8)]);
        assert_eq!(
            frame.anchor_ink(0, rect(22., 35., 38., 50.)),
            Some(InkSpot::Text(spot(0, 1))),
            "the centre 30, 42.5 is 10 into row 0"
        );
        assert_eq!(
            frame.anchor_ink(0, rect(35., 35., 45., 50.)),
            Some(InkSpot::Text(spot(0, 1))),
            "nearest the wrapping row's end, which is the next row's first character"
        );
        assert_eq!(
            frame.anchor_ink(1, rect(25., 240., 60., 300.)),
            Some(InkSpot::Text(spot(0, 16))),
            "the centre 42.5, 270 is past the end of row 7, which ends the text"
        );
        assert_eq!(
            frame.anchor_ink(0, rect(30., 43., 30., 43.)),
            Some(InkSpot::Text(spot(0, 1))),
            "a dot"
        );
    }

    #[test]
    fn a_stroke_off_the_text_follows_the_nearest_row() {
        let frame = place(vec![paragraph(8)]);
        assert_eq!(
            frame.anchor_ink(0, rect(2., 60., 15., 70.)),
            Some(InkSpot::Margin(spot(0, 2))),
            "the left margin beside row 1"
        );
        assert_eq!(
            frame.anchor_ink(0, rect(50., 90., 80., 100.)),
            Some(InkSpot::Margin(spot(0, 4))),
            "blank space right of the text, centre 95 on row 2"
        );
        assert_eq!(
            frame.anchor_ink(0, rect(2., 190., 15., 200.)),
            Some(InkSpot::Margin(spot(0, 10))),
            "the bottom margin goes to the sheet's last row, not the next sheet's first"
        );
        let two = place(vec![paragraph(1), paragraph(1)]);
        assert_eq!(
            pieces(&two),
            vec![(0, 0, 0..1, 30.), (1, 0, 0..1, 64.)],
            "8 before the second paragraph"
        );
        assert_eq!(
            two.anchor_ink(0, rect(2., 55., 12., 65.)),
            Some(InkSpot::Margin(spot(0, 0))),
            "the centre 60 is 4 from both rows, and a tie goes up"
        );
        assert_eq!(
            two.anchor_ink(0, rect(2., 56., 12., 66.)),
            Some(InkSpot::Margin(spot(1, 0))),
            "the centre 61 is nearer the second"
        );
        let guessed = place(vec![
            paragraph(2),
            (guess(BlockKind::Paragraph, 9), Marker::None),
        ]);
        assert_eq!(
            guessed.anchor_ink(1, rect(2., 240., 12., 250.)),
            Some(InkSpot::Margin(spot(0, 2))),
            "a sheet with no measured rows uses the last measured row"
        );
    }

    #[test]
    fn the_view_fits_the_sheet_and_maps_both_ways() {
        let surface = Surface::a4();
        let wide = surface.view(Bounds::new(
            point(px(100.), px(50.)),
            size(px(1000.), px(600.)),
        ));
        assert_eq!(wide.zoom, 1., "never above full size");
        assert_eq!(
            wide.to_page(point(px(279.), px(50.))),
            at(76., 0.),
            "centred"
        );
        let view = surface
            .view(Bounds::new(
                point(px(504.), px(100.)),
                size(px(486.), px(540.)),
            ))
            .at(px(1000.));
        assert_eq!(view.zoom, 0.55, "454 / 794 is 0.572, down to 22/40");
        let rect = PageRect(Bounds::new(
            point(px(76.), px(1100.)),
            size(px(200.), px(26.)),
        ));
        let screen = view.to_screen(rect);
        let round = |v: Pixels| (f32::from(v) * 100.).round() / 100.;
        assert_eq!(
            [
                screen.left(),
                screen.top(),
                screen.size.width,
                screen.size.height
            ]
            .map(round),
            [570.45, 155., 110., 14.3],
            "the sheet's left edge is at 528.65"
        );
        let back = view.to_page(screen.origin).0;
        assert_eq!([back.x, back.y].map(round), [76., 1100.]);
        assert_eq!(view.page_length(px(55.)), px(100.));
        assert_eq!(
            view.reveal(PageRect(Bounds::new(
                point(px(76.), px(2000.)),
                size(px(1.), px(26.))
            ))),
            px(2026.) + px(24. / 0.55) - px(540. / 0.55),
            "a caret below the view comes in with 24 screen px to spare"
        );
    }
}
