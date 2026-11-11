# Architecture

Focus is a desktop notes app for Windows, written in Rust on GPUI. This document describes how the code works now. Read it before you change a subsystem, and edit it in the same pull request when your change makes a sentence here false.

`ROADMAP.md` holds the plan and what the product is. The records under `docs/decisions/` hold the reasons for the choices that are costly to reverse.

## The workspace has three crates

| Crate | Owns | Depends on |
|---|---|---|
| `crates/focus-model` | The pure domain: every record type, the edit rules, undo, the timer, and `Library`, the single owner of app state | `uuid` |
| `crates/focus-store` | The SQLite file: migrations, loading, and the one writer thread | `focus-model`, `rusqlite` (bundled SQLite), `async-channel` |
| `crates/focus` | The GPUI binary: the window, the four pages, the editor, and the check levers | both crates above, `gpui`, `serde_json`, `unicode-segmentation`, `windows`, `windows-registry` |

The crate boundaries enforce the layering. `focus-model` has no GPUI and no SQLite, so its tests run every rule against `Library<Vec<Vec<Change>>>` with no window and no file. No `rusqlite` type crosses the boundary of `focus-store`, so the app cannot open a connection. Every module of `focus-model` and `focus-store` is private, and each `lib.rs` re-exports the public names.

GPUI comes from `gpui-pre =0.3.10`, a pinned weekly snapshot of Zed's main branch. Every dependency of the crates under `crates/` is pinned with `=`.

The `spikes/` crates are six throwaway test apps that measured GPUI before the app was built. Nothing depends on them, and their own dependencies are not all pinned. Two still give baselines: `a-window` is the empty GPUI window that `scripts/measure-startup.ps1` can time, and `f-storage` is the raw SQLite benchmark.

**One platform module.** Every Windows API call is in `crates/focus/src/platform.rs`: the data folder, the fonts and icon glyphs, local time, the chime's playback, and the toast. The rest of the code stays portable.

## Data model

All record types are in `focus-model`. Their fields are private. Each type that the store loads has a `from_stored` constructor that checks every invariant, so a bad row fails at the store boundary and the rest of the code trusts the types.

### Identity and time

- `Id<K>` is a UUIDv7 typed by its kind. The aliases are `SpaceId`, `BlockId`, `BoxId`, `StrokeId`, `TaskId`, `SessionId`, `LinkId`, and `TagId`. A `TaskId` cannot be passed where a `SpaceId` belongs, and a `compile_fail` doctest proves it.
- The model creates ids. The UI never waits on the database for one.
- `Timestamp` is UTC Unix milliseconds. Every verb takes `now` as an argument, so the model never reads a clock.
- `Day` is a calendar date with no time zone, stored as days since 1970-01-01. The app asks the platform module for today's local date and passes it in.

### Spaces

A `Space` has a `Layout` (`Pages` or `Canvas`), an optional `Title`, a `Lifecycle` (`Active` or `Trashed { at }`), and three times: created, updated, and last opened.

- The layout is a constructor argument with no setter. A database trigger also refuses a layout change. See [decision 0003](decisions/0003-space-layout-fixed-at-creation.md).
- A `Title` is trimmed, non-empty, and one line. An untitled Space stores no title. The app shows "Untitled" without storing that word.
- A Space is never deleted. Trashing sets `Trashed`, and restoring clears it.
- `last_used` is the later of the opened and updated times. `Library::recent` orders by it.

### Blocks and marks

A document is an ordered list of blocks. A `Block` has an id, its Space, an `OrderKey`, a `BlockKind`, its text, its `Marks`, an optional text box, and an optional creation time.

| Kind | Notes |
|---|---|
| `Paragraph` | The default |
| `Heading(One, Two, Three)` | `Enter` in a heading starts a paragraph |
| `Bulleted`, `Numbered` | Flat lists. Numbers are derived by `Document::markers`, never stored |
| `Check { done }` | A checklist line. It can be tracked as a task |
| `Code` | The only kind whose text holds `'\n'`. It has no marks |

- `Mark` is `Bold`, `Italic`, or `Code`. `Marks` holds runs of `(length, MarkSet)` that tile the text, with boundaries on char boundaries. Every mutator ends in `normalize()`. The stored form is readable tokens such as `b0-5 i3-9 c12-15`, with byte offsets.
- `OrderKey` is a fractional key compared byte by byte, as SQLite compares BLOBs. An insert between two blocks writes one row. Keys are never empty and never end in `0x00`.
- Block ids are stable through edits, because ink anchors and tracked tasks name blocks. A split keeps the id on the first part. `Enter` at offset 0 of a non-empty block inserts the new block before it. A merge or a delete across blocks keeps the first block's id and kind.
- `created_at` is when the block's text began. A block that goes from empty to holding text takes the time of that edit. A blank block that takes the text of a block merged into it takes that block's time. Nothing else changes it. A block stored before the column existed has `None`. Empty means no text once trimmed (`Block::has_text`).
- `Rev` is a counter per document that changes whenever a block's content changes, undo included. The editor's layout cache compares it.

### Documents

`Document` holds one Space's blocks, strokes, and on a canvas its text boxes and saved `Viewport`. It is built for a layout by `Document::pages` or `Document::canvas`.

- A Pages document is never empty. With no stored blocks it holds one unsaved empty paragraph, which the first edit persists. Opening a Space writes no block. It saves the Space's `opened_at` and the UI state.
- A canvas document may hold no blocks, and then it has no text position. `Document::start`, `end`, and `from_utf16` return `Option` for that reason.
- `Point` is a block id and a byte offset on a char boundary. `Selection` is an anchor and a head. `Selected` is what a view has selected: `Nothing`, `Text(Selection)`, or `Objects { boxes, strokes }`.
- `Document::clamp_selected` validates every incoming position. Every `Library` verb runs its inputs through it.
- The IME sees a document, or on a canvas the caret's box, as one UTF-16 string with blocks joined by `'\n'`. `Document::to_utf16` and `from_utf16` are the only conversions.

### Text boxes

On a canvas every block belongs to one `TextBox`, which has an origin, a width, and a paint order `seq`. See [decision 0006](decisions/0006-text-box-holds-many-blocks.md).

- Canvas units are page units. One unit is one CSS px at 96 dpi.
- Each box's blocks are one contiguous, non-empty run in the Space's block order. `Tx::insert_after` and `Tx::insert_before` copy the box of the block they insert beside, so a split stays in its box.
- A box's height comes from its text and is not stored. A new box is 320 units wide. A resize is clamped to 80 to 1,600 units.
- A box whose text becomes empty stays while it holds the caret. When the caret leaves, `Edit::RemoveEmptyBox` removes it.
- The canvas reaches 1,000,000 units from its origin in each direction.

### Strokes and ink anchors

A `Stroke` has a width (`Fine` 1.5, `Medium` 3, `Bold` 6 page units), a colour (`Ink`, `Red`, `Blue`, `Green`), a paint order `seq`, points, and an `InkAnchor`. The points are simplified once when the pen lifts and are stored relative to the anchor's origin. See [decision 0005](decisions/0005-ink-anchors-to-text.md).

| Anchor | Used on | Resolves to |
|---|---|---|
| `Text { block, at }` | Pages, and a text box's text on a canvas | The caret position of byte `at`: x at its leading edge, y at the top of its row |
| `Margin { block, at }` | Pages only | The left edge of the sheet's text area, and the top of the row that holds `at` |
| `Canvas { origin }` | A canvas only | An absolute canvas point |

- `seq` is not unique. The pieces of an erased stroke share its `seq`, and strokes with one `seq` paint in id order. Do not add a unique index on it.
- Anchors move with the text. `Tx` shifts `at` on insert and delete, moves anchors between blocks on split and merge, and records every moved stroke in the edit's batch and undo step.
- Deleting text never deletes ink. An anchor inside a deleted range moves to the deletion point. Only the erasers, `Delete` on a pick, and undo or redo remove strokes.
- Removing a text box turns each `Text` stroke on it that is not also picked into a `Canvas` stroke at the place it resolves to, in the same step.
- The model rejects a `Margin` stroke in a canvas document and a `Canvas` stroke in a Pages document.
- `InkColor::Ink` paints in the theme's text colour, so default ink reads in light and dark.

### Tasks and tracked lines

A `Task` has a title, an optional done time, an optional due `Day`, an optional `Line`, and created, updated, and deleted times. Tasks list in creation order.

A `Line` names the checklist block a task was promoted from, with a `joined` flag. A task is joined while that block exists, is a `Check` block, and the task is not deleted. See [decision 0007](decisions/0007-tracked-line-block-is-the-source.md).

- While a task is joined, the block is the record. The task's title is the block's text exactly, and its done state is the block's done flag. `Library` updates the task in the same batch as the block. This is the mirror.
- At most one live task owns a given block. `Library` keeps an index from block to task, and the store has a partial unique index.
- A task outlives its line. When the block goes or stops being a checklist line, `joined` becomes false and the task keeps its last title and done state. When the block comes back as a checklist line, by undo or by a new edit, the task joins again and the block's state wins.
- Promoting a line changes no block, so it is not an undo step in the Space. It creates the task and a `Link` to the Space.
- Checking or renaming a joined task from outside its Space is an edit of its block through `Library::edit`, so it is an undo step in that Space.
- `done_at` is set when a task goes from open to done and kept while it stays done.
- Deleting a task sets `deleted_at` and unjoins it. `restore_task` clears it and rejoins the line when no other live task owns the line. When another live task owns the line, the restored task drops its line and keeps its title and links.
- A task typed on the Tasks page has a trimmed, non-blank title. A task whose title is empty shows as "Untitled task". That text is stored in one case only: a restored task that drops its line and has a blank title gets "Untitled task" as its title.

### Links

A `Link` points from a task or a session (`LinkFrom`) to a Space. A task or session links to a Space at most once. A link names the original Space, never a copy. A link may point at a trashed Space, and the app then offers to restore it. Removing a session removes its links in the same batch.

### Focus sessions and the timer

A `FocusSession` is one stretch of focused work: a `Mode` (`Pomodoro`, `Stopwatch`, `Countdown`), an optional task, a start time, focused milliseconds with pauses left out, and an optional end with its `Ending` (`Completed` or `Stopped`). A Pomodoro focus interval is one session. Breaks are not sessions.

`Timer` is a pure state machine over wall-clock time. The app calls its verbs with the clock's time and renders the result.

| State | Entered by | Left by |
|---|---|---|
| `Idle` | Launch with nothing running, Stop, Reset, a countdown running out | Start |
| `Running { interval, since, banked_ms, length_ms }` | Start, Resume, Start next | Pause, Stop, Reset, or its length reached |
| `Paused { interval, banked_ms, length_ms }` | Pause | Resume, Stop, Reset |
| `Waiting { next }` | A Pomodoro focus interval or break running out | Start next, Stop, Reset |

- `Interval` is `Focus(SessionId)`, `ShortBreak`, or `LongBreak`, so a focus interval always names its one open session and a break never has one.
- Elapsed time is `banked_ms + (now - since)`. A tick only repaints and checks the end. A minimized window, a sleeping PC, and a closed app stop ticks and never stop the clock.
- Every verb calls `catch_up(now)` first. An interval that ran out while nobody looked ends at its planned time, with `Completed` and its full length.
- The timer's time is `max(now, high_water)`. A clock moved back stops the shown time until the clock passes `high_water` again.
- At most one session is open. It is the one the timer's focus interval names.
- Stop in a focus interval closes the session as `Stopped`. A stopped session under one second (`SHORTEST_SESSION_MS`) is removed with its links. Reset removes the session with no history entry.
- Stop always starts the Pomodoro count again, in a focus interval, a break, or `Waiting`. Reset keeps the count.
- `Picks` is the task and Spaces that "Working on" names. A change during a focus interval rewrites the open session's task and links in the same batch.
- The timer's verbs return effects. `Library` turns them into session and link records and persists them with the timer in one batch. A `Library` timer verb returns `Chime::Ring` or `Chime::Quiet`.
- Only a transition writes the timer row. A tick that changes nothing writes nothing.
- `Library::open` repairs what a hand-edited file could leave. An open session that the timer does not name closes as `Stopped`. A timer that names a missing or closed session goes to `Idle`. Then it catches up, with no chime.

### Prefs and UI state

- `Prefs` is one record: focus, short break, and long break lengths in minutes (defaults 25, 5, 15, each 1 to 180), long break every n intervals (default 4, from 2 to 12), the countdown length (default 10, from 1 to 600), sound on, and notification off. A change applies from the next interval.
- `UiState` holds the page, the open Space, and the Tasks view. It is `Copy` and is rewritten on every navigation. `Page::ALL` is the only list of pages, and the rail, the `Ctrl+1` to `Ctrl+4` bindings, and the stored page name derive from it.
- The capture draft, the unsent text of Home's capture box, is a `String` beside `UiState` with its own change, so navigation does not rewrite it.

### The Inbox and captures

The Inbox is one Pages Space with the fixed id `SpaceId::INBOX`. See [decision 0008](decisions/0008-inbox-is-a-space-with-a-fixed-id.md).

- Migration 6 inserts its row. `trash_space` and `rename_space` do nothing for it, and two triggers refuse to trash, rename, or delete it.
- `Library::active()` and `recent` leave it out. Each list draws it on its own or omits it. `display_title` in the app is the one place that says "Inbox".
- A capture is a maximal run of neighbouring Inbox blocks that have text and share one `created_at`. A block with no time is a capture on its own. `Document::capture_at` is the one function that answers this, and everything else asks it.
- `Library::capture` appends one `Paragraph` block per non-blank line, all with `created_at = now`, as one undo step in the Inbox. When the Inbox ends in an empty paragraph, the first line fills that paragraph, which keeps its id. Markdown shortcuts do not run.
- Two captures made in the same millisecond would join. A person cannot do that. Replay steps that share an `at` can, so the checks give each capture its own `at`.

## The Library

`Library<P: Persist>` is the single owner of the state the UI renders: Spaces, `UiState`, loaded documents with their undo histories, tasks, links, sessions, the timer, the prefs, and the capture draft. The app holds one `Library<Writer>` in a GPUI entity.

### One verb, one batch

Each verb changes memory and hands every changed record to the sink as one `Vec<Change>` before it returns. A caller cannot change state without saving it. A verb that changes nothing persists nothing.

- A `Change` is always a full record, or a removal that names an id. Applying the last change per record reaches the same rows as applying all of them, which is what lets the writer coalesce.
- `Persist::persist` is called once per verb and never with an empty batch. The store commits a batch whole or not at all, so a split, a move of a capture, or a timer transition never reaches the disk half applied.
- `Persist::commit_now` asks for what was persisted so far to be committed without waiting for the autosave window. `capture` calls it.

| Group | Verbs |
|---|---|
| Spaces and navigation | `create_space`, `rename_space`, `trash_space`, `restore_space`, `open_space`, `navigate`, `set_tasks_view` |
| Documents | `attach_document`, `edit`, `undo`, `redo`, `set_view` |
| Tasks | `add_task`, `rename_task`, `set_task_done`, `set_due`, `delete_task`, `restore_task`, `promote_line`, `link_task`, `unlink_task` |
| Timer | `start_timer`, `pause_timer`, `resume_timer`, `stop_timer`, `reset_timer`, `start_next`, `tick`, `set_timer_mode`, `set_picks`, `focus_on_task`, `set_prefs` |
| Captures | `capture`, `move_capture`, `capture_to_task`, `delete_capture`, `set_capture_draft` |

`Library` keeps one invariant across records. `ui.open_space` names an active Space or is `None`. Going to Spaces while Spaces already shows an open Space closes it, which brings back the list.

### Edits go through Tx

`Library::edit(space, at, edit, now)` applies one `Edit` at what the view has selected and returns what is selected afterwards.

- `Edit` is one user intent. The text edits are `Insert`, `Delete`, `Break`, `BackspaceAtStart`, `SetKind`, `ToggleMark`, and `ToggleDone`, and they need `Selected::Text`. The stroke edits are `AddStroke`, `RemoveStrokes`, `ReplaceStrokes`, and `CutStrokes`. The canvas edits are `AddBox`, `ResizeBox`, `RemoveObjects`, `MoveObjects`, and `RemoveEmptyBox`.
- The view turns geometry, graphemes, and words into explicit ranges. The model decides what an intent does to blocks.
- `Tx` in `document/tx.rs` is the only way to change a document. It records each block, stroke, and box the first time it is touched, and `Tx::finish` keeps only the records that really changed. A record cannot change without being persisted and undoable.
- `Tx::finish` panics in every build when a transaction breaks a box's run of blocks or leaves a Pages document with no block.
- Text that contains `'\n'` enters a non-code block through one rule. Each `'\n'` starts a new block that continues the kind as `Enter` would. Paste, a merge of a code block's text, and `SetKind` away from `Code` all use it.
- A Markdown shortcut fires after one typed character in a `Paragraph` when the text before the caret is exactly `# `, `## `, `### `, `- `, `1. `, `[] `, `[ ] `, or three backticks. It is a second batch and a second undo step. Paste and IME composition never fire one.
- For edits that depend on layout, the view supplies every resolved place and the model checks that the list names exactly the strokes that need one. `RemoveObjects` takes a `StrokeOrigin` for each unpicked stroke on a removed box. `MoveObjects` takes a `StrokePlacement` for each picked stroke on text that stays. A missing, extra, or repeated entry rejects the edit.
- `changes()` in `library.rs` is the one place document records become a batch. It also runs the tracked-line mirror for every changed block, so the task rows are in the same batch.

### Undo history

Undo restores records. It does not invert operations. A step holds the before-state of every block, stroke, and box its edits changed. Applying a step through a `Tx` captures the states it overwrites, and those become the step for the other direction. One path serves undo and redo, and redo brings back the original ids.

| Is a step | Is not a step |
|---|---|
| A run of typing, composition, or single-character deletes that joins by the rule below | The viewport of a canvas |
| `Enter`, a paste, a cut, a mark, a kind change, a Markdown shortcut | Promoting a line to a task, and every other change made on the Tasks page to an unjoined task |
| One pen stroke, one eraser drag, one lasso move | An edit that leaves every record as it was, such as a cancelled IME composition |
| Adding a box with its first text, and a move, resize, or delete of a pick | The arrival of a moved capture in its target Space |
| A capture, and the removal of a capture from the Inbox | Timer, prefs, navigation, and Space changes |
| Checking or renaming a joined task from the Tasks page, as a step in its Space | |

- Typing joins the open step when the class matches, the edit starts at the caret the last one left, less than 1 s has passed, and it is not whitespace typed right after a word. "hello world" is two steps.
- Each step stores the `Selected` before and after it. Undo of a group move leaves those objects picked.
- An empty box's removal joins the step that emptied the box when that step is still the latest.
- A capture that arrives in a Space empties that Space's undo and redo history. `Ctrl+Z` in the Inbox brings a moved capture back and leaves the copy where it is.
- History is per Space, holds 500 steps, lives in memory, and is empty after a restart. Any new edit clears redo.

### NeedsDocument and the load-and-retry queue

`Library` holds a document only once its Space was opened or needed. A document loads at most once per session and is never evicted.

- A verb that needs a document that is not in memory changes nothing and says which Space it needs. `set_task_done`, `rename_task`, and `restore_task` return `NeedsDocument(space)`. `move_capture` returns `MoveError::NeedsDocument(space)`.
- The caller loads the document through `Writer::load_document`, attaches it with `attach_document`, and calls the verb again. The second call looks its target up again by id, so it acts on what is there then.
- `attach_document` ignores a document for a Space already in memory, because memory is newer. It checks each tracked block against its task and repairs a difference in one batch.
- `crates/focus/src/loads.rs` holds the one `load` function and `LoadQueue<V>`. Verbs wait behind one load per Space. A later verb replaces an earlier one that sets the same thing, under every Space's load. So two clicks during a load cannot act twice, and the last Space picked for a capture wins. The Tasks page holds a queue of `LineVerb`s, and the Spaces page holds the queue of `MoveCapture`s.
- A load counts as done only when the document is in memory afterwards.
- `capture` never waits for a document, because the store reads the Inbox's document on every launch. When that read failed, `capture` returns `Captured::NoInbox`, and Home loads the Inbox and captures again.

## Storage

### One SQLite file

The database is `focus.db` in `%APPDATA%\Focus`. `--data-dir` replaces the folder. See [decision 0001](decisions/0001-sqlite-wal-one-writer-thread.md).

`open` sets, in order: a zero busy timeout, `locking_mode=EXCLUSIVE`, `journal_mode=WAL`, `synchronous=NORMAL`, and `foreign_keys=ON`. With exclusive locking a second Focus process fails its first read, which maps to `OpenError::InUse`.

| Table | Holds |
|---|---|
| `space` | One row per Space. Triggers fix `layout` and protect the Inbox row |
| `ui_state` | One row: page, open Space, Tasks view, capture draft |
| `block` | One row per block, indexed by `(space, ord)`. Triggers fix `space` and `textbox` |
| `stroke` | One row per stroke. Points are little-endian `f32` pairs in a BLOB |
| `textbox`, `canvas_view` | A canvas's boxes and its saved viewport |
| `task`, `session`, `link` | Tasks, focus sessions, and links, with partial unique indexes |
| `timer`, `timer_pick`, `prefs` | One timer row with its picked Spaces, and one prefs row |

Every table is `STRICT`. Every id is a 16-byte BLOB. Every time is milliseconds since the epoch. Child rows use deferred foreign keys, so a batch may apply its rows in any order that the unique indexes allow.

Writes are upserts with `INSERT ... ON CONFLICT(id) DO UPDATE`. Fixed columns such as `layout` and `block.space` appear in the insert and never in the update. Do not use `INSERT OR REPLACE`, because it bypasses the triggers.

### Migrations and their fixtures

- `MIGRATIONS` in `migrate.rs` is one append-only list of SQL files under `crates/focus-store/migrations/`. Version `N` means the first `N` entries have run. The version is `PRAGMA user_version`.
- Each step runs in its own `BEGIN IMMEDIATE` transaction that also sets the version, so a crash mid-step leaves the previous version intact.
- A file with a newer version returns `OpenError::TooNew` and is left untouched. A file at version 0 that already holds tables is `Corrupt`.
- Migrations do not use `IF NOT EXISTS`, so they cannot hide drift.
- `crates/focus-store/fixtures/v{N}.sql` is a frozen file of version `N` with data in it. The tests check that each fixture's schema equals what `MIGRATIONS[..N]` builds, so editing a shipped migration fails the tests. They then open every fixture, migrate it to the latest version, and compare the snapshot with an expected one written in the test.
- To change the schema, add `000N_name.sql`, add `fixtures/vN.sql`, and add the expected snapshot for it in `migrate.rs`. `.gitattributes` keeps `.sql` files on LF line endings, because the fixture check compares schema text.
- To rebuild a table, rename the old table away and create the new one under its real name, as migration 4 does for `stroke`. Renaming a new table into place stores a quoted `CREATE TABLE "name"` in the schema, which fails the fixture's check of the schema text.

### The single writer thread

`focus_store::start(path)` spawns one thread and returns at once. The thread opens the file, migrates it, loads the `Snapshot`, checkpoints once, and then owns every write. The connection never leaves that thread. The app calls `Starting::wait()` inside GPUI's run callback, after GPUI's own setup, so the load overlaps that setup.

`Writer` is the handle. Sending never blocks the UI.

| Message | Effect |
|---|---|
| `Changes(Vec<Change>)` | One verb's batch enters `pending` whole |
| `CommitNow` | Commit what is pending at once. Nobody waits for the result |
| `Flush(reply)` | Commit everything sent before it, then reply. Only the quit path calls it |
| `Load { space, layout, reply }` | Read one Space's document. Served in channel order, so it sees every batch sent before it |

`Writer::next_event` yields `SaveFailing`, `SaveRecovered`, and `Stopped`. When the last `Writer` clone drops, the thread commits what is pending and closes the file before the drop returns.

### The autosave window and commit now

- `AUTOSAVE_WINDOW` is 100 ms. The first change into an empty batch sets a deadline of now plus the window. Later changes never move it, so steady typing cannot postpone a save.
- Pending changes are keyed by record and the last write wins. A remove and a restore of one record in one window coalesce to the restore. Typing in a block that holds anchored strokes rewrites those strokes on each keystroke, and the store sees about one write per record per window.
- When the deadline passes, the thread drains the channel and commits the whole batch in one `BEGIN IMMEDIATE` transaction.
- `CommitNow` runs the same commit path at once. While a commit is failing it does nothing, so the retry keeps its backoff.
- On a failed commit the thread rolls back, keeps the batch, emits `SaveFailing` once, and retries after 1 s, doubling to 30 s. The shell shows a banner until `SaveRecovered`.
- While nothing is pending and the WAL is checkpointed, the thread blocks with no timer, so an idle app has no storage wakeups.

### Commit ordering tiers

Unique indexes check each statement at once, unlike the deferred foreign keys. So a commit applies every row that releases a unique slot before any row that claims one. Within a tier, rows apply in key order.

| Tier | Changes | Why |
|---|---|---|
| 0 | `LinkRemoved`, `SessionRemoved` | A removed link frees its `(task, space)` or `(session, space)` pair for a replacement with another id. A removed session frees the open slot for `session_one_open` |
| 1 | A `Task` that is deleted or has no line, and a closed `Session` | They release a line for `task_line_once` and the open slot for `session_one_open` |
| 2 | `Timer`, and an open `Session` | The next session claims the open slot after the last one closed |
| 3 | Everything else | In key order: `Ui`, Spaces, text boxes, blocks, strokes, views, tasks, links, prefs, the draft |

In tier 3 a text box sorts before the blocks that name it, which the same-Space trigger on `block.textbox` needs. `order_tests.rs` covers each pair with ids in both orders.

### WAL checkpoints

The WAL is copied into the database file in four places:

1. As the file opens, in `open_and_load`, after the load and before the first change can arrive. A run that was killed leaves its WAL behind, and this keeps runs that are each killed early from growing it.
2. When the writer has been idle for 1 s after a commit (`IDLE`), with `wal_checkpoint(PASSIVE)`. No save waits behind this one.
3. By SQLite's own automatic checkpoint, after the commit that takes the WAL past 1,000 pages. This bounds the WAL when the writer never idles, and it runs inside that commit.
4. When the connection closes.

The first two are each followed by one small write, a rewrite of `user_version`. The first write after a checkpoint starts the WAL over and syncs its header, and this keeps that cost out of the next save.

The checkpoint at open stays in `open_and_load`. At the start of the writer's loop it delays a first save past its window.

### What a kill can lose

- A killed process loses at most the changes made in the last autosave window, plus the commit and thread scheduling time. The file opens clean, and no batch is half applied.
- A change followed by `commit_now` whose commit has ended is never lost. A capture is in the file well inside a millisecond in the common case.
- A commit can take tens of milliseconds when SQLite's automatic checkpoint lands on it.
- A normal quit loses nothing. The quit hook saves the canvas view and then calls `flush` with a 2 s timeout.
- Power loss was never tested. SQLite documents that WAL with `synchronous=NORMAL` stays consistent after power loss and can drop the last commits.

### Corrupt and damaged data

- At startup `load` parses every Space, task, session, link, the timer, the prefs, and `ui_state`. A row that does not parse is `OpenError::Corrupt` with its table and id in the reason. So is a missing Inbox, timer, prefs, or `ui_state` row.
- An `OpenError` opens a small window that states the problem and the data folder. It writes nothing.
- Documents are parsed when they load. The open Space's document loads at startup, and a bad one is `Corrupt`. Any other Space with a bad document fails only when it is opened, with `LoadError::Corrupt`.
- The Inbox's document is read on every launch. When its rows do not parse, the launch continues without it, `Snapshot::inbox_document` is `None`, and `capture` returns `NoInbox`. Home then tries the load once more and, if that fails, keeps the text in the box as the draft and shows the store's reason.
- `(space, ord)` has no unique constraint, because one undo batch can remove a block and restore another with the same key. Two stored blocks with one key are rejected on load.
- A foreign key from `stroke` to `block` has no cascade. A batch that would leave a stroke on a missing block fails to commit, and the writer would retry it forever. The model never builds such a batch, and `Tx::remove_blocks` and `Tx::remove_box` assert it.

## The app

### Startup and quit

`main` parses the arguments, starts the storage thread, and runs GPUI. Inside the run callback it sets the theme and the `Clock`, waits for the snapshot, binds keys, builds `Library::open(snapshot, writer, now)`, and opens the window.

- The window is 1040 by 680 at first and 640 by 420 at least.
- `on_window_closed` quits when the last window closes, because GPUI's Windows backend keeps running otherwise.
- The quit hook saves the open canvas's view, flushes the writer, prints any reports, and prints `clock-offset=<ms>`.

### The shell and the pages

`Shell` is the root view. It draws the title bar, the navigation rail, the current page, and the save-problem banner. It also owns the `Ticker` and the replay runner.

| Page | File | What it shows |
|---|---|---|
| Home | `home.rs` | The capture box, a status line with the Open Inbox link and Start Focus, up to six recent Spaces, and up to eight of today's tasks |
| Spaces | `spaces.rs` | The Inbox's pinned row, the list of Spaces, and the Trash. An open Space takes the list's place, with its editor and the Linked panel |
| Focus | `focus_page.rs` | The time, the mode, the buttons, "Working on", the settings menu, and the session history |
| Tasks | `tasks.rs` | The Today, Upcoming, and All views, the add field, and each task's row |

- `Navigate(Page)`, `ShowTask`, and `OpenLine` are app-level actions, so they work wherever focus is. `Ctrl+1` to `Ctrl+4` bind `Navigate` from `Page::ALL`.
- The title bar is drawn by the app, 32 px tall, with `WindowControlArea` cells that Windows hit-tests for drag, minimize, maximize, and close. It always says "Focus". The window title, which the taskbar shows, carries the timer.
- `Theme` is a GPUI global with a light and a dark palette. It follows the Windows setting, and `--theme light|dark` replaces that at launch.
- The Spaces list shows only while no Space is open. The fold is derived from `UiState.open_space` and adds no state.
- Fresh data opens on Home. A file in use opens on its last page and Space.
- `text_field.rs` is the one text field, single-line or multi-line. Both modes lay text out as rows through `rows.rs`, which the editor's blocks also use. The multi-line keys bind in a second key context, `TextArea`.
- `picker.rs` is the one popup picker. It lists eight rows at a time and typing narrows it.
- The Linked panel floats over the right side of an open Space, 280 px wide. It lists the live tasks that link to the Space and its ended sessions.

### Focus rules

- Home's capture box takes the keyboard focus when the window opens on Home and each time Home is shown. A click on a Home control that is not a field gives the focus back to the box.
- When another page shows, Home hands the focus back to what had it before, unless that page has already taken it.
- The Spaces page focuses the open Space's editor whenever it is shown again after another page, unless the title field has the focus.
- Every way of closing the capture menu's move picker gives the keys back to the editor. `close_capture_menu` is the one place that does it.
- On the Tasks page a rename ends on `Enter`, on a press outside its field, or on a blur. Only `Enter` and `Escape` give the focus back to the page.
- A single-line field leaves `Up` and `Down` to whatever holds it, which the picker needs.

### The editor

`DocumentEditor` in `crates/focus/src/editor/` is one GPUI entity that edits one Space, on Pages or on a canvas. See [decision 0002](decisions/0002-own-block-editor-on-gpui.md).

- It reads the document from `Library` every frame and keeps no copy. It holds the selection, the goal x for `Up` and `Down`, the typing marks, the IME composition, the layout cache, the ink cache, and the last placed `Frame`.
- Every key, mouse, and IME handler ends in one method that calls `Library::edit` and then notifies only the editor. A keystroke does not re-render the shell.
- One element, `DocumentElement`, fills the viewport and registers the single input handler every frame.
- The caret does not blink, so the editor adds no timer and no idle wakeup.
- Movement is by grapheme, by UAX-29 word with `Ctrl`, and by visual row for `Up`, `Down`, `Home`, and `End`. Rows are read in flow order, so motion crosses page breaks with no special case.
- Copy writes the selected blocks' text joined by `'\n'`, with no list markers. Paste is plain text.

**Layout.** Each block is shaped once with GPUI's `shape_text` at zoom 1. `compile_rows` copies each visual row's glyphs, advances, and decorations into a `RowInk`. `editor/painter.rs` paints the glyphs itself at the font size times the zoom. Breaks, glyph positions, and caret stops all come from that one shaping, so a zoom or a resize never changes where a line wraps. `layout::Cache` keys a shaped block by its `Rev` and its wrap width. The theme and the IME underline are applied at paint time, so neither reshapes.

**Measuring is lazy.** Shaping the whole seeded 20-page document cold takes about 82 ms, so each frame shapes what the view needs and then spends a budget on the rest. A block is `Measured`, `Stale` (shaped before, text changed since), or `Estimated` (never shaped, row count guessed from its length).

| Budget | Value | Used for |
|---|---|---|
| `MEASURE_BUDGET` | 3 ms a frame | Background shaping of unmeasured blocks in document order |
| `CHASE_BUDGET` | 8 ms a frame | Shaping toward a view the user asked for that is not measured yet, such as a cold `Ctrl+End` |
| `TESSELLATE_BUDGET` | 1 ms a frame | Making new stroke paths, at least one a frame |
| `RASTER_BUDGET` | 1 ms a frame | Rows whose glyphs were never painted at this size, at least one row a frame. A row past it paints as a bar |

A budget is checked between items, so one block or one row can overshoot it. A frame that deferred work asks for the next frame.

### Pages are a view over the block flow

A Pages Space shows A4 sheets stacked on a desk. Page breaks are not stored. See [decision 0004](decisions/0004-pages-are-a-view-on-a4.md).

- One page unit is one CSS px at 96 dpi. A sheet is 794 by 1,123 units with a 76-unit margin (20 mm), so the text area is 642 by 971 units. Sheets are 24 units apart. Only `editor/surface.rs` knows these numbers.
- `Surface::place` walks every row of every block once and breaks a block between rows when the next row does not fit. It returns a `Frame` of pieces in page units. A block cut by a break has several pieces, and every query loops over a block's pieces.
- There is no keep-with-next and no widow or orphan control, so "typing pushes one line onto the next page" stays predictable.
- `ViewMap` is the only conversion between page units and window pixels. The frame's query API takes `PagePoint` and returns `PageRect`, and only `ViewMap` makes or unwraps them, so a window point passed to the frame unconverted does not compile.
- On Pages the zoom fits the sheet to the window width in steps of 1/40, never above 1, with at least 16 px of desk on each side.
- `ScrollAnchor` is a block, a visual row, and an offset, so replacing an estimate above the view never moves the text on screen.
- **The settle rule.** The view never shows a break that an unmeasured block can still move. The frame's frontier is the first never-measured block, and the view stops there. Estimated text is never painted, and ink waits for its text the same way.
- A 28 px strip at the editor's foot shows "Page 3 of 32", from the sheet under the view's centre. In the Inbox it also shows the status of the last capture action. On a canvas it shows the zoom.

### The canvas

A Canvas Space places each text box's rows in a column at the box's origin, on a surface with no edges.

- The same editor serves both layouts. Caret, selection, typing, IME, undo, and the ink tools are scoped to one box on a canvas. Motion and `Ctrl+A` stop at the box's edges. A second `Ctrl+A` picks every box and stroke.
- The editor's selection is optional on a canvas. An empty canvas, a pending click, and a pick of objects have no caret.
- The pointer in text mode is one enum, `Pointer` in `editor/pointer.rs`:

| State | Meaning |
|---|---|
| `Idle` | Nothing in progress |
| `Pressed` | The left button is down on empty canvas and has not moved 4 px |
| `Pending` | A click on empty canvas. Typing, a paste, or a composition makes a box there |
| `Editing` | The caret is in a box |
| `Marquee` | A rectangle that picks the boxes and strokes wholly inside it |
| `Selected` | A pick of boxes and strokes, never empty |
| `Moving` | The pick follows the pointer |
| `Resizing` | A box's right edge follows the pointer |
| `Panning` | `Space` with no caret, or the middle button, drags the view |

- `Resizing` and `Panning` carry a `Rest`, so a pan or a resize returns to the caret or the pick it interrupted.
- An abandoned click makes no box. A new box's first row is centred on the click.
- The wheel scrolls, `Shift`+wheel scrolls sideways, a touchpad pans by exact pixels, and `Ctrl`+wheel or a pinch zooms around the pointer.
- Zoom steps are `2^(k/8)` for `k` from -26 to 16, from about 10.5% to 400%. Glyphs always rasterize at the step nearest the zoom, which bounds the sizes the glyph atlas holds.
- The viewport saves through `Library::set_view` 500 ms after panning or zooming stops, and when the Space closes, the window closes, or the app quits. It is not an undo step and does not move the Space's `updated_at`.
- A frame is reused while the document's revision, the count of shaped layouts, and any move or resize in progress are unchanged. A pan or zoom frame then only maps the view and culls.
- A canvas has no frontier. Every block of every box in view is shaped before the frame paints. A box out of view is placed at its estimated height until the background pass measures it.
- Below 40% zoom, text paints as bars, one per row.
- A capture moved to a canvas lands in a new box 48 units right of the rightmost box or canvas stroke, level with the topmost. Nothing already there moves.

### Ink

`Ctrl+D` toggles draw mode, which shows a toolbar with four tools, three widths, and four colours. The keyboard still edits text in draw mode.

- The pointer in draw mode on Pages is one enum, `Gesture`: idle with a tool, drawing, erasing, looping, holding a selection, or moving one. Each gesture belongs to one tool. On a canvas a lasso hands its pick to `Pointer::Selected`, so one move, delete, and undo path serves both modes.
- **Pen.** Points are collected in page units. On lift the stroke is simplified with Ramer-Douglas-Peucker at 0.4 units, anchored, and added with `Edit::AddStroke`.
- **Anchoring on lift, Pages.** If the stroke's bounds meet the text of any row on its sheet, the anchor is `Text` at the character nearest the centre of the bounds. Otherwise it is `Margin` at the first character of the nearest row. A row's line box runs from the text's left edge to its last caret stop, so blank space right of a short row counts as margin.
- **Anchoring on lift, canvas.** If the bounds meet a row of a box, the anchor is `Text` in the topmost such box. Otherwise it is `Canvas` at the stroke's first point.
- **Eraser.** It removes the parts of a stroke's centre line within its radius of the pointer's path, and the pieces replace the stroke through `Edit::CutStrokes`. The radius is 3, 6, or 12 units. The stroke eraser removes every stroke it touches, whole.
- **Lasso.** It picks strokes with at least half their points inside the loop, by the even-odd rule. On a canvas it also picks each box with at least half its area inside.
- A stroke on Pages belongs to the sheet where it started and is clipped to it. A stroke on a canvas is not clipped.
- **Painting.** Each stroke's path is tessellated once at zoom 1 and cached. Each frame culls by cached bounds and maps the visible vertices through `ViewMap`. Consecutive strokes of one colour are joined into one path. Ink paints over text and under the caret, in `seq` order.
- **On a canvas,** ink on a box's text paints with its box, and ink on the bare canvas paints over every box. Each frame counts the vertices of the visible strokes. Over `VERTEX_BUDGET`, 60,000, it paints coarse paths, simplified per zoom step, and the smallest strokes paint as dots.
- Hit tests for the erasers and the lasso always use full paths and ignore the budgets.

### Line controls and the capture menu

`editor/line_control.rs` draws small controls in the margin past a line's text column. They are painted by the editor's own element, 20 px square, 8 px past the column, centred on the line's last row.

| Control | Shown | Does |
|---|---|---|
| `Track` | On a checklist line under the pointer or the caret | Promotes the line to a task. `Ctrl+Shift+T` does the same for the caret's line |
| `Mark(task)` | On a tracked line, always | Goes to the task on the Tasks page. `Ctrl+Shift+T` there stops tracking, which deletes the task |
| `Capture` | In the Inbox only, on a capture under the pointer or the caret | Opens the capture menu |

- `line_controls` is the one place that tells the Inbox from another Space. In the Inbox a checklist line's own control sits one slot further right.
- Draw mode shows no buttons. The marks stay and have no hitbox.
- The capture menu, in `editor/capture.rs`, shows the capture's time and three actions: move it to a Space, make it a task, or delete it. While the menu or its picker is open, the button is pinned to the block that was clicked and the capture's rows are tinted.
- While the menu's picker has the focus, the menu swallows `Ctrl+D`, `Ctrl+Enter`, and `Ctrl+Shift+T`. Without that, each would bubble to the editor and act on the caret's line behind the menu. A new editor binding that acts on the caret's line needs the same treatment.
- Move calls `move_capture` through the load queue. Make a task and Delete call their verbs directly. Each looks the capture up again by its block id.
- A moved capture keeps its kinds, text, marks, done flags, and times. On Pages it goes after the last block. When the document ends in an empty paragraph and the capture starts with a paragraph, the first block fills that paragraph and keeps its id. Every other block gets a new id.
- `Tx::append_blocks` must never fill the empty paragraph with another kind. A checklist line that took the paragraph's id would rejoin a task that once tracked that block.
- After an action the foot strip says what happened for 8 seconds, with a link to the Space or the task.

### The ticker

`Ticker` in `ticker.rs` is one entity the shell holds. While the timer runs it sets one timer for 10 ms after the shown second next turns, and none otherwise. Every change of the library sets it again.

- A tick that ends nothing redraws only the Focus page and sets the window title. A tick that ends an interval notifies the library, so every page shows the end.
- The window title is the time and "Focus", such as `24:13 · Focus`. Paused adds "Paused", and `Waiting` shows "Break time" or "Back to focus".
- When a verb returns `Chime::Ring`, the ticker plays the chime if the sound is on and shows a toast if notifications are on.

### The platform module

| Function | What it does |
|---|---|
| `default_data_dir` | `%APPDATA%\Focus` |
| `local_day`, `local_time` | Convert a `Timestamp` to the local date and time with `SystemTimeToTzSpecificLocalTime`, through two hand-declared `kernel32` calls |
| `play_wav` | Plays the chime from memory with `PlaySoundW`, a hand-declared `winmm` call, asynchronously. `chime.rs` makes the samples in code: two tones, 0.8 s, 16-bit mono |
| `register_toasts`, `notify` | Register the app id `Focus.App` under `HKCU\Software\Classes\AppUserModelId` and show a toast on its own thread. A failure prints once to stderr and never holds up the window |

The two `kernel32` calls and the one `winmm` call are the app crate's only `unsafe` code. The module also holds the font names and the Segoe Fluent Icons glyph constants. Under a replay the chime and the toast are report lines and nothing plays, and the registry is left alone.

## Invariants

A reviewer can check a change against this list.

1. State changes only through a `Library` verb, and each verb persists exactly one batch of full records, or none when nothing changed. A Markdown shortcut is the one case of a second batch, and it is a second undo step. `Library::open` persists each of its repairs as its own batch.
2. A document changes only through `Tx`. Every changed block, stroke, and box is in the batch and in the undo step.
3. `focus-model` reads no clock, no time zone, and no file. Time and today's date are arguments. No `focus-model` code calls `Timestamp::now`. Only the app's `Clock` and the store's examples and tests call it.
4. A Space's layout never changes. A block's Space and text box never change.
5. `ui.open_space` names an active Space or is `None`.
6. A Pages document always has at least one block. Only a `Code` block's text contains `'\n'`, and a `Code` block has no marks.
7. On a canvas each box's blocks are one contiguous, non-empty run. In a Pages document no block has a box.
8. Every `Text` and `Margin` anchor names a block that exists. No edit path leaves a stroke on a removed block.
9. A `Margin` anchor appears only on Pages and a `Canvas` anchor only on a canvas.
10. At most one live task owns a checklist block. A joined task's title and done state equal its block's.
11. At most one session is open, and it is the one the timer's focus interval names.
12. The Inbox row always exists as an active Pages Space, and nothing trashes, renames, or deletes it.
13. A capture is whatever `Document::capture_at` says. No other code decides it.
14. Only the storage thread touches the connection. No `rusqlite` type leaves `focus-store`.
15. A shipped migration and its fixture are never edited. Schema changes are new numbered migrations.
16. A commit applies releases before claims, by the tiers above.
17. The app reads the time only through `Clock`. The one exception is the `unix-ms` of a report line or a replay step line, which `report.rs` reads from the system clock directly.
18. Every Windows API call is in `platform.rs`.
19. Page geometry and the zoom formula stay inside `editor/surface.rs`. Window pixels and page units convert only through `ViewMap`.
20. Estimated or stale layout is never painted, and neither is ink whose text is not measured.
21. Frame-time work that can grow with the document has a per-frame budget and asks for another frame when it defers.
22. A check never passes by doing nothing. A replay step that cannot run fails the replay with exit code 3.

## Verification

Run every command from the repository root on Windows, in PowerShell 7.

### Unit and store tests

- `focus-model` tests call `Library<Vec<Vec<Change>>>` and assert the state and the exact batches recorded.
- `focus-store` tests use real SQLite files: round trips, coalescing, the deadline, batch atomicity, the commit tiers, failure and recovery, a second instance, the WAL checkpoints, and every migration against its fixture.
- `crates/focus` tests cover layout, placement, the report line formats, and the replay parser.

### The replay format

`--replay <file>` feeds timed steps to the window after its first frame. Nothing goes through Windows, so a replay moves no real cursor and needs no foreground. While a replay runs, the real mouse reaches no handler. The file is a JSON list, and `at` is milliseconds after the replay starts. Steps that share an `at` run in one turn.

| Step | Runs in | Does |
|---|---|---|
| `key`, `text` | Window | A keystroke through GPUI's dispatch, or text through the input handler one character at a time |
| `hold`, `release` | Window | Press a key without releasing it, and let it go |
| `action` | Window | Dispatch an action by name, such as `editor::SelectEraser` |
| `click`, `hover`, `scroll`, `wait` | Window | Act on a probe by name and `nth`. `click` takes `clicks`, and `scroll` takes `notches` |
| `blur` | Window | Take the focus from whatever has it |
| `advance` | Window | Move the app's clock by a length such as `25m` or `-5m` |
| `stray` | Window | Send a `move`, an `exit`, or a `bounds` change as the real pointer would, which the replay must ignore |
| `quit` | Window | Quit the app |
| `down`, `move`, `up` | Editor | A pointer event at a page point, a character point, or a view point. `button` is `left` or `middle` |
| `wheel`, `touchpad`, `pinch` | Editor | A wheel turn in notches with `shift`, `ctrl`, and `over`, a pan by exact pixels, or a pinch |
| `compose`, `commit` | Editor | Call the input handler as an IME does |

- Editor steps go to the editor that is open when they run. They wait up to 2 s for an editor and up to 10 s for its first measuring pass, and fail the replay when none appears. When the window opens on a Space, the replay starts once that editor's first measuring pass settles.
- The editor leaves its own mouse handlers out while a replay runs, so a window `click` reaches only elements with their own handlers. A click on document content uses the editor's `down` and `up` steps.
- Each step prints a line with the wall clock once it has run, so a script can time a kill. A failing step prints `replay step=<n> <kind> failed: <reason>` to stderr and the app exits with code 3. An unknown action fails the same way.

`crates/focus/src/replay.rs` and `crates/focus/src/editor/replay.rs` document every field.

### Probes

A probe is an element that registers where it painted under a name and an index, such as `task-check` 0, each frame while a replay runs. A probe counts only where it is visible. A `click` or `hover` fails when something that blocks the mouse covers the probe's centre, and a `click` also fails when the probe's own listener did not hear the press. Probe names are string literals at each `probe(` and `register_probe(` call, or are returned by `Control::probe` in `editor/line_control.rs` and `Setting::probes` in `focus_page.rs`. Search for those four to list them.

### The Clock

`Clock` in `clock.rs` is the app's one reading of the time, the system clock plus an offset. `--clock-offset <ms>` sets the offset at launch, and a replay's `advance` step adds to it. The app prints `clock-offset=<ms>` on every quit, so a check that restarts passes the next launch that offset and both launches share one timeline. Lingers and the Undo button on the Tasks page run on real time, not on the `Clock`.

### Report flags

Each flag keeps values in memory and prints when the app quits. A snapshot is kept when it differs from the one before. A report can be larger than a pipe's buffer, so a script must read stdout while the app runs.

| Flag | Lines |
|---|---|
| `--report-pages` | `pages count= zoom= caret-page= view-page= anchor= head= starts=` per settled placement, then `shapes-after-settle=` |
| `--report-ink` | `ink snapshot= strokes=`, an `ink-stroke seq= anchor= block= at= sheet= origin= bounds=` line per stroke, then `ink-paint frames= deferred= first= last=`. On a canvas also `canvas-paint` per run of frames drawn the same way |
| `--report-canvas` | `canvas snapshot= view= zoom= size= pointer= boxes= caret= picked= picked-strokes= ime= marked=`, with `canvas-box` and `canvas-stroke` lines when they change |
| `--report-focus` | One snapshot line per page that changed, each followed by its detail lines. `home` has `home-recent` and `home-task`. `tasks` has `task-row` and `task-link`. `space-lines` has `line-mark`. `spaces-list` stands alone. `inbox` has `capture`, `pick`, and `pick-more`. `linked` has `linked-task` and `linked-session`. `timer` has `timer-pick`. `focus-face` stands alone. `history` has `history-day`, `history-row`, and `history-link`. A `sound` or `toast` line is kept each time one would play. Snapshots carry `unix-ms` |
| `--report-latency` | Stat lines of the form `<name> n= p50= p95= max=`: `edit-latency`, `editor-frame-ms`, `later-frame-ms`, `frame-gap-ms`, `scroll-frame-ms`, `scroll-gap-ms`, `zoom-frame-ms`, `zoom-gap-ms`, `prepare-ms`, `ink-ms`, `paint-ms`, `paint-ink-ms`, `paint-boxes-ms`, `fill-ms`. Also `measure-all`, `zoom-steps`, `canvas-fill`, `canvas-unfilled`, `text-deferred`, and the `-worst` lines |

`edit-latency` runs from an input reaching the editor to the start of the frame after the one that drew it. `editor-frame-ms` is the editor's prepaint and paint, CPU only. The `-gap-ms` lines are intervals between consecutive frames, so they span scene submission, the GPU, and presentation. Frame-time rules are judged on the gap lines.

Other launch flags are `--data-dir <path>`, `--exit-after-first-frame`, `--theme light|dark`, `--no-activate`, `--forget-inbox`, and `--slow-loads <ms>`. `--no-activate` opens the window without taking the foreground. GPUI then draws that window at about 30 frames a second, so timing runs must not use it.

Three examples in `crates/focus-store/examples/` support the checks. `seed` fills a data folder with a generated document, canvas, tasks, or Inbox. `seed --tasks` takes today's date in UTC, so near midnight its "today" can be a day off the app's local date. `dump` prints every document in a canonical form that compares with a plain diff. `check_db` opens a folder read-only and prints `integrity=ok foreign-key-problems=0 task-problems=0`.

### The check scripts

| Script | Covers | Input |
|---|---|---|
| `scripts/check.ps1` | `cargo fmt --check`, clippy with `-D warnings`, every test, and the release build | None |
| `scripts/check-ink.ps1` | The pen, anchoring, erasers, lasso, undo, a reopen, and a kill, on the seeded 20-page document | Replay |
| `scripts/check-canvas.ps1` | Pan and zoom from every input, boxes, editing in a box, ink on a canvas, picks, moves, deletes, undo, a reopen, and a kill | Replay |
| `scripts/check-tasks.ps1` | The Tasks page, links, the picker, promotion on both layouts, the mirror both ways, the Linked panel, and a restart | Replay |
| `scripts/check-focus.ps1` | Every timer mode and transition, the title, the chime and toast lines, the history, restarts, a clock moved back, a minimized window, and a frozen process | Replay, plus about a minute of real time |
| `scripts/check-slice.ps1` | One path from an empty folder: write, draw, track a line, link a task, run a Pomodoro, restart | Replay |
| `scripts/check-home.ps1` | Home, the capture box, the draft, the kill check for a capture, recent Spaces, Today, and a damaged Inbox | Replay |
| `scripts/check-inbox.ps1` | The Inbox row, the capture button and menu, moves to Pages and to a canvas, make a task, delete, undo, and the load queue | Replay |
| `scripts/compare-pages.ps1` | Pages behaves as a baseline build does, by identical reports and dumps | Replay |
| `scripts/check-pages.ps1` | Markdown shortcuts, marks, cut and paste, undo and redo, a reopen compared by screenshot, and a kill while typing | Real keyboard and mouse |
| `scripts/check-paging.ps1` | Page breaks after a reopen, a resize, and a theme change, and the caret and selection across a break | Real keyboard, mouse, and wheel |
| `scripts/check-fold.ps1` | The Spaces list folding away while a Space is open | Real keyboard and mouse |
| `scripts/measure-typing.ps1` | Typing latency on the seeded document | Real keyboard and mouse |
| `scripts/measure-ink.ps1` | Scroll frame intervals with 10,000 strokes and with a dense sheet, against a baseline build | Real wheel. `-DryRun` uses a replay and proves only that the cases run |
| `scripts/measure-canvas.ps1` | Pan, fast zoom, and fill-in on a sparse and a dense canvas | Real wheel. `-DryRun` as above |
| `scripts/measure-startup.ps1` | Launch to first frame, idle CPU, and memory of the executable given as `-Exe` | None. `-ExtraArgs` must hold `--data-dir`, and may hold `--no-activate` to leave the foreground alone |

- A replay script passes `--no-activate` and sends no input through Windows, so it can run while someone uses the PC.
- A real-input script takes the foreground and sends keys through `scripts/win.ps1`. Nobody may use the mouse or keyboard while it runs. Every input function in `win.ps1` refuses to send unless the Focus window is the foreground window.
- The measure scripts in timing mode need a quiet PC and an active window.
- `scripts/win.ps1` holds the shared helpers: window lookup, `PrintWindow` captures, guarded input, and `Resize-Window`.

### The crash suite must run alone

`crates/focus-store/tests/crash.rs` runs five kill tests. Each spawns a child that works through `Library<Writer>` and reports each step, kills it 100 times, and checks the file after each kill. `integrity_check` must be `ok`, nothing may be half applied, and everything reported more than the autosave window plus 50 ms before the kill must be there. The children write Spaces, typed text, canvas boxes and ink, tasks with a running timer, and captures that are moved and deleted. For the first four, what is stored must be a prefix of what was reported. For captures, each must be whole, and a moved one must be in exactly one of the Inbox and its target. The capture test also requires that at least nine in ten of the captures made 10 to 50 ms before a kill are stored. That rule is the only test of `commit_now` under a kill.

The timing rules are the reason for running it alone. Load on the PC delays a child's commit past the 50 ms margin, and the test then fails with nothing wrong. Inside the suite, the tasks test and the capture test take a write lock so each runs with no other kill test beside it. Outside it, run `scripts/check.ps1` with no other build, test, or check running. The suite fails intermittently when anything else builds or runs beside it.

### Standing gates

Every change keeps these green. Run each alone.

1. `scripts/check.ps1`
2. `scripts/check-ink.ps1`
3. `scripts/check-canvas.ps1`
4. `scripts/check-tasks.ps1`
5. `scripts/check-focus.ps1`
6. `scripts/check-slice.ps1`
7. `scripts/check-home.ps1`
8. `scripts/check-inbox.ps1`
9. `scripts/compare-pages.ps1 -Baseline 6ecc983`

`6ecc983` is the commit Pages is compared against. The script builds it in a separate worktree, runs the same replay on both builds, and requires identical reports and dumps. Pass the commit explicitly. The script's default, `m4-prep`, is a branch name that a fresh clone has only as `origin/m4-prep`.

`check-pages.ps1`, `check-paging.ps1`, `check-fold.ps1`, and the measure scripts are not standing gates, because they need the real mouse and keyboard. Run them in a session at the PC after a change to the editor's input, layout, or painting.

## Performance baselines

Later work is compared against these numbers. All were measured on one PC with release builds.

**The reference PC.** AMD Ryzen 7 8845HS (8 cores, 16 threads), 31 GB RAM, Radeon 780M and GeForce RTX 4060 Laptop GPUs, Windows 11 Pro 10.0.26200 on the Balanced power plan, Rust 1.97.1 with the MSVC toolchain. Display A is 1920 by 1080 at 100% and 144 Hz, a 6.9 ms frame interval. Display B is the laptop panel, 1536 by 864 at 125%.

| What | Baseline | Display | How it was measured |
|---|---|---|---|
| Empty GPUI window, launch to first frame | Median 156 ms, range 152 to 792 ms | A | `measure-startup.ps1 -Exe target/release/a-window.exe -ExtraArgs @('--data-dir', <a scratch folder>)`, 9 runs |
| Empty GPUI window, idle CPU and memory | 6 to 10 ms of CPU a second, 58 MB working set | A | The same script, 20 s idle |
| App idle CPU | The budget is within 2x of the empty window's 6 to 10 ms of CPU a second, which is under 1% of one core | A | The empty window's idle measurement in the row above |
| App launch to first frame, empty data | Median 144.8 and 148.9 ms. The budget is 250 ms | A | `measure-startup.ps1`, 7 runs a round, 2 rounds |
| App launch to first frame, 20-page document open | Median 158.9 to 159.8 ms | A | `measure-startup.ps1`, 7 runs a round, 3 rounds |
| App `main` to first frame, fresh data opening on Home | Median 162.5 to 181.8 ms | B | `measure-startup.ps1` with `--no-activate`, 9 launches a round, 5 rounds |
| Shaping the 20-page document cold, all 200 blocks | 81.0 to 84.8 ms | A | A one-off build that shaped every block on open, 6 runs |
| Keypress to next frame | The budget is 2 frames or less at p95. The text spike measured 13.0 ms at p95 at 144 Hz | A | `target/release/b-text.exe`, 262 edits. `Ctrl+Shift+P` prints the latency stats |
| Typing latency on the 20-page document | p50 2.00 to 2.24 ms, p95 4.93 to 5.20 ms | A | `measure-typing.ps1`, 300 inputs at 40 ms, 5 runs, `edit-latency` |
| Editor work per typing frame | p50 0.66 to 0.76 ms | A | The same runs, `editor-frame-ms` |
| One keystroke's commit | p50 21.3 µs, p99 109.8 µs. The budget is 1 ms at p99 | n/a | A store test timing 1,000 keystroke batches |
| A capture, from the call to committed | p50 54 to 78 µs, p99 171 to 459 µs | n/a | A store test making 200 captures, 5 runs |
| Newest text lost by a kill while typing | Median 101.8 ms, worst 137.9 ms | n/a | The typing crash test, 40 runs of 100 kills |
| Scrolling a page of ink | The budget is the refresh floor at p50 for 1,000 visible simplified strokes. The ink spike measured 6.90 ms at p50 for 1,000 strokes of 10 points | A | `target/release/c-ink.exe --bench`, one run of 120 to 600 frames |
| Scrolling a Pages document with 10,000 strokes | Frame interval p50 6.92 ms, p95 7.89 ms. The target is the ink spike's 6.93 and 9.30 ms | A | `measure-ink.ps1 -Runs 5`, `scroll-gap-ms` |
| Scrolling one sheet with 2,000 strokes | Worst frame interval 13.94 to 15.49 ms, always the first scroll frame. The rule is every frame after the opening one under 16 ms | A | `measure-ink.ps1 -Runs 5`, largest `scroll-gap-ms` |
| Panning a canvas of 200 boxes and 10,000 strokes | Frame interval p50 6.91 ms, p95 7.61 ms | A | `measure-canvas.ps1 -Runs 5`, sparse pan, `scroll-gap-ms` |
| Panning 2,000 strokes in one screen at 100% | p50 6.96 ms, p95 8.96 ms, worst 12.90 ms. The rule is under 16 ms | A | `measure-canvas.ps1 -Runs 5`, dense pan |
| Zooming fast from 400% to 10.5% and back | Worst frame interval 9.15 ms sparse, 14.10 ms dense. The rule is under 16 ms | A | `measure-canvas.ps1 -Runs 5`, largest `zoom-gap-ms` |
| A canvas view filling in after a zoom step | Slowest 57.31 ms sparse, 123.39 ms dense. The rule is 250 ms | A | `measure-canvas.ps1 -Runs 5`, `fill-ms` |
| Loading 10,000 tasks, 10,000 sessions, and 20,000 links | Median 20.6 to 23.8 ms, against 3.7 to 4.0 ms for an empty file. `Library::open` then takes 7.6 to 14.0 ms | n/a | A store test, 7 opens, 3 invocations |
| Loading an Inbox of 1,000 captures | Median 5.8 and 5.9 ms, against 3.4 and 3.5 ms empty | n/a | A temporary test timing `start(..).wait()`, 21 opens a folder |
| SQLite, 10,000 strokes in one transaction | Save 50.4 ms, load 10.7 ms, 6.7 MB | n/a | `target/release/f-storage.exe`, median of 5 rounds |

- The seeded 20-page document (`seed --document 20`, 200 blocks, about 61,000 characters) fills 32 A4 sheets.
- Typing latency and the frame intervals sit on the display's refresh. They show that frames kept up, and the `-frame-ms` lines show how much time was spare.
- Launch times vary from day to day on this PC by more than any change measured so far. Compare two builds in alternating rounds on the same day.
- The dense sheet's margin under 16 ms is thin.

## Known limits

**Platform and input**

- GPUI on Windows reports a pen as a mouse, with no pressure or tilt. A pen draws only in draw mode. No real pen was tried.
- The Japanese IME was tried by hand. Chinese and Korean IMEs were not. An IME composition that crosses a page break has a bounding box that spans the gap.
- A real touchpad pan and pinch were not tried. Replays cover both.
- `` Ctrl+` `` maps to a key that is not backtick on every keyboard layout.
- GPUI shows a new cursor at the next mouse move, so a cursor that depends on a repaint lags while the pointer is still.
- Idle CPU does not drop while the window is minimized.
- Typing straight after a normal launch on Home was not confirmed by hand. The checks prove the capture box has the app's focus in a window opened without activation.

**Editor**

- Text formatting is the eight block kinds and three marks. Lists are flat.
- The model works on char boundaries. A selection can split a grapheme, though the arrow keys and `Backspace` move by grapheme.
- One huge block is unbounded. It is cloned per undo step, reshaped per keystroke, and shaped in one go, which can take more than a frame.
- A big paste above the view pulls the view up to the first pasted block until it is measured.
- A frame that lands on text never painted before can run over 16 ms, because GPUI rasterizes each glyph the first time it is drawn at a size. The raster budget bounds this for rows, not for one row with many new glyphs.
- At the minimum window the Pages zoom is 0.45, which draws body text at 7.2 px.
- One editor per Space at a time. Two views that edit one Space are undefined.
- Undo history is lost on restart.

**Ink**

- A circled word that wraps onto two rows keeps the circle with the character nearest its centre.
- A stroke on Pages is clipped to the sheet it started on.
- Deleting text leaves its ink at the deletion point, where it can sit over other words.
- Choosing a width or a colour does not restyle a selection.
- The vertex budget is an estimate with no hysteresis. While panning far out, strokes that enter the view can turn others from paths to dots.

**Canvas**

- Boxes can overlap, with no "bring to front". There is no snapping, and a box has no border or fill.
- Text selection stays inside one box.
- A box out of view whose real height reaches into view can stay hidden for the first frames after opening.
- Canvas placement of a moved capture ignores ink drawn over a box's text.

**Tasks and Focus**

- Changes on the Tasks page are not undoable, except the 8-second Undo after a delete and a joined task's check or rename, which are steps in its Space.
- Tasks list by creation time, with no manual order. The list draws every row, so ten thousand tasks would be slow to draw.
- A task's title is plain text. A tracked line's marks do not show on the Tasks page, and renaming a joined task drops the line's marks.
- Breaks are not recorded in the history.
- A deleted task stays in the timer's picks, shown struck through, until it is cleared.
- Loading every task, session, and link at startup grows with their count.

**Inbox and captures**

- Undo of a move is per Space. Undo in the Inbox brings the capture back and leaves the copy in the target.
- Moving a capture into a Space clears that Space's undo history.
- Undo after Make it a task leaves the task, so there are two until one is deleted.
- Ink does not move with a capture. A moved tracked line leaves its task behind as an ordinary task.
- Blank lines inside a capture are dropped.
- The capture menu has no keyboard path, and the capture box does not scroll with the wheel.
- A move that settles while the Inbox is closed says nothing.
- The move picker matches titles only, so typing cannot pick among untitled Spaces.

**Storage**

- A Space cannot be deleted for good, and the Trash cannot be emptied.
- A writer that never idles waits for SQLite's automatic checkpoint inside a commit, which has taken up to 145 ms in bursts of 500 captures with no idle second between them.
- There is no backup, export, or import.
- Power loss was not tested.
