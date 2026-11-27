CREATE TABLE space (
    id          BLOB    PRIMARY KEY CHECK (length(id) = 16),
    layout      TEXT    NOT NULL CHECK (layout IN ('pages', 'canvas')),
    title       TEXT    CHECK (title IS NULL OR length(trim(title)) > 0),
    created_at  INTEGER NOT NULL,
    updated_at  INTEGER NOT NULL CHECK (updated_at >= created_at),
    trashed_at  INTEGER CHECK (trashed_at IS NULL OR trashed_at >= created_at)
) STRICT;

CREATE TRIGGER space_layout_is_fixed
BEFORE UPDATE OF layout ON space
WHEN NEW.layout IS NOT OLD.layout
BEGIN
    SELECT RAISE(ABORT, 'space.layout is fixed at creation');
END;

CREATE TABLE ui_state (
    id          INTEGER PRIMARY KEY CHECK (id = 1),
    page        TEXT    NOT NULL CHECK (page IN ('home', 'spaces', 'focus', 'tasks')),
    open_space  BLOB    REFERENCES space (id) ON DELETE SET NULL DEFERRABLE INITIALLY DEFERRED
) STRICT;

INSERT INTO ui_state (id, page, open_space) VALUES (1, 'spaces', NULL);
