-- Focus 2.0, M17a: PDFs. M19 folds this into its one 1.0-to-2.0 migration.

-- A PDF note's file. Linked (kept = 0), it is the file at `path`, which Focus never copies. Kept
-- (kept = 1), it is Focus's copy in the data folder's `pdfs` folder, named by `hash`, and `path` is
-- where it came from. `hash` is the SHA-256 of the bytes as Focus last read them, and `modified`
-- the file's last write time in milliseconds then.
--
-- The PDF note's space row says 'pages': SQLite can't relax space's layout CHECK in place, and
-- rebuilding space would rewrite every table that points at it. Until M19's migration gives the
-- layout a 'pdf' value, a space with a pdf row is a PDF note, and it has no block rows.
CREATE TABLE pdf (
    space    BLOB    PRIMARY KEY REFERENCES space (id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED,
    path     TEXT    NOT NULL CHECK (length(trim(path)) > 0),
    hash     TEXT    NOT NULL CHECK (length(hash) = 64),
    size     INTEGER NOT NULL CHECK (size >= 0),
    modified INTEGER,
    pages    INTEGER NOT NULL CHECK (pages >= 0),
    kept     INTEGER NOT NULL CHECK (kept IN (0, 1))
) STRICT;

CREATE INDEX pdf_kept_by_hash ON pdf (hash) WHERE kept = 1;

-- A PDF's own text, a row per page from 0, which search reads.
CREATE TABLE pdf_page (
    space BLOB    NOT NULL REFERENCES space (id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED,
    page  INTEGER NOT NULL CHECK (page >= 0),
    text  TEXT    NOT NULL,
    UNIQUE (space, page)
) STRICT;

-- As migration 9's indexes: external content, written by triggers in the statement that writes the
-- row, so one transaction holds both.
CREATE VIRTUAL TABLE pdf_fts USING fts5 (
    text,
    content = 'pdf_page',
    tokenize = 'unicode61 remove_diacritics 2',
    prefix = '2 3'
);

CREATE TRIGGER pdf_fts_insert AFTER INSERT ON pdf_page
BEGIN
    INSERT INTO pdf_fts (rowid, text) VALUES (NEW.rowid, NEW.text);
END;

CREATE TRIGGER pdf_fts_delete AFTER DELETE ON pdf_page
BEGIN
    INSERT INTO pdf_fts (pdf_fts, rowid, text) VALUES ('delete', OLD.rowid, OLD.text);
END;

CREATE TRIGGER pdf_fts_update AFTER UPDATE OF text ON pdf_page
WHEN NEW.text IS NOT OLD.text
BEGIN
    INSERT INTO pdf_fts (pdf_fts, rowid, text) VALUES ('delete', OLD.rowid, OLD.text);
    INSERT INTO pdf_fts (rowid, text) VALUES (NEW.rowid, NEW.text);
END;
