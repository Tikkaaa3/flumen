-- Focus 2.0, M16: a session on many tasks, and the session a person sees from Start until
-- they end it. M19 folds this into its one 1.0-to-2.0 migration, which also drops the
-- `session.task` and `timer.pick_task` columns this one leaves empty.

-- Each task a session worked on, with its share of the session's focused time. The share is
-- stored so that an old session keeps its numbers when its tasks are edited later.
CREATE TABLE session_task (
    session    BLOB    NOT NULL REFERENCES session (id) DEFERRABLE INITIALLY DEFERRED,
    task       BLOB    NOT NULL REFERENCES task (id) DEFERRABLE INITIALLY DEFERRED,
    worked_ms  INTEGER NOT NULL CHECK (worked_ms >= 0),
    PRIMARY KEY (session, task)
) STRICT, WITHOUT ROWID;
CREATE INDEX session_task_by_task ON session_task (task);

INSERT INTO session_task (session, task, worked_ms)
SELECT id, task, worked_ms FROM session WHERE task IS NOT NULL;
UPDATE session SET task = NULL;

-- The tasks "Working on" names, as `timer_pick` holds its notes.
CREATE TABLE timer_pick_task (
    task BLOB PRIMARY KEY REFERENCES task (id) DEFERRABLE INITIALLY DEFERRED
) STRICT;

INSERT INTO timer_pick_task (task) SELECT pick_task FROM timer WHERE pick_task IS NOT NULL;
UPDATE timer SET pick_task = NULL;

-- When the session a person sees started, while one is on, and whether it started with notes
-- picked, so only those notes open until it ends.
ALTER TABLE timer ADD COLUMN run_started_at INTEGER;
ALTER TABLE timer ADD COLUMN run_restricted INTEGER NOT NULL DEFAULT 0 CHECK (run_restricted IN (0, 1));
-- No mode is picked, so the session counts up like the stopwatch.
ALTER TABLE timer ADD COLUMN no_mode INTEGER NOT NULL DEFAULT 0 CHECK (no_mode IN (0, 1));

-- A timer already running, paused, or waiting is inside a session that restricts nothing.
UPDATE timer SET run_started_at = high_water WHERE state != 'idle';
