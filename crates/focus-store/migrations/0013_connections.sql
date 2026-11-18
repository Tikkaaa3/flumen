-- Focus 2.0, M12: connections between boxes, and box borders. M19 folds this into
-- its one 1.0-to-2.0 migration.

-- The colour of a box's border, or NULL for a box with none.
ALTER TABLE textbox ADD COLUMN border TEXT
    CHECK (border IS NULL OR border IN ('text', 'red', 'orange', 'yellow', 'green', 'teal', 'blue', 'purple', 'pink'));

-- A line between two boxes of one note space. The ends have no foreign key to
-- textbox: loading drops a connection whose box is gone, so a damaged row costs
-- that line, where a failed key would fail every later save. `line` has no CHECK
-- so M13 can add straight and elbowed lines without rebuilding the table.
CREATE TABLE connection (
    id         BLOB    PRIMARY KEY CHECK (length(id) = 16),
    space      BLOB    NOT NULL REFERENCES space (id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED,
    from_box   BLOB    NOT NULL CHECK (length(from_box) = 16),
    from_side  TEXT    NOT NULL CHECK (from_side IN ('top', 'right', 'bottom', 'left')),
    from_head  TEXT    NOT NULL CHECK (from_head IN ('none', 'arrow')),
    to_box     BLOB    NOT NULL CHECK (length(to_box) = 16),
    to_side    TEXT    NOT NULL CHECK (to_side IN ('top', 'right', 'bottom', 'left')),
    to_head    TEXT    NOT NULL CHECK (to_head IN ('none', 'arrow')),
    color      TEXT    NOT NULL CHECK (color IN ('text', 'red', 'orange', 'yellow', 'green', 'teal', 'blue', 'purple', 'pink')),
    label      TEXT    NOT NULL,
    line       TEXT    NOT NULL,
    seq        INTEGER NOT NULL
) STRICT;

CREATE INDEX connection_by_space ON connection (space, seq);
