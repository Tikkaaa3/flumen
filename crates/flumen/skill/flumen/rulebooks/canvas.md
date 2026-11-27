# Diagrams

A note space is a canvas: boxes of Markdown text, shapes, and lines between them. Draw a diagram as a note space, not as text art in a page.

## Making one

Give the boxes and the lines, and no positions. Flumen measures each box and lays the diagram out, so nothing overlaps.

```json
{"nodes": [
   {"id": "app", "text": "## App\nThe notes window", "color": "blue"},
   {"id": "pipe", "text": "Named pipe", "color": "teal"},
   {"id": "store", "text": "## Store\nSQLite on disk", "color": "green"}],
 "shapes": [
   {"id": "ai", "kind": "ellipse", "label": "AI app"}],
 "edges": [
   {"fromShape": "ai", "toNode": "pipe", "label": "tools"},
   {"fromNode": "pipe", "toNode": "app"},
   {"fromNode": "app", "toNode": "store", "label": "writes"}]}
```

<!-- only command -->
With your file tool, write it to a new file in the folder your shell is in, named `.flumen-<random>.json` as SKILL.md says. Run `{{call:create_canvas title="How AI apps reach Flumen" folder="Projects/Flumen/Diagrams" canvas="@.flumen-<random>.json" direction="down" render=true}}`.
<!-- end -->
<!-- only mcp -->
`{{call:create_canvas title="How AI apps reach Flumen" folder="Projects/Flumen/Diagrams" direction="down" render=true canvas={"nodes": [{"id": "app", "text": "## App\nThe notes window", "color": "blue"}, {"id": "pipe", "text": "Named pipe", "color": "teal"}, {"id": "store", "text": "## Store\nSQLite on disk", "color": "green"}], "shapes": [{"id": "ai", "kind": "ellipse", "label": "AI app"}], "edges": [{"fromShape": "ai", "toNode": "pipe", "label": "tools"}, {"fromNode": "pipe", "toNode": "app"}, {"fromNode": "app", "toNode": "store", "label": "writes"}]}}}`
<!-- end -->

- Each `id` is a short key you pick. Lines in the same call use it. The reply gives every box, shape, and line its real id, place, and size; later calls use the real ids.
- `direction`: `down` (the default), `right`, `up`, or `left`. Use `right` for steps in a row, `down` for layers.
- `render` set to true sends back a picture of the result. Look at it once for any diagram of more than 5 boxes and shapes.

## Boxes, shapes, and lines

- A box (`nodes`): `text` in Markdown, and `color` for its border: `red`, `orange`, `yellow`, `green`, `teal`, `blue`, `purple`, `pink`, or `text` (the theme's colour). With no `color` it has no border.
- A shape (`shapes`): `kind` is `rectangle`, `diamond` (for a decision), or `ellipse`, with a `label`. Make a diamond at least 200 wide for a two-word label.
- A line (`edges`): from `fromNode` or `fromShape` to `toNode` or `toShape`, with a `label` of a few words. It has an arrow at its `to` end. `lineStyle` is `curve` (the default), `straight`, or `elbow`.
<!-- only command -->
- `{{cmd}} help create_canvas` lists every other field, such as a box's `width` and `background`, or a line's `dash`.
<!-- end -->
<!-- only mcp -->
- Every other field, such as a box's `width` and `background`, or a line's `dash`, is in the tool's description.
<!-- end -->

## Placing one box beside another

`below`, `rightOf`, `above`, or `leftOf` names a key from the same call or the id of a box already there, with an optional `gap`:

`{"id": "cache", "text": "Cache", "rightOf": "store", "gap": 120}`

The gap runs between the two boxes' edges, 60 when you give none.

## Checking it

Every reply gives four lists, empty when the diagram is clean:

- `overlaps`: boxes on top of each other.
- `hidden`: a filled shape covers a box's text.
- `crossings`: a line runs through a box, or two lines cross. Fix every one that doesn't say `minor: true`.
- `warnings`: a value held to its limit, a box left with no lines, an image without alt text.

To fix them, try these in order:

1. A line runs through a box: move the box in the way to one side of a box it has a line to, with `rightOf` or `leftOf` when the diagram runs down (`below` or `above` when it runs right): `{{call:edit_canvas note="Projects/Flumen/Diagrams/How AI apps reach Flumen" update_nodes=[{"id": "<id of the box in the way>", "rightOf": "<id of a box it has a line to>"}] render=true}}`.
2. Two lines cross, or many things are wrong: lay it all out again in another direction. Name every box and shape in `relayout`: `{{call:edit_canvas note="Projects/Flumen/Diagrams/How AI apps reach Flumen" relayout=["<id>", "<id>", "<id>"] direction="right" render=true}}`.
3. Take out a line that isn't needed, by its id.
4. Split it into two diagrams.

Don't give `x` or `y` to fix a diagram; place boxes beside others instead. If a diagram came out wrong, fix it with `{{t:edit_canvas}}`; don't make a second one.

## Changing one

Use the real ids from the last reply, or from `{{call:read note="Projects/Flumen/Diagrams/How AI apps reach Flumen"}}`.

- Add a box below another, with a line to it. In one call, the new box's key works for the new line:
  `{{call:edit_canvas note="Projects/Flumen/Diagrams/How AI apps reach Flumen" add_nodes=[{"id": "cli", "text": "The flumen command", "below": "<id of the pipe box>"}] add_edges=[{"fromNode": "cli", "toNode": "<id of the pipe box>"}]}}`
- Change a box:
  `{{call:edit_canvas note="Projects/Flumen/Diagrams/How AI apps reach Flumen" update_nodes=[{"id": "<its id>", "text": "## App\nThe main window", "color": "purple"}]}}`
- Change a line with `update_edges`, by the line's id: a new `label`, `lineStyle`, or end.
- Remove boxes, shapes, or lines. Lines to a removed box go with it:
  `{{call:edit_canvas note="Projects/Flumen/Diagrams/How AI apps reach Flumen" remove=["<id>", "<id>"]}}`
- Lay out only some boxes again, keeping the rest where they are:
  `{{call:edit_canvas note="Projects/Flumen/Diagrams/How AI apps reach Flumen" relayout=["<id>", "<id>"]}}`
  To keep some boxes in place and lay out all the others, name them in `pinned` instead.
- A box or shape the user locked in Flumen stays where it is, whatever the call says; `warnings` names it.
- See it: `{{call:view note="Projects/Flumen/Diagrams/How AI apps reach Flumen"}}` gives a picture.

## A good diagram

- One idea per diagram, at most about 12 boxes. For more, make two and link them from the project's `Architecture` page.
- Box text: a short heading line and at most three short lines under it.
- Line labels: one to three words.
- One colour per role, such as blue for apps and green for data.
- Give no `x` or `y`, unless the user asks to place boxes by hand. A call that gives any `x` or `y` is placed by hand, so give every box and shape both; or set `layout` to `auto` to keep the ones you placed and lay out the rest.
