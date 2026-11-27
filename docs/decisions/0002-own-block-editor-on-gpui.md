# 0002. Our own block editor on GPUI

## Status

Accepted on 2026-11-07.

## Context

Writing in a Space must feel like paper that formats itself. Bold shows as bold, with no visible markup. The text also has to sit on fixed-size pages and inside canvas text boxes, and ink has to follow single characters. The editors in `gpui-component` 0.8.1 store one plain string and style it only through a syntax highlighter, so marks would have to stay visible as Markdown. A text spike (`spikes/b-text`) built a block editor of 201 paragraphs on GPUI's `StyledText`, `TextLayout`, and `EntityInputHandler`, and its typing latency was bound by the display's refresh, not by the code.

## Decision

- Flumen has its own editor, `DocumentEditor`, one GPUI entity for the whole document.
- A document is an ordered list of blocks. Each block is its own record with a stable id, a fractional order key, a kind, its text, and mark runs.
- Edit rules are pure code in `flumen-model`. Undo restores records and does not invert operations.
- The editor shapes each block once with GPUI's text system at zoom 1 and paints the glyphs itself, so zoom never changes where a line wraps.
- GPUI is pinned to `gpui-pre =0.3.10` and upgraded only on purpose, as its own change.

## Consequences

- Every text behaviour is ours to build and keep: caret movement, selection, clipboard, IME, pagination, and painting. The editor is the largest part of the app crate.
- The painter depends on public fields of GPUI's shaped lines. A GPUI upgrade can break it, and `scripts/compare-pages.ps1` exists to show that Pages still behaves the same.
- Stable block ids are what ink anchors and tracked tasks name. A design that stored a document as one string or one blob could not offer them.
- Three alternatives were rejected. One GPUI view per block loses the input handler when its block scrolls away, and pages cut through blocks. A flat rope per document would have to be diffed back into blocks to save it. One blob per document rewrites the whole text on every commit.
- Reversing this means rewriting the editor and migrating the `block` table to whatever the replacement stores.
