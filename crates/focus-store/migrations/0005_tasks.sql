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
    high_water    INTEGER NOT NULL,
    CHECK ((state = 'idle') = (phase IS NULL)),
    CHECK ((state = 'running') = (since IS NOT NULL)),
    CHECK ((session IS NOT NULL) = (state IN ('running', 'paused') AND phase = 'focus'))
) STRICT;

INSERT INTO timer (id, state, mode, banked_ms, done_in_cycle, high_water)
VALUES (1, 'idle', 'pomodoro', 0, 0, 0);

CREATE TABLE timer_pick (
    space BLOB PRIMARY KEY REFERENCES space (id) DEFERRABLE INITIALLY DEFERRED
) STRICT;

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

INSERT INTO prefs (id, focus_min, short_min, long_min, long_every, countdown_min, sound, notify)
VALUES (1, 25, 5, 15, 4, 10, 1, 0);

ALTER TABLE ui_state ADD COLUMN tasks_view TEXT NOT NULL DEFAULT 'all' CHECK (tasks_view IN ('today', 'upcoming', 'all'));
