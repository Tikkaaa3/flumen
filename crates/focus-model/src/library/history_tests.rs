use std::collections::HashMap;

use super::fixture::*;
use super::*;
use crate::{BlockKind, DeleteBy, HeadingLevel, InsertBy, Mark, MarkSet, Point};

fn t(millis: i64) -> Timestamp {
    Timestamp::from_millis(millis)
}

/// Types `text` one character at a time from `from`, `gap` ms apart from
/// `start`, and returns where the caret ends.
fn type_chars(lib: &mut Lib, from: Point, text: &str, start: i64, gap: i64) -> Point {
    let mut caret = from;
    for (i, c) in text.chars().enumerate() {
        let edit = Edit::Insert {
            range: range(lib, caret, caret),
            text: c.to_string(),
            marks: MarkSet::EMPTY,
            by: InsertBy::Typing,
        };
        let now = t(start + i as i64 * gap);
        caret = lib
            .edit(space_id(), Selection::caret(caret), edit, now)
            .unwrap()
            .head;
    }
    caret
}

fn text_of(lib: &Lib) -> Vec<String> {
    blocks(lib).into_iter().map(|(_, text)| text).collect()
}

#[test]
fn hello_world_is_two_steps() {
    let mut lib = lib_with(&[(P, "")]);
    type_chars(&mut lib, at(1, 0), "hello world", 1000, 100);

    assert_eq!(
        lib.undo(space_id(), t(5000)),
        Some(caret(at(1, 5))),
        "the first undo returns to before the space"
    );
    assert_eq!(text_of(&lib), ["hello"], "\" world\" is one step");
    assert_eq!(
        lib.undo(space_id(), t(5100)),
        Some(caret(at(1, 0))),
        "the second undo returns to the start"
    );
    assert_eq!(text_of(&lib), [""], "\"hello\" is the other");
    assert_eq!(lib.undo(space_id(), t(5200)), None, "nothing is left");
}

#[test]
fn a_pause_or_a_caret_jump_starts_a_step() {
    let mut lib = lib_with(&[(P, "")]);
    let end = type_chars(&mut lib, at(1, 0), "ab", 1000, 100);
    type_chars(&mut lib, end, "c", 2200, 0);
    type_chars(&mut lib, at(1, 0), "d", 2300, 0);

    lib.undo(space_id(), t(3000));
    assert_eq!(
        text_of(&lib),
        ["abc"],
        "the jump to the start was its own step"
    );
    lib.undo(space_id(), t(3100));
    assert_eq!(text_of(&lib), ["ab"], "the pause made \"c\" its own step");
}

#[test]
fn character_deletes_group_and_word_deletes_do_not() {
    let mut lib = lib_with(&[(P, "abcdef")]);
    let backspace = |lib: &mut Lib, from: u32, to: u32, by, now| {
        let edit = Edit::Delete {
            range: range(lib, at(1, from), at(1, to)),
            by,
        };
        lib.edit(space_id(), caret(at(1, to)), edit, t(now))
    };
    backspace(&mut lib, 5, 6, DeleteBy::Char, 1000);
    backspace(&mut lib, 4, 5, DeleteBy::Char, 1100);
    backspace(&mut lib, 2, 4, DeleteBy::Word, 1200);
    backspace(&mut lib, 1, 2, DeleteBy::Word, 1300);

    lib.undo(space_id(), t(2000));
    assert_eq!(text_of(&lib), ["ab"], "a word delete is one step");
    lib.undo(space_id(), t(2000));
    assert_eq!(text_of(&lib), ["abcd"], "so is the next");
    lib.undo(space_id(), t(2000));
    assert_eq!(text_of(&lib), ["abcdef"], "two Backspaces are one step");
}

#[test]
fn undo_restores_records_and_redo_brings_back_the_same_ids() {
    let mut lib = lib_with(&[(P, "Hello world")]);
    let after = enter(&mut lib, at(1, 5)).unwrap();
    let new = id_at(&lib, 1);
    recorded(&mut lib);

    let undone = lib.undo(space_id(), t(2000));

    assert_eq!(undone, Some(caret(at(1, 5))), "the caret before Enter");
    assert_eq!(
        recorded(&mut lib),
        vec![vec![
            changed(id(1), &[0x10], P, "Hello world"),
            removed(new),
            Change::Space(space_at(2000))
        ]],
        "undo persists the restored block and the removal"
    );

    let redone = lib.redo(space_id(), t(3000));

    assert_eq!(redone, Some(after), "the caret after Enter");
    assert_eq!(
        recorded(&mut lib),
        vec![vec![
            changed(id(1), &[0x10], P, "Hello"),
            changed(new, &[0x11], P, " world"),
            Change::Space(space_at(3000))
        ]],
        "redo brings back the tail under its original id"
    );
    assert_eq!(lib.redo(space_id(), t(4000)), None, "nothing left to redo");
}

#[test]
fn a_new_edit_clears_redo() {
    let mut lib = lib_with(&[(P, "")]);
    type_chars(&mut lib, at(1, 0), "a", 1000, 0);
    lib.undo(space_id(), t(2000));

    type_chars(&mut lib, at(1, 0), "b", 3000, 0);

    assert_eq!(lib.redo(space_id(), t(4000)), None, "redo is gone");
    assert_eq!(text_of(&lib), ["b"], "the new edit stays");
}

#[test]
fn composition_merges_and_a_cancelled_one_leaves_no_step() {
    let mut lib = lib_with(&[(P, "")]);
    let end = type_chars(&mut lib, at(1, 0), "x", 1000, 0);
    let compose = |lib: &mut Lib, from: Point, to: Point, text: &str, now| {
        let edit = Edit::Insert {
            range: range(lib, from, to),
            text: text.into(),
            marks: MarkSet::EMPTY,
            by: InsertBy::Composition,
        };
        lib.edit(space_id(), caret(to), edit, t(now)).unwrap().head
    };

    let k = compose(&mut lib, end, end, "k", 1100);
    let ka = compose(&mut lib, end, k, "か", 1200);
    compose(&mut lib, end, ka, "", 1300);

    assert_eq!(text_of(&lib), ["x"], "the cancelled composition is gone");
    lib.undo(space_id(), t(2000));
    assert_eq!(text_of(&lib), [""], "the first undo removes the typed x");
    assert_eq!(
        lib.undo(space_id(), t(2100)),
        None,
        "the composition left no step"
    );

    let mut lib = lib_with(&[(P, "")]);
    let k = compose(&mut lib, at(1, 0), at(1, 0), "k", 1000);
    compose(&mut lib, at(1, 0), k, "か", 1100);
    lib.undo(space_id(), t(2000));
    assert_eq!(
        text_of(&lib),
        [""],
        "one undo removes the whole composition"
    );
}

#[test]
fn a_slow_conversion_and_its_commit_stay_in_the_composition_step() {
    let mut lib = lib_with(&[(P, "")]);
    let compose = |lib: &mut Lib, at: Selection, from: Point, to: Point, text: &str, by, now| {
        let edit = Edit::Insert {
            range: range(lib, from, to),
            text: text.into(),
            marks: MarkSet::EMPTY,
            by,
        };
        lib.edit(space_id(), at, edit, t(now)).unwrap().head
    };
    let start = at(1, 0);

    let reading = compose(
        &mut lib,
        Selection::caret(start),
        start,
        start,
        "にほんご",
        InsertBy::Composition,
        1000,
    );
    // The IME selects the clause it converts, and picking a candidate takes
    // the person 5 s.
    let clause = Selection {
        anchor: start,
        head: reading,
    };
    let converted = compose(
        &mut lib,
        clause,
        start,
        reading,
        "日本語",
        InsertBy::CompositionUpdate,
        6000,
    );
    let committed = compose(
        &mut lib,
        Selection::caret(converted),
        start,
        converted,
        "日本語",
        InsertBy::CompositionUpdate,
        9000,
    );
    assert_eq!(text_of(&lib), ["日本語"]);

    lib.undo(space_id(), t(10_000));
    assert_eq!(
        text_of(&lib),
        [""],
        "one undo takes the whole composition away, not back to the reading"
    );
    assert_eq!(lib.undo(space_id(), t(10_100)), None, "no step is left");
    lib.redo(space_id(), t(11_000));
    assert_eq!(text_of(&lib), ["日本語"]);

    compose(
        &mut lib,
        Selection::caret(committed),
        committed,
        committed,
        "か",
        InsertBy::Composition,
        20_000,
    );
    lib.undo(space_id(), t(21_000));
    assert_eq!(
        text_of(&lib),
        ["日本語"],
        "a composition started later is its own step"
    );
}

#[test]
fn undo_right_after_a_shortcut_leaves_the_literal_prefix() {
    let mut lib = lib_with(&[(P, "")]);
    type_chars(&mut lib, at(1, 0), "# ", 1000, 100);
    assert_eq!(
        blocks(&lib),
        vec![(BlockKind::Heading(HeadingLevel::One), String::new())],
        "the shortcut fired"
    );

    assert_eq!(
        lib.undo(space_id(), t(2000)),
        Some(caret(at(1, 2))),
        "after the space"
    );
    assert_eq!(
        blocks(&lib),
        vec![(P, "# ".to_owned())],
        "the literal prefix"
    );
}

#[test]
fn history_keeps_500_steps() {
    let mut lib = lib_with(&[(P, "")]);
    let mut caret_at = at(1, 0);
    for i in 0..600 {
        let edit = Edit::Break {
            range: range(&lib, caret_at, caret_at),
        };
        caret_at = lib
            .edit(space_id(), caret(caret_at), edit, t(i * 2000))
            .unwrap()
            .head;
    }

    let undone = (0..600)
        .take_while(|i| lib.undo(space_id(), t(2_000_000 + i)).is_some())
        .count();

    assert_eq!(undone, 500, "the oldest 100 steps were dropped");
    assert_eq!(doc(&lib).iter().len(), 101, "the 100 oldest Enters remain");
}

/// Characters that can't form a Markdown prefix, so every edit is one step.
const CHARS: &[char] = &['a', 'b', 'q', 'z', 'é', 'ü', '漢', '字', '😀', ' ', '\t'];

fn random_point(rng: &mut fastrand::Rng, doc: &Document) -> Point {
    let block = doc.get(rng.usize(0..doc.iter().len())).unwrap();
    let boundaries: Vec<u32> = block
        .text()
        .char_indices()
        .map(|(i, _)| i as u32)
        .chain([block.text().len() as u32])
        .collect();
    Point {
        block: block.id(),
        offset: boundaries[rng.usize(0..boundaries.len())],
    }
}

fn random_text(rng: &mut fastrand::Rng, lines: usize) -> String {
    let line = |rng: &mut fastrand::Rng| -> String {
        (0..rng.usize(0..8))
            .map(|_| CHARS[rng.usize(0..CHARS.len())])
            .collect()
    };
    (0..lines).map(|_| line(rng)).collect::<Vec<_>>().join("\n")
}

fn random_edit(rng: &mut fastrand::Rng, doc: &Document) -> (Selection, Edit) {
    let a = random_point(rng, doc);
    let b = if rng.bool() {
        a
    } else {
        random_point(rng, doc)
    };
    let range = doc.range(a, b).unwrap();
    let at = Selection { anchor: a, head: b };
    let kinds = [
        BlockKind::Paragraph,
        BlockKind::Heading(HeadingLevel::Two),
        BlockKind::Bulleted,
        BlockKind::Numbered,
        BlockKind::Check { done: true },
        BlockKind::Code,
    ];
    let edit = match rng.u8(0..9) {
        0 => Edit::Insert {
            range,
            text: CHARS[rng.usize(0..CHARS.len())].to_string(),
            marks: MarkSet::EMPTY.with(Mark::Italic, rng.bool()),
            by: InsertBy::Typing,
        },
        1 => Edit::Insert {
            range,
            text: {
                let lines = rng.usize(1..4);
                random_text(rng, lines)
            },
            marks: MarkSet::EMPTY.with(Mark::Bold, rng.bool()),
            by: InsertBy::Paste,
        },
        2 => Edit::Insert {
            range,
            text: random_text(rng, 1),
            marks: MarkSet::EMPTY,
            by: InsertBy::Composition,
        },
        3 => Edit::Delete {
            range,
            by: DeleteBy::Selection,
        },
        4 => Edit::Break { range },
        5 => Edit::BackspaceAtStart { block: a.block },
        6 => Edit::SetKind {
            range,
            kind: kinds[rng.usize(0..kinds.len())],
        },
        7 => Edit::ToggleMark {
            range,
            mark: [Mark::Bold, Mark::Italic, Mark::Code][rng.usize(0..3)],
        },
        _ => {
            let checks: Vec<BlockId> = doc
                .iter()
                .filter(|(b, _)| matches!(b.kind(), BlockKind::Check { .. }))
                .map(|(b, _)| b.id())
                .collect();
            if checks.is_empty() {
                Edit::SetKind {
                    range,
                    kind: BlockKind::Check { done: false },
                }
            } else {
                Edit::ToggleDone {
                    block: checks[rng.usize(0..checks.len())],
                }
            }
        }
    };
    (at, edit)
}

fn snapshot(lib: &Lib) -> Vec<Block> {
    doc(lib).iter().map(|(block, _)| block.clone()).collect()
}

/// Applies batches the way the store does: the last write per block wins.
fn replay(rows: &mut HashMap<BlockId, Block>, batches: Vec<Vec<Change>>) -> Vec<Block> {
    for change in batches.into_iter().flatten() {
        match change {
            Change::Block(block) => {
                rows.insert(block.id(), block);
            }
            Change::BlockRemoved { id, .. } => {
                rows.remove(&id);
            }
            Change::Space(_) | Change::Ui(_) => {}
        }
    }
    let mut blocks: Vec<Block> = rows.values().cloned().collect();
    blocks.sort_by(|a, b| (a.order(), a.id()).cmp(&(b.order(), b.id())));
    blocks
}

#[test]
fn hundred_random_edits_undo_redo_and_replay_exactly() {
    let mut rng = fastrand::Rng::with_seed(42);
    let mut lib = lib_with(&[
        (P, "Start here"),
        (BULLET, "item"),
        (BlockKind::Check { done: false }, "todo"),
        (CODE, "fn x\ny"),
    ]);
    let mut rows: HashMap<BlockId, Block> =
        snapshot(&lib).into_iter().map(|b| (b.id(), b)).collect();
    let mut states = vec![snapshot(&lib)];
    let mut befores = vec![];
    let mut afters = vec![];
    let mut now = 0;
    let mut kinds_seen = std::collections::BTreeSet::new();

    while states.len() <= 100 {
        let (at, edit) = random_edit(&mut rng, doc(&lib));
        let kind = std::mem::discriminant(&edit);
        now += 2000;
        let Some(after) = lib.edit(space_id(), at, edit, t(now)) else {
            continue;
        };
        let batches = recorded(&mut lib);
        if batches.is_empty() {
            continue;
        }
        kinds_seen.insert(format!("{kind:?}"));
        assert_eq!(batches.len(), 1, "edit {}: one batch", states.len());
        assert_eq!(
            replay(&mut rows, batches),
            snapshot(&lib),
            "edit {}: the stored rows match the document",
            states.len()
        );
        states.push(snapshot(&lib));
        befores.push(at);
        afters.push(after);
    }
    assert_eq!(
        kinds_seen.len(),
        7,
        "every kind of edit ran: {kinds_seen:?}"
    );

    for step in (0..100).rev() {
        now += 2000;
        assert_eq!(
            lib.undo(space_id(), t(now)),
            Some(befores[step]),
            "undo {step}: the selection before the edit"
        );
        assert_eq!(
            snapshot(&lib),
            states[step],
            "undo {step}: the blocks before it"
        );
        assert_eq!(
            replay(&mut rows, recorded(&mut lib)),
            states[step],
            "undo {step}: the stored rows"
        );
    }
    assert_eq!(lib.undo(space_id(), t(now)), None, "all 100 steps undone");

    for step in 0..100 {
        now += 2000;
        assert_eq!(
            lib.redo(space_id(), t(now)),
            Some(afters[step]),
            "redo {step}: the selection after the edit"
        );
        assert_eq!(
            snapshot(&lib),
            states[step + 1],
            "redo {step}: the blocks after it"
        );
        assert_eq!(
            replay(&mut rows, recorded(&mut lib)),
            states[step + 1],
            "redo {step}: the stored rows"
        );
    }
    assert_eq!(lib.redo(space_id(), t(now)), None, "all 100 steps redone");
}
