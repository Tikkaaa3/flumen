-- M32: a box's border can be an exact colour from elsewhere, such as `#ff8800` from an
-- imported canvas, which paints as it is. `border_hex` keeps it as `#rrggbb`, and `border`
-- the palette colour nearest it, which the CHECK below asks for alongside it.
-- An older Flumen doesn't open the database at all once this has run: it refuses a newer
-- one. NULL when the border is a palette colour or none. Fills, text, and lines keep
-- palette colours only.
ALTER TABLE textbox ADD COLUMN border_hex TEXT
    CHECK (border_hex IS NULL OR (border IS NOT NULL AND length(border_hex) = 7
        AND border_hex GLOB '#[0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f]'));
