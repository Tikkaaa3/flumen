# 0007. A tracked checklist line's block is the source of truth

## Status

Accepted on 2026-11-09.

## Context

A checklist line in a Space can become a task on the Tasks page. Checking it in either place must check it in both, and the two must never drift into unsynchronized copies. The line is text in a document with undo, marks, and ink. The task is a row with a due date and links, listed on a page that may show while the line's document is not in memory.

## Decision

- A promoted line has two records: its `Check` block and a `Task` whose `Line` names the block.
- While the task is joined, the block is the record. The task's title is the block's text, and its done state is the block's done flag.
- The task is a mirror. `Library` updates it at the one place it turns document records into a batch, so the task row and the block row are in the same batch.
- A change made from the Tasks page to a joined task is an edit of the block. When the document is not in memory, the verb returns `NeedsDocument`, and the caller loads the document and calls the verb again.
- Joined is a rule of state: the block exists, is a checklist line, and the task is not deleted. A task outlives its line and keeps its last title. A line that comes back joins again, and the block wins.
- At most one live task owns a block, enforced by the partial unique index `task_line_once`.

## Consequences

- The Tasks page lists tracked tasks without loading any document, because the mirror holds the title and done state.
- A check made from the Tasks page is an ordinary undo step in the line's Space.
- Every caller that changes a joined task must handle `NeedsDocument`. The load queue in `crates/flumen/src/loads.rs` exists for this.
- `check_db` verifies the mirror in SQL, and attaching a document repairs any difference.
- The Tasks page shows the line's text without its marks.
- Reversing this, to the task as the source or to one shared record, means migrating every task that has a line and rewriting the mirror, the callers of the load queue, and the rule that the writer releases a line before another task claims it.
