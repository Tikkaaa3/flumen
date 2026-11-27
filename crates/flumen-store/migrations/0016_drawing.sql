-- Focus 2.0, M13: drawing tools. M19 folds this into its one 1.0-to-2.0 migration.

-- A stroke takes a highlighter, an opacity, a width that varied with the pen's speed, a group,
-- and any colour. SQLite can't relax a CHECK in place, so the table is rebuilt. `color` has no
-- CHECK: a custom colour is its hex code, and loading refuses a word it doesn't know.
ALTER TABLE stroke RENAME TO stroke_v14;

CREATE TABLE stroke (
    id      BLOB    PRIMARY KEY CHECK (length(id) = 16),
    space   BLOB    NOT NULL REFERENCES space (id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED,
    block   BLOB    REFERENCES block (id) DEFERRABLE INITIALLY DEFERRED,
    anchor  TEXT    NOT NULL CHECK (anchor IN ('text', 'margin', 'canvas')),
    at      INTEGER CHECK (at >= 0),
    x       REAL,
    y       REAL,
    width   TEXT    NOT NULL CHECK (width IN ('fine', 'medium', 'bold')),
    color   TEXT    NOT NULL,
    seq     INTEGER NOT NULL,
    points  BLOB    NOT NULL CHECK (length(points) > 0 AND length(points) % 8 = 0),
    pen     TEXT    NOT NULL DEFAULT 'pen' CHECK (pen IN ('pen', 'highlighter')),
    opacity INTEGER NOT NULL DEFAULT 100 CHECK (opacity BETWEEN 10 AND 100),
    pace    BLOB    CHECK (pace IS NULL OR length(pace) % 4 = 0),
    grp     BLOB    CHECK (grp IS NULL OR length(grp) = 16),
    CHECK (CASE anchor
        WHEN 'canvas' THEN block IS NULL AND at IS NULL AND x IS NOT NULL AND y IS NOT NULL
        ELSE block IS NOT NULL AND at IS NOT NULL AND x IS NULL AND y IS NULL
    END)
) STRICT;

INSERT INTO stroke (id, space, block, anchor, at, x, y, width, color, seq, points)
SELECT id, space, block, anchor, at, x, y, width, color, seq, points FROM stroke_v14;

DROP TABLE stroke_v14;

CREATE INDEX stroke_by_space ON stroke (space, seq);

-- A box can join a group.
ALTER TABLE textbox ADD COLUMN grp BLOB CHECK (grp IS NULL OR length(grp) = 16);

-- A rectangle, diamond, or ellipse. `x` and `y` are a canvas anchor's origin, and `box_x` and
-- `box_y` the top-left corner of the shape's box before it is turned, from that anchor's
-- origin. The colours have no CHECK, as a stroke's has none.
CREATE TABLE shape (
    id         BLOB    PRIMARY KEY CHECK (length(id) = 16),
    space      BLOB    NOT NULL REFERENCES space (id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED,
    kind       TEXT    NOT NULL CHECK (kind IN ('rectangle', 'diamond', 'ellipse')),
    block      BLOB    REFERENCES block (id) DEFERRABLE INITIALLY DEFERRED,
    anchor     TEXT    NOT NULL CHECK (anchor IN ('text', 'margin', 'canvas')),
    at         INTEGER CHECK (at >= 0),
    x          REAL,
    y          REAL,
    box_x      REAL    NOT NULL,
    box_y      REAL    NOT NULL,
    box_w      REAL    NOT NULL CHECK (box_w > 0),
    box_h      REAL    NOT NULL CHECK (box_h > 0),
    angle      REAL    NOT NULL,
    stroke     TEXT    NOT NULL,
    fill       TEXT    NOT NULL CHECK (fill IN ('none', 'hatch', 'cross', 'solid')),
    fill_color TEXT    NOT NULL,
    width      TEXT    NOT NULL CHECK (width IN ('fine', 'medium', 'bold')),
    dash       TEXT    NOT NULL CHECK (dash IN ('solid', 'dashed', 'dotted')),
    rough      TEXT    NOT NULL CHECK (rough IN ('none', 'some', 'full')),
    round      INTEGER NOT NULL CHECK (round IN (0, 1)),
    opacity    INTEGER NOT NULL CHECK (opacity BETWEEN 10 AND 100),
    seq        INTEGER NOT NULL,
    grp        BLOB    CHECK (grp IS NULL OR length(grp) = 16),
    CHECK (CASE anchor
        WHEN 'canvas' THEN block IS NULL AND at IS NULL AND x IS NOT NULL AND y IS NOT NULL
        ELSE block IS NOT NULL AND at IS NOT NULL AND x IS NULL AND y IS NULL
    END)
) STRICT;

CREATE INDEX shape_by_space ON shape (space, seq);

-- A line's end may sit on a box, on a shape, or nowhere, so the table is rebuilt with `from_box`
-- and `to_box` open. An end with neither a box nor a shape is free at its `x` and `y`, from the
-- line's anchor's origin. As in migration 13, the ends have no foreign key: loading drops a line
-- whose box or shape is gone. A palette colour's word changes here to the one strokes and shapes
-- use, so one word never means two colours.
ALTER TABLE connection RENAME TO connection_v14;

CREATE TABLE connection (
    id         BLOB    PRIMARY KEY CHECK (length(id) = 16),
    space      BLOB    NOT NULL REFERENCES space (id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED,
    from_box   BLOB    CHECK (from_box IS NULL OR length(from_box) = 16),
    from_shape BLOB    CHECK (from_shape IS NULL OR length(from_shape) = 16),
    from_side  TEXT    CHECK (from_side IS NULL OR from_side IN ('top', 'right', 'bottom', 'left')),
    from_x     REAL,
    from_y     REAL,
    from_head  TEXT    NOT NULL CHECK (from_head IN ('none', 'arrow')),
    to_box     BLOB    CHECK (to_box IS NULL OR length(to_box) = 16),
    to_shape   BLOB    CHECK (to_shape IS NULL OR length(to_shape) = 16),
    to_side    TEXT    CHECK (to_side IS NULL OR to_side IN ('top', 'right', 'bottom', 'left')),
    to_x       REAL,
    to_y       REAL,
    to_head    TEXT    NOT NULL CHECK (to_head IN ('none', 'arrow')),
    color      TEXT    NOT NULL,
    label      TEXT    NOT NULL,
    line       TEXT    NOT NULL,
    seq        INTEGER NOT NULL,
    width      TEXT    NOT NULL DEFAULT 'fine' CHECK (width IN ('fine', 'medium', 'bold')),
    dash       TEXT    NOT NULL DEFAULT 'solid' CHECK (dash IN ('solid', 'dashed', 'dotted')),
    rough      TEXT    NOT NULL DEFAULT 'none' CHECK (rough IN ('none', 'some', 'full')),
    opacity    INTEGER NOT NULL DEFAULT 100 CHECK (opacity BETWEEN 10 AND 100),
    anchor     TEXT    NOT NULL DEFAULT 'canvas' CHECK (anchor IN ('text', 'margin', 'canvas')),
    block      BLOB    REFERENCES block (id) DEFERRABLE INITIALLY DEFERRED,
    at         INTEGER CHECK (at >= 0),
    x          REAL,
    y          REAL,
    grp        BLOB    CHECK (grp IS NULL OR length(grp) = 16)
) STRICT;

INSERT INTO connection (id, space, from_box, from_side, from_head, to_box, to_side, to_head,
                        color, label, line, seq, x, y)
SELECT id, space, from_box, from_side, from_head, to_box, to_side, to_head,
       CASE color WHEN 'text' THEN 'text' ELSE 'tag-' || color END, label, line, seq, 0.0, 0.0
FROM connection_v14;

DROP TABLE connection_v14;

CREATE INDEX connection_by_space ON connection (space, seq);
