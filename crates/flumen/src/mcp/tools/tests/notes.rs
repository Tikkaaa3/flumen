//! Pages through the tools: browse, search, read, create, edit, organize,
//! the Trash, and the versions every write keeps.

use flumen_model::{FolderId, Layout, Marks, SpaceId, VersionCard};
use serde_json::{Value, json};

use super::Bench;
use crate::mcp::tools::{Host, SavedFilter};

fn id_of(reply: &Value) -> SpaceId {
    SpaceId::parse_str(reply["id"].as_str().unwrap()).unwrap()
}

fn markdown(bench: &mut Bench, note: &str) -> String {
    bench.ok("read", json!({ "note": note }))["markdown"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[test]
fn browse_lists_folders_with_their_index_lines_and_the_trash_with_days_left() {
    let mut bench = Bench::new();
    bench.ok(
        "create_page",
        json!({ "title": "Index", "folder": "Projects/Flumen", "markdown": "# Flumen\n\nPlans, decisions, and diagrams for the Flumen app.\n\n- One plan per page." }),
    );
    bench.ok(
        "create_page",
        json!({ "title": "index", "folder": "Projects/Flumen/Plans", "markdown": "One page per plan." }),
    );
    bench.host.reopen();
    let top = bench.ok("browse", json!({ "folder": "/" }));
    assert_eq!(top["folder"], "");
    assert_eq!(top["index"], Value::Null);
    assert_eq!(
        top["folders"],
        json!([
            { "path": "Diary", "notes": ["Tagged day"] },
            { "path": "Projects", "notes": 0, "folders": 1 },
        ])
    );
    assert_eq!(top["notes"].as_array().unwrap().len(), 1);
    assert_eq!(top["notes"][0]["path"], "Loose note");
    assert_eq!(top["notes"][0]["kind"], "page");
    assert_eq!(top["notes"][0]["changed"], "2026-11-26T12:00Z");
    assert!(
        top.get("recent").is_none(),
        "only the starting call adds it"
    );

    let flumen = bench.ok("browse", json!({ "folder": "projects/flumen", "depth": 2 }));
    assert_eq!(flumen["folder"], "Projects/Flumen");
    assert_eq!(
        flumen["index"],
        "Plans, decisions, and diagrams for the Flumen app."
    );
    assert_eq!(
        flumen["folders"],
        json!([{ "path": "Projects/Flumen/Plans", "index": "One page per plan.", "notes": 2 }])
    );
    // Depth 2 lists the notes of the folders one level down too.
    let listed: Vec<&str> = flumen["notes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["path"].as_str().unwrap())
        .collect();
    assert_eq!(listed.len(), 4, "{listed:?}");
    assert!(listed.contains(&"Projects/Flumen/Plans/Sync plan"));
    let roadmap = flumen["notes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["path"] == "Projects/Flumen/Roadmap")
        .unwrap();
    assert_eq!(roadmap["tags"], json!(["plan"]));
    assert!(roadmap.get("id").is_none(), "paths name notes");
    let full = bench.ok(
        "browse",
        json!({ "folder": "Projects/Flumen", "detail": "full" }),
    );
    assert!(full["notes"][0]["created"].is_string());
    assert!(full["notes"][0]["id"].is_string());

    // With a project the starting call starts there.
    bench.work_in("Flumen");
    let start = bench.ok("browse", json!({}));
    assert_eq!(start["folder"], "Projects/Flumen");
    assert_eq!(start["recent"].as_array().unwrap().len(), 5);
    bench.work_in("Nowhere");

    // The Trash: whole days left, counted up.
    bench.ok(
        "trash",
        json!({ "notes": ["Loose note", "Diary/Tagged day"] }),
    );
    let trash = bench.ok("browse", json!({ "trash": true }));
    assert_eq!(trash["notes"].as_array().unwrap().len(), 2);
    assert_eq!(trash["notes"][0]["days_left"], 30);
    assert_eq!(trash["notes"][0]["trashed"], "2026-11-26T12:00Z");
    let day = 86_400_000;
    for (later, left) in [
        (1, 30),
        (day, 29),
        (day + 1, 29),
        (29 * day, 1),
        (30 * day - 1, 1),
        (30 * day, 0),
    ] {
        bench.host.now = flumen_model::Timestamp::from_millis(super::NOON + later);
        let trash = bench.ok("browse", json!({ "trash": true }));
        assert_eq!(trash["notes"][0]["days_left"], left, "{later} ms on");
    }
    bench.assert_nothing_private();
}

#[test]
fn search_gives_matching_lines_and_narrows_by_folder_tags_kind_and_filter() {
    let mut bench = Bench::new();
    bench.ok(
        "create_canvas",
        json!({ "detail": "full", "title": "Sync diagram", "folder": "Projects/Flumen", "canvas": { "nodes": [{ "id": "a", "text": "Upload the changes" }] } }),
    );
    bench.host.reopen();
    let found = bench.ok("search", json!({ "query": "upload conflicts" }));
    assert_eq!(found["total"], 1);
    assert_eq!(found["truncated"], false);
    let hit = &found["hits"][0];
    assert_eq!(hit["path"], "Projects/Flumen/Plans/Sync plan");
    assert!(hit.get("id").is_none(), "paths name notes");
    assert_eq!(hit["kind"], "page");
    // A list hit comes with the lines around it, and one line per word.
    assert_eq!(
        hit["lines"],
        json!([
            "- [x] Pick a sync format\n- [ ] Upload changes\n- [ ] Show conflicts",
            "- [ ] Upload changes\n- [ ] Show conflicts",
            "How are conflicts shown?",
        ])
    );
    assert!(hit.get("blocks").is_none());
    let full = bench.ok("search", json!({ "query": "upload", "detail": "full" }));
    assert_eq!(full["total"], 2);
    let page = full["hits"]
        .as_array()
        .unwrap()
        .iter()
        .find(|h| h["kind"] == "page")
        .unwrap();
    assert_eq!(page["blocks"][0]["kind"], "check");
    assert_eq!(page["blocks"][0]["done"], false);
    let canvas = full["hits"]
        .as_array()
        .unwrap()
        .iter()
        .find(|h| h["kind"] == "canvas")
        .unwrap();
    assert_eq!(canvas["lines"], json!(["Upload the changes"]));
    assert_eq!(canvas["blocks"][0]["node_name"], "Upload the changes");

    // Narrowed.
    let only = |bench: &mut Bench, args: Value| -> Vec<String> {
        bench.ok("search", args)["hits"]
            .as_array()
            .unwrap()
            .iter()
            .map(|h| h["path"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(
        only(&mut bench, json!({ "query": "upload", "kind": "canvas" })),
        ["Projects/Flumen/Sync diagram"]
    );
    assert_eq!(
        only(
            &mut bench,
            json!({ "query": "upload", "folder": "Projects/Flumen/Plans" })
        ),
        ["Projects/Flumen/Plans/Sync plan"]
    );
    assert_eq!(
        only(&mut bench, json!({ "query": "sync", "tags": ["#Plan"] })),
        ["Projects/Flumen/Roadmap"]
    );
    assert!(
        only(
            &mut bench,
            json!({ "query": "sync", "tags": ["nosuchtag"] })
        )
        .is_empty()
    );
    assert_eq!(
        only(&mut bench, json!({ "query": "upload", "limit": 1 })).len(),
        1
    );
    let cut = bench.ok("search", json!({ "query": "upload", "limit": 1 }));
    assert_eq!(
        (cut["total"].clone(), cut["truncated"].clone()),
        (json!(2), json!(true))
    );
    // A note found by its title alone has no lines.
    let by_title = bench.ok("search", json!({ "query": "roadmap" }));
    assert_eq!(by_title["hits"][0]["lines"], json!([]));
    // Nor one found by another of its names, which comes first.
    let roadmap = bench.host.lib(|lib| {
        let scope = flumen_model::AiScope::new("ai");
        lib.ai_resolve_note("Projects/Flumen/Roadmap", &scope)
            .unwrap()
    });
    bench
        .host
        .lib_mut(|lib| lib.add_space_name(roadmap, "Milestone chart"))
        .unwrap();
    assert_eq!(
        only(&mut bench, json!({ "query": "milestone chart" })),
        ["Projects/Flumen/Roadmap"]
    );
    assert!(
        only(
            &mut bench,
            json!({ "query": "milestone", "kind": "canvas" })
        )
        .is_empty()
    );
    // A note found by another name comes before those the index finds.
    bench
        .host
        .lib_mut(|lib| lib.add_space_name(roadmap, "Upload checklist"))
        .unwrap();
    let both = bench.ok("search", json!({ "query": "upload" }));
    assert_eq!(both["total"], 3, "{both}");
    assert_eq!(both["hits"][0]["path"], "Projects/Flumen/Roadmap");
    // A note the app may not see is never found by another of its names.
    let quiet = bench.page("Quiet note", "Nothing here.", None, false, &[]);
    bench
        .host
        .lib_mut(|lib| lib.add_space_name(quiet, "Zephyr orbit"))
        .unwrap();
    assert!(
        bench.host.lib(|lib| {
            let scope = flumen_model::AiScope::new("ai");
            !lib.ai_visible(quiet, &scope)
        }),
        "the note is private"
    );
    assert!(only(&mut bench, json!({ "query": "zephyr orbit" })).is_empty());
    // A saved filter narrows as its kind and tags do.
    let plan = bench
        .host
        .library()
        .tags()
        .find(|t| t.name().as_str() == "plan")
        .unwrap()
        .id();
    bench.host.filters = vec![SavedFilter {
        name: "Plans".into(),
        kind: Some(flumen_model::Layout::Pages),
        tags: vec![plan],
    }];
    assert_eq!(
        only(&mut bench, json!({ "query": "sync", "filter": "Plans" })),
        ["Projects/Flumen/Roadmap"]
    );
    let listed = bench.ok("browse", json!({ "filter": "Plans" }));
    assert_eq!(listed["notes"].as_array().unwrap().len(), 1);
    assert!(
        bench
            .err("search", json!({ "query": "  " }))
            .starts_with("query: ")
    );
    assert!(
        bench
            .err("search", json!({ "query": "x", "folder": "Nope" }))
            .starts_with("folder: no visible folder \"Nope\"")
    );

    // The Trash is searched by its notes' own words.
    bench.ok(
        "trash",
        json!({ "notes": ["Projects/Flumen/Plans/Sync plan"] }),
    );
    assert!(only(&mut bench, json!({ "query": "conflicts" })).is_empty());
    let trashed = bench.ok(
        "search",
        json!({ "query": "conflicts upload", "in_trash": true }),
    );
    assert_eq!(trashed["total"], 1);
    assert_eq!(
        trashed["hits"][0]["path"],
        "Projects/Flumen/Plans/Sync plan"
    );
    assert_eq!(trashed["hits"][0]["days_left"], 30);
    assert_eq!(trashed["hits"][0]["lines"].as_array().unwrap().len(), 3);
    bench.assert_nothing_private();
}

#[test]
fn a_divider_reads_as_three_dashes_and_markdown_makes_and_replaces_one() {
    let mut bench = Bench::new();
    let made = bench.ok(
        "create_page",
        json!({ "title": "Parts", "markdown": "Above\n\n---\n\nBelow" }),
    );
    let note = id_of(&made);
    assert_eq!(
        markdown(&mut bench, &note.to_string()).trim(),
        "Above\n\n---\n\nBelow"
    );
    let read = bench.ok("read", json!({ "note": note.to_string(), "blocks": true }));
    let blocks = read["blocks"].as_array().unwrap();
    let divider = blocks.iter().find(|b| b["kind"] == "divider").unwrap()["id"].clone();
    bench.ok(
        "edit_page",
        json!({ "note": note.to_string(), "ops": [
            { "op": "insert", "after": "Below", "markdown": "***" },
            { "op": "change", "block": divider, "markdown": "Middle" },
        ] }),
    );
    assert_eq!(
        markdown(&mut bench, &note.to_string()).trim(),
        "Above\n\nMiddle\n\nBelow\n\n---"
    );
    let read = bench.ok("read", json!({ "note": note.to_string(), "blocks": true }));
    let last = read["blocks"].as_array().unwrap().last().unwrap()["id"].clone();
    let refused = bench.err(
        "edit_page",
        json!({ "note": note.to_string(), "ops": [{ "op": "change", "block": last, "done": true }] }),
    );
    assert!(refused.contains("divider"), "{refused}");
}

#[test]
fn a_callout_reads_as_its_markdown_and_markdown_makes_and_changes_one() {
    let mut bench = Bench::new();
    let made = bench.ok(
        "create_page",
        json!({ "title": "Tips", "markdown": "> [!success]- Shipped\n> It went **well**.\n\nAfter" }),
    );
    let note = id_of(&made);
    assert_eq!(
        markdown(&mut bench, &note.to_string()).trim(),
        "> [!success]- Shipped\n> It went **well**.\n\nAfter"
    );
    let read = bench.ok("read", json!({ "note": note.to_string(), "blocks": true }));
    let blocks = read["blocks"].as_array().unwrap();
    let callout = blocks.iter().find(|b| b["kind"] == "callout").unwrap();
    assert_eq!(
        (&callout["callout"], &callout["folded"]),
        (&json!("success"), &json!(true))
    );
    bench.ok(
        "edit_page",
        json!({ "note": note.to_string(), "ops": [
            { "op": "change", "block": callout["id"].clone(), "markdown": "> [!warning] Mind\n> the gap" },
            { "op": "insert", "after": "After", "markdown": "> [!question] Why?\n> Because." },
        ] }),
    );
    assert_eq!(
        markdown(&mut bench, &note.to_string()).trim(),
        "> [!warning] Mind\n> the gap\n\nAfter\n\n> [!question] Why?\n> Because."
    );
}

#[test]
fn a_table_reads_as_gfm_and_markdown_makes_and_changes_one() {
    let mut bench = Bench::new();
    let md = "| Item | Qty |\n| :--- | ---: |\n| Tea \\| milk | **2** |\n| | 3 |";
    let made = bench.ok("create_page", json!({ "title": "Stock", "markdown": md }));
    assert!(
        made["converted"].as_array().is_none_or(Vec::is_empty),
        "{made}"
    );
    let note = id_of(&made);
    assert_eq!(markdown(&mut bench, &note.to_string()).trim(), md);
    let read = bench.ok("read", json!({ "note": note.to_string(), "blocks": true }));
    let blocks = read["blocks"].as_array().unwrap();
    let table = blocks.iter().find(|b| b["kind"] == "table").unwrap();
    bench.ok(
        "edit_page",
        json!({ "note": note.to_string(), "ops": [
            { "op": "change", "block": table["id"].clone(), "markdown": "| a | b |\n|---|---|\n| 1 | 2 |" },
        ] }),
    );
    assert_eq!(
        markdown(&mut bench, &note.to_string()).trim(),
        "| a | b |\n| --- | --- |\n| 1 | 2 |"
    );
    let found = bench.ok("search", json!({ "query": "1" }));
    assert!(found.to_string().contains("| a | b / 1 | 2"), "{found}");
}

#[test]
fn a_page_round_trips_what_m25_to_m30g_added() {
    let mut bench = Bench::new();
    let text = "# Rust notes\n\n- Errors\n  - Use `anyhow` in apps\n    - And ==context== on every error\n- ~~Panics~~ are for bugs\n\n1. First\n   1. Nested number\n\n> Make illegal states unrepresentable.\n\nSee [the book](https://doc.rust-lang.org/book/) and [[Sync plan]], not [[Hidden idea]].\n\n- [ ] Read chapter 4\n  - [x] Ownership\n\n?? What does the ? operator do?\nIt returns the error early.\n\n?? A Result is either {{c1::Ok}} or {{c2::Err}}.";
    let made = bench.ok(
        "create_page",
        json!({ "title": "Rust notes", "folder": "Topics/Rust", "markdown": text, "tags": ["Rust", "#study"], "detail": "full" }),
    );
    assert_eq!(made["path"], "Topics/Rust/Rust notes");
    assert_eq!(
        made["tags_normalized"],
        json!([{ "from": "#study", "to": "study" }])
    );
    assert_eq!(made["headings"][0]["text"], "Rust notes");
    assert!(made["first_block"].is_string() && made["last_block"].is_string());
    assert!(made.get("converted").is_none(), "{made}");
    let note = id_of(&made);
    // A folder an agent makes is shared, and the note carries the tag,
    // which alone shares it.
    {
        let lib = bench.host.library();
        let folder = lib.space_folder(note).unwrap();
        assert!(lib.folder_shared(folder));
        assert!(lib.is_ai_note(note, "ai"));
    }
    bench.host.reopen();
    let read = bench.ok(
        "read",
        json!({ "note": "topics/rust/rust notes", "blocks": true }),
    );
    let md = read["markdown"].as_str().unwrap();
    for kept in [
        "- Errors\n  - Use `anyhow` in apps\n    - And ==context== on every error",
        "- ~~Panics~~ are for bugs",
        "1. First\n   1. Nested number",
        "> Make illegal states unrepresentable.",
        "[the book](https://doc.rust-lang.org/book/)",
        "[[Sync plan]]",
        "\\[\\[Hidden idea\\]\\]",
        "- [ ] Read chapter 4\n  - [x] Ownership",
        "?? What does the ? operator do?\nIt returns the error early.",
        "?? A Result is either {{c1::Ok}} or {{c2::Err}}.",
    ] {
        assert!(md.contains(kept), "{kept:?} is missing from:\n{md}");
    }
    // The link to a visible note is a link; the one to a private note
    // stayed the text the agent typed.
    assert_eq!(
        read["links"],
        json!([{ "path": "Projects/Flumen/Plans/Sync plan", "id": bench.world.sync_plan.to_string() }])
    );
    assert_eq!(read["linked_from"], json!([]));
    assert_eq!(read["index"], Value::Null);
    assert_eq!(read["cards"], json!({ "count": 2, "due": 0, "new": 3 }));
    let blocks = read["blocks"].as_array().unwrap();
    let deep = blocks
        .iter()
        .find(|b| b["preview"] == "And context on every error")
        .unwrap();
    assert_eq!(
        (deep["kind"].clone(), deep["depth"].clone()),
        (json!("bulleted"), json!(2))
    );
    let quote = blocks.iter().find(|b| b["kind"] == "quote").unwrap();
    assert_eq!(quote["preview"], "Make illegal states unrepresentable.");
    let cloze = blocks.iter().find(|b| b["card"] == "cloze").unwrap();
    assert_eq!(
        cloze["study"],
        json!([{ "status": "new", "cloze": 1 }, { "status": "new", "cloze": 2 }])
    );
    let qa = blocks.iter().find(|b| b["card"] == "qa").unwrap();
    assert_eq!(qa["study"], json!([{ "status": "new" }]));
    let plan = bench.ok("read", json!({ "note": bench.world.sync_plan.to_string() }));
    assert_eq!(plan["linked_from"][0]["path"], "Topics/Rust/Rust notes");
    assert!(
        plan["linked_from"][0]["line"]
            .as_str()
            .unwrap()
            .starts_with("See the book")
    );

    // Each cloze has its own schedule, and a card its colour.
    let cloze_id = flumen_model::BlockId::parse_str(cloze["id"].as_str().unwrap()).unwrap();
    let today = flumen_model::Day::from_days((super::NOON / 86_400_000) as i32);
    bench
        .host
        .library()
        .grade_card(
            flumen_model::CardRef {
                space: note,
                block: cloze_id,
                cloze: 2,
            },
            flumen_model::Grade::Good,
            flumen_model::Sight::First,
            today,
        )
        .unwrap();
    bench.ok(
        "edit_page",
        json!({ "note": "Topics/Rust/Rust notes", "ops": [
            { "op": "change", "find": "A Result is either", "color": "teal" },
            { "op": "cards", "cards": [{ "question": "Who owns a value?", "answer": "One binding.", "color": "pink" }, { "cloze": "A {{c1::borrow}} never outlives its owner." }] },
        ] }),
    );
    let read = bench.ok(
        "read",
        json!({ "note": "Topics/Rust/Rust notes", "blocks": true }),
    );
    let blocks = read["blocks"].as_array().unwrap();
    let cloze = blocks
        .iter()
        .find(|b| b["id"] == cloze_id.to_string())
        .unwrap();
    assert_eq!(cloze["color"], "teal");
    assert_eq!(cloze["study"][0], json!({ "status": "new", "cloze": 1 }));
    assert_eq!(cloze["study"][1]["cloze"], 2);
    assert_eq!(cloze["study"][1]["status"], "later");
    assert!(cloze["study"][1]["due"].as_str().unwrap() > "2026-11-26");
    let pink = blocks.iter().find(|b| b["color"] == "pink").unwrap();
    assert_eq!(pink["preview"], "Who owns a value? / One binding.");
    assert_eq!(read["cards"]["count"], 4);
    let err = bench.err(
        "edit_page",
        json!({ "note": "Topics/Rust/Rust notes", "ops": [{ "op": "change", "find": "Nested number", "color": "teal" }] }),
    );
    assert!(err.contains("is not a card"), "{err}");

    // The cloze check holds for `??` cards in Markdown, on create and edit.
    let err = bench.err(
        "create_page",
        json!({ "title": "Bad", "markdown": "?? Gas is {{c1:CO2}}" }),
    );
    assert_eq!(
        err,
        "markdown: card 1 (\"Gas is {{c1:CO2}}\"): \"{{c1:CO2}}\" has one colon after the number; write {{c1::answer}} with two"
    );
    let err = bench.err(
        "edit_page",
        json!({ "note": "Topics/Rust/Rust notes", "ops": [{ "op": "append", "markdown": "?? The capital is {{c1::Paris" }] }),
    );
    assert!(err.starts_with("ops[0].markdown: card 1"), "{err}");
    let err = bench.err(
        "edit_page",
        json!({ "note": "Topics/Rust/Rust notes", "ops": [{ "op": "cards", "cards": [{ "question": "Q?" }, { "cloze": "{{c0::x}}" }] }] }),
    );
    assert!(
        err.starts_with(
            "ops[0].cards: 2 of 2 cards can't be added, so none were: cards[0]: the answer is empty"
        ),
        "{err}"
    );
    assert_eq!(
        bench.ok("read", json!({ "note": "Topics/Rust/Rust notes" }))["cards"]["count"],
        4
    );
    bench.said = bench.said.replace("Hidden idea", "");
    bench.assert_nothing_private();
}

#[test]
fn edit_page_changes_a_page_by_text_all_or_none() {
    let mut bench = Bench::new();
    let note = "Projects/Flumen/Plans/Sync plan";
    bench.host.reopen();
    let done = bench.ok(
        "edit_page",
        json!({ "note": note, "detail": "full", "ops": [
            { "op": "replace", "find": "two PCs", "with": "every PC" },
            { "op": "change", "find": "- [ ] Upload changes", "done": true },
            { "op": "insert", "after": "Upload changes", "markdown": "- [ ] Retry failed uploads" },
            { "op": "append", "under": "Steps", "markdown": "- [ ] Write tests" },
            { "op": "prepend", "under": "## Steps", "markdown": "Do these in order." },
            { "op": "insert", "after": "Goal", "section": true, "markdown": "## Scope\n\nNotes only." },
            { "op": "remove", "find": "How are conflicts shown?" },
            { "op": "append", "markdown": "The end." },
            { "op": "prepend", "markdown": "Draft." },
        ] }),
    );
    assert_eq!(done["path"], note);
    assert_eq!(done["id"], bench.world.sync_plan.to_string());
    assert_eq!(
        (done["added"].clone(), done["changed"].clone()),
        (json!(7), json!(2))
    );
    assert_eq!(
        (done["removed"].clone(), done["replaced"].clone()),
        (json!(1), json!(1))
    );
    assert_eq!(done["added_first"]["preview"], "Draft.");
    assert_eq!(
        markdown(&mut bench, note).trim(),
        "Draft.\n\n## Goal\n\nKeep notes the same on every PC.\n\n## Scope\n\nNotes only.\n\n## Steps\n\nDo these in order.\n\n- [x] Pick a sync format\n- [x] Upload changes\n- [ ] Retry failed uploads\n- [ ] Show conflicts\n- [ ] Write tests\n\n## Open questions\n\nThe end."
    );
    // A block by its id, a kind, a code block's language, and one undo.
    let read = bench.ok("read", json!({ "note": note, "blocks": true }));
    let end = read["blocks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["preview"] == "The end.")
        .unwrap()["id"]
        .clone();
    bench.ok(
        "edit_page",
        json!({ "note": note, "ops": [
            { "op": "change", "block": end, "kind": "code", "lang": "rust", "markdown": "fn main() {}" },
            { "op": "change", "find": "Draft.", "kind": "quote" },
        ] }),
    );
    let md = markdown(&mut bench, note);
    assert!(md.contains("```rust\nfn main() {}\n```"), "{md}");
    assert!(md.contains("> Draft."), "{md}");
    let now = bench.host.now;
    bench.host.library().undo(bench.world.sync_plan, now);
    let md = markdown(&mut bench, note);
    assert!(
        md.trim_end().ends_with("The end.") && md.starts_with("Draft."),
        "one call, one undo: {md}"
    );

    // Errors name the op and the field, say how many blocks matched, and
    // leave the page as it was.
    let before = markdown(&mut bench, note);
    let cases = [
        (
            json!([{ "op": "append", "markdown": "kept out" }, { "op": "change", "find": "Nope", "done": true }]),
            "ops[1].find: no block holds the text \"Nope\", as the page was before this call",
        ),
        (
            json!([{ "op": "remove", "find": "Draft." }, { "op": "remove", "find": "pload" }]),
            "ops[1].find: \"pload\" is in 2 blocks: \"Upload changes\" (block ",
        ),
        (
            json!([{ "op": "append", "under": "Risks", "markdown": "x" }]),
            "ops[0].under: no heading \"Risks\"; this page's headings are \"Goal\", \"Scope\", \"Steps\", \"Open questions\"",
        ),
        (
            json!([{ "op": "replace", "find": "uploads", "with": "x" }, { "op": "replace", "find": "o", "with": "x" }]),
            "ops[1]: text \"o\" is in this note ",
        ),
        (
            json!([{ "op": "change", "find": "Draft.", "done": true }]),
            "ops[0]: block ",
        ),
        // A line break in replace would become a space, so it is refused.
        (
            json!([{ "op": "replace", "find": "Draft.", "with": "Draft.\n\n- Step" }]),
            "ops[0].with: it holds a line break, and replace changes words within one block; to change a block's lines, use change with markdown, or insert with markdown",
        ),
        (
            json!([{ "op": "replace", "find": "Draft.\nNotes", "with": "x" }]),
            "ops[0].find: it holds a line break",
        ),
        (
            json!([{ "op": "insert", "markdown": "x" }]),
            "ops[0]: insert needs after or before",
        ),
        (
            json!([{ "op": "insert", "after": "Draft.", "section": true, "markdown": "x" }]),
            "ops[0].section: it needs a heading, and this block is a paragraph",
        ),
        (
            json!([{ "op": "change", "find": "Draft.", "with": "x" }]),
            "ops[0].with: change doesn't take it; it takes find, block, markdown, kind, done, lang, color",
        ),
        (
            json!([{ "op": "change", "find": "Draft." }]),
            "ops[0]: change needs markdown, kind, done, lang, or color",
        ),
        (
            json!([{ "op": "change", "find": "Draft.", "markdown": "one\n\ntwo" }]),
            "ops[0]: change takes one block's Markdown, and this makes 2",
        ),
        (
            json!([{ "op": "change", "block": "nope", "done": true }]),
            "ops[0].block: no block \"nope\" is in this note; read it with blocks: true",
        ),
        (
            json!([{ "op": "alt", "find": "Draft.", "alt": "x" }]),
            "ops[0].find: no image's alt text holds \"Draft.\"; give block",
        ),
    ];
    for (ops, starts) in cases {
        let err = bench.err("edit_page", json!({ "note": note, "ops": ops }));
        assert!(err.starts_with(starts), "{err}\n  should start: {starts}");
        assert_eq!(markdown(&mut bench, note), before, "{err}");
    }
    // A note space says which tool changes it.
    let canvas = bench.ok(
        "create_canvas",
        json!({ "detail": "full", "title": "Board", "canvas": { "nodes": [{ "text": "a" }] } }),
    );
    let err = bench.err(
        "edit_page",
        json!({ "note": canvas["path"], "ops": [{ "op": "append", "markdown": "x" }] }),
    );
    assert!(
        err.starts_with("note: this note is a note space; edit_canvas changes it"),
        "{err}"
    );
    let err = bench.err(
        "edit_canvas",
        json!({ "detail": "full", "note": note, "add_nodes": [{ "text": "x" }] }),
    );
    assert_eq!(err, "note: this note is a page; edit_page changes it");
    bench.assert_nothing_private();
}

#[test]
fn text_copied_from_read_finds_its_block_with_its_markdown_escapes() {
    let mut bench = Bench::new();
    let made = bench.ok(
        "create_page",
        json!({ "title": "Angle", "folder": "Projects/Flumen", "markdown": "- Projects: Projects/<repo folder name>, e.g. Projects/Orbit.\n\n2 * 3 [draft] my_var" }),
    );
    let note = made["path"].clone();
    let md = markdown(&mut bench, note.as_str().unwrap());
    assert!(
        md.contains(r"Projects/\<repo folder name\>"),
        "read escapes it: {md}"
    );
    // change and replace take the text as read shows it.
    bench.ok(
        "edit_page",
        json!({ "note": note, "ops": [
            { "op": "change", "find": r"Projects: Projects/\<repo folder name\>", "markdown": "- Projects: Projects/<repo>, e.g. Projects/Orbit." },
            { "op": "replace", "find": r"2 \* 3 \[draft\]", "with": "6 [done]" },
        ] }),
    );
    let md = markdown(&mut bench, note.as_str().unwrap());
    assert!(md.contains(r"Projects/\<repo\>, e.g."), "{md}");
    assert!(md.contains(r"6 \[done\] my\_var"), "{md}");
    // A miss says each form it looked for.
    let err = bench.err(
        "edit_page",
        json!({ "note": note, "ops": [{ "op": "replace", "find": r"\<gone\>", "with": "x" }] }),
    );
    assert!(
        err.starts_with(r#"ops[0]: text "\\<gone\\>" isn't in this note (nor "<gone>", without its backslashes)"#),
        "{err}"
    );
}

#[test]
fn the_tool_list_with_detail_full_gives_each_items_fields() {
    let mut bench = Bench::new();
    let field = |reply: &Value| {
        reply["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "edit_canvas")
            .unwrap()["inputSchema"]["properties"]["add_nodes"]["items"]["properties"]["text"]
            .clone()
    };
    let full = bench.request("tools/list", json!({ "detail": "full" }));
    assert_eq!(field(&full)["description"], "Markdown");
    let listed = bench.request("tools/list", json!({}));
    assert!(field(&listed).is_null(), "the MCP list stays short");
}

#[test]
fn reading_a_skill_resource_says_it_is_one_and_how_to_read_it() {
    let mut bench = Bench::new();
    bench.client = json!({ "app": "claude-desktop", "via": "mcp" });
    let err = bench.err("read", json!({ "note": "skill://flumen/SKILL.md" }));
    assert!(
        err.starts_with(r#"note: "skill://flumen/SKILL.md" is an MCP resource, not a note; read it with your app's MCP resource reader"#),
        "{err}"
    );
    bench.client = json!({ "app": "claude", "via": "command" });
    let err = bench.err(
        "read",
        json!({ "note": "skill://flumen/rulebooks/tidy.md" }),
    );
    assert!(
        err.contains("is an MCP resource, not a note") && err.contains("flumen help"),
        "{err}"
    );
    // Any other missing note is still just missing.
    let gone = bench.ok("read", json!({ "note": "Projects/Flumen/Gone" }));
    assert_eq!(gone["exists"], json!(false), "{gone}");
}

#[test]
fn every_write_keeps_the_note_before_it_and_names_the_app_and_model_after() {
    let mut bench = Bench::new();
    bench.ok("context", json!({ "model": "Claude Opus 5.5" }));
    let made = bench.ok(
        "create_page",
        json!({ "title": "Log", "folder": "Projects/Flumen", "markdown": "first" }),
    );
    let note = id_of(&made);
    let kept = bench.versions(note);
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].ai_app.as_deref(), Some("Claude Code"));
    assert_eq!(kept[0].ai_model.as_deref(), Some("Claude Opus 5.5"));

    // The user's own edit, then each kind of write by the app: the version
    // before the app's holds the user's edit and no app, and the newest one
    // is the app's.
    let card = |text: &str| (text.to_owned(), Marks::plain(text.len() as u32));
    let mut mine = 0;
    let mut writes: Vec<(&str, Value)> = vec![
        (
            "edit_page",
            json!({ "note": "Projects/Flumen/Log", "ops": [{ "op": "append", "markdown": "by the app" }] }),
        ),
        (
            "edit_page",
            json!({ "note": "Projects/Flumen/Log", "ops": [{ "op": "cards", "cards": [{ "question": "Q?", "answer": "A" }] }] }),
        ),
        (
            "organize",
            json!({ "notes": ["Projects/Flumen/Log"], "add_tags": ["log"] }),
        ),
        (
            "organize",
            json!({ "notes": ["Projects/Flumen/Log"], "rename": "Journal" }),
        ),
        (
            "organize",
            json!({ "notes": ["Projects/Flumen/Journal"], "move_to": "Projects/Flumen/Plans" }),
        ),
        (
            "trash",
            json!({ "notes": ["Projects/Flumen/Plans/Journal"] }),
        ),
    ];
    writes.push(("restore", json!({ "notes": [note.to_string()] })));
    for (tool, args) in writes {
        mine += 1;
        let line = format!("mine {mine}");
        let now = bench.host.now;
        if tool != "restore" {
            bench
                .host
                .library()
                .import_cards(note, vec![card(&line)], now)
                .unwrap();
        }
        bench.ok(tool, args);
        let kept = bench.versions(note);
        // The newest version without an app is the user's, and holds the
        // user's newest line; no app's version is older than it and holds
        // that line too, which a write that skipped the first keep would.
        let yours = kept.iter().position(|v| v.ai_app.is_none()).unwrap();
        let lines = bench.version_lines(note, &kept[yours].clone());
        if tool != "restore" {
            assert!(lines.contains(&line), "{tool}: {lines:?}");
        }
        for by_app in &kept[..yours] {
            assert_eq!(by_app.ai_app.as_deref(), Some("Claude Code"), "{tool}");
            assert_eq!(
                by_app.ai_model.as_deref(),
                Some("Claude Opus 5.5"),
                "{tool}"
            );
        }
        if matches!(tool, "edit_page") {
            assert_eq!(yours, 1, "{tool}: one version by the app after the user's");
            let after = bench.version_lines(note, &kept[0].clone());
            assert!(after.len() > lines.len(), "{tool}: {after:?}");
        }
        for older in &kept[yours + 1..] {
            let lines = bench.version_lines(note, &older.clone());
            assert!(
                !lines.contains(&line),
                "{tool}: the user's edit in an older version"
            );
        }
    }
    // Another app, or the same one somewhere else, has no model until it
    // gives one.
    bench.client = json!({ "app": "codex", "via": "mcp" });
    let now = bench.host.now;
    bench
        .host
        .library()
        .import_cards(note, vec![card("mine again")], now)
        .unwrap();
    bench.ok(
        "edit_page",
        json!({ "note": note.to_string(), "ops": [{ "op": "append", "markdown": "by codex" }] }),
    );
    let kept = bench.versions(note);
    assert_eq!(kept[0].ai_app.as_deref(), Some("Codex"));
    assert_eq!(kept[0].ai_model, None);
    assert_eq!(kept[1].ai_app, None);
    // The next day, the model is forgotten.
    bench.client =
        json!({ "app": "claude", "via": "command", "cwd": "C:\\Users\\me\\Workspace\\Elsewhere" });
    assert_eq!(bench.ok("context", json!({}))["model"], "Claude Opus 5.5");
    bench.host.now = flumen_model::Timestamp::from_millis(super::NOON + 12 * 60 * 60 * 1000);
    assert!(bench.ok("context", json!({})).get("model").is_none());

    // A note space keeps them the same way.
    let canvas = bench.ok(
        "create_canvas",
        json!({ "detail": "full", "title": "Flow", "canvas": { "nodes": [{ "id": "a", "text": "A" }] } }),
    );
    let flow = id_of(&canvas);
    assert_eq!(bench.versions(flow).len(), 1);
    assert_eq!(
        bench.versions(flow)[0].ai_app.as_deref(),
        Some("Claude Code")
    );
    assert_eq!(bench.versions(flow)[0].ai_model, None);
}

/// The name, folder, and tag names `note` has now.
fn card_now(bench: &mut Bench, note: SpaceId) -> (Option<String>, Option<FolderId>, Vec<String>) {
    let lib = bench.host.library();
    let space = lib.space(note).unwrap();
    let mut tags: Vec<String> = space
        .tags()
        .iter()
        .filter_map(|tag| lib.tag(*tag))
        .map(|tag| tag.name().as_str().to_owned())
        .collect();
    tags.sort();
    (
        space.title().map(|t| t.as_str().to_owned()),
        space.folder(),
        tags,
    )
}

/// Restores the newest version of `note` that no app made, as History's
/// Restore does, and gives that version's card.
fn restore_yours(bench: &mut Bench, note: SpaceId) -> VersionCard {
    let kept = bench.versions(note);
    let yours = kept.iter().find(|v| v.ai_app.is_none()).unwrap().clone();
    let (doc, card) = super::block_on(bench.host.store().read_version_card(
        note,
        yours.id,
        Layout::Pages,
    ))
    .unwrap();
    let card = card.expect("a version holds the note's name, folder, and tags");
    let now = bench.host.now;
    let lib = bench.host.library();
    assert!(lib.restore_version(note, &doc, now));
    lib.restore_card(note, &card, "ai", now);
    card
}

#[test]
fn an_apps_rename_move_and_tag_change_each_show_in_history_and_restoring_undoes_them() {
    let mut bench = Bench::new();
    bench.ok("context", json!({ "model": "Claude Opus 5.5" }));
    // One note each, so no change folds into another's version.
    let flumen = Some(bench.world.flumen);
    let draft = bench.page("Draft", "A draft.", flumen, false, &[]);
    let (roadmap, sync, loose) = (
        bench.world.roadmap,
        bench.world.sync_plan,
        bench.world.loose,
    );
    let calls = [
        (
            draft,
            json!({ "notes": ["Projects/Flumen/Draft"], "rename": "Draft 2" }),
        ),
        (
            sync,
            json!({ "notes": ["Projects/Flumen/Plans/Sync plan"], "move_to": "Projects/Flumen" }),
        ),
        (
            loose,
            json!({ "notes": ["Loose note"], "add_tags": ["probe"] }),
        ),
        (
            roadmap,
            json!({ "notes": ["Projects/Flumen/Roadmap"], "remove_tags": ["plan"] }),
        ),
    ];
    for (note, args) in calls {
        let before = card_now(&mut bench, note);
        let versions_before = bench.versions(note).len();
        bench.ok("organize", args.clone());
        let after = card_now(&mut bench, note);
        assert_ne!(before, after, "{args}");

        // The change shows in history, by the app and model, holding it.
        let kept = bench.versions(note);
        assert!(kept.len() > versions_before, "{args}: no version kept");
        assert_eq!(kept[0].ai_app.as_deref(), Some("Claude Code"), "{args}");
        assert_eq!(
            kept[0].ai_model.as_deref(),
            Some("Claude Opus 5.5"),
            "{args}"
        );
        let (_, newest) = super::block_on(bench.host.store().read_version_card(
            note,
            kept[0].id,
            Layout::Pages,
        ))
        .unwrap();
        let newest = newest.unwrap();
        assert_eq!(newest.title, after.0, "{args}");
        assert_eq!(newest.folder, after.1, "{args}");
        let mut tags = newest.tags.clone();
        tags.sort();
        assert_eq!(tags, after.2, "{args}");
        assert!(
            super::block_on(bench.host.store().spaces_changed_by_ai())
                .unwrap()
                .contains(&note)
        );

        // Restoring the version before it undoes it.
        restore_yours(&mut bench, note);
        assert_eq!(card_now(&mut bench, note), before, "{args}: not undone");
    }
    bench.assert_nothing_private();
}

#[test]
fn restoring_a_version_never_shares_a_note_the_user_made_private_again() {
    let mut bench = Bench::new();
    let loose = bench.world.loose;
    let roadmap = bench.world.roadmap;
    // Versions from while each note was shared: Loose note by its #ai tag,
    // Roadmap by its shared folder.
    bench.ok(
        "organize",
        json!({ "notes": ["Loose note"], "rename": "Loose 2" }),
    );
    bench.ok(
        "organize",
        json!({ "notes": ["Projects/Flumen/Roadmap"], "rename": "Roadmap 2" }),
    );
    // Then the user makes both private: the tag off one, the other moved
    // to a folder that isn't shared.
    let now = bench.host.now;
    let lib = bench.host.library();
    let ai = lib.ai_tag_id("ai").unwrap();
    lib.untag_space(loose, ai).unwrap();
    let mine = lib.create_folder("Mine", None, now).unwrap();
    lib.set_space_folder(roadmap, Some(mine)).unwrap();
    let scope = flumen_model::AiScope::new("ai");
    assert!(!lib.ai_visible(loose, &scope) && !lib.ai_visible(roadmap, &scope));

    for note in [loose, roadmap] {
        let card = restore_yours(&mut bench, note);
        let lib = bench.host.library();
        assert!(
            !lib.ai_visible(note, &scope),
            "a restore shared {card:?} again"
        );
        // The rest of the card still comes back.
        let title = lib
            .space(note)
            .unwrap()
            .title()
            .map(|t| t.as_str().to_owned());
        assert_eq!(title, card.title);
    }
    assert_eq!(
        bench.host.library().space(roadmap).unwrap().folder(),
        Some(mine)
    );
}

#[test]
fn organize_moves_renames_and_tags_several_notes_and_the_trash_takes_them_back() {
    let mut bench = Bench::new();
    let sync = bench.world.sync_plan.to_string();
    // By path and by id, with a repeat, into a folder made on the way.
    let moved = bench.ok(
        "organize",
        json!({ "notes": ["Loose note", sync, "loose note"], "move_to": "Archive/2026", "add_tags": ["Old", "#done"] }),
    );
    assert_eq!(
        moved["notes"],
        json!([
            { "path": "Archive/2026/Loose note", "tags": ["Old", "done"] },
            { "path": "Archive/2026/Sync plan", "tags": ["Old", "done"] },
        ])
    );
    assert_eq!(
        moved["tags_normalized"],
        json!([{ "from": "#done", "to": "done" }])
    );
    let renamed = bench.ok(
        "organize",
        json!({ "notes": [sync], "rename": "Sync plan (old)", "remove_tags": ["old"] }),
    );
    assert_eq!(renamed["notes"][0]["path"], "Archive/2026/Sync plan (old)");
    assert_eq!(renamed["notes"][0]["tags"], json!(["done"]));
    // The tag that shares a note never comes off through a tool, in a
    // shared folder too, as the note would hide.
    let kept = bench.err(
        "organize",
        json!({ "notes": ["Archive/2026/Loose note"], "remove_tags": ["ai"] }),
    );
    assert!(kept.contains("#ai is what shares"), "{kept}");
    assert!(bench.host.library().is_ai_note(bench.world.loose, "ai"));
    bench.ok("read", json!({ "note": "Archive/2026/Loose note" }));
    // An agent's move to the top level keeps the tag.
    let top = bench.ok(
        "organize",
        json!({ "notes": ["Archive/2026/Loose note"], "move_to": "" }),
    );
    assert_eq!(top["notes"][0]["path"], "Loose note");
    assert!(bench.host.library().is_ai_note(bench.world.loose, "ai"));

    for (args, starts) in [
        (
            json!({ "notes": ["Loose note"] }),
            "nothing to do: give move_to, rename, add_tags, remove_tags, star, or cover",
        ),
        (
            json!({ "notes": ["Loose note", sync], "rename": "Same" }),
            "rename: it names one note, and notes holds 2",
        ),
        (
            json!({ "notes": ["Loose note"], "rename": "  " }),
            "rename: it is empty",
        ),
        (
            json!({ "notes": ["Loose note"], "remove_tags": ["nope"] }),
            "remove_tags: \"Loose note\" doesn't carry \"nope\"",
        ),
        (
            json!({ "notes": ["Loose note"], "add_tags": ["a"], "remove_tags": ["A"] }),
            "remove_tags: \"a\" is in add_tags too",
        ),
        (
            json!({ "notes": ["Loose note", "No such"], "add_tags": ["x"] }),
            "notes[1]: no visible note \"No such\"; browse the top level to find it; nothing was changed",
        ),
        (
            json!({ "notes": ["Loose note"], "add_tags": ["  "] }),
            "add_tags: \"  \" isn't a tag name",
        ),
        (
            json!({ "notes": ["Loose note"], "move_to": "a/b/c/d/e/f/g/h/i/j/k/l/m/n/o/p/q" }),
            "move_to: the path goes more than 16 folders deep",
        ),
    ] {
        let err = bench.err("organize", args);
        assert!(err.starts_with(starts), "{err}\n  should start: {starts}");
    }
    assert!(
        !bench
            .host
            .library()
            .tags()
            .any(|t| t.name().as_str() == "x")
    );

    // Two notes with one path: the error lists both ids.
    bench.ok(
        "create_page",
        json!({ "title": "Twin", "markdown": "one", "folder": "" }),
    );
    bench.page("twin", "two", None, true, &[]);
    let err = bench.err("read", json!({ "note": "Twin" }));
    assert!(
        err.starts_with("note: 2 notes have the path \"Twin\": "),
        "{err}"
    );
    assert!(err.ends_with("; name one by its id"), "{err}");

    // The Trash: all or none, by path or id, and back.
    let err = bench.err("trash", json!({ "notes": ["Loose note", "Gone"] }));
    assert!(err.ends_with("nothing was changed"), "{err}");
    assert!(
        bench
            .host
            .library()
            .space(bench.world.loose)
            .unwrap()
            .is_active()
    );
    let trashed = bench.ok("trash", json!({ "notes": ["Loose note", sync] }));
    assert_eq!(trashed["trashed"].as_array().unwrap().len(), 2);
    assert_eq!(trashed["trashed"][0]["days_left"], 30);
    let err = bench.err("read", json!({ "note": "Loose note" }));
    assert_eq!(
        err,
        "note: \"Loose note\" is in the Trash, with 30 days left; restore brings it back"
    );
    let err = bench.err("trash", json!({ "notes": [sync] }));
    assert!(err.contains("is in the Trash"), "{err}");
    let err = bench.err(
        "restore",
        json!({ "notes": ["Loose note", "Diary/Tagged day"] }),
    );
    assert!(
        err.starts_with(
            "notes[1]: \"Diary/Tagged day\" isn't in the Trash; it is an active note already"
        ),
        "{err}"
    );
    let back = bench.ok("restore", json!({ "notes": ["loose note", sync] }));
    assert_eq!(back["restored"][1]["path"], "Archive/2026/Sync plan (old)");
    bench.ok("read", json!({ "note": "Loose note" }));
    bench.assert_nothing_private();
}

#[test]
fn create_page_takes_a_file_a_quick_note_and_the_default_folder() {
    let mut bench = Bench::new();
    // Before setup, with no project and no folder, notes go to AI/.
    assert_eq!(bench.ok("context", json!({}))["save_to"], "AI");
    let made = bench.ok(
        "create_page",
        json!({ "markdown": "# First line\n\nMore." }),
    );
    assert_eq!(made["path"], "AI/First line");
    assert_eq!(made["blocks"], 2);
    assert!(made.get("headings").is_none(), "block ids only with detail");
    // A quick note: no title, the scratch tag, the top level.
    let quick = bench.ok(
        "create_page",
        json!({ "markdown": "milk, eggs", "tags": ["scratch"], "folder": "" }),
    );
    assert_eq!(quick["path"], "milk, eggs");
    {
        let lib = bench.host.library();
        let note = id_of(&quick);
        assert!(lib.is_ai_note(note, "ai"), "the top level isn't shared");
        let tags: Vec<&str> = lib
            .space(note)
            .unwrap()
            .tags()
            .iter()
            .filter_map(|t| lib.tag(*t))
            .map(|t| t.name().as_str())
            .collect();
        assert!(tags.contains(&"scratch"), "{tags:?}");
    }
    // From a file on this PC.
    let file = bench.host.dir.0.join("meeting notes.md");
    std::fs::write(&file, "## Decisions\n\n- Ship on Friday").unwrap();
    let made = bench.ok(
        "create_page",
        json!({ "title": "Meeting notes", "folder": "Projects/Flumen", "file": file.to_str().unwrap() }),
    );
    assert_eq!(made["path"], "Projects/Flumen/Meeting notes");
    assert!(markdown(&mut bench, "Projects/Flumen/Meeting notes").contains("- Ship on Friday"));
    let (settings, missing, picture) = match cfg!(target_os = "macos") {
        true => ("/etc/hosts", "/no/such/file.md", "/no/such/shot.png"),
        false => (
            r"C:\Windows\win.ini",
            r"C:\no\such\file.md",
            r"C:\no\such\shot.png",
        ),
    };
    let not_text = format!("file: {settings} isn't named as a text file");
    for (args, starts) in [
        (
            json!({ "file": "notes.md" }),
            "file: give the file's full path",
        ),
        (json!({ "file": settings }), not_text.as_str()),
        (
            json!({ "file": "\\\\server\\share\\a.md" }),
            "file: network and device paths aren't allowed",
        ),
        (
            json!({ "file": missing }),
            "file: no Markdown or text file of up to 2 MB that Flumen can read is at",
        ),
        (
            json!({ "file": file.to_str().unwrap(), "markdown": "x" }),
            "file: give markdown or file, not both",
        ),
        (json!({}), "markdown: give the page's text as markdown"),
        (
            json!({ "title": "", "markdown": "x" }),
            "title: it is empty",
        ),
        (
            json!({ "markdown": format!("![shot]({picture})") }),
            "markdown: ",
        ),
    ] {
        let err = bench.err("create_page", args);
        assert!(err.starts_with(starts), "{err}\n  should start: {starts}");
    }
    // A title alone makes an empty page.
    let empty = bench.ok(
        "create_page",
        json!({ "title": "Later", "folder": "Projects/Flumen" }),
    );
    assert_eq!(empty["path"], "Projects/Flumen/Later");
    // What Markdown Flumen doesn't keep is reported, never dropped quietly.
    let nested = bench.ok(
        "create_page",
        json!({ "title": "Nested", "markdown": "> > deep" }),
    );
    assert_eq!(nested["converted"][0]["construct"], "nested quote");

    // Once setup has run, with no project, a new note goes to the top
    // level; with a project, there.
    bench.ok(
        "create_page",
        json!({ "title": "Index", "folder": "", "markdown": "Flumen setup 1, 2026-11-26" }),
    );
    let context = bench.ok("context", json!({}));
    assert_eq!(
        (context["setup"].clone(), context["save_to"].clone()),
        (json!("done"), json!(""))
    );
    assert_eq!(
        bench.ok(
            "create_page",
            json!({ "title": "After setup", "markdown": "x" })
        )["path"],
        "After setup"
    );
    bench.work_in("Flumen");
    assert_eq!(
        bench.ok(
            "create_page",
            json!({ "title": "In project", "markdown": "x" })
        )["path"],
        "Projects/Flumen/In project"
    );
    bench.assert_nothing_private();
}

#[test]
fn a_read_gives_windows_the_folder_index_and_what_detail_adds() {
    let mut bench = Bench::new();
    bench.ok(
        "create_page",
        json!({ "title": "Index", "folder": "Projects/Flumen/Plans", "markdown": "One page per plan.\n\n- Sentence titles." }),
    );
    let long: String = (0..25).map(|n| format!("Line {n}\n\n")).collect();
    bench.ok(
        "create_page",
        json!({ "title": "Long", "folder": "Projects/Flumen/Plans", "markdown": long }),
    );
    bench.host.reopen();
    let read = bench.ok(
        "read",
        json!({ "note": "Projects/Flumen/Plans/Long", "max_blocks": 10 }),
    );
    assert_eq!(read["kind"], "page");
    assert_eq!(read["index"], "One page per plan.\n\n- Sentence titles.");
    assert_eq!(read["blocks_left"], 15);
    assert!(read.get("tags").is_none() && read.get("blocks").is_none());
    let next = bench.ok(
        "read",
        json!({ "note": "Projects/Flumen/Plans/Long", "max_blocks": 10, "from": read["next_from"] }),
    );
    assert!(next["markdown"].as_str().unwrap().contains("Line 10\n"));
    assert_eq!(next["blocks_left"], 5);
    let err = bench.err(
        "read",
        json!({ "note": "Projects/Flumen/Plans/Long", "from": "nope" }),
    );
    assert!(err.starts_with("from: \"nope\" isn't a block id"), "{err}");
    // The Index itself doesn't repeat itself, and detail adds the long
    // fields.
    let index = bench.ok(
        "read",
        json!({ "note": "Projects/Flumen/Plans/Index", "detail": "full" }),
    );
    assert_eq!(index["index"], Value::Null);
    assert_eq!(index["tags"], json!([]));
    assert_eq!(index["changed"], "2026-11-26T12:00Z");
    // A path matches ignoring case and extra spaces; a missing note names
    // the deepest folder that matched.
    bench.ok("read", json!({ "note": "  projects / FLUMEN/plans/long " }));
    let missing = bench.ok("read", json!({ "note": "Projects/Flumen/Plans/Missing" }));
    assert_eq!(
        missing,
        json!({ "note": "Projects/Flumen/Plans/Missing", "exists": false, "saved": "made on the first save" })
    );
    // An edit of it names the deepest folder that matched.
    let err = bench.err(
        "edit_page",
        json!({ "note": "Projects/Flumen/Plans/Missing", "append": "x" }),
    );
    assert_eq!(
        err,
        "note: no visible note \"Projects/Flumen/Plans/Missing\"; Projects/Flumen/Plans holds 3 notes, browse it"
    );
    // An id of something inside a note says which note it is in.
    let blocks = bench.ok(
        "read",
        json!({ "note": "Projects/Flumen/Plans/Index", "blocks": true }),
    );
    let block = blocks["blocks"][0]["id"].as_str().unwrap().to_owned();
    let err = bench.err("read", json!({ "note": block }));
    assert!(
        err.contains("is the id of a block in the note \"Projects/Flumen/Plans/Index\""),
        "{err}"
    );
    bench.assert_nothing_private();
}

#[test]
fn a_replace_of_too_many_matches_and_a_path_of_any_length_are_refused_at_once() {
    let mut bench = Bench::new();
    let letters = "a ".repeat(2_001);
    bench.ok(
        "create_page",
        json!({ "title": "Letters", "folder": "Projects/Flumen", "markdown": letters }),
    );
    let before = markdown(&mut bench, "Projects/Flumen/Letters");
    let started = std::time::Instant::now();
    let err = bench.err(
        "edit_page",
        json!({ "note": "Projects/Flumen/Letters", "ops": [{ "op": "replace", "find": "a", "with": "bb", "all": true }] }),
    );
    assert!(
        err.contains("is in this note 2001 times, and one replace changes at most 2000"),
        "{err}"
    );
    assert_eq!(markdown(&mut bench, "Projects/Flumen/Letters"), before);
    // Up to the limit it replaces them all.
    bench.ok(
        "edit_page",
        json!({ "note": "Projects/Flumen/Letters", "ops": [{ "op": "replace", "find": "a a a a", "with": "b", "all": true }] }),
    );
    // A path of a million parts is answered as any missing note is, with
    // the path cut short.
    let long = "Projects/Flumen/".to_owned() + &"a/".repeat(1_000_000);
    for (tool, args) in [
        ("read", json!({ "note": long })),
        ("browse", json!({ "folder": long })),
        ("search", json!({ "query": "sync", "folder": long })),
        ("trash", json!({ "notes": [long] })),
    ] {
        let err = bench.err(tool, args);
        assert!(
            err.contains("Projects/Flumen holds"),
            "{tool}: {}",
            &err[..200]
        );
        assert!(err.len() < 500, "{tool}: {} characters", err.len());
    }
    // A query of very many words looks for its first few.
    let words = "sync ".repeat(100_000);
    assert_eq!(bench.ok("search", json!({ "query": words }))["total"], 2);
    assert!(
        started.elapsed() < std::time::Duration::from_secs(20),
        "{:?}",
        started.elapsed()
    );
    let many: Vec<Value> = (0..201)
        .map(|_| json!({ "op": "append", "markdown": "x" }))
        .collect();
    let err = bench.err("edit_page", json!({ "note": "Loose note", "ops": many }));
    assert_eq!(err, "ops takes at most 200 items, got 201");
}

/// The rulebook's way to change a preference names the line by its rule
/// alone. It holds whoever wrote the line, and whenever: another app,
/// setup, or an import.
#[test]
fn a_preference_changes_by_its_rule_whoever_wrote_the_line() {
    let mut bench = Bench::new();
    let sources = [
        "2025-03-04, Flumen setup",
        "04.03.2025, Codex",
        "2025-03-04, from .claude/CLAUDE.md",
    ];
    for (n, source) in sources.into_iter().enumerate() {
        let old = format!("- Write dates like 2026-11-26. ({source})");
        let flumen = bench.world.flumen;
        let page = bench.page(&format!("Rules {n}"), &old, Some(flumen), true, &[]);
        let note = page.to_string();
        // Without a date and source, the new line would lose them.
        let err = bench.err(
            "edit_page",
            json!({ "note": note, "ops": [{ "op": "change", "find": "Write dates like 2026-11-26.", "markdown": "- Write dates like 26 Nov 2026." }] }),
        );
        assert!(err.contains("drops most of its other words"), "{err}");
        assert_eq!(markdown(&mut bench, &note).trim(), old);
        let new = "- Write dates like 26 Nov 2026. (2026-11-26, Claude Code)";
        bench.ok(
            "edit_page",
            json!({ "note": note, "ops": [{ "op": "change", "find": "Write dates like 2026-11-26.", "markdown": new }] }),
        );
        assert_eq!(markdown(&mut bench, &note).trim(), new);
    }
}

#[test]
fn change_by_part_of_a_block_keeps_its_other_words_and_shows_what_it_replaced() {
    let mut bench = Bench::new();
    let entry = "- 2026-11-27: Recorded decision D-0001. (Claude Haiku 5.5)";
    let log = bench.page(
        "Log",
        &format!("# Log\n\n{entry}\n- 2026-11-28: Second."),
        Some(bench.world.flumen),
        true,
        &[],
    );
    let note = log.to_string();
    // A call an AI app made in testing: part of the line as find, only the
    // new words as
    // markdown. It would have left `- (Claude Code)`.
    let err = bench.err(
        "edit_page",
        json!({ "note": note, "ops": [{ "op": "change", "find": "(Claude Haiku 5.5)", "markdown": "(Claude Code)" }] }),
    );
    assert!(
        err.starts_with("ops[0].find: \"(Claude Haiku 5.5)\" is only part of block ")
            && err.contains("use replace with find and with"),
        "{err}"
    );
    assert!(markdown(&mut bench, &note).contains(entry));
    // Keeping one or two of its words, such as "the", is no better.
    let few = bench.err(
        "edit_page",
        json!({ "note": note, "ops": [{ "op": "change", "find": "Haiku", "markdown": "the decision (Claude Code)" }] }),
    );
    assert!(few.contains("drops most of its other words"), "{few}");
    assert!(markdown(&mut bench, &note).contains(entry));
    // Markdown that keeps the line's other words is a fix, and with
    // detail full the reply gives the line as it was.
    let fixed = bench.ok(
        "edit_page",
        json!({ "note": note, "detail": "full", "ops": [{ "op": "change", "find": "(Claude Haiku 5.5)", "markdown": "- 2026-11-27: Recorded decision D-0001. (Claude Code)" }] }),
    );
    assert_eq!(fixed["was"][0]["markdown"], entry);
    assert!(
        markdown(&mut bench, &note)
            .contains("- 2026-11-27: Recorded decision D-0001. (Claude Code)")
    );
    // A deliberate rewrite: by the block's whole text, or by its id.
    let whole = bench.ok(
        "edit_page",
        json!({ "note": note, "detail": "full", "ops": [{ "op": "change", "find": "2026-11-28: Second.", "markdown": "- Replaced" }] }),
    );
    assert_eq!(whole["was"][0]["markdown"], "- 2026-11-28: Second.");
    let block = whole["was"][0]["block"].as_str().unwrap().to_owned();
    let by_id = bench.ok(
        "edit_page",
        json!({ "note": note, "detail": "full", "ops": [{ "op": "change", "block": block, "markdown": "- Brand new" }] }),
    );
    assert_eq!(
        by_id["was"],
        json!([{ "block": block, "markdown": "- Replaced" }])
    );
    // A change of kind alone keeps the words, and shows them too.
    let kind = bench.ok(
        "edit_page",
        json!({ "note": note, "detail": "full", "ops": [{ "op": "change", "find": "Brand", "kind": "paragraph" }] }),
    );
    assert_eq!(kind["was"][0]["markdown"], "- Brand new");
    assert!(markdown(&mut bench, &note).contains("(Claude Code)\n\nBrand new"));
    // Several blocks holding find are listed with their ids.
    bench.page(
        "Twins",
        "- Write tests\n- Write tests",
        Some(bench.world.flumen),
        true,
        &[],
    );
    let twins = bench.err(
        "edit_page",
        json!({ "note": "Projects/Flumen/Twins", "ops": [{ "op": "remove", "find": "Write tests" }] }),
    );
    assert!(
        twins.matches("(block ").count() == 2 && twins.ends_with("or give its block id instead"),
        "{twins}"
    );
    bench.assert_nothing_private();
}

#[test]
fn read_shows_a_link_with_its_own_words_by_the_path_the_tools_take() {
    let mut bench = Bench::new();
    let line = "See [[Projects/Flumen/Roadmap|the roadmap]] and [[Sync plan]].";
    let made = bench.ok(
        "create_page",
        json!({ "title": "Links", "folder": "Projects/Flumen", "markdown": line }),
    );
    let read = bench.ok("read", json!({ "note": made["id"] }));
    let md = read["markdown"].as_str().unwrap();
    assert!(md.contains(line), "{md}");
    // Copied into another note, both still link.
    let copy = bench.ok(
        "create_page",
        json!({ "title": "Copy", "folder": "Projects/Flumen", "markdown": md }),
    );
    let links = bench.ok("read", json!({ "note": copy["id"] }))["links"].to_string();
    assert!(
        links.contains("Projects/Flumen/Roadmap")
            && links.contains("Projects/Flumen/Plans/Sync plan"),
        "{links}"
    );
    bench.assert_nothing_private();
}

#[test]
fn front_matter_gives_a_new_page_its_names_tags_and_details_and_a_read_shows_them() {
    let mut bench = Bench::new();
    let made = bench.ok(
        "create_page",
        json!({
            "title": "Trip plan",
            "folder": "Plans",
            "markdown": "---\ntitle: Summer trip\naliases: [Holiday]\ntags: [travel]\nstatus: draft\nwho:\n  lead: Ann\n---\nPack light.",
        }),
    );
    assert_eq!(
        made["converted"][0]["line"], 6,
        "the nested value is noted by its line: {made}"
    );
    let note = id_of(&made);
    let read = bench.ok(
        "read",
        json!({ "note": "Plans/Trip plan", "detail": "full" }),
    );
    assert_eq!(
        read["markdown"], "Pack light.\n",
        "no code block of front matter: {read}"
    );
    assert_eq!(read["also_called"], json!(["Summer trip", "Holiday"]));
    assert_eq!(read["details"], json!({ "status": "draft" }));
    assert!(
        read["tags"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t == "travel"),
        "{read}"
    );
    // A link by another name finds the note.
    let linking = bench.ok(
        "create_page",
        json!({ "title": "Packing", "folder": "Plans", "markdown": "See [[Holiday]]." }),
    );
    let found = bench.host.lib(|lib| {
        let doc = lib.document(id_of(&linking)).unwrap();
        doc.iter()
            .flat_map(|(b, _)| {
                b.marks()
                    .links()
                    .iter()
                    .filter_map(|l| l.target.note())
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>()
    });
    assert_eq!(found, [note]);
    // A plain read leaves them out.
    let plain = bench.ok("read", json!({ "note": "Plans/Trip plan" }));
    assert!(plain.get("also_called").is_none() && plain.get("details").is_none());
}

#[test]
fn a_read_leaves_out_the_home_s_index_and_gives_a_folder_s_index_once() {
    let mut bench = Bench::new();
    let layout = "How AI apps keep their notes.\n\n## Places\n\n- Projects: Projects";
    bench.ok(
        "create_page",
        json!({ "title": "Index", "folder": "AI", "markdown": layout }),
    );
    for (title, folder, text) in [
        ("Note A", "AI", "In the home."),
        ("Index", "AI/Projects/Orbit", "The Orbit project."),
        ("Plan", "AI/Projects/Orbit", "A plan."),
        ("Log", "AI/Projects/Orbit", "- Started."),
    ] {
        bench.ok(
            "create_page",
            json!({ "title": title, "folder": folder, "markdown": text }),
        );
    }
    // A note in the home: the layout page isn't attached.
    let one = bench.ok("read", json!({ "note": "AI/Note A" }));
    assert_eq!(one["index"], Value::Null, "{one}");
    let many = bench.ok(
        "read",
        json!({ "note": ["AI/Note A", "AI/Projects/Orbit/Plan", "AI/Projects/Orbit/Log"] }),
    );
    let notes = many["notes"].as_array().unwrap();
    assert_eq!(notes[0]["index"], Value::Null);
    assert!(
        notes[1]["index"]
            .as_str()
            .unwrap()
            .contains("The Orbit project."),
        "{many}"
    );
    assert_eq!(
        notes[2]["index"], "as given with AI/Projects/Orbit/Plan",
        "{many}"
    );
    assert!(!many.to_string().contains("How AI apps keep"), "{many}");
}

#[test]
fn multilingual_search_returns_the_same_visible_lines_after_trash() {
    let mut bench = Bench::new();
    let made=bench.ok("create_page",json!({"title":"Multilingual","markdown":"今日は東京へ行く\n\nภาษาไทยของฉัน\n\nİstanbul café\n\n한국어입니다"}));
    let path = made["path"].as_str().unwrap();
    for trash in [false, true] {
        if trash {
            bench.ok("trash", json!({"notes":[path]}));
        }
        bench.host.reopen();
        for word in ["東京", "ไทย", "istanbul", "cafe\u{301}", "국어"] {
            let hit = bench.ok("search", json!({"query":word,"in_trash":trash}));
            assert_eq!(hit["total"], 1, "{word} {trash}: {hit}");
            assert!(
                !hit["hits"][0]["lines"].as_array().unwrap().is_empty(),
                "{word} {trash}: {hit}"
            );
        }
    }
}
