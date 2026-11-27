-- How a box's text looks on a note space: its colour, a palette name as a border's is, its
-- size against Pages' text, and where its rows sit across the box. A box from before keeps
-- the text's own colour at Pages' size, on the left.
ALTER TABLE textbox ADD COLUMN text_color TEXT NOT NULL DEFAULT 'text'
    CHECK (text_color IN ('text', 'red', 'orange', 'yellow', 'green', 'teal', 'blue', 'purple', 'pink'));
ALTER TABLE textbox ADD COLUMN text_size TEXT NOT NULL DEFAULT 'm'
    CHECK (text_size IN ('s', 'm', 'l', 'xl'));
ALTER TABLE textbox ADD COLUMN text_align TEXT NOT NULL DEFAULT 'left'
    CHECK (text_align IN ('left', 'centre', 'right'));
