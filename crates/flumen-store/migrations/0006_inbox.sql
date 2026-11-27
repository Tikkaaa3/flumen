-- NULL for a block stored before this migration.
ALTER TABLE block ADD COLUMN created_at INTEGER;
ALTER TABLE space ADD COLUMN opened_at INTEGER;
ALTER TABLE ui_state ADD COLUMN capture_draft TEXT NOT NULL DEFAULT '';

-- A file no one has made a Space in opens on Home. This runs before the
-- Inbox row exists, so the Inbox doesn't count.
UPDATE ui_state SET page = 'home' WHERE NOT EXISTS (SELECT 1 FROM space);

-- The Inbox. Its id is SpaceId::INBOX, and its times are never shown.
INSERT INTO space (id, layout, title, created_at, updated_at, trashed_at)
VALUES (X'494e424f580070008000000000000001', 'pages', NULL, 0, 0, NULL);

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
