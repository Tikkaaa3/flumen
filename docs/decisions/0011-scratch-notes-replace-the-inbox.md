# 0011. Scratch notes replace the Inbox, Home, and the Spaces page

## Status

Accepted on 2026-11-17, in M11b. Supersedes 0008.

## Context

Flumen 2.0 keeps every note one click away in the notes bar, and turns a thought into its own note in one step. 0008 kept quick captures as runs of blocks in one fixed Inbox Space, filed later from Home or the **Spaces** page. With a notes bar, a Scratch button, and names taken from a note's first line, a capture no longer needs a place of its own.

## Decision

- A thought is a scratch note: a note page tagged `scratch`, named after its first line. **Scratch**, `Ctrl+1`, `Ctrl+N`, a start with no tabs, and every `Enter` in the companion's popup make one. The **Scratch** filter in the notes bar is the inbox.
- A note no one named follows its first line (`space.auto_title`, migration 12). Renaming fixes the name and takes the `scratch` tag off, as another tag does. A scratch note left empty is removed, not trashed, when its tab closes and when the app quits.
- Home, the **Spaces** page, the Inbox's row, and the Inbox's capture flow are gone from the app. A stored `home` page opens on the tabs. Nothing in the app opens, searches, or lists the Inbox.
- The Inbox's row, its document, and the model's capture verbs stay until M19, so its migration can read them. The editor's capture menu, which only an open Inbox showed, stays with them.
- M19's one 1.0-to-2.0 migration moves each Inbox capture into its own scratch note, with its creation time, its ink, and its images, then drops the Inbox row and the triggers that guard it. It folds in migration 12.

## Consequences

- A thought saved from the companion is a note at once, with no filing step, and the notes bar lists it.
- A note's name can change as its first line changes, so a search for an unnamed note's title follows its text.
- Removing a note for good is new: `Change::SpaceRemoved` deletes its row, and its blocks go in the same batch. Only an empty scratch note that nothing links or picks is ever removed.
- Until M19 the file still holds the Inbox, and the store still loads its document at every start.
