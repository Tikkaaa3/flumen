# 0008. The Inbox is one Space with a fixed id, and a capture is a run of blocks

## Status

Superseded on 2026-11-17 by [0011](0011-scratch-notes-replace-the-inbox.md): scratch notes replace the Inbox in Flumen 2.0. Accepted on 2026-11-11. That the Inbox replaces a separate Scratchpad was agreed on 2026-11-07.

## Context

Quick capture must put a thought on disk in one step, with no title, tag, or target. The captures then need a place where a person can file them later or leave them. A separate table of capture rows would need its own list, editor, undo, and ink. The Pages editor already has all of them, and a person can also use the Inbox as a scratchpad.

## Decision

- The Inbox is one row in `space` with the id `SpaceId::INBOX`, which the code knows as a constant. Migration 6 inserts it as an active Pages Space.
- Being the Inbox is a property of the id, not a flag. Triggers refuse to trash, rename, or delete the row, and the store treats a file without it as corrupt.
- Every block records the time its text began, in `block.created_at`.
- A capture is a maximal run of neighbouring Inbox blocks that have text and share one creation time. `Document::capture_at` is the only definition.
- Capturing, moving, making a task, and deleting are `Library` verbs that each build one batch. The Inbox's document is loaded on every launch, and a capture commits without waiting for the autosave window.

## Consequences

- The Inbox needs no storage or editor of its own. Opening, editing, ink, undo, and tracked lines work as in any Pages Space.
- A capture has no id. An action names any block of it and looks the run up again each time, so it acts on what the capture is then.
- Editing can change what counts as one capture. Merging lines joins captures, and a block stored before the column existed has no time and is a capture on its own.
- `block.created_at` is written on insert and on update, in every Space.
- Every list of Spaces has to leave the Inbox out or draw it on its own.
- Reversing this, to captures as their own records, means a migration that turns each run into a row and decides what happens to ink and tracked lines in the Inbox.
