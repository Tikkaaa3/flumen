# 0006. A text box on a canvas holds many blocks

## Status

Accepted on 2026-11-09.

## Context

On a canvas a person clicks empty space and types. The question was what that text is. With one block per box, `Enter` would end the box, so a list or a heading with its paragraph would be several loose boxes. A box that grows wider as you type would wrap unpredictably. The Pages editor already edits a flow of blocks with every kind, mark, and shortcut.

## Decision

- A `TextBox` is a record with an origin, a width, and a paint order. Its height comes from its text.
- Every block of a Canvas Space belongs to exactly one box, through `block.textbox`, fixed at creation.
- A box's blocks are one contiguous, non-empty run in the Space's single block order. A new box's first block gets an order key after every existing block.
- A box behaves as a small Pages document without sheets. `Enter` splits inside it, and the caret, selection, and IME stop at its edges.
- A box whose text becomes empty is removed when the caret leaves it.

## Consequences

- One editor and one set of edit rules serve both layouts. The canvas adds placement and a pointer state machine, and the block model is shared.
- The run rule cannot be checked in SQL. The model checks it on load, where a failure is a load error, and after every transaction, where a failure panics.
- Two triggers keep `block.textbox` fixed and inside its Space, and the writer stores a box before the blocks that name it.
- Text selection stays inside one box, and text cannot flow from one box to another.
- Reversing to one block per box means a migration that splits every box and a rewrite of the box-edge rules. Reversing to free-floating blocks means dropping the run invariant that `Tx` and the canvas surface rely on.
