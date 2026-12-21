//! AI apps in the file: versions that name the AI app whose change they hold,
//! a burst of one app's edits kept as one version, shared folders saved,
//! and a database from before migration 39 upgraded with nothing lost.

use std::future::Future;
use std::path::Path;
use std::pin::pin;
use std::sync::Arc;
use std::task::{Context, Poll, Wake};
use std::thread;
use std::time::{Duration, Instant};

use flumen_model::{AiAuthor, FolderId, Layout, Library, Marks, Snapshot, SpaceId, Timestamp};
use rusqlite::{Connection, params};

use crate::migrate::{MIGRATIONS, migrate};
use crate::{AI_COALESCE_MS, VersionInfo, Writer};

fn t(millis: i64) -> Timestamp {
    Timestamp::from_millis(millis)
}

fn open(path: &Path) -> (Writer, Snapshot) {
    crate::start(path.to_owned()).wait().unwrap()
}

struct Unpark(thread::Thread);

impl Wake for Unpark {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}

fn block_on<T>(future: impl Future<Output = T>) -> T {
    let waker = Arc::new(Unpark(thread::current())).into();
    let mut cx = Context::from_waker(&waker);
    let mut future = pin!(future);
    let give_up = Instant::now() + Duration::from_secs(10);
    loop {
        if let Poll::Ready(out) = future.as_mut().poll(&mut cx) {
            return out;
        }
        assert!(
            Instant::now() < give_up,
            "the storage thread never answered"
        );
        thread::park_timeout(Duration::from_millis(10));
    }
}

fn versions(writer: &Writer, note: SpaceId) -> Vec<VersionInfo> {
    block_on(writer.versions(note)).unwrap()
}

fn card(text: &str) -> (String, Marks) {
    (text.into(), Marks::from_spans(text, &[]).unwrap())
}

fn lines_of(doc: &flumen_model::Document) -> Vec<String> {
    doc.iter()
        .map(|(block, _)| block.text().to_string())
        .collect()
}

fn author(app: &str, model: Option<&str>) -> Option<AiAuthor> {
    Some(AiAuthor {
        app: app.into(),
        model: model.map(str::to_owned),
    })
}

/// What an AI app's write does in the Tools lane: keep the note as it is,
/// make the change, keep it again naming the app.
fn ai_write(
    writer: &Writer,
    library: &mut Library<Writer>,
    note: SpaceId,
    text: &str,
    by: Option<AiAuthor>,
    now: i64,
) {
    writer.keep_version(note);
    library
        .import_cards(note, vec![card(text)], t(now))
        .unwrap();
    writer.keep_version_by(note, by);
}

#[test]
fn an_ai_apps_burst_is_one_version_until_five_minutes_pass_or_the_model_changes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let (writer, snapshot) = open(&path);
    let mut library = Library::open(snapshot, writer.clone(), t(1000));
    let note = library.save_scratch("draft", t(1000)).unwrap();
    let mine = library.save_scratch("mine", t(1000)).unwrap();
    writer.keep_version(note);
    writer.keep_version(mine);
    assert_eq!(versions(&writer, note).len(), 1);
    let before = versions(&writer, note)[0].clone();
    assert_eq!(
        (before.ai_app.as_deref(), before.ai_model.as_deref()),
        (None, None)
    );

    // The first change: kept after it, naming the app, holding the change.
    let opus = author("Claude Code", Some("Claude Opus 5.5"));
    ai_write(&writer, &mut library, note, "one", opus.clone(), 2000);
    let kept = versions(&writer, note);
    assert_eq!(kept.len(), 2);
    assert_eq!(kept[0].ai_app.as_deref(), Some("Claude Code"));
    assert_eq!(kept[0].ai_model.as_deref(), Some("Claude Opus 5.5"));
    let first = block_on(writer.read_version(note, kept[0].id, Layout::Pages)).unwrap();
    assert_eq!(
        lines_of(&first),
        ["draft", "one"],
        "it reads the changed rows"
    );

    // More edits by the same app and model within five minutes: the same
    // version, now holding all of them.
    ai_write(&writer, &mut library, note, "two", opus.clone(), 3000);
    ai_write(&writer, &mut library, note, "three", opus.clone(), 4000);
    let kept = versions(&writer, note);
    assert_eq!(kept.len(), 2, "a burst is one version");
    assert_eq!(kept[0].id, versions(&writer, note)[0].id);
    let burst = block_on(writer.read_version(note, kept[0].id, Layout::Pages)).unwrap();
    assert_eq!(lines_of(&burst), ["draft", "one", "two", "three"]);

    // Another model, or no model, is a version of its own.
    let sonnet = author("Claude Code", Some("Claude Sonnet 5.5"));
    ai_write(&writer, &mut library, note, "four", sonnet.clone(), 5000);
    assert_eq!(versions(&writer, note).len(), 3);
    ai_write(
        &writer,
        &mut library,
        note,
        "five",
        author("Claude Code", None),
        5500,
    );
    assert_eq!(versions(&writer, note).len(), 4);
    assert_eq!(versions(&writer, note)[0].ai_model, None);
    // Another app too.
    ai_write(
        &writer,
        &mut library,
        note,
        "six",
        author("Codex", None),
        6000,
    );
    assert_eq!(versions(&writer, note).len(), 5);

    // Five minutes on, the same app and model add a version again.
    ai_write(
        &writer,
        &mut library,
        note,
        "seven",
        author("Codex", None),
        6500,
    );
    assert_eq!(versions(&writer, note).len(), 5, "still within the burst");
    writer.set_clock_ahead(Duration::from_millis(AI_COALESCE_MS as u64 + 1000));
    ai_write(
        &writer,
        &mut library,
        note,
        "eight",
        author("Codex", None),
        7000,
    );
    assert_eq!(versions(&writer, note).len(), 6, "a new burst");

    // Your own edit between two of an app's is kept on its own, so the
    // app's next change never folds into what came before yours.
    library
        .import_cards(note, vec![card("mine")], t(8000))
        .unwrap();
    ai_write(
        &writer,
        &mut library,
        note,
        "nine",
        author("Codex", None),
        8100,
    );
    let kept = versions(&writer, note);
    assert_eq!(kept.len(), 8);
    assert_eq!(kept[1].ai_app, None, "your edit, kept before the app's");

    // Restoring the version before the first AI change undoes all of them.
    let original = block_on(writer.read_version(note, before.id, Layout::Pages)).unwrap();
    assert!(library.restore_version(note, &original, t(9000)));
    let now: Vec<String> = library
        .document(note)
        .unwrap()
        .iter()
        .map(|(b, _)| b.text().to_string())
        .collect();
    assert_eq!(now, ["draft"]);

    assert_eq!(block_on(writer.spaces_changed_by_ai()).unwrap(), [note]);
    drop(library);
    drop(writer);
    let (writer, _) = open(&path);
    let kept = versions(&writer, note);
    assert!(kept.iter().any(|v| v.ai_app.as_deref() == Some("Codex")));
    assert_eq!(block_on(writer.spaces_changed_by_ai()).unwrap(), [note]);
    assert!(versions(&writer, mine).iter().all(|v| v.ai_app.is_none()));
}

#[test]
fn a_burst_counts_five_minutes_from_its_first_change_and_never_stretches() {
    // ALPHA, then BRAVO four minutes later, then CHARLIE four minutes after
    // that: BRAVO folds into ALPHA's version, but CHARLIE is eight minutes
    // after the burst began, so it starts a version of its own and BRAVO
    // stays restorable.
    let dir = tempfile::tempdir().unwrap();
    let (writer, snapshot) = open(&dir.path().join("flumen.db"));
    let mut library = Library::open(snapshot, writer.clone(), t(1000));
    let note = library.save_scratch("draft", t(1000)).unwrap();
    let claude = author("Claude Code", Some("Claude Sonnet 5.5"));
    let minute = Duration::from_secs(60);

    ai_write(&writer, &mut library, note, "ALPHA", claude.clone(), 2000);
    writer.set_clock_ahead(minute * 4);
    ai_write(&writer, &mut library, note, "BRAVO", claude.clone(), 3000);
    assert_eq!(
        versions(&writer, note).len(),
        2,
        "your draft, then the burst"
    );
    writer.set_clock_ahead(minute * 8);
    ai_write(&writer, &mut library, note, "CHARLIE", claude.clone(), 4000);

    let kept = versions(&writer, note);
    assert_eq!(kept.len(), 3, "the window never moves with each change");
    let bravo = block_on(writer.read_version(note, kept[1].id, Layout::Pages)).unwrap();
    assert_eq!(lines_of(&bravo), ["draft", "ALPHA", "BRAVO"]);
    let charlie = block_on(writer.read_version(note, kept[0].id, Layout::Pages)).unwrap();
    assert_eq!(lines_of(&charlie), ["draft", "ALPHA", "BRAVO", "CHARLIE"]);
    assert!(
        kept[..2]
            .iter()
            .all(|v| v.ai_app.as_deref() == Some("Claude Code"))
    );

    // Sessions writing every few minutes never fold into one version for ever.
    for (step, text) in ["D", "E", "F", "G", "H"].into_iter().enumerate() {
        writer.set_clock_ahead(minute * (12 + 4 * step as u32));
        ai_write(
            &writer,
            &mut library,
            note,
            text,
            claude.clone(),
            5000 + step as i64,
        );
    }
    // CHARLIE began a burst at 8: D at 12 folds into it, E at 16 starts
    // one, F at 20 folds, G at 24 starts one, H at 28 folds.
    assert_eq!(versions(&writer, note).len(), 5);
}

#[test]
fn an_unchanged_note_keeps_no_ai_version() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let (writer, snapshot) = open(&path);
    let mut library = Library::open(snapshot, writer.clone(), t(1000));
    let note = library.save_scratch("draft", t(1000)).unwrap();
    writer.keep_version(note);
    writer.keep_version_by(note, author("Codex", None));
    let kept = versions(&writer, note);
    assert_eq!(kept.len(), 1);
    assert_eq!(
        kept[0].ai_app, None,
        "nothing changed, so nothing is the app's"
    );
    assert!(block_on(writer.spaces_changed_by_ai()).unwrap().is_empty());
}

#[test]
fn an_apps_name_is_kept_short_and_on_one_line_and_never_empty() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let (writer, snapshot) = open(&path);
    let mut library = Library::open(snapshot, writer.clone(), t(1000));
    let note = library.save_scratch("draft", t(1000)).unwrap();
    let long = "x".repeat(10_000);
    ai_write(
        &writer,
        &mut library,
        note,
        "one",
        author("  ", Some("   ")),
        2000,
    );
    let kept = versions(&writer, note);
    assert_eq!(kept.len(), 2, "an app with no name still keeps a version");
    assert_eq!(kept[0].ai_app.as_deref(), Some("AI app"));
    assert_eq!(kept[0].ai_model, None);
    ai_write(
        &writer,
        &mut library,
        note,
        "two",
        author(&long, Some(&long)),
        3000,
    );
    let kept = versions(&writer, note);
    assert_eq!(kept.len(), 3);
    assert_eq!(
        kept[0].ai_app.as_ref().unwrap().chars().count(),
        crate::AI_NAME_MAX
    );
    assert_eq!(
        kept[0].ai_model.as_ref().unwrap().chars().count(),
        crate::AI_NAME_MAX
    );
    // The same app and model, written another way, still fold together.
    ai_write(
        &writer,
        &mut library,
        note,
        "three",
        author(" Codex\n", Some("GPT  6")),
        4000,
    );
    ai_write(
        &writer,
        &mut library,
        note,
        "four",
        author("Codex", Some("GPT 6")),
        4500,
    );
    let kept = versions(&writer, note);
    assert_eq!(kept.len(), 4);
    assert_eq!(kept[0].ai_app.as_deref(), Some("Codex"));
    assert_eq!(kept[0].ai_model.as_deref(), Some("GPT 6"));
}

#[test]
fn a_shared_folder_is_saved_and_loads_shared() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let (shared, private) = {
        let (writer, snapshot) = open(&path);
        let mut library = Library::open(snapshot, writer.clone(), t(1000));
        let shared = library.create_folder("Projects", None, t(1000)).unwrap();
        let private = library.create_folder("Diary", None, t(1000)).unwrap();
        library.set_folder_shared(shared, true, t(1001)).unwrap();
        writer.flush(Duration::from_secs(10)).unwrap();
        (shared, private)
    };
    let (_writer, snapshot) = open(&path);
    let find = |id: FolderId| snapshot.folders.iter().find(|f| f.id() == id).unwrap();
    assert!(find(shared).shared_with_ai());
    assert!(!find(private).shared_with_ai());
}

#[test]
fn a_database_made_before_migration_39_upgrades_with_its_folders_and_versions() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flumen.db");
    let pages = {
        let mut bytes = [0u8; 16];
        bytes[0] = 0x01;
        bytes[1] = 0x90;
        bytes[15] = 0x0a;
        SpaceId::from_bytes(&bytes).unwrap()
    };
    let folder = {
        let mut bytes = [0u8; 16];
        bytes[0] = 0x01;
        bytes[1] = 0x90;
        bytes[15] = 0xf0;
        FolderId::from_bytes(&bytes).unwrap()
    };
    let body: Vec<u8> = (0..=255u8).collect();
    {
        let mut conn = Connection::open(&path).unwrap();
        migrate(&mut conn, &MIGRATIONS[..38]).unwrap();
        conn.execute_batch(
            "INSERT INTO space (id, layout, title, created_at, updated_at)
             VALUES (X'0190000000000000000000000000000a', 'pages', 'Old note', 1000, 2000);",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO folder (id, name, parent, created_at, updated_at, deleted_at)
             VALUES (?1, 'Projects', NULL, 1000, 1000, NULL)",
            params![folder.to_bytes()],
        )
        .unwrap();
        conn.execute(
            "UPDATE space SET folder = ?1 WHERE id = ?2",
            params![folder.to_bytes(), pages.to_bytes()],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO note_version (space, at, schema, hash, size, body)
             VALUES (?1, 1500, 38, ?2, ?3, ?4)",
            params![pages.to_bytes(), vec![7u8; 32], body.len() as i64, body],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO note_version_image (version, image) VALUES (1, ?1)",
            params!["ab".repeat(32)],
        )
        .unwrap();
        let v: u32 = conn
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(v, 38);
    }

    let (writer, snapshot) = open(&path);
    let loaded = snapshot.folders.iter().find(|f| f.id() == folder).unwrap();
    assert_eq!(loaded.name(), "Projects");
    assert!(!loaded.shared_with_ai(), "no folder was shared before");
    let note = snapshot.spaces.iter().find(|s| s.id() == pages).unwrap();
    assert_eq!(note.folder(), Some(folder));
    let kept = versions(&writer, pages);
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].at, t(1500));
    assert_eq!(kept[0].size, 256);
    assert_eq!(
        (kept[0].ai_app.as_deref(), kept[0].ai_model.as_deref()),
        (None, None)
    );
    assert!(block_on(writer.spaces_changed_by_ai()).unwrap().is_empty());
    drop(writer);

    let conn = Connection::open(&path).unwrap();
    let v: u32 = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(v as usize, MIGRATIONS.len());
    let (stored, image): (Vec<u8>, String) = conn
        .query_row(
            "SELECT body, image FROM note_version JOIN note_version_image USING (version)",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(stored, body, "the version's body is untouched");
    assert_eq!(image, "ab".repeat(32));
    // The new columns refuse what the model never writes.
    assert!(
        conn.execute("UPDATE folder SET shared_with_ai = 2", [])
            .is_err()
    );
    assert!(
        conn.execute(
            "UPDATE note_version SET ai_model = 'x' WHERE ai_app IS NULL",
            []
        )
        .is_err()
    );
}
