-- M30f: earlier versions of a note. A version holds the note's document rows, deflated,
-- in `body`; `hash` is the SHA-256 of the rows before compression, so an unchanged note
-- keeps no second copy. `schema` is the user_version the rows were read at. A version
-- goes with its note when the note is deleted for good, and stays while it is in the
-- Trash. `version` is a rowid: versions live only in this file and never cross to the
-- model.
CREATE TABLE note_version (
    version INTEGER PRIMARY KEY,
    space   BLOB    NOT NULL REFERENCES space (id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED,
    at      INTEGER NOT NULL,
    schema  INTEGER NOT NULL CHECK (schema > 0),
    hash    BLOB    NOT NULL CHECK (length(hash) = 32),
    size    INTEGER NOT NULL CHECK (size = length(body)),
    body    BLOB    NOT NULL
) STRICT;
CREATE INDEX note_version_space ON note_version (space, at);
-- The images a version shows, so the launch's cleanup of unused images keeps them.
CREATE TABLE note_version_image (
    version INTEGER NOT NULL REFERENCES note_version (version) ON DELETE CASCADE,
    image   TEXT    NOT NULL CHECK (length(image) = 64),
    PRIMARY KEY (version, image)
) STRICT, WITHOUT ROWID;
CREATE INDEX note_version_image_image ON note_version_image (image);
