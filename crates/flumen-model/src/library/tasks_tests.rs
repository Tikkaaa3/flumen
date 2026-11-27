use std::collections::HashMap;

use super::fixture::*;
use super::history_tests::random_edit;
use super::*;
use crate::{
    BlockKind, Day, DeleteBy, Edit, InsertBy, Line, LinkFrom, MarkSet, Task, TaskId, TasksView,
    UNTITLED_TASK,
};

const TODO: BlockKind = BlockKind::Check { done: false };
const DONE: BlockKind = BlockKind::Check { done: true };

fn t(millis: i64) -> Timestamp {
    Timestamp::from_millis(millis)
}

fn today() -> Day {
    Day::from_civil(2026, 11, 9).unwrap()
}

fn titles(tasks: Vec<&Task>) -> Vec<&str> {
    tasks.into_iter().map(Task::title).collect()
}

fn task(lib: &Lib, id: TaskId) -> &Task {
    lib.task(id).unwrap()
}

/// The task's joined flag, title, and done time.
fn tracked(lib: &Lib, id: TaskId) -> (bool, &str, Option<Timestamp>) {
    let task = task(lib, id);
    (task.joined_line().is_some(), task.title(), task.done_at())
}

/// The batches' task records, as `(joined, title, done_at)`.
fn task_changes(batches: &[Vec<Change>]) -> Vec<(bool, String, Option<Timestamp>)> {
    batches
        .iter()
        .flatten()
        .filter_map(|change| match change {
            Change::Task(task) => Some((
                task.joined_line().is_some(),
                task.title().to_owned(),
                task.done_at(),
            )),
            _ => None,
        })
        .collect()
}

/// The library with `blocks`, its checklist line `n` promoted at `NOW`.
fn promoted(blocks: &[(BlockKind, &str)], n: u8) -> (Lib, TaskId) {
    let mut lib = lib_with(blocks);
    let task = lib.promote_line(space_id(), id(n), NOW).unwrap();
    recorded(&mut lib);
    (lib, task)
}

#[test]
fn a_typed_task_gets_a_clean_title_and_blank_text_is_refused() {
    let mut lib = lib_with(&[(P, "")]);

    let id = lib.add_task("  Write\nthe report ", None, t(5)).unwrap();

    let stored = Task::from_stored(
        id,
        "Write the report".into(),
        None,
        None,
        None,
        t(5),
        t(5),
        None,
    )
    .unwrap();
    assert_eq!(recorded(&mut lib), vec![vec![Change::Task(stored)]]);
    assert_eq!(lib.add_task(" \t\n", None, t(6)), None, "blank text");
    assert_eq!(recorded(&mut lib), Vec::<Vec<Change>>::new());
}

#[test]
fn today_upcoming_and_all_list_open_tasks_by_their_day() {
    let mut lib = lib_with(&[(P, "")]);
    let days = [
        ("no date", None),
        ("overdue", Some(-1)),
        ("today", Some(0)),
        ("in two days", Some(2)),
        ("tomorrow", Some(1)),
        ("done today", Some(0)),
    ];
    for (n, (title, due)) in days.into_iter().enumerate() {
        let due = due.map(|d| today().plus(d));
        lib.add_task(title, due, t(n as i64 + 1));
    }
    let done = lib.tasks_open()[5].id();
    lib.set_task_done(done, true, t(10)).unwrap();

    assert_eq!(titles(lib.tasks_today(today())), ["overdue", "today"]);
    assert_eq!(
        titles(lib.tasks_upcoming(today())),
        ["tomorrow", "in two days"]
    );
    assert_eq!(
        titles(lib.tasks_open()),
        ["no date", "overdue", "today", "in two days", "tomorrow"],
        "oldest first"
    );
    assert_eq!(titles(lib.tasks_done()), ["done today"]);
    assert_eq!(
        titles(lib.tasks_today(today().plus(2))),
        ["overdue", "today", "in two days", "tomorrow"],
        "two days on, everything dated is due"
    );
}

#[test]
fn done_tasks_list_newest_first_and_reopening_clears_the_time() {
    let mut lib = lib_with(&[(P, "")]);
    let first = lib.add_task("first", None, t(1)).unwrap();
    let second = lib.add_task("second", None, t(2)).unwrap();
    lib.set_task_done(first, true, t(100)).unwrap();
    lib.set_task_done(second, true, t(50)).unwrap();
    recorded(&mut lib);

    assert_eq!(titles(lib.tasks_done()), ["first", "second"]);
    lib.set_task_done(first, true, t(200)).unwrap();
    assert_eq!(
        recorded(&mut lib),
        Vec::<Vec<Change>>::new(),
        "checking a done task again saves nothing"
    );
    lib.set_task_done(first, false, t(300)).unwrap();
    assert_eq!(
        (task(&lib, first).done_at(), task(&lib, first).updated_at()),
        (None, t(300))
    );
    assert_eq!(titles(lib.tasks_done()), ["second"]);
}

#[test]
fn renaming_and_dating_a_task_and_deleting_it_from_every_view() {
    let mut lib = lib_with(&[(P, "")]);
    let id = lib.add_task("Draft", None, t(1)).unwrap();
    recorded(&mut lib);

    lib.rename_task(id, " Final\tdraft ", t(2)).unwrap();
    lib.rename_task(id, "  ", t(3)).unwrap();
    lib.set_due(id, Some(today()), t(4));
    lib.set_due(id, Some(today()), t(5));

    assert_eq!(
        (task(&lib, id).title(), task(&lib, id).due()),
        ("Final draft", Some(today()))
    );
    assert_eq!(
        recorded(&mut lib).len(),
        2,
        "a blank rename and a repeat date save nothing"
    );

    lib.delete_task(id, t(6));
    assert_eq!(
        (lib.tasks_open().len(), lib.tasks_today(today()).len()),
        (0, 0),
        "a deleted task leaves every view"
    );
    lib.rename_task(id, "Late", t(7)).unwrap();
    lib.delete_task(id, t(8));
    assert_eq!(
        task_changes(&recorded(&mut lib)),
        vec![(false, "Final draft".into(), None)],
        "only the delete saved"
    );

    lib.restore_task(id, t(9)).unwrap();
    assert_eq!(titles(lib.tasks_open()), ["Final draft"], "restored");
    assert_eq!(task(&lib, id).deleted_at(), None);
}

#[test]
fn promoting_a_checklist_line_tracks_it_with_a_link_and_no_undo_step() {
    let mut lib = lib_with(&[(P, "intro"), (TODO, "todo"), (DONE, "done line")]);

    let id = lib.promote_line(space_id(), id(2), t(7)).unwrap();

    let line = Line::new(space_id(), super::fixture::id(2), true);
    let batches = recorded(&mut lib);
    let link = lib.links.find(LinkFrom::Task(id), space_id()).unwrap();
    assert_eq!(
        batches,
        vec![vec![
            Change::Task(
                Task::from_stored(id, "todo".into(), None, None, Some(line), t(7), t(7), None)
                    .unwrap()
            ),
            Change::Link(crate::Link::from_stored(
                link,
                LinkFrom::Task(id),
                space_id()
            )),
        ]],
        "the task and its link in one batch"
    );
    assert_eq!(lib.task_spaces(id), vec![space_id()]);
    assert_eq!(lib.line_task(super::fixture::id(2)), Some(id));
    assert_eq!(
        lib.undo(space_id(), NOW),
        None,
        "the Space has no step to undo"
    );

    assert_eq!(
        lib.promote_line(space_id(), super::fixture::id(2), t(8)),
        Some(id),
        "promoting a tracked line again gives its task"
    );
    assert_eq!(
        lib.promote_line(space_id(), super::fixture::id(1), t(8)),
        None,
        "a paragraph"
    );
    assert_eq!(
        recorded(&mut lib),
        Vec::<Vec<Change>>::new(),
        "neither saves"
    );

    let done = lib
        .promote_line(space_id(), super::fixture::id(3), t(9))
        .unwrap();
    assert_eq!(
        tracked(&lib, done),
        (true, "done line", Some(t(9))),
        "a checked line is done from the promotion"
    );
}

#[test]
fn checking_the_line_in_the_space_checks_the_task_in_the_same_batch() {
    let (mut lib, task_id) = promoted(&[(TODO, "milk")], 1);

    apply_at(&mut lib, caret(at(1, 4)), Edit::ToggleDone { block: id(1) });

    let batches = recorded(&mut lib);
    assert_eq!(batches.len(), 1, "one batch");
    assert_eq!(
        batches[0]
            .iter()
            .map(|c| match c {
                Change::Block(_) => "block",
                Change::Task(_) => "task",
                Change::Space(_) => "space",
                _ => "other",
            })
            .collect::<Vec<_>>(),
        ["block", "task", "space"]
    );
    assert_eq!(tracked(&lib, task_id), (true, "milk", Some(NOW)));

    let later = t(9000);
    let range = range(&lib, at(1, 4), at(1, 4));
    lib.edit(
        space_id(),
        caret(at(1, 4)),
        Edit::Insert {
            range,
            text: "s".into(),
            marks: MarkSet::EMPTY,
            by: InsertBy::Typing,
        },
        later,
    );
    assert_eq!(
        tracked(&lib, task_id),
        (true, "milks", Some(NOW)),
        "editing a checked line keeps the time it was checked"
    );
    assert_eq!(task(&lib, task_id).updated_at(), later);
}

#[test]
fn checking_a_joined_task_on_the_tasks_page_is_a_step_in_its_space() {
    let (mut lib, task_id) = promoted(&[(P, "intro"), (TODO, "milk")], 2);

    lib.set_task_done(task_id, true, t(2000)).unwrap();

    assert_eq!(
        blocks(&lib)[1],
        (DONE, "milk".to_owned()),
        "the line is checked"
    );
    assert_eq!(tracked(&lib, task_id), (true, "milk", Some(t(2000))));
    assert_eq!(
        lib.undo(space_id(), t(3000)),
        Some(caret(at(2, 4))),
        "undo puts the caret at the end of the line"
    );
    assert_eq!(blocks(&lib)[1], (TODO, "milk".to_owned()));
    assert_eq!(
        tracked(&lib, task_id),
        (true, "milk", None),
        "undo reopens the task"
    );
    recorded(&mut lib);

    lib.set_task_done(task_id, false, t(4000)).unwrap();
    assert_eq!(
        recorded(&mut lib),
        Vec::<Vec<Change>>::new(),
        "already open"
    );
}

#[test]
fn renaming_a_joined_task_replaces_its_line_and_undoes_in_its_space() {
    let (mut lib, task_id) = promoted(&[(TODO, "milk")], 1);

    lib.rename_task(task_id, " oat\nmilk ", t(2000)).unwrap();

    assert_eq!(blocks(&lib), vec![(TODO, "oat milk".to_owned())]);
    assert_eq!(tracked(&lib, task_id), (true, "oat milk", None));
    lib.undo(space_id(), t(3000));
    assert_eq!(tracked(&lib, task_id), (true, "milk", None));
}

#[test]
fn a_line_verb_without_its_document_asks_for_it() {
    let line = Line::new(space_id(), id(1), true);
    let stored = Task::from_stored(
        TaskId::from_bytes(&[0x7a; 16]).unwrap(),
        "milk".into(),
        None,
        None,
        Some(line),
        t(1),
        t(1),
        None,
    )
    .unwrap();
    let task_id = stored.id();
    let mut lib = Library::open(
        Snapshot {
            spaces: vec![space_at(0)],
            tasks: vec![stored],
            ..Snapshot::default()
        },
        vec![],
        t(0),
    );

    assert_eq!(
        lib.set_task_done(task_id, true, t(5)),
        Err(NeedsDocument(space_id()))
    );
    assert_eq!(
        lib.rename_task(task_id, "oat milk", t(5)),
        Err(NeedsDocument(space_id()))
    );
    assert_eq!(
        recorded(&mut lib),
        Vec::<Vec<Change>>::new(),
        "nothing changed"
    );

    lib.attach_document(
        Document::pages(
            space_id(),
            vec![block(id(1), &[0x10], TODO, "milk", &[])],
            vec![],
        )
        .unwrap(),
        t(6),
    );
    assert_eq!(
        recorded(&mut lib),
        Vec::<Vec<Change>>::new(),
        "the line agrees"
    );
    assert_eq!(lib.set_task_done(task_id, true, t(7)), Ok(()));
    assert_eq!(tracked(&lib, task_id), (true, "milk", Some(t(7))));
}

/// How a line goes, and the edit that removes it.
type Removal = (&'static str, fn(&mut Lib));

#[test]
fn a_line_leaves_its_task_when_removed_turned_to_a_paragraph_or_backspaced_and_undo_rejoins() {
    let blocks = [(P, "intro"), (TODO, "milk"), (P, "after")];
    let removals: [Removal; 3] = [
        ("deleted", |lib| {
            delete(lib, at(1, 5), at(3, 0), DeleteBy::Selection);
        }),
        ("made a paragraph", |lib| {
            let range = range(lib, at(2, 0), at(2, 0));
            apply_at(lib, caret(at(2, 0)), Edit::SetKind { range, kind: P });
        }),
        ("backspaced at its start", |lib| {
            backspace_at_start(lib, 2);
        }),
    ];
    for (how, remove) in removals {
        let (mut lib, task_id) = promoted(&blocks, 2);

        remove(&mut lib);

        assert_eq!(
            task_changes(&recorded(&mut lib)),
            vec![(false, "milk".into(), None)],
            "{how}: the task keeps its text in the batch"
        );
        assert_eq!(task(&lib, task_id).line().map(|l| l.joined()), Some(false));
        assert_eq!(titles(lib.tasks_open()), ["milk"], "{how}: still a task");

        lib.undo(space_id(), t(5000));
        assert_eq!(
            tracked(&lib, task_id),
            (true, "milk", None),
            "{how}: undo joins it again"
        );
        lib.redo(space_id(), t(6000));
        assert_eq!(tracked(&lib, task_id), (false, "milk", None), "{how}: redo");
    }
}

#[test]
fn making_a_selection_a_checklist_keeps_a_done_line_and_its_task_done() {
    let (mut lib, task_id) = promoted(&[(DONE, "milk"), (P, "eggs")], 1);
    assert_eq!(tracked(&lib, task_id), (true, "milk", Some(NOW)));

    let range = range(&lib, at(1, 0), at(2, 4));
    apply_at(
        &mut lib,
        caret(at(1, 0)),
        Edit::SetKind { range, kind: TODO },
    );

    assert_eq!(
        blocks(&lib),
        vec![(DONE, "milk".into()), (TODO, "eggs".into())]
    );
    assert_eq!(
        tracked(&lib, task_id),
        (true, "milk", Some(NOW)),
        "the task stays done"
    );
    assert_eq!(task_changes(&recorded(&mut lib)), vec![]);
}

#[test]
fn an_empty_promoted_line_leaves_its_task_untitled() {
    let (mut lib, task_id) = promoted(&[(P, "intro"), (TODO, "")], 2);
    assert_eq!(tracked(&lib, task_id), (true, "", None));

    backspace_at_start(&mut lib, 2);

    assert_eq!(tracked(&lib, task_id), (false, "", None));
    assert_eq!(task(&lib, task_id).display_title(), UNTITLED_TASK);
    assert_eq!(
        task(&lib, task_id).line(),
        Some(Line::new(space_id(), id(2), false)),
        "it keeps its line, so the store takes the empty title"
    );
}

#[test]
fn a_deleted_task_rejoins_its_line_or_lets_a_new_owner_keep_it() {
    let (mut lib, first) = promoted(&[(TODO, "milk")], 1);

    lib.delete_task(first, t(2000));
    assert_eq!(lib.line_task(id(1)), None, "the line is free");
    lib.restore_task(first, t(3000)).unwrap();
    assert_eq!(
        tracked(&lib, first),
        (true, "milk", None),
        "restored and joined"
    );

    lib.delete_task(first, t(4000));
    apply_at(&mut lib, caret(at(1, 4)), Edit::ToggleDone { block: id(1) });
    assert_eq!(
        tracked(&lib, first),
        (false, "milk", None),
        "a deleted task doesn't follow its line"
    );
    let second = lib.promote_line(space_id(), id(1), t(5000)).unwrap();
    assert_ne!(second, first);
    recorded(&mut lib);

    lib.restore_task(first, t(6000)).unwrap();

    assert_eq!(
        (
            task(&lib, first).is_live(),
            task(&lib, first).line(),
            task(&lib, first).title()
        ),
        (true, None, "milk"),
        "the restored task drops the line another task owns"
    );
    assert_eq!(
        lib.task_spaces(first),
        vec![space_id()],
        "and keeps its link"
    );
    assert_eq!(lib.line_task(id(1)), Some(second), "one owner");
    assert_eq!(tracked(&lib, second), (true, "milk", Some(t(5000))));
}

#[test]
fn restoring_an_untitled_task_without_its_line_names_it() {
    let (mut lib, first) = promoted(&[(TODO, "")], 1);
    lib.delete_task(first, t(2000));
    lib.promote_line(space_id(), id(1), t(3000)).unwrap();

    lib.restore_task(first, t(4000)).unwrap();

    assert_eq!(
        (task(&lib, first).title(), task(&lib, first).line()),
        (UNTITLED_TASK, None)
    );
}

#[test]
fn restoring_a_task_whose_line_is_unloaded_asks_for_the_document() {
    let line = Line::new(space_id(), id(1), false);
    let stored = Task::from_stored(
        TaskId::from_bytes(&[0x7a; 16]).unwrap(),
        "milk".into(),
        None,
        None,
        Some(line),
        t(1),
        t(2),
        Some(t(2)),
    )
    .unwrap();
    let task_id = stored.id();
    let mut lib = Library::open(
        Snapshot {
            spaces: vec![space_at(0)],
            tasks: vec![stored],
            ..Snapshot::default()
        },
        vec![],
        t(0),
    );

    assert_eq!(
        lib.restore_task(task_id, t(3)),
        Err(NeedsDocument(space_id()))
    );
    assert!(!task(&lib, task_id).is_live(), "still deleted");
    lib.attach_document(
        Document::pages(
            space_id(),
            vec![block(id(1), &[0x10], DONE, "oat milk", &[])],
            vec![],
        )
        .unwrap(),
        t(4),
    );
    assert_eq!(lib.restore_task(task_id, t(5)), Ok(()));
    assert_eq!(
        tracked(&lib, task_id),
        (true, "oat milk", Some(t(5))),
        "rejoining a checked line takes its text and marks it done now"
    );
}

#[test]
fn attaching_a_document_repairs_lines_that_disagree_in_one_batch() {
    let stored = |n: u8, title: &str, block: u8, joined: bool| {
        Task::from_stored(
            TaskId::from_bytes(&[n; 16]).unwrap(),
            title.into(),
            None,
            None,
            Some(Line::new(space_id(), id(block), joined)),
            t(1),
            t(1),
            None,
        )
        .unwrap()
    };
    let mut lib = Library::open(
        Snapshot {
            spaces: vec![space_at(0)],
            tasks: vec![
                stored(0x71, "old text", 1, true),
                stored(0x72, "was a checklist", 2, true),
                stored(0x73, "gone", 9, true),
                stored(0x74, "came back", 3, false),
                stored(0x75, "agrees", 4, true),
            ],
            ..Snapshot::default()
        },
        vec![],
        t(0),
    );
    let document = Document::pages(
        space_id(),
        vec![
            block(id(1), &[0x10], DONE, "new text", &[]),
            block(id(2), &[0x20], P, "was a checklist", &[]),
            block(id(3), &[0x30], TODO, "came back", &[]),
            block(id(4), &[0x40], TODO, "agrees", &[]),
        ],
        vec![],
    )
    .unwrap();

    lib.attach_document(document, t(50));

    assert_eq!(
        task_changes(&recorded(&mut lib)),
        vec![
            (true, "new text".into(), Some(t(50))),
            (false, "was a checklist".into(), None),
            (false, "gone".into(), None),
            (true, "came back".into(), None),
        ],
        "four repairs in one batch, the agreeing line untouched"
    );
}

#[test]
fn a_trashed_spaces_joined_task_is_read_only() {
    let (mut lib, task_id) = promoted(&[(TODO, "milk")], 1);
    lib.trash_space(space_id(), t(2000));
    recorded(&mut lib);

    lib.set_task_done(task_id, true, t(3000)).unwrap();
    lib.rename_task(task_id, "oat milk", t(3000)).unwrap();

    assert_eq!(recorded(&mut lib), Vec::<Vec<Change>>::new());
    assert_eq!(tracked(&lib, task_id), (true, "milk", None), "still joined");
}

#[test]
fn a_task_links_each_space_once_and_unlinks() {
    let mut lib = lib_with(&[(P, "")]);
    let other = lib.create_space(Layout::Canvas, t(1));
    let id = lib.add_task("Plan", None, t(2)).unwrap();
    recorded(&mut lib);

    lib.link_task(id, space_id());
    lib.link_task(id, other);
    lib.link_task(id, space_id());
    lib.link_task(id, SpaceId::from_bytes(&[0x99; 16]).unwrap());

    assert_eq!(
        recorded(&mut lib).len(),
        2,
        "two links, no repeat, no missing Space"
    );
    assert_eq!(
        lib.task_spaces(id),
        vec![space_id(), other],
        "oldest link first"
    );
    assert_eq!(titles(lib.tasks_linking(other)), ["Plan"]);

    lib.unlink_task(id, space_id());
    let batches = recorded(&mut lib);
    assert!(
        matches!(batches.as_slice(), [batch] if matches!(batch.as_slice(), [Change::LinkRemoved { .. }])),
        "one removal: {batches:?}"
    );
    assert_eq!(lib.task_spaces(id), vec![other]);
    assert_eq!(lib.tasks_linking(space_id()), Vec::<&Task>::new());
    lib.delete_task(id, t(3));
    assert_eq!(
        lib.tasks_linking(other),
        Vec::<&Task>::new(),
        "a deleted task doesn't show in the Linked panel"
    );
}

#[test]
fn the_picker_finds_open_tasks_by_title_ignoring_case() {
    let mut lib = lib_with(&[(P, "")]);
    for (n, title) in ["Write report", "Read REPORTS", "Call"]
        .into_iter()
        .enumerate()
    {
        lib.add_task(title, None, t(n as i64)).unwrap();
    }
    let done = lib.add_task("report done", None, t(9)).unwrap();
    lib.set_task_done(done, true, t(10)).unwrap();

    assert_eq!(
        titles(lib.pick_tasks(" report")),
        ["Write report", "Read REPORTS"]
    );
    assert_eq!(
        lib.pick_tasks("").len(),
        3,
        "an empty query lists every open task"
    );
}

#[test]
fn the_tasks_view_is_remembered_and_kept_across_pages() {
    let mut lib = lib_with(&[(P, "")]);
    recorded(&mut lib);

    lib.set_tasks_view(TasksView::Upcoming);
    lib.navigate(Page::Focus);

    assert_eq!(
        recorded(&mut lib),
        vec![
            vec![Change::Ui(
                UiState::new(Page::Spaces, Some(space_id())).with_tasks_view(TasksView::Upcoming)
            )],
            vec![Change::Ui(
                UiState::new(Page::Focus, Some(space_id())).with_tasks_view(TasksView::Upcoming)
            )],
        ]
    );
    lib.set_tasks_view(TasksView::Upcoming);
    assert_eq!(
        recorded(&mut lib),
        Vec::<Vec<Change>>::new(),
        "the same view"
    );
}

/// Every task, by id, as the store holds it after the batches.
fn replay(rows: &mut HashMap<TaskId, Task>, batches: Vec<Vec<Change>>) {
    for change in batches.into_iter().flatten() {
        if let Change::Task(task) = change {
            rows.insert(task.id(), task);
        }
    }
}

/// The mirror's rule and one owner per line, for every live task.
fn mirror_holds(lib: &Lib) -> Result<(), String> {
    let mut owners: HashMap<BlockId, TaskId> = HashMap::new();
    for task in lib.tasks.all().filter(|t| t.is_live()) {
        let Some(line) = task.line() else { continue };
        if let Some(other) = owners.insert(line.block(), task.id()) {
            return Err(format!(
                "{:?} is owned by {other:?} and {:?}",
                line.block(),
                task.id()
            ));
        }
        if lib.line_task(line.block()) != Some(task.id()) {
            return Err(format!("the index misses {:?}", task.id()));
        }
        let checklist = doc(lib).block(line.block()).and_then(|b| match b.kind() {
            BlockKind::Check { done } => Some((b.text(), done)),
            _ => None,
        });
        let state = (line.joined(), task.title(), task.is_done());
        match checklist {
            Some((text, done)) if state != (true, text, done) => {
                return Err(format!("{state:?} doesn't mirror {text:?} done {done}"));
            }
            None if line.joined() => {
                return Err(format!("{:?} is joined to no checklist", task.id()));
            }
            _ => {}
        }
    }
    Ok(())
}

#[test]
fn the_mirror_holds_through_random_edits_undo_redo_and_task_verbs() {
    let mut rng = fastrand::Rng::with_seed(17);
    let mut lib = lib_with(&[
        (P, "Start here"),
        (TODO, "one"),
        (DONE, "two"),
        (TODO, ""),
        (BULLET, "item"),
        (TODO, "three"),
    ]);
    let mut now = 1000;
    for n in [2, 3, 4, 6] {
        now += 10;
        lib.promote_line(space_id(), id(n), t(now)).unwrap();
    }
    let mut rows = HashMap::new();
    replay(&mut rows, recorded(&mut lib));
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();

    for step in 0..800 {
        now += 2000;
        let joined_before: Vec<(TaskId, bool)> = lib
            .tasks
            .all()
            .map(|t| (t.id(), t.joined_line().is_some()))
            .collect();
        let mut live: Vec<&Task> = lib.tasks.all().filter(|t| t.is_live()).collect();
        live.sort_by_key(|t| t.created_at());
        let live: Vec<TaskId> = live.into_iter().map(Task::id).collect();
        let mut deleted: Vec<&Task> = lib.tasks.all().filter(|t| !t.is_live()).collect();
        deleted.sort_by_key(|t| t.created_at());
        let deleted: Vec<TaskId> = deleted.into_iter().map(Task::id).collect();
        let kind = match rng.u8(0..24) {
            0..=11 => {
                let (at, edit) = random_edit(&mut rng, doc(&lib));
                lib.edit(space_id(), at, edit, t(now));
                "edit"
            }
            12..=14 => {
                lib.undo(space_id(), t(now));
                "undo"
            }
            15..=16 => {
                lib.redo(space_id(), t(now));
                "redo"
            }
            17..=18 => {
                let checks: Vec<BlockId> = doc(&lib)
                    .iter()
                    .filter(|(b, _)| matches!(b.kind(), BlockKind::Check { .. }))
                    .map(|(b, _)| b.id())
                    .collect();
                if let Some(block) = rng.choice(checks) {
                    lib.promote_line(space_id(), block, t(now));
                }
                "promote"
            }
            19 if !live.is_empty() => {
                lib.delete_task(live[rng.usize(0..live.len())], t(now));
                "delete"
            }
            20 if !deleted.is_empty() => {
                let id = deleted[rng.usize(0..deleted.len())];
                assert_eq!(lib.restore_task(id, t(now)), Ok(()), "step {step}: restore");
                "restore"
            }
            21 | 22 if !live.is_empty() => {
                let id = live[rng.usize(0..live.len())];
                assert_eq!(
                    lib.set_task_done(id, rng.bool(), t(now)),
                    Ok(()),
                    "step {step}: check"
                );
                "check"
            }
            23 if !live.is_empty() => {
                let id = live[rng.usize(0..live.len())];
                let title = ["oat milk", "two", "  ", "renamed task"][rng.usize(0..4)];
                assert_eq!(
                    lib.rename_task(id, title, t(now)),
                    Ok(()),
                    "step {step}: rename"
                );
                "rename"
            }
            _ => "skip",
        };
        *counts.entry(kind.to_owned()).or_default() += 1;
        for (id, was) in joined_before {
            match (was, task(&lib, id).joined_line().is_some()) {
                (true, false) => *counts.entry(format!("{kind} left a line")).or_default() += 1,
                (false, true) => *counts.entry(format!("{kind} rejoined a line")).or_default() += 1,
                _ => {}
            }
        }
        replay(&mut rows, recorded(&mut lib));
        assert_eq!(mirror_holds(&lib), Ok(()), "step {step} ({kind})");
        let memory: HashMap<TaskId, Task> = lib.tasks.all().map(|t| (t.id(), t.clone())).collect();
        assert_eq!(
            rows, memory,
            "step {step} ({kind}): the stored tasks match memory"
        );
    }
    assert_eq!(
        counts,
        BTreeMap::from(
            [
                ("check", 61),
                ("delete", 37),
                ("delete left a line", 4),
                ("edit", 407),
                ("edit left a line", 18),
                ("edit rejoined a line", 4),
                ("promote", 68),
                ("redo", 65),
                ("rename", 25),
                ("restore", 26),
                ("restore rejoined a line", 2),
                ("skip", 15),
                ("undo", 96),
                ("undo left a line", 2),
                ("undo rejoined a line", 4),
            ]
            .map(|(kind, n)| (kind.to_owned(), n))
        ),
        "every verb ran, and lines left and rejoined their tasks"
    );
}
