-- Frozen copy of a version 46 database: the schema migrations 1 to 46 shipped with, plus rows.
-- Never edit it. A new migration adds fixtures/v47.sql.

CREATE TABLE space (
    id          BLOB    PRIMARY KEY CHECK (length(id) = 16),
    layout      TEXT    NOT NULL CHECK (layout IN ('pages', 'canvas')),
    title       TEXT    CHECK (title IS NULL OR length(trim(title)) > 0),
    created_at  INTEGER NOT NULL,
    updated_at  INTEGER NOT NULL CHECK (updated_at >= created_at),
    trashed_at  INTEGER CHECK (trashed_at IS NULL OR trashed_at >= created_at)
, opened_at INTEGER, favorite INTEGER NOT NULL DEFAULT 0 CHECK (favorite IN (0, 1))) STRICT;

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
, tasks_view TEXT NOT NULL DEFAULT 'all' CHECK (tasks_view IN ('today', 'upcoming', 'all')), capture_draft TEXT NOT NULL DEFAULT '') STRICT;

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

CREATE INDEX block_by_space ON block (space, ord);

CREATE TRIGGER block_space_is_fixed
BEFORE UPDATE OF space ON block
WHEN NEW.space IS NOT OLD.space
BEGIN
    SELECT RAISE(ABORT, 'block.space is fixed at creation');
END;

CREATE TABLE textbox (
    id     BLOB    PRIMARY KEY CHECK (length(id) = 16),
    space  BLOB    NOT NULL REFERENCES space (id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED,
    x      REAL    NOT NULL,
    y      REAL    NOT NULL,
    width  REAL    NOT NULL CHECK (width > 0),
    seq    INTEGER NOT NULL
) STRICT;

CREATE INDEX textbox_by_space ON textbox (space, seq);

CREATE TRIGGER block_textbox_is_fixed
BEFORE UPDATE OF textbox ON block
WHEN NEW.textbox IS NOT OLD.textbox
BEGIN
    SELECT RAISE(ABORT, 'block.textbox is fixed at creation');
END;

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

CREATE INDEX stroke_by_space ON stroke (space, seq);

CREATE TABLE task (
    id          BLOB PRIMARY KEY CHECK (length(id) = 16),
    title       TEXT NOT NULL,
    done_at     INTEGER,
    due         INTEGER,                      -- days since 1970-01-01
    line_space  BLOB REFERENCES space (id) DEFERRABLE INITIALLY DEFERRED,
    line_block  BLOB,                          -- no foreign key: the task outlives its line
    joined      INTEGER NOT NULL CHECK (joined IN (0, 1)),
    created_at  INTEGER NOT NULL,
    updated_at  INTEGER NOT NULL CHECK (updated_at >= created_at),
    deleted_at  INTEGER CHECK (deleted_at IS NULL OR deleted_at >= created_at),
    CHECK ((line_space IS NULL) = (line_block IS NULL)),
    CHECK (line_block IS NOT NULL OR joined = 0),
    CHECK (line_block IS NOT NULL OR length(trim(title)) > 0)
) STRICT;
CREATE UNIQUE INDEX task_line_once ON task (line_block)
    WHERE line_block IS NOT NULL AND deleted_at IS NULL;

CREATE TABLE session (
    id          BLOB PRIMARY KEY CHECK (length(id) = 16),
    mode        TEXT NOT NULL CHECK (mode IN ('pomodoro', 'stopwatch', 'countdown')),
    task        BLOB REFERENCES task (id) DEFERRABLE INITIALLY DEFERRED,
    started_at  INTEGER NOT NULL,
    ended_at    INTEGER CHECK (ended_at IS NULL OR ended_at >= started_at),
    worked_ms   INTEGER NOT NULL CHECK (worked_ms >= 0),
    ending      TEXT CHECK (ending IN ('completed', 'stopped')),
    CHECK ((ended_at IS NULL) = (ending IS NULL))
) STRICT;
CREATE UNIQUE INDEX session_one_open ON session ((1)) WHERE ended_at IS NULL;

CREATE TABLE link (
    id          BLOB PRIMARY KEY CHECK (length(id) = 16),
    task        BLOB REFERENCES task (id) DEFERRABLE INITIALLY DEFERRED,
    session     BLOB REFERENCES session (id) DEFERRABLE INITIALLY DEFERRED,
    space       BLOB NOT NULL REFERENCES space (id) DEFERRABLE INITIALLY DEFERRED,
    CHECK ((task IS NULL) != (session IS NULL))
) STRICT;
CREATE UNIQUE INDEX link_task_once ON link (task, space) WHERE task IS NOT NULL;
CREATE UNIQUE INDEX link_session_once ON link (session, space) WHERE session IS NOT NULL;
CREATE INDEX link_by_space ON link (space);

CREATE TABLE timer (
    id            INTEGER PRIMARY KEY CHECK (id = 1),
    state         TEXT    NOT NULL CHECK (state IN ('idle', 'running', 'paused', 'waiting')),
    mode          TEXT    NOT NULL CHECK (mode IN ('pomodoro', 'stopwatch', 'countdown')),
    phase         TEXT    CHECK (phase IN ('focus', 'short', 'long')),  -- the running, paused, or next phase
    session       BLOB    REFERENCES session (id) DEFERRABLE INITIALLY DEFERRED,
    since         INTEGER,
    banked_ms     INTEGER NOT NULL CHECK (banked_ms >= 0),
    length_ms     INTEGER CHECK (length_ms IS NULL OR length_ms > 0),
    pick_task     BLOB    REFERENCES task (id) DEFERRABLE INITIALLY DEFERRED,
    done_in_cycle INTEGER NOT NULL CHECK (done_in_cycle >= 0),
    high_water    INTEGER NOT NULL, run_started_at INTEGER, run_restricted INTEGER NOT NULL DEFAULT 0 CHECK (run_restricted IN (0, 1)), no_mode INTEGER NOT NULL DEFAULT 0 CHECK (no_mode IN (0, 1)),
    CHECK ((state = 'idle') = (phase IS NULL)),
    CHECK ((state = 'running') = (since IS NOT NULL)),
    CHECK ((session IS NOT NULL) = (state IN ('running', 'paused') AND phase = 'focus'))
) STRICT;

CREATE TABLE timer_pick (
    space BLOB PRIMARY KEY REFERENCES space (id) DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE timer_pick_task (
    task BLOB PRIMARY KEY REFERENCES task (id) DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE session_task (
    session    BLOB    NOT NULL REFERENCES session (id) DEFERRABLE INITIALLY DEFERRED,
    task       BLOB    NOT NULL REFERENCES task (id) DEFERRABLE INITIALLY DEFERRED,
    worked_ms  INTEGER NOT NULL CHECK (worked_ms >= 0),
    PRIMARY KEY (session, task)
) STRICT, WITHOUT ROWID;
CREATE INDEX session_task_by_task ON session_task (task);

CREATE TABLE prefs (
    id             INTEGER PRIMARY KEY CHECK (id = 1),
    focus_min      INTEGER NOT NULL CHECK (focus_min BETWEEN 1 AND 180),
    short_min      INTEGER NOT NULL CHECK (short_min BETWEEN 1 AND 180),
    long_min       INTEGER NOT NULL CHECK (long_min BETWEEN 1 AND 180),
    long_every     INTEGER NOT NULL CHECK (long_every BETWEEN 2 AND 12),
    countdown_min  INTEGER NOT NULL CHECK (countdown_min BETWEEN 1 AND 600),
    sound          INTEGER NOT NULL CHECK (sound IN (0, 1)),
    notify         INTEGER NOT NULL CHECK (notify IN (0, 1))
) STRICT;

CREATE TRIGGER inbox_stays
BEFORE UPDATE OF trashed_at, title ON space
WHEN OLD.id = X'494e424f580070008000000000000001'
    AND (NEW.trashed_at IS NOT NULL OR NEW.title IS NOT NULL)
BEGIN
    SELECT RAISE(ABORT, 'the Inbox cannot be trashed or renamed');
END;

CREATE TRIGGER inbox_kept
BEFORE DELETE ON space
WHEN OLD.id = X'494e424f580070008000000000000001'
BEGIN
    SELECT RAISE(ABORT, 'the Inbox cannot be deleted');
END;

CREATE TABLE companion (
    id         INTEGER PRIMARY KEY CHECK (id = 1),
    enabled    INTEGER NOT NULL CHECK (enabled IN (0, 1)),
    icon_shown INTEGER NOT NULL CHECK (icon_shown IN (0, 1)),
    hotkey     TEXT    NOT NULL CHECK (hotkey <> '')
) STRICT;

CREATE TABLE icon_place (
    monitor   TEXT    NOT NULL PRIMARY KEY CHECK (length(monitor) BETWEEN 1 AND 128),
    x         INTEGER NOT NULL CHECK (x BETWEEN 0 AND 32767),
    y         INTEGER NOT NULL CHECK (y BETWEEN 0 AND 32767),
    placed_at INTEGER NOT NULL
) STRICT;

CREATE TABLE tag (
    id          BLOB    PRIMARY KEY CHECK (length(id) = 16),
    name        TEXT    NOT NULL CHECK (length(name) BETWEEN 1 AND 40),
    created_at  INTEGER NOT NULL
) STRICT;

CREATE TABLE space_tag (
    space  BLOB NOT NULL REFERENCES space (id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED,
    tag    BLOB NOT NULL REFERENCES tag (id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED,
    PRIMARY KEY (space, tag)
) STRICT;

CREATE INDEX space_tag_by_tag ON space_tag (tag);

CREATE TRIGGER inbox_unstarred
BEFORE UPDATE OF favorite ON space
WHEN OLD.id = X'494e424f580070008000000000000001' AND NEW.favorite <> 0
BEGIN
    SELECT RAISE(ABORT, 'the Inbox cannot be starred');
END;

CREATE TRIGGER inbox_untagged
BEFORE INSERT ON space_tag
WHEN NEW.space = X'494e424f580070008000000000000001'
BEGIN
    SELECT RAISE(ABORT, 'the Inbox cannot be tagged');
END;

CREATE TRIGGER inbox_untagged_on_update
BEFORE UPDATE OF space ON space_tag
WHEN NEW.space = X'494e424f580070008000000000000001'
BEGIN
    SELECT RAISE(ABORT, 'the Inbox cannot be tagged');
END;

-- The search indexes. Their triggers fill them as the rows below go in.
CREATE VIRTUAL TABLE block_fts USING fts5 (
    text,
    content = 'block',
    tokenize = 'unicode61 remove_diacritics 2',
    prefix = '2 3'
);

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

CREATE VIRTUAL TABLE task_fts USING fts5 (
    title,
    content = 'task',
    tokenize = 'unicode61 remove_diacritics 2',
    prefix = '2 3'
);

CREATE TRIGGER task_fts_insert AFTER INSERT ON task
BEGIN
    INSERT INTO task_fts (rowid, title) VALUES (NEW.rowid, NEW.title);
END;

CREATE TRIGGER task_fts_delete AFTER DELETE ON task
BEGIN
    INSERT INTO task_fts (task_fts, rowid, title) VALUES ('delete', OLD.rowid, OLD.title);
END;

CREATE TRIGGER task_fts_update AFTER UPDATE OF title ON task
WHEN NEW.title IS NOT OLD.title
BEGIN
    INSERT INTO task_fts (task_fts, rowid, title) VALUES ('delete', OLD.rowid, OLD.title);
    INSERT INTO task_fts (rowid, title) VALUES (NEW.rowid, NEW.title);
END;

CREATE VIRTUAL TABLE space_fts USING fts5 (
    title,
    content = 'space',
    tokenize = 'unicode61 remove_diacritics 2',
    prefix = '2 3'
);

CREATE TRIGGER space_fts_insert AFTER INSERT ON space
BEGIN
    INSERT INTO space_fts (rowid, title) VALUES (NEW.rowid, NEW.title);
END;

CREATE TRIGGER space_fts_delete AFTER DELETE ON space
BEGIN
    INSERT INTO space_fts (space_fts, rowid, title) VALUES ('delete', OLD.rowid, OLD.title);
END;

CREATE TRIGGER space_fts_update AFTER UPDATE OF title ON space
WHEN NEW.title IS NOT OLD.title
BEGIN
    INSERT INTO space_fts (space_fts, rowid, title) VALUES ('delete', OLD.rowid, OLD.title);
    INSERT INTO space_fts (rowid, title) VALUES (NEW.rowid, NEW.title);
END;

-- The Pages Space was opened after its last edit. Both Spaces are starred, and the
-- trashed one keeps its star. The last row is the Inbox.
INSERT INTO space (id, layout, title, created_at, updated_at, trashed_at, opened_at, favorite) VALUES
    (X'0190000000000000000000000000000a', 'pages', 'Café notes ✓', 1000, 2000, NULL, 2100, 1),
    (X'0190000000000000000000000000000b', 'canvas', NULL, 1500, 3000, 3000, NULL, 1),
    (X'494e424f580070008000000000000001', 'pages', NULL, 0, 5000, NULL, NULL, 0);

-- "Work" is on both Spaces, the trashed one too. "Études" is only on the Pages Space.
INSERT INTO tag (id, name, created_at) VALUES
    (X'01900000000000000000000000007001', 'Work', 8000),
    (X'01900000000000000000000000007002', 'Études', 8100);

INSERT INTO space_tag (space, tag) VALUES
    (X'0190000000000000000000000000000a', X'01900000000000000000000000007001'),
    (X'0190000000000000000000000000000a', X'01900000000000000000000000007002'),
    (X'0190000000000000000000000000000b', X'01900000000000000000000000007001');

INSERT INTO ui_state (id, page, open_space, tasks_view, capture_draft) VALUES
    (1, 'tasks', X'0190000000000000000000000000000a', 'today', 'half a thought' || char(10) || 'on two lines');

-- A plain code block, a card whose bold runs across its line break, and a Rust block.
INSERT INTO block (id, space, ord, kind, lang, done, text, marks) VALUES
    (X'0190000000000000000000000000b001', X'0190000000000000000000000000000a', X'80', 'h1', NULL, 0, 'Café notes', 'i0-5'),
    (X'0190000000000000000000000000b002', X'0190000000000000000000000000000a', X'81', 'p', NULL, 0, 'Bold, then 漢字 😀', 'b0-4 c11-17'),
    (X'0190000000000000000000000000b003', X'0190000000000000000000000000000a', X'8180', 'check', NULL, 1, 'Buy milk', ''),
    (X'0190000000000000000000000000b004', X'0190000000000000000000000000000a', X'82', 'code', 'plain', 0, 'fn main() {' || char(10) || '}', ''),
    (X'0190000000000000000000000000b005', X'0190000000000000000000000000000a', X'83', 'card', NULL, 0, 'Capital of France?' || char(10) || 'Paris', 'b10-24'),
    (X'0190000000000000000000000000b006', X'0190000000000000000000000000000a', X'84', 'code', 'rust', 0, 'let answer = 42;', '');

-- Points are little-endian f32 pairs: (1.5, -2), (10, 4.25), and (-30, 0.5).
INSERT INTO stroke (id, space, block, anchor, at, width, color, seq, points) VALUES
    (X'0190000000000000000000000000c001', X'0190000000000000000000000000000a', X'0190000000000000000000000000b002', 'text', 11, 'bold', 'red', 0, X'0000C03F000000C00000204100008840'),
    (X'0190000000000000000000000000c002', X'0190000000000000000000000000000a', X'0190000000000000000000000000b004', 'margin', 0, 'fine', 'ink', 1, X'0000F0C10000003F');

-- A 1920x1080 image shown 642 wide between the code block and the card, with a red
-- stroke at its start. Points (0.5, 0.25) and (100, 50).
INSERT INTO block (id, space, ord, kind, done, text, marks, image, image_w, image_h, width) VALUES
    (X'0190000000000000000000000000b007', X'0190000000000000000000000000000a', X'8280', 'image', 0, '', '',
     '919297fff5c8b79844d4e888db05983b1dba339fb4485112b6dbd65fa4e18223', 1920, 1080, 642);

INSERT INTO stroke (id, space, block, anchor, at, width, color, seq, points) VALUES
    (X'0190000000000000000000000000c003', X'0190000000000000000000000000000a', X'0190000000000000000000000000b007', 'text', 0, 'medium', 'red', 2, X'0000003F0000803E0000C84200004842');

-- The trashed Canvas Space holds two boxes, a stroke on the first box's text, a stroke
-- on the canvas, and a saved view. Points (2, 2), then (0, 0) and (3.5, -1).
INSERT INTO textbox (id, space, x, y, width, seq) VALUES
    (X'0190000000000000000000000000d001', X'0190000000000000000000000000000b', -120.5, 40.0, 320.0, 0),
    (X'0190000000000000000000000000d002', X'0190000000000000000000000000000b', 600.0, -80.25, 200.0, 1);

INSERT INTO block (id, space, ord, kind, done, text, marks, textbox) VALUES
    (X'0190000000000000000000000000b101', X'0190000000000000000000000000000b', X'80', 'p', 0, 'Canvas note', 'b0-6', X'0190000000000000000000000000d001'),
    (X'0190000000000000000000000000b102', X'0190000000000000000000000000000b', X'81', 'bullet', 0, 'item', '', X'0190000000000000000000000000d001'),
    (X'0190000000000000000000000000b103', X'0190000000000000000000000000000b', X'82', 'h2', 0, 'Second box', '', X'0190000000000000000000000000d002');

INSERT INTO stroke (id, space, block, anchor, at, x, y, width, color, seq, points) VALUES
    (X'0190000000000000000000000000c101', X'0190000000000000000000000000000b', X'0190000000000000000000000000b101', 'text', 7, NULL, NULL, 'medium', 'blue', 0, X'0000004000000040'),
    (X'0190000000000000000000000000c102', X'0190000000000000000000000000000b', NULL, 'canvas', NULL, 900.5, -12.0, 'fine', 'green', 1, X'000000000000000000006040000080BF');

-- The trashed canvas also holds a 640x480 image in a third box 240 wide, beside the
-- first box, with a blue stroke on it. Points (-4, 8).
INSERT INTO textbox (id, space, x, y, width, seq) VALUES
    (X'0190000000000000000000000000d003', X'0190000000000000000000000000000b', 220.0, 40.0, 240.0, 2);

INSERT INTO block (id, space, ord, kind, done, text, marks, textbox, image, image_w, image_h) VALUES
    (X'0190000000000000000000000000b104', X'0190000000000000000000000000000b', X'83', 'image', 0, '', '', X'0190000000000000000000000000d003',
     'c149e3c35d17ae001493c013d466a287f416211e3cd77cd45f031bc38acde41d', 640, 480);

INSERT INTO stroke (id, space, block, anchor, at, x, y, width, color, seq, points) VALUES
    (X'0190000000000000000000000000c103', X'0190000000000000000000000000000b', X'0190000000000000000000000000b104', 'text', 0, NULL, NULL, 'fine', 'blue', 2, X'000080C000000041');

INSERT INTO canvas_view (space, x, y, zoom) VALUES (X'0190000000000000000000000000000b', -40.0, -40.0, 1.25);

-- "Buy milk" is promoted and joined to its checked line. "Call the bank" is due on
-- 2026-11-09 and links both Spaces. "Old idea" is deleted. "Canvas note" names a
-- paragraph of the trashed canvas, so it isn't joined.
INSERT INTO task (id, title, done_at, due, line_space, line_block, joined, created_at, updated_at, deleted_at) VALUES
    (X'0190000000000000000000000000e001', 'Buy milk', 2500, NULL, X'0190000000000000000000000000000a', X'0190000000000000000000000000b003', 1, 2400, 2500, NULL),
    (X'0190000000000000000000000000e002', 'Call the bank', NULL, 20766, NULL, NULL, 0, 2600, 2600, NULL),
    (X'0190000000000000000000000000e003', 'Old idea', NULL, NULL, NULL, NULL, 0, 2700, 2800, 2800),
    (X'0190000000000000000000000000e004', 'Canvas note', NULL, NULL, X'0190000000000000000000000000000b', X'0190000000000000000000000000b101', 0, 2900, 2900, NULL);

-- A completed Pomodoro, a stopped stopwatch run, and an open Pomodoro the timer holds paused.
INSERT INTO session (id, mode, task, started_at, ended_at, worked_ms, ending) VALUES
    (X'0190000000000000000000000000f001', 'pomodoro', NULL, 3000, 1503000, 1500000, 'completed'),
    (X'0190000000000000000000000000f002', 'stopwatch', NULL, 2000000, 2090000, 90000, 'stopped'),
    (X'0190000000000000000000000000f003', 'pomodoro', NULL, 3000000, NULL, 60000, NULL);

-- Each one-task session keeps its whole time on that task.
INSERT INTO session_task (session, task, worked_ms) VALUES
    (X'0190000000000000000000000000f001', X'0190000000000000000000000000e002', 1500000),
    (X'0190000000000000000000000000f003', X'0190000000000000000000000000e001', 60000);

INSERT INTO link (id, task, session, space) VALUES
    (X'0190000000000000000000000000a001', X'0190000000000000000000000000e001', NULL, X'0190000000000000000000000000000a'),
    (X'0190000000000000000000000000a002', X'0190000000000000000000000000e002', NULL, X'0190000000000000000000000000000a'),
    (X'0190000000000000000000000000a003', X'0190000000000000000000000000e002', NULL, X'0190000000000000000000000000000b'),
    (X'0190000000000000000000000000a004', NULL, X'0190000000000000000000000000f001', X'0190000000000000000000000000000a'),
    (X'0190000000000000000000000000a005', NULL, X'0190000000000000000000000000f003', X'0190000000000000000000000000000a');

INSERT INTO timer (id, state, mode, phase, session, since, banked_ms, length_ms, pick_task, done_in_cycle, high_water, run_started_at, run_restricted, no_mode) VALUES
    (1, 'paused', 'pomodoro', 'focus', X'0190000000000000000000000000f003', NULL, 60000, 1500000, NULL, 1, 3100000, 3100000, 0, 0);

INSERT INTO timer_pick_task (task) VALUES (X'0190000000000000000000000000e001');

INSERT INTO timer_pick (space) VALUES (X'0190000000000000000000000000000a');

INSERT INTO prefs (id, focus_min, short_min, long_min, long_every, countdown_min, sound, notify) VALUES
    (1, 30, 5, 20, 3, 15, 0, 1);

-- The Inbox holds a one-line capture, a two-line capture, and a line from before blocks
-- had a time, which is a capture on its own.
INSERT INTO block (id, space, ord, kind, done, text, marks, created_at) VALUES
    (X'0190000000000000000000000000b201', X'494e424f580070008000000000000001', X'80', 'p', 0, 'Call the plumber', '', 4000),
    (X'0190000000000000000000000000b202', X'494e424f580070008000000000000001', X'81', 'p', 0, 'Ideas for the talk', '', 4500),
    (X'0190000000000000000000000000b203', X'494e424f580070008000000000000001', X'82', 'bullet', 0, 'start with the demo', 'b11-19', 4500),
    (X'0190000000000000000000000000b204', X'494e424f580070008000000000000001', X'83', 'check', 0, 'an older line', '', NULL);

-- The companion is off with its icon hidden and a hotkey of its own. The icon was last
-- dragged on the second monitor.
INSERT INTO companion (id, enabled, icon_shown, hotkey) VALUES (1, 0, 0, 'Ctrl+Shift+K');

INSERT INTO icon_place (monitor, x, y, placed_at) VALUES
    ('\\.\DISPLAY2', 1500, 20, 7000),
    ('\\.\DISPLAY1', 120, 840, 6000);

-- Migration 12's columns, as it adds them. The trashed canvas has no title, so it
-- follows its first line, and "Études" has a picked colour.
-- Whether a note's title follows the first line of its text. A note no one named
-- does; renaming it fixes the name. The Inbox's never follows.
ALTER TABLE space ADD COLUMN auto_title INTEGER NOT NULL DEFAULT 0 CHECK (auto_title IN (0, 1));

UPDATE space SET auto_title = 1
WHERE title IS NULL AND id <> X'494e424f580070008000000000000001';

-- The colour picked for a tag's chips, or NULL while it takes one from its name.
ALTER TABLE tag ADD COLUMN color TEXT
    CHECK (color IS NULL OR color IN ('red', 'orange', 'yellow', 'green', 'teal', 'blue', 'purple', 'pink'));

UPDATE tag SET color = 'teal' WHERE id = X'01900000000000000000000000007002';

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

-- Focus 2.0, M15: task estimates, repeats, and the checks a repeat leaves behind. M19 folds
-- this into its one 1.0-to-2.0 migration.

-- How long a task is expected to take, in minutes.
ALTER TABLE task ADD COLUMN estimate_min INTEGER CHECK (estimate_min IS NULL OR estimate_min > 0);

-- What the next date counts from, which an RRULE can't say.
ALTER TABLE task ADD COLUMN repeat_from TEXT CHECK (repeat_from IS NULL OR repeat_from IN ('due', 'finish'));

-- The repeat as RFC 5545 RRULE text, which M18 sends to Google Calendar unchanged.
ALTER TABLE task ADD COLUMN repeat_rule TEXT CHECK ((repeat_rule IS NULL) = (repeat_from IS NULL));

-- One check of a repeating task, which stays open. `day` is the local day it was checked,
-- and `due` the due date it moved on from, which undo brings back. Both are days since
-- 1970-01-01.
CREATE TABLE completion (
    id       BLOB PRIMARY KEY CHECK (length(id) = 16),
    task     BLOB NOT NULL REFERENCES task (id) DEFERRABLE INITIALLY DEFERRED,
    done_at  INTEGER NOT NULL,
    day      INTEGER NOT NULL,
    due      INTEGER NOT NULL
) STRICT;
CREATE INDEX completion_by_task ON completion (task, done_at);

-- "Call the bank" takes 40 minutes and comes back every Monday. It was checked once.
UPDATE task SET estimate_min = 40, repeat_from = 'due', repeat_rule = 'FREQ=WEEKLY;BYDAY=MO'
WHERE id = X'0190000000000000000000000000e002';

INSERT INTO completion (id, task, done_at, day, due) VALUES
    (X'0190000000000000000000000000c001', X'0190000000000000000000000000e002', 9000, 20759, 20759);

-- Migration 16, as it ran on this file.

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

-- Focus 2.0, M17a: PDFs. M19 folds this into its one 1.0-to-2.0 migration.

-- A PDF note's file. Linked (kept = 0), it is the file at `path`, which Focus never copies. Kept
-- (kept = 1), it is Focus's copy in the data folder's `pdfs` folder, named by `hash`, and `path` is
-- where it came from. `hash` is the SHA-256 of the bytes as Focus last read them, and `modified`
-- the file's last write time in milliseconds then.
--
-- The PDF note's space row says 'pages': SQLite can't relax space's layout CHECK in place, and
-- rebuilding space would rewrite every table that points at it. Until M19's migration gives the
-- layout a 'pdf' value, a space with a pdf row is a PDF note, and it has no block rows.
CREATE TABLE pdf (
    space    BLOB    PRIMARY KEY REFERENCES space (id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED,
    path     TEXT    NOT NULL CHECK (length(trim(path)) > 0),
    hash     TEXT    NOT NULL CHECK (length(hash) = 64),
    size     INTEGER NOT NULL CHECK (size >= 0),
    modified INTEGER,
    pages    INTEGER NOT NULL CHECK (pages >= 0),
    kept     INTEGER NOT NULL CHECK (kept IN (0, 1))
) STRICT;

CREATE INDEX pdf_kept_by_hash ON pdf (hash) WHERE kept = 1;

-- A PDF's own text, a row per page from 0, which search reads.
CREATE TABLE pdf_page (
    space BLOB    NOT NULL REFERENCES space (id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED,
    page  INTEGER NOT NULL CHECK (page >= 0),
    text  TEXT    NOT NULL,
    UNIQUE (space, page)
) STRICT;

-- As migration 9's indexes: external content, written by triggers in the statement that writes the
-- row, so one transaction holds both.
CREATE VIRTUAL TABLE pdf_fts USING fts5 (
    text,
    content = 'pdf_page',
    tokenize = 'unicode61 remove_diacritics 2',
    prefix = '2 3'
);

CREATE TRIGGER pdf_fts_insert AFTER INSERT ON pdf_page
BEGIN
    INSERT INTO pdf_fts (rowid, text) VALUES (NEW.rowid, NEW.text);
END;

CREATE TRIGGER pdf_fts_delete AFTER DELETE ON pdf_page
BEGIN
    INSERT INTO pdf_fts (pdf_fts, rowid, text) VALUES ('delete', OLD.rowid, OLD.text);
END;

CREATE TRIGGER pdf_fts_update AFTER UPDATE OF text ON pdf_page
WHEN NEW.text IS NOT OLD.text
BEGIN
    INSERT INTO pdf_fts (pdf_fts, rowid, text) VALUES ('delete', OLD.rowid, OLD.text);
    INSERT INTO pdf_fts (rowid, text) VALUES (NEW.rowid, NEW.text);
END;

-- Focus 2.0, M18: calendars. M19 folds this into its one 1.0-to-2.0 migration.

-- A calendar Focus reads: an `.ics` link, or a calendar in the signed-in Google account.
-- `token` is Google's sync token or the link's ETag. `tasks` marks Focus's own calendar in
-- Google, where tasks go.
CREATE TABLE calendar (
    id         BLOB    PRIMARY KEY CHECK (length(id) = 16),
    kind       TEXT    NOT NULL CHECK (kind IN ('ics', 'google')),
    source     TEXT    NOT NULL CHECK (length(source) > 0),
    name       TEXT    NOT NULL,
    shown      INTEGER NOT NULL CHECK (shown IN (0, 1)),
    tasks      INTEGER NOT NULL CHECK (tasks IN (0, 1)),
    token      TEXT,
    read_at    INTEGER,
    created_at INTEGER NOT NULL
) STRICT;

-- What a calendar sent, as text: an `.ics` link's whole feed under the key '', or one Google
-- event's JSON under its id.
CREATE TABLE calendar_entry (
    calendar BLOB NOT NULL REFERENCES calendar (id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED,
    key      TEXT NOT NULL,
    body     TEXT NOT NULL,
    PRIMARY KEY (calendar, key)
) STRICT;

-- A task's event in Focus's Google calendar, and what the two last agreed on. `due` is days
-- since 1970-01-01, and `remote_at` Google's update time of the event at that sync.
CREATE TABLE task_event (
    task       BLOB    PRIMARY KEY REFERENCES task (id) DEFERRABLE INITIALLY DEFERRED,
    event      TEXT    NOT NULL CHECK (length(event) > 0),
    state      TEXT    NOT NULL CHECK (state IN ('synced', 'gone', 'removed')),
    title      TEXT    NOT NULL,
    due        INTEGER NOT NULL,
    done       INTEGER NOT NULL CHECK (done IN (0, 1)),
    rule       TEXT,
    remote_at  INTEGER NOT NULL
) STRICT;

-- The signed-in Google account, at most one. The sign-in itself is in Windows Credential
-- Manager, never here.
CREATE TABLE google_account (
    id    INTEGER PRIMARY KEY CHECK (id = 1),
    email TEXT    NOT NULL
) STRICT;

INSERT INTO calendar (id, kind, source, name, shown, tasks, token, read_at, created_at) VALUES
    (X'0190000000000000000000000000ca01', 'ics', 'https://example.com/team.ics', 'Team', 1, 0, '"etag-1"', 9500, 9400),
    (X'0190000000000000000000000000ca02', 'google', 'focus-cal@group.calendar.google.com', 'Focus', 1, 1, 'sync-1', 9600, 9450);

INSERT INTO calendar_entry (calendar, key, body) VALUES
    (X'0190000000000000000000000000ca01', '', 'BEGIN:VCALENDAR
END:VCALENDAR
');

INSERT INTO task_event (task, event, state, title, due, done, rule, remote_at) VALUES
    (X'0190000000000000000000000000e002', 'focus0190000000000000000000000000e002', 'synced', 'Call the bank', 20766, 0, 'FREQ=WEEKLY;BYDAY=MO', 9700);

INSERT INTO google_account (id, email) VALUES (1, 'me@example.com');

-- Focus 2.0, M17b: annotating PDFs. M19 folds this into its one 1.0-to-2.0 migration.

-- What is drawn on a PDF note's pages sits in the stroke, shape, connection, textbox, and block
-- tables like a note space's, with canvas anchors. These two tables hold the rest.

-- A PDF note's save state. `behind` is 1 while Focus holds marks the file doesn't have yet.
-- `base` is the file's hash when Focus last wrote its marks into it or took them from it, so a Save
-- can tell a file another app changed since. `dropped` lists the other apps' annotations deleted in
-- Focus, one key a line, which the next Save takes out of the file.
CREATE TABLE pdf_marks (
    space   BLOB    PRIMARY KEY REFERENCES space (id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED,
    behind  INTEGER NOT NULL CHECK (behind IN (0, 1)),
    base    TEXT    CHECK (base IS NULL OR length(base) = 64),
    dropped TEXT    NOT NULL
) STRICT;

-- A highlight, underline, or strike-out on a run of the PDF's own text, on one page. `rects` is
-- each line's box as four little-endian f32s, left, top, right, bottom, in points from the page's
-- top-left corner as it shows. `color` is `#rrggbb`.
CREATE TABLE pdf_markup (
    id    BLOB    PRIMARY KEY CHECK (length(id) = 16),
    space BLOB    NOT NULL REFERENCES space (id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED,
    page  INTEGER NOT NULL CHECK (page >= 0),
    kind  TEXT    NOT NULL CHECK (kind IN ('highlight', 'underline', 'strike')),
    color TEXT    NOT NULL CHECK (length(color) = 7),
    rects BLOB    NOT NULL CHECK (length(rects) > 0 AND length(rects) % 16 = 0),
    text  TEXT    NOT NULL,
    seq   INTEGER NOT NULL
) STRICT;

CREATE INDEX pdf_markup_by_space ON pdf_markup (space, seq);

-- M20: optional task reminders and calm reminder preferences.

ALTER TABLE task ADD COLUMN remind_at INTEGER;
ALTER TABLE task ADD COLUMN reminded_at INTEGER;

ALTER TABLE prefs ADD COLUMN reminder_mode TEXT NOT NULL DEFAULT 'toast'
    CHECK (reminder_mode IN ('toast', 'chime', 'voice'));
ALTER TABLE prefs ADD COLUMN hold_reminders_in_focus INTEGER NOT NULL DEFAULT 1
    CHECK (hold_reminders_in_focus IN (0, 1));

UPDATE task SET remind_at = 20000, reminded_at = 20050 WHERE id = X'0190000000000000000000000000e002';
UPDATE prefs SET reminder_mode = 'chime', hold_reminders_in_focus = 0 WHERE id = 1;

-- M20: due-anchored reminders (OnDue { offset_days, hour, minute }) so
-- reminders automatically follow due-date edits and repeats without DST drift.
ALTER TABLE task ADD COLUMN remind_days INTEGER CHECK (remind_days IS NULL OR remind_days BETWEEN -365 AND 365);
ALTER TABLE task ADD COLUMN remind_min INTEGER CHECK (remind_min IS NULL OR remind_min BETWEEN 0 AND 1439);

UPDATE task SET remind_at = NULL, remind_days = 0, remind_min = 540, reminded_at = 20050 WHERE id = X'0190000000000000000000000000e002';

-- M22: lightweight per-card FSRS scheduling state.
CREATE TABLE card_schedule (
    block       BLOB    PRIMARY KEY CHECK (length(block) = 16)
                        REFERENCES block (id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED,
    due_day     INTEGER NOT NULL,
    last_day    INTEGER,
    stability   REAL    NOT NULL CHECK (stability > 0.0),
    difficulty  REAL    NOT NULL CHECK (difficulty >= 1.0 AND difficulty <= 10.0),
    reps        INTEGER NOT NULL CHECK (reps >= 0),
    lapses      INTEGER NOT NULL CHECK (lapses >= 0)
) STRICT;

INSERT INTO card_schedule (block, due_day, last_day, stability, difficulty, reps, lapses) VALUES
    (X'0190000000000000000000000000b005', 20770, 20767, 3.125, 7.25, 1, 0);

-- M24: a note's boxes and drawings share one paint order, so whatever is newest paints on top.
-- Before this, every box painted under every stroke, shape, and line whatever their numbers,
-- and the two counted apart. Lifting each note's drawings above its highest box keeps every
-- note looking as it did until something in it is reordered.
UPDATE stroke
SET seq = seq + (SELECT max(seq) + 1 FROM textbox WHERE textbox.space = stroke.space)
WHERE EXISTS (SELECT 1 FROM textbox WHERE textbox.space = stroke.space);

UPDATE shape
SET seq = seq + (SELECT max(seq) + 1 FROM textbox WHERE textbox.space = shape.space)
WHERE EXISTS (SELECT 1 FROM textbox WHERE textbox.space = shape.space);

UPDATE connection
SET seq = seq + (SELECT max(seq) + 1 FROM textbox WHERE textbox.space = connection.space)
WHERE EXISTS (SELECT 1 FROM textbox WHERE textbox.space = connection.space);

-- M24: an image can keep alt text, a short description of what it shows, which
-- exports, screen readers, and the Local AI tools read instead of the pixels.
-- It has a table of its own: adding a column to block would re-check every old
-- row, and only an image block, which the app enforces, ever has a row here.
CREATE TABLE block_alt (
    block   BLOB    PRIMARY KEY REFERENCES block (id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED,
    alt     TEXT    NOT NULL CHECK (length(alt) > 0)
) STRICT;

-- M29: each cloze of a card has a schedule of its own, keyed by its block and
-- its cloze number, where cloze 0 is a plain question and answer card. A
-- schedule kept before this was the whole card's, so it becomes cloze 0, which
-- each cloze studies by until it is graded itself.
CREATE TABLE card_cloze_schedule (
    block       BLOB    NOT NULL CHECK (length(block) = 16)
                        REFERENCES block (id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED,
    cloze       INTEGER NOT NULL CHECK (cloze BETWEEN 0 AND 65535),
    due_day     INTEGER NOT NULL,
    last_day    INTEGER,
    stability   REAL    NOT NULL CHECK (stability > 0.0),
    difficulty  REAL    NOT NULL CHECK (difficulty >= 1.0 AND difficulty <= 10.0),
    reps        INTEGER NOT NULL CHECK (reps >= 0),
    lapses      INTEGER NOT NULL CHECK (lapses >= 0),
    PRIMARY KEY (block, cloze)
) STRICT;

INSERT INTO card_cloze_schedule (block, cloze, due_day, last_day, stability, difficulty, reps, lapses)
SELECT block, 0, due_day, last_day, stability, difficulty, reps, lapses FROM card_schedule;

DROP TABLE card_schedule;

-- A suspended card stays out of study until it is turned back on.
CREATE TABLE card_suspended (
    block       BLOB    PRIMARY KEY CHECK (length(block) = 16)
                        REFERENCES block (id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED
) STRICT;

INSERT INTO card_cloze_schedule (block, cloze, due_day, last_day, stability, difficulty, reps, lapses) VALUES
    (X'0190000000000000000000000000b005', 2, 20780, 20770, 9.5, 5.5, 2, 1);

CREATE TABLE block_color (
    block   BLOB    PRIMARY KEY REFERENCES block (id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED,
    color   TEXT    NOT NULL CHECK (color IN ('red', 'orange', 'yellow', 'green', 'teal', 'blue', 'purple', 'pink'))
) STRICT;

INSERT INTO card_suspended (block) VALUES (X'0190000000000000000000000000b005');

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

-- M30: a canvas object locked in place, so a drag neither moves it nor picks
-- it: a box, a stroke, a shape, or a line, by its id. A table of its own, as
-- a card's colour has: an object has a row here only while it is locked.
CREATE TABLE locked (
    id      BLOB    PRIMARY KEY CHECK (length(id) = 16),
    space   BLOB    NOT NULL REFERENCES space (id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE INDEX locked_by_space ON locked (space);

-- M30a: a reminder to get up after a stretch at the desk, in minutes; 0 is
-- off, which every database starts as.
ALTER TABLE prefs ADD COLUMN move_every_min INTEGER NOT NULL DEFAULT 0
    CHECK (move_every_min BETWEEN 0 AND 240);

-- M30b: the one task board. Its columns, in order, with at most one that
-- counts as done. A deleted column stays as a row, so a card in the Trash
-- can still name it.
CREATE TABLE board_column (
    id          BLOB PRIMARY KEY CHECK (length(id) = 16),
    title       TEXT NOT NULL CHECK (length(trim(title)) > 0),
    ord         BLOB NOT NULL CHECK (length(ord) > 0),
    done        INTEGER NOT NULL CHECK (done IN (0, 1)),
    created_at  INTEGER NOT NULL,
    updated_at  INTEGER NOT NULL CHECK (updated_at >= created_at),
    deleted_at  INTEGER CHECK (deleted_at IS NULL OR deleted_at >= created_at)
) STRICT;

-- A card is a task with a column and a place in it. The list never shows a
-- card, and a task tracking a checklist line is never one.
ALTER TABLE task ADD COLUMN card_column BLOB
    REFERENCES board_column (id) DEFERRABLE INITIALLY DEFERRED
    CHECK (card_column IS NULL OR line_block IS NULL);
ALTER TABLE task ADD COLUMN card_ord BLOB
    CHECK ((card_ord IS NULL) = (card_column IS NULL));
CREATE INDEX task_by_column ON task (card_column) WHERE card_column IS NOT NULL;

-- Whether the Tasks page shows the board instead of the list.
ALTER TABLE ui_state ADD COLUMN tasks_board INTEGER NOT NULL DEFAULT 0
    CHECK (tasks_board IN (0, 1));

-- M30b: what a card holds beyond its title. Its labels belong to the board,
-- apart from the tags notes have. A deleted label stays as a row.
CREATE TABLE board_label (
    id          BLOB PRIMARY KEY CHECK (length(id) = 16),
    title       TEXT NOT NULL CHECK (length(trim(title)) > 0),
    color       TEXT NOT NULL CHECK (color IN ('red', 'orange', 'yellow', 'green', 'teal', 'blue', 'purple', 'pink')),
    ord         BLOB NOT NULL CHECK (length(ord) > 0),
    created_at  INTEGER NOT NULL,
    updated_at  INTEGER NOT NULL CHECK (updated_at >= created_at),
    deleted_at  INTEGER CHECK (deleted_at IS NULL OR deleted_at >= created_at)
) STRICT;

-- When the card came into its column, a description in plain text, its
-- checklist (a step a line: 1 or 0 for done, a tab, its text), its labels'
-- ids one after another, and the colour down its left edge.
ALTER TABLE task ADD COLUMN card_since INTEGER;
ALTER TABLE task ADD COLUMN card_description TEXT NOT NULL DEFAULT '';
ALTER TABLE task ADD COLUMN card_steps TEXT NOT NULL DEFAULT '';
ALTER TABLE task ADD COLUMN card_labels BLOB NOT NULL DEFAULT x''
    CHECK (length(card_labels) % 16 = 0);
ALTER TABLE task ADD COLUMN card_cover TEXT
    CHECK (card_cover IS NULL OR card_cover IN ('red', 'orange', 'yellow', 'green', 'teal', 'blue', 'purple', 'pink'));

-- A card already on the board has been in its column at least since it
-- last changed.
UPDATE task SET card_since = updated_at WHERE card_column IS NOT NULL;

-- The notes bar's folders. A note sits in one folder or at the top level,
-- and a folder in another or at the top level. A deleted folder stays as a
-- row; the notes and folders it held moved up before it was deleted.
CREATE TABLE folder (
    id          BLOB PRIMARY KEY CHECK (length(id) = 16),
    name        TEXT NOT NULL CHECK (length(trim(name)) > 0),
    parent      BLOB CHECK (parent IS NULL OR length(parent) = 16),
    created_at  INTEGER NOT NULL,
    updated_at  INTEGER NOT NULL CHECK (updated_at >= created_at),
    deleted_at  INTEGER CHECK (deleted_at IS NULL OR deleted_at >= created_at)
) STRICT;

-- The folder a note sits in, or NULL at the top level.
ALTER TABLE space ADD COLUMN folder BLOB CHECK (folder IS NULL OR length(folder) = 16);

-- A sound with the movement reminder, as well as its toast; off in every
-- database until someone turns it on.
ALTER TABLE prefs ADD COLUMN move_sound INTEGER NOT NULL DEFAULT 0
    CHECK (move_sound IN (0, 1));

-- Where a line bends through, in page units from the middle of its two ends,
-- so the bend follows when the ends move. Both are NULL for a line that runs
-- as its style does, and they are set together.
ALTER TABLE connection ADD COLUMN bend_x REAL;
ALTER TABLE connection ADD COLUMN bend_y REAL
    CHECK ((bend_x IS NULL) = (bend_y IS NULL));

-- How a box's text looks on a note space: its colour, a palette name as a border's is, its
-- size against Pages' text, and where its rows sit across the box. A box from before keeps
-- the text's own colour at Pages' size, on the left.
ALTER TABLE textbox ADD COLUMN text_color TEXT NOT NULL DEFAULT 'text'
    CHECK (text_color IN ('text', 'red', 'orange', 'yellow', 'green', 'teal', 'blue', 'purple', 'pink'));
ALTER TABLE textbox ADD COLUMN text_size TEXT NOT NULL DEFAULT 'm'
    CHECK (text_size IN ('s', 'm', 'l', 'xl'));
ALTER TABLE textbox ADD COLUMN text_align TEXT NOT NULL DEFAULT 'left'
    CHECK (text_align IN ('left', 'centre', 'right'));

-- M30c: a list line can sit up to three levels in, and a line can be a quote. Each
-- has a table of its own, as alt text and card colours have: block's kind CHECK can't
-- take a new kind without rebuilding block and every table that names it, so a quote
-- is stored as a paragraph with a row here. Only a list line, which the app enforces,
-- has a depth row, and only one past the top level. Links live in block.marks.
CREATE TABLE block_depth (
    block   BLOB    PRIMARY KEY REFERENCES block (id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED,
    depth   INTEGER NOT NULL CHECK (depth BETWEEN 1 AND 3)
) STRICT;
CREATE TABLE block_quote (
    block   BLOB    PRIMARY KEY REFERENCES block (id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED
) STRICT;

-- M30d: which notes each block links to, so a note can list the notes that link to it
-- without reading every document. The links themselves live in block.marks as n tokens;
-- the writer rewrites a block's rows here with the block, in the same statement batch.
-- A target has no foreign key: a link outlives a note deleted for good, and shows its
-- last title struck through.
CREATE TABLE note_link (
    block   BLOB    NOT NULL REFERENCES block (id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED,
    target  BLOB    NOT NULL CHECK (length(target) = 16),
    PRIMARY KEY (block, target)
) STRICT;
CREATE INDEX note_link_target ON note_link (target);

-- M30f: earlier versions of a note. A version holds the note's document rows, deflated,
-- in `body`; `hash` is the SHA-256 of the rows before compression, so an unchanged note
-- keeps no second copy. `schema` is the user_version the rows were read at. A version
-- goes with its note when the note is deleted for good, and stays while it is in the
-- Trash. `version` is a rowid: versions live only in this file and never cross to the
-- model.
CREATE TABLE note_version (
    version INTEGER PRIMARY KEY,
    space   BLOB    NOT NULL REFERENCES space (id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED,
    at      INTEGER NOT NULL,
    schema  INTEGER NOT NULL CHECK (schema > 0),
    hash    BLOB    NOT NULL CHECK (length(hash) = 32),
    size    INTEGER NOT NULL CHECK (size = length(body)),
    body    BLOB    NOT NULL
) STRICT;
CREATE INDEX note_version_space ON note_version (space, at);
-- The images a version shows, so the launch's cleanup of unused images keeps them.
CREATE TABLE note_version_image (
    version INTEGER NOT NULL REFERENCES note_version (version) ON DELETE CASCADE,
    image   TEXT    NOT NULL CHECK (length(image) = 64),
    PRIMARY KEY (version, image)
) STRICT, WITHOUT ROWID;
CREATE INDEX note_version_image_image ON note_version_image (image);

-- M31: what AI apps may see, and who made a version. A folder shared with AI apps shares
-- the notes in it and in the folders inside it; only the Focus UI changes it. A version an
-- AI app's change kept names the app (a display name, such as "Claude Code") and the model
-- the agent said it runs, or NULL; both are NULL for your own versions. `ai_since` is when
-- the app's first change that version holds was kept: later changes by the same app and
-- model fold into it for five minutes from then, never longer. NULL for your own versions.
ALTER TABLE folder ADD COLUMN shared_with_ai INTEGER NOT NULL DEFAULT 0 CHECK (shared_with_ai IN (0, 1));
ALTER TABLE note_version ADD COLUMN ai_app TEXT CHECK (ai_app IS NULL OR length(trim(ai_app)) > 0);
ALTER TABLE note_version ADD COLUMN ai_model TEXT CHECK (ai_model IS NULL OR ai_app IS NOT NULL);
ALTER TABLE note_version ADD COLUMN ai_since INTEGER CHECK (ai_since IS NULL OR ai_app IS NOT NULL);
CREATE INDEX note_version_ai ON note_version (space) WHERE ai_app IS NOT NULL;

-- M31e: boxes on a note space look like cards, and notes gain dividers, callouts, tables,
-- note cards, link cards, other names, and details. Every table and column the milestone
-- needs comes in this one migration, so its rounds never race for a number; nothing writes
-- them until the rounds after it.

-- A box's frame: 'card' paints a padded, rounded frame with a fill around the text, 'plain'
-- the look boxes had before. Every box takes the card, the ones from before too. A box that
-- holds only a flashcard, only code, or only an image, and a box on a PDF, paints plain by
-- rule, so its row says 'card' all the same. `min_height` is the least height a box keeps,
-- in canvas units as `width` is, or NULL when its text alone sets its height; its text can
-- still make it taller. `x`, `y`, and `width` keep meaning the text's own rectangle.
ALTER TABLE textbox ADD COLUMN frame TEXT NOT NULL DEFAULT 'card'
    CHECK (frame IN ('card', 'plain'));
ALTER TABLE textbox ADD COLUMN min_height REAL
    CHECK (min_height IS NULL OR min_height > 0);

-- The new kinds of block are each a paragraph with a row in a table of its own, as a quote
-- is (migration 36): block's kind CHECK can't take a new kind without rebuilding block and
-- every table that names it. Each row goes with its block. Which kind of paragraph may have
-- which row is the app's rule, and a row on the wrong block makes the load Corrupt.

-- A divider: a paragraph with no text.
CREATE TABLE block_rule (
    block   BLOB    PRIMARY KEY REFERENCES block (id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED
) STRICT;

-- A callout: its text is the title, a line break, then the body. `look` is one of five.
-- `name` is the callout's type as an imported Markdown file wrote it, such as 'success' for
-- a tip, so it goes back out as it came in; NULL for one made in Flumen, which writes its
-- look. A folded callout shows only its title.
CREATE TABLE block_callout (
    block   BLOB    PRIMARY KEY REFERENCES block (id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED,
    look    TEXT    NOT NULL CHECK (look IN ('note', 'tip', 'warning', 'danger', 'question')),
    name    TEXT    CHECK (name IS NULL OR length(name) > 0),
    folded  INTEGER NOT NULL CHECK (folded IN (0, 1))
) STRICT;

-- A table: its text holds the cells, parted by tabs, and the rows, parted by line breaks.
-- `cols` is how many columns it has, `header` whether its first row is a header, and `align`
-- one letter per column: 'l', 'c', or 'r', or '-' for a column with no alignment of its own.
CREATE TABLE block_table (
    block   BLOB    PRIMARY KEY REFERENCES block (id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED,
    cols    INTEGER NOT NULL CHECK (cols BETWEEN 1 AND 12),
    header  INTEGER NOT NULL CHECK (header IN (0, 1)),
    align   TEXT    NOT NULL CHECK (length(align) = cols AND align NOT GLOB '*[^lcr-]*')
) STRICT;

-- A note card: an empty paragraph alone in its box, which shows another note. The target has
-- no foreign key, as a note link's has none (migration 37): a card outlives a note deleted
-- for good and shows `title`, the title it last showed, struck through. A card also writes a
-- note_link row, so the note it shows counts it in Linked from.
CREATE TABLE block_embed (
    block   BLOB    PRIMARY KEY REFERENCES block (id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED,
    target  BLOB    NOT NULL CHECK (length(target) = 16),
    title   TEXT    NOT NULL CHECK (length(title) > 0)
) STRICT;
CREATE INDEX block_embed_target ON block_embed (target);

-- A link card: a paragraph alone in its box, whose text is the title, and the address it
-- opens. Flumen never fetches it.
CREATE TABLE block_link (
    block   BLOB    PRIMARY KEY REFERENCES block (id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED,
    url     TEXT    NOT NULL CHECK (length(url) BETWEEN 1 AND 2048)
) STRICT;

-- A note's other names, which links and search find it by, and its details, each a key and
-- a value, both in the order the note shows them. A note's rows are rewritten with it, as
-- its tags are, and go with it when it is deleted for good.
CREATE TABLE space_name (
    space   BLOB    NOT NULL REFERENCES space (id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED,
    ord     INTEGER NOT NULL CHECK (ord >= 0),
    name    TEXT    NOT NULL CHECK (length(trim(name)) > 0),
    PRIMARY KEY (space, ord)
) STRICT;
CREATE TABLE space_detail (
    space   BLOB    NOT NULL REFERENCES space (id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED,
    ord     INTEGER NOT NULL CHECK (ord >= 0),
    key     TEXT    NOT NULL CHECK (length(trim(key)) > 0),
    value   TEXT    NOT NULL,
    PRIMARY KEY (space, ord)
) STRICT;

-- What migration 41's Rust step plans for these rows: the three captures and the capture
-- box's draft each become a note. The line from before blocks had a time takes the
-- Inbox's last change, 5000, as does the draft.
CREATE TEMP TABLE inbox_note (
    id          BLOB    PRIMARY KEY,
    title       TEXT,
    created_at  INTEGER NOT NULL,
    updated_at  INTEGER NOT NULL
);
CREATE TEMP TABLE inbox_move (block BLOB PRIMARY KEY, note BLOB NOT NULL);
CREATE TEMP TABLE inbox_drop (block BLOB PRIMARY KEY);
CREATE TEMP TABLE inbox_draft (
    id          BLOB    PRIMARY KEY,
    note        BLOB    NOT NULL,
    ord         BLOB    NOT NULL,
    text        TEXT    NOT NULL,
    created_at  INTEGER NOT NULL
);
INSERT INTO inbox_note (id, title, created_at, updated_at) VALUES
    (X'0190000000000000000000000000b201', 'Call the plumber', 4000, 4000),
    (X'0190000000000000000000000000b202', 'Ideas for the talk', 4500, 4500),
    (X'0190000000000000000000000000b204', 'an older line', 5000, 5000),
    (X'44524146540070008000000000000001', 'half a thought', 5000, 5000);
INSERT INTO inbox_move (block, note) VALUES
    (X'0190000000000000000000000000b201', X'0190000000000000000000000000b201'),
    (X'0190000000000000000000000000b202', X'0190000000000000000000000000b202'),
    (X'0190000000000000000000000000b203', X'0190000000000000000000000000b202'),
    (X'0190000000000000000000000000b204', X'0190000000000000000000000000b204');
INSERT INTO inbox_draft (id, note, ord, text, created_at) VALUES
    (X'64524146540070008000000000000000', X'44524146540070008000000000000001', X'80000001', 'half a thought', 5000),
    (X'64524146540070008000000000000001', X'44524146540070008000000000000001', X'80000101', 'on two lines', 5000);

-- M32: 1.0's Inbox empties into scratch notes. 2.0 never shows the Inbox, so a capture
-- left in it was hidden. Each capture becomes a note page of its own tagged `scratch`,
-- named after its first line, at the time it was captured. Its blocks move with their
-- ids, so their ink, images, cards' schedules, quotes, and tracked lines come along. The
-- capture box's unsent text becomes a note too. The Inbox row stays, empty: the store
-- still needs it.
--
-- The Rust step `inbox_split::plan` runs first, in this transaction, and fills four
-- temporary tables: `inbox_note` (each new note), `inbox_move` (each Inbox block and its
-- note), `inbox_drop` (empty paragraphs no note needs), and `inbox_draft` (the draft's
-- lines). Everything below writes from them.

INSERT INTO space (id, layout, title, created_at, updated_at, auto_title)
SELECT id, 'pages', title, created_at, updated_at, 1 FROM temp.inbox_note;

-- The scratch tag, made when no tag of that name exists, as 2.0 makes it. Its id spells
-- "SCRAT" as the Inbox's spells "INBOX".
INSERT INTO tag (id, name, created_at)
SELECT X'53435241540070008000000000000001', 'scratch', (SELECT min(created_at) FROM temp.inbox_note)
WHERE EXISTS (SELECT 1 FROM temp.inbox_note)
    AND NOT EXISTS (SELECT 1 FROM tag WHERE lower(name) = 'scratch');

INSERT INTO space_tag (space, tag)
SELECT note.id, (SELECT id FROM tag WHERE lower(name) = 'scratch' ORDER BY created_at, id LIMIT 1)
FROM temp.inbox_note AS note;

DROP TRIGGER block_space_is_fixed;

UPDATE block SET space = move.note FROM temp.inbox_move AS move WHERE block.id = move.block;

CREATE TRIGGER block_space_is_fixed
BEFORE UPDATE OF space ON block
WHEN NEW.space IS NOT OLD.space
BEGIN
    SELECT RAISE(ABORT, 'block.space is fixed at creation');
END;

UPDATE stroke SET space = move.note FROM temp.inbox_move AS move WHERE stroke.block = move.block;

UPDATE task SET line_space = move.note FROM temp.inbox_move AS move
WHERE task.line_block = move.block AND task.line_space = X'494e424f580070008000000000000001';

DELETE FROM block WHERE id IN (SELECT block FROM temp.inbox_drop);

INSERT INTO block (id, space, ord, kind, done, text, marks, created_at)
SELECT id, note, ord, 'p', 0, text, '', created_at FROM temp.inbox_draft;

UPDATE ui_state SET capture_draft = '' WHERE EXISTS (SELECT 1 FROM temp.inbox_draft);

DROP TABLE temp.inbox_note;
DROP TABLE temp.inbox_move;
DROP TABLE temp.inbox_drop;
DROP TABLE temp.inbox_draft;

-- M32: a box's border can be an exact colour from elsewhere, such as `#ff8800` from an
-- imported canvas, which paints as it is. `border_hex` keeps it as `#rrggbb`, and `border`
-- the palette colour nearest it, which the CHECK below asks for alongside it.
-- An older Flumen doesn't open the database at all once this has run: it refuses a newer
-- one. NULL when the border is a palette colour or none. Fills, text, and lines keep
-- palette colours only.
ALTER TABLE textbox ADD COLUMN border_hex TEXT
    CHECK (border_hex IS NULL OR (border IS NOT NULL AND length(border_hex) = 7
        AND border_hex GLOB '#[0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f]'));

-- NULL keeps the sizing behavior of existing text boxes.
ALTER TABLE textbox ADD COLUMN fixed_width INTEGER CHECK(fixed_width IN (0,1));

-- A note page's cover image: the stored image's hash, and where its
-- vertical focal point sits, 0 (top) to 1000 (bottom). NULL has no cover.
ALTER TABLE space ADD COLUMN cover TEXT CHECK(cover IS NULL OR (length(cover) = 64 AND cover NOT GLOB '*[^0-9a-f]*'));
ALTER TABLE space ADD COLUMN cover_y INTEGER CHECK(cover_y IS NULL OR cover_y BETWEEN 0 AND 1000);

-- The hardest grade a card got on the day it was last studied, 1 (Again) to
-- 4 (Easy). NULL for a card last studied before Flumen kept grades.
ALTER TABLE card_cloze_schedule ADD COLUMN last_grade INTEGER CHECK (last_grade BETWEEN 1 AND 4);
UPDATE card_cloze_schedule SET last_grade = 2 WHERE cloze = 2;

-- The playlist someone listens to while they focus: its web address, or NULL,
-- and whether it opens as a session starts.
ALTER TABLE prefs ADD COLUMN playlist TEXT CHECK (playlist IS NULL OR length(playlist) BETWEEN 1 AND 2048);
ALTER TABLE prefs ADD COLUMN playlist_with_sessions INTEGER NOT NULL DEFAULT 0
    CHECK (playlist_with_sessions IN (0, 1));
UPDATE prefs SET playlist = 'https://example.com/study', playlist_with_sessions = 1 WHERE id = 1;
PRAGMA user_version = 46;
