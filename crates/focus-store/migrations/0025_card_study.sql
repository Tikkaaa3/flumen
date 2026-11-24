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
