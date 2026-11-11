# 0005. Ink anchors to the text it was drawn on

## Status

Accepted on 2026-11-07 for Pages. Extended on 2026-11-08, when ink was made to survive deleted text and margin ink to follow a row, and on 2026-11-09 with the canvas anchor.

## Context

A person draws anywhere on a page, with no drawing block. When text above a drawing grows, the drawing has to end up where the person expects. An anchoring spike (`spikes/d-anchor`) tried three models on the same strokes. A fixed position on the page left a circle around the wrong words after paragraphs were inserted above. Attaching to the paragraph failed when words were typed before a circled word. Attaching to the nearest character moved a margin arrow into the text. No single model passed every case.

## Decision

- Each stroke stores an anchor, and its points are relative to the anchor's origin.
- `Text { block, at }` is for a stroke drawn over text. It follows one character.
- `Margin { block, at }` is for a stroke drawn in a margin or blank space on Pages. It follows the row that holds `at`, measured from the text area's left edge.
- `Canvas { origin }` is for a stroke drawn on empty canvas. It stays at an absolute place. Ink over a text box's text uses `Text` and moves with the box.
- The anchor is chosen once, when the pen lifts, from what the stroke's bounds touch.
- Every text edit moves the anchors it affects inside `Tx`, in the same batch and undo step.
- Deleting text never deletes ink. The stroke moves to the deletion point, and removing a text box pins its ink to the canvas.

## Consequences

- A circle follows its word through typing, new paragraphs, page breaks, and box moves. A margin arrow stays beside its line.
- Typing in a block rewrites the stroke rows anchored in it. The autosave window coalesces them to about one write per stroke per window.
- Every operation that moves characters between blocks has to carry anchors. `Tx` owns this, and no edit path may change text outside it.
- A stroke's row names its block with a foreign key and no cascade, so a batch that would orphan a stroke fails to commit.
- Ink left by deleted text can sit over other words until it is erased.
- Reversing this means migrating every stroke row to new coordinates, which needs each document laid out to know where its ink is now.
