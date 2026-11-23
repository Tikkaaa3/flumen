# 0012. A canvas's boxes and drawings share one paint order

## Status

Accepted on 2026-11-22, in M24.

## Context

A canvas painted every text box first and every stroke, shape, and line after them. Boxes and drawings each kept their own `seq`, so a box could never go over a shape, and Bring forward and Send back only moved within one kind. A filled shape drawn around text covered it, in the app and in the PNG that `render_canvas_image` returns, and the only way out was to drop the fill. AI clients hit this on every diagram with tinted bands.

## Decision

- Boxes, strokes, shapes, and lines on one note take their `seq` from one counter. The newest item paints on top, whatever its kind. Ink on a box's text still paints with that box.
- The app, the SVG and PNG export, and the Markdown export's drawing paint in that one order. A press goes to the topmost item under the pointer, except that a picked box keeps its own handles.
- Bring to front and Send to back move a pick above or under everything on the note, from the panel, a right-click menu, `Ctrl+Shift+]`, and `Ctrl+Shift+[`. `Ctrl+]` and `Ctrl+[` step it past the nearest thing it overlaps, so every step changes what shows, and do nothing when nothing overlapping lies that way. A click alone never reorders, so a background band stays behind what it frames.
- Migration 23 lifts each note's strokes, shapes, and lines above its highest box, so a stored note looks as it did until something in it is reordered.
- A paste keeps its copies' order among themselves, above everything else. An MCP call stacks what it adds as shapes, then edges, then nodes, and `"layer": "front" | "back"` moves an item to either end.

## Consequences

- A filled shape can sit behind text, and a box can sit behind a shape.
- Send to back renumbers only what moves when there is room below the bottom. Otherwise it lifts the rest, as a step forward does.
- Undoing migration 23 would need the old order back from each note's numbers. Nothing records that a note was lifted.
