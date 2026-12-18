//! A table's keys and menu: Tab and Shift+Tab move between its cells, and
//! the right-click menu, Shift+F10, and the palette add and remove its rows
//! and columns, step a column's alignment, turn its header on or off, and
//! delete the table; `Ctrl+Alt` and an arrow add a column or a row. Each is
//! one `Edit::Table`, so undo takes it back whole. Its handles for the
//! mouse are in `table_grips.rs`.

use crate::i18n::tr;
use flumen_model::{ColAlign, Edit, Point as Caret, TableOp};
use gpui::{App, Context, Window};

use super::DocumentEditor;
use crate::context_menu::MenuRow;

impl DocumentEditor {
    /// The caret's place, when the caret is in a table and any selection
    /// stays in it.
    pub(super) fn caret_table(&self, cx: &App) -> Option<Caret> {
        let selection = self.selection?;
        let head = selection.head;
        let in_table = self
            .document(cx)
            .block(head.block)
            .is_some_and(|block| block.kind().is_table());
        (in_table && selection.anchor.block == head.block).then_some(head)
    }

    /// Where the keys are in the editor, as the keys sheet names its key
    /// contexts: a picked connection or box, a note space with nothing to
    /// type into, or text, as `render` sets its key context.
    pub(super) fn key_place(&self) -> crate::key_sheet::Place {
        use super::pointer::Pointer;
        use crate::key_sheet as sheet;
        let no_caret = self.canvas.is_some() && self.selection.is_none();
        match self.canvas.as_ref().map(|canvas| &canvas.pointer) {
            Some(Pointer::Line { .. }) if no_caret => sheet::PICKED_LINE,
            Some(Pointer::Selected { picked })
                if no_caret && super::connect::lone(picked).is_some() =>
            {
                sheet::PICKED_BOX
            }
            _ if no_caret => sheet::SPACE,
            _ => sheet::PAGE,
        }
    }

    /// The keys sheet's group for where the caret is: its table, callout,
    /// or card, else the note space or the page.
    pub fn keys_group(&self, cx: &App) -> crate::key_sheet::Group {
        use crate::key_sheet::Group;
        let kind = self
            .selection
            .and_then(|at| self.document(cx).block(at.head.block))
            .map(|block| block.kind());
        match kind {
            Some(kind) if kind.is_table() => Group::Table,
            Some(flumen_model::BlockKind::Callout(_)) => Group::Callout,
            Some(flumen_model::BlockKind::Card) => Group::Cards,
            _ if self.canvas.is_some() => Group::Space,
            _ => Group::Page,
        }
    }

    /// Does `op` at the caret's cell. False when the caret isn't in a
    /// table.
    pub(super) fn table_op(
        &mut self,
        op: TableOp,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.caret_table(cx).is_none() || self.marked.is_some() {
            return false;
        }
        self.begin_input();
        self.layer_menu = None;
        self.apply(|_, at| Some(Edit::Table { at: at.head, op }), window, cx)
    }

    /// `Shift+F10` or the menu key in a table opens the right-click menu
    /// at the caret, with the table's rows in it. False outside a table.
    pub(super) fn open_table_menu_by_keys(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(head) = self.caret_table(cx) else {
            return false;
        };
        let frame = self.fresh_frame(window, cx);
        let Some(block) = frame.index_of(head.block) else {
            return false;
        };
        let spot = super::surface::Spot {
            block,
            offset: head.offset,
        };
        let Some(caret) = frame.caret_rect(spot, self.affinity) else {
            return false;
        };
        let at = self.view.to_screen(caret);
        self.layer_menu = Some(super::layer_menu::EditorMenu {
            at: gpui::point(at.left(), at.bottom()),
            kind: super::layer_menu::MenuKind::Text,
        });
        cx.notify();
        true
    }

    /// The table's rows of the right-click menu: rows and columns in and
    /// out, the column's alignment, and the header. Empty outside a table.
    pub(super) fn table_rows(&self, cx: &App) -> Vec<MenuRow<Self>> {
        let Some(head) = self.caret_table(cx) else {
            return vec![];
        };
        let doc = self.document(cx);
        let Some(block) = doc.block(head.block) else {
            return vec![];
        };
        let Some(table) = block.kind().table() else {
            return vec![];
        };
        let (_, col) = flumen_model::cell_at(block.text(), head.offset);
        let row = |id: &'static str, name: &'static str, op: TableOp| {
            MenuRow::new(id, name, move |e: &mut Self, w, cx| {
                e.table_op(op, w, cx);
            })
        };
        let align = match table.align(col).next() {
            ColAlign::Center => tr("Centre column"),
            ColAlign::Right => tr("Align column right"),
            ColAlign::None | ColAlign::Left => tr("Align column left"),
        };
        let header = match table.header {
            true => tr("Remove header row"),
            false => tr("Make first row a header"),
        };
        let wide = table.cols() < flumen_model::Table::MAX_COLS;
        let mut rows = vec![
            row(
                "menu-table-row-above",
                tr("Insert row above"),
                TableOp::RowAbove,
            )
            .keys("Ctrl+Alt+Up")
            .rule(),
            row(
                "menu-table-row-below",
                tr("Insert row below"),
                TableOp::RowBelow,
            )
            .keys("Ctrl+Alt+Down"),
        ];
        match wide {
            true => rows.extend([
                row(
                    "menu-table-col-left",
                    tr("Insert column left"),
                    TableOp::ColLeft,
                )
                .keys("Ctrl+Alt+Left"),
                row(
                    "menu-table-col-right",
                    tr("Insert column right"),
                    TableOp::ColRight,
                )
                .keys("Ctrl+Alt+Right"),
            ]),
            // A full table says why it takes no more columns.
            false => rows.push(
                MenuRow::new(
                    "menu-table-col-full",
                    tr("At most 12 columns"),
                    |_: &mut Self, _, _| {},
                )
                .enabled(false),
            ),
        }
        rows.extend([
            row(
                "menu-table-remove-row",
                tr("Delete row"),
                TableOp::RemoveRow,
            ),
            row(
                "menu-table-remove-col",
                tr("Delete column"),
                TableOp::RemoveCol,
            ),
            row("menu-table-align", align, TableOp::StepAlign),
            row("menu-table-header", header, TableOp::ToggleHeader),
            row(
                "menu-table-delete",
                tr("Delete table"),
                TableOp::RemoveTable,
            ),
        ]);
        rows
    }
}

/// What a screen reader hears for a caret at `offset` in a table: that it
/// is a table, where the cell is, and the cell's text.
pub(super) fn spoken_cell(block: &flumen_model::Block, offset: u32) -> Option<String> {
    let table = block.kind().table()?;
    let cells = flumen_model::table_cells(block.text());
    let (row, col) = flumen_model::cell_at(block.text(), offset);
    let range = cells.get(row)?.get(col)?.clone();
    let text = &block.text()[range.start as usize..range.end as usize];
    let header = match (table.header, row) {
        (true, 0) => tr("header row").to_owned(),
        _ => trf!("row {row} of {count}", row = row + 1, count = cells.len()),
    };
    Some(trf!(
        "Table, {row}, column {column} of {count}: {text}",
        row = header,
        column = col + 1,
        count = table.cols(),
        text = text
    ))
}
