//! `cards`: what the user found hard in study, across the notes AI apps see.

use flumen_model::{BlockId, BlockKind, CardRef, Day, Grade, Sight, SpaceId, Timestamp};
use serde_json::{Value, json};

use super::{Bench, NOON};

/// The first card in `note` whose text holds `words`.
fn card(bench: &mut Bench, note: SpaceId, words: &str) -> BlockId {
    let doc = bench.host.library().document(note).unwrap();
    doc.iter()
        .map(|(block, _)| block)
        .find(|block| block.kind() == BlockKind::Card && block.text().contains(words))
        .unwrap()
        .id()
}

/// Grades the card, as the user does in Study, `days` after the first day.
fn grade(bench: &mut Bench, note: SpaceId, words: &str, cloze: u16, grade: Grade, days: i32) {
    let block = card(bench, note, words);
    let day = Day::from_days((NOON / 86_400_000) as i32).plus(days);
    let card = CardRef {
        space: note,
        block,
        cloze,
    };
    bench
        .host
        .library()
        .grade_card(card, grade, Sight::First, day)
        .unwrap();
}

fn texts(reply: &Value) -> Vec<&str> {
    let cards = reply["cards"].as_array().unwrap();
    cards.iter().map(|c| c["card"].as_str().unwrap()).collect()
}

const TREES: &str = "?? Which tree drops its needles?\nThe larch.\n\n?? Which tree has white bark?\nThe birch.\n\n?? Oaks grow from {{c1::acorns}} in {{c2::autumn}}.\n\n?? Never studied?\nNot yet.";

#[test]
fn cards_come_hardest_first_with_how_they_were_graded() {
    let mut bench = Bench::new();
    assert_eq!(
        bench.ok("cards", json!({})),
        json!({ "cards": [], "truncated": false })
    );
    let flumen = bench.world.flumen;
    let trees = bench.page("Trees", TREES, Some(flumen), false, &[]);
    let loose = bench.page("Moss", "?? What does moss lack?\nRoots.", None, true, &[]);
    grade(&mut bench, trees, "white bark", 0, Grade::Easy, 0);
    grade(&mut bench, trees, "needles", 0, Grade::Good, 0);
    grade(&mut bench, trees, "needles", 0, Grade::Again, 3);
    grade(&mut bench, trees, "Oaks", 2, Grade::Hard, 1);
    grade(&mut bench, loose, "moss", 0, Grade::Good, 1);
    // Read from the file, as after Flumen starts.
    bench.host.reopen();
    bench.host.now = Timestamp::from_millis(NOON + 4 * 86_400_000);

    let all = bench.ok("cards", json!({}));
    assert_eq!(all["truncated"], false);
    assert_eq!(
        texts(&all),
        [
            "?? Which tree drops its needles?\nThe larch.",
            "?? Oaks grow from {{c1::acorns}} in {{c2::autumn}}.",
            "?? What does moss lack?\nRoots.",
            "?? Which tree has white bark?\nThe birch.",
        ]
    );
    let hardest = &all["cards"][0];
    assert_eq!(hardest["note"], "Projects/Flumen/Trees");
    assert_eq!(hardest["last_grade"], "again");
    assert_eq!(hardest["last_review"], "2026-11-29");
    assert_eq!(hardest["status"], "due");
    assert_eq!(
        (hardest["reviews"].clone(), hardest["forgotten"].clone()),
        (json!(2), json!(1))
    );
    assert!(hardest["difficulty"].as_f64().unwrap() > 7.2, "{hardest}");
    assert!(hardest.get("cloze").is_none());
    assert_eq!(all["cards"][1]["cloze"], 2);
    // One that isn't due yet is there all the same.
    assert_eq!(all["cards"][3]["status"], "later");

    let hard = bench.ok("cards", json!({ "last_grade": ["again", "hard"] }));
    assert_eq!(texts(&hard), &texts(&all)[..2]);
    assert!(hard.get("note").is_none(), "{hard}");
    assert_eq!(
        bench.ok("cards", json!({ "last_grade": "Again,hard" })),
        hard
    );
    let easy = bench.ok("cards", json!({ "last_grade": "easy" }));
    assert_eq!(texts(&easy), &texts(&all)[3..]);
    let lately = bench.ok("cards", json!({ "since": "2026-11-29" }));
    assert_eq!(texts(&lately), &texts(&all)[..1]);
    let folder = bench.ok("cards", json!({ "folder": "Projects/Flumen" }));
    assert_eq!(folder["cards"].as_array().unwrap().len(), 3);
    let cut = bench.ok("cards", json!({ "limit": 1 }));
    assert_eq!(texts(&cut), &texts(&all)[..1]);
    assert_eq!(cut["truncated"], true);

    // `read` says the same of each card.
    let read = bench.ok(
        "read",
        json!({ "note": "Projects/Flumen/Trees", "blocks": true }),
    );
    let blocks = read["blocks"].as_array().unwrap();
    let block = blocks.iter().find(|b| b["study"][0]["forgotten"] == 1);
    assert_eq!(block.unwrap()["study"][0]["last_grade"], "again");

    for (args, why) in [
        (json!({ "last_grade": "bad" }), "last_grade: \"bad\" isn't"),
        (
            json!({ "since": "lately" }),
            "since: \"lately\" isn't a date",
        ),
        (json!({ "folder": "Nope" }), "folder: "),
    ] {
        let err = bench.err("cards", args);
        assert!(err.starts_with(why), "{err}");
    }
    bench.assert_nothing_private();
}

#[test]
fn cards_leave_out_what_is_gone_put_aside_or_private() {
    let mut bench = Bench::new();
    let flumen = bench.world.flumen;
    let trees = bench.page("Trees", TREES, Some(flumen), false, &[]);
    let vault = bench.world.vault;
    let hidden = bench.page(
        "Hidden cards",
        "?? What is a xylophone?\nNobody may read this.",
        Some(vault),
        false,
        &[],
    );
    grade(&mut bench, hidden, "xylophone", 0, Grade::Again, 0);
    grade(&mut bench, trees, "needles", 0, Grade::Again, 0);
    grade(&mut bench, trees, "white bark", 0, Grade::Hard, 0);
    grade(&mut bench, trees, "Oaks", 1, Grade::Hard, 0);
    // A private card says nothing, not even that there is more.
    let one = bench.ok("cards", json!({ "last_grade": "again", "limit": 1 }));
    assert_eq!(
        texts(&one),
        ["?? Which tree drops its needles?\nThe larch."]
    );
    assert_eq!(one["truncated"], false);

    // Suspended, and a blank taken out of its card.
    let needles = card(&mut bench, trees, "needles");
    assert!(
        bench
            .host
            .library()
            .set_card_suspended(trees, needles, true)
    );
    bench.ok(
        "edit_page",
        json!({ "note": "Projects/Flumen/Trees", "ops": [{ "op": "replace", "find": "{{c1::acorns}}", "with": "acorns" }] }),
    );
    let left = bench.ok("cards", json!({}));
    assert_eq!(texts(&left), ["?? Which tree has white bark?\nThe birch."]);

    // A note in the Trash has none.
    bench.ok("trash", json!({ "notes": ["Projects/Flumen/Trees"] }));
    assert_eq!(bench.ok("cards", json!({}))["cards"], json!([]));
    bench.assert_nothing_private();
}
