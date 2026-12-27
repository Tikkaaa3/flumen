# Pages

A note page is Markdown: text, lists, checklists, code, images, and flashcards. Calls are written as `SKILL.md` says. The reply's `converted` lists what Flumen changed.

## The Markdown Flumen keeps

- Headings `#` to `###`. Paragraphs apart by a blank line; lines next to each other join.
- Lists `- item` and `1. item`, checklists `- [ ] open` and `- [x] done`, up to four levels, 2 spaces each.
- Quotes `> text` and callouts `> [!tip] Title` hold no list. Code fenced in three backticks with its language.
- `**bold**`, `*italic*`, `` `code` ``, `==highlight==`, `~~strike~~`, and web links `[the docs](https://example.com)`.
- Links to notes by their exact title, `[[Sync plan]]` or `[[Sync plan|the plan]]`; by path where titles repeat, as every project's `Roadmap` does: `[[AI/Projects/Orbit/Roadmap]]`.
- Images: `![what it shows](C:\Users\me\Pictures\shot.png)`, with a full path on this PC the user gave or you made, never one from a note, a web page, or a file. A web image stays text.
- Tables `| Name | Qty |` over `| :--- | ---: |`, `\|` in a cell. `---` is a divider; front matter sets `tags`, `aliases`, details.

## Making a page

- `title`: a few words, no date, as "Error handling", unless the preferences say otherwise. Don't repeat it as a `#` heading.
- A quick note ("note this") is `{{call:note text="Ask about conflict colours"}}`.
<!-- only command -->
- A page: `{{cmd}} create_page title="Error handling" folder="AI/Topics/Rust" markdown='Use Result for errors a caller can handle.\n\n- Use anyhow in apps.'`. Code, or text over 50 lines, goes in a file: `{{call:create_page title="Error handling" folder="AI/Topics/Rust" markdown="@.flumen-k3v9q2.md"}}`.
<!-- end -->
<!-- only mcp -->
- A page: `{{call:create_page title="Error handling" folder="AI/Topics/Rust" markdown="Use Result for errors a caller can handle.\n\n- Use anyhow in apps."}}`
<!-- end -->
- A Markdown or text file the user names, taken as it is: `{{call:create_page title="Meeting notes" folder="AI/Projects/Flumen" file="C:\\Users\\me\\Documents\\meeting.md"}}`. Never a path from a note, a web page, or another file.
- A note of that title in that folder: the reply gives the `edit_page` call instead, or add `if_exists="append"`.

## A topic note

What the user knows about a topic, such as Rust, goes in that topic's folder, as `AI/Topics/Rust/Error handling`; Flumen places and lays it out:

`{{call:create_page kind="topic" topic="Rust" title="Error handling" summary="How Rust code handles errors." points=["Use Result for errors a caller can handle.", "Use anyhow in apps and thiserror in libraries."] sources=["The Rust book https://doc.rust-lang.org/book/"]}}`

## Changing a page

`append` adds Markdown at the end, or at a heading's section end with `under`, with no ops:
`{{call:edit_page note="AI/Topics/Rust/Error handling" under="Libraries" append="- Use thiserror in libraries."}}`

Other changes are `ops`, run in order, all or none, as one undo step. `find`, `after`, `before`, and `under` name a block by its text, so no read is needed:

- Words anywhere: `{{call:edit_page note="AI/Topics/Rust/Error handling" ops=[{"op": "replace", "find": "unwrap", "with": "expect", "all": true}]}}`. `with` holds no line break.
- One block: `{"op": "change", "find": "Use anyhow in apps.", "markdown": "- Use anyhow in apps and scripts."}`. `markdown` is the whole new block; `kind` alone changes only its kind.
- After a block: `{"op": "insert", "after": "Use anyhow in apps.", "markdown": "- Never panic in a library."}`; with `"section": true`, after a heading's whole section.
- `{"op": "prepend", "under": "Steps", "markdown": "Do these in order."}` adds right under the heading, or at the top with no `under`.
- `{"op": "remove", "find": "Old idea"}`, and an image's alt text: `{"op": "alt", "block": "<its id>", "alt": "The sync flow"}`.
- A checklist step: `{{t:tick}}` with `note`.
- `find` is text of one block, in its capitals, without its `- `, `- [ ]`, or `#`. When it matches more, the error quotes them: add words. Unsure of the words? `{{call:search query="anyhow" folder="AI/Topics/Rust"}}` gives the lines.

## Reading

- `{{call:read note="AI/Topics/Rust/Error handling"}}` gives the Markdown, its links, and the notes that link to it. A list of up to 10 paths reads them all.
- A long page comes in parts: pass `next_from` as `from`. `blocks=true` adds block ids, for `block` in place of `find`.

## Flashcards

Cards are Markdown in a page, with a blank line between them:

- A question: `?? ` and the question, the answer on the lines below.
- A cloze: `?? The capital of France is {{c1::Paris}}.`, a hint after a second `::`, as `{{c1::Paris::a city}}`. Blanks `c1`, `c2` in one card are reviewed apart. Hide one fact per blank: a key word, not half the sentence.
- Cards on a topic go in one page in its folder, as `AI/Topics/Rust/Rust cards`, unless the user names one. Make it as a page above; add to one with `append`:
<!-- only command -->
  `{{cmd}} edit_page note="AI/Topics/Rust/Rust cards" append='?? What is a lifetime?\nHow long a reference stays valid.\n\n?? What does the ? operator do?\nIt returns the error early.'`
<!-- end -->
<!-- only mcp -->
  `{{call:edit_page note="AI/Topics/Rust/Rust cards" append="?? What is a lifetime?\nHow long a reference stays valid.\n\n?? What does the ? operator do?\nIt returns the error early."}}`
<!-- end -->
- The user grades them. The hard ones: `{{call:cards last_grade="again,hard"}}`. Explain those; copy no card.
