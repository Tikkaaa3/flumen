-- Images. An image is a block of kind 'image' that names its file by the
-- lowercase hex of the file's SHA-256 and keeps the file's pixel size. On Pages
-- it keeps its own shown width. On a canvas it fills its text box, whose width
-- is the image's, so it has none. It holds no text, marks, or check.
--
-- The kind CHECK can't change in place, so block and stroke are rebuilt as
-- migration 10 rebuilt them, each block keeping its rowid for block_fts.

ALTER TABLE stroke RENAME TO stroke_v10;
ALTER TABLE block RENAME TO block_v10;

CREATE TABLE block (
    id          BLOB    PRIMARY KEY CHECK (length(id) = 16),
    space       BLOB    NOT NULL REFERENCES space (id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED,
    ord         BLOB    NOT NULL CHECK (length(ord) > 0 AND substr(ord, -1) != x'00'),
    kind        TEXT    NOT NULL CHECK (kind IN ('p', 'h1', 'h2', 'h3', 'bullet', 'number', 'check', 'code', 'card', 'image')),
    lang        TEXT    CHECK ((lang IS NULL) = (kind != 'code')),
    done        INTEGER NOT NULL CHECK (done IN (0, 1) AND (done = 0 OR kind = 'check')),
    text        TEXT    NOT NULL,
    marks       TEXT    NOT NULL CHECK (kind != 'code' OR marks = ''),
    textbox     BLOB    REFERENCES textbox (id) DEFERRABLE INITIALLY DEFERRED,
    created_at  INTEGER,
    image       TEXT    CHECK ((image IS NULL) = (kind != 'image')
                            AND (image IS NULL OR (length(image) = 64 AND image NOT GLOB '*[^0-9a-f]*'))),
    image_w     INTEGER CHECK ((image_w IS NULL) = (kind != 'image') AND (image_w IS NULL OR image_w BETWEEN 1 AND 4294967295)),
    image_h     INTEGER CHECK ((image_h IS NULL) = (kind != 'image') AND (image_h IS NULL OR image_h BETWEEN 1 AND 4294967295)),
    width       INTEGER CHECK (width IS NULL OR width BETWEEN 16 AND 1600),
    CHECK ((width IS NOT NULL) = (kind = 'image' AND textbox IS NULL)),
    CHECK (kind != 'image' OR (text = '' AND marks = '' AND done = 0))
) STRICT;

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

INSERT INTO block (rowid, id, space, ord, kind, lang, done, text, marks, textbox, created_at)
SELECT rowid, id, space, ord, kind, lang, done, text, marks, textbox, created_at
FROM block_v10;

INSERT INTO stroke (id, space, block, anchor, at, x, y, width, color, seq, points)
SELECT id, space, block, anchor, at, x, y, width, color, seq, points FROM stroke_v10;

-- The old tables' indexes and triggers go with them, so the new ones can take
-- their names.
DROP TABLE stroke_v10;
DROP TABLE block_v10;

CREATE INDEX block_by_space ON block (space, ord);

CREATE INDEX stroke_by_space ON stroke (space, seq);

CREATE TRIGGER block_space_is_fixed
BEFORE UPDATE OF space ON block
WHEN NEW.space IS NOT OLD.space
BEGIN
    SELECT RAISE(ABORT, 'block.space is fixed at creation');
END;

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

CREATE TRIGGER block_fts_insert AFTER INSERT ON block
BEGIN
    INSERT INTO block_fts (rowid, text) VALUES (NEW.rowid, NEW.text);
END;

CREATE TRIGGER block_fts_delete AFTER DELETE ON block
BEGIN
    INSERT INTO block_fts (block_fts, rowid, text) VALUES ('delete', OLD.rowid, OLD.text);
END;

CREATE TRIGGER block_fts_update AFTER UPDATE OF text ON block
WHEN NEW.text IS NOT OLD.text
BEGIN
    INSERT INTO block_fts (block_fts, rowid, text) VALUES ('delete', OLD.rowid, OLD.text);
    INSERT INTO block_fts (rowid, text) VALUES (NEW.rowid, NEW.text);
END;

INSERT INTO block_fts (block_fts) VALUES ('rebuild');
