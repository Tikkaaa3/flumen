-- Frozen copy of a version 3 database: the schema migrations 1 to 3 shipped with, plus rows.
-- Never edit it. A new migration adds fixtures/v4.sql.

CREATE TABLE space (
    id          BLOB    PRIMARY KEY CHECK (length(id) = 16),
    layout      TEXT    NOT NULL CHECK (layout IN ('pages', 'canvas')),
    title       TEXT    CHECK (title IS NULL OR length(trim(title)) > 0),
    created_at  INTEGER NOT NULL,
    updated_at  INTEGER NOT NULL CHECK (updated_at >= created_at),
    trashed_at  INTEGER CHECK (trashed_at IS NULL OR trashed_at >= created_at)
) STRICT;

CREATE TRIGGER space_layout_is_fixed
BEFORE UPDATE OF layout ON space
WHEN NEW.layout IS NOT OLD.layout
BEGIN
    SELECT RAISE(ABORT, 'space.layout is fixed at creation');
END;

CREATE TABLE ui_state (
    id          INTEGER PRIMARY KEY CHECK (id = 1),
    page        TEXT    NOT NULL CHECK (page IN ('home', 'spaces', 'focus', 'tasks')),
    open_space  BLOB    REFERENCES space (id) ON DELETE SET NULL DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE block (
    id      BLOB    PRIMARY KEY CHECK (length(id) = 16),
    space   BLOB    NOT NULL REFERENCES space (id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED,
    ord     BLOB    NOT NULL CHECK (length(ord) > 0 AND substr(ord, -1) != x'00'),
    kind    TEXT    NOT NULL CHECK (kind IN ('p', 'h1', 'h2', 'h3', 'bullet', 'number', 'check', 'code')),
    done    INTEGER NOT NULL CHECK (done IN (0, 1) AND (done = 0 OR kind = 'check')),
    text    TEXT    NOT NULL,
    marks   TEXT    NOT NULL CHECK (kind != 'code' OR marks = '')
) STRICT;

CREATE INDEX block_by_space ON block (space, ord);

CREATE TRIGGER block_space_is_fixed
BEFORE UPDATE OF space ON block
WHEN NEW.space IS NOT OLD.space
BEGIN
    SELECT RAISE(ABORT, 'block.space is fixed at creation');
END;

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

INSERT INTO space (id, layout, title, created_at, updated_at, trashed_at) VALUES
    (X'0190000000000000000000000000000a', 'pages', 'Café notes ✓', 1000, 2000, NULL),
    (X'0190000000000000000000000000000b', 'canvas', NULL, 1500, 3000, 3000);

INSERT INTO ui_state (id, page, open_space) VALUES (1, 'spaces', X'0190000000000000000000000000000a');

INSERT INTO block (id, space, ord, kind, done, text, marks) VALUES
    (X'0190000000000000000000000000b001', X'0190000000000000000000000000000a', X'80', 'h1', 0, 'Café notes', 'i0-5'),
    (X'0190000000000000000000000000b002', X'0190000000000000000000000000000a', X'81', 'p', 0, 'Bold, then 漢字 😀', 'b0-4 c11-17'),
    (X'0190000000000000000000000000b003', X'0190000000000000000000000000000a', X'8180', 'check', 1, 'Buy milk', ''),
    (X'0190000000000000000000000000b004', X'0190000000000000000000000000000a', X'82', 'code', 0, 'fn main() {' || char(10) || '}', '');

-- Points are little-endian f32 pairs: (1.5, -2), (10, 4.25), and (-30, 0.5).
INSERT INTO stroke (id, space, block, anchor, at, width, color, seq, points) VALUES
    (X'0190000000000000000000000000c001', X'0190000000000000000000000000000a', X'0190000000000000000000000000b002', 'text', 11, 'bold', 'red', 0, X'0000C03F000000C00000204100008840'),
    (X'0190000000000000000000000000c002', X'0190000000000000000000000000000a', X'0190000000000000000000000000b004', 'margin', 0, 'fine', 'ink', 1, X'0000F0C10000003F');

PRAGMA user_version = 3;
