-- M31e: boxes on a note space look like cards, and notes gain dividers, callouts, tables,
-- note cards, link cards, other names, and details. Every table and column the milestone
-- needs comes in this one migration, so its rounds never race for a number; nothing writes
-- them until the rounds after it.

-- A box's frame: 'card' paints a padded, rounded frame with a fill around the text, 'plain'
-- the look boxes had before. Every box takes the card, the ones from before too. A box that
-- holds only a flashcard, only code, or only an image, and a box on a PDF, paints plain by
-- rule, so its row says 'card' all the same. `min_height` is the least height a box keeps,
-- in canvas units as `width` is, or NULL when its text alone sets its height; its text can
-- still make it taller. `x`, `y`, and `width` keep meaning the text's own rectangle.
ALTER TABLE textbox ADD COLUMN frame TEXT NOT NULL DEFAULT 'card'
    CHECK (frame IN ('card', 'plain'));
ALTER TABLE textbox ADD COLUMN min_height REAL
    CHECK (min_height IS NULL OR min_height > 0);

-- The new kinds of block are each a paragraph with a row in a table of its own, as a quote
-- is (migration 36): block's kind CHECK can't take a new kind without rebuilding block and
-- every table that names it. Each row goes with its block. Which kind of paragraph may have
-- which row is the app's rule, and a row on the wrong block makes the load Corrupt.

-- A divider: a paragraph with no text.
CREATE TABLE block_rule (
    block   BLOB    PRIMARY KEY REFERENCES block (id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED
) STRICT;

-- A callout: its text is the title, a line break, then the body. `look` is one of five.
-- `name` is the callout's type as an imported Markdown file wrote it, such as 'success' for
-- a tip, so it goes back out as it came in; NULL for one made in Flumen, which writes its
-- look. A folded callout shows only its title.
CREATE TABLE block_callout (
    block   BLOB    PRIMARY KEY REFERENCES block (id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED,
    look    TEXT    NOT NULL CHECK (look IN ('note', 'tip', 'warning', 'danger', 'question')),
    name    TEXT    CHECK (name IS NULL OR length(name) > 0),
    folded  INTEGER NOT NULL CHECK (folded IN (0, 1))
) STRICT;

-- A table: its text holds the cells, parted by tabs, and the rows, parted by line breaks.
-- `cols` is how many columns it has, `header` whether its first row is a header, and `align`
-- one letter per column: 'l', 'c', or 'r', or '-' for a column with no alignment of its own.
CREATE TABLE block_table (
    block   BLOB    PRIMARY KEY REFERENCES block (id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED,
    cols    INTEGER NOT NULL CHECK (cols BETWEEN 1 AND 12),
    header  INTEGER NOT NULL CHECK (header IN (0, 1)),
    align   TEXT    NOT NULL CHECK (length(align) = cols AND align NOT GLOB '*[^lcr-]*')
) STRICT;

-- A note card: an empty paragraph alone in its box, which shows another note. The target has
-- no foreign key, as a note link's has none (migration 37): a card outlives a note deleted
-- for good and shows `title`, the title it last showed, struck through. A card also writes a
-- note_link row, so the note it shows counts it in Linked from.
CREATE TABLE block_embed (
    block   BLOB    PRIMARY KEY REFERENCES block (id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED,
    target  BLOB    NOT NULL CHECK (length(target) = 16),
    title   TEXT    NOT NULL CHECK (length(title) > 0)
) STRICT;
CREATE INDEX block_embed_target ON block_embed (target);

-- A link card: a paragraph alone in its box, whose text is the title, and the address it
-- opens. Flumen never fetches it.
CREATE TABLE block_link (
    block   BLOB    PRIMARY KEY REFERENCES block (id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED,
    url     TEXT    NOT NULL CHECK (length(url) BETWEEN 1 AND 2048)
) STRICT;

-- A note's other names, which links and search find it by, and its details, each a key and
-- a value, both in the order the note shows them. A note's rows are rewritten with it, as
-- its tags are, and go with it when it is deleted for good.
CREATE TABLE space_name (
    space   BLOB    NOT NULL REFERENCES space (id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED,
    ord     INTEGER NOT NULL CHECK (ord >= 0),
    name    TEXT    NOT NULL CHECK (length(trim(name)) > 0),
    PRIMARY KEY (space, ord)
) STRICT;
CREATE TABLE space_detail (
    space   BLOB    NOT NULL REFERENCES space (id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED,
    ord     INTEGER NOT NULL CHECK (ord >= 0),
    key     TEXT    NOT NULL CHECK (length(trim(key)) > 0),
    value   TEXT    NOT NULL,
    PRIMARY KEY (space, ord)
) STRICT;
