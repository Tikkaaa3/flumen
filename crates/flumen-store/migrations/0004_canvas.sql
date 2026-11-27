CREATE TABLE textbox (
    id     BLOB    PRIMARY KEY CHECK (length(id) = 16),
    space  BLOB    NOT NULL REFERENCES space (id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED,
    x      REAL    NOT NULL,
    y      REAL    NOT NULL,
    width  REAL    NOT NULL CHECK (width > 0),
    seq    INTEGER NOT NULL
) STRICT;

CREATE INDEX textbox_by_space ON textbox (space, seq);

ALTER TABLE block ADD COLUMN textbox BLOB REFERENCES textbox (id) DEFERRABLE INITIALLY DEFERRED;

CREATE TRIGGER block_textbox_is_fixed
BEFORE UPDATE OF textbox ON block
WHEN NEW.textbox IS NOT OLD.textbox
BEGIN
    SELECT RAISE(ABORT, 'block.textbox is fixed at creation');
END;

-- The box must already be stored, so a batch writes boxes before blocks.
CREATE TRIGGER block_textbox_in_its_space
BEFORE INSERT ON block
WHEN NEW.textbox IS NOT NULL
    AND (SELECT space FROM textbox WHERE id = NEW.textbox) IS NOT NEW.space
BEGIN
    SELECT RAISE(ABORT, 'block.textbox belongs to another space');
END;

CREATE TABLE canvas_view (
    space  BLOB PRIMARY KEY REFERENCES space (id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED,
    x      REAL NOT NULL,
    y      REAL NOT NULL,
    zoom   REAL NOT NULL CHECK (zoom > 0)
) STRICT;

-- SQLite can't relax a NOT NULL in place, so the stroke table is rebuilt.
ALTER TABLE stroke RENAME TO stroke_v3;

CREATE TABLE stroke (
    id      BLOB    PRIMARY KEY CHECK (length(id) = 16),
    space   BLOB    NOT NULL REFERENCES space (id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED,
    block   BLOB    REFERENCES block (id) DEFERRABLE INITIALLY DEFERRED,
    anchor  TEXT    NOT NULL CHECK (anchor IN ('text', 'margin', 'canvas')),
    at      INTEGER CHECK (at >= 0),
    x       REAL,
    y       REAL,
    width   TEXT    NOT NULL CHECK (width IN ('fine', 'medium', 'bold')),
    color   TEXT    NOT NULL CHECK (color IN ('ink', 'red', 'blue', 'green')),
    seq     INTEGER NOT NULL,
    points  BLOB    NOT NULL CHECK (length(points) > 0 AND length(points) % 8 = 0),
    CHECK (CASE anchor
        WHEN 'canvas' THEN block IS NULL AND at IS NULL AND x IS NOT NULL AND y IS NOT NULL
        ELSE block IS NOT NULL AND at IS NOT NULL AND x IS NULL AND y IS NULL
    END)
) STRICT;

INSERT INTO stroke (id, space, block, anchor, at, width, color, seq, points)
SELECT id, space, block, anchor, at, width, color, seq, points FROM stroke_v3;

DROP TABLE stroke_v3;

CREATE INDEX stroke_by_space ON stroke (space, seq);
