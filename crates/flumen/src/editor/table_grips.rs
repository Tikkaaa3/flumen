//! A table's handles, so it can be shaped with the mouse alone. While the
//! pointer is on a table, or the caret is in it, a thin strip with a plus
//! along its right edge adds a column and one under its last row adds a
//! row. A small grip above the column and before the row under the pointer,
//! or the caret's, picks that column or row, and one at the table's
//! top-left corner picks the whole table. A pick shows tinted, opens its
//! menu, and goes with `Delete`; a drag of a column's or a row's grip moves
//! it. Each change is one undo step. The keys: `Ctrl+Alt` and an arrow add
//! a column or a row, `Shift+F10` opens a pick's menu, and the palette
//! moves and deletes. The handles are painted over the note, so nothing
//! stored, exported, or printed has them.

use crate::i18n::tr;
use flumen_model::{BlockId, ColAlign, Point as Caret, Selection, Table, TableOp, table_cells};
use gpui::{
    AnyElement, App, Bounds, Context, MouseButton, MouseMoveEvent, Pixels, Point, Role, Window,
    div, fill, point, prelude::*, px, size,
};

use super::DocumentEditor;
use super::layer_menu::{EditorMenu, MenuKind};
use super::surface::{Frame, PagePoint, PageRect, TableShape, Text, ViewMap};
use crate::context_menu::MenuRow;
use crate::key_sheet::{self, Way, boxed};
use crate::theme::Theme;

/// A grip's long side and its thickness, in window pixels.
const GRIP_LONG: Pixels = px(16.);
const GRIP_THICK: Pixels = px(4.);
/// From the table's edge to the near side of a grip or a strip.
const GRIP_GAP: Pixels = px(3.);
const STRIP_GAP: Pixels = px(3.);
/// The corner grip's side, and an add strip's thickness.
const CORNER: Pixels = px(7.);
const STRIP: Pixels = px(10.);
/// How far around a grip a press still takes it.
const REACH: Pixels = px(5.);
/// How far the pointer goes, pressed on a grip, before it drags.
const DRAG_START: f32 = 4.;
/// How far around a table the pointer shows its handles.
const ZONE: Pixels = px(16.);
/// The thinnest the add-row strip gets in a narrow room under a table.
const MIN_STRIP: Pixels = px(3.);
/// The round add-row button's width.
const BUTTON: Pixels = px(11.);

/// The table block, column, row, and grip part under the pointer.
type TableHover = (usize, Option<usize>, Option<usize>, Option<Part>);

/// What a grip picks.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Part {
    Col(usize),
    Row(usize),
    Whole,
}

/// One of a table's handles.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Grip {
    Pick(Part),
    AddCol,
    AddRow,
    /// The round button left of the bottom border, which adds a row at
    /// the end as the strip under the table does, and stays easy to hit
    /// when a line under the table leaves the strip thin.
    AddRowEnd,
}

impl Grip {
    /// The probe a replay finds it by, and its number.
    pub fn probe(self) -> (&'static str, usize) {
        match self {
            Grip::Pick(Part::Col(col)) => ("table-col-grip", col),
            Grip::Pick(Part::Row(row)) => ("table-row-grip", row),
            Grip::Pick(Part::Whole) => ("table-grip", 0),
            Grip::AddCol => ("table-add-col", 0),
            Grip::AddRow => ("table-add-row", 0),
            Grip::AddRowEnd => ("table-add-row-end", 0),
        }
    }

    /// What its tooltip and a screen reader call it, and the keys that do
    /// what it does: Shift+F10 opens the menu a pick opens, and Ctrl+Alt
    /// and an arrow add a column or a row from the caret's cell.
    fn named(self) -> (String, Vec<Way>) {
        let menu = Way::Bound(boxed::<super::LineMenu>, key_sheet::PAGE);
        let column = Way::Bound(boxed::<super::InsertColumnRight>, key_sheet::PAGE);
        let row = Way::Bound(boxed::<super::InsertRowBelow>, key_sheet::PAGE);
        match self {
            Grip::Pick(Part::Col(col)) => (
                trf!("Pick column {column}, or drag to move it", column = col + 1),
                vec![menu],
            ),
            Grip::Pick(Part::Row(at)) => (
                trf!("Pick row {row}, or drag to move it", row = at + 1),
                vec![menu],
            ),
            Grip::Pick(Part::Whole) => (tr("Pick the whole table").to_owned(), vec![menu]),
            Grip::AddCol => (tr("Add a column").to_owned(), vec![column]),
            Grip::AddRow => (tr("Add a row").to_owned(), vec![row]),
            Grip::AddRowEnd => (tr("Add a row at the end").to_owned(), vec![row]),
        }
    }
}

/// One handle as a frame shows it.
#[derive(Clone, Debug)]
pub struct TableHandle {
    /// The table, by id.
    pub id: BlockId,
    pub grip: Grip,
    /// Where it paints, in window pixels.
    pub bounds: Bounds<Pixels>,
    /// Where a press takes it, a little wider than it paints.
    pub hit: Bounds<Pixels>,
    /// Its table's outline, so of two tables' handles under the pointer
    /// the nearer table's wins.
    pub table: Bounds<Pixels>,
    pub hovered: bool,
    pub picked: bool,
}

/// What the tables in view show over themselves.
#[derive(Clone, Default, Debug)]
pub struct TableHandles {
    pub handles: Vec<TableHandle>,
    /// What a pick tints, in window pixels.
    pub picked: Vec<Bounds<Pixels>>,
    /// Where a dragged column or row would land.
    pub drop: Vec<Bounds<Pixels>>,
    /// Each table in view, by block, with its outline, for a replay to
    /// point at.
    pub bands: Vec<(usize, Bounds<Pixels>)>,
}

/// A column, a row, or a whole table picked by its grip. It holds while
/// the selection it was made with does, so typing or a click elsewhere
/// lets it go.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct TablePick {
    pub block: BlockId,
    pub part: Part,
    selection: Option<Selection>,
}

/// A grip pressed on: past a few pixels it drags its column or row, and
/// `gap` is where it would land, between columns or rows counted from 0.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct GripDrag {
    block: BlockId,
    part: Part,
    down: Point<Pixels>,
    moved: bool,
    gap: Option<usize>,
}

/// A table's shape in window pixels.
struct Placed {
    /// Each column's left and right edge.
    cols: Vec<(Pixels, Pixels)>,
    /// Each row shown, by its index, with its top and bottom.
    rows: Vec<(usize, Pixels, Pixels)>,
    row_count: usize,
    /// Its outline on each sheet or box.
    pieces: Vec<Bounds<Pixels>>,
    /// The top of the line right under it, when one starts there.
    below: Option<Pixels>,
    /// In a box, the room left of it inside the box's frame.
    gutter: Option<Pixels>,
}

impl Placed {
    fn of(shape: &TableShape, view: &ViewMap) -> Option<Placed> {
        let screen = |rect: Bounds<Pixels>| view.to_screen(PageRect(rect));
        let pieces: Vec<Bounds<Pixels>> = shape.pieces.iter().map(|rect| screen(*rect)).collect();
        let first = *shape.pieces.first()?;
        let cols = shape
            .cols
            .iter()
            .map(|(left, right)| {
                let span =
                    Bounds::from_corners(point(*left, first.top()), point(*right, first.bottom()));
                let span = screen(span);
                (span.left(), span.right())
            })
            .collect();
        let rows = shape
            .rows
            .iter()
            .map(|(row, rect)| {
                let rect = screen(*rect);
                (*row, rect.top(), rect.bottom())
            })
            .collect();
        let below = shape.below.map(|y| {
            view.to_window(PagePoint::new(f32::from(first.left()), f32::from(y)))
                .y
        });
        Some(Placed {
            cols,
            rows,
            row_count: shape.row_count,
            pieces,
            below,
            gutter: shape.gutter.map(|room| room * view.zoom()),
        })
    }

    fn left(&self) -> Pixels {
        self.pieces.first().map_or(px(0.), |piece| piece.left())
    }

    fn top(&self) -> Pixels {
        self.pieces.first().map_or(px(0.), |piece| piece.top())
    }

    /// Where the pointer shows the table's handles: around every piece.
    fn zone(&self, at: Point<Pixels>) -> bool {
        self.pieces.iter().any(|piece| {
            let around = Bounds::from_corners(
                point(piece.left() - ZONE, piece.top() - ZONE),
                point(piece.right() + ZONE, piece.bottom() + ZONE),
            );
            around.contains(&at)
        })
    }

    /// The outline of every piece together.
    fn outline(&self) -> Option<Bounds<Pixels>> {
        let first = self.pieces.first()?;
        let last = self.pieces.last()?;
        Some(Bounds::from_corners(first.origin, last.bottom_right()))
    }

    fn col_at(&self, x: Pixels) -> Option<usize> {
        self.cols
            .iter()
            .position(|(left, right)| *left <= x && x < *right)
    }

    fn row_at(&self, y: Pixels) -> Option<usize> {
        self.rows
            .iter()
            .find(|(_, top, bottom)| *top <= y && y < *bottom)
            .map(|(row, ..)| *row)
    }

    /// Where a grip paints and where a press takes it.
    fn grip(&self, part: Part) -> Option<(Bounds<Pixels>, Bounds<Pixels>)> {
        let (left, top) = (self.left(), self.top());
        match part {
            Part::Col(col) => {
                let (l, r) = *self.cols.get(col)?;
                let mid = (l + r) / 2.;
                let paint = Bounds::new(
                    point(mid - GRIP_LONG / 2., top - GRIP_GAP - GRIP_THICK),
                    size(GRIP_LONG, GRIP_THICK),
                );
                let hit = Bounds::from_corners(
                    point(mid - GRIP_LONG / 2. - REACH, paint.top() - REACH),
                    point(mid + GRIP_LONG / 2. + REACH, top - px(1.)),
                );
                Some((paint, hit))
            }
            Part::Row(row) => {
                let (_, t, b) = *self.rows.iter().find(|(r, ..)| *r == row)?;
                let mid = (t + b) / 2.;
                let paint = Bounds::new(
                    point(left - GRIP_GAP - GRIP_THICK, mid - GRIP_LONG / 2.),
                    size(GRIP_THICK, GRIP_LONG),
                );
                let hit = Bounds::from_corners(
                    point(paint.left() - REACH, mid - GRIP_LONG / 2. - REACH),
                    point(left - px(1.), mid + GRIP_LONG / 2. + REACH),
                );
                Some((paint, hit))
            }
            Part::Whole => {
                let paint = Bounds::new(
                    point(left - GRIP_GAP - CORNER, top - GRIP_GAP - CORNER),
                    size(CORNER, CORNER),
                );
                let hit = Bounds::from_corners(
                    point(paint.left() - REACH, paint.top() - REACH),
                    point(left - px(1.), top - px(1.)),
                );
                Some((paint, hit))
            }
        }
    }

    /// The strips along each piece's right edge that add a column.
    fn add_cols(&self) -> Vec<(Bounds<Pixels>, Bounds<Pixels>)> {
        self.pieces
            .iter()
            .map(|piece| {
                let paint = Bounds::new(
                    point(piece.right() + STRIP_GAP, piece.top()),
                    size(STRIP, piece.size.height),
                );
                let hit = Bounds::from_corners(
                    point(piece.right() + px(1.), piece.top()),
                    point(paint.right() + REACH, piece.bottom()),
                );
                (paint, hit)
            })
            .collect()
    }

    /// The strip under the last row that adds a row, while it shows. A
    /// press takes it only where it paints. When a line starts right under
    /// the table, the strip keeps to the room above that line, thinner, so
    /// a click on the line still puts the caret there; with no room at all
    /// it doesn't show, and the row grip's menu and `Ctrl+Alt+Down` add one.
    fn add_row(&self) -> Option<(Bounds<Pixels>, Bounds<Pixels>)> {
        let (last, ..) = self.rows.last()?;
        if *last + 1 != self.row_count {
            return None;
        }
        let piece = self.pieces.last()?;
        let room = self.below.map(|y| y - piece.bottom());
        let (top, height) = match room {
            // Thin: the round button in the gutter adds the row where it
            // has room, so one plus shows, never two.
            Some(_) if self.add_row_end().is_some() => return None,
            Some(room) if room < STRIP_GAP + STRIP + px(1.) => {
                (piece.bottom() + px(1.), room - px(2.))
            }
            _ => (piece.bottom() + STRIP_GAP, STRIP),
        };
        if height < MIN_STRIP {
            return None;
        }
        let paint = Bounds::new(point(piece.left(), top), size(piece.size.width, height));
        Some((paint, paint))
    }

    /// The round button in the left gutter, level with the bottom border,
    /// that adds a row at the end. It shows only while a line right under
    /// the table leaves the strip thin, since the full strip is plus enough;
    /// only while the last row is in view, where it clears that row's grip
    /// and the corner's with a pixel to spare; and in a box only when the
    /// box's frame has room for it, else the strip does. Where it paints it
    /// takes a press before the grips' wider reach.
    fn add_row_end(&self) -> Option<Bounds<Pixels>> {
        let (last, ..) = *self.rows.last()?;
        if last + 1 != self.row_count {
            return None;
        }
        if self
            .gutter
            .is_some_and(|room| room < GRIP_GAP + BUTTON + px(1.))
        {
            return None;
        }
        let piece = self.pieces.last()?;
        let squeezed = self
            .below
            .is_some_and(|y| y - piece.bottom() < STRIP_GAP + STRIP + px(1.));
        if !squeezed {
            return None;
        }
        let button = Bounds::new(
            point(
                piece.left() - GRIP_GAP - BUTTON,
                piece.bottom() - BUTTON / 2.,
            ),
            size(BUTTON, BUTTON),
        );
        let clear = [Part::Row(last), Part::Whole]
            .into_iter()
            .filter_map(|part| self.grip(part))
            .all(|(paint, _)| !paint.dilate(px(1.)).intersects(&button));
        clear.then_some(button)
    }

    /// What a pick of `part` tints.
    fn part_rects(&self, part: Part) -> Vec<Bounds<Pixels>> {
        match part {
            Part::Whole => self.pieces.clone(),
            Part::Col(col) => match self.cols.get(col) {
                Some((l, r)) => self
                    .pieces
                    .iter()
                    .map(|piece| {
                        Bounds::from_corners(point(*l, piece.top()), point(*r, piece.bottom()))
                    })
                    .collect(),
                None => vec![],
            },
            Part::Row(row) => {
                let left = self.left();
                let width = self.pieces.first().map_or(px(0.), |piece| piece.size.width);
                self.rows
                    .iter()
                    .filter(|(r, ..)| *r == row)
                    .map(|(_, t, b)| Bounds::new(point(left, *t), size(width, *b - *t)))
                    .collect()
            }
        }
    }

    /// Where a column or row dragged to `at` lands: the gap before the
    /// column or row whose middle is past it, or after the last.
    fn gap_at(&self, part: Part, at: Point<Pixels>) -> Option<usize> {
        match part {
            Part::Col(_) => Some(
                self.cols
                    .iter()
                    .filter(|(l, r)| (*l + *r) / 2. < at.x)
                    .count(),
            ),
            Part::Row(_) => {
                let (last, ..) = self.rows.last()?;
                Some(
                    self.rows
                        .iter()
                        .find(|(_, t, b)| at.y < (*t + *b) / 2.)
                        .map_or(last + 1, |(row, ..)| *row),
                )
            }
            Part::Whole => None,
        }
    }

    /// The line that shows where a dragged column or row lands.
    fn drop_line(&self, part: Part, gap: usize) -> Vec<Bounds<Pixels>> {
        const LINE: Pixels = px(2.);
        match part {
            Part::Col(_) => {
                let x = match self.cols.get(gap) {
                    Some((l, _)) => *l,
                    None => self.cols.last().map_or(px(0.), |(_, r)| *r),
                };
                self.pieces
                    .iter()
                    .map(|piece| {
                        Bounds::new(
                            point(x - LINE / 2., piece.top()),
                            size(LINE, piece.size.height),
                        )
                    })
                    .collect()
            }
            Part::Row(_) => {
                let y = match self.rows.iter().find(|(row, ..)| *row == gap) {
                    Some((_, t, _)) => Some(*t),
                    None => self
                        .rows
                        .last()
                        .filter(|(row, ..)| *row + 1 == gap)
                        .map(|(_, _, b)| *b),
                };
                let width = self.pieces.first().map_or(px(0.), |piece| piece.size.width);
                y.map(|y| Bounds::new(point(self.left(), y - LINE / 2.), size(width, LINE)))
                    .into_iter()
                    .collect()
            }
            Part::Whole => vec![],
        }
    }
}

impl DocumentEditor {
    /// Whether tables show handles: not while drawing, panning, on a PDF,
    /// in an earlier version, or on a canvas too far out to read.
    fn grips_allowed(&self, cx: &App) -> bool {
        self.draw.is_none()
            && !self.hand
            && !self.pdf
            && !self.in_history
            && !self.library.read(cx).previewing(self.space)
            && (self.canvas.is_none() || Text::on_canvas(&self.view) == Text::Glyphs)
    }

    /// The pick, while the selection it was made with holds and its column
    /// or row is still there.
    pub(super) fn live_table_pick(&self, cx: &App) -> Option<TablePick> {
        let pick = self
            .table_pick
            .filter(|pick| pick.selection.is_some() && pick.selection == self.selection)?;
        let block = self.document(cx).block(pick.block)?;
        let table = block.kind().table()?;
        let rows = table_cells(block.text()).len();
        let fits = match pick.part {
            Part::Col(col) => col < table.cols(),
            Part::Row(row) => row < rows,
            Part::Whole => true,
        };
        fits.then_some(pick)
    }

    /// The table and cell the caret is in, while the selection stays in one
    /// table.
    fn caret_table_cell(&self, cx: &App) -> Option<(BlockId, usize, usize)> {
        let head = self.caret_table(cx)?;
        let block = self.document(cx).block(head.block)?;
        let (row, col) = flumen_model::cell_at(block.text(), head.offset);
        Some((head.block, row, col))
    }

    /// The table, column, and row under the pointer in the last frame, so
    /// a move onto or off one draws again.
    pub(super) fn table_hover(&self) -> Option<TableHover> {
        let frame = self.frame.as_ref()?;
        let at = self.pointer?;
        frame
            .table_shapes(self.view.page_bounds())
            .iter()
            .filter_map(|shape| Some((shape.block, Placed::of(shape, &self.view)?)))
            .find(|(_, placed)| placed.zone(at))
            .map(|(block, placed)| {
                let (col, row) = (placed.col_at(at.x), placed.row_at(at.y));
                let on = [Part::Whole]
                    .into_iter()
                    .chain(col.map(Part::Col))
                    .chain(row.map(Part::Row))
                    .find(|part| placed.grip(*part).is_some_and(|(_, hit)| hit.contains(&at)));
                (block, col, row, on)
            })
    }

    /// The handles of the tables the pointer is on, the caret is in, or
    /// that hold a pick, an open menu, or a drag.
    pub(super) fn table_handles(&self, frame: &Frame, focused: bool, cx: &App) -> TableHandles {
        let mut shown = TableHandles::default();
        if !self.grips_allowed(cx) {
            return shown;
        }
        let doc = self.document(cx);
        let caret = self.caret_table_cell(cx).filter(|_| focused);
        let pick = self.live_table_pick(cx);
        let menu = match self.layer_menu {
            Some(EditorMenu {
                kind: MenuKind::Table { block, part },
                ..
            }) => Some((block, part)),
            _ => None,
        };
        let drag = self.grip_drag;
        for shape in frame.table_shapes(self.view.page_bounds()) {
            let id = frame.id(shape.block);
            let Some(table) = doc.block(id).and_then(|block| block.kind().table()) else {
                continue;
            };
            let Some(placed) = Placed::of(&shape, &self.view) else {
                continue;
            };
            if let Some(outline) = placed.outline() {
                shown.bands.push((shape.block, outline));
            }
            let pointed = self.pointer.filter(|at| placed.zone(*at));
            let caret = caret.filter(|(block, ..)| *block == id);
            let picked = pick.filter(|pick| pick.block == id).map(|pick| pick.part);
            let menu = menu.filter(|(block, _)| *block == id).map(|(_, part)| part);
            let drag = drag.filter(|drag| drag.block == id);
            if pointed.is_none()
                && caret.is_none()
                && picked.is_none()
                && menu.is_none()
                && drag.is_none()
            {
                continue;
            }
            let col = pointed
                .and_then(|at| placed.col_at(at.x))
                .or(caret.map(|(_, _, col)| col));
            let row = pointed
                .and_then(|at| placed.row_at(at.y))
                .or(caret.map(|(_, row, _)| row));
            let mut parts = vec![Part::Whole];
            for part in [
                col.map(Part::Col),
                row.map(Part::Row),
                picked,
                menu,
                drag.map(|drag| drag.part),
            ]
            .into_iter()
            .flatten()
            {
                if !parts.contains(&part) {
                    parts.push(part);
                }
            }
            let outline = placed.outline().unwrap_or_default();
            let handle = |grip, (bounds, hit)| TableHandle {
                id,
                grip,
                bounds,
                hit,
                table: outline,
                hovered: false,
                picked: matches!(grip, Grip::Pick(part) if Some(part) == picked),
            };
            // First, so where it paints it wins over a grip's reach.
            if let Some(at) = placed.add_row_end() {
                shown.handles.push(handle(Grip::AddRowEnd, (at, at)));
            }
            for part in parts {
                if let Some(at) = placed.grip(part) {
                    shown.handles.push(handle(Grip::Pick(part), at));
                }
            }
            if table.cols() < Table::MAX_COLS {
                for at in placed.add_cols() {
                    shown.handles.push(handle(Grip::AddCol, at));
                }
            }
            if let Some(at) = placed.add_row() {
                shown.handles.push(handle(Grip::AddRow, at));
            }
            if let Some(part) = picked {
                shown.picked.extend(placed.part_rects(part));
            }
            if let Some(GripDrag {
                part,
                moved: true,
                gap: Some(gap),
                ..
            }) = drag
            {
                shown.drop.extend(placed.drop_line(part, gap));
            }
        }
        // Only the handle a press would take lights.
        if let Some(at) = self.pointer
            && let Some(ix) = handle_at(&shown.handles, at)
        {
            shown.handles[ix].hovered = true;
        }
        shown
    }

    /// A press on a table's handle: a strip adds a column or a row, a grip
    /// picks its column, row, or table and opens its menu, and a column's
    /// or a row's grip starts a drag. False when the press isn't on one.
    pub(super) fn press_table_grip(
        &mut self,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(frame) = self.frame.clone() else {
            return false;
        };
        let pointer = self.pointer;
        self.pointer = Some(position);
        let focused = self.focus.is_focused(window);
        let shown = self.table_handles(&frame, focused, cx);
        let Some(ix) = handle_at(&shown.handles, position) else {
            self.pointer = pointer;
            return false;
        };
        let handle = &shown.handles[ix];
        self.use_table_grip(
            handle.id,
            handle.grip,
            handle.bounds,
            Some(position),
            window,
            cx,
        );
        true
    }

    /// What a handle does, from a press or a screen reader's click: a strip
    /// adds a column or a row, and a grip picks its column, row, or table
    /// and opens its menu. A press at `down` on a column's or a row's grip
    /// may go on to drag it.
    fn use_table_grip(
        &mut self,
        id: BlockId,
        grip: Grip,
        bounds: Bounds<Pixels>,
        down: Option<Point<Pixels>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus, cx);
        self.grip_drag = None;
        self.layer_menu = None;
        let Some(table) = self.table_of(id, cx) else {
            return;
        };
        match grip {
            Grip::AddCol => {
                let last = table.cols.saturating_sub(1);
                self.table_op_at(id, (0, last), TableOp::ColRight, window, cx);
            }
            Grip::AddRow | Grip::AddRowEnd => {
                let last = table.rows.saturating_sub(1);
                self.table_op_at(id, (last, 0), TableOp::RowBelow, window, cx);
            }
            Grip::Pick(part) => {
                self.pick_table_part(id, part, window, cx);
                self.layer_menu = Some(EditorMenu {
                    at: menu_spot(part, bounds),
                    kind: MenuKind::Table { block: id, part },
                });
                if let Some(down) = down.filter(|_| part != Part::Whole) {
                    self.grip_drag = Some(GripDrag {
                        block: id,
                        part,
                        down,
                        moved: false,
                        gap: None,
                    });
                }
            }
        }
        cx.notify();
    }

    /// Whether the open menu is a pick's whose column, row, or table is
    /// gone, as after an undo or a delete elsewhere.
    pub(super) fn table_menu_gone(&self, cx: &App) -> bool {
        let Some(EditorMenu {
            kind: MenuKind::Table { block, part },
            ..
        }) = self.layer_menu
        else {
            return false;
        };
        let Some(shape) = self.table_of(block, cx) else {
            return true;
        };
        match part {
            Part::Col(col) => col >= shape.cols,
            Part::Row(row) => row >= shape.rows,
            Part::Whole => false,
        }
    }

    /// Follows a drag from a column's or a row's grip. False when no grip
    /// was pressed.
    pub(super) fn drag_table_grip(
        &mut self,
        event: &MouseMoveEvent,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(mut drag) = self.grip_drag else {
            return false;
        };
        if event.pressed_button != Some(MouseButton::Left) {
            self.grip_drag = None;
            return false;
        }
        self.pointer = Some(event.position);
        let far = f32::from((event.position.x - drag.down.x).abs())
            + f32::from((event.position.y - drag.down.y).abs());
        if !drag.moved && far < DRAG_START {
            return true;
        }
        drag.moved = true;
        self.layer_menu = None;
        drag.gap = self.frame.as_ref().and_then(|frame| {
            let block = frame.index_of(drag.block)?;
            let shape = frame
                .table_shapes(self.view.page_bounds())
                .into_iter()
                .find(|shape| shape.block == block)?;
            Placed::of(&shape, &self.view)?.gap_at(drag.part, event.position)
        });
        self.grip_drag = Some(drag);
        cx.notify();
        true
    }

    /// Lets go of a grip: a drag moves its column or row to where it was
    /// let go, as one step, and the pick goes with it. A press that never
    /// moved leaves the pick and its menu.
    pub(super) fn release_table_grip(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(drag) = self.grip_drag.take() else {
            return false;
        };
        cx.notify();
        let (true, Some(gap)) = (drag.moved, drag.gap) else {
            return true;
        };
        let landed = |from: usize| if gap > from { gap - 1 } else { gap };
        let cell = self.part_cell(drag.block, drag.part, cx);
        let (op, part) = match drag.part {
            Part::Col(col) => (TableOp::MoveCol(landed(col)), Part::Col(landed(col))),
            Part::Row(row) => (TableOp::MoveRow(landed(row)), Part::Row(landed(row))),
            Part::Whole => return true,
        };
        if part == drag.part {
            return true;
        }
        if self.table_op_at(drag.block, cell, op, window, cx) {
            self.table_pick = Some(TablePick {
                block: drag.block,
                part,
                selection: self.selection,
            });
        }
        true
    }

    /// The cell a pick of `part` acts at: in the caret's row or column when
    /// the caret is in that table, so the view stays where it is, else its
    /// first.
    fn part_cell(&self, block: BlockId, part: Part, cx: &App) -> (usize, usize) {
        let caret = self
            .caret_table_cell(cx)
            .filter(|(at, ..)| *at == block)
            .map(|(_, row, col)| (row, col));
        match (part, caret) {
            (Part::Col(col), Some((row, _))) => (row, col),
            (Part::Col(col), None) => (0, col),
            (Part::Row(row), Some((_, col))) => (row, col),
            (Part::Row(row), None) => (row, 0),
            (Part::Whole, at) => at.unwrap_or((0, 0)),
        }
    }

    /// Picks a column, a row, or the whole table: the caret goes to one of
    /// its cells, so the keys act there, and the pick holds while it does.
    fn pick_table_part(
        &mut self,
        block: BlockId,
        part: Part,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let cell = self.part_cell(block, part, cx);
        if let Some(offset) = self.cell_end(block, cell, cx) {
            self.place_caret(Caret { block, offset }, window, cx);
        }
        self.table_pick = Some(TablePick {
            block,
            part,
            selection: self.selection,
        });
    }

    /// The table's column and row counts.
    fn table_of(&self, block: BlockId, cx: &App) -> Option<Shape> {
        let block = self.document(cx).block(block)?;
        let table = block.kind().table()?;
        Some(Shape {
            cols: table.cols(),
            rows: table_cells(block.text()).len(),
            table,
        })
    }

    /// The end of cell `(row, col)` of `block`'s table, as a caret offset.
    fn cell_end(&self, block: BlockId, (row, col): (usize, usize), cx: &App) -> Option<u32> {
        let block = self.document(cx).block(block)?;
        block.kind().table()?;
        let cells = table_cells(block.text());
        let line = cells.get(row)?;
        Some(line.get(col).or(line.last())?.end)
    }

    /// Does `op` at cell `(row, col)` of `block`'s table, putting the caret
    /// there first, as one undo step. False when it can't.
    pub(super) fn table_op_at(
        &mut self,
        block: BlockId,
        cell: (usize, usize),
        op: TableOp,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.marked.is_some() {
            return false;
        }
        let Some(offset) = self.cell_end(block, cell, cx) else {
            return false;
        };
        let at = Caret { block, offset };
        if self.selection != Some(Selection::caret(at)) {
            self.place_caret(at, window, cx);
        }
        self.begin_input();
        self.layer_menu = None;
        self.table_pick = None;
        self.apply(
            |_, _| Some(flumen_model::Edit::Table { at, op }),
            window,
            cx,
        )
    }

    /// `Delete` or `Backspace` on a pick takes its column, row, or table
    /// away. False with nothing picked.
    pub(super) fn delete_table_pick(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(pick) = self.live_table_pick(cx) else {
            return false;
        };
        let cell = self.part_cell(pick.block, pick.part, cx);
        let op = match pick.part {
            Part::Col(_) => TableOp::RemoveCol,
            Part::Row(_) => TableOp::RemoveRow,
            Part::Whole => TableOp::RemoveTable,
        };
        self.table_op_at(pick.block, cell, op, window, cx);
        true
    }

    /// `Escape` lets a pick go. False with nothing picked.
    pub(super) fn drop_table_pick(&mut self, cx: &mut Context<Self>) -> bool {
        if self.live_table_pick(cx).is_none() {
            return false;
        }
        self.table_pick = None;
        cx.notify();
        true
    }

    /// `Shift+F10` on a pick opens its menu at its grip. False with nothing
    /// picked.
    pub(super) fn open_table_pick_menu(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(pick) = self.live_table_pick(cx) else {
            return false;
        };
        let frame = self.fresh_frame(window, cx);
        let shown = self.table_handles(&frame, true, cx);
        let Some(grip) = shown
            .handles
            .iter()
            .find(|handle| handle.id == pick.block && handle.grip == Grip::Pick(pick.part))
        else {
            return false;
        };
        self.layer_menu = Some(EditorMenu {
            at: menu_spot(pick.part, grip.bounds),
            kind: MenuKind::Table {
                block: pick.block,
                part: pick.part,
            },
        });
        cx.notify();
        true
    }

    /// The palette's moves: the caret's column one place left or right, or
    /// its row one place up or down.
    pub(super) fn move_table_part(
        &mut self,
        by: isize,
        col: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((block, row, at)) = self.caret_table_cell(cx) else {
            return;
        };
        let from = if col { at } else { row };
        let Some(to) = from.checked_add_signed(by) else {
            return;
        };
        let op = match col {
            true => TableOp::MoveCol(to),
            false => TableOp::MoveRow(to),
        };
        self.table_op_at(block, (row, at), op, window, cx);
    }

    /// The palette's Delete table: the caret's table goes, leaving a line.
    pub(super) fn delete_caret_table(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((block, row, col)) = self.caret_table_cell(cx) {
            self.table_op_at(block, (row, col), TableOp::RemoveTable, window, cx);
        }
    }

    /// The rows of a pick's menu: a column's inserts, Delete, and
    /// alignment; a row's inserts, Delete, and for the first the header; the
    /// whole table's Delete table and header.
    pub(super) fn table_part_rows(
        &self,
        block: BlockId,
        part: Part,
        cx: &App,
    ) -> Vec<MenuRow<Self>> {
        let Some(shape) = self.table_of(block, cx) else {
            return vec![];
        };
        let row = move |id: &'static str, name: &'static str, cell: (usize, usize), op: TableOp| {
            MenuRow::new(id, name, move |e: &mut Self, w, cx| {
                e.table_op_at(block, cell, op, w, cx);
            })
        };
        let header = |cell| {
            let name = match shape.table.header {
                true => tr("Remove header row"),
                false => tr("Make first row a header"),
            };
            row("menu-table-header", name, cell, TableOp::ToggleHeader).rule()
        };
        match part {
            Part::Col(col) => {
                let cell = self.part_cell(block, part, cx);
                let mut rows = match shape.cols < Table::MAX_COLS {
                    true => vec![
                        row(
                            "menu-table-col-left",
                            tr("Insert column left"),
                            cell,
                            TableOp::ColLeft,
                        )
                        .keys("Ctrl+Alt+Left"),
                        row(
                            "menu-table-col-right",
                            tr("Insert column right"),
                            cell,
                            TableOp::ColRight,
                        )
                        .keys("Ctrl+Alt+Right"),
                    ],
                    false => vec![
                        MenuRow::new(
                            "menu-table-col-full",
                            tr("At most 12 columns"),
                            |_: &mut Self, _, _| {},
                        )
                        .enabled(false),
                    ],
                };
                rows.push(
                    row(
                        "menu-table-remove-col",
                        tr("Delete column"),
                        cell,
                        TableOp::RemoveCol,
                    )
                    .keys("Del")
                    .rule(),
                );
                let now = match shape.table.align(col) {
                    ColAlign::None => ColAlign::Left,
                    align => align,
                };
                for (k, (id, name, align)) in [
                    ("menu-table-align-left", tr("Align left"), ColAlign::Left),
                    (
                        "menu-table-align-center",
                        tr("Align centre"),
                        ColAlign::Center,
                    ),
                    ("menu-table-align-right", tr("Align right"), ColAlign::Right),
                ]
                .into_iter()
                .enumerate()
                {
                    let mut item = row(id, name, cell, TableOp::Align(align));
                    if align == now {
                        item = item.keys("\u{2713}");
                    }
                    rows.push(if k == 0 { item.rule() } else { item });
                }
                rows
            }
            Part::Row(at) => {
                let cell = self.part_cell(block, part, cx);
                let mut rows = vec![
                    row(
                        "menu-table-row-above",
                        tr("Insert row above"),
                        cell,
                        TableOp::RowAbove,
                    )
                    .keys("Ctrl+Alt+Up"),
                    row(
                        "menu-table-row-below",
                        tr("Insert row below"),
                        cell,
                        TableOp::RowBelow,
                    )
                    .keys("Ctrl+Alt+Down"),
                    row(
                        "menu-table-remove-row",
                        tr("Delete row"),
                        cell,
                        TableOp::RemoveRow,
                    )
                    .keys("Del")
                    .rule(),
                ];
                if at == 0 {
                    rows.push(header(cell));
                }
                rows
            }
            Part::Whole => vec![
                row(
                    "menu-table-delete",
                    tr("Delete table"),
                    self.part_cell(block, part, cx),
                    TableOp::RemoveTable,
                )
                .keys("Del"),
                header(self.part_cell(block, part, cx)),
            ],
        }
    }

    /// What a screen reader hears for a pick, in place of the caret's cell.
    pub(super) fn spoken_table_pick(&self, cx: &App) -> Option<String> {
        let pick = self.live_table_pick(cx)?;
        let shape = self.table_of(pick.block, cx)?;
        let what = match pick.part {
            Part::Col(col) => trf!(
                "Table, column {column} of {count} picked",
                column = col + 1,
                count = shape.cols
            ),
            Part::Row(0) if shape.table.header => tr("Table, header row picked").to_owned(),
            Part::Row(row) => trf!(
                "Table, row {row} of {count} picked",
                row = row + 1,
                count = shape.rows
            ),
            Part::Whole => trf!(
                "Table picked: {columns}, {rows}",
                columns = trn!("{count} column", "{count} columns", shape.cols),
                rows = trn!("{count} row", "{count} rows", shape.rows)
            ),
        };
        Some(crate::platform::keys_in(&trf!(
            "{what}. Delete removes it; Shift+F10 opens its menu.",
            what = what
        )))
    }

    /// The handles shown, as buttons a screen reader finds where they
    /// paint, each with its tooltip over where a press takes it. They take
    /// no press: the painted handles do.
    pub(super) fn table_grip_nodes(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let editor = cx.entity().downgrade();
        // The layer they go in starts where the note's view does.
        let corner = self.view.viewport().origin;
        self.grip_nodes
            .iter()
            .enumerate()
            .map(|(k, (id, grip, bounds, hit))| {
                let (editor, id, grip, bounds, hit) = (editor.clone(), *id, *grip, *bounds, *hit);
                let (name, ways) = grip.named();
                div()
                    .id(("table-grip-node", k))
                    .role(Role::Button)
                    .aria_label(key_sheet::tip(&name, &ways, cx))
                    .tooltip(key_sheet::tooltip(name, &ways))
                    // A screen reader's click does what a press does.
                    .on_a11y_action(gpui::AccessibleAction::Click, move |_, window, cx| {
                        let _ = editor.update(cx, |editor, cx| {
                            editor.use_table_grip(id, grip, bounds, None, window, cx)
                        });
                    })
                    .absolute()
                    .left(hit.left() - corner.x)
                    .top(hit.top() - corner.y)
                    .w(hit.size.width)
                    .h(hit.size.height)
                    .into_any_element()
            })
            .collect()
    }

    /// Keeps the handles a frame shows for their buttons and tooltips.
    /// True when they changed, so the next frame renders them, since this
    /// frame rendered before it placed them.
    pub(super) fn note_grip_nodes(&mut self, shown: &TableHandles) -> bool {
        let nodes: Vec<(BlockId, Grip, Bounds<Pixels>, Bounds<Pixels>)> = shown
            .handles
            .iter()
            .map(|handle| (handle.id, handle.grip, handle.bounds, handle.hit))
            .collect();
        let changed = nodes != self.grip_nodes;
        self.grip_nodes = nodes;
        changed
    }
}

/// A table's column count and row count, with its kind.
struct Shape {
    cols: usize,
    rows: usize,
    table: Table,
}

/// The handle a press at `at` takes: of those under it, the one whose
/// table is nearest, and of one table's, the first.
fn handle_at(handles: &[TableHandle], at: Point<Pixels>) -> Option<usize> {
    let far = |rect: Bounds<Pixels>| {
        let dx = (rect.left() - at.x).max(at.x - rect.right()).max(px(0.));
        let dy = (rect.top() - at.y).max(at.y - rect.bottom()).max(px(0.));
        f32::from(dx + dy)
    };
    handles
        .iter()
        .enumerate()
        .filter(|(_, handle)| handle.hit.contains(&at))
        .min_by(|(_, a), (_, b)| far(a.table).total_cmp(&far(b.table)))
        .map(|(ix, _)| ix)
}

/// Where a pick's menu opens: under a column's grip or the corner's, and
/// beside a row's.
fn menu_spot(part: Part, grip: Bounds<Pixels>) -> Point<Pixels> {
    match part {
        Part::Row(_) => point(grip.right() + px(6.), grip.top()),
        Part::Col(_) | Part::Whole => point(grip.left(), grip.bottom() + px(6.)),
    }
}

/// The handles over the tables: grips as small rounded bars, faint at
/// rest, darker under the pointer, and in the accent colour when picked;
/// the add strips as a faint band with a plus; a pick's tint; and the line
/// where a dragged column or row lands.
pub(super) fn paint_table_handles(shown: &TableHandles, theme: &Theme, window: &mut Window) {
    for rect in &shown.picked {
        window.paint_quad(
            fill(*rect, theme.selection.opacity(0.35))
                .border_widths(px(1.))
                .border_color(theme.accent),
        );
    }
    for handle in &shown.handles {
        let bounds = handle.bounds;
        match handle.grip {
            Grip::Pick(_) => {
                let color = match (handle.picked, handle.hovered) {
                    (true, _) => theme.accent,
                    (false, true) => theme.muted,
                    (false, false) => theme.faint,
                };
                let radius = bounds.size.width.min(bounds.size.height) / 2.;
                window.paint_quad(fill(bounds, color).corner_radii(radius));
            }
            Grip::AddCol | Grip::AddRow | Grip::AddRowEnd => {
                let (ground, ink) = match handle.hovered {
                    true => (theme.selected, theme.text),
                    false => (theme.hover, theme.muted),
                };
                match handle.grip {
                    // A round button, with a hairline so it reads on a white
                    // sheet.
                    Grip::AddRowEnd => window.paint_quad(
                        fill(bounds, ground)
                            .corner_radii(bounds.size.width / 2.)
                            .border_widths(px(1.))
                            .border_color(theme.border),
                    ),
                    _ => window.paint_quad(fill(bounds, ground).corner_radii(px(3.))),
                }
                let mid = bounds.center();
                let arm = px(4.).min(bounds.size.height / 2. - px(1.)).max(px(1.));
                let line = px(1.);
                window.paint_quad(fill(
                    Bounds::new(point(mid.x - arm, mid.y - line / 2.), size(arm * 2., line)),
                    ink,
                ));
                window.paint_quad(fill(
                    Bounds::new(point(mid.x - line / 2., mid.y - arm), size(line, arm * 2.)),
                    ink,
                ));
            }
        }
    }
    for line in &shown.drop {
        window.paint_quad(fill(*line, theme.accent));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn placed() -> Placed {
        // Three columns 60 wide, three rows 30 tall, from (100, 200).
        Placed {
            cols: vec![
                (px(100.), px(160.)),
                (px(160.), px(220.)),
                (px(220.), px(280.)),
            ],
            rows: vec![
                (0, px(200.), px(230.)),
                (1, px(230.), px(260.)),
                (2, px(260.), px(290.)),
            ],
            row_count: 3,
            pieces: vec![Bounds::from_corners(
                point(px(100.), px(200.)),
                point(px(280.), px(290.)),
            )],
            below: None,
            gutter: None,
        }
    }

    #[test]
    fn the_round_add_row_button_sits_in_the_gutter_clear_of_the_grips() {
        let mut placed = placed();
        assert!(
            placed.add_row_end().is_none(),
            "the full strip shows: one plus is enough"
        );
        assert!(placed.add_row().is_some());
        // A line 8 below the table leaves the strip thin: the button shows.
        placed.below = Some(px(298.));
        let button = placed.add_row_end().unwrap();
        assert!(
            placed.add_row().is_none(),
            "the button shows, so the thin strip doesn't"
        );
        assert!(
            button.right() < px(100.),
            "left of the table, off the text: {button:?}"
        );
        assert_eq!(button.center().y, px(290.), "level with the bottom border");
        let (row_grip, _) = placed.grip(Part::Row(2)).unwrap();
        assert!(
            !row_grip.intersects(&button),
            "clear of the last row's grip"
        );
        let mut short = placed;
        short.rows = vec![
            (0, px(200.), px(230.)),
            (1, px(230.), px(260.)),
            (2, px(260.), px(272.)),
        ];
        short.pieces[0].size.height = px(72.);
        assert!(
            short.add_row_end().is_none(),
            "a short last row's grip would overlap it"
        );
        let mut boxed = super::tests::placed();
        boxed.below = Some(px(298.));
        boxed.gutter = Some(px(6.));
        assert!(
            boxed.add_row_end().is_none(),
            "no room in a tight box: the strip does it"
        );
        boxed.gutter = Some(px(15.));
        assert!(boxed.add_row_end().is_some());
    }

    #[test]
    fn grips_sit_outside_the_table_and_never_overlap() {
        let placed = placed();
        let (corner, corner_hit) = placed.grip(Part::Whole).unwrap();
        let (col, col_hit) = placed.grip(Part::Col(0)).unwrap();
        let (row, row_hit) = placed.grip(Part::Row(0)).unwrap();
        let table = placed.pieces[0];
        for paint in [corner, col, row] {
            assert!(
                !paint.intersects(&table),
                "a grip paints off the cells: {paint:?}"
            );
        }
        assert!(!corner_hit.intersects(&col_hit) && !corner_hit.intersects(&row_hit));
        assert!(
            col.center().x == px(130.) && col.bottom() <= px(200.),
            "above its column's middle"
        );
        assert!(
            row.center().y == px(215.) && row.right() <= px(100.),
            "before its row's middle"
        );
        assert!(placed.grip(Part::Col(3)).is_none() && placed.grip(Part::Row(3)).is_none());
    }

    #[test]
    fn strips_add_on_the_right_and_under_the_last_row_only() {
        let placed = placed();
        let (col_strip, _) = placed.add_cols()[0];
        assert!(col_strip.left() > px(280.) && col_strip.size.height == px(90.));
        let (row_strip, _) = placed.add_row().unwrap();
        assert!(row_strip.top() > px(290.) && row_strip.size.width == px(180.));
        let mut first_sheet = placed;
        first_sheet.rows.pop();
        assert!(
            first_sheet.add_row().is_none(),
            "the last row is on the next sheet"
        );
    }

    #[test]
    fn a_line_right_under_the_table_keeps_its_clicks() {
        let mut placed = placed();
        let (paint, hit) = placed.add_row().unwrap();
        assert_eq!(paint, hit, "a press takes the strip only where it paints");
        // A paragraph's line box starts 8 under the table, in a box with no
        // gutter for the round button, so the thin strip adds the row.
        placed.below = Some(px(298.));
        placed.gutter = Some(px(6.));
        let (paint, hit) = placed.add_row().unwrap();
        assert_eq!(paint, hit);
        assert!(
            paint.top() > px(290.) && paint.bottom() < px(298.),
            "the strip keeps above the line: {paint:?}"
        );
        placed.below = Some(px(292.));
        assert!(placed.add_row().is_none(), "no room, no strip");
    }

    #[test]
    fn of_two_tables_handles_the_nearer_one_wins() {
        let handle = |table: Bounds<Pixels>, grip| TableHandle {
            id: BlockId::from_bytes(&[0; 16]).unwrap(),
            grip,
            bounds: table,
            hit: Bounds::from_corners(point(px(100.), px(291.)), point(px(280.), px(305.))),
            table,
            hovered: false,
            picked: false,
        };
        let first = Bounds::from_corners(point(px(100.), px(200.)), point(px(280.), px(290.)));
        let second = Bounds::from_corners(point(px(100.), px(302.)), point(px(280.), px(400.)));
        let handles = [
            handle(first, Grip::AddRow),
            handle(second, Grip::Pick(Part::Col(0))),
        ];
        assert_eq!(
            handle_at(&handles, point(px(150.), px(293.))),
            Some(0),
            "nearer the first table"
        );
        assert_eq!(
            handle_at(&handles, point(px(150.), px(300.))),
            Some(1),
            "nearer the second"
        );
        assert_eq!(handle_at(&handles, point(px(150.), px(320.))), None);
    }

    #[test]
    fn a_drag_lands_between_columns_and_rows_by_their_middles() {
        let placed = placed();
        let at = |x: f32, y: f32| point(px(x), px(y));
        assert_eq!(placed.gap_at(Part::Col(0), at(120., 0.)), Some(0));
        assert_eq!(placed.gap_at(Part::Col(0), at(200., 0.)), Some(2));
        assert_eq!(placed.gap_at(Part::Col(0), at(400., 0.)), Some(3));
        assert_eq!(placed.gap_at(Part::Row(2), at(0., 210.)), Some(0));
        assert_eq!(placed.gap_at(Part::Row(0), at(0., 280.)), Some(3));
        assert_eq!(placed.drop_line(Part::Col(0), 3)[0].left(), px(279.));
        assert_eq!(placed.col_at(px(170.)), Some(1));
        assert_eq!(placed.row_at(px(265.)), Some(2));
        assert!(placed.zone(at(270., 300.)) && !placed.zone(at(270., 320.)));
    }
}
