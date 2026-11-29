-- M32: 1.0's Inbox empties into scratch notes. 2.0 never shows the Inbox, so a capture
-- left in it was hidden. Each capture becomes a note page of its own tagged `scratch`,
-- named after its first line, at the time it was captured. Its blocks move with their
-- ids, so their ink, images, cards' schedules, quotes, and tracked lines come along. The
-- capture box's unsent text becomes a note too. The Inbox row stays, empty: the store
-- still needs it.
--
-- The Rust step `inbox_split::plan` runs first, in this transaction, and fills four
-- temporary tables: `inbox_note` (each new note), `inbox_move` (each Inbox block and its
-- note), `inbox_drop` (empty paragraphs no note needs), and `inbox_draft` (the draft's
-- lines). Everything below writes from them.

INSERT INTO space (id, layout, title, created_at, updated_at, auto_title)
SELECT id, 'pages', title, created_at, updated_at, 1 FROM temp.inbox_note;

-- The scratch tag, made when no tag of that name exists, as 2.0 makes it. Its id spells
-- "SCRAT" as the Inbox's spells "INBOX".
INSERT INTO tag (id, name, created_at)
SELECT X'53435241540070008000000000000001', 'scratch', (SELECT min(created_at) FROM temp.inbox_note)
WHERE EXISTS (SELECT 1 FROM temp.inbox_note)
    AND NOT EXISTS (SELECT 1 FROM tag WHERE lower(name) = 'scratch');

INSERT INTO space_tag (space, tag)
SELECT note.id, (SELECT id FROM tag WHERE lower(name) = 'scratch' ORDER BY created_at, id LIMIT 1)
FROM temp.inbox_note AS note;

DROP TRIGGER block_space_is_fixed;

UPDATE block SET space = move.note FROM temp.inbox_move AS move WHERE block.id = move.block;

CREATE TRIGGER block_space_is_fixed
BEFORE UPDATE OF space ON block
WHEN NEW.space IS NOT OLD.space
BEGIN
    SELECT RAISE(ABORT, 'block.space is fixed at creation');
END;

UPDATE stroke SET space = move.note FROM temp.inbox_move AS move WHERE stroke.block = move.block;

UPDATE task SET line_space = move.note FROM temp.inbox_move AS move
WHERE task.line_block = move.block AND task.line_space = X'494e424f580070008000000000000001';

DELETE FROM block WHERE id IN (SELECT block FROM temp.inbox_drop);

INSERT INTO block (id, space, ord, kind, done, text, marks, created_at)
SELECT id, note, ord, 'p', 0, text, '', created_at FROM temp.inbox_draft;

UPDATE ui_state SET capture_draft = '' WHERE EXISTS (SELECT 1 FROM temp.inbox_draft);

DROP TABLE temp.inbox_note;
DROP TABLE temp.inbox_move;
DROP TABLE temp.inbox_drop;
DROP TABLE temp.inbox_draft;
