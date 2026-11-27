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
