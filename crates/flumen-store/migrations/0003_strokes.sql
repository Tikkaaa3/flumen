CREATE TABLE stroke (
    id      BLOB    PRIMARY KEY CHECK (length(id) = 16),
    space   BLOB    NOT NULL REFERENCES space (id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED,
    block   BLOB    NOT NULL REFERENCES block (id) DEFERRABLE INITIALLY DEFERRED,
    anchor  TEXT    NOT NULL CHECK (anchor IN ('text', 'margin')),
    at      INTEGER NOT NULL CHECK (at >= 0),
    width   TEXT    NOT NULL CHECK (width IN ('fine', 'medium', 'bold')),
    color   TEXT    NOT NULL CHECK (color IN ('ink', 'red', 'blue', 'green')),
    seq     INTEGER NOT NULL,
    points  BLOB    NOT NULL CHECK (length(points) > 0 AND length(points) % 8 = 0)
) STRICT;

CREATE INDEX stroke_by_space ON stroke (space, seq);
