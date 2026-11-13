-- Full-text search over block text, task titles, and Space titles. Each index
-- is an external-content FTS5 table: it stores no text of its own and points
-- at its row by rowid. The triggers write the index inside the statement that
-- writes the row, so one transaction holds both and a kill can't split them.
-- Nothing may VACUUM this file, because VACUUM can renumber those rowids. A
-- migration that rebuilds block, task, or space must end with a 'rebuild' of
-- its index for the same reason.
--
-- Trashed Spaces and deleted tasks stay indexed. Search leaves them out, so a
-- restore needs no reindex.

CREATE VIRTUAL TABLE block_fts USING fts5 (
    text,
    content = 'block',
    tokenize = 'unicode61 remove_diacritics 2',
    prefix = '2 3'
);

CREATE TRIGGER block_fts_insert AFTER INSERT ON block
BEGIN
    INSERT INTO block_fts (rowid, text) VALUES (NEW.rowid, NEW.text);
END;

CREATE TRIGGER block_fts_delete AFTER DELETE ON block
BEGIN
    INSERT INTO block_fts (block_fts, rowid, text) VALUES ('delete', OLD.rowid, OLD.text);
END;

CREATE TRIGGER block_fts_update AFTER UPDATE OF text ON block
WHEN NEW.text IS NOT OLD.text
BEGIN
    INSERT INTO block_fts (block_fts, rowid, text) VALUES ('delete', OLD.rowid, OLD.text);
    INSERT INTO block_fts (rowid, text) VALUES (NEW.rowid, NEW.text);
END;

CREATE VIRTUAL TABLE task_fts USING fts5 (
    title,
    content = 'task',
    tokenize = 'unicode61 remove_diacritics 2',
    prefix = '2 3'
);

CREATE TRIGGER task_fts_insert AFTER INSERT ON task
BEGIN
    INSERT INTO task_fts (rowid, title) VALUES (NEW.rowid, NEW.title);
END;

CREATE TRIGGER task_fts_delete AFTER DELETE ON task
BEGIN
    INSERT INTO task_fts (task_fts, rowid, title) VALUES ('delete', OLD.rowid, OLD.title);
END;

CREATE TRIGGER task_fts_update AFTER UPDATE OF title ON task
WHEN NEW.title IS NOT OLD.title
BEGIN
    INSERT INTO task_fts (task_fts, rowid, title) VALUES ('delete', OLD.rowid, OLD.title);
    INSERT INTO task_fts (rowid, title) VALUES (NEW.rowid, NEW.title);
END;

-- The Inbox and an untitled Space have a NULL title, which indexes as no words.
CREATE VIRTUAL TABLE space_fts USING fts5 (
    title,
    content = 'space',
    tokenize = 'unicode61 remove_diacritics 2',
    prefix = '2 3'
);

CREATE TRIGGER space_fts_insert AFTER INSERT ON space
BEGIN
    INSERT INTO space_fts (rowid, title) VALUES (NEW.rowid, NEW.title);
END;

CREATE TRIGGER space_fts_delete AFTER DELETE ON space
BEGIN
    INSERT INTO space_fts (space_fts, rowid, title) VALUES ('delete', OLD.rowid, OLD.title);
END;

CREATE TRIGGER space_fts_update AFTER UPDATE OF title ON space
WHEN NEW.title IS NOT OLD.title
BEGIN
    INSERT INTO space_fts (space_fts, rowid, title) VALUES ('delete', OLD.rowid, OLD.title);
    INSERT INTO space_fts (rowid, title) VALUES (NEW.rowid, NEW.title);
END;

INSERT INTO block_fts (block_fts) VALUES ('rebuild');
INSERT INTO task_fts (task_fts) VALUES ('rebuild');
INSERT INTO space_fts (space_fts) VALUES ('rebuild');
