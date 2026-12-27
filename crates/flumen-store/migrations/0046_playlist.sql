-- The playlist someone listens to while they focus: its web address, or NULL,
-- and whether it opens as a session starts.
ALTER TABLE prefs ADD COLUMN playlist TEXT CHECK (playlist IS NULL OR length(playlist) BETWEEN 1 AND 2048);
ALTER TABLE prefs ADD COLUMN playlist_with_sessions INTEGER NOT NULL DEFAULT 0
    CHECK (playlist_with_sessions IN (0, 1));
