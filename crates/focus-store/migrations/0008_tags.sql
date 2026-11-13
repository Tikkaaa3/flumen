-- Tags and the star. name has no unique index: one batch can rename a tag and
-- make another with its old name, and its rows may apply in either order. The
-- model keeps names unique without regard to case, and load rejects two tags
-- whose names differ only in case.
CREATE TABLE tag (
    id          BLOB    PRIMARY KEY CHECK (length(id) = 16),
    name        TEXT    NOT NULL CHECK (length(name) BETWEEN 1 AND 40),
    created_at  INTEGER NOT NULL
) STRICT;

-- Which tags a Space carries. A Space's rows are rewritten with the Space.
CREATE TABLE space_tag (
    space  BLOB NOT NULL REFERENCES space (id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED,
    tag    BLOB NOT NULL REFERENCES tag (id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED,
    PRIMARY KEY (space, tag)
) STRICT;

CREATE INDEX space_tag_by_tag ON space_tag (tag);

ALTER TABLE space ADD COLUMN favorite INTEGER NOT NULL DEFAULT 0 CHECK (favorite IN (0, 1));

CREATE TRIGGER inbox_unstarred
BEFORE UPDATE OF favorite ON space
WHEN OLD.id = X'494e424f580070008000000000000001' AND NEW.favorite <> 0
BEGIN
    SELECT RAISE(ABORT, 'the Inbox cannot be starred');
END;

CREATE TRIGGER inbox_untagged
BEFORE INSERT ON space_tag
WHEN NEW.space = X'494e424f580070008000000000000001'
BEGIN
    SELECT RAISE(ABORT, 'the Inbox cannot be tagged');
END;

CREATE TRIGGER inbox_untagged_on_update
BEFORE UPDATE OF space ON space_tag
WHEN NEW.space = X'494e424f580070008000000000000001'
BEGIN
    SELECT RAISE(ABORT, 'the Inbox cannot be tagged');
END;
