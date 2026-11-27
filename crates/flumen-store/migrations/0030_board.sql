-- M30b: the one task board. Its columns, in order, with at most one that
-- counts as done. A deleted column stays as a row, so a card in the Trash
-- can still name it.
CREATE TABLE board_column (
    id          BLOB PRIMARY KEY CHECK (length(id) = 16),
    title       TEXT NOT NULL CHECK (length(trim(title)) > 0),
    ord         BLOB NOT NULL CHECK (length(ord) > 0),
    done        INTEGER NOT NULL CHECK (done IN (0, 1)),
    created_at  INTEGER NOT NULL,
    updated_at  INTEGER NOT NULL CHECK (updated_at >= created_at),
    deleted_at  INTEGER CHECK (deleted_at IS NULL OR deleted_at >= created_at)
) STRICT;

-- A card is a task with a column and a place in it. The list never shows a
-- card, and a task tracking a checklist line is never one.
ALTER TABLE task ADD COLUMN card_column BLOB
    REFERENCES board_column (id) DEFERRABLE INITIALLY DEFERRED
    CHECK (card_column IS NULL OR line_block IS NULL);
ALTER TABLE task ADD COLUMN card_ord BLOB
    CHECK ((card_ord IS NULL) = (card_column IS NULL));
CREATE INDEX task_by_column ON task (card_column) WHERE card_column IS NOT NULL;

-- Whether the Tasks page shows the board instead of the list.
ALTER TABLE ui_state ADD COLUMN tasks_board INTEGER NOT NULL DEFAULT 0
    CHECK (tasks_board IN (0, 1));
