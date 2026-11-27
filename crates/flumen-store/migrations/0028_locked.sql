-- M30: a canvas object locked in place, so a drag neither moves it nor picks
-- it: a box, a stroke, a shape, or a line, by its id. A table of its own, as
-- a card's colour has: an object has a row here only while it is locked.
CREATE TABLE locked (
    id      BLOB    PRIMARY KEY CHECK (length(id) = 16),
    space   BLOB    NOT NULL REFERENCES space (id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE INDEX locked_by_space ON locked (space);
