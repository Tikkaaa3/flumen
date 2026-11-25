-- M30d: which notes each block links to, so a note can list the notes that link to it
-- without reading every document. The links themselves live in block.marks as n tokens;
-- the writer rewrites a block's rows here with the block, in the same statement batch.
-- A target has no foreign key: a link outlives a note deleted for good, and shows its
-- last title struck through.
CREATE TABLE note_link (
    block   BLOB    NOT NULL REFERENCES block (id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED,
    target  BLOB    NOT NULL CHECK (length(target) = 16),
    PRIMARY KEY (block, target)
) STRICT;
CREATE INDEX note_link_target ON note_link (target);
