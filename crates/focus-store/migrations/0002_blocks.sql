CREATE TABLE block (
    id      BLOB    PRIMARY KEY CHECK (length(id) = 16),
    space   BLOB    NOT NULL REFERENCES space (id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED,
    ord     BLOB    NOT NULL CHECK (length(ord) > 0 AND substr(ord, -1) != x'00'),
    kind    TEXT    NOT NULL CHECK (kind IN ('p', 'h1', 'h2', 'h3', 'bullet', 'number', 'check', 'code')),
    done    INTEGER NOT NULL CHECK (done IN (0, 1) AND (done = 0 OR kind = 'check')),
    text    TEXT    NOT NULL,
    marks   TEXT    NOT NULL CHECK (kind != 'code' OR marks = '')
) STRICT;

CREATE INDEX block_by_space ON block (space, ord);

CREATE TRIGGER block_space_is_fixed
BEFORE UPDATE OF space ON block
WHEN NEW.space IS NOT OLD.space
BEGIN
    SELECT RAISE(ABORT, 'block.space is fixed at creation');
END;
