# Diagrams

A note space is a canvas: boxes of Markdown, shapes, and lines between them. Draw a diagram as one, not as text art. Calls are written as `SKILL.md` says.

## Making one

One call, boxes and lines inline, with no positions or sizes. Flumen sizes each box and shape to its text and lays the diagram out, so nothing overlaps:

`{{call:create_canvas title="AI access" canvas={"nodes": [{"id": "app", "text": "App", "color": "blue"}, {"id": "pipe", "text": "Named pipe", "color": "teal"}, {"id": "store", "text": "Store", "color": "green"}], "shapes": [{"id": "ai", "kind": "ellipse", "label": "AI app"}], "edges": [{"fromShape": "ai", "toNode": "pipe", "label": "tools"}, {"fromNode": "pipe", "toNode": "app"}, {"fromNode": "app", "toNode": "store", "label": "writes"}]}}}`

<!-- only command -->
- The JSON goes inline in single quotes, `\n` for a box's second line included: `"text": "## Store\nSQLite on disk"`. Only JSON with an apostrophe, or over about 50 lines, goes in a file, as `SKILL.md` says: `canvas=@.flumen-k3v9q2.json`. Flumen deletes the file after the call.
<!-- end -->
<!-- only mcp -->
- A box's second line is `\n` in its text: `"## Store\nSQLite on disk"`.
<!-- end -->
- With no `folder`, it goes in the project's Diagrams folder and logs itself.
- Each `id` is a key you pick. It names that box, shape, or line in this call and every later one.
- `direction`: `down` (the default), `right`, `up`, or `left`; `right` for steps in a row, `down` for layers.
- The reply gives the `path`, `keys` only where a real id differs, and any problems: overlaps, crossings, tight text. None listed: it's fine, and needs no picture. `render=true` adds one, for a problem the text doesn't make clear or a user who wants to see it.

## Boxes, shapes, and lines

- A box (`nodes`): Markdown `text`, and a border `color`: `red`, `orange`, `yellow`, `green`, `teal`, `blue`, `purple`, `pink`, or `text`. No `color`, no border.
- A shape (`shapes`): `kind` `rectangle`, `diamond` (a decision), `ellipse`, or `frame` (a titled area behind what it holds), with a `label`.
- A line (`edges`): from `fromNode` or `fromShape` to `toNode` or `toShape`, by key, with an arrow at the `to` end and a `label` of a few words. `lineStyle`: `curve` (default), `straight`, or `elbow`.
- `below`, `rightOf`, `above`, or `leftOf` puts a box or shape beside another, with `gap` (default 60): `{"id": "cache", "text": "Cache", "rightOf": "store"}`.
<!-- only command -->
- `{{cmd}} help create_canvas` gives every other field, such as `background` or a line's `dash`.
<!-- end -->

## Problems

A write lists what to fix, by keys, and nothing when the diagram is clean: `overlaps`, `hidden` (a filled shape covers a box), `crossings` (a line through a box, or two lines crossing; fix all but the minor ones), `tight` (text that can't fit), and `warnings`. Fix them in this order:

1. A line runs through a box: put the box in the way beside one it has a line to, with `rightOf` or `leftOf` when the diagram runs down: `{{call:edit_canvas note="Projects/Flumen/Diagrams/AI access" update_nodes=[{"id": "store", "rightOf": "app"}]}}`
2. Lines cross, or much is wrong: lay those boxes out again, maybe another way: `{{call:edit_canvas note="Projects/Flumen/Diagrams/AI access" relayout=["app", "pipe", "store"] direction="right"}}`
3. Take out a line that isn't needed, with `remove` (below).

Never give `x` or `y` to fix one, or make a second diagram: change this one.

## Changing one

Name items by your keys, or by those a read gives: `{{call:read note="Projects/Flumen/Diagrams/AI access"}}` lists each box as `key: text` and each line as `a -> b: label`.

- A box on the line between two joined boxes, the old line's label kept on the first part: `{{call:edit_canvas note="Projects/Flumen/Diagrams/AI access" insert=[{"id": "cache", "text": "Cache", "between": ["app", "store"]}]}}`
- A box below another, with a line to it: `{{call:edit_canvas note="Projects/Flumen/Diagrams/AI access" add_nodes=[{"id": "disk", "text": "Disk", "below": "store"}] add_edges=[{"fromNode": "store", "toNode": "disk"}]}}`
- `update_nodes` changes boxes, each a key and its new fields; `update_edges` changes lines (a `label`, `lineStyle`, or end): `{{call:edit_canvas note="Projects/Flumen/Diagrams/AI access" update_nodes=[{"id": "app", "text": "The main window", "color": "purple"}]}}`
- `remove` takes keys, and a line as `a -> b`; lines to a removed box go with it: `{{call:edit_canvas note="Projects/Flumen/Diagrams/AI access" remove=["disk", "pipe -> app"]}}`
- `relayout` lays out again only the boxes it names, as in fix 2; `pinned` keeps those it names and lays out the rest.
- A box the user locked in Flumen stays where it is; `warnings` says so.

## A good diagram

- One idea, at most about 12 boxes. For more, make two and link them from the project's `Architecture` page.
- Box text: a short heading line and at most three short lines. Line labels: one to three words.
- One colour per role, such as blue for apps and green for data.
- No `x` or `y` unless the user places boxes by hand. A call with any is placed by hand, so give every box both, or set `layout` to `auto` to place the rest.
