use std::collections::{BTreeSet, HashMap};
use std::ops::Range;

use super::fixture::*;
use super::*;
use crate::{
    BlockKind, DeleteBy, HeadingLevel, InkAnchor, InkColor, InkWidth, InsertBy, Mark, MarkSet,
    Point, Selection, StrokeOrigin, StrokePlacement,
};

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
            .edit(space_id(), Selection::caret(caret).into(), edit, now)
            .and_then(|after| after.text())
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
            made(new, &[0x11], P, " world"),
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
        lib.edit(space_id(), caret(to), edit, t(now))
            .and_then(|after| after.text())
            .unwrap()
            .head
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
        lib.edit(space_id(), at.into(), edit, t(now))
            .and_then(|after| after.text())
            .unwrap()
            .head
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
            .and_then(|after| after.text())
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

fn random_anchor(rng: &mut fastrand::Rng, doc: &Document) -> InkAnchor {
    let point = random_point(rng, doc);
    if rng.bool() {
        InkAnchor::Text {
            block: point.block,
            at: point.offset,
        }
    } else {
        InkAnchor::Margin {
            block: point.block,
            at: point.offset,
        }
    }
}

fn random_points(rng: &mut fastrand::Rng) -> Vec<[f32; 2]> {
    (0..rng.usize(1..5))
        .map(|_| [rng.f32() * 40.0 - 20.0, rng.f32() * 40.0 - 20.0])
        .collect()
}

fn random_strokes(rng: &mut fastrand::Rng, doc: &Document) -> Vec<StrokeId> {
    let ids: Vec<StrokeId> = doc.strokes().map(Stroke::id).collect();
    let count = rng.usize(1..=ids.len().min(3));
    rng.choose_multiple(ids, count)
}

pub(super) fn random_edit(rng: &mut fastrand::Rng, doc: &Document) -> (Selected, Edit) {
    let a = random_point(rng, doc);
    let b = if rng.bool() {
        a
    } else {
        random_point(rng, doc)
    };
    let range = doc.range(a, b).unwrap();
    let at = Selected::Text(Selection { anchor: a, head: b });
    let kinds = [
        BlockKind::Paragraph,
        BlockKind::Heading(HeadingLevel::Two),
        BlockKind::Bulleted,
        BlockKind::Numbered,
        BlockKind::Check { done: true },
        BlockKind::Code(crate::CodeLang::Plain),
    ];
    let add = |rng: &mut fastrand::Rng| Edit::AddStroke {
        anchor: random_anchor(rng, doc),
        width: InkWidth::ALL[rng.usize(0..3)],
        color: InkColor::ALL[rng.usize(0..4)],
        points: random_points(rng),
    };
    let edit = match rng.u8(0..12) {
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
        9 => add(rng),
        10 if doc.strokes().len() > 0 => Edit::RemoveStrokes {
            ids: random_strokes(rng, doc),
        },
        11 if doc.strokes().len() > 0 => Edit::ReplaceStrokes {
            strokes: random_strokes(rng, doc)
                .into_iter()
                .map(|id| StrokePlacement {
                    id,
                    anchor: random_anchor(rng, doc),
                    points: random_points(rng),
                })
                .collect(),
        },
        10 | 11 => add(rng),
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

/// Boxes in id order, blocks in document order, and strokes in id order.
type State = (Vec<TextBox>, Vec<Block>, Vec<Stroke>);

fn snapshot(lib: &Lib) -> State {
    (
        doc(lib).boxes().cloned().collect(),
        doc(lib).iter().map(|(block, _)| block.clone()).collect(),
        doc(lib).strokes().cloned().collect(),
    )
}

/// What the store holds after applying batches: the last write per record
/// wins.
#[derive(Default)]
struct Rows {
    boxes: HashMap<BoxId, TextBox>,
    blocks: HashMap<BlockId, Block>,
    strokes: HashMap<StrokeId, Stroke>,
}

impl Rows {
    fn of(lib: &Lib) -> Rows {
        let (boxes, blocks, strokes) = snapshot(lib);
        Rows {
            boxes: boxes.into_iter().map(|b| (b.id(), b)).collect(),
            blocks: blocks.into_iter().map(|b| (b.id(), b)).collect(),
            strokes: strokes.into_iter().map(|s| (s.id(), s)).collect(),
        }
    }

    fn replay(&mut self, batches: Vec<Vec<Change>>) -> State {
        for change in batches.into_iter().flatten() {
            match change {
                Change::Block(block) => {
                    self.blocks.insert(block.id(), block);
                }
                Change::BlockRemoved { id, .. } => {
                    self.blocks.remove(&id);
                }
                Change::Stroke(stroke) => {
                    self.strokes.insert(stroke.id(), stroke);
                }
                Change::StrokeRemoved { id, .. } => {
                    self.strokes.remove(&id);
                }
                Change::TextBox(textbox) => {
                    self.boxes.insert(textbox.id(), textbox);
                }
                Change::TextBoxRemoved { id, .. } => {
                    self.boxes.remove(&id);
                }
                Change::Shape(_) | Change::ShapeRemoved { .. } => {}
                Change::Space(_)
                | Change::PdfMarks(_)
                | Change::Connection(_)
                | Change::ConnectionRemoved { .. }
                | Change::Ui(_)
                | Change::View { .. }
                | Change::Task(_)
                | Change::Column(_)
                | Change::Label(_)
                | Change::Folder(_)
                | Change::Session(_)
                | Change::SessionRemoved { .. }
                | Change::Link(_)
                | Change::LinkRemoved { .. }
                | Change::Timer(_)
                | Change::Prefs(_)
                | Change::Playlist(_)
                | Change::Tag(_)
                | Change::TagRemoved { .. }
                | Change::SpaceRemoved { .. }
                | Change::CaptureDraft(_)
                | Change::Companion(_)
                | Change::IconPlace(_)
                | Change::Completion(_)
                | Change::Calendar(_)
                | Change::CalendarRemoved { .. }
                | Change::CalendarEntry(_)
                | Change::CalendarEntryRemoved { .. }
                | Change::TaskEvent(_)
                | Change::TaskEventRemoved { .. }
                | Change::Google(_)
                | Change::CompletionRemoved { .. }
                | Change::Pdf(_)
                | Change::PdfText { .. }
                | Change::CardSchedule(_)
                | Change::CardScheduleRemoved { .. }
                | Change::CardSuspended { .. } => {}
            }
        }
        let mut boxes: Vec<TextBox> = self.boxes.values().cloned().collect();
        boxes.sort_by_key(TextBox::id);
        let mut blocks: Vec<Block> = self.blocks.values().cloned().collect();
        blocks.sort_by(|a, b| (a.order(), a.id()).cmp(&(b.order(), b.id())));
        let mut strokes: Vec<Stroke> = self.strokes.values().cloned().collect();
        strokes.sort_by_key(Stroke::id);
        (boxes, blocks, strokes)
    }
}

/// Every anchor in text sits on a char boundary of a block in the
/// document, and no anchor is of the other layout's kind.
fn anchors_are_valid(doc: &Document) -> Result<(), String> {
    for stroke in doc.strokes() {
        let fits = match stroke.anchor() {
            InkAnchor::Text { .. } => true,
            InkAnchor::Margin { .. } => doc.layout() == Layout::Pages,
            InkAnchor::Canvas { .. } => doc.layout() == Layout::Canvas,
        };
        if !fits {
            return Err(format!(
                "{:?} doesn't fit {:?}",
                stroke.anchor(),
                doc.layout()
            ));
        }
        let Some(at) = stroke.anchor().point() else {
            continue;
        };
        let text = doc
            .block(at.block)
            .ok_or_else(|| format!("{:?} names a missing block", stroke.id()))?
            .text();
        if !text.is_char_boundary(at.offset as usize) {
            return Err(format!("{:?} is off the text of {text:?}", stroke.anchor()));
        }
    }
    Ok(())
}

fn stroke_ids(doc: &Document) -> BTreeSet<StrokeId> {
    doc.strokes().map(Stroke::id).collect()
}

const BLOCKS: &[(BlockKind, &str)] = &[
    (P, "Start here"),
    (BULLET, "item"),
    (BlockKind::Check { done: false }, "todo"),
    (CODE, "fn x\ny"),
];

/// Text and Margin anchors on twelve random places in `BLOCKS`.
fn seeded_anchors(rng: &mut fastrand::Rng) -> Vec<InkAnchor> {
    let lib = lib_with(BLOCKS);
    (0..12).map(|_| random_anchor(rng, doc(&lib))).collect()
}

#[test]
fn hundred_random_edits_undo_redo_and_replay_exactly() {
    let mut rng = fastrand::Rng::with_seed(42);
    let anchors = seeded_anchors(&mut rng);
    let mut lib = lib_with_ink(BLOCKS, &anchors);
    let mut rows = Rows::of(&lib);
    let mut states = vec![snapshot(&lib)];
    let mut befores = vec![];
    let mut afters = vec![];
    let mut now = 0;
    let mut kinds_seen = BTreeSet::new();
    let mut text_edits_that_moved_ink = 0;

    while states.len() <= 100 {
        let (at, edit) = random_edit(&mut rng, doc(&lib));
        let kind = std::mem::discriminant(&edit);
        let removable: BTreeSet<StrokeId> = match &edit {
            Edit::RemoveStrokes { ids } => ids.iter().copied().collect(),
            _ => BTreeSet::new(),
        };
        let text_edit = !matches!(
            edit,
            Edit::AddStroke { .. } | Edit::RemoveStrokes { .. } | Edit::ReplaceStrokes { .. }
        );
        let strokes_before = stroke_ids(doc(&lib));
        now += 2000;
        let Some(after) = lib.edit(space_id(), at.clone(), edit, t(now)) else {
            continue;
        };
        let batches = recorded(&mut lib);
        if batches.is_empty() {
            continue;
        }
        let n = states.len();
        kinds_seen.insert(format!("{kind:?}"));
        if text_edit && batches[0].iter().any(|c| matches!(c, Change::Stroke(_))) {
            text_edits_that_moved_ink += 1;
        }
        assert_eq!(batches.len(), 1, "edit {n}: one batch");
        assert_eq!(
            rows.replay(batches),
            snapshot(&lib),
            "edit {n}: the stored rows match the document"
        );
        assert_eq!(anchors_are_valid(doc(&lib)), Ok(()), "edit {n}");
        let lost: BTreeSet<StrokeId> = strokes_before
            .difference(&stroke_ids(doc(&lib)))
            .copied()
            .collect();
        assert!(
            lost.is_subset(&removable),
            "edit {n}: only RemoveStrokes removes strokes, lost {lost:?}"
        );
        states.push(snapshot(&lib));
        befores.push(at);
        afters.push(after);
    }
    assert_eq!(
        kinds_seen.len(),
        10,
        "every kind of edit ran: {kinds_seen:?}"
    );
    assert_eq!(
        text_edits_that_moved_ink, 36,
        "text edits moved ink often enough to test it"
    );

    for step in (0..100).rev() {
        now += 2000;
        assert_eq!(
            lib.undo(space_id(), t(now)),
            Some(befores[step].clone()),
            "undo {step}: the selection before the edit"
        );
        assert_eq!(
            snapshot(&lib),
            states[step],
            "undo {step}: the blocks and strokes before it"
        );
        assert_eq!(
            rows.replay(recorded(&mut lib)),
            states[step],
            "undo {step}: the stored rows"
        );
    }
    assert_eq!(lib.undo(space_id(), t(now)), None, "all 100 steps undone");

    for step in 0..100 {
        now += 2000;
        assert_eq!(
            lib.redo(space_id(), t(now)),
            Some(afters[step].clone()),
            "redo {step}: the selection after the edit"
        );
        assert_eq!(
            snapshot(&lib),
            states[step + 1],
            "redo {step}: the blocks and strokes after it"
        );
        assert_eq!(
            rows.replay(recorded(&mut lib)),
            states[step + 1],
            "redo {step}: the stored rows"
        );
    }
    assert_eq!(lib.redo(space_id(), t(now)), None, "all 100 steps redone");
}

/// Where the one `'M'` in the document is.
fn marker(doc: &Document) -> Point {
    doc.iter()
        .find_map(|(block, _)| {
            block.text().find('M').map(|offset| Point {
                block: block.id(),
                offset: offset as u32,
            })
        })
        .expect("the marker is never deleted")
}

/// True when the edit replaces or deletes text that includes `point`.
fn deletes(doc: &Document, edit: &Edit, point: Point) -> bool {
    let range = match edit {
        Edit::Insert { range, .. } | Edit::Delete { range, .. } | Edit::Break { range } => range,
        _ => return false,
    };
    let key = |p: Point| (doc.index_of(p.block), p.offset);
    key(range.start()) <= key(point) && key(point) < key(range.end())
}

#[test]
fn ink_on_a_character_follows_it_through_random_edits() {
    let mut rng = fastrand::Rng::with_seed(7);
    let mut lib = lib_with_ink(
        &[
            (P, "Start here"),
            (BULLET, "item"),
            (CODE, "fn x\ny"),
            (P, "the M marks it"),
        ],
        &[text_ink(id(4), 4), margin_ink(id(4), 4)],
    );
    let mut now = 0;
    let mut places = BTreeSet::new();
    let mut applied = 0;

    while applied < 300 {
        let (at, edit) = random_edit(&mut rng, doc(&lib));
        let ink_edit = matches!(
            edit,
            Edit::AddStroke { .. } | Edit::RemoveStrokes { .. } | Edit::ReplaceStrokes { .. }
        );
        if ink_edit || deletes(doc(&lib), &edit, marker(doc(&lib))) {
            continue;
        }
        now += 2000;
        if lib.edit(space_id(), at, edit, t(now)).is_none() {
            continue;
        }
        applied += 1;
        let m = marker(doc(&lib));
        places.insert((m.block, m.offset));
        assert_eq!(
            ink(&lib),
            vec![
                (sid(1), text_ink(m.block, m.offset)),
                (sid(2), margin_ink(m.block, m.offset)),
            ],
            "edit {applied}: both strokes are on the 'M'"
        );
    }
    let blocks: BTreeSet<BlockId> = places.iter().map(|(block, _)| *block).collect();
    assert_eq!(
        (places.len(), blocks.len()),
        (23, 14),
        "the 'M' sat at 23 places in 14 different blocks"
    );
}

/// A point on a char boundary in one of the blocks at `ixs`.
fn random_point_in(rng: &mut fastrand::Rng, doc: &Document, ixs: Range<usize>) -> Point {
    let block = doc.get(rng.usize(ixs)).unwrap();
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

fn random_place(rng: &mut fastrand::Rng) -> [f32; 2] {
    [rng.f32() * 4000.0 - 2000.0, rng.f32() * 4000.0 - 2000.0]
}

/// A `Text` anchor in any block, or a `Canvas` anchor, half the time each.
fn random_canvas_anchor(rng: &mut fastrand::Rng, doc: &Document) -> InkAnchor {
    if doc.iter().len() > 0 && rng.bool() {
        let point = random_point_in(rng, doc, 0..doc.iter().len());
        InkAnchor::Text {
            block: point.block,
            at: point.offset,
        }
    } else {
        InkAnchor::Canvas {
            origin: random_place(rng),
        }
    }
}

fn random_pick<T: Copy>(rng: &mut fastrand::Rng, items: Vec<T>, most: usize) -> Vec<T> {
    let count = rng.usize(0..=items.len().min(most));
    rng.choose_multiple(items, count)
}

fn objects(boxes: &[BoxId], strokes: &[StrokeId]) -> Selected {
    if boxes.is_empty() && strokes.is_empty() {
        return Selected::Nothing;
    }
    Selected::Objects {
        boxes: boxes.iter().copied().collect(),
        strokes: strokes.iter().copied().collect(),
        shapes: Default::default(),
        lines: Default::default(),
    }
}

/// An edit a canvas view could send, with what it has selected. The parts
/// only layout knows, the origins and anchors, are random literals. One
/// text range in six may cross a box's edge, which the model must reject.
fn random_canvas_edit(rng: &mut fastrand::Rng, doc: &Document) -> (Selected, Edit) {
    let boxes: Vec<BoxId> = doc.boxes().map(TextBox::id).collect();
    let strokes: Vec<StrokeId> = doc.strokes().map(Stroke::id).collect();
    let add_box = |rng: &mut fastrand::Rng| {
        let by = [InsertBy::Typing, InsertBy::Paste, InsertBy::Composition][rng.usize(0..3)];
        let lines = if by == InsertBy::Paste {
            rng.usize(1..4)
        } else {
            1
        };
        let mut text = random_text(rng, lines);
        text.push('a');
        let edit = Edit::AddBox {
            origin: random_place(rng),
            text,
            kind: BlockKind::Paragraph,
            marks: MarkSet::EMPTY,
            by,
        };
        (Selected::Nothing, edit)
    };
    if boxes.is_empty() {
        return add_box(rng);
    }
    let in_box = boxes[rng.usize(0..boxes.len())];
    let run = doc.box_blocks(in_box).unwrap();
    let a = random_point_in(rng, doc, run.clone());
    let b = match rng.usize(0..6) {
        0 => random_point_in(rng, doc, 0..doc.iter().len()),
        1 | 2 => a,
        _ => random_point_in(rng, doc, run.clone()),
    };
    let range = doc.range(a, b).unwrap();
    let text_at = Selected::Text(Selection { anchor: a, head: b });
    let kinds = [
        BlockKind::Paragraph,
        BlockKind::Bulleted,
        BlockKind::Check { done: true },
        BlockKind::Code(crate::CodeLang::Plain),
    ];
    let inked = |id: BoxId| -> Vec<StrokeId> { doc.strokes_in_box(id).map(Stroke::id).collect() };
    let edit = match rng.u8(0..16) {
        0 => Edit::Insert {
            range,
            text: CHARS[rng.usize(0..CHARS.len())].to_string(),
            marks: MarkSet::EMPTY,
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
        2 => Edit::Delete {
            range,
            by: DeleteBy::Selection,
        },
        3 => {
            let first = doc.get(run.start).unwrap().id();
            let last = doc.get(run.end - 1).unwrap();
            let start = Point {
                block: first,
                offset: 0,
            };
            let end = Point {
                block: last.id(),
                offset: last.text().len() as u32,
            };
            Edit::Delete {
                range: doc.range(start, end).unwrap(),
                by: DeleteBy::Selection,
            }
        }
        4 => Edit::Break { range },
        5 => Edit::BackspaceAtStart { block: a.block },
        6 => Edit::SetKind {
            range,
            kind: kinds[rng.usize(0..kinds.len())],
        },
        7 => return add_box(rng),
        8 => {
            // The height comes from the width, so the run draws no more
            // numbers than it did before boxes kept a least height.
            let width = rng.f32() * 3000.0 - 100.0;
            Edit::ResizeBox {
                id: in_box,
                width,
                height: (width > 1400.0).then_some(Some(width / 4.0)),
            }
        }
        9 => Edit::AddStroke {
            anchor: random_canvas_anchor(rng, doc),
            width: InkWidth::ALL[rng.usize(0..3)],
            color: InkColor::ALL[rng.usize(0..4)],
            points: random_points(rng),
        },
        10 if !strokes.is_empty() => Edit::ReplaceStrokes {
            strokes: random_pick(rng, strokes.clone(), 3)
                .into_iter()
                .map(|id| StrokePlacement {
                    id,
                    anchor: random_canvas_anchor(rng, doc),
                    points: random_points(rng),
                })
                .collect(),
        },
        11 | 12 => {
            let picked_boxes = random_pick(rng, boxes.clone(), 2);
            let picked_strokes = random_pick(rng, strokes.clone(), 3);
            let kept = picked_boxes
                .iter()
                .flat_map(|id| inked(*id))
                .filter(|id| !picked_strokes.contains(id))
                .map(|id| StrokeOrigin {
                    id,
                    origin: random_place(rng),
                })
                .collect();
            let at = objects(&picked_boxes, &picked_strokes);
            let edit = Edit::RemoveObjects {
                boxes: picked_boxes,
                strokes: picked_strokes,
                kept,
            };
            return (at, edit);
        }
        13 | 14 => {
            let picked_boxes = random_pick(rng, boxes.clone(), 2);
            let picked_strokes = random_pick(rng, strokes.clone(), 3);
            let stays = |id: &StrokeId| {
                let anchor = doc.stroke(*id).unwrap().anchor();
                anchor.point().is_some_and(|at| {
                    let textbox = doc.block(at.block).unwrap().textbox().unwrap();
                    !picked_boxes.contains(&textbox)
                })
            };
            let placed = picked_strokes
                .iter()
                .filter(|id| stays(id))
                .map(|id| StrokePlacement {
                    id: *id,
                    anchor: random_canvas_anchor(rng, doc),
                    points: random_points(rng),
                })
                .collect();
            let at = objects(&picked_boxes, &picked_strokes);
            let edit = Edit::MoveObjects {
                by: [rng.f32() * 200.0 - 100.0, rng.f32() * 200.0 - 100.0],
                boxes: picked_boxes,
                strokes: picked_strokes,
                placed,
            };
            return (at, edit);
        }
        _ => {
            let is_empty = |id: &BoxId| {
                doc.box_blocks(*id)
                    .unwrap()
                    .all(|ix| doc.get(ix).unwrap().text().is_empty())
            };
            let id = boxes.iter().copied().find(is_empty).unwrap_or(in_box);
            let kept = inked(id)
                .into_iter()
                .map(|id| StrokeOrigin {
                    id,
                    origin: random_place(rng),
                })
                .collect();
            return (Selected::Nothing, Edit::RemoveEmptyBox { id, kept });
        }
    };
    (text_at, edit)
}

const CANVAS: &[&[(BlockKind, &str)]] = &[
    &[(P, "Start here"), (BULLET, "item")],
    &[(BlockKind::Check { done: false }, "todo")],
    &[(CODE, "fn x\ny"), (P, "after")],
];

/// The stored rows read back as a canvas document, so a replay that broke
/// a box's run or left a block outside its box fails to load.
fn reload(state: State) -> State {
    let (boxes, blocks, strokes) = state;
    let doc = Document::canvas(space_id(), None, boxes, blocks, strokes)
        .expect("the stored rows load as a canvas");
    (
        doc.boxes().cloned().collect(),
        doc.iter().map(|(block, _)| block.clone()).collect(),
        doc.strokes().cloned().collect(),
    )
}

#[test]
fn hundred_random_canvas_edits_undo_redo_replay_and_reload_exactly() {
    let mut rng = fastrand::Rng::with_seed(4);
    let anchors = [
        text_ink(id(1), 6),
        text_ink(id(2), 2),
        text_ink(id(3), 0),
        text_ink(id(4), 5),
        text_ink(id(5), 5),
        InkAnchor::Canvas {
            origin: [-300.0, 40.0],
        },
        InkAnchor::Canvas {
            origin: [900.5, -12.0],
        },
    ];
    let mut lib = canvas_with_ink(CANVAS, &anchors);
    let mut rows = Rows::of(&lib);
    let mut states = vec![snapshot(&lib)];
    let mut befores = vec![];
    let mut afters = vec![];
    let mut now = 0;
    let mut kinds_seen = BTreeSet::new();
    let (mut rejected, mut joined, mut left_alone, mut pinned) = (0, 0, 0, 0);

    while states.len() <= 100 {
        let (at, edit) = random_canvas_edit(&mut rng, doc(&lib));
        let kind = format!("{:?}", std::mem::discriminant(&edit));
        let removable: BTreeSet<StrokeId> = match &edit {
            Edit::RemoveStrokes { ids } => ids.iter().copied().collect(),
            Edit::RemoveObjects { strokes, .. } => strokes.iter().copied().collect(),
            _ => BTreeSet::new(),
        };
        let leaving = matches!(edit, Edit::RemoveEmptyBox { .. });
        let pins = match &edit {
            Edit::RemoveObjects { kept, .. } | Edit::RemoveEmptyBox { kept, .. } => {
                !kept.is_empty()
            }
            _ => false,
        };
        let strokes_before = stroke_ids(doc(&lib));
        now += 2000;
        let Some(after) = lib.edit(space_id(), at.clone(), edit, t(now)) else {
            rejected += 1;
            continue;
        };
        let batches = recorded(&mut lib);
        if batches.is_empty() {
            continue;
        }
        let n = states.len();
        kinds_seen.insert(kind);
        assert_eq!(batches.len(), 1, "edit {n}: one batch");
        let stored = rows.replay(batches);
        assert_eq!(
            stored,
            snapshot(&lib),
            "edit {n}: the stored rows match the document"
        );
        assert_eq!(
            reload(stored),
            snapshot(&lib),
            "edit {n}: the stored rows reload as the document"
        );
        assert_eq!(anchors_are_valid(doc(&lib)), Ok(()), "edit {n}");
        let lost: BTreeSet<StrokeId> = strokes_before
            .difference(&stroke_ids(doc(&lib)))
            .copied()
            .collect();
        assert!(
            lost.is_subset(&removable),
            "edit {n}: only picked strokes are removed, lost {lost:?}"
        );
        pinned += usize::from(pins);

        // An empty box's removal may join the step before it. Undo tells.
        if leaving {
            now += 2000;
            lib.undo(space_id(), t(now));
            let back = snapshot(&lib);
            rows.replay(recorded(&mut lib));
            lib.redo(space_id(), t(now));
            rows.replay(recorded(&mut lib));
            if n >= 2 && back == states[n - 2] {
                joined += 1;
                states.pop();
                afters.pop();
                states.push(snapshot(&lib));
                afters.push(after);
                continue;
            }
            assert_eq!(back, states[n - 1], "edit {n}: its own step undoes alone");
            left_alone += 1;
        }
        states.push(snapshot(&lib));
        befores.push(at);
        afters.push(after);
    }
    let steps = befores.len();
    assert_eq!(
        (
            kinds_seen.len(),
            rejected,
            joined,
            left_alone,
            pinned,
            steps
        ),
        (12, 16, 1, 2, 2, 100),
        "every kind of edit ran, some were rejected, empty boxes went both ways, and removals pinned ink: {kinds_seen:?}"
    );

    for step in (0..steps).rev() {
        now += 2000;
        assert_eq!(
            lib.undo(space_id(), t(now)),
            Some(befores[step].clone()),
            "undo {step}: what was selected before the edit"
        );
        assert_eq!(
            snapshot(&lib),
            states[step],
            "undo {step}: the state before it"
        );
        assert_eq!(
            rows.replay(recorded(&mut lib)),
            states[step],
            "undo {step}: the stored rows"
        );
    }
    assert_eq!(lib.undo(space_id(), t(now)), None, "every step undone");
    for step in 0..steps {
        now += 2000;
        assert_eq!(
            lib.redo(space_id(), t(now)),
            Some(afters[step].clone()),
            "redo {step}: what was selected after the edit"
        );
        assert_eq!(
            snapshot(&lib),
            states[step + 1],
            "redo {step}: the state after it"
        );
        assert_eq!(
            rows.replay(recorded(&mut lib)),
            states[step + 1],
            "redo {step}: the stored rows"
        );
    }
    assert_eq!(lib.redo(space_id(), t(now)), None, "every step redone");
}

#[test]
fn a_long_hold_on_a_full_history_pushes_out_no_older_step() {
    // 500 separate steps fill the history; a hold of 150 more then counts
    // as one step, so only the oldest of the 500 makes room for it.
    let text = "x".repeat(700);
    let mut lib = lib_with(&[(P, text.as_str())]);
    let space = space_id();
    for _ in 0..500 {
        delete(&mut lib, at(1, 0), at(1, 1), DeleteBy::Command);
    }
    lib.hold_step(space);
    for _ in 0..150 {
        delete(&mut lib, at(1, 0), at(1, 1), DeleteBy::Command);
    }
    lib.release_step(space);
    assert_eq!(blocks(&lib), vec![(P, "x".repeat(50))]);
    lib.undo(space, NOW);
    assert_eq!(blocks(&lib), vec![(P, "x".repeat(200))], "the hold as one");
    for _ in 0..499 {
        lib.undo(space, NOW);
    }
    assert_eq!(
        blocks(&lib),
        vec![(P, "x".repeat(699))],
        "every step before the hold but the oldest"
    );
    assert!(lib.undo(space, NOW).is_none(), "and nothing older");
}

#[test]
fn a_hold_keeps_its_steps_apart_until_it_ends() {
    // Inside a hold, `undo_held` takes back only the last edit, and the
    // hold stays; its release makes the rest one step.
    let mut lib = lib_with(&[(P, "abcd")]);
    let space = space_id();
    lib.hold_step(space);
    delete(&mut lib, at(1, 0), at(1, 1), DeleteBy::Command);
    // A hold inside it is one step inside the outer one.
    lib.hold_step(space);
    delete(&mut lib, at(1, 0), at(1, 1), DeleteBy::Command);
    delete(&mut lib, at(1, 0), at(1, 1), DeleteBy::Command);
    lib.release_step(space);
    assert!(lib.holds_step(space));
    delete(&mut lib, at(1, 0), at(1, 1), DeleteBy::Command);
    assert_eq!(blocks(&lib), vec![(P, String::new())]);
    lib.undo_held(space, NOW);
    assert_eq!(blocks(&lib), vec![(P, "d".into())], "the last edit alone");
    lib.undo_held(space, NOW);
    assert_eq!(
        blocks(&lib),
        vec![(P, "bcd".into())],
        "the inner hold whole"
    );
    assert!(lib.holds_step(space));
    lib.release_step(space);
    assert!(!lib.holds_step(space));
    lib.undo(space, NOW);
    assert_eq!(blocks(&lib), vec![(P, "abcd".into())], "the rest as one");
    // With nothing made inside it, a hold undoes nothing before it.
    delete(&mut lib, at(1, 0), at(1, 1), DeleteBy::Command);
    lib.hold_step(space);
    assert!(lib.undo_held(space, NOW).is_none());
    assert_eq!(blocks(&lib), vec![(P, "bcd".into())]);
    lib.release_step(space);
}
