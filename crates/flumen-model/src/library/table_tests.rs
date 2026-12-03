//! Tables: cells parted by tabs and rows by line breaks in one block,
//! moved through with Tab and Enter, grown and shrunk by row and column,
//! made by typing, the Table button, or a paste, each step undone whole.

use super::fixture::*;
use super::*;
use crate::{BlockKind, ColAlign, DeleteBy, InsertBy, Point, Selection, Table, TableOp};

fn table(cols: usize) -> BlockKind {
    BlockKind::Table(Table::new(cols, true))
}

fn cols(lib: &Lib, ix: usize) -> usize {
    doc(lib).get(ix).unwrap().kind().table().unwrap().cols()
}

fn op(lib: &mut Lib, point: Point, op: TableOp) -> Point {
    match apply_at(lib, caret(point), Edit::Table { at: point, op }) {
        Some(Selected::Text(selection)) => selection.head,
        other => panic!("a caret, not {other:?}"),
    }
}

#[test]
fn tab_moves_through_cells_and_adds_a_row_in_the_last_one() {
    let mut lib = lib_with(&[(table(2), "a\tb\nc\td")]);
    assert_eq!(op(&mut lib, at(1, 0), TableOp::Next), at(1, 3));
    assert_eq!(
        op(&mut lib, at(1, 3), TableOp::Next),
        at(1, 5),
        "the next row's first"
    );
    assert_eq!(op(&mut lib, at(1, 5), TableOp::Prev), at(1, 3));
    assert_eq!(
        op(&mut lib, at(1, 0), TableOp::Prev),
        at(1, 1),
        "the first cell stays"
    );
    let added = op(&mut lib, at(1, 7), TableOp::Next);
    assert_eq!(blocks(&lib), vec![(table(2), "a\tb\nc\td\n\t".into())]);
    assert_eq!(added, at(1, 8));
    lib.undo(space_id(), NOW);
    assert_eq!(blocks(&lib), vec![(table(2), "a\tb\nc\td".into())]);
}

#[test]
fn enter_moves_down_a_row_and_leaves_from_the_last() {
    let mut lib = lib_with(&[(table(2), "a\tbb\nc\td")]);
    let Some(Selected::Text(down)) = enter(&mut lib, at(1, 3)) else {
        panic!("a caret");
    };
    assert_eq!(down.head, at(1, 8), "the cell below, at its end");
    let Some(Selected::Text(out)) = enter(&mut lib, at(1, 8)) else {
        panic!("a caret");
    };
    assert_eq!(
        blocks(&lib)[1],
        (P, String::new()),
        "a line after the table"
    );
    assert_eq!(out.head.block, id_at(&lib, 1));
}

#[test]
fn rows_and_columns_come_and_go_and_every_row_keeps_its_cells() {
    let mut lib = lib_with(&[(table(2), "a\tb\nc\td")]);
    op(&mut lib, at(1, 0), TableOp::ColRight);
    assert_eq!(blocks(&lib)[0].1, "a\t\tb\nc\t\td");
    assert_eq!(cols(&lib, 0), 3);
    op(&mut lib, at(1, 0), TableOp::RemoveCol);
    assert_eq!(blocks(&lib)[0].1, "\tb\n\td");
    op(&mut lib, at(1, 4), TableOp::RowBelow);
    assert_eq!(blocks(&lib)[0].1, "\tb\n\td\n\t");
    op(&mut lib, at(1, 0), TableOp::RemoveRow);
    assert_eq!(blocks(&lib)[0].1, "\td\n\t");
    op(&mut lib, at(1, 1), TableOp::StepAlign);
    let kind = doc(&lib).get(0).unwrap().kind().table().unwrap();
    assert_eq!(kind.align(1), ColAlign::Center);
    for _ in 0..5 {
        lib.undo(space_id(), NOW);
    }
    assert_eq!(blocks(&lib), vec![(table(2), "a\tb\nc\td".into())]);
}

#[test]
fn a_moved_column_keeps_its_marks_and_one_undo_takes_it_back() {
    let mut lib = lib_with(&[(table(2), "ab\tcd\nef\tgh")]);
    let bold = Edit::ToggleMark {
        range: range(&lib, at(1, 3), at(1, 5)),
        mark: crate::Mark::Bold,
    };
    apply_at(&mut lib, caret(at(1, 3)), bold);
    let caret_after = op(&mut lib, at(1, 4), TableOp::MoveCol(0));
    assert_eq!(blocks(&lib)[0].1, "cd\tab\ngh\tef");
    assert_eq!(caret_after, at(1, 2), "the caret stays at its cell's end");
    let doc = doc(&lib);
    let block = doc.get(0).unwrap();
    assert!(
        block.marks().covers(0..2, crate::Mark::Bold),
        "cd stays bold where it went"
    );
    assert!(!block.marks().covers(3..5, crate::Mark::Bold));
    op(&mut lib, at(1, 0), TableOp::MoveRow(1));
    assert_eq!(blocks(&lib)[0].1, "gh\tef\ncd\tab");
    lib.undo(space_id(), NOW);
    lib.undo(space_id(), NOW);
    assert_eq!(blocks(&lib)[0].1, "ab\tcd\nef\tgh", "each move is one step");
    op(&mut lib, at(1, 0), TableOp::RemoveTable);
    assert_eq!(
        blocks(&lib),
        vec![(P, String::new())],
        "the table goes, a line stays"
    );
    lib.undo(space_id(), NOW);
    assert_eq!(blocks(&lib)[0].1, "ab\tcd\nef\tgh");
}

#[test]
fn removing_the_last_row_or_column_leaves_a_line() {
    let mut lib = lib_with(&[(table(1), "only")]);
    op(&mut lib, at(1, 0), TableOp::RemoveRow);
    assert_eq!(blocks(&lib), vec![(P, String::new())]);
}

#[test]
fn deleting_across_cells_empties_them_and_never_merges_them() {
    let mut lib = lib_with(&[(P, "before"), (table(2), "ab\tcd\nef\tgh")]);
    delete(&mut lib, at(2, 1), at(2, 7), DeleteBy::Selection);
    assert_eq!(
        blocks(&lib)[1].1,
        "a\t\nf\tgh",
        "the cells' tabs and line breaks stay"
    );
    delete(&mut lib, at(2, 1), at(2, 2), DeleteBy::Char);
    assert_eq!(
        blocks(&lib)[1].1,
        "a\t\nf\tgh",
        "Backspace at a cell's start joins nothing"
    );
    delete(&mut lib, at(1, 6), at(2, 0), DeleteBy::Char);
    assert_eq!(blocks(&lib).len(), 2, "a line never merges into a table");
    delete(&mut lib, at(1, 3), at(2, 1), DeleteBy::Selection);
    assert_eq!(
        blocks(&lib),
        vec![(P, "bef".into()), (table(2), "\t\nf\tgh".into())]
    );
}

#[test]
fn typed_bars_then_enter_make_a_table_with_a_row_to_write_in() {
    let mut lib = lib_with(&[(P, "|Name| Age |")]);
    let Some(Selected::Text(at_row)) = enter(&mut lib, at(1, 12)) else {
        panic!("a caret");
    };
    assert_eq!(blocks(&lib), vec![(table(2), "Name\tAge\n\t".into())]);
    assert_eq!(
        at_row.head,
        at(1, 9),
        "the caret starts the row under the header"
    );
}

#[test]
fn pasting_tab_separated_text_or_a_markdown_table_makes_a_table() {
    let mut lib = lib_with(&[(P, "")]);
    type_text(&mut lib, at(1, 0), "a\tb\nc\td\n", InsertBy::Paste);
    assert_eq!(blocks(&lib), vec![(table(2), "a\tb\nc\td".into())]);

    let mut lib = lib_with(&[(P, "")]);
    let md = "| x | **y** |\n|:-|-:|\n| 1 | 2 |";
    type_text(&mut lib, at(1, 0), md, InsertBy::Paste);
    let doc = doc(&lib);
    let block = doc.get(0).unwrap();
    assert_eq!(block.text(), "x\ty\n1\t2");
    let kind = block.kind().table().unwrap();
    assert_eq!(
        (kind.align(0), kind.align(1)),
        (ColAlign::Left, ColAlign::Right)
    );
    assert!(
        block
            .marks()
            .runs()
            .any(|(_, set)| set.contains(crate::Mark::Bold))
    );

    let mut lib = lib_with(&[(table(2), "a\tb")]);
    type_text(&mut lib, at(1, 1), "x y", InsertBy::Paste);
    assert_eq!(
        blocks(&lib)[0].1,
        "ax y\tb",
        "text of one cell goes in at the caret"
    );
}

#[test]
fn tab_separated_text_pasted_into_a_cell_goes_over_the_cells() {
    // From the caret's cell, right and down, each in place of the cell it
    // lands on, the caret's own too, as a sheet takes a paste; a row is
    // added below for the second line.
    let mut lib = lib_with(&[(table(2), "a\tb")]);
    type_text(&mut lib, at(1, 1), "x\ty\nz", InsertBy::Paste);
    assert_eq!(blocks(&lib), vec![(table(2), "x\ty\nz\t".into())]);
    lib.undo(space_id(), NOW);
    assert_eq!(blocks(&lib), vec![(table(2), "a\tb".into())]);

    // Columns grow for a wider paste, and every row gets the new cells.
    let mut lib = lib_with(&[(table(2), "a\tb\nc\td")]);
    type_text(&mut lib, at(1, 2), "1\t2\t3", InsertBy::Paste);
    assert_eq!(
        blocks(&lib),
        vec![(table(4), "a\t1\t2\t3\nc\td\t\t".into())]
    );

    // Past the twelfth column the cells join the last one.
    let mut lib = lib_with(&[(table(2), "a\tb")]);
    let wide: Vec<String> = (1..=14).map(|n| n.to_string()).collect();
    type_text(&mut lib, at(1, 0), &wide.join("\t"), InsertBy::Paste);
    let text = blocks(&lib)[0].1.clone();
    assert_eq!(cols(&lib, 0), Table::MAX_COLS);
    assert!(text.starts_with("1\t2\t"), "{text}");
    assert!(text.ends_with("\t11\t12 13 14"), "{text}");

    // A blank piece leaves its cell as it was: a blank line erases no row,
    // and a lone tab changes nothing and adds no column.
    let mut lib = lib_with(&[(table(2), "a\tb\nc\td\ne\tf")]);
    type_text(&mut lib, at(1, 0), "x\n\ny", InsertBy::Paste);
    assert_eq!(blocks(&lib), vec![(table(2), "x\tb\nc\td\ny\tf".into())]);
    let mut lib = lib_with(&[(table(2), "a\tb")]);
    type_text(&mut lib, at(1, 3), "\t", InsertBy::Paste);
    assert_eq!(blocks(&lib), vec![(table(2), "a\tb".into())]);

    // A rich paste of lines with tabs spreads the same way.
    let mut lib = lib_with(&[(table(2), "a\tb\n\td")]);
    let edit = Edit::PasteFragment {
        range: range(&lib, at(1, 4), at(1, 4)),
        fragment: crate::Fragment::plain("p\tq"),
    };
    apply_at(&mut lib, caret(at(1, 4)), edit);
    assert_eq!(blocks(&lib), vec![(table(2), "a\tb\np\tq".into())]);
}

#[test]
fn a_rewrite_keeps_every_cell() {
    // Vim's case changes and repeats write over text as a rewrite: never
    // spread over the cells, and its tabs and line breaks become spaces.
    let mut lib = lib_with(&[(table(3), "a\tb\tc")]);
    let edit = Edit::Insert {
        range: range(&lib, at(1, 1), at(1, 2)),
        text: "\t".into(),
        marks: crate::MarkSet::EMPTY,
        by: InsertBy::Rewrite,
    };
    apply_at(&mut lib, caret(at(1, 1)), edit);
    assert_eq!(blocks(&lib), vec![(table(3), "a \tb\tc".into())]);
    let edit = Edit::Insert {
        range: range(&lib, at(1, 0), at(1, 0)),
        text: "x\ty\nz".into(),
        marks: crate::MarkSet::EMPTY,
        by: InsertBy::Rewrite,
    };
    apply_at(&mut lib, caret(at(1, 0)), edit);
    assert_eq!(blocks(&lib), vec![(table(3), "x y za \tb\tc".into())]);
}

#[test]
fn writing_over_all_of_a_last_table_keeps_the_table() {
    // A title and a table of one cell, the page's last block: a rewrite or
    // typing over all its text is no select-all Delete, so the table stays.
    let heading = BlockKind::Heading(crate::HeadingLevel::One);
    for by in [InsertBy::Rewrite, InsertBy::Typing, InsertBy::Paste] {
        let mut lib = lib_with(&[(heading, "Title"), (table(1), "x")]);
        let edit = Edit::Insert {
            range: range(&lib, at(2, 0), at(2, 1)),
            text: "X".into(),
            marks: crate::MarkSet::EMPTY,
            by,
        };
        let selection = Selection {
            anchor: at(2, 0),
            head: at(2, 1),
        };
        apply_at(&mut lib, selection, edit);
        assert_eq!(
            blocks(&lib),
            vec![(heading, "Title".into()), (table(1), "X".into())],
            "{by:?}"
        );
    }
    // Delete over the same is a select-all's, which empties the page.
    let mut lib = lib_with(&[(heading, "Title"), (table(1), "x")]);
    delete(&mut lib, at(2, 0), at(2, 1), DeleteBy::Selection);
    assert_eq!(
        blocks(&lib),
        vec![(heading, "Title".into()), (P, String::new())]
    );
}

#[test]
fn the_table_button_makes_lines_its_rows_and_an_empty_line_a_grid() {
    let mut lib = lib_with(&[(P, "")]);
    let edit = Edit::SetKind {
        range: range(&lib, at(1, 0), at(1, 0)),
        kind: table(1),
    };
    apply_at(&mut lib, caret(at(1, 0)), edit);
    assert_eq!(
        blocks(&lib),
        vec![(table(3), "\t\t\n\t\t\n\t\t".into())],
        "three by three, with a header"
    );

    let mut lib = lib_with(&[(P, "a\tb"), (P, "c")]);
    let edit = Edit::SetKind {
        range: range(&lib, at(1, 0), at(2, 1)),
        kind: table(1),
    };
    let selection = Selection {
        anchor: at(1, 0),
        head: at(2, 1),
    };
    apply_at(&mut lib, selection, edit);
    assert_eq!(
        blocks(&lib),
        vec![(table(2), "a\tb\nc\t".into())],
        "short rows fill out"
    );
    lib.undo(space_id(), NOW);
    assert_eq!(blocks(&lib), vec![(P, "a\tb".into()), (P, "c".into())]);
}

#[test]
fn backspace_at_a_table_start_keeps_a_written_one() {
    let mut lib = lib_with(&[(P, "x"), (table(2), "a\tb")]);
    backspace_at_start(&mut lib, 2);
    assert_eq!(blocks(&lib)[1], (table(2), "a\tb".into()));
    let mut lib = lib_with(&[(P, "x"), (table(2), "\t")]);
    backspace_at_start(&mut lib, 2);
    assert_eq!(
        blocks(&lib)[1],
        (P, String::new()),
        "an empty one goes back to a line"
    );
}

#[test]
fn a_table_reads_as_gfm_and_comes_back() {
    let md = "| Name | Qty |\n| :--- | ---: |\n| a \\| b | **2** |\n| | 3 |";
    let parsed = crate::parse_markdown(md);
    assert_eq!(parsed.len(), 1);
    assert_eq!(parsed[0].text, "Name\tQty\na | b\t2\n\t3");
    let mut lib = lib_with(&[(P, "")]);
    type_text(&mut lib, at(1, 0), md, InsertBy::Paste);
    let doc = doc(&lib);
    let (out, _) = crate::export::markdown(doc, "t", vec![], |_| None::<&str>);
    assert_eq!(out.trim(), md);

    let headless = "| | |\n|---|---|\n| a | b |";
    let parsed = crate::parse_markdown(headless);
    assert!(
        !parsed[0].kind.table().unwrap().header,
        "an empty header is no header"
    );
    assert_eq!(parsed[0].text, "a\tb");
}

#[test]
fn backspace_on_a_line_after_a_table_never_joins_its_last_cell() {
    let mut lib = lib_with(&[(table(2), "a\tb"), (P, "after")]);
    let Some(Selected::Text(at_end)) = backspace_at_start(&mut lib, 2) else {
        panic!("a caret");
    };
    assert_eq!(
        blocks(&lib),
        vec![(table(2), "a\tb".into()), (P, "after".into())]
    );
    assert_eq!(
        at_end.head,
        at(1, 3),
        "the caret goes to the last cell's end"
    );
    let mut lib = lib_with(&[(table(2), "a\tb"), (P, "")]);
    backspace_at_start(&mut lib, 2);
    assert_eq!(
        blocks(&lib),
        vec![(table(2), "a\tb".into())],
        "an empty line goes"
    );
}

#[test]
fn a_rich_paste_of_lines_into_a_cell_goes_down_its_column() {
    let source = lib_with(&[(P, "one"), (crate::document::BlockKind::Bulleted, "two")]);
    let copied = crate::Fragment::of(doc(&source), range(&source, at(1, 0), at(2, 3))).unwrap();
    let mut lib = lib_with(&[(table(2), "a\tb")]);
    let edit = Edit::PasteFragment {
        range: range(&lib, at(1, 1), at(1, 1)),
        fragment: copied,
    };
    apply_at(&mut lib, caret(at(1, 1)), edit);
    assert_eq!(
        blocks(&lib),
        vec![(table(2), "one\tb\ntwo\t".into())],
        "each line takes its cell's place, the caret's too"
    );
    assert_eq!(doc(&lib).iter().len(), 1, "no block is made");
}

#[test]
fn select_all_then_delete_empties_the_page_to_one_line() {
    let heading = BlockKind::Heading(crate::HeadingLevel::One);
    // A table alone goes, and an empty line takes its place.
    let mut lib = lib_with(&[(table(2), "a\tb\nc\td")]);
    delete(&mut lib, at(1, 0), at(1, 7), DeleteBy::Selection);
    assert_eq!(blocks(&lib), vec![(P, String::new())]);
    lib.undo(space_id(), NOW);
    assert_eq!(blocks(&lib), vec![(table(2), "a\tb\nc\td".into())]);

    // Under a heading that may be the hidden title, every line goes, the
    // table and the last divider too, and the heading stays.
    let mut lib = lib_with(&[
        (heading, "Title"),
        (P, "one"),
        (table(2), "a\tb"),
        (BlockKind::Divider, ""),
    ]);
    delete(&mut lib, at(2, 0), at(4, 0), DeleteBy::Selection);
    assert_eq!(
        blocks(&lib),
        vec![(heading, "Title".into()), (P, String::new())]
    );

    // From a line further down, a table it ends in keeps its cells, as it
    // did.
    let mut lib = lib_with(&[(P, "x"), (P, "one"), (table(2), "a\tb")]);
    delete(&mut lib, at(2, 0), at(3, 3), DeleteBy::Selection);
    assert_eq!(
        blocks(&lib),
        vec![(P, "x".into()), (P, String::new()), (table(2), "\t".into())]
    );
}

#[test]
fn a_copy_that_runs_into_a_table_keeps_the_rows_it_touches_as_a_table() {
    let source = lib_with(&[(P, "before"), (table(2), "a\tb\nc\td"), (P, "after")]);
    // Into the table's first row: that row comes as a table.
    let part = crate::Fragment::of(doc(&source), range(&source, at(1, 2), at(2, 2))).unwrap();
    assert!(part.is_rich());
    assert_eq!(part.text(), "fore\n| a | b |\n| --- | --- |");
    let mut lib = lib_with(&[(P, "")]);
    let edit = Edit::PasteFragment {
        range: range(&lib, at(1, 0), at(1, 0)),
        fragment: part,
    };
    apply_at(&mut lib, caret(at(1, 0)), edit);
    assert_eq!(
        blocks(&lib),
        vec![(P, "fore".into()), (table(2), "a\tb".into())]
    );

    // Through the table and out: it comes whole, and the line after it
    // stays a line of its own.
    let whole = crate::Fragment::of(doc(&source), range(&source, at(1, 0), at(3, 3))).unwrap();
    let mut lib = lib_with(&[(P, "")]);
    let edit = Edit::PasteFragment {
        range: range(&lib, at(1, 0), at(1, 0)),
        fragment: whole,
    };
    apply_at(&mut lib, caret(at(1, 0)), edit);
    assert_eq!(
        blocks(&lib),
        vec![
            (P, "before".into()),
            (table(2), "a\tb\nc\td".into()),
            (P, "aft".into())
        ]
    );
    // Inside one table a copy is still plain cells.
    assert!(crate::Fragment::of(doc(&source), range(&source, at(2, 0), at(2, 3))).is_none());
}

#[test]
fn ink_on_a_cell_moves_with_its_column_or_row() {
    let table3 = BlockKind::Table(Table::from_stored(3, true, "---").unwrap());
    // Ink in "bb" and on "e".
    let mut lib = lib_with_ink(
        &[(table3, "a\tbb\tc\nd\te\tff")],
        &[text_ink(id(1), 3), text_ink(id(1), 9)],
    );
    op(&mut lib, at(1, 3), TableOp::MoveCol(2));
    assert_eq!(blocks(&lib)[0].1, "a\tc\tbb\nd\tff\te");
    assert_eq!(
        ink(&lib),
        vec![(sid(1), text_ink(id(1), 5)), (sid(2), text_ink(id(1), 12))],
        "each stroke keeps its place in its cell"
    );
    lib.undo(space_id(), NOW);
    assert_eq!(
        ink(&lib),
        vec![(sid(1), text_ink(id(1), 3)), (sid(2), text_ink(id(1), 9))]
    );
    op(&mut lib, at(1, 0), TableOp::MoveRow(1));
    assert_eq!(blocks(&lib)[0].1, "d\te\tff\na\tbb\tc");
    assert_eq!(
        ink(&lib),
        vec![(sid(1), text_ink(id(1), 10)), (sid(2), text_ink(id(1), 2))]
    );
}

#[test]
fn a_character_or_command_delete_keeps_a_lone_last_table() {
    // Backspace over a one-cell table's only character, and a command's
    // delete of it, as Vim's `x`, `cc`, and `:s` make, keep the table:
    // only a select-all's Delete or cut empties the page.
    let heading = BlockKind::Heading(crate::HeadingLevel::One);
    for by in [DeleteBy::Char, DeleteBy::Command] {
        let mut lib = lib_with(&[(heading, "Title"), (table(1), "x")]);
        delete(&mut lib, at(2, 0), at(2, 1), by);
        assert_eq!(
            blocks(&lib),
            vec![(heading, "Title".into()), (table(1), String::new())],
            "{by:?}"
        );
    }
}

#[test]
fn one_value_with_a_blank_after_it_is_typed_at_the_caret() {
    // A value with a trailing line break or tab is one piece once the
    // blank ones go: it is typed at the caret, not over the whole cell.
    for text in ["x\n", "x\n\n", "x\t", "x\t\n"] {
        let mut lib = lib_with(&[(table(2), "important data\tb")]);
        type_text(&mut lib, at(1, 4), text, InsertBy::Paste);
        assert_eq!(
            blocks(&lib),
            vec![(table(2), "impoxrtant data\tb".into())],
            "{text:?}"
        );
    }
    // A line break before it still sends it to the cell below.
    let mut lib = lib_with(&[(table(2), "a\tb\nc\td")]);
    type_text(&mut lib, at(1, 0), "\nfoo", InsertBy::Paste);
    assert_eq!(blocks(&lib), vec![(table(2), "a\tb\nfoo\td".into())]);
}
