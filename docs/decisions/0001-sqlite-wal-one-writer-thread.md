# 0001. SQLite in WAL mode with one writer thread

## Status

Accepted on 2026-11-07.

## Context

Flumen keeps everything on the local disk, with no account and no server. Notes must survive a crash, and saving must never make typing wait. A storage spike (`spikes/f-storage`) saved a Space with 10,000 strokes to SQLite and killed the writing process 100 times at random moments. Every kill left a database that passed `PRAGMA integrity_check`, with no transaction half applied and no reported commit lost. With `synchronous=NORMAL` one small commit took 0.017 ms at p50, against 1.08 ms with `synchronous=FULL`.

## Decision

- All data lives in one SQLite file, `flumen.db`, opened in WAL mode with `synchronous=NORMAL`, `foreign_keys=ON`, and `locking_mode=EXCLUSIVE`.
- One storage thread owns the connection. The UI sends it batches of full records and never waits for a write.
- A batch is one `Library` verb's changes, and it commits whole or not at all. Pending changes coalesce by record inside a 100 ms autosave window.
- Records are stored one per row: one row per block, per stroke, per task. A stroke's points are a BLOB of little-endian `f32` pairs.
- The schema changes only through numbered, append-only migrations, each frozen by a fixture.

## Consequences

- A killed process loses at most the last autosave window. A power loss can also drop the last commits, which `synchronous=NORMAL` allows. We accept that for commits about 60 times cheaper.
- Exclusive locking makes a second Flumen process fail to open the file, so two processes cannot overwrite each other. It also means no other tool can read the file while Flumen runs.
- Unique indexes are checked per statement, so the writer orders each commit in tiers. A new record kind with a unique index must find its tier.
- The writer checkpoints the WAL itself, when idle and as the file opens.
- Reversing this means migrating every user's file to another format and rewriting `flumen-store`. The `Persist` trait is the seam, since `flumen-model` and the app know only batches of `Change`.
