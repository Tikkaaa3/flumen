-- M30c: a list line can sit up to three levels in, and a line can be a quote. Each
-- has a table of its own, as alt text and card colours have: block's kind CHECK can't
-- take a new kind without rebuilding block and every table that names it, so a quote
-- is stored as a paragraph with a row here. Only a list line, which the app enforces,
-- has a depth row, and only one past the top level. Links live in block.marks.
CREATE TABLE block_depth (
    block   BLOB    PRIMARY KEY REFERENCES block (id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED,
    depth   INTEGER NOT NULL CHECK (depth BETWEEN 1 AND 3)
) STRICT;
CREATE TABLE block_quote (
    block   BLOB    PRIMARY KEY REFERENCES block (id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED
) STRICT;
