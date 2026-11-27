-- M24: an image can keep alt text, a short description of what it shows, which
-- exports, screen readers, and the Local AI tools read instead of the pixels.
-- It has a table of its own: adding a column to block would re-check every old
-- row, and only an image block, which the app enforces, ever has a row here.
CREATE TABLE block_alt (
    block   BLOB    PRIMARY KEY REFERENCES block (id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED,
    alt     TEXT    NOT NULL CHECK (length(alt) > 0)
) STRICT;
