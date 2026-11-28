use std::collections::BTreeSet;

use super::*;
use crate::{
    BlockId, BlockKind, BoxId, DeleteBy, Edit, HeadingLevel, InkAnchor, InkColor, InkWidth,
    InsertBy, Lifecycle, Mark, MarkSet, MarkSpan, Marks, OrderKey, Point, Selection, StrokeId,
    Task, TextBox, Viewport,
};

/// What a verb sent to the store, in order.
#[derive(Default)]
struct Sink(Vec<Sent>);

enum Sent {
    Batch(Vec<Change>),
    CommitNow,
}

impl Persist for Sink {
    fn persist(&mut self, changes: Vec<Change>) {
        self.0.push(Sent::Batch(changes));
    }

    fn commit_now(&mut self) {
        self.0.push(Sent::CommitNow);
    }
}

type Lib = Library<Sink>;

const INBOX: SpaceId = SpaceId::INBOX;

fn t(millis: i64) -> Timestamp {
    Timestamp::from_millis(millis)
}

fn pages() -> SpaceId {
    SpaceId::from_bytes(&[0xa1; 16]).unwrap()
}

fn canvas() -> SpaceId {
    SpaceId::from_bytes(&[0xa2; 16]).unwrap()
}

fn trashed() -> SpaceId {
    SpaceId::from_bytes(&[0xa3; 16]).unwrap()
}

fn bid(n: u8) -> BlockId {
    BlockId::from_bytes(&[n; 16]).unwrap()
}

const P: BlockKind = BlockKind::Paragraph;
const CODE: BlockKind = BlockKind::Code(crate::CodeLang::Plain);
const BULLET: BlockKind = BlockKind::Bulleted;
const CHECK: BlockKind = BlockKind::Check { done: false };
const DONE: BlockKind = BlockKind::Check { done: true };

/// Block `n` of `space`, with id `[n; 16]` and key `[n]`.
fn line(space: SpaceId, n: u8, kind: BlockKind, text: &str, at: Option<i64>) -> Block {
    Block::from_stored(
        bid(n),
        space,
        None,
        OrderKey::from_bytes(vec![n]).unwrap(),
        kind,
        text.into(),
        Marks::plain(text.len() as u32),
        at.map(t),
    )
    .unwrap()
}

/// The Inbox with blocks 1, 2, and so on.
fn inbox_of(lines: &[(BlockKind, &str, Option<i64>)]) -> Document {
    inbox_with_ink(lines, &[])
}

/// Like `inbox_of`, plus stroke `k` at `anchors[k - 1]`.
fn inbox_with_ink(lines: &[(BlockKind, &str, Option<i64>)], anchors: &[InkAnchor]) -> Document {
    let blocks = lines
        .iter()
        .zip(1u8..)
        .map(|((kind, text, at), n)| line(INBOX, n, *kind, text, *at))
        .collect();
    let strokes = anchors
        .iter()
        .zip(1u8..)
        .map(|(anchor, k)| stroke(INBOX, k, *anchor))
        .collect();
    Document::pages(INBOX, blocks, strokes).unwrap()
}

fn sid(k: u8) -> StrokeId {
    StrokeId::from_bytes(&[0x50 + k; 16]).unwrap()
}

fn stroke(space: SpaceId, k: u8, anchor: InkAnchor) -> Stroke {
    Stroke::from_stored(
        sid(k),
        space,
        anchor,
        InkWidth::Medium,
        InkColor::Ink,
        u64::from(k) - 1,
        vec![[0.0, 0.0], [2.0, 1.0]],
    )
    .unwrap()
}

/// The three captures most tests start from: one line, two lines, and a
/// checklist line.
fn three_captures() -> Document {
    inbox_of(&[
        (P, "milk", Some(100)),
        (P, "talk ideas", Some(200)),
        (BULLET, "start with the demo", Some(200)),
        (CHECK, "call the bank", Some(300)),
    ])
}

/// A library that holds the Inbox with `inbox` in memory, an empty Pages
/// Space, an empty Canvas Space, and a trashed Space, none of the three
/// with its document loaded.
fn lib(inbox: Option<Document>) -> Lib {
    let space = |id, layout, lifecycle| {
        Space::from_stored(
            id,
            layout,
            None,
            lifecycle,
            t(0),
            t(0),
            None,
            false,
            BTreeSet::new(),
        )
        .unwrap()
    };
    Library::open(
        Snapshot {
            spaces: vec![
                space(INBOX, Layout::Pages, Lifecycle::Active),
                space(pages(), Layout::Pages, Lifecycle::Active),
                space(canvas(), Layout::Canvas, Lifecycle::Active),
                space(trashed(), Layout::Pages, Lifecycle::Trashed { at: t(0) }),
            ],
            ui: UiState::new(Page::Focus, None),
            inbox_document: inbox,
            ..Snapshot::default()
        },
        Sink::default(),
        t(0),
    )
}

fn space_name(space: SpaceId) -> &'static str {
    match space {
        s if s == INBOX => "inbox",
        s if s == pages() => "pages",
        s if s == canvas() => "canvas",
        _ => "other",
    }
}

fn kind_name(kind: BlockKind) -> &'static str {
    match kind {
        BlockKind::Paragraph => "p",
        BlockKind::Heading(_) => "h",
        BlockKind::Bulleted => "bullet",
        BlockKind::Numbered => "number",
        BlockKind::Check { done: false } => "check",
        BlockKind::Check { done: true } => "done",
        BlockKind::Code(_) => "code",
        BlockKind::Card => "card",
        BlockKind::Quote => "quote",
        BlockKind::Divider => "divider",
        BlockKind::Callout(_) => "callout",
        BlockKind::Table(_) => "table",
        BlockKind::Image { .. } => "image",
        BlockKind::NoteCard { .. } => "note-card",
        BlockKind::LinkCard => "link-card",
    }
}

fn time(at: Option<Timestamp>) -> String {
    at.map_or("-".into(), |at| at.as_millis().to_string())
}

fn block_line(block: &Block) -> String {
    format!(
        "{} {:?} @{}",
        kind_name(block.kind()),
        block.text(),
        time(block.created_at())
    )
}

/// A fixture block's number, or `new` for an id a verb made.
fn block_name(id: BlockId) -> String {
    let bytes = id.to_bytes();
    if bytes.iter().all(|b| *b == bytes[0]) {
        bytes[0].to_string()
    } else {
        "new".into()
    }
}

/// Every block of a Space's document, as `kind "text" @time`.
fn shown(lib: &Lib, space: SpaceId) -> Vec<String> {
    lib.document(space)
        .unwrap()
        .iter()
        .map(|(block, _)| block_line(block))
        .collect()
}

fn ids(lib: &Lib, space: SpaceId) -> Vec<BlockId> {
    lib.document(space)
        .unwrap()
        .iter()
        .map(|(block, _)| block.id())
        .collect()
}

/// Each stroke as its number and where its anchor is now: the block's
/// index in its document and the offset.
fn ink(lib: &Lib, space: SpaceId) -> Vec<String> {
    let document = lib.document(space).unwrap();
    document
        .strokes()
        .map(|stroke| {
            let number = stroke.id().to_bytes()[0] - 0x50;
            match stroke.anchor() {
                InkAnchor::Text { block, at } => {
                    format!("{number} text #{}+{at}", document.index_of(block).unwrap())
                }
                InkAnchor::Margin { block, at } => {
                    format!(
                        "{number} margin #{}+{at}",
                        document.index_of(block).unwrap()
                    )
                }
                InkAnchor::Canvas { origin: [x, y] } => format!("{number} canvas {x},{y}"),
            }
        })
        .collect()
}

fn change_line(change: &Change) -> String {
    match change {
        Change::Block(block) => {
            format!("+{} {}", space_name(block.space()), block_line(block))
        }
        Change::BlockRemoved { space, id } => {
            format!("-{} {}", space_name(*space), block_name(*id))
        }
        Change::Space(space) => format!(
            "space {} updated {}",
            space_name(space.id()),
            space.updated_at().as_millis()
        ),
        Change::Stroke(stroke) => {
            format!("stroke {}", stroke.id().to_bytes()[0] - 0x50)
        }
        Change::TextBox(textbox) => {
            let [x, y] = textbox.origin();
            format!(
                "box {x},{y} width {} seq {}",
                textbox.width(),
                textbox.seq()
            )
        }
        Change::Task(task) => format!("task {}", task_line(task)),
        Change::CaptureDraft(text) => format!("draft {text:?}"),
        other => format!("{other:?}"),
    }
}

fn task_line(task: &Task) -> String {
    let line = match task.line() {
        None => "-",
        Some(line) if line.joined() => "joined",
        Some(_) => "left",
    };
    let state = if task.is_done() { "done" } else { "open" };
    format!("{:?} {state} line {line}", task.title())
}

/// What the library sent since the last call: one entry per batch, and
/// `commit now` where it asked for one.
fn sent(lib: &mut Lib) -> Vec<Vec<String>> {
    std::mem::take(&mut lib.sink.0)
        .into_iter()
        .map(|sent| match sent {
            Sent::Batch(changes) => changes.iter().map(change_line).collect(),
            Sent::CommitNow => vec!["commit now".into()],
        })
        .collect()
}

fn nothing() -> Vec<Vec<String>> {
    vec![]
}

fn strs(lines: &[&str]) -> Vec<String> {
    lines.iter().map(|line| (*line).to_owned()).collect()
}

#[test]
fn the_capture_draft_is_kept_and_saved_only_when_it_changes() {
    let mut lib = Library::open(
        Snapshot {
            capture_draft: "left from last time".into(),
            ..Snapshot::default()
        },
        Sink::default(),
        t(0),
    );
    assert_eq!(
        lib.capture_draft(),
        "left from last time",
        "the stored draft is there at launch"
    );

    lib.set_capture_draft("left from last time");
    lib.set_capture_draft("a new thought\nline two ");
    lib.set_capture_draft("a new thought\nline two ");
    lib.navigate(Page::Tasks);

    assert_eq!(
        sent(&mut lib),
        vec![
            strs(&["draft \"a new thought\\nline two \""]),
            vec![format!("{:?}", Change::Ui(UiState::new(Page::Tasks, None)))],
        ],
        "one batch for the one change, kept as typed, and navigating doesn't rewrite it"
    );
    assert_eq!(lib.capture_draft(), "a new thought\nline two ");
}

#[test]
fn a_capture_appends_its_lines_as_one_capture_and_commits_at_once() {
    let mut lib = lib(Some(three_captures()));
    let before = ids(&lib, INBOX);

    let captured = lib.capture(
        "  buy bread \r\n\r\n\teggs\u{0}too\n   \n- not a list\n",
        CaptureFrom::Draft,
        t(5000),
    );

    assert_eq!(captured, Captured::Saved);
    assert_eq!(
        shown(&lib, INBOX),
        strs(&[
            "p \"milk\" @100",
            "p \"talk ideas\" @200",
            "bullet \"start with the demo\" @200",
            "check \"call the bank\" @300",
            "p \"  buy bread\" @5000",
            "p \" eggs too\" @5000",
            "p \"- not a list\" @5000",
        ]),
        "a paragraph per line that isn't blank, trimmed at its end, with control characters \
         as spaces and no Markdown shortcut"
    );
    assert_eq!(ids(&lib, INBOX)[..4], before[..], "after the last block");
    let document = lib.document(INBOX).unwrap();
    assert_eq!(
        (document.captures(), document.capture_at(5)),
        (4, Some(4..7)),
        "the three lines are one capture"
    );
    assert_eq!(
        sent(&mut lib),
        vec![
            strs(&[
                "+inbox p \"  buy bread\" @5000",
                "+inbox p \" eggs too\" @5000",
                "+inbox p \"- not a list\" @5000",
                "space inbox updated 5000",
            ]),
            strs(&["commit now"]),
        ],
        "one batch, then the request to commit it"
    );
}

#[test]
fn a_capture_fills_an_empty_last_paragraph_and_nothing_else() {
    let mut lib = lib(Some(inbox_of(&[
        (P, "milk", Some(100)),
        (P, "", Some(150)),
    ])));

    lib.capture("eggs\nbread", CaptureFrom::Draft, t(5000));

    assert_eq!(
        (shown(&lib, INBOX), ids(&lib, INBOX)[..2].to_vec()),
        (
            strs(&["p \"milk\" @100", "p \"eggs\" @5000", "p \"bread\" @5000"]),
            vec![bid(1), bid(2)]
        ),
        "the first line fills the empty paragraph, which takes the capture's time"
    );
    assert_eq!(lib.document(INBOX).unwrap().captures(), 2);

    let mut lib = lib_ending_in(CHECK, "");
    lib.capture("eggs", CaptureFrom::Draft, t(5000));
    assert_eq!(
        shown(&lib, INBOX),
        strs(&["p \"milk\" @100", "check \"\" @150", "p \"eggs\" @5000"]),
        "an empty checklist line is left alone"
    );

    let mut lib = lib_ending_in(P, "  ");
    lib.capture("eggs", CaptureFrom::Draft, t(5000));
    assert_eq!(
        shown(&lib, INBOX),
        strs(&["p \"milk\" @100", "p \"  \" @150", "p \"eggs\" @5000"]),
        "and so is a paragraph of spaces"
    );
}

fn lib_ending_in(kind: BlockKind, text: &str) -> Lib {
    lib(Some(inbox_of(&[
        (P, "milk", Some(100)),
        (kind, text, Some(150)),
    ])))
}

#[test]
fn the_first_capture_of_a_new_file_fills_the_inbox() {
    let mut lib = lib(Some(Document::pages(INBOX, vec![], vec![]).unwrap()));
    lib.set_capture_draft("first thought");
    sent(&mut lib);

    assert_eq!(
        lib.capture("first thought", CaptureFrom::Draft, t(5000)),
        Captured::Saved
    );

    assert_eq!(shown(&lib, INBOX), strs(&["p \"first thought\" @5000"]));
    assert_eq!(lib.document(INBOX).unwrap().captures(), 1);
    assert_eq!(
        sent(&mut lib),
        vec![
            strs(&[
                "+inbox p \"first thought\" @5000",
                "space inbox updated 5000",
                "draft \"\"",
            ]),
            strs(&["commit now"]),
        ],
        "the draft is cleared in the capture's own batch"
    );
    assert_eq!(lib.capture_draft(), "");
}

#[test]
fn a_capture_from_aside_saves_at_once_and_keeps_the_draft() {
    let mut lib = lib(Some(Document::pages(INBOX, vec![], vec![]).unwrap()));
    lib.set_capture_draft("half typed on Home");
    sent(&mut lib);

    assert_eq!(
        lib.capture("from the popup", CaptureFrom::Aside, t(5000)),
        Captured::Saved
    );

    assert_eq!(shown(&lib, INBOX), strs(&["p \"from the popup\" @5000"]));
    assert_eq!(
        sent(&mut lib),
        vec![
            strs(&[
                "+inbox p \"from the popup\" @5000",
                "space inbox updated 5000",
            ]),
            strs(&["commit now"]),
        ],
        "no draft change in the batch, and the request to commit it"
    );
    assert_eq!(lib.capture_draft(), "half typed on Home");
}

#[test]
fn a_blank_capture_and_a_missing_inbox_change_nothing() {
    let mut lib = lib(Some(three_captures()));
    lib.set_capture_draft(" \n");
    sent(&mut lib);

    assert_eq!(
        lib.capture(" \n\t\r\n", CaptureFrom::Draft, t(5000)),
        Captured::Blank
    );
    assert_eq!(
        (
            sent(&mut lib),
            lib.capture_draft(),
            shown(&lib, INBOX).len()
        ),
        (nothing(), " \n", 4),
        "blank text saves nothing and keeps the draft"
    );

    let mut unloaded = super::capture_tests::lib(None);
    unloaded.set_capture_draft("keep me");
    sent(&mut unloaded);
    assert_eq!(
        unloaded.capture("keep me", CaptureFrom::Draft, t(5000)),
        Captured::NoInbox
    );
    assert_eq!(
        (sent(&mut unloaded), unloaded.capture_draft()),
        (nothing(), "keep me"),
        "an Inbox that isn't in memory takes nothing, and the draft stays"
    );
    assert_eq!(
        unloaded.capture("  ", CaptureFrom::Draft, t(5000)),
        Captured::Blank,
        "blank text is blank whatever the Inbox"
    );

    let mut empty: Lib = Library::open(Snapshot::default(), Sink::default(), t(0));
    assert_eq!(
        empty.capture("no file", CaptureFrom::Draft, t(5000)),
        Captured::NoInbox
    );
    assert_eq!(sent(&mut empty), nothing(), "a snapshot with no Inbox row");
}

#[test]
fn a_capture_is_one_undo_step_and_redo_keeps_its_time() {
    let mut lib = lib(Some(three_captures()));
    lib.capture("one\ntwo", CaptureFrom::Draft, t(5000));
    let captured = ids(&lib, INBOX);
    sent(&mut lib);

    lib.undo(INBOX, t(6000));

    assert_eq!(
        (
            shown(&lib, INBOX).len(),
            lib.document(INBOX).unwrap().captures()
        ),
        (4, 3),
        "one undo takes both lines back"
    );
    assert_eq!(
        sent(&mut lib),
        vec![strs(&[
            "-inbox new",
            "-inbox new",
            "space inbox updated 6000"
        ])]
    );

    lib.redo(INBOX, t(7000));

    assert_eq!(
        (shown(&lib, INBOX)[4..].to_vec(), ids(&lib, INBOX)),
        (strs(&["p \"one\" @5000", "p \"two\" @5000"]), captured),
        "redo brings the same blocks back with the capture's time"
    );
}

#[test]
fn deleting_a_capture_removes_its_whole_run_and_only_that() {
    let mut lib = lib(Some(three_captures()));

    assert!(lib.delete_capture(bid(3), t(5000)), "by its second line");

    assert_eq!(
        (shown(&lib, INBOX), ids(&lib, INBOX)),
        (
            strs(&["p \"milk\" @100", "check \"call the bank\" @300"]),
            vec![bid(1), bid(4)]
        ),
        "both lines go, and the captures around keep their ids, text, and times"
    );
    assert_eq!(
        sent(&mut lib),
        vec![strs(&["-inbox 3", "-inbox 2", "space inbox updated 5000"])],
        "one batch, with no hurry to commit it"
    );

    lib.undo(INBOX, t(6000));

    assert_eq!(
        (shown(&lib, INBOX), ids(&lib, INBOX)),
        (
            strs(&[
                "p \"milk\" @100",
                "p \"talk ideas\" @200",
                "bullet \"start with the demo\" @200",
                "check \"call the bank\" @300",
            ]),
            vec![bid(1), bid(2), bid(3), bid(4)]
        ),
        "undo brings the capture back where it was"
    );
}

#[test]
fn the_capture_verbs_refuse_a_block_that_is_in_no_capture() {
    let mut lib = lib(Some(inbox_of(&[
        (P, "milk", Some(100)),
        (P, " ", Some(200)),
    ])));
    lib.attach_document(
        Document::pages(
            pages(),
            vec![line(pages(), 9, P, "elsewhere", Some(50))],
            vec![],
        )
        .unwrap(),
        t(0),
    );

    for (why, block) in [
        ("a blank block", bid(2)),
        ("a block of another Space", bid(9)),
        ("no block at all", bid(77)),
    ] {
        assert!(!lib.delete_capture(block, t(5000)), "delete, {why}");
        assert_eq!(lib.capture_to_task(block, t(5000)), None, "task, {why}");
        assert_eq!(
            lib.move_capture(block, pages(), t(5000)),
            Err(MoveError::Refused),
            "move, {why}"
        );
    }
    assert_eq!(
        (
            sent(&mut lib),
            shown(&lib, INBOX).len(),
            shown(&lib, pages()),
            lib.tasks_open().len()
        ),
        (nothing(), 2, strs(&["p \"elsewhere\" @50"]), 0),
        "nothing is saved or changed"
    );
}

#[test]
fn removing_the_only_capture_leaves_one_new_empty_paragraph() {
    let mut lib = lib(Some(inbox_of(&[
        (CHECK, "only", Some(100)),
        (P, "capture", Some(100)),
    ])));
    let task = lib.promote_line(INBOX, bid(1), t(200)).unwrap();
    sent(&mut lib);

    assert!(lib.delete_capture(bid(1), t(5000)));

    assert_eq!(shown(&lib, INBOX), strs(&["p \"\" @5000"]));
    assert_eq!(
        block_name(ids(&lib, INBOX)[0]),
        "new",
        "the paragraph is a new block, not the tracked line emptied"
    );
    assert_eq!(
        sent(&mut lib),
        vec![strs(&[
            "+inbox p \"\" @5000",
            "-inbox 2",
            "-inbox 1",
            "task \"only\" open line left",
            "space inbox updated 5000",
        ])],
        "the new paragraph, the removals, and the task that leaves its line, in one batch"
    );
    assert_eq!(
        lib.task(task).map(task_line),
        Some("\"only\" open line left".into()),
        "the task keeps its last title"
    );
    assert_eq!(lib.document(INBOX).unwrap().captures(), 0);
}

#[test]
fn ink_on_a_removed_capture_moves_to_the_nearest_block_that_stays() {
    let text = |n: u8, at: u32| InkAnchor::Text { block: bid(n), at };
    let margin = |n: u8, at: u32| InkAnchor::Margin { block: bid(n), at };
    let anchors = [text(2, 3), margin(3, 0), text(1, 2), text(4, 1)];
    let mut lib = lib(Some(inbox_with_ink(
        &[
            (P, "milk", Some(100)),
            (P, "talk ideas", Some(200)),
            (BULLET, "start with the demo", Some(200)),
            (CHECK, "call the bank", Some(300)),
        ],
        &anchors,
    )));

    assert!(lib.delete_capture(bid(2), t(5000)));

    assert_eq!(
        ink(&lib, INBOX),
        strs(&["1 text #0+4", "2 margin #0+4", "3 text #0+2", "4 text #1+1"]),
        "both strokes land at the end of the block before, each keeping its kind, \
         and ink elsewhere stays"
    );
    assert_eq!(
        sent(&mut lib),
        vec![strs(&[
            "-inbox 3",
            "stroke 2",
            "-inbox 2",
            "stroke 1",
            "space inbox updated 5000",
        ])],
        "each moved stroke is in the batch with the removal"
    );

    assert!(lib.delete_capture(bid(1), t(6000)));

    assert_eq!(
        ink(&lib, INBOX),
        strs(&["1 text #0+0", "2 margin #0+0", "3 text #0+0", "4 text #0+1"]),
        "with no block before, the ink lands at the start of the one after"
    );

    assert!(lib.delete_capture(bid(4), t(7000)));

    assert_eq!(
        (shown(&lib, INBOX), ink(&lib, INBOX)),
        (
            strs(&["p \"\" @7000"]),
            strs(&["1 text #0+0", "2 margin #0+0", "3 text #0+0", "4 text #0+0"])
        ),
        "with nothing left, all of it lands on the new empty paragraph"
    );
    assert_eq!(
        sent(&mut lib)[1],
        strs(&[
            "+inbox p \"\" @7000",
            "-inbox 4",
            "stroke 1",
            "stroke 2",
            "stroke 3",
            "stroke 4",
            "space inbox updated 7000",
        ]),
        "the last removal records every stroke it moved"
    );

    for now in [8000, 9000, 10_000] {
        lib.undo(INBOX, t(now));
    }

    let document = lib.document(INBOX).unwrap();
    assert_eq!(
        document
            .strokes()
            .map(|stroke| stroke.anchor())
            .collect::<Vec<_>>(),
        anchors.to_vec(),
        "three undos put every stroke back on its own text"
    );
}

#[test]
fn making_a_task_joins_the_lines_into_its_title_and_removes_the_capture() {
    let mut lib = lib(Some(inbox_of(&[
        (P, "milk", Some(100)),
        (P, "  call the  ", Some(200)),
        (BULLET, "plumber back", Some(200)),
    ])));

    let task = lib.capture_to_task(bid(2), t(5000)).unwrap().task();

    assert_eq!(
        lib.task(task).map(|task| (
            task_line(task),
            task.due(),
            task.created_at(),
            task.is_live()
        )),
        Some((
            "\"call the plumber back\" open line -".into(),
            None,
            t(5000),
            true
        )),
        "one open task with no due date and no line"
    );
    assert_eq!(lib.task_spaces(task), vec![], "and no link");
    assert_eq!(
        shown(&lib, INBOX),
        strs(&["p \"milk\" @100"]),
        "the capture left the Inbox"
    );
    assert_eq!(
        sent(&mut lib),
        vec![strs(&[
            "-inbox 3",
            "-inbox 2",
            "task \"call the plumber back\" open line -",
            "space inbox updated 5000",
        ])],
        "the removal and the task are one batch"
    );

    lib.undo(INBOX, t(6000));

    assert_eq!(
        (shown(&lib, INBOX).len(), lib.tasks_open().len()),
        (3, 1),
        "undo brings the capture back and leaves the task"
    );
}

#[test]
fn tracked_lines_of_a_capture_keep_their_own_tasks() {
    let mut lib = lib(Some(inbox_of(&[
        (CHECK, "buy milk", Some(100)),
        (P, "and eggs", Some(100)),
        (DONE, "call the bank", Some(100)),
        (CHECK, "book a table", Some(200)),
        (CHECK, "send the form", Some(200)),
    ])));
    let [milk, bank, table, form] =
        [1, 3, 4, 5].map(|n| lib.promote_line(INBOX, bid(n), t(300)).unwrap());
    sent(&mut lib);

    let did = lib.capture_to_task(bid(2), t(5000));

    let Some(ToTask::Made(made)) = did else {
        panic!("the untracked line makes a task, and the answer says so: {did:?}");
    };
    assert!(
        made != milk && made != bank,
        "the untracked line makes a task of its own"
    );
    assert_eq!(
        [made, milk, bank].map(|id| lib.task(id).map(task_line).unwrap()),
        [
            "\"and eggs\" open line -".to_owned(),
            "\"buy milk\" open line left".to_owned(),
            "\"call the bank\" done line left".to_owned(),
        ],
        "its title holds only the untracked line, and each tracked task leaves its line \
         with its title and done state"
    );
    assert_eq!(
        sent(&mut lib),
        vec![strs(&[
            "-inbox 3",
            "task \"call the bank\" done line left",
            "-inbox 2",
            "-inbox 1",
            "task \"buy milk\" open line left",
            "task \"and eggs\" open line -",
            "space inbox updated 5000",
        ])]
    );

    let returned = lib.capture_to_task(bid(5), t(6000));

    assert_eq!(
        returned,
        Some(ToTask::Kept(table)),
        "with every line tracked, the answer is the first line's task, kept and not made"
    );
    assert_eq!(
        (
            lib.tasks_open().len() + lib.tasks_done().len(),
            [table, form].map(|id| lib.task(id).map(task_line).unwrap()),
            shown(&lib, INBOX)
        ),
        (
            5,
            [
                "\"book a table\" open line left".to_owned(),
                "\"send the form\" open line left".to_owned()
            ],
            strs(&["p \"\" @6000"])
        ),
        "no task is made, and the capture still goes"
    );
}

#[test]
fn a_line_whose_task_has_left_it_goes_into_the_new_tasks_title() {
    let mut lib = lib(Some(inbox_of(&[
        (CHECK, "buy milk", Some(100)),
        (P, "and eggs", Some(100)),
        (CHECK, "call the bank", Some(200)),
    ])));
    let [milk, bank] = [1, 3].map(|n| lib.promote_line(INBOX, bid(n), t(300)).unwrap());
    for (n, text) in [(1, "buy oat milk"), (3, "call the bank at nine")] {
        let document = lib.document(INBOX).unwrap();
        let start = Point {
            block: bid(n),
            offset: 0,
        };
        let end = Point {
            block: bid(n),
            offset: document.block(bid(n)).unwrap().len(),
        };
        let whole = document.range(start, end).unwrap();
        lib.edit(
            INBOX,
            Selection::caret(start).into(),
            Edit::SetKind {
                range: whole,
                kind: P,
            },
            t(400),
        )
        .unwrap();
        lib.edit(
            INBOX,
            Selection::caret(start).into(),
            Edit::Insert {
                range: whole,
                text: text.into(),
                marks: MarkSet::EMPTY,
                by: InsertBy::Paste,
            },
            t(500),
        )
        .unwrap();
    }
    assert_eq!(
        [milk, bank].map(|id| lib.task(id).map(task_line).unwrap()),
        [
            "\"buy milk\" open line left".to_owned(),
            "\"call the bank\" open line left".to_owned()
        ],
        "both tasks left their lines when the lines became paragraphs, and kept their titles"
    );
    sent(&mut lib);

    let made = lib.capture_to_task(bid(2), t(5000)).unwrap().task();

    assert_eq!(
        (made != milk, lib.task(made).map(task_line)),
        (true, Some("\"buy oat milk and eggs\" open line -".into())),
        "the rewritten line is in the new title, though a task that left it still owns it"
    );

    let alone = lib.capture_to_task(bid(3), t(6000)).unwrap().task();

    assert_eq!(
        (alone != bank, lib.task(alone).map(task_line)),
        (true, Some("\"call the bank at nine\" open line -".into())),
        "a capture of one such line makes a task, where it made none"
    );
    assert_eq!(
        (
            [milk, bank].map(|id| lib.task(id).map(task_line).unwrap()),
            lib.tasks_open().len(),
            shown(&lib, INBOX)
        ),
        (
            [
                "\"buy milk\" open line left".to_owned(),
                "\"call the bank\" open line left".to_owned()
            ],
            4,
            strs(&["p \"\" @6000"])
        ),
        "the tasks that had left stay as they were, and both captures are gone"
    );
}

fn notes() -> Document {
    Document::pages(
        pages(),
        vec![line(pages(), 21, P, "notes so far", None)],
        vec![],
    )
    .unwrap()
}

#[test]
fn a_capture_moved_to_a_pages_space_lands_at_its_end_under_new_ids() {
    let marked = Block::from_stored(
        bid(3),
        INBOX,
        None,
        OrderKey::from_bytes(vec![3]).unwrap(),
        DONE,
        "start with the demo".into(),
        Marks::from_spans(
            "start with the demo",
            &[MarkSpan {
                start: 0,
                end: 5,
                mark: Mark::Bold,
            }],
        )
        .unwrap(),
        Some(t(200)),
    )
    .unwrap();
    let inbox = Document::pages(
        INBOX,
        vec![
            line(INBOX, 1, P, "milk", Some(100)),
            line(
                INBOX,
                2,
                BlockKind::Heading(HeadingLevel::Two),
                "talk",
                Some(200),
            ),
            marked.clone(),
        ],
        vec![],
    )
    .unwrap();
    let mut lib = lib(Some(inbox));
    lib.attach_document(notes(), t(0));

    assert_eq!(lib.move_capture(bid(3), pages(), t(5000)), Ok(()));

    assert_eq!(
        (shown(&lib, INBOX), shown(&lib, pages())),
        (
            strs(&["p \"milk\" @100"]),
            strs(&[
                "p \"notes so far\" @-",
                "h \"talk\" @200",
                "done \"start with the demo\" @200",
            ])
        ),
        "the whole capture is after the target's last block, with its kinds and times"
    );
    let target = lib.document(pages()).unwrap();
    let moved = target.get(2).unwrap();
    assert_eq!(
        (
            moved.marks(),
            block_name(moved.id()),
            block_name(target.get(1).unwrap().id()),
            target.capture_at(1)
        ),
        (marked.marks(), "new".into(), "new".into(), Some(1..3)),
        "its marks come along, both blocks have new ids, and it is still one capture"
    );
    assert_eq!(
        sent(&mut lib),
        vec![strs(&[
            "-inbox 3",
            "-inbox 2",
            "+pages h \"talk\" @200",
            "+pages done \"start with the demo\" @200",
            "space inbox updated 5000",
            "space pages updated 5000",
        ])],
        "the removal and the arrival are one batch"
    );
}

#[test]
fn a_moved_capture_fills_a_trailing_empty_paragraph_only_with_a_paragraph() {
    let ending_empty = || {
        Document::pages(
            pages(),
            vec![
                line(pages(), 21, P, "notes so far", None),
                line(pages(), 22, P, "", Some(40)),
            ],
            vec![],
        )
        .unwrap()
    };
    let mut lib = lib(Some(three_captures()));
    lib.attach_document(ending_empty(), t(0));

    lib.move_capture(bid(1), pages(), t(5000)).unwrap();
    assert_eq!(
        (shown(&lib, pages()), ids(&lib, pages())),
        (
            strs(&["p \"notes so far\" @-", "p \"milk\" @100"]),
            vec![bid(21), bid(22)]
        ),
        "a paragraph fills the empty one and keeps the capture's own time"
    );

    let mut lib = super::capture_tests::lib(Some(three_captures()));
    lib.attach_document(ending_empty(), t(0));

    lib.move_capture(bid(4), pages(), t(5000)).unwrap();
    assert_eq!(
        shown(&lib, pages()),
        strs(&[
            "p \"notes so far\" @-",
            "p \"\" @40",
            "check \"call the bank\" @300"
        ]),
        "a checklist line goes after it, so the old block never becomes a line"
    );
}

#[test]
fn a_code_block_merged_into_a_blank_block_keeps_one_time_for_all_its_lines() {
    let mut lib = lib(Some(inbox_of(&[
        (P, "milk", Some(100)),
        (P, "", Some(150)),
        (CODE, "let a = 1;\nlet b = 2;\nlet c = 3;", Some(200)),
        (CODE, "x\ny", None),
        (P, "eggs", Some(300)),
    ])));
    let above = Point {
        block: bid(2),
        offset: 0,
    };
    let code_end = Point {
        block: bid(3),
        offset: 0,
    };
    let range = lib.document(INBOX).unwrap().range(above, code_end).unwrap();
    lib.edit(
        INBOX,
        Selection::caret(above).into(),
        Edit::Delete {
            range,
            by: DeleteBy::Char,
        },
        t(6000),
    )
    .unwrap();

    assert_eq!(
        (
            shown(&lib, INBOX),
            lib.document(INBOX).unwrap().capture_at(2),
            lib.document(INBOX).unwrap().captures()
        ),
        (
            strs(&[
                "p \"milk\" @100",
                "p \"let a = 1;\" @200",
                "p \"let b = 2;\" @200",
                "p \"let c = 3;\" @200",
                "code \"x\\ny\" @-",
                "p \"eggs\" @300",
            ]),
            Some(1..4),
            4
        ),
        "every line of the merged code block has the time its text began, so it is one capture"
    );
}

#[test]
fn a_merge_into_a_blank_block_keeps_the_time_of_the_text_that_moved_in() {
    let mut lib = lib(Some(inbox_of(&[
        (P, "milk", Some(100)),
        (P, " ", Some(150)),
        (P, "talk ideas", Some(200)),
        (BULLET, "start with the demo", Some(200)),
        (P, "", Some(250)),
        (P, "an older line", None),
    ])));
    let backspace_at_start = |lib: &mut Lib, n: u8, now: i64| {
        let start = Point {
            block: bid(n),
            offset: 0,
        };
        lib.edit(
            INBOX,
            Selection::caret(start).into(),
            Edit::BackspaceAtStart { block: bid(n) },
            t(now),
        )
        .unwrap();
    };

    backspace_at_start(&mut lib, 3, 5000);

    assert_eq!(
        (
            shown(&lib, INBOX)[..3].to_vec(),
            ids(&lib, INBOX)[..3].to_vec()
        ),
        (
            strs(&[
                "p \"milk\" @100",
                "p \" talk ideas\" @200",
                "bullet \"start with the demo\" @200",
            ]),
            vec![bid(1), bid(2), bid(4)]
        ),
        "the blank block above takes the line's text and the time that text began"
    );
    assert_eq!(
        (
            lib.document(INBOX).unwrap().capture_at(1),
            lib.document(INBOX).unwrap().captures()
        ),
        (Some(1..3), 3),
        "so the two-line capture is still one"
    );

    backspace_at_start(&mut lib, 6, 6000);

    assert_eq!(
        (
            shown(&lib, INBOX)[3..].to_vec(),
            ids(&lib, INBOX)[3..].to_vec()
        ),
        (strs(&["p \"an older line\" @-"]), vec![bid(5)]),
        "text with no time moves in with none"
    );

    backspace_at_start(&mut lib, 2, 7000);

    assert_eq!(
        shown(&lib, INBOX)[0],
        "p \"milk talk ideas\" @100",
        "a block that has text keeps its own time when more is merged onto it"
    );

    lib.undo(INBOX, t(8000));
    lib.undo(INBOX, t(8100));
    lib.undo(INBOX, t(8200));

    assert_eq!(
        shown(&lib, INBOX),
        strs(&[
            "p \"milk\" @100",
            "p \" \" @150",
            "p \"talk ideas\" @200",
            "bullet \"start with the demo\" @200",
            "p \"\" @250",
            "p \"an older line\" @-",
        ]),
        "and undo puts every block back with the time it had"
    );
}

/// Types `text` at the end of a Space's last block, or presses Enter there
/// when `text` is a line break.
fn at_the_end(lib: &mut Lib, space: SpaceId, text: &str, now: i64) {
    let document = lib.document(space).unwrap();
    let end = document.end().unwrap();
    let range = document.range(end, end).unwrap();
    let edit = match text {
        "
" => Edit::Break { range },
        _ => Edit::Insert {
            range,
            text: text.into(),
            marks: MarkSet::EMPTY,
            by: InsertBy::Typing,
        },
    };
    lib.edit(space, Selection::caret(end).into(), edit, t(now))
        .unwrap();
}

#[test]
fn a_move_is_a_step_in_the_inbox_and_clears_the_targets_history() {
    let mut lib = lib(Some(three_captures()));
    lib.attach_document(notes(), t(0));
    at_the_end(&mut lib, pages(), "!", 500);
    at_the_end(
        &mut lib,
        pages(),
        "
",
        1000,
    );
    lib.undo(pages(), t(2000));
    assert_eq!(
        shown(&lib, pages()),
        strs(&["p \"notes so far!\" @-"]),
        "the target has a step to undo and a line to redo, whose order key is free again"
    );

    lib.move_capture(bid(2), pages(), t(5000)).unwrap();
    let moved = strs(&[
        "p \"notes so far!\" @-",
        "p \"talk ideas\" @200",
        "bullet \"start with the demo\" @200",
    ]);
    let copies = ids(&lib, pages());
    sent(&mut lib);

    assert_eq!(
        (
            lib.undo(pages(), t(6000)),
            lib.redo(pages(), t(6100)),
            shown(&lib, pages()),
            ids(&lib, pages()),
            sent(&mut lib)
        ),
        (None, None, moved, copies.clone(), nothing()),
        "neither undo nor redo in the target has a step: the capture stays, the typed mark stays, and the undone line doesn't come back onto the capture's order key"
    );

    lib.undo(INBOX, t(6500));

    assert_eq!(
        (ids(&lib, INBOX), shown(&lib, pages()).len()),
        (vec![bid(1), bid(2), bid(3), bid(4)], 3),
        "undo in the Inbox brings the capture back and leaves the copy"
    );
    assert_eq!(
        sent(&mut lib),
        vec![strs(&[
            "+inbox bullet \"start with the demo\" @200",
            "+inbox p \"talk ideas\" @200",
            "space inbox updated 6500",
        ])]
    );

    at_the_end(&mut lib, pages(), " first", 7000);
    lib.undo(pages(), t(8000));
    assert_eq!(
        (shown(&lib, pages()), ids(&lib, pages())),
        (
            strs(&[
                "p \"notes so far!\" @-",
                "p \"talk ideas\" @200",
                "bullet \"start with the demo\" @200",
            ]),
            copies.clone()
        ),
        "an edit after the move is a step of its own, and undoing it leaves the capture"
    );
    assert_eq!(lib.undo(pages(), t(8500)), None, "with nothing under it");
    lib.redo(pages(), t(9000));
    assert_eq!(
        shown(&lib, pages())[2],
        "bullet \"start with the demo first\" @200",
        "and redo brings the edit back"
    );

    let stored: Vec<Block> = lib
        .document(pages())
        .unwrap()
        .iter()
        .map(|(block, _)| block.clone())
        .collect();
    assert!(
        stored
            .windows(2)
            .all(|pair| pair[0].order() < pair[1].order()),
        "every block has an order key of its own, in order"
    );
    let loaded = Document::pages(pages(), stored.clone(), vec![]).unwrap();
    assert_eq!(
        loaded
            .iter()
            .map(|(block, _)| block.id())
            .collect::<Vec<_>>(),
        copies,
        "and the document loads again from its blocks"
    );
}

#[test]
fn a_move_needs_the_targets_document_and_looks_the_capture_up_again() {
    let mut lib = lib(Some(three_captures()));

    assert_eq!(
        lib.move_capture(bid(2), pages(), t(5000)),
        Err(MoveError::NeedsDocument(pages())),
        "the target isn't in memory"
    );
    assert_eq!(
        (sent(&mut lib), shown(&lib, INBOX).len()),
        (nothing(), 4),
        "and nothing changed"
    );

    lib.attach_document(notes(), t(5100));
    lib.delete_capture(bid(1), t(5200));
    sent(&mut lib);

    assert_eq!(
        lib.move_capture(bid(3), pages(), t(5400)),
        Ok(()),
        "the second call finds the capture again by its block, wherever it is by then"
    );
    assert_eq!(
        (shown(&lib, INBOX), shown(&lib, pages())),
        (
            strs(&["check \"call the bank\" @300"]),
            strs(&[
                "p \"notes so far\" @-",
                "p \"talk ideas\" @200",
                "bullet \"start with the demo\" @200"
            ])
        )
    );
    assert_eq!(
        lib.move_capture(bid(3), pages(), t(5500)),
        Err(MoveError::Refused),
        "and a third finds the block gone"
    );
}

#[test]
fn a_move_refuses_the_inbox_the_trash_and_a_space_that_is_not_there() {
    let mut lib = lib(Some(three_captures()));
    let missing = SpaceId::from_bytes(&[0xee; 16]).unwrap();

    for (why, to) in [
        ("the Inbox", INBOX),
        ("a trashed Space", trashed()),
        ("a missing Space", missing),
    ] {
        assert_eq!(
            lib.move_capture(bid(1), to, t(5000)),
            Err(MoveError::Refused),
            "{why}"
        );
    }
    assert_eq!(
        (sent(&mut lib), shown(&lib, INBOX).len()),
        (nothing(), 4),
        "nothing changed"
    );
}

fn bx(k: u8) -> BoxId {
    BoxId::from_bytes(&[0x30 + k; 16]).unwrap()
}

/// A canvas with two boxes, a stroke on the canvas to the right of both
/// and above them, a stroke on the first box's text whose points reach far
/// right, and a saved view.
fn board() -> Document {
    let textbox = |k: u8, origin, width| {
        TextBox::from_stored(bx(k), canvas(), origin, width, u64::from(k) - 1).unwrap()
    };
    let boxed = |n: u8, k: u8, text: &str| {
        Block::from_stored(
            bid(n),
            canvas(),
            Some(bx(k)),
            OrderKey::from_bytes(vec![n]).unwrap(),
            P,
            text.into(),
            Marks::plain(text.len() as u32),
            None,
        )
        .unwrap()
    };
    let far = Stroke::from_stored(
        sid(2),
        canvas(),
        InkAnchor::Text {
            block: bid(31),
            at: 1,
        },
        InkWidth::Fine,
        InkColor::Red,
        1,
        vec![[5000.0, -900.0]],
    )
    .unwrap();
    Document::canvas(
        canvas(),
        Viewport::new([5.0, 6.0], 1.5),
        vec![
            textbox(1, [100.0, 0.0], 320.0),
            textbox(2, [200.0, 50.0], 240.0),
        ],
        vec![boxed(31, 1, "first box"), boxed(32, 2, "second box")],
        vec![
            stroke(
                canvas(),
                1,
                InkAnchor::Canvas {
                    origin: [900.0, -40.0],
                },
            ),
            far,
        ],
    )
    .unwrap()
}

/// Each box as its origin, width, seq, and the lines in it.
fn boxes(lib: &Lib) -> Vec<String> {
    let document = lib.document(canvas()).unwrap();
    let mut boxes: Vec<&TextBox> = document.boxes().collect();
    boxes.sort_by_key(|textbox| textbox.seq());
    boxes
        .into_iter()
        .map(|textbox| {
            let [x, y] = textbox.origin();
            let lines: Vec<String> = document
                .box_blocks(textbox.id())
                .unwrap()
                .map(|ix| block_line(document.get(ix).unwrap()))
                .collect();
            format!(
                "{x},{y} width {} seq {}: {}",
                textbox.width(),
                textbox.seq(),
                lines.join(" | ")
            )
        })
        .collect()
}

#[test]
fn a_capture_moved_to_a_canvas_lands_in_a_new_box_beside_everything() {
    let mut lib = lib(Some(three_captures()));
    lib.attach_document(board(), t(0));
    let old = lib.document(canvas()).unwrap().clone();
    let old_boxes: Vec<TextBox> = old.boxes().cloned().collect();
    let old_blocks: Vec<Block> = old.iter().map(|(block, _)| block.clone()).collect();
    let old_ink: Vec<Stroke> = old.strokes().cloned().collect();

    assert_eq!(lib.move_capture(bid(2), canvas(), t(5000)), Ok(()));

    assert_eq!(
        boxes(&lib),
        strs(&[
            "100,0 width 320 seq 0: p \"first box\" @-",
            "200,50 width 240 seq 1: p \"second box\" @-",
            "950,-40 width 320 seq 2: p \"talk ideas\" @200 | bullet \"start with the demo\" @200",
        ]),
        "the new box is 48 right of the canvas stroke's right edge at 902, level with \
         that stroke's top, the topmost thing, and of the default width"
    );
    let document = lib.document(canvas()).unwrap();
    assert_eq!(
        (
            document
                .boxes()
                .filter(|textbox| [bx(1), bx(2)].contains(&textbox.id()))
                .cloned()
                .collect::<Vec<_>>(),
            document
                .iter()
                .take(2)
                .map(|(block, _)| block.clone())
                .collect::<Vec<_>>(),
            document.strokes().cloned().collect::<Vec<_>>(),
            document.view()
        ),
        (old_boxes, old_blocks, old_ink, old.view()),
        "no box, block, or stroke that was there changed, nor did the saved view"
    );
    assert_eq!(
        sent(&mut lib),
        vec![strs(&[
            "-inbox 3",
            "-inbox 2",
            "box 950,-40 width 320 seq 2",
            "+canvas p \"talk ideas\" @200",
            "+canvas bullet \"start with the demo\" @200",
            "space inbox updated 5000",
            "space canvas updated 5000",
        ])],
        "the box and its blocks arrive in the batch that removes the capture"
    );

    lib.move_capture(bid(1), canvas(), t(6000)).unwrap();

    assert_eq!(
        boxes(&lib)[3],
        "1318,-40 width 320 seq 3: p \"milk\" @100",
        "the next capture lands 48 right of the one before, in a row"
    );

    assert_eq!(
        (lib.undo(canvas(), t(7000)), boxes(&lib).len()),
        (None, 4),
        "undo on the canvas has no step, so both boxes stay"
    );
}

#[test]
fn a_capture_moved_to_an_empty_canvas_lands_at_the_origin() {
    let mut lib = lib(Some(three_captures()));
    lib.attach_document(
        Document::canvas(canvas(), None, vec![], vec![], vec![]).unwrap(),
        t(0),
    );

    lib.move_capture(bid(4), canvas(), t(5000)).unwrap();

    assert_eq!(
        boxes(&lib),
        strs(&["0,0 width 320 seq 0: check \"call the bank\" @300"])
    );
}

#[test]
fn a_moved_tracked_line_leaves_its_task_behind() {
    let mut lib = lib(Some(three_captures()));
    lib.attach_document(notes(), t(0));
    let task = lib.promote_line(INBOX, bid(4), t(400)).unwrap();
    sent(&mut lib);

    lib.move_capture(bid(4), pages(), t(5000)).unwrap();

    let copy = ids(&lib, pages())[1];
    assert_eq!(
        (
            lib.task(task).map(task_line),
            lib.line_task(copy),
            shown(&lib, pages())[1].as_str()
        ),
        (
            Some("\"call the bank\" open line left".into()),
            None,
            "check \"call the bank\" @300"
        ),
        "the task keeps its title as an ordinary task, and the copy is a plain line"
    );
    assert_eq!(
        sent(&mut lib),
        vec![strs(&[
            "-inbox 4",
            "task \"call the bank\" open line left",
            "+pages check \"call the bank\" @300",
            "space inbox updated 5000",
            "space pages updated 5000",
        ])]
    );
}

/// The blocks and strokes of one Space as a store would hold them after
/// every batch: the last write per record wins.
fn replayed(batches: &[Sent], space: SpaceId) -> (Vec<Block>, Vec<Stroke>) {
    let mut blocks: Vec<Block> = vec![];
    let mut strokes: Vec<Stroke> = vec![];
    for sent in batches {
        let Sent::Batch(changes) = sent else {
            continue;
        };
        for change in changes {
            match change {
                Change::Block(block) if block.space() == space => {
                    blocks.retain(|b| b.id() != block.id());
                    blocks.push(block.clone());
                }
                Change::BlockRemoved { space: of, id } if *of == space => {
                    blocks.retain(|b| b.id() != *id);
                }
                Change::Stroke(stroke) if stroke.space() == space => {
                    strokes.retain(|s| s.id() != stroke.id());
                    strokes.push(stroke.clone());
                }
                _ => {}
            }
        }
    }
    blocks.sort_by(|a, b| a.order().cmp(b.order()));
    strokes.sort_by_key(Stroke::id);
    (blocks, strokes)
}

#[test]
fn the_batches_of_every_capture_verb_rebuild_both_documents() {
    let anchors = [
        InkAnchor::Text {
            block: bid(2),
            at: 4,
        },
        InkAnchor::Margin {
            block: bid(4),
            at: 0,
        },
    ];
    let inbox = inbox_with_ink(
        &[
            (P, "milk", Some(100)),
            (P, "talk ideas", Some(200)),
            (BULLET, "start with the demo", Some(200)),
            (CHECK, "call the bank", Some(300)),
        ],
        &anchors,
    );
    let mut stored_inbox: Vec<Sent> = vec![Sent::Batch(
        inbox
            .iter()
            .map(|(block, _)| Change::Block(block.clone()))
            .chain(inbox.strokes().cloned().map(Change::Stroke))
            .collect(),
    )];
    let mut stored_pages: Vec<Sent> = vec![Sent::Batch(
        notes()
            .iter()
            .map(|(block, _)| Change::Block(block.clone()))
            .collect(),
    )];
    let mut lib = lib(Some(inbox));
    lib.attach_document(notes(), t(0));

    lib.capture("one\ntwo", CaptureFrom::Draft, t(1000));
    lib.move_capture(bid(2), pages(), t(2000)).unwrap();
    lib.capture_to_task(bid(4), t(3000)).unwrap();
    let last = *ids(&lib, INBOX).last().unwrap();
    lib.move_capture(last, pages(), t(4000)).unwrap();
    lib.delete_capture(bid(1), t(5000));
    lib.undo(INBOX, t(6000));
    lib.undo(INBOX, t(7000));
    at_the_end(&mut lib, pages(), "!", 8000);
    lib.undo(pages(), t(9000));

    let batches = std::mem::take(&mut lib.sink.0);
    for sent in batches {
        if let Sent::Batch(changes) = sent {
            stored_inbox.push(Sent::Batch(changes.clone()));
            stored_pages.push(Sent::Batch(changes));
        }
    }
    for (space, stored) in [(INBOX, &stored_inbox), (pages(), &stored_pages)] {
        let document = lib.document(space).unwrap();
        assert_eq!(
            replayed(stored, space),
            (
                document.iter().map(|(block, _)| block.clone()).collect(),
                document.strokes().cloned().collect()
            ),
            "the store holds {} as memory does",
            space_name(space)
        );
    }
    assert_eq!(
        (shown(&lib, INBOX), shown(&lib, pages()), ink(&lib, INBOX)),
        (
            strs(&["p \"milk\" @100", "p \"one\" @1000", "p \"two\" @1000"]),
            strs(&[
                "p \"notes so far\" @-",
                "p \"talk ideas\" @200",
                "bullet \"start with the demo\" @200",
                "p \"one\" @1000",
                "p \"two\" @1000"
            ]),
            strs(&["1 text #0+4", "2 margin #0+4"])
        ),
        "after the verbs and three undos: the delete, the second move out of the Inbox, \
         and an edit in the target, where both arrivals stay"
    );
}
