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
