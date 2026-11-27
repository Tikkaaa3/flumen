-- A sound with the movement reminder, as well as its toast; off in every
-- database until someone turns it on.
ALTER TABLE prefs ADD COLUMN move_sound INTEGER NOT NULL DEFAULT 0
    CHECK (move_sound IN (0, 1));
