-- Focus 2.0, M11b: notes named after their first line, and tag colours. M19 folds
-- this into its one 1.0-to-2.0 migration.

-- Whether a note's title follows the first line of its text. A note no one named
-- does; renaming it fixes the name. The Inbox's never follows.
ALTER TABLE space ADD COLUMN auto_title INTEGER NOT NULL DEFAULT 0 CHECK (auto_title IN (0, 1));

UPDATE space SET auto_title = 1
WHERE title IS NULL AND id <> X'494e424f580070008000000000000001';

-- The colour picked for a tag's chips, or NULL while it takes one from its name.
ALTER TABLE tag ADD COLUMN color TEXT
    CHECK (color IS NULL OR color IN ('red', 'orange', 'yellow', 'green', 'teal', 'blue', 'purple', 'pink'));
