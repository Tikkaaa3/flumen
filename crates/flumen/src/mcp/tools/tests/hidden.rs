//! A note the user hid from AI apps inside a shared folder stays hidden when
//! its data folder first meets AI apps on a Mac, whatever `mcp.json` says or
//! lacks. The one-time pass would tag it again; there it only saves its record
//! (`PASS_TAGS_NOTES`).

use std::path::{Path, PathBuf};
use std::time::Duration;

use flumen_model::SpaceId;
use serde_json::json;

use super::{Bench, Host, TempDir, TestHost, all_on};
use crate::mcp::settings::McpSettings;
use crate::mcp::{PASS_TAGS_NOTES, TagPass, tag_pass};

/// The notes of [`Bench`] and one more, `Hidden things`, in the shared folder
/// `Flumen` without its tag: the user took it off.
fn with_a_hidden_note() -> (Bench, SpaceId) {
    let mut bench = Bench::new();
    let flumen = bench.world.flumen;
    let note = bench.page(
        "Hidden things",
        "The xylophone nobody may read.",
        Some(flumen),
        false,
        &[],
    );
    let lib = bench.host.library();
    assert!(lib.is_ai_note(note, "ai"), "the folder shared it");
    let tag = lib.ai_tag_id("ai").unwrap();
    lib.untag_space(note, tag).unwrap();
    (bench, note)
}

fn folder(bench: &Bench) -> PathBuf {
    bench.host.dir.0.clone()
}

/// Closes Flumen and starts it again as on a Mac: the settings come from the
/// folder, and the pass runs by the Mac's rule.
fn start(bench: &mut Bench) -> TagPass {
    bench.host.reopen();
    let dir = folder(bench);
    bench.settings = McpSettings::load(&dir);
    let store = bench.host.store().clone();
    let now = bench.host.now;
    tag_pass(
        bench.host.library(),
        &mut bench.settings,
        &dir,
        now,
        false,
        || store.flush(Duration::from_secs(30)).is_ok(),
    )
}

/// Turns AI apps on, with all they may do, as the user does in Settings.
fn turn_on(bench: &mut Bench) {
    bench.settings = McpSettings {
        shared_notes_tagged: bench.settings.shared_notes_tagged,
        ..all_on()
    };
    bench.settings.save(&folder(bench)).unwrap();
}

/// No tag on the note, and with AI apps on nothing a tool says of it, while
/// the notes beside it are read as ever.
fn check_hidden(bench: &mut Bench, note: SpaceId) {
    let lib = bench.host.library();
    let ai = lib.ai_tag_id("ai").unwrap();
    assert!(!lib.space(note).unwrap().tags().contains(&ai));
    assert!(!lib.is_ai_note(note, "ai"));
    if !bench.settings.enabled {
        return;
    }
    let shared = bench.ok("read", json!({ "note": "Projects/Flumen/Roadmap" }));
    assert!(shared.to_string().contains("M1 Notes"), "{shared}");
    let found = bench.ok("search", json!({ "query": "M2 Sync" }));
    assert!(found.to_string().contains("Roadmap"), "{found}");
    bench.ok("browse", json!({ "folder": "Projects/Flumen" }));
    bench.ok("search", json!({ "query": "nobody may read" }));
    bench.ok("context", json!({}));
    bench.assert_nothing_private();
    bench.err("read", json!({ "note": note.to_string() }));
}

/// The first start, a restart, AI apps turned on, and a restart with them on.
fn check_from_the_first_start(bench: &mut Bench, note: SpaceId) {
    assert!(!McpSettings::load(&folder(bench)).shared_notes_tagged);
    assert_eq!(start(bench), TagPass::Recorded(0));
    assert!(McpSettings::load(&folder(bench)).shared_notes_tagged);
    check_hidden(bench, note);
    assert_eq!(start(bench), TagPass::NotRun);
    check_hidden(bench, note);
    turn_on(bench);
    check_hidden(bench, note);
    assert_eq!(start(bench), TagPass::NotRun);
    assert!(bench.settings.enabled);
    check_hidden(bench, note);
}

/// Makes `to` the data folder of a backup of `from`, as Restore does, over
/// what `to` holds.
fn restore(from: &Bench, zip: &Path, to: &Path) {
    let store = from.host.store();
    store.backup(&folder(from), zip, from.host.now).unwrap();
    flumen_store::prepare_restore(zip, to).unwrap();
    let replaced = flumen_store::finish_pending_restore(to).unwrap();
    assert!(replaced.is_some(), "the restore took the folder's place");
}

#[test]
fn a_hidden_note_in_a_restored_windows_backup_stays_hidden() {
    let place = TempDir::new();
    let (windows, note) = with_a_hidden_note();
    // Windows had its pass long ago, and AI apps are on there.
    let there = McpSettings {
        shared_notes_tagged: true,
        ..all_on()
    };
    there.save(&folder(&windows)).unwrap();

    // Flumen ran on the Mac before, without AI apps, so nothing wrote its
    // `mcp.json`.
    let mac = place.0.join("Flumen");
    drop(TestHost::in_dir(TempDir::kept(mac.clone())));
    restore(&windows, &place.0.join("backup.zip"), &mac);
    assert!(!mac.join("mcp.json").exists(), "a backup doesn't hold it");

    let mut bench = Bench {
        host: TestHost::in_dir(TempDir::kept(mac)),
        ..windows
    };
    check_from_the_first_start(&mut bench, note);
}

#[test]
fn a_hidden_note_stays_hidden_in_a_folder_without_mcp_json() {
    let (mut bench, note) = with_a_hidden_note();
    assert!(!folder(&bench).join("mcp.json").exists());
    check_from_the_first_start(&mut bench, note);
}

#[test]
fn a_hidden_note_stays_hidden_when_mcp_json_lacks_the_record() {
    // As written by hand or by a Flumen from before the pass, with AI apps
    // off and on.
    for enabled in [false, true] {
        let (mut bench, note) = with_a_hidden_note();
        let text = json!({ "enabled": enabled, "notes_access": "read_write", "later": 1 });
        let file = folder(&bench).join("mcp.json");
        std::fs::write(&file, text.to_string()).unwrap();
        let written = McpSettings::load(&folder(&bench));
        assert_eq!(written.enabled, enabled);
        assert_eq!(start(&mut bench), TagPass::Recorded(0));
        check_hidden(&mut bench, note);
        // The record is all that is new in the file.
        let recorded = McpSettings {
            shared_notes_tagged: true,
            ..written
        };
        assert_eq!(McpSettings::load(&folder(&bench)), recorded);

        std::fs::write(&file, text.to_string()).unwrap();
        check_from_the_first_start(&mut bench, note);
    }
}

#[test]
fn a_hidden_note_stays_hidden_when_the_record_cant_be_saved() {
    // An `mcp.json` Flumen can't read is never saved over, so every start
    // finds no record.
    let (mut bench, note) = with_a_hidden_note();
    let file = folder(&bench).join("mcp.json");
    std::fs::write(&file, b"not json").unwrap();
    for _ in 0..2 {
        assert_eq!(start(&mut bench), TagPass::NotRun);
        check_hidden(&mut bench, note);
    }
    assert_eq!(std::fs::read(&file).unwrap(), b"not json");
    // Turning AI apps on writes the file anew, still without the record.
    turn_on(&mut bench);
    check_hidden(&mut bench, note);
    assert_eq!(start(&mut bench), TagPass::Recorded(0));
    check_hidden(&mut bench, note);
}

/// The tests above run the Mac's rule on both systems. This is the one each
/// system has: Windows keeps its pass, which `tag_pass_tests` checks.
#[test]
fn only_a_mac_leaves_the_notes_untagged() {
    const { assert!(PASS_TAGS_NOTES != cfg!(target_os = "macos")) }
}
