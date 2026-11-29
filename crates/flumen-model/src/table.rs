//! A table: one block whose text holds the cells, parted by tabs, and the
//! rows, parted by line breaks. Marks and links run over the whole text, so
//! a cell can hold bold or a link. What the text can't say, how many
//! columns there are, whether the first row is a header, and each column's
//! alignment, travels in the kind.

use std::ops::Range;

use crate::document::{BlockKind, Document, Point};

/// How a column's cells sit across it.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum ColAlign {
    /// No alignment of its own: on the left, written `---` in Markdown.
    #[default]
    None,
    Left,
    Center,
    Right,
}

impl ColAlign {
    /// The letter `block_table.align` stores for it.
    pub fn key(self) -> char {
        match self {
            ColAlign::None => '-',
            ColAlign::Left => 'l',
            ColAlign::Center => 'c',
            ColAlign::Right => 'r',
        }
    }

    pub fn from_key(key: char) -> Option<ColAlign> {
        Some(match key {
            '-' => ColAlign::None,
            'l' => ColAlign::Left,
            'c' => ColAlign::Center,
            'r' => ColAlign::Right,
            _ => return None,
        })
    }

    /// How much of the room a cell leaves it sits right by: 0 on the left,
    /// a half when centred, 1 on the right.
    pub fn share(self) -> f32 {
        match self {
            ColAlign::None | ColAlign::Left => 0.,
            ColAlign::Center => 0.5,
            ColAlign::Right => 1.,
        }
    }

    /// The alignment after this one, as the menu steps: left, centre,
    /// right, then none again.
    pub fn next(self) -> ColAlign {
        match self {
            ColAlign::None | ColAlign::Left => ColAlign::Center,
            ColAlign::Center => ColAlign::Right,
            ColAlign::Right => ColAlign::None,
        }
    }
}

/// What a table block is besides its text.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Table {
    cols: u8,
    /// Its first row is a header, bold and shaded.
    pub header: bool,
    align: [ColAlign; Table::MAX_COLS],
}

impl Table {
    /// At most this many columns.
    pub const MAX_COLS: usize = 12;

    /// A table of `cols` columns, between 1 and `MAX_COLS`, none aligned.
    pub fn new(cols: usize, header: bool) -> Table {
        Table {
            cols: cols.clamp(1, Table::MAX_COLS) as u8,
            header,
            align: [ColAlign::None; Table::MAX_COLS],
        }
    }

    /// A table from its stored columns: a column count and one letter per
    /// column. `None` when they don't agree or a letter isn't one of `lcr-`.
    pub fn from_stored(cols: i64, header: bool, align: &str) -> Option<Table> {
        let count = usize::try_from(cols).ok()?;
        if !(1..=Table::MAX_COLS).contains(&count) || align.chars().count() != count {
            return None;
        }
        let mut table = Table::new(count, header);
        for (col, key) in align.chars().enumerate() {
            table.align[col] = ColAlign::from_key(key)?;
        }
        Some(table)
    }

    pub fn cols(&self) -> usize {
        usize::from(self.cols)
    }

    pub fn align(&self, col: usize) -> ColAlign {
        self.align.get(col).copied().unwrap_or_default()
    }

    /// The columns' alignments, one per column.
    pub fn aligns(&self) -> &[ColAlign] {
        &self.align[..self.cols()]
    }

    /// The letters `block_table.align` stores, one per column.
    pub fn align_key(&self) -> String {
        self.aligns().iter().map(|align| align.key()).collect()
    }

    pub fn with_align(mut self, col: usize, align: ColAlign) -> Table {
        if col < self.cols() {
            self.align[col] = align;
        }
        self
    }

    pub fn with_header(self, header: bool) -> Table {
        Table { header, ..self }
    }

    /// The same table with `cols` columns: new ones on the right take no
    /// alignment, and columns past `cols` drop theirs.
    pub fn with_cols(mut self, cols: usize) -> Table {
        let cols = cols.clamp(1, Table::MAX_COLS);
        let old = self.cols();
        for align in &mut self.align[cols..] {
            *align = ColAlign::None;
        }
        if old < cols {
            for align in &mut self.align[old..cols] {
                *align = ColAlign::None;
            }
        }
        self.cols = cols as u8;
        self
    }

    /// The same table with a column put in at `col`, which takes `align`.
    /// `None` when it is already as wide as a table goes.
    fn with_col_at(self, col: usize, align: ColAlign) -> Option<Table> {
        if self.cols() >= Table::MAX_COLS {
            return None;
        }
        let mut aligns = self.aligns().to_vec();
        aligns.insert(col.min(aligns.len()), align);
        Some(self.with_aligns(&aligns))
    }

    /// The same table without column `col`. `None` for its only column.
    fn without_col(self, col: usize) -> Option<Table> {
        if self.cols() <= 1 || col >= self.cols() {
            return None;
        }
        let mut aligns = self.aligns().to_vec();
        aligns.remove(col);
        Some(self.with_aligns(&aligns))
    }

    fn with_aligns(self, aligns: &[ColAlign]) -> Table {
        let mut table = Table::new(aligns.len(), self.header);
        for (col, align) in aligns.iter().enumerate() {
            table.align[col] = *align;
        }
        table
    }
}

/// The cells of a table's text, row by row, each as its byte range. A text
/// always has one row of one cell at least.
pub fn table_cells(text: &str) -> Vec<Vec<Range<u32>>> {
    let mut rows = vec![];
    let mut start = 0u32;
    for line in text.split('\n') {
        let mut cells = vec![];
        let mut cell = start;
        for part in line.split('\t') {
            let end = cell + part.len() as u32;
            cells.push(cell..end);
            cell = end + 1;
        }
        start += line.len() as u32 + 1;
        rows.push(cells);
    }
    rows
}

/// The row and column of the cell `offset` is in: the cell that ends at it
/// when it sits on a tab, as a caret there does.
pub fn cell_at(text: &str, offset: u32) -> (usize, usize) {
    let cells = table_cells(text);
    for (row, line) in cells.iter().enumerate() {
        for (col, cell) in line.iter().enumerate() {
            if offset <= cell.end {
                return (row, col);
            }
        }
    }
    let last = cells.len() - 1;
    (last, cells[last].len() - 1)
}

/// How many cells the longest row of `text` has.
pub fn widest_row(text: &str) -> usize {
    text.split('\n')
        .map(|line| line.matches('\t').count() + 1)
        .max()
        .unwrap_or(1)
}

/// What a change to a table does, at the cell a caret is in.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TableOp {
    /// `Tab`: the end of the next cell. In the last cell it adds a row
    /// first.
    Next,
    /// `Shift+Tab`: the end of the cell before, or stays in the first one.
    Prev,
    /// `Enter`: the end of the cell below. From the last row the caret
    /// leaves the table for the line after it.
    Down,
    RowAbove,
    RowBelow,
    ColLeft,
    ColRight,
    RemoveRow,
    RemoveCol,
    /// Steps the caret's column through left, centre, right, and none.
    StepAlign,
    /// Gives the caret's column this alignment.
    Align(ColAlign),
    /// Turns the first row's header on or off.
    ToggleHeader,
    /// Moves the caret's column, its cells, marks, and alignment, so it
    /// is column `to` after, counted as the columns are then.
    MoveCol(usize),
    /// Moves the caret's row so it is row `to` after.
    MoveRow(usize),
    /// Takes the whole table away, leaving an empty line.
    RemoveTable,
}

/// A text change one table op makes: replace `range` of the block's text
/// with `text`, in order from the end of the text to its start, so every
/// range is in the text as it was.
pub(crate) struct Splice {
    pub(crate) range: Range<u32>,
    pub(crate) text: String,
}

/// What `op` at `offset` makes of a table: the splices, in order from the
/// end of the text, the kind after, and the caret after as an offset in the
/// new text. `None` when it can't, as for a thirteenth column. A table left
/// without rows or columns is `Plan::Remove`.
pub(crate) enum Plan {
    Change {
        splices: Vec<Splice>,
        table: Table,
        caret: u32,
    },
    /// The caret leaves the table for the line after it.
    Leave,
    Remove,
    /// The table's cells in a new order: `text` in place of the old, and
    /// each moved cell's start in it with the range it came from, so its
    /// marks and links go with it.
    Reorder {
        text: String,
        moved: Vec<(u32, Range<u32>)>,
        table: Table,
        caret: u32,
    },
}

pub(crate) fn plan(table: Table, text: &str, offset: u32, op: TableOp) -> Option<Plan> {
    let cells = table_cells(text);
    let (row, col) = cell_at(text, offset);
    let cols = table.cols();
    let blank_row = "\t".repeat(cols.saturating_sub(1));
    let change = |splices, table, caret| {
        Some(Plan::Change {
            splices,
            table,
            caret,
        })
    };
    let last_row = cells.len() - 1;
    match op {
        TableOp::Next => {
            if let Some(cell) = cells[row]
                .get(col + 1)
                .or(cells.get(row + 1).map(|r| &r[0]))
            {
                return change(vec![], table, cell.end);
            }
            let end = text.len() as u32;
            let splice = Splice {
                range: end..end,
                text: format!("\n{blank_row}"),
            };
            change(vec![splice], table, end + 1)
        }
        TableOp::Prev => {
            let cell = match col {
                0 if row == 0 => cells[0][0].clone(),
                0 => cells[row - 1][cells[row - 1].len() - 1].clone(),
                _ => cells[row][col - 1].clone(),
            };
            change(vec![], table, cell.end)
        }
        TableOp::Down => match cells.get(row + 1) {
            Some(below) => {
                let cell = below.get(col).unwrap_or(&below[below.len() - 1]);
                change(vec![], table, cell.end)
            }
            None => Some(Plan::Leave),
        },
        TableOp::RowAbove => {
            let at = cells[row][0].start;
            let splice = Splice {
                range: at..at,
                text: format!("{blank_row}\n"),
            };
            change(vec![splice], table, at)
        }
        TableOp::RowBelow => {
            let at = cells[row][cells[row].len() - 1].end;
            let splice = Splice {
                range: at..at,
                text: format!("\n{blank_row}"),
            };
            change(vec![splice], table, at + 1)
        }
        TableOp::RemoveRow => {
            if cells.len() == 1 {
                return Some(Plan::Remove);
            }
            let start = cells[row][0].start;
            let end = cells[row][cells[row].len() - 1].end;
            // The line break after the row goes with it, or for the last
            // row the one before it.
            let range = match row == last_row {
                true => start - 1..end,
                false => start..end + 1,
            };
            let caret = match row == last_row {
                true => cells[row - 1][0].start,
                false => start,
            };
            change(
                vec![Splice {
                    range,
                    text: String::new(),
                }],
                table,
                caret,
            )
        }
        TableOp::ColLeft | TableOp::ColRight => {
            let at = if op == TableOp::ColLeft { col } else { col + 1 };
            let table = table.with_col_at(at, ColAlign::None)?;
            let mut splices = vec![];
            let mut caret = 0;
            for line in cells.iter().rev() {
                // A new cell before cell `at`, or after the row's last.
                let (pos, insert) = match line.get(at) {
                    Some(cell) => (cell.start, "\t"),
                    None => (line[line.len() - 1].end, "\t"),
                };
                splices.push(Splice {
                    range: pos..pos,
                    text: insert.to_owned(),
                });
            }
            // The caret goes to the new cell in its own row: every row
            // above gained one tab.
            let line = &cells[row];
            let before = row as u32;
            caret += match line.get(at) {
                Some(cell) => cell.start + before,
                None => line[line.len() - 1].end + before + 1,
            };
            change(splices, table, caret)
        }
        TableOp::RemoveCol => {
            if cols <= 1 {
                return Some(Plan::Remove);
            }
            let table = table.without_col(col)?;
            let mut splices = vec![];
            let mut removed_above = 0;
            for (r, line) in cells.iter().enumerate().rev() {
                let Some(cell) = line.get(col) else {
                    continue;
                };
                // The tab after the cell goes with it, or for the last
                // column the one before it.
                let range = match col + 1 < line.len() {
                    true => cell.start..cell.end + 1,
                    false => cell.start - 1..cell.end,
                };
                if r < row {
                    removed_above += range.end - range.start;
                }
                splices.push(Splice {
                    range,
                    text: String::new(),
                });
            }
            let line = &cells[row];
            let kept = match col + 1 < line.len() {
                true => line[col].start,
                false => line[col - 1].end,
            };
            change(splices, table, kept - removed_above)
        }
        TableOp::StepAlign => {
            let next = table.align(col).next();
            change(vec![], table.with_align(col, next), offset)
        }
        TableOp::Align(align) => match table.align(col) == align {
            true => None,
            false => change(vec![], table.with_align(col, align), offset),
        },
        TableOp::ToggleHeader => change(vec![], table.with_header(!table.header), offset),
        TableOp::MoveCol(to) => {
            let to = to.min(cols - 1);
            if to == col || col >= cols {
                return None;
            }
            let mut order: Vec<usize> = (0..cols).collect();
            order.remove(col);
            order.insert(to, col);
            let rows: Vec<Vec<Option<Range<u32>>>> = cells
                .iter()
                .map(|line| {
                    let wide = line.len().max(cols);
                    let mut moved: Vec<_> = order.iter().map(|c| line.get(*c).cloned()).collect();
                    moved.extend((cols..wide).map(|c| line.get(c).cloned()));
                    moved
                })
                .collect();
            let aligns: Vec<ColAlign> = order.iter().map(|c| table.align(*c)).collect();
            Some(reordered(
                text,
                &rows,
                table.with_aligns(&aligns),
                (row, to),
            ))
        }
        TableOp::MoveRow(to) => {
            let to = to.min(last_row);
            if to == row {
                return None;
            }
            let mut order: Vec<usize> = (0..cells.len()).collect();
            order.remove(row);
            order.insert(to, row);
            let rows: Vec<Vec<Option<Range<u32>>>> = order
                .iter()
                .map(|r| cells[*r].iter().cloned().map(Some).collect())
                .collect();
            Some(reordered(text, &rows, table, (to, col)))
        }
        TableOp::RemoveTable => Some(Plan::Remove),
    }
}

/// The plan that writes `rows` of cells, each a range of `text` or a new
/// empty one, as the table's text, with the caret at the end of cell
/// `caret` (row, column).
fn reordered(
    text: &str,
    rows: &[Vec<Option<Range<u32>>>],
    table: Table,
    caret: (usize, usize),
) -> Plan {
    let mut out = String::with_capacity(text.len());
    let mut moved = vec![];
    let mut at = 0;
    for (r, line) in rows.iter().enumerate() {
        if r > 0 {
            out.push('\n');
        }
        for (c, cell) in line.iter().enumerate() {
            if c > 0 {
                out.push('\t');
            }
            if let Some(range) = cell {
                let start = out.len() as u32;
                out.push_str(&text[range.start as usize..range.end as usize]);
                if !range.is_empty() {
                    moved.push((start, range.clone()));
                }
            }
            if (r, c) == caret {
                at = out.len() as u32;
            }
        }
    }
    Plan::Reorder {
        text: out,
        moved,
        table,
        caret: at,
    }
}

/// The text of a table made of `rows` of cells, which may differ in length:
/// short rows get empty cells, and cells past `Table::MAX_COLS` join the
/// last one with a space.
pub fn table_text(rows: &[Vec<String>]) -> (String, usize) {
    let cols = rows
        .iter()
        .map(Vec::len)
        .max()
        .unwrap_or(1)
        .clamp(1, Table::MAX_COLS);
    let lines: Vec<String> = rows
        .iter()
        .map(|cells| {
            let mut cells: Vec<String> = cells
                .iter()
                .map(|cell| cell.replace(['\t', '\n'], " "))
                .collect();
            if cells.len() > cols {
                let rest = cells.split_off(cols - 1).join(" ");
                cells.push(rest);
            }
            cells.resize(cols, String::new());
            cells.join("\t")
        })
        .collect();
    let lines = if lines.is_empty() {
        vec![String::new()]
    } else {
        lines
    };
    (lines.join("\n"), cols)
}

/// Pasted text that reads as a table: two or more lines with as many
/// tab-parted cells each, at least two of them written, and none starting
/// with a tab, so indented text, code, and logs stay text. Its rows of
/// cells.
pub fn tab_separated(text: &str) -> Option<Vec<Vec<String>>> {
    let text = text.strip_suffix('\n').unwrap_or(text);
    let lines: Vec<&str> = text.split('\n').collect();
    let cells = lines.first()?.matches('\t').count() + 1;
    let written = |line: &str| {
        line.split('\t')
            .filter(|cell| !cell.trim().is_empty())
            .count()
    };
    let fits = lines.len() >= 2
        && (2..=Table::MAX_COLS).contains(&cells)
        && lines.iter().all(|line| {
            line.matches('\t').count() + 1 == cells
                && line
                    .split('\t')
                    .next()
                    .is_some_and(|first| !first.trim().is_empty())
                && written(line) >= 2
        });
    fits.then(|| {
        lines
            .iter()
            .map(|line| line.split('\t').map(str::to_owned).collect())
            .collect()
    })
}

/// The cells of a typed `|a|b|` row: what is between the bars, trimmed.
/// `None` unless the line starts and ends with `|` and holds two cells or
/// more, one of them written.
pub fn typed_row(text: &str) -> Option<Vec<String>> {
    let inner = text.trim().strip_prefix('|')?.strip_suffix('|')?;
    let cells: Vec<String> = inner
        .split('|')
        .map(|cell| cell.trim().to_owned())
        .collect();
    let fits =
        (2..=Table::MAX_COLS).contains(&cells.len()) && cells.iter().any(|cell| !cell.is_empty());
    fits.then_some(cells)
}

/// The cell the caret at `at` is in, when it is in a table, as its row and
/// column.
pub fn caret_cell(doc: &Document, at: Point) -> Option<(usize, usize)> {
    let block = doc.block(at.block)?;
    matches!(block.kind(), BlockKind::Table(_)).then(|| cell_at(block.text(), at.offset))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cells_split_at_tabs_and_line_breaks() {
        assert_eq!(table_cells(""), vec![vec![0..0]]);
        assert_eq!(
            table_cells("a\tbc\nd\t"),
            vec![vec![0..1, 2..4], vec![5..6, 7..7]]
        );
        assert_eq!(
            cell_at("a\tbc\nd\t", 1),
            (0, 0),
            "a tab's caret is its cell's end"
        );
        assert_eq!(cell_at("a\tbc\nd\t", 2), (0, 1));
        assert_eq!(cell_at("a\tbc\nd\t", 7), (1, 1));
        assert_eq!(widest_row("a\tb\nc"), 2);
    }

    #[test]
    fn stored_columns_must_agree() {
        let table = Table::from_stored(3, true, "lc-").unwrap();
        assert_eq!(
            (table.cols(), table.align(1), table.align_key()),
            (3, ColAlign::Center, "lc-".into())
        );
        assert_eq!(Table::from_stored(2, false, "l"), None);
        assert_eq!(Table::from_stored(13, false, &"-".repeat(13)), None);
        assert_eq!(Table::from_stored(1, false, "x"), None);
        assert_eq!(Table::new(2, false).with_cols(4).align_key(), "----");
    }

    fn applied(text: &str, plan: Plan) -> (String, Table, u32) {
        let Plan::Change {
            splices,
            table,
            caret,
        } = plan
        else {
            panic!("not a change");
        };
        let mut text = text.to_owned();
        for splice in splices {
            text.replace_range(
                splice.range.start as usize..splice.range.end as usize,
                &splice.text,
            );
        }
        (text, table, caret)
    }

    #[test]
    fn ops_keep_every_row_as_wide_as_the_table() {
        let table = Table::new(2, true);
        let text = "a\tb\nc\td";
        let (t, _, caret) = applied(text, plan(table, text, 7, TableOp::Next).unwrap());
        assert_eq!(
            (t.as_str(), caret),
            ("a\tb\nc\td\n\t", 8),
            "Tab in the last cell adds a row"
        );
        let (_, _, caret) = applied(text, plan(table, text, 0, TableOp::Next).unwrap());
        assert_eq!(caret, 3);
        let (_, _, caret) = applied(text, plan(table, text, 5, TableOp::Prev).unwrap());
        assert_eq!(caret, 3, "the row above's last cell");
        let (_, _, caret) = applied(text, plan(table, text, 2, TableOp::Down).unwrap());
        assert_eq!(caret, 7);
        assert!(matches!(
            plan(table, text, 7, TableOp::Down),
            Some(Plan::Leave)
        ));
        let (t, _, caret) = applied(text, plan(table, text, 5, TableOp::RowAbove).unwrap());
        assert_eq!((t.as_str(), caret), ("a\tb\n\t\nc\td", 4));
        let (t, _, caret) = applied(text, plan(table, text, 0, TableOp::RowBelow).unwrap());
        assert_eq!((t.as_str(), caret), ("a\tb\n\t\nc\td", 4));
        let (t, wide, caret) = applied(text, plan(table, text, 5, TableOp::ColRight).unwrap());
        assert_eq!((t.as_str(), wide.cols(), caret), ("a\t\tb\nc\t\td", 3, 7));
        let (t, _, caret) = applied(text, plan(table, text, 2, TableOp::ColRight).unwrap());
        assert_eq!((t.as_str(), caret), ("a\tb\t\nc\td\t", 4));
        let (t, _, caret) = applied(text, plan(table, text, 0, TableOp::ColLeft).unwrap());
        assert_eq!((t.as_str(), caret), ("\ta\tb\n\tc\td", 0));
        let (t, narrow, caret) = applied(text, plan(table, text, 7, TableOp::RemoveCol).unwrap());
        assert_eq!((t.as_str(), narrow.cols(), caret), ("a\nc", 1, 3));
        let (t, _, caret) = applied(text, plan(table, text, 4, TableOp::RemoveCol).unwrap());
        assert_eq!((t.as_str(), caret), ("b\nd", 2));
        let (t, _, caret) = applied(text, plan(table, text, 6, TableOp::RemoveRow).unwrap());
        assert_eq!((t.as_str(), caret), ("a\tb", 0));
        let (t, _, caret) = applied(text, plan(table, text, 0, TableOp::RemoveRow).unwrap());
        assert_eq!((t.as_str(), caret), ("c\td", 0));
        assert!(matches!(
            plan(table, "a", 0, TableOp::RemoveRow),
            Some(Plan::Remove)
        ));
        let (_, aligned, _) = applied(text, plan(table, text, 2, TableOp::StepAlign).unwrap());
        assert_eq!(aligned.align_key(), "-c");
        let full = Table::new(Table::MAX_COLS, false);
        let row = "\t".repeat(11);
        assert!(
            plan(full, &row, 0, TableOp::ColRight).is_none(),
            "no thirteenth column"
        );
    }

    fn reordered_text(
        text: &str,
        plan: Option<Plan>,
    ) -> (String, Table, u32, Vec<(u32, Range<u32>)>) {
        let Some(Plan::Reorder {
            text: out,
            moved,
            table,
            caret,
        }) = plan
        else {
            panic!("not a reorder of {text:?}");
        };
        (out, table, caret, moved)
    }

    #[test]
    fn a_column_or_a_row_moves_whole_with_its_alignment() {
        let table = Table::from_stored(3, true, "lcr").unwrap();
        let text = "a\tbb\tc\nd\te\tff";
        // The caret in "bb", column 1, moves it to the end.
        let (out, moved, caret, pieces) =
            reordered_text(text, plan(table, text, 3, TableOp::MoveCol(2)));
        assert_eq!(out, "a\tc\tbb\nd\tff\te");
        assert_eq!(
            moved.align_key(),
            "lrc",
            "the alignment goes with the column"
        );
        assert_eq!(caret, 6, "the caret stays in its cell, at its end");
        assert!(
            pieces.contains(&(4, 2..4)),
            "bb's marks follow it: {pieces:?}"
        );
        let (out, moved, _, _) = reordered_text(text, plan(table, text, 9, TableOp::MoveCol(0)));
        assert_eq!(
            (out.as_str(), moved.align_key().as_str()),
            ("bb\ta\tc\ne\td\tff", "clr")
        );
        assert!(
            plan(table, text, 3, TableOp::MoveCol(1)).is_none(),
            "already there"
        );
        let (out, moved, caret, _) =
            reordered_text(text, plan(table, text, 0, TableOp::MoveRow(1)));
        assert_eq!((out.as_str(), caret), ("d\te\tff\na\tbb\tc", 8));
        assert_eq!(moved, table, "a row's move keeps the columns");
        assert!(plan(table, text, 0, TableOp::MoveRow(0)).is_none());
        assert!(matches!(
            plan(table, text, 0, TableOp::RemoveTable),
            Some(Plan::Remove)
        ));
        let (_, aligned, _) = applied(
            text,
            plan(table, text, 0, TableOp::Align(ColAlign::Right)).unwrap(),
        );
        assert_eq!(aligned.align_key(), "rcr");
        assert!(
            plan(table, text, 0, TableOp::Align(ColAlign::Left)).is_none(),
            "no change, no step"
        );
    }

    #[test]
    fn pasted_and_typed_rows() {
        assert_eq!(
            tab_separated("a\tb\nc\td\n"),
            Some(vec![
                vec!["a".into(), "b".into()],
                vec!["c".into(), "d".into()]
            ])
        );
        assert_eq!(tab_separated("a\tb"), None, "one line is text");
        assert_eq!(tab_separated("a\tb\nc"), None, "ragged lines are text");
        assert_eq!(
            tab_separated("\tfoo\n\tbar"),
            None,
            "indented lines are text"
        );
        assert_eq!(
            tab_separated("all:\tbuild\n\tcargo build"),
            None,
            "a Makefile is text"
        );
        assert_eq!(
            tab_separated("a\t\nb\t"),
            None,
            "one written cell a line is text"
        );
        assert_eq!(typed_row("|a| b |"), Some(vec!["a".into(), "b".into()]));
        assert_eq!(typed_row("|x|"), None, "one cell is no table");
        assert_eq!(typed_row("| |"), None);
        assert_eq!(typed_row("a|b"), None);
        let rows = vec![
            vec!["a".to_owned()],
            vec!["b".to_owned(), "c\td".to_owned()],
        ];
        assert_eq!(table_text(&rows), ("a\t\nb\tc d".to_owned(), 2));
    }
}
