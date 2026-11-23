-- M24: a note's boxes and drawings share one paint order, so whatever is newest paints on top.
-- Before this, every box painted under every stroke, shape, and line whatever their numbers,
-- and the two counted apart. Lifting each note's drawings above its highest box keeps every
-- note looking as it did until something in it is reordered.
UPDATE stroke
SET seq = seq + (SELECT max(seq) + 1 FROM textbox WHERE textbox.space = stroke.space)
WHERE EXISTS (SELECT 1 FROM textbox WHERE textbox.space = stroke.space);

UPDATE shape
SET seq = seq + (SELECT max(seq) + 1 FROM textbox WHERE textbox.space = shape.space)
WHERE EXISTS (SELECT 1 FROM textbox WHERE textbox.space = shape.space);

UPDATE connection
SET seq = seq + (SELECT max(seq) + 1 FROM textbox WHERE textbox.space = connection.space)
WHERE EXISTS (SELECT 1 FROM textbox WHERE textbox.space = connection.space);
