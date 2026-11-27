-- Focus 2.0, M17b: annotating PDFs. M19 folds this into its one 1.0-to-2.0 migration.

-- What is drawn on a PDF note's pages sits in the stroke, shape, connection, textbox, and block
-- tables like a note space's, with canvas anchors. These two tables hold the rest.

-- A PDF note's save state. `behind` is 1 while Focus holds marks the file doesn't have yet.
-- `base` is the file's hash when Focus last wrote its marks into it or took them from it, so a Save
-- can tell a file another app changed since. `dropped` lists the other apps' annotations deleted in
-- Focus, one key a line, which the next Save takes out of the file.
CREATE TABLE pdf_marks (
    space   BLOB    PRIMARY KEY REFERENCES space (id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED,
    behind  INTEGER NOT NULL CHECK (behind IN (0, 1)),
    base    TEXT    CHECK (base IS NULL OR length(base) = 64),
    dropped TEXT    NOT NULL
) STRICT;

-- A highlight, underline, or strike-out on a run of the PDF's own text, on one page. `rects` is
-- each line's box as four little-endian f32s, left, top, right, bottom, in points from the page's
-- top-left corner as it shows. `color` is `#rrggbb`.
CREATE TABLE pdf_markup (
    id    BLOB    PRIMARY KEY CHECK (length(id) = 16),
    space BLOB    NOT NULL REFERENCES space (id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED,
    page  INTEGER NOT NULL CHECK (page >= 0),
    kind  TEXT    NOT NULL CHECK (kind IN ('highlight', 'underline', 'strike')),
    color TEXT    NOT NULL CHECK (length(color) = 7),
    rects BLOB    NOT NULL CHECK (length(rects) > 0 AND length(rects) % 16 = 0),
    text  TEXT    NOT NULL,
    seq   INTEGER NOT NULL
) STRICT;

CREATE INDEX pdf_markup_by_space ON pdf_markup (space, seq);
