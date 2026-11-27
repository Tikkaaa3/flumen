-- M30a: a reminder to get up after a stretch at the desk, in minutes; 0 is
-- off, which every database starts as.
ALTER TABLE prefs ADD COLUMN move_every_min INTEGER NOT NULL DEFAULT 0
    CHECK (move_every_min BETWEEN 0 AND 240);
