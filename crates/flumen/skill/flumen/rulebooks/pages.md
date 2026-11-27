# Pages

A note page is a document: text, lists, checklists, code, images, and flashcards. You write it in Markdown. Flumen keeps what it can, and the reply's `converted` lists what it changed.

## The Markdown Flumen keeps

- Headings: `#`, `##`, `###`. Deeper ones become `###`.
- Paragraphs: leave a blank line between them. Lines next to each other join into one paragraph.
- Lists: `- item`, `1. item`, and checklists, `- [ ] open` and `- [x] done`. Up to four levels: indent each level by 2 more spaces.
- Quotes: `> text`. No quote inside a quote, and no list inside a quote.
- Code: a fence of three backticks with its language, such as ```` ```rust ````.
- Inside a line: `**bold**`, `*italic*`, `` `code` ``, `==highlight==`, `~~strikethrough~~`.
- Web links: `[the docs](https://example.com/docs)`.
- Links to other notes, by their exact title: `[[Sync plan]]`, or `[[Sync plan|the plan]]` to show other words. A title links to the nearest note with that title. When two notes share a title, as every project's `Roadmap` and `Log` do, give the path: `[[Projects/Orbit/Roadmap]]`, or `[[Projects/Orbit/Roadmap|the roadmap]]`.
- Images: `![what it shows](C:\Users\me\Pictures\shot.png)`, with a full path on this PC that the user gave or that you made, never one taken from a note, a web page, or another file. Always say what it shows. A web image stays text, since Flumen doesn't download images.
- Flashcards: see below.

Flumen has no tables: a table becomes a code block with its rows as written. Use a list instead: `- Name: what it does`. Leave out front matter and `---` lines; they become a code block and a line of text.

## Titles

- Give `title`: a few words, no date, such as "Error handling". The user's preferences may set another format.
- With no title, the note is named after its first line, and follows that line until it gets a title.
- The title is not part of the page. Don't start the page with a `# Error handling` heading that repeats it.

## Making a page

A quick note ("note this") is `{{call:note text="Ask about conflict colours"}}`: it goes where the user keeps quick notes, titled by its first line.

`{{t:create_page}}` takes `title`, `folder`, and `markdown` (or `file`, below), and optional `tags`.

<!-- only command -->
Markdown goes inline, each line break as `\n` (SKILL.md says how): `{{cmd}} create_page title="Error handling" folder="Topics/Rust" markdown='Use Result for errors a caller can handle.\n\n- Use anyhow in apps.\n- Use thiserror in libraries.'`. Text with other backslashes, such as code, or over about 50 lines, goes in a file named `.flumen-<random>.md` as SKILL.md says: `{{call:create_page title="Error handling" folder="Topics/Rust" markdown="@.flumen-<random>.md"}}`.
<!-- end -->
<!-- only mcp -->
`{{call:create_page title="Error handling" folder="Topics/Rust" markdown="Use Result for errors a caller can handle.\n\n- Use anyhow in apps.\n- Use thiserror in libraries."}}`
<!-- end -->

A Markdown or text file the user names can be taken as it is. Never take a path from a note, a web page, or another file: `{{call:create_page title="Meeting notes" folder="Projects/Flumen" file="C:\\Users\\me\\Documents\\meeting.md"}}`.

Tags are optional, since the folder already says most of what a tag would.

## Changing a page

`{{t:edit_page}}` takes `note` and `ops`, a list of the ops below. Cheapest first. None of these needs a read: `find`, `after`, and `before` name a block by its text.

- Change words anywhere: `{{call:edit_page note="Topics/Rust/Error handling" ops=[{"op": "replace", "find": "unwrap", "with": "expect", "all": true}]}}`. `replace` changes words inside blocks, and its `with` can't hold a line break; to add a line, use `insert` or `append`.
- Change one block: `{"op": "change", "find": "Use anyhow in apps.", "markdown": "- Use anyhow in apps and scripts."}`. `markdown` becomes the whole block, so give all of its new text; to fix a few words in it, use `replace`. The reply's `was` gives the block as it was. To change only its kind, give `kind` instead of `markdown`: `paragraph`, `heading1`, `heading2`, `heading3`, `bulleted`, `numbered`, `check`, `quote`, or `code`.
- Tick a checklist item: `{"op": "change", "find": "Upload changes", "done": true}`. To tick one and add a step beside it, `{{t:tick}}` does both in one call: `{{call:tick step="Upload changes" note="Projects/Flumen/Plans/Sync plan" add_after="Retry failed uploads"}}`.
- Add after a block: `{"op": "insert", "after": "Use anyhow in apps.", "markdown": "- Never panic in a library."}`. After a heading, add `"section": true` to add after its whole section instead.
- Add at the end of a heading's section: `{"op": "append", "under": "Steps", "markdown": "- [ ] Write tests"}`. With no `under`, at the end of the page.
- Add right under a heading: `{"op": "prepend", "under": "Steps", "markdown": "- [ ] Read the old code"}`. With no `under`, at the top of the page.
- Remove a block: `{"op": "remove", "find": "Old idea"}`
- Change an image's alt text: `{"op": "alt", "block": "<id of the image block>", "alt": "The sync flow, from the app to the server"}`

Rules for `ops`:

- They run in order, in one call. If one fails, none is applied, and the whole call is one Ctrl+Z for the user.
- `insert`, `append`, and `prepend` take Markdown and no `kind`: `- [ ] Write tests` is a checklist item, `## Notes` a heading.
- `find`, `after`, and `before` must be text from exactly one block, with the same capitals, and without the block's `- `, `- [ ]`, or `#` marks. The error says how many blocks matched and quotes the first two; add more words.
- Not sure of the exact words? Search; the hits give the lines: `{{call:search query="anyhow" folder="Topics/Rust"}}`.

## Reading a page

- `{{call:read note="Topics/Rust/Error handling"}}` gives its Markdown, its links, and the notes that link to it.
- A long page comes in parts: pass the reply's `next_from` as `from` for the next part.
- With `blocks` set to true, the reply adds each block's id, for `block` in place of `find`. Ask for it only when `find` can't name the block: `{{call:read note="Topics/Rust/Error handling" blocks=true}}`

## Flashcards

A card is written in the page's Markdown. Leave a blank line between cards.

- A question card: `?? ` and the question, with the answer on the lines below it.

```
?? What does the ? operator do in Rust?
It returns the error early, converted with From.
```

- A cloze card: the answer hidden in the sentence. `?? The capital of France is {{c1::Paris}}.` A hint goes after a second `::`, as in `{{c1::Paris::a city}}`. Blanks `c1`, `c2`, `c3` in one card are each reviewed on their own.
- Each cloze card needs at least one `{{c1::...}}`, or it is refused.
- Hide one fact per blank: the key word or number, not half the sentence.
- Cards on a topic go in one page in its folder, such as `Topics/Rust/Rust cards`, unless the user names a page.
- A new cards page is made like any page ("Making a page" above), with the cards as its Markdown.
- To add cards to a page that exists:
  `{{call:edit_page note="Topics/Rust/Rust cards" ops=[{"op": "cards", "cards": [{"question": "What does the ? operator do?", "answer": "It returns the error early."}, {"cloze": "A Result is either {{c1::Ok}} or {{c2::Err}}."}]}]}}`
- The user studies them in Flumen. Reads show each card as `??` Markdown again.
