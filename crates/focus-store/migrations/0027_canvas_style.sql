-- M30: a box can have a background, a shape's fill or a box's background can run into a second
-- colour, and a frame is a shape with a title. A box's background is a table of its own, as a
-- card's colour is: only a box with one has a row. The gradient runs one of four ways, and has
-- a second colour exactly when it has a way.
CREATE TABLE textbox_fill (
    textbox     BLOB    PRIMARY KEY REFERENCES textbox (id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED,
    color       TEXT    NOT NULL CHECK (color IN ('text', 'red', 'orange', 'yellow', 'green', 'teal', 'blue', 'purple', 'pink')),
    gradient    TEXT    CHECK (gradient IS NULL OR gradient IN ('down', 'right', 'down-right', 'up-right')),
    gradient_to TEXT    CHECK (gradient_to IS NULL OR gradient_to IN ('text', 'red', 'orange', 'yellow', 'green', 'teal', 'blue', 'purple', 'pink')),
    CHECK ((gradient IS NULL) = (gradient_to IS NULL))
) STRICT;

-- SQLite can't relax a CHECK in place, so the shape table is rebuilt to take a frame, a
-- gradient, and a frame's title. `gradient_to` is a colour, with no CHECK as `fill_color` has
-- none.
ALTER TABLE shape RENAME TO shape_v26;

CREATE TABLE shape (
    id          BLOB    PRIMARY KEY CHECK (length(id) = 16),
    space       BLOB    NOT NULL REFERENCES space (id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED,
    kind        TEXT    NOT NULL CHECK (kind IN ('rectangle', 'diamond', 'ellipse', 'frame')),
    block       BLOB    REFERENCES block (id) DEFERRABLE INITIALLY DEFERRED,
    anchor      TEXT    NOT NULL CHECK (anchor IN ('text', 'margin', 'canvas')),
    at          INTEGER CHECK (at >= 0),
    x           REAL,
    y           REAL,
    box_x       REAL    NOT NULL,
    box_y       REAL    NOT NULL,
    box_w       REAL    NOT NULL CHECK (box_w > 0),
    box_h       REAL    NOT NULL CHECK (box_h > 0),
    angle       REAL    NOT NULL,
    stroke      TEXT    NOT NULL,
    fill        TEXT    NOT NULL CHECK (fill IN ('none', 'hatch', 'cross', 'solid')),
    fill_color  TEXT    NOT NULL,
    width       TEXT    NOT NULL CHECK (width IN ('fine', 'medium', 'bold')),
    dash        TEXT    NOT NULL CHECK (dash IN ('solid', 'dashed', 'dotted')),
    rough       TEXT    NOT NULL CHECK (rough IN ('none', 'some', 'full')),
    round       INTEGER NOT NULL CHECK (round IN (0, 1)),
    opacity     INTEGER NOT NULL CHECK (opacity BETWEEN 10 AND 100),
    seq         INTEGER NOT NULL,
    grp         BLOB    CHECK (grp IS NULL OR length(grp) = 16),
    gradient    TEXT    CHECK (gradient IS NULL OR gradient IN ('down', 'right', 'down-right', 'up-right')),
    gradient_to TEXT,
    title       TEXT    NOT NULL DEFAULT '',
    CHECK ((gradient IS NULL) = (gradient_to IS NULL)),
    CHECK (kind = 'frame' OR title = ''),
    CHECK (CASE anchor
        WHEN 'canvas' THEN block IS NULL AND at IS NULL AND x IS NOT NULL AND y IS NOT NULL
        ELSE block IS NOT NULL AND at IS NOT NULL AND x IS NULL AND y IS NULL
    END)
) STRICT;

INSERT INTO shape (id, space, kind, block, anchor, at, x, y, box_x, box_y, box_w, box_h, angle,
                   stroke, fill, fill_color, width, dash, rough, round, opacity, seq, grp)
SELECT id, space, kind, block, anchor, at, x, y, box_x, box_y, box_w, box_h, angle,
       stroke, fill, fill_color, width, dash, rough, round, opacity, seq, grp
FROM shape_v26;

DROP TABLE shape_v26;

CREATE INDEX shape_by_space ON shape (space, seq);
