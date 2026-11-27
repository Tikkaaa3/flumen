-- M30b: what a card holds beyond its title. Its labels belong to the board,
-- apart from the tags notes have. A deleted label stays as a row.
CREATE TABLE board_label (
    id          BLOB PRIMARY KEY CHECK (length(id) = 16),
    title       TEXT NOT NULL CHECK (length(trim(title)) > 0),
    color       TEXT NOT NULL CHECK (color IN ('red', 'orange', 'yellow', 'green', 'teal', 'blue', 'purple', 'pink')),
    ord         BLOB NOT NULL CHECK (length(ord) > 0),
    created_at  INTEGER NOT NULL,
    updated_at  INTEGER NOT NULL CHECK (updated_at >= created_at),
    deleted_at  INTEGER CHECK (deleted_at IS NULL OR deleted_at >= created_at)
) STRICT;

-- When the card came into its column, a description in plain text, its
-- checklist (a step a line: 1 or 0 for done, a tab, its text), its labels'
-- ids one after another, and the colour down its left edge.
ALTER TABLE task ADD COLUMN card_since INTEGER;
ALTER TABLE task ADD COLUMN card_description TEXT NOT NULL DEFAULT '';
ALTER TABLE task ADD COLUMN card_steps TEXT NOT NULL DEFAULT '';
ALTER TABLE task ADD COLUMN card_labels BLOB NOT NULL DEFAULT x''
    CHECK (length(card_labels) % 16 = 0);
ALTER TABLE task ADD COLUMN card_cover TEXT
    CHECK (card_cover IS NULL OR card_cover IN ('red', 'orange', 'yellow', 'green', 'teal', 'blue', 'purple', 'pink'));

-- A card already on the board has been in its column at least since it
-- last changed.
UPDATE task SET card_since = updated_at WHERE card_column IS NOT NULL;
