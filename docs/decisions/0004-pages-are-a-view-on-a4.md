# 0004. Pages are a view over one block flow, on A4

## Status

Accepted on 2026-11-08. Real pages in place of one continuous scroll were agreed on 2026-11-07.

## Context

A note is hard to find again in one endless scroll, so a Pages Space shows real sheets that text flows across. The question was where a page break lives. If breaks were stored, an edit near the top of a long document would rewrite the rows of every later page, and a crash could leave stored breaks that disagree with the text.

## Decision

- The stored document is one ordered flow of blocks. No page, break, or page number is stored.
- The editor's surface computes page breaks from the text and the paper size. A block breaks between visual rows, with no keep-with-next and no widow or orphan control.
- Every Pages Space uses A4, 794 by 1,123 page units, with 76-unit (20 mm) margins and a 16 px body. One page unit is one CSS px at 96 dpi.
- A narrow window changes the zoom and never the shaping, so the same text has the same breaks on every display.

## Consequences

- Reopening, resizing, changing the theme, or moving to another display never moves a break. Pagination needed no migration.
- Ink stays with its text across breaks, because an anchor names a character or a row and resolves through the placed frame.
- Counting pages needs every block measured. The editor measures lazily and holds the view back from breaks that are not final.
- The paper size, the margins, and the type are part of how every stored document looks. Changing any of them moves the breaks of every document and the place of every margin stroke, whose points are in page units from the text area's left edge.
- A second paper size or stored manual breaks would need a new column or table, a migration, and a rewrite of placement in `crates/flumen/src/editor/surface.rs`.
