# 0010. Images are files named by their hash, and image blocks in the block table

## Status

Accepted on 2026-11-14.

## Context

M9b lets a person paste, drop, or pick an image into a Space. It is the first data Flumen keeps outside SQLite. A photo is several megabytes, and the same screenshot is often pasted more than once. On Pages an image is its own line that moves whole to the next sheet. On a canvas it is picked, moved, resized, deleted, and undone like a text box. Three facts shaped the choice. The `block.kind` CHECK is inline, so a new kind means rebuilding `block`, and with foreign keys on, rebuilding `stroke` with it. About 25 places in the canvas code walk boxes or the picked boxes, so a new kind of canvas object grows every one of them, plus a record, a change, a writer key, and a table. And ink drawn over an image has to follow it, as ink over text does.

## Decision

- Each image's bytes are stored once, unchanged, in `<data folder>/images/<sha-256 hex>`, with no extension. A clipboard bitmap is stored as PNG. `ImageStore::put` writes a synced `.part` and renames it into place before any edit names the file.
- An image is a block of kind `image`. Migration 11 rebuilds `block` and `stroke`, keeping each block's rowid for `block_fts`, and adds `image`, `image_w`, `image_h`, and `width`. The row holds the file's hash, its pixel size with the EXIF orientation applied, and on Pages its own shown width.
- On a canvas an image is a text box that holds exactly one image block, which fills the box. The box gives it an origin, a width, a paint order, and every pick, move, delete, and undo path a box has. Ink on it is a `Text` anchor on the image block.
- No code deletes an image file in M9b.

We rejected an own canvas object for images: a `CanvasImage` record with its own `image` table, an `ObjectId` over boxes and images, and an `InkAnchor::Image`. It is cleaner at the type level, because no box can hold an image and text. It touches about 40 more places than the box design and was estimated at about three more owner-hours.

## Consequences

- Copies, undo, `Change::Block`, ink anchors, and the commit tiers carry images with no new plumbing, and the canvas's marquee, lasso, `Ctrl+A`, moves, and deletes work on image boxes unchanged.
- The rule that an image box holds one block and fills it cannot be checked in SQL. `Document::check_layout` checks it at load, where a failure is `Corrupt`, and in `Tx::finish`, where a failure panics. Code that reads a box asks whether it holds an image: `part_at`, the paint, the handle, and the width range, 16 to 1,600 units for an image box against 80 to 1,600 for text.
- A file is never written twice for the same bytes, and its path follows from the hash. A backup has to copy the `images` folder with the database. A file no block names stays in the folder, and the folder only grows until a cleanup exists.
- A killed `put` leaves a `.part`, which the next run removes, and a kill between a `put` and its edit leaves an unnamed file. Neither leaves a block whose file is missing. `check_db` reports any that is.
- Reversing to an own canvas object means a migration that moves every image box into a new table, rewrites its ink anchors, and a rewrite of the canvas's pick and move paths. Reversing to images inside SQLite means a migration that reads every file into a BLOB and gives up storing one file per picture.
