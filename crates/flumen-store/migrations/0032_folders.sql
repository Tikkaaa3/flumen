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
