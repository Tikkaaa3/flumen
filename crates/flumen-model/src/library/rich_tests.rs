//! List depth, links, and quotes: the edits M30c adds to pages and boxes.

use super::fixture::*;
use super::*;
use crate::{
    BlockKind, DeleteBy, Fragment, InsertBy, LinkTarget, MarkSet, Marker, Point, Selection, WebUrl,
};

const NUM: BlockKind = BlockKind::Numbered;
const CHECK: BlockKind = BlockKind::Check { done: false };
const QUOTE: BlockKind = BlockKind::Quote;

fn depths(lib: &Lib) -> Vec<u8> {
    doc(lib).iter().map(|(b, _)| b.depth()).collect()
}

fn indent(lib: &mut Lib, a: Point, b: Point, out: bool) -> Option<Selected> {
    let edit = Edit::Indent {
        range: range(lib, a, b),
        out,
    };
    apply_at(lib, Selected::Text(Selection { anchor: a, head: b }), edit)
}

fn web(url: &str) -> LinkTarget {
    LinkTarget::Web(WebUrl::parse(url).unwrap())
}

/// Each block's links as the linked text and the address.
fn links(lib: &Lib) -> Vec<Vec<(String, String)>> {
    doc(lib)
        .iter()
        .map(|(b, _)| {
            b.marks()
                .links()
                .iter()
                .map(|l| {
                    (
                        b.text()[l.start as usize..l.end as usize].to_owned(),
                        l.target.web().unwrap().as_str().to_owned(),
                    )
                })
                .collect()
        })
        .collect()
}

#[test]
fn tab_moves_list_lines_in_and_out_as_one_step_within_four_levels() {
    let mut lib = lib_with(&[(BULLET, "a"), (P, "b"), (NUM, "c")]);
    indent(&mut lib, at(1, 0), at(3, 1), false);
    assert_eq!(depths(&lib), vec![1, 0, 1], "the paragraph stays");
    for _ in 0..5 {
        indent(&mut lib, at(1, 0), at(1, 0), false);
    }
    assert_eq!(depths(&lib), vec![3, 0, 1], "never past the fourth level");
    lib.undo(space_id(), NOW);
    assert_eq!(depths(&lib), vec![2, 0, 1], "each press is one step");
    indent(&mut lib, at(1, 0), at(3, 0), true);
    assert_eq!(depths(&lib), vec![1, 0, 0]);
    recorded(&mut lib);
    indent(&mut lib, at(3, 0), at(3, 0), true);
    assert_eq!(
        recorded(&mut lib),
        Vec::<Vec<Change>>::new(),
        "out at the top level does nothing"
    );
}

#[test]
fn each_level_numbers_on_its_own_and_restarts_under_its_parent() {
    let mut lib = lib_with(&[
        (NUM, "a"),
        (NUM, "b"),
        (NUM, "c"),
        (BULLET, "d"),
        (NUM, "e"),
        (NUM, "f"),
        (NUM, "g"),
    ]);
    indent(&mut lib, at(2, 0), at(3, 0), false);
    indent(&mut lib, at(4, 0), at(4, 0), false);
    indent(&mut lib, at(4, 0), at(4, 0), false);
    indent(&mut lib, at(6, 0), at(6, 0), false);
    assert_eq!(depths(&lib), vec![0, 1, 1, 2, 0, 1, 0]);
    assert_eq!(
        doc(&lib).markers(),
        vec![
            Marker::Number(1, 0),
            Marker::Number(1, 1),
            Marker::Number(2, 1),
            Marker::Bullet(2),
            Marker::Number(2, 0),
            Marker::Number(1, 1),
            Marker::Number(3, 0),
        ],
        "a deeper line doesn't break the count, and a parent restarts it"
    );
    assert_eq!(Marker::number_label(2, 1), "b.");
    assert_eq!(Marker::number_label(4, 2), "iv.");
    assert_eq!(Marker::number_label(28, 1), "ab.");
    assert_eq!(Marker::number_label(3, 3), "3.");
}

#[test]
fn enter_keeps_the_depth_and_an_empty_indented_item_moves_out_first() {
    let mut lib = lib_with(&[(BULLET, "a")]);
    indent(&mut lib, at(1, 0), at(1, 0), false);
    indent(&mut lib, at(1, 0), at(1, 0), false);
    let Some(Selected::Text(next)) = enter(&mut lib, at(1, 1)) else {
        panic!("a caret");
    };
    assert_eq!(depths(&lib), vec![2, 2], "the new item sits at its level");
    enter(&mut lib, next.head);
    assert_eq!(depths(&lib), vec![2, 1], "an empty item moves out");
    enter(&mut lib, next.head);
    enter(&mut lib, next.head);
    assert_eq!(
        blocks(&lib),
        vec![(BULLET, "a".into()), (P, String::new())],
        "then it becomes a paragraph"
    );
    assert_eq!(depths(&lib), vec![2, 0]);
}

#[test]
fn backspace_at_an_indented_start_moves_out_before_it_makes_a_paragraph() {
    let mut lib = lib_with(&[(P, "x"), (CHECK, "task")]);
    indent(&mut lib, at(2, 0), at(2, 0), false);
    backspace_at_start(&mut lib, 2);
    assert_eq!(blocks(&lib)[1].0, CHECK, "still a checklist line");
    assert_eq!(depths(&lib), vec![0, 0]);
    backspace_at_start(&mut lib, 2);
    assert_eq!(blocks(&lib)[1].0, P);
}

#[test]
fn a_tracked_line_keeps_its_task_at_any_depth() {
    let mut lib = lib_with(&[(CHECK, "Ship it")]);
    let task = lib.promote_line(space_id(), id(1), NOW).unwrap();
    indent(&mut lib, at(1, 0), at(1, 0), false);
    assert_eq!(lib.line_task(id(1)), Some(task));
    assert_eq!(
        lib.task(task).and_then(|t| t.line()).map(|l| l.joined()),
        Some(true)
    );
}

#[test]
fn a_kind_without_a_level_drops_its_depth() {
    let mut lib = lib_with(&[(BULLET, "a")]);
    indent(&mut lib, at(1, 0), at(1, 0), false);
    let edit = Edit::SetKind {
        range: range(&lib, at(1, 0), at(1, 0)),
        kind: NUM,
    };
    apply_at(&mut lib, caret(at(1, 0)), edit);
    assert_eq!(depths(&lib), vec![1], "list to list keeps it");
    let edit = Edit::SetKind {
        range: range(&lib, at(1, 0), at(1, 0)),
        kind: P,
    };
    apply_at(&mut lib, caret(at(1, 0)), edit);
    assert_eq!(depths(&lib), vec![0]);
}

#[test]
fn a_link_covers_a_selection_and_comes_off_again() {
    let mut lib = lib_with(&[(P, "see the docs"), (CODE, "x = 1")]);
    let edit = Edit::SetLink {
        range: range(&lib, at(1, 4), at(2, 3)),
        link: Some(web("https://x.test")),
    };
    apply_at(&mut lib, caret(at(1, 4)), edit);
    assert_eq!(
        links(&lib),
        vec![vec![("the docs".into(), "https://x.test".into())], vec![]],
        "code takes no link"
    );
    type_text(&mut lib, at(1, 12), "!", InsertBy::Typing);
    type_text(&mut lib, at(1, 6), "e", InsertBy::Typing);
    assert_eq!(
        links(&lib)[0],
        vec![("thee docs".into(), "https://x.test".into())],
        "typing inside joins the link, typing after it doesn't"
    );
    let edit = Edit::SetLink {
        range: range(&lib, at(1, 4), at(1, 9)),
        link: None,
    };
    apply_at(&mut lib, caret(at(1, 4)), edit);
    assert_eq!(
        links(&lib)[0],
        vec![("docs".into(), "https://x.test".into())]
    );
    lib.undo(space_id(), NOW);
    assert_eq!(links(&lib)[0].len(), 1);
}

#[test]
fn a_link_splits_and_joins_with_its_text() {
    let mut lib = lib_with(&[(P, "a link here")]);
    let edit = Edit::SetLink {
        range: range(&lib, at(1, 2), at(1, 6)),
        link: Some(web("https://x.test")),
    };
    apply_at(&mut lib, caret(at(1, 2)), edit);
    enter(&mut lib, at(1, 4));
    let second = id_at(&lib, 1);
    assert_eq!(
        links(&lib),
        vec![
            vec![("li".into(), "https://x.test".into())],
            vec![("nk".into(), "https://x.test".into())]
        ]
    );
    apply_at(
        &mut lib,
        caret(Point {
            block: second,
            offset: 0,
        }),
        Edit::BackspaceAtStart { block: second },
    );
    assert_eq!(
        links(&lib),
        vec![vec![("link".into(), "https://x.test".into())]],
        "merged back into one link"
    );
}

#[test]
fn an_address_typed_then_a_space_or_enter_becomes_a_link_as_its_own_step() {
    let mut lib = lib_with(&[(P, "")]);
    type_text(&mut lib, at(1, 0), "see https://x.test/a.", InsertBy::Paste);
    type_text(&mut lib, at(1, 21), " ", InsertBy::Typing);
    assert_eq!(
        links(&lib)[0],
        vec![("https://x.test/a".into(), "https://x.test/a".into())],
        "the full stop stays out"
    );
    lib.undo(space_id(), NOW);
    assert!(links(&lib)[0].is_empty(), "undo takes the link first");
    assert_eq!(blocks(&lib)[0].1, "see https://x.test/a. ");

    let mut lib = lib_with(&[(BULLET, "go to http://y.test")]);
    enter(&mut lib, at(1, 19));
    assert_eq!(
        links(&lib)[0],
        vec![("http://y.test".into(), "http://y.test".into())]
    );

    let mut lib = lib_with(&[(CODE, "https://z.test")]);
    type_text(&mut lib, at(1, 14), " ", InsertBy::Typing);
    assert!(links(&lib)[0].is_empty(), "code holds no link");

    let mut lib = lib_with(&[(P, "")]);
    type_text(&mut lib, at(1, 0), "see www.x.test", InsertBy::Paste);
    type_text(&mut lib, at(1, 14), " ", InsertBy::Typing);
    type_text(&mut lib, at(1, 15), "now", InsertBy::Typing);
    assert_eq!(
        links(&lib)[0],
        vec![("www.x.test".into(), "https://www.x.test".into())],
        "an address typed without its scheme links its own word and no further"
    );

    let mut lib = lib_with(&[(P, "go to https://w.test/page")]);
    enter(&mut lib, at(1, 18));
    assert!(
        links(&lib).iter().all(Vec::is_empty),
        "Enter inside an address splits it and links neither half"
    );
}

#[test]
fn a_typed_line_break_after_an_address_neither_links_nor_panics() {
    // A line break typed as text, as an IME may commit one, leaves the
    // caret at the start of the next line, before what it typed.
    let mut lib = lib_with(&[(P, "")]);
    type_text(&mut lib, at(1, 0), "go https://x.test", InsertBy::Paste);
    type_text(&mut lib, at(1, 17), "\n", InsertBy::Typing);
    assert!(links(&lib).iter().all(Vec::is_empty));
}

#[test]
fn a_typed_crlf_after_accented_text_does_not_panic() {
    // "\r\n" goes in as "\n", one byte shorter than what was typed, so
    // stepping back by the typed length would land inside the "é".
    let mut lib = lib_with(&[(BlockKind::Card, "café")]);
    type_text(&mut lib, at(1, 5), "\r\n", InsertBy::Typing);
    assert!(links(&lib).iter().all(Vec::is_empty));
}

#[test]
fn an_address_with_a_hidden_or_turning_character_is_no_link() {
    for bad in [
        "https://x.test/\u{202E}gpj",
        "https://x\u{200B}.test",
        "https://x.test/\u{FEFF}",
    ] {
        assert_eq!(WebUrl::parse(bad), None, "{bad:?}");
    }
    assert!(
        WebUrl::parse("https://例え.test/é").is_some(),
        "other letters are fine"
    );
}

#[test]
fn a_pasted_address_goes_in_as_a_link() {
    let mut lib = lib_with(&[(P, "ab")]);
    let edit = Edit::InsertLink {
        range: range(&lib, at(1, 1), at(1, 1)),
        text: "https://x.test".into(),
        link: web("https://x.test"),
    };
    let selected = apply_at(&mut lib, caret(at(1, 1)), edit);
    assert_eq!(selected, Some(caret(at(1, 15))));
    assert_eq!(blocks(&lib)[0].1, "ahttps://x.testb");
    assert_eq!(
        links(&lib)[0],
        vec![("https://x.test".into(), "https://x.test".into())]
    );
}

#[test]
fn a_fragment_pastes_back_with_its_kinds_depths_marks_and_links() {
    let mut lib = lib_with(&[(P, "intro"), (BULLET, "one"), (BULLET, "two"), (P, "")]);
    indent(&mut lib, at(3, 0), at(3, 0), false);
    let edit = Edit::SetLink {
        range: range(&lib, at(3, 0), at(3, 3)),
        link: Some(web("https://x.test")),
    };
    apply_at(&mut lib, caret(at(3, 0)), edit);
    let copied = Fragment::of(doc(&lib), range(&lib, at(2, 0), at(3, 3))).unwrap();
    assert!(copied.is_rich());
    assert_eq!(copied.text(), "one\ntwo");

    let edit = Edit::PasteFragment {
        range: range(&lib, at(4, 0), at(4, 0)),
        fragment: copied.clone(),
    };
    apply_at(&mut lib, caret(at(4, 0)), edit);
    let kinds: Vec<BlockKind> = blocks(&lib).into_iter().map(|(k, _)| k).collect();
    assert_eq!(kinds, vec![P, BULLET, BULLET, BULLET, BULLET]);
    assert_eq!(depths(&lib), vec![0, 0, 1, 0, 1]);
    assert_eq!(
        links(&lib)[4],
        vec![("two".into(), "https://x.test".into())]
    );

    let edit = Edit::PasteFragment {
        range: range(&lib, at(1, 2), at(1, 2)),
        fragment: copied,
    };
    apply_at(&mut lib, caret(at(1, 2)), edit);
    assert_eq!(
        blocks(&lib)[..2],
        [(P, "inone".into()), (BULLET, "twotro".into())],
        "the first line joins the text it lands in, keeping its kind, and the rest of that text ends the last"
    );
    assert_eq!(depths(&lib)[..2], [0, 1]);
    assert_eq!(
        Fragment::of(doc(&lib), range(&lib, at(1, 0), at(1, 2))).map(|f| f.is_rich()),
        Some(false),
        "plain text is no richer than a plain copy"
    );
}

#[test]
fn a_quote_starts_with_its_prefix_goes_on_with_enter_and_ends_on_an_empty_line() {
    let mut lib = lib_with(&[(P, "")]);
    type_text(&mut lib, at(1, 0), ">", InsertBy::Typing);
    type_text(&mut lib, at(1, 1), " ", InsertBy::Typing);
    assert_eq!(blocks(&lib), vec![(QUOTE, String::new())]);
    type_text(&mut lib, at(1, 0), "wise", InsertBy::Typing);
    let Some(Selected::Text(next)) = enter(&mut lib, at(1, 4)) else {
        panic!("a caret");
    };
    assert_eq!(blocks(&lib)[1].0, QUOTE, "Enter goes on in the quote");
    enter(&mut lib, next.head);
    assert_eq!(
        blocks(&lib),
        vec![(QUOTE, "wise".into()), (P, String::new())],
        "Enter on an empty quote line leaves the quote"
    );
    let mut lib = lib_with(&[(QUOTE, "x")]);
    backspace_at_start(&mut lib, 1);
    assert_eq!(blocks(&lib), vec![(P, "x".into())]);
}

const DIVIDER: BlockKind = BlockKind::Divider;

#[test]
fn dashes_then_enter_make_a_divider_and_backspace_after_it_takes_it() {
    let mut lib = lib_with(&[(P, "")]);
    type_text(&mut lib, at(1, 0), "---", InsertBy::Typing);
    let Some(Selected::Text(next)) = enter(&mut lib, at(1, 3)) else {
        panic!("a caret");
    };
    assert_eq!(
        blocks(&lib),
        vec![(DIVIDER, String::new()), (P, String::new())],
        "the line becomes a divider and the caret goes on below it"
    );
    assert_eq!(next.head.block, id_at(&lib, 1));
    assert!(
        !doc(&lib).get(0).unwrap().is_blank(),
        "a divider is content"
    );
    let line = id_at(&lib, 1);
    let Some(Selected::Text(after)) = apply_at(
        &mut lib,
        caret(Point {
            block: line,
            offset: 0,
        }),
        Edit::BackspaceAtStart { block: line },
    ) else {
        panic!("a caret");
    };
    assert_eq!(
        blocks(&lib),
        vec![(P, String::new())],
        "Backspace after it removes it"
    );
    assert_eq!(
        after.head,
        Point {
            block: line,
            offset: 0
        }
    );
    lib.undo(space_id(), NOW);
    assert_eq!(blocks(&lib)[0].0, DIVIDER, "undo brings it back");
}

#[test]
fn the_caret_sits_before_a_divider_so_typing_and_enter_go_before_it() {
    let mut lib = lib_with(&[(P, "a"), (DIVIDER, ""), (P, "b")]);
    type_text(&mut lib, at(2, 0), "x", InsertBy::Typing);
    assert_eq!(
        blocks(&lib),
        vec![
            (P, "a".into()),
            (P, "x".into()),
            (DIVIDER, String::new()),
            (P, "b".into())
        ]
    );
    let mut lib = lib_with(&[(P, "a"), (DIVIDER, ""), (P, "b")]);
    enter(&mut lib, at(2, 0));
    assert_eq!(blocks(&lib)[1], (P, String::new()), "a line opens above it");
    assert_eq!(blocks(&lib)[2].0, DIVIDER);
    let mut lib = lib_with(&[(P, "a"), (DIVIDER, ""), (P, "b")]);
    delete(&mut lib, at(1, 1), at(2, 0), DeleteBy::Char);
    assert_eq!(
        blocks(&lib),
        vec![(P, "a".into()), (P, "b".into())],
        "Delete at the end of the line before takes it"
    );
    let mut lib = lib_with(&[(P, "a"), (P, "b"), (DIVIDER, "")]);
    delete(&mut lib, at(1, 1), at(3, 0), DeleteBy::Selection);
    assert_eq!(
        blocks(&lib),
        vec![(P, "a".into()), (DIVIDER, String::new())],
        "a selection that ends just before a last divider stops above it"
    );
    let mut lib = lib_with(&[(P, "a"), (P, "b"), (DIVIDER, "")]);
    let edit = Edit::Insert {
        range: range(&lib, at(2, 0), at(3, 0)),
        text: "x".into(),
        marks: MarkSet::EMPTY,
        by: InsertBy::Typing,
    };
    apply_at(&mut lib, caret(at(3, 0)), edit);
    assert_eq!(
        blocks(&lib),
        vec![(P, "a".into()), (P, "x".into()), (DIVIDER, String::new())],
        "typing over it keeps the divider too"
    );
    let mut lib = lib_with(&[(P, "a"), (DIVIDER, ""), (P, "b")]);
    delete(&mut lib, at(1, 1), at(3, 0), DeleteBy::Selection);
    assert_eq!(
        blocks(&lib),
        vec![(P, "ab".into())],
        "a selection over it removes it"
    );
}

#[test]
fn a_copy_keeps_a_divider_and_its_kind_never_changes_by_the_bar() {
    let lib = lib_with(&[(P, "a"), (DIVIDER, ""), (P, "b")]);
    let copied = Fragment::of(doc(&lib), range(&lib, at(1, 0), at(3, 1))).unwrap();
    assert!(copied.is_rich());
    let mut lib = lib_with(&[(P, "")]);
    let edit = Edit::PasteFragment {
        range: range(&lib, at(1, 0), at(1, 0)),
        fragment: copied,
    };
    apply_at(&mut lib, caret(at(1, 0)), edit);
    assert_eq!(
        blocks(&lib),
        vec![(P, "a".into()), (DIVIDER, String::new()), (P, "b".into())]
    );
    let mut lib = lib_with(&[(DIVIDER, ""), (P, "b")]);
    let edit = Edit::SetKind {
        range: range(&lib, at(1, 0), at(2, 1)),
        kind: BlockKind::Heading(crate::HeadingLevel::One),
    };
    apply_at(&mut lib, caret(at(1, 0)), edit);
    assert_eq!(blocks(&lib)[0].0, DIVIDER, "a heading button leaves it");
}
