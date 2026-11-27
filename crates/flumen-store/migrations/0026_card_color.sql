-- M29: a card can have a colour from the tag palette, which its edge in a note
-- and the Study card show. A table of its own, as alt text has: only a card,
-- which the app enforces, ever has a row here.
CREATE TABLE block_color (
    block   BLOB    PRIMARY KEY REFERENCES block (id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED,
    color   TEXT    NOT NULL CHECK (color IN ('red', 'orange', 'yellow', 'green', 'teal', 'blue', 'purple', 'pink'))
) STRICT;
