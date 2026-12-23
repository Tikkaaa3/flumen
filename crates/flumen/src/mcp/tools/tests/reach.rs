//! What AI apps reach beside notes: a task's reminder, deleting a task and
//! bringing it back, the notes linked to it, a card's colour, the board's columns and labels, a
//! note's star and a page's cover picture, and the Focus timer's settings.

use flumen_model::{Reminder, TaskId};
use serde_json::{Value, json};

use super::Bench;

fn task(bench: &mut Bench, id: &Value) -> flumen_model::Task {
    let id = TaskId::parse_str(id.as_str().unwrap()).unwrap();
    bench.host.library().task(id).unwrap().clone()
}

#[test]
fn a_task_takes_a_reminder_on_its_due_day_before_it_or_at_a_moment() {
    let mut bench = Bench::new();
    let made = bench.ok(
        "create_task",
        json!({ "title": "Renew my passport", "due": "2026-12-01", "reminder": "09:00" }),
    );
    assert_eq!(made["reminder"], "09:00");
    assert_eq!(
        task(&mut bench, &made["id"]).reminder(),
        Reminder::on_due(0, 9, 0)
    );
    let changed = bench.ok(
        "update_task",
        json!({ "task": "Renew my passport", "reminder": "1 day before 18:30" }),
    );
    assert_eq!(changed["reminder"], "1 day before 18:30");
    let changed = bench.ok(
        "update_task",
        json!({ "task": "Renew my passport", "reminder": "2 days after 7:05" }),
    );
    assert_eq!(changed["reminder"], "2 days after 07:05");
    let changed = bench.ok(
        "update_task",
        json!({"task":"Renew my passport","reminder":{"offset_days":-2,"time":"10:15"}}),
    );
    assert_eq!(changed["reminder"], "2 days before 10:15");

    // One moment, in local time, reads back as it was written.
    let changed = bench.ok(
        "update_task",
        json!({ "task": "Renew my passport", "reminder": "2026-12-20 09:00" }),
    );
    assert_eq!(changed["reminder"], "2026-12-20 09:00");
    assert!(matches!(
        task(&mut bench, &made["id"]).reminder(),
        Some(Reminder::At(_))
    ));
    let listed = bench.ok("tasks", json!({}));
    assert_eq!(listed["tasks"][0]["reminder"], "2026-12-20 09:00");
    // null clears it.
    let cleared = bench.ok(
        "update_task",
        json!({ "task": "Renew my passport", "reminder": null }),
    );
    assert!(cleared.get("reminder").is_none(), "{cleared}");
    assert_eq!(task(&mut bench, &made["id"]).reminder(), None);

    let extra = bench.ok(
        "create_task",
        json!({"title":"Kahve","due":"2026-12-01","reminder":{"offset_days":1,"time":"10:00"}}),
    );
    assert_eq!(extra["reminder"], "1 day after 10:00");
    // A time on the due day needs a due day; a moment needs no due day.
    bench.ok("create_task", json!({ "title": "Call Sam" }));
    let err = bench.err(
        "update_task",
        json!({ "task": "Call Sam", "reminder": "09:00" }),
    );
    assert!(
        err.starts_with(
            "reminder: \"09:00\" is a time on the due day, and the task has no due date"
        ),
        "{err}"
    );
    let err = bench.err(
        "create_task",
        json!({ "title": "Undated", "reminder": "1 day before 09:00" }),
    );
    assert!(err.contains("has no due date"), "{err}");
    // The due day the same call gives counts.
    let both = bench.ok(
        "update_task",
        json!({ "task": "Call Sam", "due": "2026-11-30", "reminder": "08:15" }),
    );
    assert_eq!(both["reminder"], "08:15");
    let moment = bench.ok(
        "create_task",
        json!({ "title": "Check the oven", "reminder": "2026-11-27 18:00" }),
    );
    assert_eq!(moment["reminder"], "2026-11-27 18:00");
    for (raw, says) in [
        ("soon", "isn't one; write \"09:00\""),
        ("25:00", "isn't one"),
        ("1 week before 09:00", "isn't one"),
        ("2026-11-20 09:00", "has passed"),
        ("400 days before 09:00", "at most 365 days"),
    ] {
        let err = bench.err(
            "update_task",
            json!({ "task": "Call Sam", "reminder": raw }),
        );
        assert!(
            err.starts_with("reminder: ") && err.contains(says),
            "{raw}: {err}"
        );
    }
}

#[test]
fn a_deleted_task_leaves_every_view_and_its_id_brings_it_back() {
    let mut bench = Bench::new();
    let made = bench.ok(
        "create_task",
        json!({ "title": "Old errand", "due": "2026-11-27" }),
    );
    let id = made["id"].as_str().unwrap().to_owned();
    let err = bench.err(
        "update_task",
        json!({ "task": "Old errand", "delete": true, "done": true }),
    );
    assert_eq!(err, "delete: give it with task alone; nothing was changed");
    let gone = bench.ok(
        "update_task",
        json!({ "task": "Old errand", "delete": true }),
    );
    assert_eq!(gone["deleted"], json!({ "id": id, "title": "Old errand" }));
    assert_eq!(
        gone["undo"],
        format!("flumen update_task task=\"{id}\" delete=false")
    );
    let listed = bench.ok("tasks", json!({}));
    assert_eq!(listed["tasks"], json!([]));
    assert!(
        bench
            .err("update_task", json!({ "task": "Old errand", "done": true }))
            .starts_with("task: no task has the id or title")
    );
    // By its title a deleted task isn't found; by its id it comes back.
    let err = bench.err(
        "update_task",
        json!({ "task": "Old errand", "delete": false }),
    );
    assert!(
        err.contains("give the id the reply to delete gave"),
        "{err}"
    );
    let back = bench.ok("update_task", json!({ "task": id, "delete": false }));
    assert_eq!(back["restored"]["title"], "Old errand");
    assert_eq!(back["restored"]["due"], "2026-11-27");
    assert_eq!(bench.ok("tasks", json!({}))["tasks"][0]["id"], id.as_str());
    let err = bench.err("update_task", json!({ "task": id, "delete": false }));
    assert!(err.contains("isn't deleted"), "{err}");
    // Over MCP the way back is a tool call.
    bench.client["via"] = json!("mcp");
    let gone = bench.ok("update_task", json!({ "task": id, "delete": true }));
    assert_eq!(
        gone["undo"],
        format!("update_task {{\"task\":\"{id}\",\"delete\":false}}")
    );
}

#[test]
fn a_card_takes_a_colour_and_the_board_tool_makes_and_renames_columns_and_labels() {
    let mut bench = Bench::new();
    let card = bench.ok(
        "create_task",
        json!({ "title": "Ship 2.0", "cover": "teal" }),
    );
    assert_eq!(
        (card["column"].clone(), card["cover"].clone()),
        (json!("To do"), json!("teal"))
    );
    let changed = bench.ok(
        "update_task",
        json!({ "task": "Ship 2.0", "cover": "Pink" }),
    );
    assert_eq!(changed["cover"], "pink");
    let cleared = bench.ok("update_task", json!({ "task": "Ship 2.0", "cover": null }));
    assert!(cleared.get("cover").is_none(), "{cleared}");
    let err = bench.err(
        "update_task",
        json!({ "task": "Ship 2.0", "cover": "mauve" }),
    );
    assert!(
        err.starts_with("cover: \"mauve\" isn't one of the board's colours; use red"),
        "{err}"
    );
    bench.ok("create_task", json!({ "title": "On the list" }));
    let err = bench.err(
        "update_task",
        json!({ "task": "On the list", "cover": "red" }),
    );
    assert!(err.starts_with("cover: this task is on the list"), "{err}");

    // Columns: a new one joins the board's; one there already is kept.
    let board = bench.ok("board", json!({ "column": ["Waiting", "doing"] }));
    assert_eq!(board["made"], json!(["column \"Waiting\""]));
    // The command sends a list as one text with commas.
    let board = bench.ok("board", json!({ "column": "Later, Doing" }));
    assert_eq!(board["made"], json!(["column \"Later\""]));
    let columns = board["columns"].as_array().unwrap();
    assert!(
        columns.contains(&json!("Waiting")) && columns.contains(&json!("Doing")),
        "{board}"
    );
    let renamed = bench.ok("board", json!({ "column": "waiting", "rename": "Blocked" }));
    assert_eq!(
        renamed["changed"],
        json!(["column \"waiting\" is \"Blocked\""])
    );
    assert!(
        bench.ok("tasks", json!({ "view": "board" }))["columns"]
            .as_array()
            .unwrap()
            .iter()
            .any(|column| column["name"] == "Blocked")
    );
    let err = bench.err("board", json!({ "column": "Blocked", "rename": "Doing" }));
    assert_eq!(
        err,
        "rename: the board has a column \"Doing\" already; nothing was changed"
    );
    let err = bench.err("board", json!({ "column": "Nope", "rename": "Yes" }));
    assert!(
        err.starts_with("column: no column \"Nope\"; the board's columns are"),
        "{err}"
    );

    // Labels: made with a colour, coloured again, renamed; tasks lists them.
    let made = bench.ok("board", json!({ "label": "Urgent", "color": "red" }));
    assert_eq!(
        made["labels"],
        json!([{ "name": "Urgent", "color": "red" }])
    );
    bench.ok("board", json!({ "label": "urgent", "color": "orange" }));
    let renamed = bench.ok("board", json!({ "label": "Urgent", "rename": "Soon" }));
    assert_eq!(
        renamed["labels"],
        json!([{ "name": "Soon", "color": "orange" }])
    );
    assert_eq!(
        bench.ok("tasks", json!({ "view": "board" }))["labels"],
        json!([{ "name": "Soon", "color": "orange" }])
    );
    let same = bench.ok("board", json!({ "label": "soon" }));
    assert_eq!(same["unchanged"], "the board has them already");
    for (args, says) in [
        (json!({}), "nothing to do: give column or label"),
        (
            json!({ "column": "A", "color": "red" }),
            "color: only a label has one",
        ),
        (
            json!({ "column": ["A", "B"], "rename": "C" }),
            "rename: name one column or one label",
        ),
        (
            json!({ "label": "Soon", "color": "mauve" }),
            "color: \"mauve\" isn't one of the board's colours",
        ),
        (json!({ "label": " " }), "\" \": a name is empty"),
    ] {
        let err = bench.err("board", args.clone());
        assert!(err.starts_with(says), "{args}: {err}");
    }
    // The board is a task tool: with tasks off it is neither listed nor run.
    bench.settings.allow_tasks = false;
    assert!(
        bench
            .err("board", json!({ "label": "X" }))
            .contains("tasks are off")
    );
}

#[test]
#[cfg_attr(
    target_os = "macos",
    ignore = "AI apps can't reach Flumen on a Mac yet"
)]
fn organize_stars_notes_and_gives_a_page_a_cover_picture() {
    let mut bench = Bench::new();
    let out = bench.ok("organize", json!({ "notes": ["Loose note"], "star": true }));
    assert_eq!(out["notes"][0]["starred"], true);
    assert!(
        bench
            .host
            .library()
            .space(bench.world.loose)
            .unwrap()
            .is_favorite()
    );
    bench.ok(
        "organize",
        json!({ "notes": ["Loose note"], "star": false }),
    );
    assert!(
        !bench
            .host
            .library()
            .space(bench.world.loose)
            .unwrap()
            .is_favorite()
    );

    let file = bench.host.dir.0.join("cover.png");
    image::RgbaImage::from_pixel(80, 40, image::Rgba([20, 120, 200, 255]))
        .save(&file)
        .unwrap();
    let path = file.to_str().unwrap().to_owned();
    let out = bench.ok(
        "organize",
        json!({ "notes": ["Loose note"], "cover": path }),
    );
    assert_eq!(out["notes"][0]["cover"], true);
    let cover = bench
        .host
        .library()
        .space(bench.world.loose)
        .unwrap()
        .cover()
        .unwrap();
    assert!(bench.host.images.read(cover.image).is_ok());
    // A cover that is there is the person's: nothing brings it back once
    // replaced or removed, so an app changes neither, and the call names
    // where the person changes it.
    let other = bench.host.dir.0.join("other.png");
    image::RgbaImage::from_pixel(60, 30, image::Rgba([200, 20, 20, 255]))
        .save(&other)
        .unwrap();
    for given in [json!(other.to_str().unwrap()), Value::Null] {
        let err = bench.err(
            "organize",
            json!({ "notes": ["Loose note"], "cover": given, "star": true }),
        );
        assert_eq!(
            err,
            "cover: \"Loose note\" already has a cover picture, which an AI app can't replace or remove, since nothing would bring it back; the user changes it in Flumen (right-click the note, Change cover or Remove cover); nothing was changed"
        );
        let lib = bench.host.library();
        let note = lib.space(bench.world.loose).unwrap();
        assert_eq!(note.cover(), Some(cover));
        assert!(!note.is_favorite(), "nothing was changed");
    }
    // Removing a cover from a page with none is nothing to do, and fine.
    bench.ok(
        "organize",
        json!({ "notes": ["Diary/Tagged day"], "cover": null }),
    );

    // The limits on pictures hold, and only a page takes one.
    for (raw, says) in [
        ("cover.png", "the path is relative"),
        ("https://example.com/a.png", "is a web address"),
        (
            r"\\host\share\a.png",
            "network and device paths aren't allowed",
        ),
    ] {
        let err = bench.err(
            "organize",
            json!({ "notes": ["Diary/Tagged day"], "cover": raw }),
        );
        assert!(
            err.starts_with("cover: ") && err.contains(says),
            "{raw}: {err}"
        );
        assert!(err.ends_with("nothing was changed"), "{err}");
    }
    let missing = bench.host.dir.0.join("missing.png");
    let err = bench.err(
        "organize",
        json!({ "notes": ["Diary/Tagged day"], "cover": missing.to_str().unwrap() }),
    );
    assert!(
        err.contains("no PNG, JPEG, GIF, WebP, or BMP image"),
        "{err}"
    );
    bench.ok(
        "create_canvas",
        json!({ "title": "Flow", "folder": "Projects/Flumen", "canvas": { "nodes": [{ "id": "a", "text": "A" }] } }),
    );
    let err = bench.err(
        "organize",
        json!({ "notes": ["Projects/Flumen/Flow"], "cover": path }),
    );
    assert!(
        err.contains("isn't a page, and only a page takes a cover picture"),
        "{err}"
    );
}

/// A task tracking `note`'s first checklist line, as the app's mirror
/// makes one.
fn line_task(bench: &mut Bench, note: flumen_model::SpaceId) -> TaskId {
    let now = bench.host.now;
    let lib = bench.host.library();
    let block = lib
        .document(note)
        .unwrap()
        .iter()
        .find(|(block, _)| matches!(block.kind(), flumen_model::BlockKind::Check { .. }))
        .map(|(block, _)| block.id())
        .unwrap();
    let task = lib.promote_line(note, block, now).unwrap();
    assert!(lib.task(task).unwrap().joined_line().is_some());
    task
}

#[test]
fn deleting_a_task_that_is_a_line_of_a_note_needs_that_note_and_edit_access() {
    let mut bench = Bench::new();
    let roadmap = bench.world.roadmap;
    let task = line_task(&mut bench, roadmap);
    let id = task.to_string();
    // With Shared notes on Read, the note's line is not the app's to change.
    bench.settings.notes_access = crate::mcp::NotesAccess::ReadOnly;
    for args in [
        json!({ "task": id, "delete": true }),
        json!({ "task": "M1 Notes", "delete": true }),
    ] {
        let err = bench.err("update_task", args);
        assert_eq!(
            err,
            "task: it is a checklist line in a note this connection can't edit; delete it in Flumen"
        );
        assert!(bench.host.library().task(task).unwrap().is_live());
    }
    // A task joined to a private note reads as no task, as it does to
    // every other tool.
    bench.settings.notes_access = crate::mcp::NotesAccess::ReadWrite;
    let hidden = bench.page(
        "Hidden list",
        "- [ ] Hidden things",
        Some(bench.world.vault),
        false,
        &[],
    );
    let private = line_task(&mut bench, hidden).to_string();
    let err = bench.err("update_task", json!({ "task": private, "delete": true }));
    // An id no task has, of the same form.
    let last = if private.ends_with('0') { "1" } else { "0" };
    let unknown = format!("{}{last}", &private[..private.len() - 1]);
    let other = bench.err("update_task", json!({ "task": unknown, "delete": true }));
    assert_eq!(err.replace(&private, "?"), other.replace(&unknown, "?"));
    // With edit access to a note it sees, it goes, and comes back.
    let out = bench.ok("update_task", json!({ "task": id, "delete": true }));
    assert_eq!(out["deleted"]["title"], "M1 Notes");
    // Bringing it back joins the line again: the same rule.
    bench.settings.notes_access = crate::mcp::NotesAccess::ReadOnly;
    let err = bench.err("update_task", json!({ "task": id, "delete": false }));
    assert!(err.ends_with("bring it back in Flumen"), "{err}");
    bench.settings.notes_access = crate::mcp::NotesAccess::ReadWrite;
    bench.ok("update_task", json!({ "task": id, "delete": false }));
    assert!(
        bench
            .host
            .library()
            .task(task)
            .unwrap()
            .joined_line()
            .is_some()
    );
    bench.assert_nothing_private();
}

#[test]
fn the_timer_reads_its_settings_and_changes_the_lengths_only() {
    let mut bench = Bench::new();
    let read = bench.ok("timer", json!({}));
    assert_eq!(
        read["settings"],
        json!({ "focus": 25, "short_break": 5, "long_break": 15, "long_break_every": 4, "countdown": 10, "sound": true, "notification": false })
    );
    let changed = bench.ok(
        "timer",
        json!({ "settings": { "focus": 50, "short_break": 10, "long_break_every": 3 } }),
    );
    assert_eq!(changed["settings"]["focus"], 50);
    assert_eq!(changed["settings"]["short_break"], 10);
    assert_eq!(changed["settings"]["long_break"], 15);
    assert_eq!(changed["settings"]["long_break_every"], 3);
    let prefs = *bench.host.library().prefs();
    assert_eq!(
        (prefs.focus_min(), prefs.long_every(), prefs.sound()),
        (50, 3, true)
    );
    // The sound and the notification are the user's; a length is checked.
    let err = bench.err("timer", json!({ "settings": { "sound": false } }));
    assert!(
        err.starts_with("settings.sound: the sound and the notification are the user's"),
        "{err}"
    );
    let err = bench.err("timer", json!({ "settings": { "focus": 0 } }));
    assert_eq!(
        err,
        "settings.focus: 0 is outside 1 to 180 minutes; nothing was changed"
    );
    let err = bench.err("timer", json!({ "settings": { "long_break_every": 20 } }));
    assert!(err.contains("outside 2 to 12 intervals"), "{err}");
    assert_eq!(bench.host.library().prefs().focus_min(), 50);
    // Settings and a start in one call: the new length runs.
    let started = bench.ok(
        "timer",
        json!({ "settings": { "focus": 30 }, "action": "start", "mode": "pomodoro" }),
    );
    assert_eq!(started["state"], "running");
    assert_eq!(started["remaining_seconds"], 30 * 60);
}

#[test]
fn a_timer_call_that_fails_changes_no_setting() {
    let mut bench = Bench::new();
    for args in [
        json!({ "settings": { "focus": 50 }, "action": "start", "task": "No such task" }),
        json!({ "settings": { "focus": 50 }, "minutes": 5, "mode": "pomodoro" }),
    ] {
        bench.err("timer", args);
        assert_eq!(bench.host.library().prefs().focus_min(), 25);
    }
    bench.ok("timer", json!({ "action": "start" }));
    bench.err(
        "timer",
        json!({ "settings": { "focus": 50 }, "minutes": 5 }),
    );
    assert_eq!(bench.host.library().prefs().focus_min(), 25);
    assert_eq!(bench.ok("timer", json!({}))["settings"]["focus"], 25);
}

/// How many tasks, open, done, or on the board, the library holds.
fn task_count(bench: &mut Bench) -> usize {
    let lib = bench.host.library();
    let cards: usize = lib
        .board_columns()
        .iter()
        .map(|column| lib.column_cards(column.id()).len())
        .sum();
    lib.tasks_open().len() + lib.tasks_done().len() + cards
}

fn linked(bench: &mut Bench, id: &Value) -> Vec<flumen_model::SpaceId> {
    let id = TaskId::parse_str(id.as_str().unwrap()).unwrap();
    bench.host.library().task_spaces(id)
}

const ROADMAP: &str = "Projects/Flumen/Roadmap";
const SYNC: &str = "Projects/Flumen/Plans/Sync plan";

#[test]
fn a_new_task_takes_links_to_notes_and_stays_on_the_list() {
    let mut bench = Bench::new();
    let comma = bench.page("Milk, eggs", "Two.", None, true, &[]);
    let (roadmap, sync_plan, loose) = (
        bench.world.roadmap,
        bench.world.sync_plan,
        bench.world.loose,
    );
    let runs = bench.host.observer.runs;
    // By path, id, and title, one of them twice.
    let made = bench.ok(
        "create_task",
        json!({
            "title": "Post the video",
            "due": "2026-11-26",
            "notes": [ROADMAP, sync_plan.to_string(), "loose note", "Milk, eggs", roadmap.to_string()],
        }),
    );
    assert_eq!(
        bench.host.observer.runs,
        runs + 1,
        "the app's windows hear of the whole call once"
    );
    assert_eq!(
        made["notes"],
        json!([ROADMAP, SYNC, "Loose note", "Milk, eggs"])
    );
    assert_eq!(
        linked(&mut bench, &made["id"]),
        [roadmap, sync_plan, loose, comma]
    );
    // A list task still, so it is on Today.
    assert!(made.get("column").is_none(), "{made}");
    assert!(task(&mut bench, &made["id"]).card().is_none());
    let today = bench.ok("tasks", json!({ "view": "today", "detail": "full" }));
    assert_eq!(today["tasks"][0]["id"], made["id"]);
    assert_eq!(today["tasks"][0]["notes"], made["notes"]);
    assert!(today.get("board").is_none(), "{today}");
    bench.host.reopen();
    assert_eq!(linked(&mut bench, &made["id"]).len(), 4, "saved");
    // A card takes them too, and a task without any says nothing of them.
    let card = bench.ok(
        "create_task",
        json!({ "title": "Card", "labels": ["work"], "notes": ["Loose note"] }),
    );
    assert_eq!(
        (card["column"].clone(), card["notes"].clone()),
        (json!("To do"), json!(["Loose note"]))
    );
    let plain = bench.ok("create_task", json!({ "title": "Plain", "notes": [] }));
    assert!(plain.get("notes").is_none(), "{plain}");
}

#[test]
fn a_task_gains_and_loses_a_link_and_keeps_its_others() {
    let mut bench = Bench::new();
    let (roadmap, sync_plan, loose, hidden) = (
        bench.world.roadmap,
        bench.world.sync_plan,
        bench.world.loose,
        bench.world.hidden_plan,
    );
    let made = bench.ok(
        "create_task",
        json!({ "title": "Post the video", "notes": [ROADMAP] }),
    );
    let id = made["id"].clone();
    // A link the user made to a note the app can't see.
    let task_id = TaskId::parse_str(id.as_str().unwrap()).unwrap();
    bench.host.library().link_task(task_id, hidden);
    let runs = bench.host.observer.runs;
    let changed = bench.ok(
        "update_task",
        json!({ "task": "Post the video", "add_notes": [SYNC, "Loose note", ROADMAP] }),
    );
    assert_eq!(bench.host.observer.runs, runs + 1);
    assert_eq!(changed["notes"], json!([ROADMAP, SYNC, "Loose note"]));
    assert_eq!(
        linked(&mut bench, &id),
        [roadmap, hidden, sync_plan, loose],
        "a link that is there is no error"
    );
    assert!(task(&mut bench, &id).card().is_none(), "still on the list");
    // Both in one call, with another change; one not linked is no error.
    bench.ok(
        "update_task",
        json!({ "task": "Post the video", "remove_notes": ["Loose note"] }),
    );
    let changed = bench.ok(
        "update_task",
        json!({
            "task": "Post the video",
            "due": "2026-12-01",
            "add_notes": ["Diary/Tagged day"],
            "remove_notes": [roadmap.to_string(), "Loose note"],
        }),
    );
    assert_eq!(changed["notes"], json!([SYNC, "Diary/Tagged day"]));
    assert_eq!(changed["due"], "2026-12-01");
    let day = bench.world.tagged_day;
    assert_eq!(linked(&mut bench, &id), [hidden, sync_plan, day]);
    // One note in both, however it is named, changes nothing.
    let err = bench.err(
        "update_task",
        json!({
            "task": "Post the video",
            "title": "Renamed",
            "add_notes": [ROADMAP],
            "remove_notes": [roadmap.to_string()],
        }),
    );
    assert_eq!(
        err,
        format!(
            "remove_notes: \"{ROADMAP}\" is in add_notes too; give it in one; nothing was changed"
        )
    );
    assert_eq!(task(&mut bench, &id).title(), "Post the video");
    // The last one the app sees gone, the reply says none is linked.
    let none = bench.ok(
        "update_task",
        json!({ "task": "Post the video", "remove_notes": [SYNC, "Diary/Tagged day"] }),
    );
    assert_eq!(none["notes"], json!([]));
    assert_eq!(linked(&mut bench, &id), [hidden], "the user's own link");
    let err = bench.err(
        "update_task",
        json!({ "task": "Post the video", "add_notes": [] }),
    );
    assert!(err.starts_with("nothing to change"), "{err}");
    bench.assert_nothing_private();
}

#[test]
fn a_note_that_isnt_found_or_seen_is_not_linked_and_nothing_is_saved() {
    let mut bench = Bench::new();
    let made = bench.ok(
        "create_task",
        json!({ "title": "Post the video", "notes": ["Loose note"] }),
    );
    let id = made["id"].clone();
    let before = format!("{:?}", task(&mut bench, &id));
    let (now, hidden) = (bench.host.now, bench.world.hidden_plan);
    let count = task_count(&mut bench);
    let mut calls = vec![];
    for named in [
        "Vault/Inner/Hidden plan".to_owned(),
        "Hidden plan".to_owned(),
        hidden.to_string(),
    ] {
        calls.push((
            "create_task",
            json!({ "title": "New", "column": "Doing", "notes": [ROADMAP, named] }),
        ));
        for key in ["add_notes", "remove_notes"] {
            let mut args =
                json!({ "task": "Post the video", "title": "Renamed", "due": "2026-12-01" });
            args[key] = json!([ROADMAP, named]);
            calls.push(("update_task", args));
        }
    }
    let refused = |bench: &mut Bench| -> Vec<String> {
        calls
            .iter()
            .map(|(tool, args)| bench.err(tool, args.clone()))
            .collect()
    };
    let private = refused(&mut bench);
    assert!(
        private[0].starts_with("notes[1]: no visible note \"Vault/Inner/Hidden plan\"")
            && private[0].ends_with("nothing was changed"),
        "{}",
        private[0]
    );
    assert!(private[1].starts_with("add_notes[1]: "), "{}", private[1]);
    assert!(
        private[2].starts_with("remove_notes[1]: "),
        "{}",
        private[2]
    );
    assert_eq!(task_count(&mut bench), count);
    assert_eq!(format!("{:?}", task(&mut bench, &id)), before);
    let loose = bench.world.loose;
    assert_eq!(linked(&mut bench, &id), [loose]);
    assert!(
        bench.host.library().board_columns().is_empty(),
        "no board was made for the card"
    );
    // The same calls when no such note is there are answered the same.
    bench.host.library().trash_space(hidden, now);
    assert_eq!(refused(&mut bench), private);
}

#[test]
fn linking_a_note_needs_read_access_to_notes() {
    let mut bench = Bench::new();
    let fields = |bench: &mut Bench, params: Value| -> Vec<String> {
        bench.request("tools/list", params)["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|tool| tool["name"] == "create_task" || tool["name"] == "update_task")
            .flat_map(|tool| {
                tool["inputSchema"]["properties"]
                    .as_object()
                    .unwrap()
                    .keys()
                    .filter(|key| key.contains("notes"))
                    .cloned()
                    .collect::<Vec<_>>()
            })
            .collect()
    };
    let all = ["notes", "add_notes", "remove_notes"];
    // The note doesn't change, so reading is enough.
    bench.settings.notes_access = crate::mcp::NotesAccess::ReadOnly;
    let versions = bench.world.loose;
    let versions = bench.versions(versions).len();
    let made = bench.ok(
        "create_task",
        json!({ "title": "Post the video", "notes": ["Loose note"] }),
    );
    assert_eq!(made["notes"], json!(["Loose note"]));
    let loose = bench.world.loose;
    assert_eq!(bench.versions(loose).len(), versions);
    for params in [json!({}), json!({ "detail": "full" })] {
        assert_eq!(fields(&mut bench, params), all);
    }
    // With notes off none can be named, there or not, and none is offered.
    bench.settings.notes_access = crate::mcp::NotesAccess::Off;
    let count = task_count(&mut bench);
    for named in ["Loose note", "No such note"] {
        for (tool, args) in [
            ("create_task", json!({ "title": "New", "notes": [named] })),
            (
                "update_task",
                json!({ "task": "Post the video", "remove_notes": [named] }),
            ),
        ] {
            let err = bench.err(tool, args);
            assert!(
                err.contains("notes: notes are off for AI apps")
                    && err.ends_with("nothing was changed"),
                "{err}"
            );
        }
    }
    assert_eq!(task_count(&mut bench), count);
    assert_eq!(linked(&mut bench, &made["id"]), [loose]);
    for params in [json!({}), json!({ "detail": "full" })] {
        assert!(fields(&mut bench, params).is_empty());
    }
}
