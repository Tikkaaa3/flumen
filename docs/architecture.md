# Architecture

Flumen is a desktop notes app for Windows, written in Rust on GPUI. This document describes how the code works now. Read it before you change a subsystem, and edit it in the same change when your change makes a sentence here false.

The records under `docs/decisions/` hold the reasons for the choices that are costly to reverse.

**Names.** The app was called Focus until 27 November 2026. Focus 1.0 was its first build. The work after it, which older comments and the decision records call "2.0", shipped as Flumen 1.0.0. The code keeps some 1.0 names: a note is a Space, a note page is the Pages layout, and a note space is the Canvas layout.

## The workspace has six crates

| Crate | Owns | Depends on |
|---|---|---|
| `crates/flumen-model` | The pure domain: every record type, the edit rules, undo, the timer, and `Library`, the single owner of app state | `uuid`, `unicode-normalization`, `unicode-properties` |
| `crates/flumen-store` | The SQLite file: migrations, loading, and the one writer thread. The image files in the data folder, backups and note history | `flumen-model`, `rusqlite` (bundled SQLite), `async-channel`, `image`, `flate2`, `crc32fast`, `serde_json`, `sha2`, `unicode-properties` |
| `crates/flumen-calendar` | `.ics` feeds, Google Calendar, and syncing dated tasks with Google. Every network call is in `net`, on the calendar thread | `flumen-model`, `async-channel`, `jiff`, `serde_json`, `sha2`, `windows` (WinHTTP and Credential Manager), `objc2-foundation` and `objc2-security` on a Mac (`NSURLSession` and the Keychain) |
| `crates/flumen-mcp` | The MCP bridge behind `flumen.exe --mcp`, and the way to a running Flumen it shares with the command: a named pipe, or a socket on a Mac | `serde_json`, `sha2`, `windows`, and `libc` on a Mac |
| `crates/flumen-cli` | The `flumen` command: every tool Flumen gives AI apps, as a command, over the same pipe | `flumen-mcp`, `base64`, `serde_json`, `windows` |
| `crates/flumen` | The GPUI binary: the main window, the pages, the editor, note spaces, PDFs, the floating companion, the MCP server, and the check levers | the four library crates above, `gpui`, `pdfium-render`, `tree-sitter` with `tree-sitter-highlight` and one grammar crate per language, `tray-icon`, `global-hotkey`, `windows` and more; its `Cargo.toml` has the full list |

The crate boundaries enforce the layering. `flumen-model` has no GPUI and no SQLite, so its tests run every rule against `Library<Vec<Vec<Change>>>` with no window and no file. No `rusqlite` type crosses the boundary of `flumen-store`, so the app cannot open a connection. Every module of `flumen-model` and `flumen-store` is private, and each `lib.rs` re-exports the public names.

GPUI comes from `gpui-pre =0.3.10`, a pinned weekly snapshot of Zed's main branch. Every dependency of the crates under `crates/` is pinned with `=`.

Three framework crates are vendored under `vendor/` with Flumen patches, and the workspace `Cargo.toml` patches crates.io to them. `vendor/gpui-pre-windows` has a touchpad pan free on both axes (`direct_manipulation.rs`) and right-to-left text placed right to left (`place_glyph_run` in `direct_write.rs`), with a paragraph that starts in such a script running that way as a whole. `vendor/gpui-pre-apple` gives a Mac the same paragraph direction (`layout_line_in` in `text_system.rs`). `vendor/gpui-pre` tells which paragraphs those are (`starts_right_to_left` in `platform.rs`), wraps and places the caret in a line with right-to-left text (`text_system/line_layout_bidi.rs`, hooked into `line_layout.rs`), counts Arabic and Hebrew letters as word characters (`line_wrapper.rs`), and scrolls a control that Tab or an arrow just reached into view in every box that scrolls (`focus_to_show` in `window.rs`, `show_focus` in `elements/div.rs`); every patched spot says `Flumen patch`. A framework upgrade must carry these patches over: without them Arabic, Hebrew, Persian and Urdu read backwards, in the interface and in notes. The tests in `crates/flumen/src/rows.rs` shape real Arabic and Hebrew and fail when the patches are gone.

The `spikes/` crates are six throwaway test apps that measured GPUI before the app was built. Nothing depends on them, and their own dependencies are not all pinned. Two still give baselines: `a-window` is the empty GPUI window that `scripts/measure-startup.ps1` can time, and `f-storage` is the raw SQLite benchmark.

**One platform module.** Every Windows API call is in `crates/flumen/src/platform/windows/`, which only a Windows build compiles and `crates/flumen/src/platform.rs` passes on to the rest of the app. There, `mod.rs` holds the data folder, the fonts and icon glyphs, local time, the chime's playback, and the toast. `desk.rs` holds windows, monitors, the foreground, and the claim of one Flumen per data folder. `version.rs` holds the Windows build number and each choice made by it. Beside that folder, `tray.rs` holds the tray icon, the global hotkey, and the events Windows sends the app, and `art.rs` draws the icons. `shared.rs` holds the plain types both systems use, `session_end.rs` what a quit from outside the app waits for, and `macos/` holds the start of a Mac version: the app builds and opens there with a menu bar and a Mac's shortcuts, and what a Mac can't do yet, listed in `missing.rs`, answers with a message or does nothing. No `tray-icon`, `global-hotkey`, or `raw-window-handle` type leaves the module. The rest of the code stays portable.

## Data model

All record types are in `flumen-model`. Their fields are private. Each type that the store loads has a `from_stored` constructor that checks every invariant, so a bad row fails at the store boundary and the rest of the code trusts the types.

### Identity and time

- `Id<K>` is a UUIDv7 typed by its kind. The aliases include `SpaceId`, `BlockId`, `BoxId`, `StrokeId`, `TaskId`, `SessionId`, `LinkId`, and `TagId`. A `TaskId` cannot be passed where a `SpaceId` belongs, and a `compile_fail` doctest proves it.
- The model creates ids. The UI never waits on the database for one.
- `Timestamp` is UTC Unix milliseconds. Every verb takes `now` as an argument, so the model never reads a clock.
- `Day` is a calendar date with no time zone, stored as days since 1970-01-01. The app asks the platform module for today's local date and passes it in.

### Spaces

A `Space` has a `Layout` (`Pages`, `Canvas`, or `Pdf`), an optional `Title`, a `Lifecycle` (`Active` or `Trashed { at }`), three times (created, updated, and last opened), a star, and a set of tag ids.

- The layout is a constructor argument with no setter. A database trigger also refuses a layout change. See [decision 0003](decisions/0003-space-layout-fixed-at-creation.md).
- A `Title` is trimmed, non-empty, and one line. `Title::parse` turns each run of white space or control characters into one space, so "Q3  plan" typed is "Q3 plan". `Title::from_stored` keeps a file's text exactly when it is non-empty, trimmed, and free of control characters, so a title stored before runs were collapsed still opens. An untitled Space stores no title. The app shows "Untitled" without storing that word.
- Trashing a Space sets `Trashed`, and restoring clears it. Only a trashed Space is deleted: by hand from the Trash, or by the app once it has been there 30 days (`purge_expired_trash`).
- `last_used` is the later of the opened and updated times. `Library::recent` orders by it.
- Starring, tagging, and untagging don't change `updated_at`, so they don't move a Space in Recent.

### Tags

A `Tag` has an id, a `TagName`, and a creation time. A Space's record holds its whole set of tags, so a `Change::Space` carries them.

- A `TagName` is trimmed, one line, and 1 to 40 characters, kept as typed. It is parsed and stored by the same rules as a title, so "Deep  Work" typed is "Deep Work", and a name stored with a run of spaces keeps it and its key. Two names with the same `TagKey`, the name in lower case, name one tag.
- The `Library` holds every tag. Each tag id on a Space names a held tag, no two tags share a key, and every held tag is on at least one Space, trashed ones included. A verb that takes a tag's last carrier away removes the tag in the same batch, and `Library::open` removes any tag a file holds with no carrier.
- The Inbox row that old files keep (see "The Inbox, kept for old data") carries no tag and no star. Tagging and starring also refuse a trashed Space. A verb that refuses returns `Refused` and persists nothing.
- Renaming a tag to the key of another tag merges them. Every Space with either carries the other tag, which keeps its id and takes the name as typed. `rename_tag` returns `Renamed::Merged { into }`.

### Blocks and marks

A document is an ordered list of blocks. A `Block` has an id, its Space, an `OrderKey`, a `BlockKind`, its text, its `Marks`, an optional text box, and an optional creation time.

| Kind | Notes |
|---|---|
| `Paragraph` | The default |
| `Heading(One, Two, Three)` | `Enter` in a heading starts a paragraph |
| `Bulleted`, `Numbered` | List lines, up to four levels deep. Numbers are derived by `Document::markers`, never stored |
| `Check { done }` | A checklist line, a list line too. It can be tracked as a task |
| `Quote` | A line of a quote, drawn with a bar down its left. Quotes don't nest and hold no list |
| `Code(CodeLang)` | Its text may hold `'\n'`. It has no marks. `CodeLang` is `Plain` or one of 14 languages |
| `Card` | A flashcard. Its text may hold `'\n'`, and marks may span it |
| `Image { image, fit }` | A picture. It holds no text and no marks. See "Images" below |
| `Divider` | A line across the column, with no text and no marks |
| `Callout(Callout)` | Its text is the title, then optionally `'\n'` and body lines, which may hold marks |
| `Table(Table)` | Its text holds the cells, parted by `'\t'`, and the rows, parted by `'\n'` |
| `NoteCard { target }` | Another note shown in a box on a canvas, alone in its box |
| `LinkCard` | A web address shown in a box on a canvas, alone in its box |

- `CodeLang::ALL` is the one table of languages, each with its stored key and its display name. Three backticks make `Code(Plain)`. `SetKind(Code(lang))` on a code block changes only its language, as one undo step.
- A card's question is its text before the first `'\n'`, and its answer is everything after it, which may be empty or hold more lines. Every text is a valid card. `CardParts::of` is the one function that splits it.
- `BlockKind::is_code` and `is_multiline` answer the questions callers ask. Nothing compares a kind against one language.

- `Mark` is `Bold`, `Italic`, `Code`, `Highlight`, or `Strike`. `Marks` holds runs of `(length, MarkSet)` that tile the text, with boundaries on char boundaries. Every mutator ends in `normalize()`. The stored form is readable tokens such as `b0-5 i3-9 c12-15 h16-20 s21-30`, with byte offsets; a highlight is `h` and a strikethrough `s`, letters no file written before highlight and strikethrough came holds, so they need no migration.
- `Marks` also holds the block's links: `LinkSpan`s, sorted, apart, never empty, two that touch going to different places. A link's `LinkTarget` is `Web(WebUrl)` or `Note(SpaceId)`; see "Links between notes" below. `WebUrl::parse` takes only `http://`, `https://`, and `mailto:` addresses with no white space, control character, `<`, `>`, or `"`, at most 2,048 bytes, so no other scheme is ever stored or opened. What someone gives for a link goes through `WebUrl::from_typed`, which also takes an address without its scheme, `example.com/a` or `www.x.test` (stored over `https://`), or a mail address (stored with `mailto:`), when its domain is two or more names, the last of letters. Text nobody asked to link, typed or pasted at a caret, goes through `WebUrl::in_text`, which takes a scheme-less address only when it starts with `www.` or goes on past its domain, so `notes.txt` stays text. Import, the store, and the AI tools keep to `WebUrl::parse`. Every edit of the runs moves the links too: a split cuts a link in two, a merge joins two halves to one place, and text typed inside a link joins it while text typed at either edge stays out. A code block holds no link. The stored form adds one token per link after the mark tokens: `l4-29:https://...` for a web link, and `n4-29:` and the note's id in 32 lowercase hex digits for a note link. The first letter keeps the two apart, and a note token that isn't 32 lowercase hex digits doesn't parse, so the load is `Corrupt` as for a bad web token.
- A list line (`BlockKind::is_list`: bulleted, numbered, or a checklist line) has a `depth`, 0 to `MAX_DEPTH` (3). Any other kind has 0, and a kind change to one drops it. `Tx::insert_after` and `insert_before` give a new list line beside a list line its depth, so `Enter` and pasted lines stay at their level. `Document::markers` counts each level on its own: a numbered run at one depth counts from 1, lines deeper in don't break it, and a line further out, another kind at that depth, any other block, or a new box restarts it. `Marker::number_label` writes the levels as `1.`, `a.`, `i.`, `1.`.
- Markdown export (`export.rs`) writes a list line a level in under the text of the line it sits in, so any CommonMark reader nests it, a link as `[text](url)` (in `<` and `>` when the address holds a bracket), a quote line as `> text`, a highlight as `==text==`, and a strikethrough as `~~text~~`, the mark that runs longest opening first so the others nest inside it; an `=` beside another, or at a run's edge, is written `\=`. Markdown import (`markdown_import.rs`) reads them back, a pair of `==` or `~~` opening before text that isn't white space when a pair closes it later (one still open at the block's end, as when a code span hid its close, is read again as text, delimiter and all), `<https://...>` autolinks too, so a page goes out and comes back the same. Its text of a link travels between two private-use characters from the link rewrite to the inline parser, and a code span never crosses one, so each link keeps its own address. White space at a link's edges is written outside its brackets and read back outside the link, and a link of only white space is written as plain text. A list line more than one level past the list line above it, or an indented first line, is written one level past it or at the top, since Markdown can't nest it deeper; Flumen keeps the depth it has. A link to any other scheme stays `text (url)` with an `ImportNote`, as do a list deeper than four levels (it sits at the fourth) and a quote in a quote (one quote). A quote's lists, headings, and code come out of the quote with a note. The AI tools read and write pages through the same two, so they keep them all. A note link is written `[[its text]]`, or as plain text when its text holds `[`, `]`, `|`, or a line break. `vault_markdown` and `vault_canvas` write a note as **Export all notes...** does: no drawings, images named from a `files` folder the caller gives, and, with `NoteTitles` naming each linked note, a link whose text isn't that name as `[[Name|text]]`.

### Links between notes

A note link is a link mark whose `LinkTarget` is `Note(SpaceId)`. Its text is ordinary block text, the note's title (or "Untitled", `link_title`) when the link was made, so the caret, selection, search, the find bar, copy, and export need nothing of their own, and search finds a link by the title it shows.

- **Titles follow.** `Library` keeps the title each note's links were last given. When a title changes, by a rename, a first line that names the note, an AI tool, or undo, every link to that note whose text is still the old title takes the new one (`note_links.rs`). In each note in memory that is one `Tx` and one undo step, in one batch for that note; relabels less than 10 seconds apart join one step (`Class::Relabel`), so a title typed a letter at a time is one undo there. A link whose text was changed by hand is an alias and keeps it. A note whose document isn't in memory is marked with the old titles, and takes the new one when it loads; `notes_to_relabel` names those notes, and the shell loads them. A relabel that changes a linking note's own first-line title follows on, each title at most once a turn. The hooks are `commit` (for each `Change::Space` in a batch), `edit`, `undo`, `redo`, `attach_document`, and the AI, capture, and quick-add verbs that write documents directly.
- **Linked from.** `Library::linked_from(note)` lists the notes that link to it, by title, without itself and without notes in the Trash, each with the first line that holds a link there. A note in memory is read from its blocks; any other from `Snapshot::note_links`, which the store reads from `note_link`. The writer rewrites a block's `note_link` rows with the block, and a removed block's rows go with it, so the index matches the marks after a save, an undo, a trash, a restore, a purge, an import, or a backup restore, which copies the database file.
- **State.** `note_link_state` is `Live`, `Trashed`, or `Gone` (deleted for good, so the Space is no longer held). The editor paints a live link in the link colour, a trashed one muted, and a gone one muted and struck through, keeping its last title.
- **Import.** `parse_markdown` keeps `[[Title]]` and `[[Title|text]]` as their own text and records where each is (`ParsedBlock::note_titles`). `link_note_titles` makes the ones a resolver names links showing their text; the rest stay as typed. `NoteNames::find` takes a title the note already links by that text first, then the note with exactly that title, then one whose title matches but for case, the older of two. **Open** resolves against every active note. **Open a folder...** (`VaultBuild::new`) resolves against the files it brings in first, by path without the extension and then by name alone, the shortest path of two with one name, as Markdown vaults expect (`vault::wiki_target` drops `#heading`, `^block`, and the extension), then as **Open** does; a `.canvas` file's text nodes link the same way (`canvas_document` takes the resolver). The AI tools resolve only against the notes the calling app can see and the links the note they edit already holds, so a page that goes out as Markdown and comes back keeps its links and the tools reach no other note. For them `NoteNames::near` names the visible note nearest to the note's folder (the same folder, then the closest folder above it, then the one that shares the deepest folder with it, the older when two are as near), and `[[Folder/Title]]` a path, from the note's folder, from the top, or the nearest path ending with it.
- `OrderKey` is a fractional key compared byte by byte, as SQLite compares BLOBs. An insert between two blocks writes one row. Keys are never empty and never end in `0x00`.
- Block ids are stable through edits, because ink anchors and tracked tasks name blocks. A split keeps the id on the first part. `Enter` at offset 0 of a non-empty block inserts the new block before it, a card's included. In a code block it adds a line there. A merge or a delete across blocks keeps the first block's id and kind.
- `created_at` is when the block's text began. A block that goes from empty to holding text takes the time of that edit. A blank block that takes the text of a block merged into it takes that block's time. Nothing else changes it. A block stored before the column existed has `None`. Empty means no text once trimmed (`Block::has_text`).
- `Rev` is a counter per document that changes whenever a block's content changes, undo included. The editor's layout cache compares it.

### Images

An image is a block of kind `Image`, so a copy, undo, `Change::Block`, ink anchors, and the order key carry it with no plumbing of their own. `image.rs` holds its types. They are pure, because the store hashes the bytes and hands the model the result.

| Type | Holds |
|---|---|
| `ImageHash` | The SHA-256 of the file's bytes. `parse` takes exactly 64 lowercase hex digits, the name the store writes |
| `PixelSize` | The width and height in pixels after the file's EXIF orientation is applied, so a photo taken upright is taller than wide. `aspect` is height over width, which every shown size keeps |
| `Image` | A hash and its `PixelSize`, fixed for that hash |
| `ImageWidth` | A Pages image's shown width in whole page units, 16 to 1,600. Whole units keep `BlockKind` `Eq + Hash` |
| `ImageFit` | `Box` on a canvas, where the image fills its text box and the box's width is the image's. `Own(ImageWidth)` on Pages |

- An image block has no text and no marks. `Block::from_stored` refuses either with `BlockError::TextInImage`, and a kind change never turns a block into an image or out of one.
- `Block::is_blank` is true for an empty text block and false for an image, so `RemoveEmptyBox` never removes a box that holds one.
- On a canvas an image is a text box that holds exactly one image block with `ImageFit::Box`. On Pages it has `ImageFit::Own`. `Document::check_layout` checks both at load and in `Tx::finish`: an image in a box with another block is `ImageNotAlone`, and a fit of the wrong layout is `ImageFitWrongLayout`. See [decision 0010](decisions/0010-images-stored-by-hash.md).
- A new Pages image is its natural pixels as page units, shrunk to fit the 642 by 971 text area. A resize stops at the same limits. A new canvas image is its natural width up to 640 units, and an image box resizes within 16 to 1,600 units. A text box keeps 80 to 1,600. `TextBox::widths` gives the range for what a box holds.
- `Edit::AddImages` lands stored images as one undo step. On Pages they replace the selected range. At a line's start they go before it, and past its start the line splits around them, so typing goes on after a pasted screenshot. A code block, a card, or a picked image takes them after it. The last image is picked afterwards. On a canvas `ImageAt::Canvas` gives each image its box's top-left, each box goes above every other, and the new boxes come in picked.
- `Edit::ResizeImage` sets a Pages image's width. It and `ResizeBox` on an image box scale the points of every stroke `Text`-anchored on the image about its top-left, in the same `Tx`, so one undo restores both. The pen width and margin ink stay as they are.
- The caret at an image's one position, byte 0, is its pick on Pages. No selection type is added for it. Text typed, composed, or pasted on a pick starts a paragraph after the image. `Enter` on a pick starts an empty paragraph after it, or before it when the image is the document's first block, so there is always a way to write above an image. `Backspace` or `Delete` on a pick removes the image and moves its ink as any removed block's, and an only image leaves an empty paragraph.
- A range removes each image it starts on or passes over, whole, and text never merges into or out of an image. A range that ends on an image stops at the end of the block before it, except a selection that runs to the document's end, which covers a last image, so `Ctrl+A` then `Delete` removes it. When a range removes nothing, `Delete` at the end of a line picks the image below it, and typed or composed text goes where the range began.
- Copied text leaves images out, with no blank line for one. The IME sees an image as an empty line, so its one caret position has a UTF-16 offset of its own. `Document::ime_text_in` is that walk.

### Documents

`Document` holds one Space's blocks, strokes, and on a canvas its text boxes and saved `Viewport`. It is built for a layout by `Document::pages` or `Document::canvas`.

- A Pages document is never empty. With no stored blocks it holds one unsaved empty paragraph, which the first edit persists. Opening a Space writes no block. It saves the Space's `opened_at` and the UI state.
- A canvas document may hold no blocks, and then it has no text position. `Document::start`, `end`, and `from_utf16` return `Option` for that reason.
- `Point` is a block id and a byte offset on a char boundary. `Selection` is an anchor and a head. `Selected` is what a view has selected: `Nothing`, `Text(Selection)`, or `Objects { boxes, strokes }`.
- `Document::clamp_selected` validates every incoming position. Every `Library` verb runs its inputs through it.
- The IME sees a document, or on a canvas the caret's box, as one UTF-16 string with blocks joined by `'\n'`. `Document::to_utf16` and `from_utf16` are the only conversions.

### Text boxes

On a canvas every block belongs to one `TextBox`, which has an origin, a width, and a paint order `seq`. Boxes, strokes, shapes, and lines on one note take `seq` from one counter, so the newest paints on top of any kind. See [decision 0006](decisions/0006-text-box-holds-many-blocks.md) and [decision 0012](decisions/0012-one-paint-order-for-a-canvas.md).

- Canvas units are page units. One unit is one CSS px at 96 dpi.
- Each box's blocks are one contiguous, non-empty run in the Space's block order. `Tx::insert_after` and `Tx::insert_before` copy the box of the block they insert beside, so a split stays in its box.
- Text grows vertically to fit. A corner drag also saves a minimum height, so deleting text keeps reserved space.
- New text boxes use 40.5% of the pane width, clamped to 146–228 canvas units before padding. A drag fixes the width. Fit to text clears the minimum height and follows the longest line. Migration 43 stores this choice as `textbox.fixed_width`. A NULL value preserves the existing width inference. Cards, code and images retain their own sizing rules.
- A box's text has a colour, one of the palette's nine, a size, S, M, L, or XL, and an alignment, left, centre, or right (`BoxText`, migration 35). A new box has the text's colour at M, Pages' size, on the left. The size multiplies every length of each block's style, 0.75, 1, 1.5, or 2.25 times, through the `Room` a box's blocks are shaped in, so the caret, clicks, selection, height, fitting, markers, and checkboxes follow it. The alignment moves each row's caret stops right by its share of the room it leaves, so the painter adds the same shift; cards and code blocks stay on the left, and code keeps its own colours. `Edit::SetBoxLook` changes one of them, or the border, on many boxes as one step, and a box that fit its text is fitted again in that step at a new size.
- A box whose text becomes empty stays while it holds the caret. When the caret leaves, `Edit::RemoveEmptyBox` removes it. A box with an empty card or code block stays, as a drawn shape does, so one placed can be moved and filled later.
- The canvas reaches 1,000,000 units from its origin in each direction.

### Strokes and ink anchors

A `Stroke` has a width (`Fine` 1.5, `Medium` 3, `Bold` 6 page units), a colour (`Ink`, `Red`, `Blue`, `Green`, a palette `Tint`, or a `Custom` one), a paint order `seq`, points, and an `InkAnchor`. The points are simplified once when the pen lifts and are stored relative to the anchor's origin. See [decision 0005](decisions/0005-ink-anchors-to-text.md).

| Anchor | Used on | Resolves to |
|---|---|---|
| `Text { block, at }` | Pages, and a text box's text on a canvas | The caret position of byte `at`: x at its leading edge, y at the top of its row |
| `Margin { block, at }` | Pages only | The left edge of the sheet's text area, and the top of the row that holds `at` |
| `Canvas { origin }` | A canvas only | An absolute canvas point |

- `seq` is not unique. The pieces of an erased stroke share its `seq`, and strokes with one `seq` paint in id order. Do not add a unique index on it.
- Anchors move with the text. `Tx` shifts `at` on insert and delete, moves anchors between blocks on split and merge, and records every moved stroke in the edit's batch and undo step.
- Deleting text never deletes ink. An anchor inside a deleted range moves to the deletion point. Only the erasers, `Delete` on a pick, and undo or redo remove strokes.
- Removing a text box turns each `Text` stroke on it that is not also picked into a `Canvas` stroke at the place it resolves to, in the same step.
- The model rejects a `Margin` stroke in a canvas document and a `Canvas` stroke in a Pages document.
- `InkColor::Ink` paints in the theme's text colour, so default ink reads in light and dark.

### Tasks and tracked lines

A `Task` has a title, an optional done time, an optional due `Day`, an optional `Line`, and created, updated, and deleted times. Tasks list in creation order.

A `Line` names the checklist block a task was promoted from, with a `joined` flag. A task is joined while that block exists, is a `Check` block, and the task is not deleted. See [decision 0007](decisions/0007-tracked-line-block-is-the-source.md).

- While a task is joined, the block is the record. The task's title is the block's text exactly, and its done state is the block's done flag. `Library` updates the task in the same batch as the block. This is the mirror.
- At most one live task owns a given block. `Library` keeps an index from block to task, and the store has a partial unique index.
- A task outlives its line. When the block goes or stops being a checklist line, `joined` becomes false and the task keeps its last title and done state. When the block comes back as a checklist line, by undo or by a new edit, the task joins again and the block's state wins.
- Promoting a line changes no block, so it is not an undo step in the Space. It creates the task and a `Link` to the Space.
- Checking or renaming a joined task from outside its Space is an edit of its block through `Library::edit`, so it is an undo step in that Space.
- `done_at` is set when a task goes from open to done and kept while it stays done.
- Deleting a task sets `deleted_at` and unjoins it. `restore_task` clears it and rejoins the line when no other live task owns the line. When another live task owns the line, the restored task drops its line and keeps its title and links.
- A task typed on the Tasks page has a trimmed, non-blank title. A task whose title is empty shows as "Untitled task". That text is stored in one case only: a restored task that drops its line and has a blank title gets "Untitled task" as its title.

### Links

A `Link` points from a task or a session (`LinkFrom`) to a Space. A task or session links to a Space at most once. A link names the original Space, never a copy. A link may point at a trashed Space, and the app then offers to restore it. Removing a session removes its links in the same batch.

### Focus sessions and the timer

A `FocusSession` is one stretch of focused work: a `Mode` (`Pomodoro`, `Stopwatch`, `Countdown`), an optional task, a start time, focused milliseconds with pauses left out, and an optional end with its `Ending` (`Completed` or `Stopped`). A Pomodoro focus interval is one session. Breaks are not sessions.

`Timer` is a pure state machine over wall-clock time. The app calls its verbs with the clock's time and renders the result.

| State | Entered by | Left by |
|---|---|---|
| `Idle` | Launch with nothing running, Stop, Reset, a countdown running out | Start |
| `Running { interval, since, banked_ms, length_ms }` | Start, Resume, Start next | Pause, Stop, Reset, or its length reached |
| `Paused { interval, banked_ms, length_ms }` | Pause | Resume, Stop, Reset |
| `Waiting { next }` | A Pomodoro focus interval or break running out | Start next, Stop, Reset |

- `Interval` is `Focus(SessionId)`, `ShortBreak`, or `LongBreak`, so a focus interval always names its one open session and a break never has one.
- Elapsed time is `banked_ms + (now - since)`. A tick only repaints and checks the end. A minimized window, a sleeping PC, and a closed app stop ticks and never stop the clock.
- Every verb calls `catch_up(now)` first. An interval that ran out while nobody looked ends at its planned time, with `Completed` and its full length.
- The timer's time is `max(now, high_water)`. A clock moved back stops the shown time until the clock passes `high_water` again.
- At most one session is open. It is the one the timer's focus interval names.
- Stop in a focus interval closes the session as `Stopped`. A stopped session under one second (`SHORTEST_SESSION_MS`) is removed with its links. Reset removes the session with no history entry.
- Stop always starts the Pomodoro count again, in a focus interval, a break, or `Waiting`. Reset keeps the count.
- `Picks` is the task and Spaces that "Working on" names. A change during a focus interval rewrites the open session's task and links in the same batch.
- The timer's verbs return effects. `Library` turns them into session and link records and persists them with the timer in one batch. A `Library` timer verb returns `Chime::Ring` or `Chime::Quiet`.
- Only a transition writes the timer row. A tick that changes nothing writes nothing.
- `Library::open` repairs what a hand-edited file could leave. An open session that the timer does not name closes as `Stopped`. A timer that names a missing or closed session goes to `Idle`. Then it catches up, with no chime.

### Prefs and UI state

- `Prefs` is one record: focus, short break, and long break lengths in minutes (defaults 25, 5, 15, each 1 to 180), long break every n intervals (default 4, from 2 to 12), the countdown length (default 10, from 1 to 600), sound on, and notification off. A change applies from the next interval.
- `UiState` holds the page, the open Space, and the Tasks view. It is `Copy` and is rewritten on every navigation. `Page::ALL` is the only list of pages: `Spaces` (the tabs and the notes bar), `Focus`, and `Tasks`. The stored page name derives from it, and a stored `home`, which Focus 1.0 wrote, opens on the tabs.
- The capture draft is a `String` beside `UiState` with its own change. It held the unsent text of Focus 1.0's Home capture box. Nothing in the app shows or sets it now. Migration 41 turns a draft an old file holds into a scratch note and clears it.

### The Inbox, kept for old data

Focus 1.0 kept quick captures in one Pages Space with the fixed id `SpaceId::INBOX` ([decision 0008](decisions/0008-inbox-is-a-space-with-a-fixed-id.md)). [Decision 0011](decisions/0011-scratch-notes-replace-the-inbox.md) replaced it with scratch notes: a thought is a note page tagged `scratch`, named after its first line. Nothing in the app opens, lists, or searches the Inbox.

- Migration 41 (`0041_inbox_to_notes.sql`, with its Rust half in `flumen-store/src/inbox_split.rs`) moves each capture an old file holds into a scratch note of its own, with its creation time, ink, and images. The Inbox row stays, empty, because the store and the model still expect it.
- Migration 6 inserts the row. `trash_space` and `rename_space` do nothing for it, and two triggers refuse to trash, rename, or delete it. `Library::active()` and `recent` leave it out.
- The model's capture verbs stay with the row: `capture`, `move_capture`, `capture_to_task`, `delete_capture`, and `set_capture_draft`, with `Document::capture_at`, which says what one capture is (a run of neighbouring Inbox blocks with text that share one `created_at`). Tests and the `seed` example call them. The editor's capture menu (`editor/capture.rs`) calls them too, but it shows only in an open Inbox, which nothing opens.
- The companion's bar saves into notes and tasks through `Library::save_quick`, never into the Inbox. See "The bar".

### The companion record

`companion.rs` holds the floating companion's types.

- `Companion` is one record: `enabled`, `icon_shown`, and a `Hotkey`. `enabled` turns off the icon, the tray icon, the hotkey, and running in the tray, all together. `icon_shown` is kept while the companion is off, so turning it on again restores the icon as it was. Every combination is valid. `Companion::DEFAULT` is on, shown, and `Ctrl+Alt+N`, and migration 7 seeds the same row.
- `Hotkey` is a set of `Mods` and a `HotkeyKey`. It always holds Ctrl, Alt, or Win, because a bare key or Shift and a key would take that typing from every app. Its text is canonical, `Ctrl+Alt+Shift+Win+<Key>` with the absent modifiers left out. `Hotkey::parse` reads only that text, so the text and the value map one to one.
- `HotkeyKey` is a letter, a digit, `F1` to `F24`, or `Space`. Each has a Windows virtual key. `HotkeyKey::named` takes GPUI's key names, so the settings recorder passes a keystroke's key straight through.
- `MonitorKey` is the name the platform module gives a monitor, 1 to 128 characters with no control character. The model never looks inside it.
- `IconOffset` is the distance in logical pixels from a monitor's top-left corner to the icon's top-left corner, each axis 0 to 32,767. It is clamped inside the monitor's work area before it is stored, so it is never negative.
- `IconPlace` is where the icon sits on one monitor: a `MonitorKey`, an `IconOffset`, and `placed_at`. The icon opens at the place with the latest `placed_at` among the monitors plugged in. That is derived, so no pointer to a last monitor can dangle.

## The Library

`Library<P: Persist>` is the single owner of the state the UI renders: Spaces, `UiState`, loaded documents with their undo histories, tasks, links, sessions, the timer, the prefs, the capture draft, the `Companion` record, and the icon's places. The app holds one `Library<Writer>` in a GPUI entity.

### One verb, one batch

Each verb changes memory and hands every changed record to the sink as one `Vec<Change>` before it returns. A caller cannot change state without saving it. A verb that changes nothing persists nothing.

- A `Change` is always a full record, or a removal that names an id. Applying the last change per record reaches the same rows as applying all of them, which is what lets the writer coalesce.
- `Persist::persist` is called once per verb and never with an empty batch. The store commits a batch whole or not at all, so a split, a move of a capture, or a timer transition never reaches the disk half applied.
- `Persist::commit_now` asks for what was persisted so far to be committed without waiting for the autosave window. `capture` calls it.

| Group | Verbs |
|---|---|
| Spaces and navigation | `create_space`, `rename_space`, `trash_space`, `restore_space`, `open_space`, `navigate`, `set_tasks_view` |
| Tags and the star | `tag_space`, `untag_space`, `rename_tag`, `delete_tag`, `set_favorite` |
| Documents | `attach_document`, `edit`, `undo`, `redo`, `set_view`, `preview_version`, `end_preview`, `restore_version` |
| Tasks | `add_task`, `rename_task`, `set_task_done`, `set_due`, `delete_task`, `restore_task`, `promote_line`, `link_task`, `unlink_task` |
| Timer | `start_timer`, `pause_timer`, `resume_timer`, `stop_timer`, `reset_timer`, `start_next`, `tick`, `set_timer_mode`, `set_picks`, `focus_on_task`, `set_prefs` |
| Captures, kept for old data | `capture`, `move_capture`, `capture_to_task`, `delete_capture`, `set_capture_draft` |
| Companion | `set_companion`, `place_icon` |

- `set_companion` writes the whole record. Settings and the tray call it.
- `place_icon(monitor, at, now)` stores where a drag left the icon on `monitor` and makes it the latest place. A drag that leaves the latest place where it was writes nothing. `placed_at` is `now`, or 1 ms past the latest when the clock went back, so the latest is never a tie.
- Neither companion verb calls `commit_now`, so a kill can lose a change made in the last autosave window.

`Library` keeps one invariant across records. `ui.open_space` names an active Space or is `None`. Going to Spaces while Spaces already shows an open Space closes it, which brings back the list.

### Edits go through Tx

`Library::edit(space, at, edit, now)` applies one `Edit` at what the view has selected and returns what is selected afterwards.

- `Edit` is one user intent. The text edits are `Insert`, `Delete`, `Break`, `BackspaceAtStart`, `SetKind`, `ToggleMark`, `ToggleDone`, `Indent` (every list line the range touches a level in or out), `SetLink` (link or unlink a range), `InsertLink` (linked text at the caret), and `PasteFragment` (a copy made inside Flumen), and they need `Selected::Text`.
- `Backspace` at the start of an indented list line, and `Enter` on an empty one, move it out a level before either turns it into a paragraph. `Enter` in a quote goes on in the quote, and on an empty quote line it leaves the quote. The stroke edits are `AddStroke`, `RemoveStrokes`, `ReplaceStrokes`, and `CutStrokes`. The canvas edits are `AddBox`, `ResizeBox`, `RemoveObjects`, `MoveObjects`, and `RemoveEmptyBox`. The image edits are `AddImages`, on either layout, and `ResizeImage`, on Pages.
- The view turns geometry, graphemes, and words into explicit ranges. The model decides what an intent does to blocks.
- `Tx` in `document/tx.rs` is the only way to change a document. It records each block, stroke, and box the first time it is touched, and `Tx::finish` keeps only the records that really changed. A record cannot change without being persisted and undoable.
- `Tx::finish` panics in every build when a transaction breaks a box's run of blocks, breaks an image rule of `check_layout`, or leaves a Pages document with no block.
- Text that contains `'\n'` enters a one-line block through one rule. Each `'\n'` starts a new block that continues the kind as `Enter` would. Paste, a merge of a code block's or a card's text, and `SetKind` from `Code` or `Card` to a one-line kind all use it. Between `Code` and `Card` the text moves whole.
- `Enter` in a code block or a card inserts `'\n'`. On an empty last line that follows a `'\n'` it removes that line and starts a paragraph after the block, so on a card's question `Enter` starts the answer and on an empty answer line it leaves the card. `Enter` in a card with no text makes it a paragraph, as in an empty list item.
- A Markdown shortcut fires after one typed character in a `Paragraph` when the text before the caret is exactly `# `, `## `, `### `, `- `, `1. `, `[] `, `[ ] `, `?? `, `> `, or three backticks. It is a second batch and a second undo step. Paste and IME composition never fire one.
- A typed link is a shortcut too: a space typed after an `http://` or `https://` address, a `www.` one, or one with a path such as `github.com/a`, or `Enter` at the end of a line that ends in one, links the address, leaving out the punctuation a sentence puts after it (`WebUrl::typed_at_end`). Undo takes the link off first and keeps the text.
- `Fragment::of` copies a range of one-line blocks with their kinds, depths, marks, and links. `PasteFragment` lands its text as a paste of its lines would, then lays each line's marks and links over it, and gives each line after the first its kind and depth, as it gives the first when the copy began a line and lands on an empty paragraph. Into code, a card, or an image it is plain text.
- For edits that depend on layout, the view supplies every resolved place and the model checks that the list names exactly the strokes that need one. `RemoveObjects` takes a `StrokeOrigin` for each unpicked stroke on a removed box. `MoveObjects` takes a `StrokePlacement` for each picked stroke on text that stays. A missing, extra, or repeated entry rejects the edit.
- `changes()` in `library.rs` is the one place document records become a batch. It also runs the tracked-line mirror for every changed block, so the task rows are in the same batch.

### Undo history

Undo restores records. It does not invert operations. A step holds the before-state of every block, stroke, and box its edits changed. Applying a step through a `Tx` captures the states it overwrites, and those become the step for the other direction. One path serves undo and redo, and redo brings back the original ids.

| Is a step | Is not a step |
|---|---|
| A run of typing, composition, or single-character deletes that joins by the rule below | The viewport of a canvas |
| `Enter`, a paste, a cut, a mark, a kind change, a Markdown shortcut | Promoting a line to a task, and every other change made on the Tasks page to an unjoined task |
| One pen stroke, one eraser drag, one lasso move | An edit that leaves every record as it was, such as a cancelled IME composition |
| Adding a box with its first text, and a move, resize, or delete of a pick | The arrival of a moved capture in its target Space |
| One add of images, however many it lands, a resize of an image, and a cut of a picked image | Copying a picked image |
| A capture, and the removal of a capture from the Inbox | Timer, prefs, navigation, and Space changes |
| Checking or renaming a joined task from the Tasks page, as a step in its Space | Saving a PDF's marks into its file |
| On a PDF, one highlight, underline, or strike-out, over however many pages, a change of its colour, its deletion, and the deletion of another app's annotation | |

- Typing joins the open step when the class matches, the edit starts at the caret the last one left, less than 1 s has passed, and it is not whitespace typed right after a word. "hello world" is two steps.
- Each step stores the `Selected` before and after it. Undo of a group move leaves those objects picked.
- A mark on a PDF's own text is not a record of the document: `PdfMarks` holds it. A step keeps those marks as `MarkState`s beside its records, and `PdfMarks::put` puts one into its state and returns the one it was in, so the marks and the drawing on a PDF share one history. Once a Save took another app's annotation out of the file, `History::forget_foreign` drops it from the steps, for nothing can bring it back.
- An empty box's removal joins the step that emptied the box when that step is still the latest.
- A capture that arrives in a Space empties that Space's undo and redo history. `Ctrl+Z` in the Inbox brings a moved capture back and leaves the copy where it is.
- History is per Space, holds 500 steps, lives in memory, and is empty after a restart. Any new edit clears redo. A note's history of versions, which outlives a restart, is in "Note history".

### NeedsDocument and the load-and-retry queue

`Library` holds a document only once its Space was opened or needed. A document loads at most once per session and is never evicted.

- A verb that needs a document that is not in memory changes nothing and says which Space it needs. `set_task_done`, `rename_task`, and `restore_task` return `NeedsDocument(space)`. `move_capture` returns `MoveError::NeedsDocument(space)`.
- The caller loads the document through `Writer::load_document`, attaches it with `attach_document`, and calls the verb again. The second call looks its target up again by id, so it acts on what is there then.
- `attach_document` ignores a document for a Space already in memory, because memory is newer. It checks each tracked block against its task and repairs a difference in one batch.
- `crates/flumen/src/loads.rs` holds the one `load` function and `LoadQueue<V>`. Verbs wait behind one load per Space. A later verb replaces an earlier one that sets the same thing, under every Space's load. So two clicks during a load cannot act twice, and the last Space picked for a capture wins. The Tasks page holds a queue of `LineVerb`s, and the tabs' `Workspace` holds the queue of `MoveCapture`s for the capture menu.
- A load counts as done only when the document is in memory afterwards.
- `capture` never waits for a document, because the store reads the Inbox's document on every launch. When that read failed, `capture` returns `Captured::NoInbox` and changes nothing.

## Storage

### One SQLite file

The database is `flumen.db` in `%APPDATA%\Flumen`. `--data-dir` replaces the folder. See [decision 0001](decisions/0001-sqlite-wal-one-writer-thread.md).

**From Focus.** The app was called Focus before, with its notes in `%APPDATA%\Focus` (`Focus-dev` for other builds) and its database `focus.db`. `flumen_mcp::data_dir` holds the one rule for the folder. The app's start without `--data-dir` renames the old folder to the new one when only the old one is there; when the rename fails, such as while an old Focus still holds its database, that run uses the old folder where it is, says so on stderr, and the next start tries again. The bridge and the `flumen` command never move it: they use the Flumen folder when it exists, else the old one. Before the store opens, `flumen_store::database_path` renames `focus.db` and its `-wal`, `-shm`, and `-journal` to `flumen.db` when `flumen.db` is missing, and puts back what it moved if a rename fails. A restore takes an old backup's `focus.db` (manifest `"app": "focus"`) as `flumen.db`. The Google sign-in kept under Focus's Credential Manager name moves to Flumen's on the first look, and a sign-in after the rename takes the `Focus` task calendar Focus made as the app's own. The events' `focusTask` and `focusDone` properties, the `focus` start of their ids, and the PDF marks' `FocusMark` key, `focus-` names, and `focus1` payloads stay as Focus wrote them, since files and calendars made before the rename carry them. The installed build, on the person's own folder and outside a replay, clears the reminders still scheduled under `Focus.App` and deletes that app id's key.

`open` sets, in order: a zero busy timeout, `locking_mode=EXCLUSIVE`, `journal_mode=WAL`, `synchronous=NORMAL`, `wal_autocheckpoint` of 4,000 pages, `foreign_keys=ON`, and `recursive_triggers=ON`. The last makes a `REPLACE` conflict fire delete triggers, so a replaced row's words leave the search index. With exclusive locking a second Flumen process fails its first read, which maps to `OpenError::InUse`. The app's single-instance claim stops a second launch on the same folder before it opens the file, so the app meets `InUse` only when that claim failed.

| Table | Holds |
|---|---|
| `space` | One row per Space, with `favorite`. Triggers fix `layout`, protect the Inbox row, and keep the Inbox unstarred |
| `tag`, `space_tag` | One row per tag, and one per tag a Space carries. A Space's `space_tag` rows are rewritten with the Space. Triggers keep the Inbox untagged. `tag.name` has no unique index, because one batch can rename a tag and make another with its old name |
| `block_fts`, `task_fts`, `space_fts` | FTS5 indexes over `block.text`, `task.title`, and `space.title`. See "Search" |
| `ui_state` | One row: page, open Space, Tasks view, capture draft |
| `block` | One row per block, indexed by `(space, ord)`. `lang` holds a code block's language key, and no other kind has one. An image row holds its file's hash in `image`, its pixel size in `image_w` and `image_h`, and on Pages its shown width in `width`. Triggers fix `space` and `textbox` |
| `block_depth`, `block_quote` | A list line's depth past the top level, and a row for each quote, which `block` stores as a paragraph (migration 36). The kind CHECK on `block` can't take a new kind without rebuilding `block` and every table that names it. A depth on a line that isn't a list line, or a quote row on any kind but a paragraph, makes the load `Corrupt` |
| `block_rule`, `block_callout`, `block_table`, `block_embed`, `block_link` | A divider, a callout's look, its type as an imported file wrote it, and whether it is folded, a table's column count, header row, and alignments, the note a note card shows with the title it last showed, and a link card's address (migration 40). Each new kind is a paragraph with a row here, as a quote is. A note card's target has no foreign key, as a note link's has none. |
| `space_name`, `space_detail` | A note's other names, and its details as keys and values, each in the note's order (migration 40), cascading with the note. |
| `note_link` | One row per block and note it links to (migration 37), written with the block and cascading with it. A target has no foreign key, since a link outlives a note deleted for good. The snapshot reads every row with its line's text, for Linked from |
| `note_version`, `note_version_image` | A note's earlier versions (migration 38), each a deflated copy of its document rows with their SHA-256, and the images each one shows. A version's key is a rowid, since versions never reach the model. They cascade with the note when it is deleted for good. See "Note history" |
| `stroke` | One row per stroke. Points are little-endian `f32` pairs in a BLOB |
| `textbox`, `canvas_view` | A canvas's boxes and its saved viewport. A box's `frame` is `card` or `plain`, `card` for every box from before too, and `min_height` its least height or NULL (migration 40) |
| `task`, `session`, `link` | Tasks, focus sessions, and links, with partial unique indexes |
| `timer`, `timer_pick`, `prefs` | One timer row with its picked Spaces, and one prefs row |
| `companion` | One row: `enabled`, `icon_shown`, and the hotkey's canonical text. Migration 7 inserts it on, so data from before the companion opens with it on |
| `icon_place` | One row per monitor the icon was dragged on, keyed by the monitor's name, with `x` and `y` in logical pixels and `placed_at` |

Every table is `STRICT`. Every id is a 16-byte BLOB. Every time is milliseconds since the epoch. Child rows use deferred foreign keys, so a batch may apply its rows in any order that the unique indexes allow.

Writes are upserts with `INSERT ... ON CONFLICT(id) DO UPDATE`. Fixed columns such as `layout` and `block.space` appear in the insert and never in the update. Do not use `INSERT OR REPLACE`, because it bypasses the triggers.

### Migrations and their fixtures

- `MIGRATIONS` in `migrate.rs` is one append-only list of SQL files under `crates/flumen-store/migrations/`. Version `N` means the first `N` entries have run. The version is `PRAGMA user_version`.
- Each step runs in its own `BEGIN IMMEDIATE` transaction that also sets the version, so a crash mid-step leaves the previous version intact.
- A file with a newer version returns `OpenError::TooNew` and is left untouched. A file at version 0 that already holds tables is `Corrupt`.
- Migrations do not use `IF NOT EXISTS`, so they cannot hide drift.
- `crates/flumen-store/fixtures/v{N}.sql` is a frozen file of version `N` with data in it. The tests check that each fixture's schema equals what `MIGRATIONS[..N]` builds, so editing a shipped migration fails the tests. They then open every fixture, migrate it to the latest version, and compare the snapshot with an expected one written in the test.
- To change the schema, add `000N_name.sql`, add `fixtures/vN.sql`, and add the expected snapshot for it in `migrate.rs`. `.gitattributes` keeps `.sql` files on LF line endings, because the fixture check compares schema text.
- To rebuild a table, rename the old table away and create the new one under its real name, as migration 4 does for `stroke`. Renaming a new table into place stores a quoted `CREATE TABLE "name"` in the schema, which fails the fixture's check of the schema text.
- With foreign keys on, renaming a parent table rewrites its children's references to the old name. So migration 10, which adds `card` and the `lang` column to `block`, rebuilds `block` and `stroke` together. It renames both away, creates both, copies the rows with each block's rowid kept for `block_fts`, drops the old tables, recreates every index and trigger, and rebuilds `block_fts`. Old code blocks get `lang = 'plain'`.
- Migration 11 rebuilds `block` and `stroke` the same way, to add the kind `image` and four columns. Its CHECKs alone say what an image row is: a 64-digit lowercase hex `image`, a pixel size in `u32` range, a `width` of 16 to 1,600 exactly when the image has no text box, and no text, marks, or check. A row whose columns don't parse, or a Pages image without a width, makes the load `Corrupt`.

### Image files

An image's bytes live outside SQLite, in `<data folder>\images\<64 hex digits>`, one file per SHA-256, with the bytes as they came and no extension. The same picture pasted twice is one file, and a path follows from the hash alone. See [decision 0010](decisions/0010-images-stored-by-hash.md).

`ImageStore` in `flumen-store/src/images.rs` owns the folder. The app holds one in the `Images` global, made beside the storage thread from the same data folder. `ImageStore::new` touches no file, so startup is unchanged.

- `put(bytes)` reads the size from the header, EXIF orientation applied, without decoding the pixels. It refuses what is not PNG, JPEG, GIF, WebP, or BMP with `PutError::NotAnImage`, and a side over 16,384, more than 100 megapixels, or more than 400 MB decoded with `PutError::TooLarge`, because GPUI's atlas can't upload such an image and retries a failed upload every frame. The editor's decode applies the same `too_large` rule, so a stored image always decodes. A dropped or picked file goes through `read_image_file`, which reads the header first and the rest only for an image `put` keeps. Then it hashes the bytes. When the file is not there yet, it writes `<hex>.<unique>.part`, syncs it, and renames it into place. A second `put` of the same bytes writes nothing.
- A `put` hashes and syncs, about 9 ms for a 5 MB JPEG, so it runs on the background executor, never on the main thread.
- The first `put` of a run removes every `.part` it finds, before it writes one of its own, so each one it removes is a killed put's that no block names.
- `png_from_bmp` turns a clipboard CF_DIB into a PNG, so the store keeps a format every viewer opens. Every other file is stored byte for byte.
- `remove_unused_images` runs once at launch, after the store opens. It asks the storage thread for the used hashes, which are every image any stored block names, including blocks in trashed Spaces, and every image a kept version shows. That thread commits pending changes first while saves are healthy; when saves are failing or that commit fails, it returns an error instead of scanning, so the launch deletes nothing. The caller then removes each `<64 hex>` file in `images` that no block names, and leaves a `.part` or any other name that is not a hash alone.

### The single writer thread

`flumen_store::start(path)` spawns one thread and returns at once. The thread opens the file, migrates it, loads the `Snapshot`, checkpoints once, and then owns every write. The connection never leaves that thread. The app calls `Starting::wait()` inside GPUI's run callback, after GPUI's own setup, so the load overlaps that setup.

`Writer` is the handle. Sending never blocks the UI.

| Message | Effect |
|---|---|
| `Changes(Vec<Change>)` | One verb's batch enters `pending` whole |
| `CommitNow` | Commit what is pending at once. Nobody waits for the result |
| `Flush(reply)` | Commit everything sent before it, then reply. Only the quit path calls it |
| `Load { space, layout, reply }` | Read one Space's document. Served in channel order, so it sees every batch sent before it |
| `Search { query, limit, reply }` | Commit what is pending, then search. Skipped when its reply's receiver is gone. See "Search" |

`Writer::next_event` yields `SaveFailing`, `SaveRecovered`, and `Stopped`. When the last `Writer` clone drops, the thread commits what is pending and closes the file before the drop returns.

`Writer::batches_sent` counts the batches `persist` was handed, and `Writer::batches_committed` counts those a finished commit holds, in the order the thread received them. A batch counted as committed survives a kill of the process. Two atomics hold the counts, so reading them wakes nothing and no event marks a commit.

### The autosave window and commit now

- `AUTOSAVE_WINDOW` is 100 ms. The first change into an empty batch sets a deadline of now plus the window. Later changes never move it, so steady typing cannot postpone a save.
- Pending changes are keyed by record and the last write wins. A remove and a restore of one record in one window coalesce to the restore. Typing in a block that holds anchored strokes rewrites those strokes on each keystroke, and the store sees about one write per record per window.
- When the deadline passes, the thread drains the channel and commits the whole batch in one `BEGIN IMMEDIATE` transaction.
- `CommitNow` runs the same commit path at once. While a commit is failing it does nothing, so the retry keeps its backoff.
- On a failed commit the thread rolls back, keeps the batch, emits `SaveFailing` once, and retries after 1 s, doubling to 30 s. The shell shows a banner until `SaveRecovered`.
- While nothing is pending and the WAL is checkpointed, the thread blocks with no timer, so an idle app has no storage wakeups.

### Commit ordering tiers

Unique indexes check each statement at once, unlike the deferred foreign keys. So a commit applies every row that releases a unique slot before any row that claims one. Within a tier, rows apply in key order.

| Tier | Changes | Why |
|---|---|---|
| 0 | `LinkRemoved`, `SessionRemoved` | A removed link frees its `(task, space)` or `(session, space)` pair for a replacement with another id. A removed session frees the open slot for `session_one_open` |
| 1 | A `Task` that is deleted or has no line, and a closed `Session` | They release a line for `task_line_once` and the open slot for `session_one_open` |
| 2 | `Timer`, and an open `Session` | The next session claims the open slot after the last one closed |
| 3 | Everything else, the `Companion` record, icon places, and tags included | In key order: `Ui`, Spaces, text boxes, blocks, strokes, views, tasks, links, prefs, the draft, the companion, icon places, tags. The companion and tag tables have no unique index besides their keys |

In tier 3 a text box sorts before the blocks that name it, which the same-Space trigger on `block.textbox` needs. A tag's rows may apply before or after the Spaces that carry it, because the foreign keys are deferred and no pending Space carries a tag the same commit removes. `order_tests.rs` covers each pair with ids in both orders.

### WAL checkpoints

The WAL is copied into the database file in four places:

1. As the file opens, in `open_and_load`, after the load and before the first change can arrive. A run that was killed leaves its WAL behind, and this keeps runs that are each killed early from growing it.
2. When the writer has been idle for 1 s after a commit (`IDLE`), with `wal_checkpoint(PASSIVE)`. No save waits behind this one.
3. By SQLite's own automatic checkpoint, after the commit that takes the WAL past 4,000 pages, about 16 MB. This bounds the WAL when the writer never idles, and it runs inside that commit. The search triggers make a keystroke's commit write about 7 pages instead of 1, and at 1,000 pages a checkpoint landed in about 2% of keystroke commits, which broke their 1 ms budget at p99.
4. When the connection closes.

The first two are each followed by one small write, a rewrite of `user_version`. The first write after a checkpoint starts the WAL over and syncs its header, and this keeps that cost out of the next save.

The checkpoint at open stays in `open_and_load`. At the start of the writer's loop it delays a first save past its window.

### What a kill can lose

- A killed process loses at most the changes made in the last autosave window, plus the commit and thread scheduling time. The file opens clean, and no batch is half applied.
- A change followed by `commit_now` whose commit has ended is never lost. A capture is in the file well inside a millisecond in the common case.
- A commit can take tens of milliseconds when SQLite's automatic checkpoint lands on it.
- A normal quit loses nothing. The quit hook saves the canvas view and then calls `flush` with a 2 s timeout.
- An image's file is written, synced, and renamed into place before the edit that names it is sent, so a committed image block always has its file. A kill between the two leaves a file no block names, and a kill inside a `put` leaves a `.part` that the next run's first `put` removes.
- Power loss was never tested. SQLite documents that WAL with `synchronous=NORMAL` stays consistent after power loss and can drop the last commits.

### Note history

The storage thread keeps earlier versions of each note, with nothing for the user to press. See `versions.rs` in `flumen-store` and `library/versions.rs` in `flumen-model`.

- A version is every column of the note's rows in the document tables (`block` and its nine side tables, `stroke`, `textbox` with `textbox_fill`, `shape`, `connection`, and `locked`), read in key order, encoded, deflated, and stored with the SHA-256 of the bytes before compression. A version equal to the note's newest one, or one of a note with no rows, is not stored. A canvas's view is not content, so it is not in a version, and moving around a note keeps none.
- The writer marks a note changed when a batch holds one of its document records. A note unchanged for `VERSION_IDLE`, 3 minutes, gets a version once nothing is pending; the wait is one more timeout in the writer's loop, so an idle app still has no wakeups. `Writer::keep_version` asks for one at once, after committing what is pending: a closed tab sends it, and so does `Persist::keep_version`, which the model calls before a restore, an import of cards, and an AI app's change. The quit path sends `keep_versions` before its flush, and the writer keeps versions of every changed note as it closes.
- A note's first change in a session keeps what the file holds first, unless that is its newest version already, so a note last changed before a kill, or before migration 38, can go back to how it was.
- Keeping a version thins the note's history in the same transaction: every version of the last day stays, then the newest of each hour for a week, then the newest of each day for 30 days, and none older. Then the oldest go while the note's versions take more than `HISTORY_CAP`, 10 MB compressed. The newest always stays. The first time the writer has nothing to do in a session it thins every note's history once.
- Reading a version back fills an in-memory copy of the document tables, made from the file's own `CREATE TABLE` text with no triggers and no foreign keys, and runs `load_document` over it. So a version loads exactly as the note would, a column a later migration adds takes its default, a table a version doesn't hold stays empty, and a version kept by a newer schema is refused. A table or column added to a version changes every note's bytes, so each note keeps one more version at its next change, once; migration 40 did this. A 3,000-line page keeps a version in about 10 ms and reads one back in about 20 ms, both on the storage thread; it stores about 37 KB.
- `Library::preview_version` holds a version beside the note's document. `Library::shown` returns it while it shows, and the editor reads every document through `shown`, so the version draws in the note's place. Its revisions are renumbered past any the note reaches, so the editor's caches, which compare revisions, never mix the two. While a note shows a version, `edit`, `undo`, `redo`, and the other verbs a view calls on the document refuse, so nothing typed on the version reaches the note; a joined task's line still follows its task.
- `Library::restore_version` asks for a version of the note as it is, then applies the version's records through one `Tx`: every object the version lacks goes, and every object it holds comes back with its id. It is one undo step. A card's schedule is stored by its block, so it stays with the card.
- In the app, **History...** in a note's menus opens the list of its versions beside the note, newest first, in `tabs/history.rs`. A picked version shows read-only with **Restore this version** and **Back to now** above it, and the editor's toolbar hides. The editor starts over on the shown document with `reset_for_history`, so no caret or field names a block the other document lacks. History closes when its note leaves the panes or the Trash takes it.

### Corrupt and damaged data

- At startup `load` parses every Space, task, session, link, tag, and icon place, the timer, the prefs, `ui_state`, and the `companion` row. A row that does not parse is `OpenError::Corrupt` with its table and id in the reason. So is a missing Inbox, timer, prefs, `ui_state`, or `companion` row, a hotkey whose text is not canonical, two tags with one `TagKey`, and a `space_tag` row that names a missing tag or Space.
- A search index found corrupt by a commit or a search is rebuilt once from its table with FTS5's `rebuild`, and the commit or search runs again. Damage that SQLite reports as something other than corruption, such as a broken structure record, is not caught, and every commit then fails as any failing commit does.

### Search

Migration 9 adds three FTS5 tables with external content: `block_fts` over `block.text`, `task_fts` over `task.title`, and `space_fts` over `space.title`. They use `unicode61` with diacritics removed and a prefix index for 2 and 3 characters. Triggers on each table write the index inside the statement that writes the row, so a kill cannot split a row from its index. The index points at rowids, so nothing may run `VACUUM`, and a migration that rebuilds one of the three tables must rebuild its index too.

- `Writer::search(query, limit)` parses the query on the caller's thread and returns a future, like `load_document`. Words split where the tokenizer splits, words with no letter or digit are dropped, and each remaining word becomes a quoted prefix term, so typed text never reaches `MATCH` unquoted. A query with no words returns nothing without a message.
- On the writer thread a search commits what is pending first, so it sees every batch sent before it. While saves are failing it searches the file as last committed and leaves the retry alone.
- A Space matches when every word is in its title or in any of its blocks. Titles that hold every word rank first, then by relevance. A Space appears once, as a `Hit::Space` at its title or at the block that holds the most words, ties broken by bm25. A task matches when its title holds every word. Trashed Spaces and deleted tasks are left out. The store still returns hits in the Inbox, and `search.rs` drops them, so none shows. A joined task whose line is already a Space hit is left out, since that hit opens the line.
- One tokenizer reads a query for the store and for the overlay's suggestions. `#name` and `#"name"` become tag keys, made in Rust because SQLite's `lower()` folds only ASCII, and every level keeps only Spaces that carry every tag, through `space_tag`. A query with tags and no words lists every active carrier by `last_used`, as title hits with empty snippets, past the limit. A tag in the query hides tasks.
- The search tries the cheapest level first and stops when the list is full: titles that hold every word, then blocks that hold every word, then a pass over each Space's blocks for words spread across them.
- A `Snippet` is up to 12 words as runs marked matched or not, with line breaks turned into spaces.
- `Writer::search_text(query, limit, skip)` is the notes bar's: notes past `skip` (those the bar already lists by name or tag) whose single block or PDF page holds every word, never titles or tasks, with `#tags` as above and tags alone finding nothing. Each `TextHit` is at its best block or page by bm25 and says how many more hold the words. Notes rank by how many blocks and pages hold the words, then the best's bm25. A common word is in thousands of blocks, so the blocks are found and counted by rowid alone, with trashed and untagged notes dropped from sets read once rather than by a join per row; bm25 runs only on the blocks of the notes that make the cut, and one pass per index makes every snippet. On the 1,000-Space library it answers in 3.6 to 8.0 ms at the median and 7 to 13 ms at p95, where `search` took 1.4 to 6.7 and 7.6 to 12.9 ms in the same run.
- The notes bar's search (`spaces/text_hits.rs`) asks `search_text` once its words reach two characters, for up to 20 notes, and shows them under the tree as **In notes**, two tree rows each: the note's name with `+n` or its PDF page, and the excerpt. The tree's rows keep their indices, since the hits follow them. Only the newest query's answer shows, and it stays until the next answers, so the section doesn't blink while a word is typed. The Trash and a shorter query clear it at once. Hits are dropped at draw when their note is listed above, gone, trashed, the Inbox, or outside the bar's other filters. A click or `Enter` on the name opens the note with `Landing::Match`, or `Landing::Page` for a PDF, as `Ctrl+K` does, and `Enter` in the field opens the first hit when no name matched. The results don't follow edits made after they came; the next keystroke asks again.
- An `OpenError` opens a small window that states the problem and the data folder. It writes nothing.
- Documents are parsed when they load. The open Space's document loads at startup, and a bad one is `Corrupt`. Any other Space with a bad document fails only when it is opened, with `LoadError::Corrupt`.
- The Inbox's document is read on every launch. When its rows do not parse, the launch continues without it, `Snapshot::inbox_document` is `None`, and `capture` returns `NoInbox`. Nothing in the app captures, so nobody sees it.
- `(space, ord)` has no unique constraint, because one undo batch can remove a block and restore another with the same key. Two stored blocks with one key are rejected on load.
- A foreign key from `stroke` to `block` has no cascade. A batch that would leave a stroke on a missing block fails to commit, and the writer would retry it forever. The model never builds such a batch, and `Tx::remove_blocks` and `Tx::remove_box` assert it.

## The app

### Startup and quit

`main` parses the arguments, claims the data folder for this process, starts the storage thread, and runs GPUI. A launch that finds another Flumen on the same folder exits before it opens the file, and wakes that Flumen unless the launch is a check's (see "The main window and the second launch"). Inside the run callback `main` sets the theme and the `Clock`, waits for the snapshot, binds keys, builds `Library::open(snapshot, writer, now)`, and opens the main window. `Shell` builds the companion's controller in that window, and the companion appears after the window's first frame. No syntax grammar is built at startup.

- The main window is 1040 by 680 at first and 640 by 420 at least.
- `on_window_closed` quits once no `Shell` window remains. GPUI's Windows backend keeps running after the last window closes, and the companion's windows alone do not keep the app open.
- The quit hook calls `Shell::before_quit`, which saves the open canvas's view and lets the companion keep the bar's text and let go of the tray icon and the hotkey. Then the hook flushes the writer, prints any reports, and prints `clock-offset=<ms>`.

### The shell and the pages

`Shell` is the main window's root view. It draws the title bar, the navigation rail, the current page, and the save-problem banner. The rail (`RAIL` in `shell.rs`) holds Scratch, Notes, Focus, and Tasks, with search and the settings gear at its foot. Settings is a page of its own (`SettingsPage`) that shows in the content area. `Shell` also owns the `Ticker`, the replay runner, and the companion's controller `Float`. `Shell` lives as long as the process, because closing its window either hides the window or ends the app.

| Page | File | What it shows |
|---|---|---|
| Spaces | `tabs.rs`, `spaces.rs`, `spaces/` | The tabs in the title bar, one or two panes of open notes, the new tab page, Home while no tab is open, and the notes bar beside them with its folders, search, sort, filters, and the Trash. A note page heads its first sheet with its name over a row of its tags and details, with Study, Linked, and the `...` menu in the pane's top-right corner |
| Focus | `focus_page.rs` | The time, the mode, the buttons, "Working on", the settings menu, and the session history. `looks.rs` draws the picture behind the timer and gives the page's colours on it |
| Tasks | `tasks.rs` | The Today, Upcoming, and All views, the add field, and each task's row |

- `Navigate(Page)`, `ShowTask`, and `OpenLine` are app-level actions, so they work wherever focus is. `Ctrl+1` and `Ctrl+N` start a new scratch note in a new tab, `Ctrl+2` opens the notes bar, `Ctrl+3` and `Ctrl+4` show Focus and Tasks, and `Ctrl+,` opens Settings (`bind_navigation_keys`). The companion's windows stop these keys at their roots, so those keys typed there never change the page of a main window the user cannot see.
- The main window's title row is drawn by the app, 44 px tall (`titlebar::MAIN_HEIGHT`). It is the tab strip (`tabs.rs`): the notes bar's button, the tabs and `+`, an empty part that drags the window, the split button, Tab actions, and the window's buttons. The app mark sits at the top of the rail, in the same row. `WindowControlArea` cells let Windows hit-test drag, minimize, maximize, and close. A Mac draws its own buttons over the left end of the row (`platform::SYSTEM_BUTTONS`): the app draws none, leaves out the mark, and starts the next column further in, except in full screen, where the system hides its buttons. `titlebar::drags` makes an empty part of the row move the window on both systems. Other windows, such as the error window, use `titlebar::title_bar`, 32 px tall (`titlebar::HEIGHT`), which says "Flumen". Before Windows 11 Windows draws no frame along the top of such a window, so `titlebar::top_line` draws a one-pixel line there, except while the window is maximized. The window title, which the taskbar shows, carries the timer.
- `Theme` is a GPUI global with a light and a dark palette. It follows the Windows setting, and `--theme light|dark` replaces that at launch. Every window draws from it, and a change of the Windows setting redraws them all.
- The tab list (`Tabs` in `tabs/state.rs`) can be empty. Then nothing is active or split, `Shows::Home` fills the one pane, and the strip holds only `+`. Home is the new tab page under its own name. Closing the last tab leads there, and so does its note going to the Trash or out of a focus session. Any note that opens becomes the first tab. On Home the tab keys do nothing, and Split and Close tab are greyed out.
- A start with no tabs to bring back and no note left open shows Home and makes no note. A file in use opens on its last page, with its tabs. The tabs file of Home has an empty list, which 1.0.5 and earlier read as nothing open.
- `text_field.rs` is the one text field, single-line or multi-line. Both modes lay text out as rows through `rows.rs`, which the editor's blocks also use. The multi-line keys bind in a second key context, `TextArea`.
- `picker.rs` is the one popup picker. It lists eight rows at a time and typing narrows it.
- The Linked panel floats over the right side of an open Space, 280 px wide, below the editor's toolbar, so the whole bar stays clickable. It lists the live tasks that link to the Space and its ended sessions.
- "Linked from N notes" sits beside the Linked chip when other notes link to the open one, and opens a list in the same place: each note's name and the line that links, and a click opens that note with the caret at the end of the line. One of the two lists shows at a time.

### Reviewing cards

Cards are scheduled with FSRS. `CardSchedule` in `flumen-model/src/fsrs.rs` holds one study item's state (due day, stability, difficulty, reps, lapses, and the hardest grade of its last day) and computes the next one with the FSRS-4.5 default weights and a target retention of 90%, with nothing to set up. The schedules are stored in SQLite, one row per card and cloze. Migration 45 added the grade, which is NULL for a card last studied before it. AI apps read all of it with the `cards` tool (`mcp/tools/study.rs`), which lists studied cards of the notes they see, the hardest first; only the user grades a card.

`Review` in `flumen-model/src/review.rs` is one study run over the cards of one note or of several. It reads no clock and no randomness of its own and writes nothing: the caller passes the time and a seed, and stores each grade.

- `Review::cards` is the one place that says which blocks are reviewed: every `Card` with text, in block order. `Review::card_items` makes the study items (`CardRef`) from them: one for a question-and-answer card, and one for each cloze index of a cloze card.
- `Review::study(items, seed, now)` puts the due cards first, then the new cards, which have no schedule yet, then the rest, each part shuffled with splitmix64 and Fisher-Yates. "Study all" uses `Review::study_mixed`, one shuffle over every card. `Review::start_items` takes a list as review cards with no learning steps. The overlay passes the `Clock` time as the seed. Two items of one card never come up back to back while anything else is left.
- While a card is up, the review shows its question or its answer. `flip` shows the answer, and `grade` takes one of `Grade::ALL`, Again, Hard, Good, or Easy, while the answer shows. Again brings the card back after `AGAIN_STEP_MINUTES` (1 minute), a new card graded Hard comes back once more after `LEARN_STEP_MINUTES` (10 minutes), and Good or Easy is done with it for the session. A waiting card comes up once its time comes, before unseen ones, and when only waiting cards are left the soonest shows at once. When nothing is left the review is `Finished { total, needed_again }`, where `needed_again` counts the distinct cards graded Again.
- Each grade goes to `Library::grade_card`, which stores what `CardSchedule::after_session_grade` says. A card's first sight in a session is an ordinary FSRS review (`CardSchedule::review`). A repeat after an Again follows FSRS's same-day rules, so a card is never left due today and a review card lapses once a session. Each grade button shows what it would do: a learning step in minutes, or the days until the card is due again.
- It holds only ids and reads each card's text from the documents when it shows. A card whose block is gone or no longer a card when it comes up is skipped. A `flip` or `grade` for a card that vanished does nothing, so a key never acts on the next card. It still says something changed, because the card showing changed, and the overlay redraws. `undo` takes back the last grade, skip, or drop.

`spaces/review.rs` draws the overlay over one note's pane, or over the content area for the cards of several notes: the picked tags', or the notes linked to a Focus session. `Space` or a click flips, and `1` to `4` grade Again, Hard, Good, and Easy. `Enter` advances: it flips a question, grades Good on an answer, and on the end screen starts a run over every card. `Ctrl+Z` takes back the last grade, and `Escape` closes. The toolbar has Undo, Edit, Skip, and Suspend, and the end screen has Undo, Review again, and Done. A key held down repeats, and the review ignores the repeats, so a held `Enter` acts once. Cards show their marks, clozes, highlighted code, and images (`spaces/review_card.rs`).

### Tags, the star, and filters

- "Add tag" under an open Space's title opens the picker. Typing lists the matching tags the Space doesn't carry first, then the ones it carries, checked, then "Create tag" for the typed name. Enter takes the first row, so it adds a matching tag before it makes a new one. Picking a carried tag removes it.
- The filter panel (`filter_panel` in `spaces/tags.rs`) has one row of options: All, the kinds (Pages, Spaces, PDFs), Scratch, Trash, and Changed by AI. A kind is one of the kinds, and the others each add to it. Under the row are a chip for each tag, with how many listed notes carry it, and Match all or Match any. Starred is not in the panel: it is a row at the top of the notes bar's tree (`starred_row` in `spaces/bar_tree.rs`), which shows only starred notes, or all again. While anything narrows the list, a hint line under the bar's top row says what does, with one x to clear it (`spaces/filter_strip.rs`).
- The picked options and tags live in the page's view and reset on restart. A picked tag that loses its last active carrier is unpicked. The list builds rows only for the range in view.
- Rename and delete open from a filter chip's right-click menu, `F2` or `Delete` on a focused chip, or the `...` tag list, which counts carriers in the Trash too. Rename is an inline field that says when it merged two tags. The delete confirm opens with the keys on Cancel.
- A click on a star, an x, or "Add tag" leaves the keys with the editor. `Esc` closes a popover and gives the keys back to the control that opened it, or to the page's keys home.
- A note has one menu (`spaces/row_menu.rs`). A row of the notes bar opens it by its `...`, which shows on hover and on keyboard focus, or by a right-click, and the `...` in a note's corner opens the same items in the same order. `note_menu_lines` lists them, in groups: Fit all and Dot grid on a note space; Star or Unstar, Rename (an inline field on a row), Tags... (the "Add tag" picker, anchored to the row), Move to folder..., and Link to a task...; Note details, History..., and a page's Outline; a page's cover items, or a PDF's file items; Study cards while it has cards, Study all cards while only some are due, and Make cards from callouts; Open beside, Close this pane while it shows in one of two, Show in notes bar, and Export... for a note that is not a PDF; Keyboard shortcuts; a note page's counts; and Move to Trash. A Trash row has no menu: it shows Restore and Delete. Delete asks "Delete for good?" on the row (`Library::delete_space_for_good`), and Empty Trash, which also asks once, deletes every note in the Trash (`Library::empty_trash`). Each start deletes for good the notes that have been in the Trash for 30 days (`purge_expired_trash`, `TRASH_RETENTION_DAYS`).
- A row's popover closes, and the keys go to the list, when its row stops drawing: scrolled out of view, filtered out, unstarred while Starred is on, or trashed. `close_popover` is the one place that decides where the keys go.

### The Ctrl+P palette

`palette.rs` holds the command palette that `Ctrl+P` opens over the main window, app-level as `Ctrl+K` is, and stopped at the companion's roots. It lists actions only; `Ctrl+K` finds notes.

- Each entry is a GPUI action. When it opens, `palette::entries` reads, from where the keys are, which actions that element's dispatch path takes (`Window::is_action_available`), and each one's shortcut there (`highest_precedence_binding_for_action_in`); the note's own items (`NoteMenu`), the tabs', and the app's apply anywhere. So a note page lists Study cards while it has cards, Export..., Outline, and its other menu items, and the text's actions, Find in note, Bold, Italic, Highlight, Strikethrough, Link..., Draw, Undo, and Redo, only while its text had the keys.
- It is the one popup picker (`picker.rs`, `PickKey::Command`) in a frame of its own at the top of the window. Typing narrows it to the entries whose name holds every word typed. The ones run last come first, for this run of the app (`Recent`).
- `Enter` or a click gives the keys back to where they were and dispatches the action there, as its key would. `Escape` or a press outside closes it. Under a replay it prints `palette-run action=`.
- New note page, New note space, Open a file..., and Open a folder... are actions of the palette's own, which the shell takes.

### The outline and the word count

- **Outline**, in a note page's `...` menu and the palette (`NoteItem::Outline`), opens a slim list of the page's headings at its right edge (`editor/outline.rs`), each indented by its level. The heading in view, the last whose top has scrolled above the middle of the view, where a jump puts a heading, is marked with a short accent bar, and a click puts the caret at a heading and centres it (`jump_to`). The list stays open for that note until its close button or the menu item closes it, for the run of the app (`OutlineOpen`).
- A note page's `...` menu shows its word and character count just before Move to Trash, words as Unicode splits them and every character but a line break, and the selection's while there is one (`DocumentEditor::selected_text`). No count shows on the page.

### The Ctrl+K search

`search.rs` holds the overlay that `Shell` draws over any page of the main window. `Ctrl+K` is an app-level binding, so it works wherever the keys are, the editor included. The icon's and the bar's roots stop it as they stop `Navigate`. The handler opens the overlay in `cx.defer`, because the key's dispatch still holds the main window when the action runs.

- Each edit of the field sends `Writer::search` with the next number, 20 hits at most. Only the reply to the newest number is shown, and the UI thread never waits for one. An empty field lists the recent Spaces at once.
- `Enter` opens the selected row. While the newest search is still out, `Enter` waits for its answer and opens that answer's first row, so a pasted query and a quick `Enter` never open an older list's row.
- A Space hit opens the Space through `SpacesPage::open_at` with a `Landing`. A block hit on Pages puts the caret at the first word a query word begins, without regard to case or accents, and centres that line. A block hit on a canvas pans so its box is centred, at the same zoom. A title hit opens the Space as it opens from the list. `OpenLine` uses the same path with `Landing::LineEnd`. A task hit shows the task on the Tasks page.
- `Ctrl+K` again or `Esc` closes the overlay and gives the keys back to what had them.
- `#name` in the query filters by tag, and `#"name"` writes a name with spaces or quotes, a quote doubled inside. While the last token starts with `#`, the rows give way to the tags whose key starts with or holds what follows, and `Tab` or `Enter` completes it. The first `Esc` closes the suggestions. A name no tag has shows "No tag is named …", from `SearchError::UnknownTag`. The field keeps the keys whenever `Enter` opens nothing.

### Your data: Open, Export..., and Export all

Data moves through three places: **Open** brings anything in, each note's **Export...** writes it out in a format its save dialog picks, and Settings → **Your data** backs up, restores, and exports every note.

- **Open** (`open_file.rs`) takes PDFs, images, Markdown and text files (a Markdown file's front matter gives the new note its tags, which with its `#tags` tag it, its other names from `aliases:` and from a `title:` other than the file's name, which stays the title, and its details from every other plain key, a list joined by commas and a nested value left out with a line in the notice; front matter is a `---` pair at the top holding only YAML's shapes, `key:`, `key: value`, `- item`, or an indented line, with no blank line, as `vault::is_front_matter` says, and anything else between two rules stays text), `.canvas` files, `.tsv` flashcard files, and folders, each as a new note, from the new tab page's list (**Browse files...** and **Open a folder...**), the notes bar's `+` (**Open a file...** and **Open a folder...**), a drop on the window, and **Open with**. A `.tsv` dropped on an open note adds its cards there (`open_cards`), and an image goes into the note; a PDF, a Markdown, text, or `.canvas` file, or a folder dropped on a note opens as notes of its own. A folder dropped on the window, or named at launch, asks first in the notice line, "Open the folder Vault? 120 files", with **Cancel** and **Open** (`folder_ask_bar`), after a background count of what it holds; the folder dialog needs no question. No file ever gives a note the AI apps sharing tag, `ai` or the one Settings names, matched ignoring case: `Library::import_page` and `import_vault_step` leave it off (`withheld`), and the notice names it once, "The tag ai was left off; tag notes yourself to share them with AI apps", so a file can't share a note with AI apps. A replay answers the folder dialog with a `pdf` answer step, as it answers the open dialog, and drops a file or folder with a `dropped` step.
- **A folder** (`open_folder.rs`) is read on the background executor: the walk lists `.md`, `.markdown`, `.txt`, `.canvas`, and image files, up to `MAX_FILES` (5,000), 32 folders deep, and `MAX_DIRS` (20,000) folders visited, passing over folders whose name starts with `.`, such as an app's settings folder, and never follows a link or a junction. An embed (`![[x.png]]`, `![alt](path)`) or a canvas's file node names only a file the walk found, beside the file, from the folder's top, or by name alone, so nothing outside the folder is read, and nothing is written into it. Front matter is taken off and its `tags:` kept (`vault::split_front_matter`), and `#tags` outside code become tags too (`hash_tags`), the text keeping them. An image a note shows goes into that note; one no note shows becomes a note space of its own. The files read may hold `MAX_TOTAL_BYTES` (1 GB) in all; past it no more are read. A file Flumen can't read, a link, other kinds of file, and what is past the limits are named once in the notice. Still on the background executor, `VaultBuild::new` titles each note with its file's name, links its `[[links]]` (against the notes Flumen held when the import began, `Library::note_titles`), and builds every note page's document (`page_document`). The window's thread then brings the notes in with `Library::import_vault_step`, eight at a time, for at most `STEP_BUDGET` (8 ms) before each frame, with a count in the notice line; a note space is built there, since its boxes are measured with the window's text system. The first step makes a Flumen folder named after the folder (with a number when the top level has one of that name), and each note goes into a folder inside it for its subfolder, each its own undo step as **Open** makes it, none opened, every step committed. A note whose folder was deleted meanwhile stops the rest, which the notice counts. On a generated vault of 1,950 pages and 50 canvases, a debug build held the window for one 430 to 460 ms block before; now the longest stall is 28 ms, in 19 steps of at most 15 ms.
- **A `.canvas` file** (JSON Canvas 1.0, `canvas_spec`) becomes a note space through the importer the AI tools use: a text node a box of its Markdown, a file node a box linking to that file's note (`[[path]]`) or the image it names, a link node a box with the web link, a group a frame with its label as title (`Tx::set_shape_title`), and an edge a connection between the two, a group's end on its frame. An edge to a node that didn't come in, or from a node to itself, is left out.
- **Export...** is one item in the tab's menu, the notes bar row's menu, and the note's `...` menu (none on a PDF). It opens the system save dialog (`platform::save_file`), whose "Save as type" list holds the note's formats (`spaces::export::note_formats`): Markdown on a note page; PNG, SVG, JSON Canvas, and Markdown on a note space; and Flashcards (TSV) while the note has cards. A note space starts on PNG. For PNG and SVG the dialog shows a **Background** dropdown, Light, Dark, or Transparent, added through `IFileDialogCustomize`; an `IFileDialogEvents` object shows it, its group and the dropdown each, when the kind picked takes one and hides it otherwise. The dialog adds the kind's extension and asks before it replaces a file. A name typed with one of the note's extensions picks that format over the kind picked, so `x.md` is Markdown even with PNG picked. The page is busy from the moment the dialog opens, so a second **Export...** never opens another over it; a cancel clears it. A Study over several notes, a tag's or a session's, has its own **Export TSV...** at its end, all its cards in one file through the same dialog (`start_export_multi_cards_tsv`); a Study over one note has the note's **Export...**. A replay's `export` or `answer` step answers it: the path's extension picks the format, and an optional `background` the picture's.
- **Export all notes...** (`export_all.rs`) writes every note but the Inbox and the Trash into a new folder, `Flumen notes <date>`, inside the one picked, so nothing there is replaced. A note page is a `.md` file with its tags, its other names (`aliases:`), and its details in front matter, a note space a `.canvas` file, each in a subfolder for its Flumen folder; names that clash in a folder get a number. A name Windows keeps for a device, `CON`, `PRN`, `AUX`, `NUL`, or `COM` or `LPT` with a digit or a superscript 1, 2, or 3, matched ignoring case on the part before the first `.`, gets a `_` after it (`sanitize_file_stem`), so `Nul` is written `Nul_.md`. Every file is made new (`create_new`) and checked to be a file after the write, so nothing is replaced and a device never swallows a note; a write that fails is counted as not exported. An image that failed to write is tried again by the next note that shows it, and a kept PDF titled `report.pdf` is written `report.pdf`. Images and kept PDFs go once each into `files` at the top, which a page names relative to itself and a canvas from the top, as Markdown vault readers expect. A note link names its note's file alone when no other file has that name and its path otherwise, as `[[Name|text]]` when its text is another. Ink, drawings, card schedules, tasks, and a note space's other names and details (a `.canvas` file has no place for them) stay in the backup only, and a linked PDF stays where it is. What to write is read on the UI thread; documents not in memory load through the writer, and the files are written on the background executor. **Open a folder...** reads such a folder back with its notes, folders, tags, links, and images.

### Flumen rules

- A new scratch note, made by Scratch or its keys, opens with the caret in it.
- The Spaces page focuses the open Space's editor whenever it is shown again after another page, unless the title field has the focus.
- Every way of closing the capture menu's move picker gives the keys back to the editor. `close_capture_menu` is the one place that does it.
- A press on a toolbar button, in the Dock or on the Ribbon, keeps the keys where they were (`keys::keep_keys_on_click`) and then focuses the editor it acts on, so the editor has the keys even when nothing had them, and typing goes on in the document.
- On the Tasks page a rename ends on `Enter`, on a press outside its field, or on a blur. Only `Enter` and `Escape` give the focus back to the page.
- A single-line field leaves `Up` and `Down` to whatever holds it, which the picker needs.
- While the Settings page shows, it sees each keystroke in the main window before any key binding. With the recorder idle it takes only `Escape`, which closes the page while the page has the keys. While the recorder listens it takes every key, so `Ctrl+1` becomes a hotkey and not a page change.
- While the review overlay is open it has the keys, so no editor binding or typing reaches the document. `Esc`, Close, or a search landing in the Space ends it and gives the keys back to the editor. Leaving the page ends it too, and the page that shows takes the keys.
- `SpacesPage::keys_home` is the one place that says where the keys go back to when the header lets them go: a popover closing, `Enter` or `Esc` in the title, or `Esc` with nothing open. It is the review while one is open, and the open Space's editor otherwise.
- `keys.rs` holds the keys every window shares. `Tab` and `Shift+Tab` walk the tab stops in the order they paint. They bind at the window's root, so a page's own `Tab`, such as the search's, wins, and the editor keeps `Tab`. `keys::tab_stop` makes a control a tab stop with the focus ring, a 2 px accent shadow that shows only while the keys reach it, and GPUI clicks a focused control when `Enter` or `Space` comes up. A text field and the editor are tab stops through their own handles and show the keys with their caret. The rail stays out of the walk, because `Ctrl+1` to `Ctrl+4` reach it, and `Ctrl+,` opens and closes the settings.
- Every shortcut is written once, as Windows has it, in a `platform::KeyBinding`. On a Mac `platform/macos/keys.rs` gives it the Mac's keys: Command for `Ctrl`, and a table of exceptions for text steps, find, and the keys macOS keeps. Then `keyboard.rs` moves a shortcut on a sign, such as `[` or `\`, to the key a Mac gives it on the keyboard in use, from GPUI's copy of Apple's list, and binds everything again when the keyboard changes. Command+`,` stays the settings and Command+`.` stays free on every keyboard. A new sign on `Ctrl` also goes into its `SIGNS`. `key_sheet` writes a binding with the platform's signs, and `platform::keys_in` rewrites the shortcuts inside a sentence, so no text names a key twice. Code that reads keys itself asks `platform::command_held` or `types_text`, or first turns the keystroke into the Windows one with `windows_keys`.
- `popup_frame`, the Tasks list, and the Spaces list set the `Items` key context, where `Up` and `Down` walk as `Tab` and `Shift+Tab` do, except in a text field. A popup opened from the keys takes them on its own container, so `Tab` or `Down` goes on to its first item: the date menu, the Focus page's menus, and the capture menu.
- After a page change the shell gives Tasks or Focus the keys once the page has painted, unless something on it has them. Spaces takes them itself. When a control that has the keys leaves the screen, as a deleted task's buttons or a closed popover's do, its nearest focusable ancestor takes them, else the page: the Tasks or Focus page. The Spaces page's own handlers say where its keys go, and when none does they go to the list or the open Space's editor.
- The search and a picker keep `Tab` and `Shift+Tab`, so neither stays open without the keys. In the search `Tab` completes a tag or moves the pick, and in a picker both move the pick.
- A list scrolls the row the keys reach into view: the Tasks list, the Focus history, and the Spaces list. The Spaces list builds rows only for the range in view, so a walk off the last or first row drawn scrolls on to the next one.
- A Tasks row shows its buttons while the keys are on any of its controls, as it does under the pointer. They are laid out while hidden, so `Tab` reaches them in the same order whether or not they have shown yet. `Delete` on a focused due chip clears the date.
- In the editor, `Shift+F10` or the menu key presses the control of the caret's line, as a click does: a capture's menu, a checklist line's task button or mark, and a code block's language.
- On a canvas with no caret, `Enter` waits at the view's centre for typing to start a box there, or puts the caret at the end of a lone picked text box. `Tab` and `Shift+Tab` pick the boxes in the order their blocks run, and `Shift+Tab` with nothing picked leaves the editor. The arrows move the pick 10 units, 50 with `Shift`, and with nothing picked pan the view 40 px, 200 with `Shift`. `Alt+Left` and `Alt+Right` resize a lone picked box, or a picked Pages image, by 10 units, 50 with `Shift`. A move or a resize by keys goes through the pointer's own release, so it is one undo step and is saved as a drag is. `Ctrl+=`, `Ctrl+-`, and `Ctrl+0` zoom a step in, a step out, and back to 100% around the view's centre. Ink stays pointer-only.
- `scripts/keyboard/inventory.psd1` lists every page's actions with the keys that do them and the few that stay pointer-only, and `scripts/check-keyboard.ps1` walks it.
- Screen readers read GPUI's AccessKit tree, which Windows serves through UI Automation once a client asks for it. A node is a stateful element with a role, so `keys::tab_stop` takes the control's role and the name a screen reader says, and a Tab stop can't be built without one. Its states use GPUI's own setters at the call site: `aria_toggled` for check boxes and switches, `aria_selected` for tabs and rows, `aria_expanded` for buttons that open a popover. GPUI has no setter for a disabled control, so `keys::disabled` sets it on the node GPUI built. The rail is a tab list of the pages, each page's root is a landmark named for it, popovers are dialogs or menus, and the editor and text fields are text inputs whose value is the field's text or the caret's block. Every element that tracks a focus handle has a role too, or a screen reader that lands on it hears only the window: the Spaces list is a list, the review is a dialog whose description is the card's question and, once shown, its answer, and each task row is a group named for its task. GPUI drops a node whose element id repeats one in the same id path, silently in a release build, and the focus that lands on it is reported on the other element. `scripts/check-a11y.ps1` reads the running app's tree with UI Automation at the stops in `scripts/a11y/checks.psd1`.
- The companion's windows open without the keyboard focus. The icon never takes the foreground. The bar takes it through `Effect::Foreground`, and its capture view puts the caret in its field. Its timer view gives the keys to its first button, and `Escape` still closes it. In the capture view, `Tab` goes from the text, or from a card's question and then its answer, to the buttons after it and around, `Shift+Tab` goes the other way, and `Ctrl+Tab` swaps the text and the timer view. While the list of types shows, `Tab` picks from it, and in code it indents. When a focused button gives way to another, as Pause does to Start break, the view takes the keys back.

### The editor

`DocumentEditor` in `crates/flumen/src/editor/` is one GPUI entity that edits one Space, on Pages or on a canvas. See [decision 0002](decisions/0002-own-block-editor-on-gpui.md).

- It reads the document from `Library` every frame and keeps no copy. It holds the selection, the goal x for `Up` and `Down`, the typing marks, the IME composition, the layout cache, the ink cache, and the last placed `Frame`.
- Every key, mouse, and IME handler ends in one method that calls `Library::edit` and then notifies only the editor. A keystroke does not re-render the shell.
- One element, `DocumentElement`, fills the editor's viewport and registers the single input handler every frame.
- The caret does not blink, so the editor adds no timer and no idle wakeup.
- Movement is by grapheme, by UAX-29 word with `Ctrl`, and by visual row for `Up`, `Down`, `Home`, and `End`. Rows are read in flow order, so motion crosses page breaks with no special case.
- Copy writes the selected blocks' text joined by `'\n'`, with no list markers and no images. When the selection holds more than that, a kind, a depth, a mark, or a link, `editor/rich_clip.rs` keeps its `Fragment` and puts a private mark beside the text, as `card_clip.rs` does for cards, and a paste inside Flumen with that mark lands it with `PasteFragment`. Paste is plain text when the clipboard holds any, and images otherwise. One web address pasted links the selection, or goes in as linked text at a caret. See "Images in the editor".
- `Tab` and `Shift+Tab` with a caret send `Edit::Indent` when the selection touches a list line; elsewhere `Tab` types a tab, as before. Each press is one undo step.

**Lists, quotes, and links.** A list line's style is its kind's with `DEPTH_STEP`, 24 units, added to its inset for each level (`Room::block_style`), so it wraps narrower and its caret stops, clicks, and selection follow. `BlockStyle::indent` says how far that is, and the bullet and the checkbox move in by it; a number sits right-aligned against the text as before. Bullets are a disc, a circle, a square, and a circle again. A quote has a 20-unit inset with a 3-unit bar 4 units in, which runs up through the gap to a quote line before it on the same sheet, so lines in a row show one bar. A link's text paints in the theme's `link` colour, underlined from its caret stops, in both themes. The pointer over a link shows a tip with its address and "Ctrl+click to open", and a hand while `Ctrl` is held. `Ctrl+click` opens it through `platform::open_link`, a plain click only places the caret. `Ctrl+Shift+K` or the bar's Link button opens a field under the text (`editor/link.rs`): `Enter` links the selection, changes the address of the link at the caret, or puts the address in as linked text at a bare caret; an empty field takes a link off, and Remove does too. On a note link the field opens empty. `Ctrl+K` stays the app's search.

**Highlight and strikethrough.** `Ctrl+Shift+H` and `Ctrl+Shift+X`, and the text row's Highlight and Strikethrough buttons, toggle the marks as Bold does. Typed, a closing `=` after `==text=` or `~` after `~~text~` is a Markdown shortcut (`Shortcut::Wrap`, a second batch as the line prefixes are): both pairs go and the text between takes the mark, when it neither starts nor ends with white space or the pair's character and holds no code. The text typed next leaves the mark out (`after_closing_pair`), so writing goes on plain. Neither mark reshapes: `Overlay::styled` gives each block's ranges, and the painter fills a highlight behind its glyphs in `theme::highlight()`, one amber at 38% that suits both themes, and strikes through in the text's colour. Exported pictures (SVG and PNG) and card faces don't paint them yet.

**Note links.** `[[` typed outside code opens the note picker under it (`editor/note_pick.rs`). The text after `[[` stays in the block and narrows the list, notes the one used last first, up to eight, without the note itself or the Inbox; the last row is **Create note "Name"**. Up, Down, `Tab`, and `Shift+Tab` move the pick, `Enter` or a click replaces `[[` and the query with a link to the note (`Edit::InsertLink`, one undo step), and `Esc` closes it and leaves the text. The picker closes when the caret leaves the query, or the query holds a bracket. Create makes an empty note page with that title (`create_named_page`) without opening it. `Ctrl+click` on a live note link dispatches `OpenNote`, which opens the note in its tab as the notes bar does; it never reaches `platform::open_link`. On a note in the Trash it shows a small card by the link, "is in the Trash", with Restore, which restores the note and opens it, and Not now. On a note deleted for good it does nothing. The tip names the note and what `Ctrl+click` does. Under a replay the editor also prints `link-open note=`.

**Layout.** Each block is shaped once with GPUI's `shape_text` at zoom 1. `compile_rows` copies each visual row's glyphs, advances, and decorations into a `RowInk`. `editor/painter.rs` paints the glyphs itself at the font size times the zoom. Breaks, glyph positions, and caret stops all come from that one shaping, so a zoom or a resize never changes where a line wraps. `layout::Cache` keys a shaped block by its `Rev` and its wrap width. The theme, the IME underline, and a code block's syntax colours are applied at paint time, so none reshapes. Each glyph keeps the byte it came from, and the painter colours it by the span that holds that byte.

**Cards.** A card is a framed block with a faint fill, 30 units of left inset, 16 units of right padding, and 30-unit rows. A small muted "Q" sits in the left inset on the question's first row, and an "A" on the answer's first row, on the text's baseline. A divider runs along the top of the answer's first row, in the row's leading, because every query maps a row to y as the piece's origin plus the line height times the row, and a gap would change them all. With no `'\n'` there is no divider and no "A". An empty question or answer line also shows a muted "Question" or "Answer". The letters and the names are painted and never stored, so the caret, clicks, selection, copy, and the IME never see them. `card_piece` finds the first row of each part on a piece, and the letter, the name, and the divider all come from it. A card cut by a page break gets a frame on each piece, open at the cut, through the same `panel` geometry a code block's background uses, and each letter goes on the piece that holds its row.

**Syntax colours.** `highlight.rs` maps a language and a text to byte ranges of seven classes: keyword, string, comment, number, type, function, and constant. One table maps tree-sitter capture names to them by dotted prefix. Each language's grammar and query are built once, on the background executor, the first time one of its blocks shows, never at startup, and every window redraws when one is ready. Until then the block paints plain. `editor/code.rs` caches each block's spans by its `Rev` and language. A block whose text changed keeps painting its old spans until new ones are ready, with spans past the text's end ignored, so typing never flashes plain. Two grammars are edited as they load: Go's catch-all identifier pattern and SQL's `@spell` capture are removed, because each hid other captures. Punctuation, operators, and variables keep the code block's normal colour. A block over `highlight::MAX_BYTES`, 12 KiB, paints plain and is never parsed. Highlighting is linear, about 0.55 to 0.7 ms a KiB in a release build, and Python, the slowest measured, crosses 8 ms at about 12.6 KiB, so the cap keeps one block's parse within a frame's share.

**Measuring is lazy.** Shaping the whole seeded 20-page document cold takes about 82 ms, so each frame shapes what the view needs and then spends a budget on the rest. A block is `Measured`, `Stale` (shaped before, text changed since), or `Estimated` (never shaped, row count guessed from its length).

| Budget | Value | Used for |
|---|---|---|
| `MEASURE_BUDGET` | 3 ms a frame | Background shaping of unmeasured blocks in document order |
| `CHASE_BUDGET` | 8 ms a frame | Shaping toward a view the user asked for that is not measured yet, such as a cold `Ctrl+End` |
| `TESSELLATE_BUDGET` | 1 ms a frame | Making new stroke paths, at least one a frame |
| `RASTER_BUDGET` | 1 ms a frame | Rows whose glyphs were never painted at this size, at least one row a frame. A row past it paints as a bar |
| `HIGHLIGHT_BUDGET` | 2 ms a frame | Highlighting code blocks in view whose text or language changed, at least one a frame. A block past it keeps its old colours |
| `UPLOADS_PER_FRAME` | 1 image a frame | The first paint of an image, which uploads it to the GPU. An image past it paints its placeholder |

A budget is checked between items, so one block or one row can overshoot it. A frame that deferred work asks for the next frame.

### Images in the editor

**Layout.** An image block is one row as tall as it shows, with one caret stop at x = 0 and a line box as wide as the image. Its size comes from the stored `PixelSize`, so it is measured on sight with no text-system call. It never becomes the settle frontier, page breaks are exact from the first frame, and `Surface::place` moves it whole to the next sheet like any one-row block. A `Room` carries the width and, on Pages, the sheet's text height, 642 by 971 units from `surface.rs`, so a Pages image keeps its own width inside both and a canvas image fills its box. The layout is cached by `Rev` and width like a shaped block, and is not counted as a shape. Ink drawn over an image anchors `Text` at byte 0 and resolves to the image's top-left, so it follows the image across a sheet break or a box move.

**The decode cache.** `editor/image.rs` keeps one decoded copy per file hash, so two blocks that show one file decode it once. Each frame names the images in view or near it, and `Images::frame` decides what each paints: `Ready` with its copy, `Waiting` as a hairline placeholder at its exact size, or `Failed` as a muted frame when the file is missing or can't be decoded. Nothing moves when the copy arrives. Decode state stays out of the canvas frame-reuse key, so a finished decode repaints without placing anything again.

| Constant | Value | Why |
|---|---|---|
| `DECODE_EDGE`, `DECODE_MAX_EDGE` | A copy's longest side is at most `min(2048, ceil(1284 × the window's scale))`, never past the file's own size | 1,284 is twice the 642-unit column, so a full-width image stays sharp. A 1,284-wide copy uploads in 5 to 6 ms, a 642-wide one in about 0.4 ms |
| `DECODES_IN_FLIGHT` | 2 | Decodes run on the background executor, nearest the view first. A 4,000 by 3,000 JPEG decodes in about 48 ms and a PNG of that size in about 76 ms |
| `UPLOADS_PER_FRAME` | 1 | The first paint of an image is its upload to GPUI's DirectX 11 atlas. The rest wait a frame, and the editor asks for the next one |
| `CACHE_BYTES` | 160 MiB of decoded copies | Past it, the longest-unseen copies out of view leave the atlas through `window.drop_image`. Dropping the `Arc` alone frees nothing in the atlas |

A decode reads the file, takes its first frame, turns it upright by its EXIF orientation, shrinks it with `DynamicImage::thumbnail`, and swaps it to BGRA, all on the background executor. `thumbnail` takes 21 ms for 4,000 by 3,000 down to 1,284 wide, against 72 to 107 ms for the filter resizes. The main thread receives a finished `Arc<RenderImage>`. A copy whose file no block shows any more also leaves the atlas once nothing paints it, and so do the copies a closed editor held, which the next editor to paint frees through the `Orphans` global, since only a window can. The file path comes from the `ImageFiles` global, a function from hash to path.

**Paint order.** `paint_sheet` paints images after panels and before the selection, so a selection tint and the ink land over them. A selection that covers an image tints it whole. An image box on a canvas paints no opaque ground, and its image still paints below 40% zoom, where text paints as bars.

**The pick and its handle.** On Pages a picked image draws an outline just outside it and a corner handle in place of a caret. On a canvas a pick of exactly one image box is the image's pick, with an outline that hugs it. Both layouts draw the same handle, `IMAGE_HANDLE` 12 px square on the bottom-right corner, and take a press within `IMAGE_HANDLE_REACH`, a 16 px square centred on the corner, in screen pixels at any zoom.

- On Pages a press on the handle starts a resize before the press could place the caret. While it is dragged, the width follows the pointer in whole units, the height follows the aspect, and the layout shows the preview without the cache. The width stops at the column and at the sheet's text height, so the stored width is the one shown. The release sends one `ResizeImage`.
- On a canvas an image box is grip over its whole body and has its corner handle, never text, so a press picks or moves it and no caret goes into it. The corner drives `Pointer::Resizing`, and its preview clamps to the range `ResizeBox` keeps, so the drag shows what the release commits. `Column` carries whether a box holds an image, and `part_at`, the ground, the outline, the handle, and the cursor read it.
- The diagonal resize cursor shows over the handle and during the drag.

**Intake.** A paste, a drop from Explorer, and the toolbar's Image button each offer clipboard bytes or files to one path, `take_images` in `editor/intake.rs`. It stores them through `ImageStore::put` on the background executor and then lands every stored image as one `Edit::AddImages`.

- A paste reads the clipboard. Text wins, so cells copied from Excel still paste as text. Otherwise it takes `ClipboardEntry::Image` as PNG or as a BMP from a CF_DIB, which is stored as PNG, and `ExternalPaths` for files copied in Explorer. Finder adds the files' names as text, so on a Mac files win over text (`platform::FILES_COME_WITH_NAMES`), and a TIFF is stored as PNG.
- A drop goes through a div around `DocumentElement` with `on_drop::<ExternalPaths>`, because the element itself can't read the dropped paths. The drop point is `window.mouse_position()`. On Pages it moves the caret there first.
- The toolbar's Image button, whose tooltip is "Image (paste or drag one in)", opens a file picker. It stays awake on a canvas with no caret, since a canvas places an image without one.
- On a canvas the landing is fixed when the add starts, since the view and a pending click can change while files are stored. A paste puts the first image's top-left at a pending click, or else centres it in the view. A drop centres it on the drop point, and the button centres it in the view. Later images of one add stack 24 units below, left edges lined up.
- What isn't stored is named at the editor's foot for 8 seconds, through the status the Inbox's captures use: "Not an image", "Too large to show", or "Couldn't be read", each with its file names. When nothing was stored, nothing lands.

**Copy and cut.** `Ctrl+C` on a Pages pick, or on a canvas pick of exactly one image box, reads the file on the background executor, turns it upright by its EXIF orientation, encodes it as PNG there, and writes only that PNG to the clipboard, or, for a canvas box, the PNG with a mark of Flumen's own, so a paste in Flumen gives the box as it was. GPUI turns any other format into PNG on the main thread when it writes the clipboard, so a photo's original format is not offered. The canvas keeps that pick through `Ctrl+C` and `Ctrl+X`. `Ctrl+X` copies and then removes the image as one undo step. A replay leaves the clipboard alone and only reports the copy.

### Pages are a view over the block flow

A Pages Space shows A4 sheets stacked on a desk. Page breaks are not stored. See [decision 0004](decisions/0004-pages-are-a-view-on-a4.md).

- One page unit is one CSS px at 96 dpi. A sheet is 794 by 1,123 units with a 76-unit margin (20 mm), so the text area is 642 by 971 units. Sheets are 24 units apart. Only `editor/surface.rs` knows these numbers.
- `Surface::place` walks every row of every block once and breaks a block between rows when the next row does not fit. It returns a `Frame` of pieces in page units. A block cut by a break has several pieces, and every query loops over a block's pieces.
- There is no keep-with-next and no widow or orphan control, so "typing pushes one line onto the next page" stays predictable.
- `ViewMap` is the only conversion between page units and window pixels. The frame's query API takes `PagePoint` and returns `PageRect`, and only `ViewMap` makes or unwraps them, so a window point passed to the frame unconverted does not compile.
- On Pages the zoom fits the sheet to the window width in steps of 1/40, never above 1, with at least 16 px of desk on each side.
- `ScrollAnchor` is a block, a visual row, and an offset, so replacing an estimate above the view never moves the text on screen.
- **The settle rule.** The view never shows a break that an unmeasured block can still move. The frame's frontier is the first never-measured block, and the view stops there. Estimated text is never painted, and ink waits for its text the same way.
- A 28 px strip at the editor's foot shows "Page 3 of 32", from the sheet under the view's centre. In the Inbox it also shows the status of the last capture action. On a canvas it shows the zoom.

### The canvas

A Canvas Space places each text box's rows in a column at the box's origin, on a surface with no edges.

- The same editor serves both layouts. Caret, selection, typing, IME, undo, and the ink tools are scoped to one box on a canvas. Motion and `Ctrl+A` stop at the box's edges. A second `Ctrl+A` picks every box and stroke.
- The editor's selection is optional on a canvas. An empty canvas, a pending click, and a pick of objects have no caret.
- The pointer in text mode is one enum, `Pointer` in `editor/pointer.rs`:

| State | Meaning |
|---|---|
| `Idle` | Nothing in progress |
| `Pressed` | The left button is down on empty canvas and has not moved 4 px |
| `Pending` | A click on empty canvas. Typing, a paste, or a composition makes a box there |
| `Editing` | The caret is in a box |
| `Marquee` | A rectangle that picks the boxes and strokes wholly inside it |
| `Selected` | A pick of boxes and strokes, never empty |
| `Moving` | The pick follows the pointer |
| `Resizing` | A box's left or right edge, one of a text box's corners, which sets its least height too, or one of an image box's corners, follows the pointer. The left edge and the top corners move the origin, so the opposite side stays |
| `Panning` | `Space` with no caret, or the middle button, drags the view |

- `Resizing` and `Panning` carry a `Rest`, so a pan or a resize returns to the caret or the pick it interrupted.
- An abandoned click makes no box. A new box's first row is centred on the click.
- The wheel scrolls, `Shift`+wheel scrolls sideways, a touchpad pans by exact pixels, and `Ctrl`+wheel or a pinch zooms around the pointer.
- Zoom steps are `2^(k/8)` for `k` from -26 to 16, from about 10.5% to 400%. Glyphs always rasterize at the step nearest the zoom, which bounds the sizes the glyph atlas holds.
- The viewport saves through `Library::set_view` 500 ms after panning or zooming stops, and when the Space closes, the window closes, or the app quits. It is not an undo step and does not move the Space's `updated_at`.
- A frame is reused while the document's revision, the count of shaped layouts, and any move or resize in progress are unchanged. A pan or zoom frame then only maps the view and culls.
- A canvas has no frontier. Every block of every box in view is shaped before the frame paints. A box out of view is placed at its estimated height until the background pass measures it.
- Below 40% zoom, text paints as bars, one per row. A card keeps its frame and divider and shows no letter or placeholder. A code block shows no label and no colours.
- A capture moved to a canvas lands in a new box 48 units right of the rightmost box or canvas stroke, level with the topmost. Nothing already there moves.
- An image on a canvas is a text box that holds one image block, so a marquee, the lasso, a second `Ctrl+A`, a move, a delete, and undo treat it as any box. The box's width is the image's, and its height follows from the image's aspect. A press anywhere on it is its grip, and its four corners are its handles. A corner drag keeps the aspect, within 16 to 1,600 units. See "Images in the editor".
- A press anywhere on a box that isn't being written in picks it up, so a drag moves it; released without moving, it is a click, which leaves it picked. A double-click writes in it, with the caret where it landed, `Enter` at the end of its text, and `Esc` from the caret picks the box with its group again. A click in the box with the caret places the caret, and there a drag selects text, except in an empty card or code block, which it moves. A click on a checkbox ticks it without writing (`Moving`'s `Click`, which `release_click` takes), a flashcard's face takes a click as it always has, and on a PDF a click writes in a box, as before. `Ctrl`+click opens a link. A screen reader reads a box picked alone by its text, through the editor node's value. A box picked alone shows square handles on its outline, as a picked shape does: a text box's left and right edges resize it from either side, its corners (`Handle::Size`) set its width and its least height, and those handles take a press before its connection handles, which sit just past them at any zoom. A box on a PDF keeps no least height, so its corners take its edges. A box narrower than a drag's 80 units, as a short fitting one is, may stay that narrow; it widens to a new panel's 320 when it becomes a card or a code block. The box under the pointer shows only its outline.
- A box's least height (`TextBox::min_height`, migration 40) is the least height of its text's rectangle, as its stored x, y, and width are its text's; the frame pads it as it pads the text, and its text can still make it taller (`place_canvas` takes the taller, for a box that holds text; a flashcard, code, or an image alone keeps its own height). A corner drag no taller than the text keeps none. `Alt+Down` and `Alt+Up` grow and shrink it by 10. The tools' `height` on a box counts its frame, as a read gives a box's height back, so a read sent back changes nothing; `null` keeps none. An imported canvas file's text node keeps its height so, and the export writes the stored one, frame and all, never below its guess.
- **Zoom to it** (`Shift+2`), **Write** (`Enter`), and **Delete** act on a pick: buttons in the settings row in both toolbar styles (`pick_actions`, a `Section` shown in the row itself), rows of the right-click menu, and palette entries, which the canvas takes only while there is a pick. **Fit** takes `Shift+1`. Both keys bind with the characters Windows may report for them, in the `SpaceKeys` context, which a pending click leaves out so `!` and `@` still start a box there.
- A line pulled from a box's or a shape's handle and let go on empty canvas, 24 px or more from where it starts, opens a small menu there (`editor/joined.rs`): **Box**, **Flashcard**, and **Note card**. Choosing one is `Edit::AddJoinedBox`, one undo step that makes the box at the drop, the side facing back the way the line came, and joins it, with the caret in it; `Many` can't, since the new box's id is made inside the step. `Esc` or a press elsewhere makes nothing. While `Ctrl+L` aims, `N` makes a joined box 80 units to the right of the box it aims from, even with no other box to aim at.

### Ink

`Ctrl+D` or the toolbar's Draw button toggles draw mode, which brings the draw row: the pens, the erasers, the lasso, the shapes and lines, and Done. Done, `Ctrl+D`, and `Esc` with nothing to cancel leave it. The keyboard still edits text in draw mode.

- The pointer in draw mode on Pages is one enum, `Gesture`: idle with a tool, drawing, erasing, looping, holding a selection, or moving one. Each gesture belongs to one tool. On a canvas a lasso hands its pick to `Pointer::Selected`, so one move, delete, and undo path serves both modes.
- **Pen.** Points are collected in page units. On lift the stroke is simplified with Ramer-Douglas-Peucker at 0.4 units, anchored, and added with `Edit::AddStroke`.
- **Anchoring on lift, Pages.** If the stroke's bounds meet the text of any row on its sheet, the anchor is `Text` at the character nearest the centre of the bounds. Otherwise it is `Margin` at the first character of the nearest row. A row's line box runs from the text's left edge to its last caret stop, so blank space right of a short row counts as margin.
- **Anchoring on lift, canvas.** If the bounds meet a row of a box, the anchor is `Text` in the topmost such box. Otherwise it is `Canvas` at the stroke's first point.
- **Eraser.** It removes the parts of a stroke's centre line within its radius of the pointer's path, and the pieces replace the stroke through `Edit::CutStrokes`. The radius is 3, 6, or 12 units. The stroke eraser removes every stroke it touches, whole.
- **Lasso.** It picks strokes with at least half their points inside the loop, by the even-odd rule. On a canvas it also picks each box with at least half its area inside.
- A stroke on Pages belongs to the sheet where it started and is clipped to it. A stroke on a canvas is not clipped.
- **Painting.** Each stroke's path is tessellated once at zoom 1 and cached. Each frame culls by cached bounds and maps the visible vertices through `ViewMap`. Consecutive strokes of one colour are joined into one path. Ink paints over text and under the caret, in `seq` order.
- **On a canvas,** ink on a box's text paints with its box, and ink, shapes, and lines on the bare canvas paint between the boxes by `seq`. A press goes to the topmost item under it, except a picked box's handles, which paint over everything. Each frame counts the vertices of the visible strokes. Over `VERTEX_BUDGET`, 60,000, it paints coarse paths, simplified per zoom step, and the smallest strokes paint as dots.
- Hit tests for the erasers and the lasso always use full paths and ignore the budgets.

### The editor toolbar

`editor/toolbar.rs` lays out the editor's tools on note pages, note spaces, and PDFs, so every block kind, mark, and drawing tool can be clicked. Each button's tooltip names it and its keyboard way, such as "Heading (type # , ## or ### )" or "Bold (Ctrl+B)", so the bar teaches the shortcuts. Settings → General → Toolbar picks one of two styles, kept in `appearance.json` beside the appearance by `theme::set_toolbar_style`; both writers merge their key into the file, `--toolbar dock|ribbon` sets the style for one launch, and the palette's one **Toolbar: Dock** or **Toolbar: Ribbon** entry switches it.

- Three tables, `MAIN`, `TEXT`, and `DRAW`, list every button of the rows in order: its id, drawn icon, tooltip, and `Does`. Both styles, the tooltips, the probes, and `--report-toolbar` read them, and `State::lit` and `State::inert` decide what lights a button and why it is greyed in both. Draw mode shows the draw row, the text tool the text row, and otherwise the main row shows.
- The icons are paths in one stroke weight with round ends, `editor/icons.rs`, written as SVG path text in a 24-unit box and read by `icons::trace`. The undo and zoom buttons and the settings rows draw from the same set.
- **Dock**, the default: `toolbar::dock` floats one bar at the bottom centre of the pane that holds the keys, mounted by `tabs.rs`. A lit tool has a small accent dot under it; a tool's row starts with its name and ends with Done. Each pane's page bar has undo and redo at its left end (`toolbar::history_at`) and, left of the note's own corner, the zoom (`toolbar::cluster_at`), with a PDF's page number, "27 / 300", before it (`toolbar::page_button`); on a PDF, `PdfView::foot` puts **Save to file** after undo and redo. A pane too narrow for one row has them all in one floating pill at its top right (`toolbar::cluster`), with **Save to file** left of the pill, or under it when that doesn't fit either. In a keyed pane too narrow for both side by side, the corner rises above the Dock (`cluster_lifts`).
- The Dock's height counts as no room at the pane's foot (`DocumentEditor::foot_room`): find opens above it, the `[[` picker, the link field and tip, the capture menu, and the restore card open over their line, the foot's status line stops short of it, a note page scrolls its last line above it and keeps the caret clear, and Fit leaves it free. The outline sits 12 points from the right and above the corner.
- **Ribbon**: one per window, under the title bar across the content area (`Workspace::ribbon` in `tabs.rs`), acting on the keyed pane. Its first line names the modes, underlining the lit one, with the keyed pane's undo, redo, a PDF's page number, and zoom at its end (`ribbon_modes`); as the line narrows `RibbonFit` drops words and then the zoom, never the page number. A tool's row is its second line (`ribbon_tools`), and the settings its third (`DocumentEditor::settings_line`). As the second and third lines come and go, `keep_still` moves a page's scroll, a canvas's view, and a PDF's scroll by the same height, so the note stays still; a canvas keeps the view it had under the first line, and a replay's view point counts from there. The page label and the pane's icon stay painted in the corner (`paint_strip`).
- The page number of a PDF is the page that fills most of the view, the first at the very top and the last at the very end (`page_in_view`), except that after going to a page or a match it is that page until the pages move (`PdfView::went`). A press on it, or `Alt+G`, opens a field in its place; `Ctrl+G` groups the marks picked on a page. It slides away with the page bar, which stays while the field is open or the pages' scrollbar is dragged. While the bar is away and the pages move, the number shows as a label in its place (`toolbar::page_label`), which goes about 1.5 seconds after the last movement, or at once when the bar comes back (`motion::MovingLabel`); a pane too narrow for the bar's row keeps its floating pill, so it has no label. In a long PDF a render, a text or an annotation read still waiting for the PDFium thread is skipped once its page is out of view.
- The pane History shows gets no Dock and no corner; while it has the keys the Ribbon shows its first line only, greyed, with "An earlier version takes no edits".
- A note space's title and tags fold into one small pill in its corner, the title and a `#n` count of its tags, until it is pressed; open, a chevron beside the title folds them again. Each pane starts folded.
- The main row holds the hand on a note space, Select, text, card, draw, and image; the shapes and lines are in the draw row. On a note space with nothing to type into, `R`, `D`, `O`, `A`, and `L` open the draw row with that tool.
- A drawn shape or line goes back to Select with it picked, ending draw mode on a note space, unless the draw row's lock, "Keep the tool after drawing" (`Q`), is on. Pages and PDF pages keep the tool.
- A shape under or near the pointer shows four connection handles past the middle of its sides, turned with it, as a box shows its own; a picked shape shows its frame's handles instead. Dragging one draws an arrow to the box or shape it is dropped on, a line whose ends sit on the two (`shape_link.rs`). Box to box stays a connection.
- Cloze is not on the toolbar. While the caret is in a flashcard, a `Control::Cloze` button sits at the card's top right: "Select words to hide" until words in it are selected, then "Hide as cloze", which makes them the card's next cloze. `Ctrl+Shift+C` does the same.
- The settings (`editor/panel.rs`) are a list of `Section`s, each a setting's name, its value as a small button shows it, and its choices, which both styles lay out: the Dock as a row of buttons above the Dock, or above what is picked or the box typed in on a note space, each opening its choices in a popover (`settings_dock`), the Ribbon on its third line with each colour folded into a swatch. A setting's button has the probe `chip-*`, which on the Ribbon is the setting's name. They hold only what styles the pick or the tool: colours, fill, width, line style, hand-drawn look, corners on a rectangle or diamond, path, arrowheads, opacity, a box's text colour, size, and alignment, its background and border, and align and spread for two things or more. It shows no position or size fields; stacking, grouping, duplicating, and deleting are in the right-click menu and on their keys.
- A picked box has no bar of its own either: the settings are its one toolbar, and it shows from the first key typed into a box, while the caret is in it, so a size or colour can be set without leaving the box, and with the text tool on and no caret it sets the look the next box typed starts with (`Library::style_new_box`, joined to the step that starts the box), and `Del` and the right-click menu delete it. An image's "Alt text..." in its right-click menu opens the alt text's field over the image. A Pages image keeps its bar for alt text.
- A picked line has no bar of its own; the settings hold its colour and arrowheads. Its label's field opens on the line itself, from a double click, `Enter`, or "Add label" in the right-click menu. On a labelled line the bend handle sits just above the label.
- A press on a line drags it, as on a shape: free ends move with it, and an end on a box stays. A line takes a press 8 px either side.
- A pick with anything drawn in it turns from the handle above its frame. Shapes, lines, and ink turn about the pick's centre; a text box or an image travels round it by its centre and stays upright, as text and images have no angle. A text box or an image alone has no turn handle, and a lone line turns by its ends.
- `Does` says what a press does and what lights the button. A block button lights when every block the selection touches has its kind, a checklist done or not and code in any language. A mark button lights when its shortcut would remove the mark: with a caret, when the typing marks hold it, and with a selection, when `Document::marked` says the selection has a markable byte and every one has it. A selection of empty lines lights none. A draw button lights for the tool, the width the width buttons show, and the pen's colour.
- The text row holds Quote ("type > ") beside the block buttons, and Highlight ("Ctrl+Shift+H, or type ==text=="), Strikethrough ("Ctrl+Shift+X, or type ~~text~~"), and Link ("Ctrl+Shift+K") beside the marks. Link lights when the caret or the selection's start is on a link, and is inert without a caret or in code.
- A block button applies `Edit::SetKind` over the selected lines: its kind, or a paragraph when it is lit. Code keeps the language of the first code block among the lines, and is `Plain` otherwise. `SetKind` to a checklist leaves a line that is already one as it is, so a done line stays done and its task stays closed. Each press is one undo step.
- Without a caret, as on a canvas with nothing in a box or with a pick, the block and mark buttons are muted and inert, and their tooltip adds "Click in a text box first". With the caret or the whole selection in code, the mark buttons are muted and inert, and their tooltip adds "Code has no formatting". `Ctrl+B`, `Ctrl+I`, and ``Ctrl+` `` do nothing at a caret in code either. Draw always works.
- In a window narrower than about 680 px the row would overflow the editor, so the buttons shrink from 28 px toward 22 px and every button stays in view at the 640 px minimum window. The bar keeps its height, and Done keeps its width.
- A block or mark press during an IME composition does nothing. GPUI on Windows can't end the platform's composition, so landing the press would end the editor's and the IME's next update would add the composed text a second time.

### Line controls and the capture menu

`editor/line_control.rs` draws small controls in the margin past a line's text column. They are painted by the editor's own element, 20 px square, 8 px past the column, centred on the line's last row. A code block's language label is the one control inside the text column, at the top right of the block's background, sized to its name.

| Control | Shown | Does |
|---|---|---|
| `Track` | On a checklist line under the pointer or the caret | Promotes the line to a task. `Ctrl+Shift+T` does the same for the caret's line |
| `Mark(task)` | On a tracked line, always | Goes to the task on the Tasks page. `Ctrl+Shift+T` there stops tracking, which deletes the task |
| `Capture` | In the Inbox only, on a capture under the pointer or the caret | Opens the capture menu |
| `Lang` | On the first piece of each code block in view, above bar zoom | Opens the picker of languages. Typing narrows it by name or key, and a pick is `SetKind(Code(lang))` through the editor's edit path. On Pages a pick moves the caret to the block's start when it was elsewhere, so the view doesn't jump to the old caret |

- `line_controls` is the one place that tells the Inbox from another Space. In the Inbox a checklist line's own control sits one slot further right.
- Draw mode shows no buttons. The marks stay and have no hitbox.
- The capture menu, in `editor/capture.rs`, is Focus 1.0's and shows only in an open Inbox, which nothing opens now. It shows the capture's time and three actions: move it to a Space, make it a task, or delete it. While the menu or its picker is open, the button is pinned to the block that was clicked and the capture's rows are tinted.
- The capture menu and the language picker are children of the editor's root but not of the div that holds its key context and actions. GPUI dispatches deferred content from where it was declared, so inside that div an editor binding the picker's field doesn't bind, such as `Ctrl+Z` or `Ctrl+Backspace`, would act on the document behind the menu. A new popup the editor draws goes beside them, in the layer over the document area, because each places itself from that area's corner.
- Move calls `move_capture` through the load queue. Make a task and Delete call their verbs directly. Each looks the capture up again by its block id.
- A moved capture keeps its kinds, text, marks, done flags, and times. On Pages it goes after the last block. When the document ends in an empty paragraph and the capture starts with a paragraph, the first block fills that paragraph and keeps its id. Every other block gets a new id.
- `Tx::append_blocks` must never fill the empty paragraph with another kind. A checklist line that took the paragraph's id would rejoin a task that once tracked that block.
- After an action the foot strip says what happened for 8 seconds, with a link to the Space or the task.

### The ticker

`Ticker` in `ticker.rs` is one entity the shell holds, in the main window. While the timer runs it sets one timer for 10 ms after the shown second next turns, and none otherwise. Every change of the library sets it again. The main window is never destroyed while the companion is on, so the ticker keeps running while the window is hidden.

- A tick that ends nothing notifies the ticker's observers, which are the Focus page, the companion icon, and the bar, and sets the window title. A tick that ends an interval notifies the library, so every page and the companion show the end.
- `Face::of` turns the timer into what a view shows, `ticker::ring` into how much of the icon's ring is drawn, and `focus_page::timer_controls` into the buttons for a face. The Focus page, the icon, and the bar all draw the timer through them.
- The window title is the time and "Flumen", such as `24:13 · Flumen`. Paused adds "Paused", and `Waiting` shows "Break time" or "Back to focus".
- When a verb returns `Chime::Ring`, the ticker plays the chime if the sound is on and shows a toast if notifications are on.

### The floating companion

The companion is an always-on-top icon, a bar for quick capture and the timer, a tray icon, and a global hotkey. Its code is in `crates/flumen/src/float/`. `Float` in `float/mod.rs` is its controller, one entity that `Shell` builds once, in the main window.

`Float` owns the icon window and the bar's window while they are open, the tray icon, the hotkey's registration and its status, the main window's handle, and the window the bar gives the foreground back to. It reads the `Companion` record from the `Library` and keeps only the last record it saw, to notice a change.

**One channel.** Every input becomes one `FloatEvent` on one `async-channel` channel. Each source only sends, apart from the bar's own ways of closing, which "The bar" describes. The tray, menu, and hotkey handlers run inside Windows' window procedures, and the second-launch waiter runs on its own thread. None of them touches the GPUI `App`.

| Source | Event |
|---|---|
| The global hotkey, and Preview in Settings | `Hotkey` |
| A left click on the tray icon, and a row of its menu | `TrayClick`, `TrayMenu(Toggle)`, `TrayMenu(Capture)`, `TrayMenu(Open)`, `TrayMenu(Quit)` |
| A second launch on the same data folder | `SecondLaunch` |
| A press on the disc that moves past the drag threshold | `DragStarted` |
| The end of the user's move loop on the icon | `DragEnded(hwnd)` |
| A press on the icon that came up without moving | `IconClicked` |
| The icon's view, when what it shows needs another width | `IconWidth(u16)`, in logical pixels |
| A `WM_CLOSE` to the icon from outside the app | `IconCloseAsked` |
| The main window's Close, with the companion on | `MainCloseAsked` |
| A Windows session end the main window refused, or a Mac's quit from outside the app told to wait, while saves fail or a field holds text | `SessionEndRefused` |
| The bar's `Escape`, an `Enter` that saved, its loss of the foreground, and the end of its confirmation | `Dismiss(Escape)`, `Dismiss(Saved)`, `Dismiss(Away)`, `Dismiss(Done)` |
| The bar's "Open Flumen" | `OpenMain` |
| GPUI's display observer | `DisplaysChanged` |
| A change of the `Companion` record, and the main window's first frame | `CompanionChanged` |
| A replay's `os` step | The event the step stands for |

`Dismiss` also has `Toggle`, `OpenMain`, and `Off`, which the controller passes when it closes the bar itself: on a click on the icon, on leaving for the main window, and when the companion turns off.

**The receiver task.** One task, spawned by `Float::new`, takes each message in order. For an event it calls `Float::handle` inside an `update`. `handle` changes GPUI state and returns `Effects`, the changes to make to Windows' windows. With that update over and no `App` borrowed, the task calls `platform::apply(effects)`. A second update then records what Windows reports, for `--report-float`. The task is the app's only caller of `platform::apply`.

**The borrow rule.** A Windows call that sends a message to a GPUI window runs only inside `platform::apply`, and only while no GPUI `App` is borrowed. `SetWindowPos`, `ShowWindow`, `SetForegroundWindow`, and a restyle with `SWP_FRAMECHANGED` all send messages, and GPUI's window procedure borrows the `App` to handle them. Under a borrow, a move across monitors panics, and a move on one monitor drops GPUI's bounds update without any error, so GPUI's idea of the window goes stale. `cx.defer` does not release the borrow. `apply` takes no `cx` for this reason, and `Effects` is `#[must_use]`. A call that only reads, or only posts a message, is safe anywhere. `start_drag` and `request_close` post, and `watch_drag_end` installs a window subclass and sends nothing.

| Effect | What `apply` does |
|---|---|
| `Seat { hwnd, rect, kind }` | Runs right after GPUI opens a companion window. Replaces GPUI's caption style with `WS_POPUP`, which removes the 1 px line at the top edge and the shadow, adds `WS_EX_NOACTIVATE` to the icon, and sets the exact position and physical size |
| `Move { hwnd, rect }` | Sets the position and the physical size, onto a monitor of another scale too |
| `Show`, `Hide` | Shows the window without taking the foreground, or hides it |
| `BringBack` | Shows the main window when hidden, restores it when minimized, and centres it on the primary monitor's work area when no monitor holds it, all without taking the foreground |
| `Foreground` | `SetForegroundWindow`, never GPUI's `activate_window`, which sends a synthetic Alt press to the app the user is in |

An effect on a window that is gone does nothing. To move a window onto a monitor of another scale, `apply` first moves it without a size, so Windows rescales it at the crossing, and then sets the exact size. One call with the size leaves the window too large by the ratio of the two scales (measured). After `Seat`, nothing calls GPUI's `Window::resize` on a companion window, because GPUI keeps the frame size it measured before the restyle.

**Opening a companion window.** `open_companion_window` opens a `WindowKind::PopUp` window with a transparent background, no title bar, no keyboard focus, explicit bounds, and the `display_id` of the target monitor. Without explicit bounds GPUI copies the active window's, and bounds whose centre is off the display become a large centred window. It then pushes the window's `Seat`. GPUI makes a pop-up window topmost and a tool window, so the companion stays on top and out of the taskbar.

**The reconcile.** `Float::reconcile` makes what exists match the record and the launch, and running it again changes nothing. The companion is on when the record says `enabled` and the launch did not pass `--no-companion`.

- With the companion on, the tray icon is made when it is missing, and its toggle row follows `icon_shown`. The record's hotkey is registered, or its refusal is recorded. The icon window is opened when it is missing, then shown or hidden by `icon_shown`.
- With the companion off, the bar closes and keeps its text, the icon window closes, the hotkey is let go, the tray icon goes, and a hidden main window comes back. After a `--tray` start, while the main window has not been shown yet, a minimal tray icon stays instead and the window stays hidden (see the table below).

`CompanionChanged` runs it. The main window's first frame sends the first one, so the companion never delays launch; after a `--tray` start the first one is sent at once, because a hidden window draws no frame. After that, an observer of the `Library` sends one whenever the record differs from the one `Float` last saw. Settings and the tray's toggle are what change the record.

`main` decides once, in `float::Launch`, what the run may do:

| Field | Set by | Effect |
|---|---|---|
| `companion` | False under `--no-companion` | The run acts as if the record had the companion off, and writes nothing |
| `take_foreground` | False under `--no-activate` | No window takes the foreground, and the bar records no window to give it back to |
| `system_wide` | False under `--replay`, `--exit-after-first-frame` | The tray icon and the hotkey are recorded and never registered with Windows, so a check never takes the hotkey from the user's own Flumen |
| `start_in_tray` | True under `--tray` | The main window starts hidden. With the companion off, a minimal tray icon, with only "Open Flumen" and "Quit Flumen", stays until the main window is first shown, so the app can still be reached or quit |

`Launch::taken` holds the hotkeys `--hotkey-taken` names, which the pretended registration refuses as taken.

**Ignored events.** `Float::ignores` says why an event would do nothing now. With the companion off, every event does nothing except `CompanionChanged`, `SecondLaunch`, `OpenMain`, `MainCloseAsked`, `IconCloseAsked`, and `SessionEndRefused`, and, while a minimal tray icon exists, a left click on it and its two rows. `Dismiss` does nothing while the bar is closed, `Dismiss(Done)` while the confirmation is not showing, and `Dismiss(Away)` while the disc is pressed, because the disc's click then decides. `IconWidth`, `DragStarted`, and `DisplaysChanged` do nothing while the icon is not open. `handle` asks first and prints a `float-ignored` line for an ignored event. A replay's `os` step asks before it sends.

### The main window and the second launch

With the companion on, closing the main window hides it, and `Shell` with everything it owns lives for the whole process. See [decision 0009](decisions/0009-main-window-hides-to-the-tray.md).

| State | Entered by | Left by |
|---|---|---|
| Shown | The launch, and `Effect::BringBack` from Hidden. A minimized window counts as shown | Close with the companion on, while the tray icon exists or the icon shows, gives Hidden. Any other Close gives Gone. The tray's "Quit Flumen" ends the app |
| Hidden | Close with the companion on, while the tray icon exists or the icon shows, and a `--tray` start | A second launch, the tray's "Open Flumen", and the bar's "Open Flumen" give Shown. The tray's "Quit Flumen" ends the app |
| Gone | Close with the companion off, or with no tray icon and no icon showing | Nothing. `on_window_closed` quits once no `Shell` window remains |

- `Float::main_may_close` is the one place that decides whether Close hides or closes. `on_window_should_close` saves the canvas view, then asks it. To hide, it sends `MainCloseAsked` and returns false, and the controller applies `Effect::Hide`. To close, it returns true, GPUI destroys the window, and the app quits. `main_closes` is the pure rule behind it. The window closes when the companion is off, and also when the tray icon failed to appear and the icon is hidden, because nothing on screen could then bring a hidden window back.
- A `WM_CLOSE` from outside the app goes through the same handler, so with the companion on it hides the window. The same message to the icon quits the app (see "The companion icon").
- A second launch, the tray's "Open Flumen", and the bar's "Open Flumen" each close an open bar, apply `BringBack`, and give the main window the foreground when the run may take it.
- Turning the companion off brings a hidden main window back, so the window is never hidden with no way to reach it.
- Nothing may assume the main window is visible. `cx.windows()` holds it while it is hidden, and GPUI draws no frames for it then.

**One Flumen per data folder.** Before the store opens, `platform::claim_instance` creates a named auto-reset event, `Local\Flumen.` and a 64-bit FNV-1a hash of the data folder's full path, spelled one way and in lower case.

- The process that creates the event is the first. A thread in it, `flumen-instance`, waits on the event and sends `SecondLaunch` each time it is set. A wake that comes before the thread waits stays set in the event, so it is not lost.
- A process that finds the event already there is a second launch. It lets any process take the foreground with `AllowSetForegroundWindow`, sets the event, prints `flumen: second-launch woke=<true|false>`, and exits with code 0. It opens no file, window, tray icon, or hotkey.
- A second launch with `--replay` or `--exit-after-first-frame` prints why and exits with code 2 instead, so a check never passes by waking another Flumen.
- Two data folders are two instances. When Windows refuses the event, each launch runs on its own.

**On a Mac** the same rules hold with these differences, all in `platform/macos/`:

- Calendars and the companion aren't there yet. `platform::HAS_CALENDARS` and `HAS_COMPANION` say so: their settings, commands, and shortcuts don't show, and the calendar service doesn't start. Their records stay as the data folder brings them, so a folder or a backup from Windows takes them back there. `flumen-calendar` is ready for them: it goes online, keeps a Google sign-in, and syncs.
- A start with no Google sign-in keeps Google's calendars and the links between tasks and events (`service::KEEPS_GOOGLE_SIGNED_OUT`), where Windows removes them. On a Mac every new build starts that way, because the Keychain gives a sign-in only to the build that saved it, and so does a backup from a PC before its first sign-in. Their events stay hidden and nothing syncs until the person signs in again; Settings says so. Only **Sign out** removes them.
- The Google sign-in is an item in the person's keychain, named after the data folder (`flumen-calendar`'s `credential.rs`). macOS would ask another build for the keychain's password, so Flumen never lets it ask: a build that can't read the item counts as signed out. The next sign-in replaces another build's item, and **Sign out** removes it. Saving needs the keychain unlocked, and says so. If it locks while Flumen runs, syncing goes on with the sign-in already read.
- Close always hides the main window (`platform::STAYS_IN_DOCK`), since a click on Flumen in the Dock brings it back: GPUI's `on_reopen` calls `shell::reopen`, which sends `OpenMain`. A `--tray` start waits in the Dock the same way, with nothing in the menu bar. A window in full screen leaves that first and hides then, so no empty screen stays behind (`window.rs`).
- The first instance holds a lock on `.<folder name>.lock`, beside the data folder. A second launch writes to that file and exits, and the first hears the write through a `kqueue`, from the moment it has the lock (`instance.rs`).
- Quit in the Dock's menu, a log out, and a shutdown ask the app's delegate. `guard_session_end` gives GPUI's delegate `applicationShouldTerminate:`, which makes the quit wait while saves fail or a field holds text and sends `SessionEndRefused`, as the main window does on Windows. `session_end_answered` then lets the quit go on, or calls it off as the question shows (`quit.rs`).
- The menu bar (`menu.rs`) is GPUI's own menus, made from the app's actions and named with the app's words, so an item dims when nothing takes its action. The system's items, such as Hide or Minimize, take the place of a line in them afterwards. The bar is made again when the language changes. It stays while the window is closed or in the Dock, and an action of the whole app brings the window back first (`Shell::come_into_sight`). Quit asks first while saves fail, as `quit_ask` does. The editor's Cut, Copy, Paste, and Select All reach a text field too (`TextField::answers_menu_bar`), so one item serves both.
- Command+W with no tab left closes the window.
- From macOS 15 on, Control+Return is the system's own key for a menu of what has the keys, and a view hears of it apart from other keys. `hear_context_menu_key` hands it to GPUI's view as a plain key, so it does what `Shift+F10` does on Windows.
- A dialog to open or save files (`dialogs.rs`) is a sheet on the main window, or stands alone while the window is closed, and starts in the folder last used in one. The save dialog has the note's formats and the background of a picture in two lists of its own. While a dialog is open the app's menu items are dim, except Quit, and a quit that asks a question closes the dialog first.
- A copied picture is on the clipboard as PNG, which the system also gives as TIFF. A pasted picture that comes only as TIFF is made PNG (`clipboard.rs`). Finder puts the names of copied files beside them as text, and there the files win.
- An exported picture shows Helvetica Neue, since the renderer can't use the one file San Francisco comes in. In a row of several runs, each run is placed and spaced as on screen (`run_on_screen` in `editor/canvas_export.rs`), so the boxes behind inline code still fit.
- Files are saved for a power cut: a Mac's plain sync leaves the bytes in the disk's own memory, so `export::sync_file` and the database ask for the full one. A USB stick or a network folder has neither hard links nor a rename that refuses to replace, so there a backup first claims its name with an empty file (`backup.rs`). A saved PDF keeps the tags, the rights and the date of the file it replaces (`take_over_details`).
- Finder's **Open With** and a drop on Flumen's icon give the files in a call, not on the command line, and to the Flumen that runs already. `hear_files` (`open.rs`) takes GPUI's `on_open_urls` before the app runs, since the files of a start come before its first window, and `open_file::open_given` opens them as a drop on the window does and brings the window forward.
- Notifications (`notices.rs`) go through `UNUserNotificationCenter`, which only an app has, so a Flumen run outside `Flumen.app` shows none. `register_toasts` has macOS ask the person, once and for good, as the first task reminder, the movement reminder, a timer's notification or the test is turned on, never at the start. While macOS doesn't allow them, `platform::notices_off` puts a note with a button to System Settings into the task's reminder, Settings and the timer's settings. `hear_notices` reads the permission again when Flumen comes to the front, and brings the window forward after a click.
- macOS holds the reminders to come, as Windows does, and shows them once Flumen has quit, without a sound. While Flumen runs, with its window closed too, it shows them itself, 2 s before macOS would, with the chime or the voice. Each has one id, made of the data folder and the task, so the later one replaces the earlier and a run on a test folder leaves other reminders alone. Closing the window hands nothing over, as Flumen runs on. Quit does (`Shell::before_quit`), and waits for macOS to take them (`finish_schedule`). macOS drops the reminders it holds when another build takes the app's place, until that is opened. The end of an interval and the movement reminder need Flumen to run.
- The clocks of the standard library and of GPUI's timers stand still while a Mac sleeps. The reminders wait on the wall clock (`time::wall_timer`), so one that passed comes as the Mac wakes, and the movement reminder counts the time asleep (`time::Instant`).
- The chime plays with `NSSound`, and the system's `say` speaks a reminder in the person's voice (`sound.rs`).
- PDFium is in `Contents/Frameworks` of the app (`pdf/engine.rs`), where a Mac app keeps its libraries, and beside the program in a build without the app around it.
- **Open a folder...** passes over files whose name starts with a dot, which a Mac hides. On both systems it passes over the `._` files a Mac puts on a USB stick beside others.

### The companion icon

`float/icon.rs` draws a disc 40 logical pixels across (`icon::DISC`, and `place::SIDE` for its place) with the logo's f alone on it. While a session runs it grows into a pill with the time, and a label shows beside it on hover. The window is as wide as what shows: the view sends `IconWidth`, and `icon_rect` widens the window away from the screen edge the disc rests on. Its region is that shape, so the window's corners take no click. Idle and not hovered, the icon sits at reduced opacity.

- The icon window opens hidden. Its `Seat` gives it `WS_EX_NOACTIVATE`, so a click on it leaves the foreground with the user's app. Then `Show` or `Hide` follows `icon_shown`, so an icon the setting hides never flashes for a frame.
- Only the controller closes the icon and the bar. The bar's window refuses `WM_CLOSE`. A `WM_CLOSE` to the icon from outside the app, as `taskkill` without `/f` or an installer sends to every window, sends `IconCloseAsked`, and the app quits, saving as Quit does. While saves fail, the main window comes up with the question instead.
- `float/place.rs` turns places into rectangles in physical pixels, and back. Positions from displays of different scales are not one coordinate space in GPUI's logical pixels, so every position the companion computes is a `PhysRect`.
- The default place is the middle of the right edge of the primary monitor's work area, 12 logical pixels in from it. Windows shows its notifications in the bottom-right corner, so the icon keeps clear of them.
- The icon opens at the latest place among the monitors plugged in, at that monitor's scale and settled inside its work area. With no such place it opens at the default place. Opening writes nothing.
- A press on the disc that moves more than 4 logical pixels starts a drag. `platform::start_drag` releases the mouse capture and posts `WM_NCLBUTTONDOWN` with `HTCAPTION`, so Windows runs its own move loop. GPUI hears no mouse-up after it. A press that comes up without moving is a click, `IconClicked`.
- The end of a drag is known from `WM_EXITSIZEMOVE`, which only the user's move loop sends. `watch_drag_end` subclasses the icon's window and turns that message into `DragEnded`. The app's own `Seat` and `Move` never send it.
- Only a drag end writes a place. `Float::icon_dropped` puts the icon on the monitor that holds its centre, or the nearest one, at that monitor's size and fully inside its work area. It moves the icon there when the drop left it partly outside, then calls `Library::place_icon`.
- `DisplaysChanged` sizes the icon for its monitor's scale and settles it inside the work area. When its monitor is gone it moves the icon to where it would open. It writes nothing.
- While the timer runs, a rim around the mark fills clockwise from the top, in the logo's colours, to show how far the interval has gone. `ticker::ring` decides it: no rim while idle or waiting, the whole rim for a stopwatch, and the share gone so far for a timed interval. Its track is dashed while paused. GPUI paints it at the window's scale, so it stays sharp at 125%.

### The bar

`float/bar.rs` holds the bar: one slim line at the top centre of the screen that captures a note, flashcards, a task, a checklist, a list, or code, swaps to the timer, and shrinks into a short confirmation once it has saved. Its window is 720 by 432 logical pixels (`WINDOW_W`, `WINDOW_H`), as wide as the widest bar and as tall as the tallest with a list open under it, and it never resizes. What shows of it is its region, which the bar sets from its own layout each time that changes, so only the bar, what is open under it and a button's tooltip take clicks, and a click beside them goes to the window under them. It opens fresh each time and is destroyed when it closes.

- `PopupView` says what it shows: `Capture`, `Timer`, or `Confirm`.
- The hotkey, the tray's "Quick capture", and Preview in Settings open it in the capture view. A click on the icon opens the timer view while a session runs or waits, and the capture view otherwise. While it is open, the hotkey and "Quick capture" switch it to the capture view, and a click on the icon closes it.
- The capture view is a multi-line `TextField` that grows to `MAX_ROWS` (5) lines, and longer text scrolls inside it. Its chip, or a `/` typed, opens the list of types. A card has a question and an answer field. The destination list and the tags list open under the bar. A note or a tag picked with the keys closes its list and gives the caret back to the text; a tag clicked keeps the list open for the next. The timer chip, or `Ctrl+Tab` (`NextTab`, which the bar takes so it never reaches the main window's tabs) for any type, swaps to the timer view, and `Ctrl+Tab` or the pen goes back to the field that had the caret, where it was. The timer view shows the time, the state, and the buttons `timer_controls` gives the Focus page, and they run the same verbs on the one timer. "Open Flumen" brings the main window back.
- `Enter` saves, and the bar shows the confirmation for `CONFIRM_FOR` (1.6 seconds), then closes. An empty bar just closes. On a card's answer, `Enter` saves the card and starts the next. `Shift+Enter` starts a new line. `Escape` closes without saving, from the field or from the timer view; cards already saved in a run stay, and the confirmation shows them. Losing the foreground saves and closes, but only once the bar has had it.
- The bar's own `Enter`, `Escape`, and loss of the foreground are handled through `cx.defer` as soon as GPUI has dispatched them, not a turn later through the channel. So a kill right after `Enter` or a click away still finds the text saved. Their effects still go to the receiver task.
- At quit, `Float::before_quit` has the bar keep what it holds (`finish_quietly`) before the writer flushes.

**Text is never dropped.** The companion's bar (`float/bar.rs`) saves what it holds through `capture::keep`, or `capture::keep_task` for a task. `Esc` is the one way to throw text away.

1. `keep` saves to the note the bar names with `Library::save_quick`, or to a new scratch note.
2. When the named note isn't in memory, it loads it first, waiting up to `LOAD_WAIT` (1.5 seconds).
3. When that note is gone, in the Trash, or won't load, the text goes to a new scratch note instead.

`capture.rs` holds `keep`, `keep_task`, and `count`. The store is asked to commit at once, so a kill right after a save keeps the text.

**The foreground.** Before the bar opens, `Float` records the window to give the foreground back to. `return_to` keeps only another app's window, or the main window while it shows. Any other window of the app is never recorded, because the tray library puts its own hidden window in the foreground before it shows its menu. The bar then takes the foreground through `Effect::Foreground`. `Enter`, `Escape`, and a click on the icon give it back to the recorded window. A click elsewhere leaves it where the user went, and so do "Open Flumen" and turning the companion off. Under `--no-activate` nothing is recorded or taken.

**Where it opens.** `bar::place` centres the bar's window across the work area, `BELOW_TOP` (40 logical pixels) below its top, so it is below a taskbar at the top. The monitor is the icon's while the icon shows, else the one that holds the window the foreground goes back to, else the pointer's, else the primary monitor.

### The tray, the hotkey, and the companion settings

**The tray.** `platform::Tray` builds the tray icon with `tray-icon`. The icon is the logo's f alone, drawn in code at the size the tray shows it (`art::glyph_rgba`): the stem white on a dark taskbar and ink on a light one, by the taskbar's theme, and the wave in the logo's colours. It is drawn again when the theme changes. Its tooltip is "Flumen". A left click toggles `icon_shown`. A right click opens the menu. The minimal tray icon of a `--tray` start with the companion off has the tooltip "Flumen (AI apps)" and only the "Open Flumen" and "Quit Flumen" rows, and a left click on it opens the main window.

| Row | Does |
|---|---|
| "Hide companion", or "Show companion" while the icon is hidden | Toggles `icon_shown`, as a left click does |
| "Quick capture" | Opens the bar in the capture view |
| "Open Flumen" | Brings the main window back and gives it the foreground |
| "Quit Flumen" | Quits the app |

Each row's menu id is its name, `toggle`, `capture`, `open`, or `quit`, which replay steps and report lines also use. When the tray icon fails to appear, the app prints why and runs without it, and Close then hides the main window only while the icon shows.

**The hotkey.** `platform::Hotkeys` holds the one registered hotkey through `global-hotkey`. A new hotkey is registered before the old one is let go. `HotkeyStatus` is what Settings shows and the report prints.

| Status | Report name | Means |
|---|---|---|
| `Off` | `off` | The companion is off |
| `Active` | `active` | Registered. Pressing it reaches Flumen from any app |
| `Pretend` | `pretend` | Recorded and not registered, as under a replay |
| `Refused(Taken)` | `taken` | Another app holds the combination |
| `Refused(Failed)` | `failed` | Windows refused it for another reason |

A refused hotkey stays in the record, and nothing is registered in its place. The next reconcile tries it again.

**The companion settings.** The companion's rows are on the Settings page (`SettingsPage` in `settings.rs`): the "Floating companion" switch, "Show floating icon", and "Capture shortcut", which shows the shortcut as key caps beside a Preview button that opens the bar as the hotkey does. They write only the `Companion` record, and `Float` makes Windows match.

- A click on the shortcut starts the recorder, and a second click stops it. A modifier alone waits for the key, and `Escape` cancels. A keystroke that holds Ctrl, Alt, or Win and ends in a letter, a digit, an F key, or `Space` becomes the hotkey. Any other keystroke is shown as refused and changes nothing. Hiding or leaving the main window stops the recorder.
- The line under the shortcut shows only what the recorder wants, or a taken or refused hotkey, on a warning line.
- With the companion off, the icon switch, the shortcut, and Preview are muted, and a click on them does nothing.

### AI apps

AI apps on the PC use Flumen through one set of tools. When **Let AI apps use Flumen** is on in Settings, AI apps, `McpBridge` (`crates/flumen/src/mcp/`) hosts a user-private named pipe and answers each request on GPUI's `App` through `Library`; when it is off, there is no thread and no pipe. Two clients speak to the pipe, and both send the same requests: the MCP bridge, `flumen.exe --mcp` (`crates/flumen-mcp`), for chat apps, and the `flumen` command (`crates/flumen-cli`) for apps with a terminal.

**What AI apps see.** One rule in `flumen-model`'s `library::ai_scope` decides it for every tool, the bridge's instructions, and Connect.

- An `AiScope` holds the sharing tag (`allowlist_tag` in code) and the project folder, which only says where an agent starts and limits nothing. A note is visible when it isn't deleted and carries the tag. A folder shared with AI apps (`folder.shared_with_ai`, migration 39) puts the tag on every note in it and in the folders inside it (`library::ai_tagging`), and a note whose tag the person takes off there is hidden. A project folder the scope can't see counts as no project.
- `mcp::tag_pass` tagged the notes of folders that were shared before folders did that, once, on the first start that had it, and `shared_notes_tagged` in `mcp.json` records it. On a Mac (`PASS_TAGS_NOTES`) it only saves the record: a backup doesn't hold `mcp.json`, so a restored folder can lack the record, and the pass would share again the notes the person hid.
- The trimmed tree is every shared folder and every folder of a visible note, with their parents. Every AI-facing function resolves, lists, and reports errors from it alone, so a private note reads as a missing one, by id or by path, and a private folder's name is in no path, count, or error. A path such as `Projects/Flumen/Plans/Sync plan` matches ignoring case and extra spaces, and two visible notes on one path are an error that lists both ids.
- Only the Flumen UI shares a folder (`Library::set_folder_shared`). `ai_ensure_folder` makes the folders an agent asks for already shared, refuses a path more than 16 folders deep before it makes any, and stops with a message when it meets a private folder of that name. A note an agent makes or moves outside a shared folder gets the tag, so it stays visible.
- Turning AI apps on asks first when it shares notes, and so does **Shared notes** from Off to Read or Read and write (`mcp/settings_ui.rs`). `shares_on_yes` says how many notes the yes lets AI apps see. `shares_when_on` counts the notes that carry the sharing tag, with the trashed ones where AI apps may use the Trash, and none while **Shared notes** is Off. Above zero, the setting stays as it is and a card under it says how many and by which tag, in the words the rename of a tag to the sharing tag asks with (`SpacesPage::share_question`), until **Turn on and share**. The page scrolls to the card, and the keys start on Cancel. Cancel, Escape and a second press of the switch change nothing and give the keys back to where they were, and another section of Settings drops the question. The count follows the notes while the card shows, and at zero the card goes.
- The notes bar (`spaces/ai_share.rs`) marks shared folders and visible notes, and asks before a move puts a note AI apps can't see into a shared folder, by the scope every app has: the tag and no project. Every move in the tree, and the notice's Undo, checks first and waits in `SpacesPage::share_ask` for **Move and share**.

**The AI folder.** What AI apps make by default goes in one folder, `AI` (`library/ai_home.rs`). `Library::ai_home` decides where for every lookup, so the notes bar, the tools, and Settings agree: taken (`AiHome::Taken`) while a top-level folder named `AI`, any case, is one the person never shared, so it is theirs; `AI` when `AI/Index` shows; else the top level when the top-level `Index` is setup's (its last line is `Flumen setup N, date.`, or its text isn't loaded yet), the layout setup 1 made; else `AI`, made with the first note.

- The layout `Index`, Preferences, Skills, `## Places`, `context`, the bridge's instructions, the instructions-file block, and the skills Connect publishes all come from the home, and `project_for_cwd` finds `AI/Projects/<repo>`. A note with no folder goes in the home. A folder an app names is used where named: a path whose first folder isn't a top-level one that shows, but is in `AI`, is found there (`Projects/Flumen` for `AI/Projects/Flumen`), a missing one is made at the top level, and in the old layout an `AI/` path means the same path at the top level (`old_home_path`). When a top-level folder named `AI` shows there too (the person's own `ai`), only a path whose next part names something of the layout at the top level (a `## Places` folder, Preferences, Skills, `Index`, or a top-level note or folder that shows) that the folder doesn't hold means the top level, and any other stays as typed, so reads, writes, and `browse` agree. The instructions-file block names the AI folder as it is spelled, and in the old layout says notes go where the `Index` says, with the one-call jobs' paths from the top level.
- Taken: the person's `AI` is an ordinary folder everywhere, in the main tree, its counts and search, and nothing AI apps make goes in it. Apps work as in the old layout, at the top level: `context` gives `home: "/"` and `save_to` the top level, `AI/` paths mean the same path at the top level, and no reply names the folder. `setup` refuses with one line asking the user to rename it or share it; Settings' AI folder row says the same and offers no Move, the notes bar's AI row shows nothing and no Move, and `move_ai_home` refuses. Sharing or renaming the folder ends it with no further step.
- With AI apps on and the home `AI`, the notes bar's main tree, its counts, and its search leave the `AI` folder out, and the bar's AI row (`Quick::Ai`) shows it as a tree of its own, with the same tree code: new notes and folders inside it, rename, drag and drop, menus, and picking several. Dropping onto the AI row moves into the folder. With AI apps off it is an ordinary folder. In the old layout nothing is hidden, and the AI row shows an `AI` folder if there is one and a quiet row offering Move.
- **Move**, in Settings, AI apps and on that row, never at start-up: `Library::move_ai_home` moves the top-level `Index` and the top-level Preferences, Skills, and Places projects and topics folders that are shared into `AI`, made shared when missing; refused while `AI` is taken, so it never merges into a private folder (inside a shared `AI` every folder is shared, so no merge target is private). A folder of the same name there takes in what the moved one holds, and two notes of one title both stay. The `Index`'s line "Put your notes beside mine" says the AI folder when it is unchanged. It is one undo step (`HomeMove`, undone by `undo_ai_home_move`) with a notice and Undo.

**Versions by AI apps.** `note_version` records `ai_app`, `ai_model`, and `ai_since`, the start of the app's burst (migration 39).

- Every AI write calls `keep_version(space)` before the change and `Writer::keep_version_by(space, Some(AiAuthor))` after it. When the newest version is by the same app and model and its burst began less than `AI_COALESCE_MS`, 5 minutes, ago, the new one replaces it, so a burst of edits is one version, and the version kept before the burst holds the note as it was. App and model names are one line of at most 80 characters (`AI_NAME_MAX`), and an empty app is "AI app".
- A version's body also holds the note's card (its name, whether the name follows the first line, its folder, and its tag names) as two more row sets that reading the document skips, so an app's rename, move, or tag change shows in history and restoring the version before it undoes it. A restore puts the card back, but on a note AI apps can't see now it leaves out the allowlist tag and any move into a shared folder.
- History marks an AI version with the sparkle and names "app · model · time" in its tooltip. The Filter panel's **Changed by AI** lists the notes from `Writer::spaces_changed_by_ai()`.
- The model is what the app gave `context`. `ModelMemory` keeps it per app and working folder for 4 hours, in memory and in `ai-models.json` in the data folder, and an app in another folder gets the newest one it gave.

**The pipe and its envelope.** A request is one JSON frame of at most 16 MB, `{"method", "params", "client"}`, and its reply is `{"ok": true, "result"}` or `{"ok": false, "error"}`.

- The methods are `tools/list` (with `detail: "full"`, every field of every argument, for `flumen help`), `tools/call`, `ping`, and `instructions`, which `connect::instructions_reply` answers before the tools' dispatch. `prompts/list` and `resources/list` answer empty lists for older bridges.
- `client` is `{app, app_name, via, cwd}`: the app's key (`unknown` when it gives none Flumen knows), its name for history, `command` or `mcp`, and the folder it works in. `Client::scope` makes the `AiScope`: the tag and the project named after the working folder (`project_for_cwd`, which finds `Projects/<repo>` or `AI/Projects/<repo>`). A tool's own `project` argument names another for that call.
- Only programs running as your Windows account can open the pipe: its access list (`current_user_pipe_sddl` in `platform/windows/pipe.rs`) names your account alone, and it refuses remote clients. Any of those programs can name any app, and every app sees the same shared notes, so the app's name is only a label for history, notices, and Recent AI changes. A `connection` or `apps` field that a bridge or command from an older build sends is ignored.
- On a Mac the pipe is a Unix socket with the same frames (`platform/macos/pipe.rs`, and `crates/flumen-mcp/src/platform/macos.rs` for the client).
  - It is in the user's cache folder, which macOS gives each account outside its home folder: a folder only that account can open, and a file name made from the data folder's real path. So each data folder has its own, and the path stays under the 103 bytes a socket may have.
  - Each side asks macOS which account the other runs as (`getpeereid`) and hangs up on any but its own, before a byte is read or sent.
  - A lock file beside the socket is held for as long as it is served. A crash lets go of the lock, so the next start knows that a socket it finds is a dead one and replaces it, and a second Flumen never takes one in use. When something deletes the socket while Flumen runs, it is made again.

**The tools.** `mcp/tools/` holds the 22 tools, one file per job: `context`, `browse`, `search`, `read`, `cards`, `create_page`, `create_canvas`, `edit_page`, `edit_canvas`, `organize`, `trash`, `restore`, `tasks`, `create_task`, `update_task`, `board`, `timer`, `setup`, and the task tools `note`, `log`, `decide`, and `tick`. `view.rs` draws the pictures `read` gives with `render` or `image`; a call to `view` says so.

- They are written against `Host` (the clock, the library, the store, images, the text system, saved filters, `load`, and `offload` for slow work), which the app implements on its `App` and the tests on a real library and database with no window, so the tests call the request handler the pipe calls.
- A note is a path or an id everywhere, and every reply names a note by both. Replies are short unless a call asks for `detail: "full"`, every call is checked against the full schema, and an error is one line: the field, the problem, and the fix. The access switches in Settings (Shared notes Read and write, Read, or Off; tasks; the timer; the Trash) decide which tools are listed and allowed, a refusal names the switch to turn on, and `tools/list` with every switch on stays under 13,500 characters (`schema::LIST_MAX`), of which the two diagram tools take at most 3,320.
- `context` gives whether setup has run (the home's `Index`), `home` (the AI folder as it is spelled, `AI` or the person's `ai`, as every reply's paths spell it, or `/` in the old layout), `language` (Flumen's interface language, by its English name), up to 10 Always lines from the home's `Preferences/Index`, the names of the Preferences topics (`preference_topics`, for every app, but for the one named like the project when the app's instructions tell it of that), the project with its `Index` cut at 4,000 characters, the first line of the home's `Index`, where new notes go, `places`, `next_decision`, and what the connection may do.
- `setup` without answers gives one `message` to show: the AI folder, then numbered lines for the language, the date form, this repo's project folder (`AI/Projects/<repo>`), and the preferences it found in the other AI apps' files (`found`). With `answers` (`language`, `date`, `project`, `picks`, `about`; `{}` takes the defaults) it makes `AI/Preferences/Index`, a note per picked topic, the project's `Index`, and last `AI/Index`, in one call, after checking every folder; a private folder in the way, or notes still in the old layout, refuse with what to ask the user. The ask rules (When AI apps change their own instructions) don't judge setup's own fixed Preferences lines (`setup::own_line`) inside the `setup` call (`Effect::by_setup`), so the defaults never wait for a yes; lines the app passes in, and the same fixed lines written by any other call, are judged.
- `search` asks the index for the words only, then checks every hit against the scope, the project's notes first. `read` carries the folder's `Index`, cut at 2,000 characters, once per call (a later note in the same folder says where it was given), and never the AI home's own `Index` in either layout, since setup's instructions already give the layout. `create_page kind=preference` with `project` puts its lines at the end of the `## Preferences` section of the project's `Index`, making the heading, or the `Index`, when missing. `create_canvas` takes the same `project`, and with it the diagram goes to that project's Diagrams place and logs itself in that project's Log. `edit_page` names a block by the text in it, matched with and without Markdown marks and backslash escapes, and applies its ops in order, all or none, as one undo step. A `[[Title]]` the tools write links the visible note nearest the note's folder, and `[[Folder/Title]]` a path. `create_page`'s `file` takes only a full local path to a `.md`, `.markdown`, or `.txt` file of at most 2 MB.
- - **Tasks, the board, and the timer.** `create_task` and `update_task` take `reminder` (`09:00` on the due day, `1 day before 09:00`, or a local `2026-12-20 09:00`, as `flumen_model::Reminder`; a time on the due day needs a due date, a moment must be to come) and `cover`, a card's colour; `null` clears either, and setting one has the app register its toasts (`Host::reminders_on`). `create_task` takes `notes`, and `update_task` takes `add_notes` and `remove_notes`: notes to link or unlink, each found by path or id among those AI apps see (`organize::notes_arg`) before anything is saved, so one that isn't found, or isn't shared, leaves everything as it was. A link changes the task alone, never the note, so read access to notes is enough; it makes no card, and the reply lists the linked notes the app may see. `update_task` with `delete: true`, alone, deletes the task as the app's Delete does (it leaves every view; a checklist line stays in its note), and the reply gives the call that brings it back: `delete: false` with its id (`Library::restore_task`, loading the line's note when it needs it). A task that is a checklist line of a note is deleted or brought back only with edit access to that note, as for its title and done state; one joined to a note the app can't see reads as no task. `board` (`tools/board.rs`) makes columns and labels (a board never shown gets its starting columns first), renames one, and colours labels; it removes nothing. `tasks` with the board view lists the labels with their colours. Its today and upcoming views list what the app's Today and Upcoming list (no board cards), and under `board` the open cards due then, so nothing due is missed; the whole list counts the open cards instead. `organize` takes `star` and `cover`, an image file's full path through `images::import` with the same limits as an image box, on pages only, and only on a page with no cover: neither a version nor Undo in Recent AI changes holds a cover, and a replaced picture leaves the image store at the next start (`remove_unused_images`), so a cover that is there is never replaced or removed by an app, and the refusal says the user changes it in Flumen. `timer` gives its `settings` (the lengths, the long break's interval count, and, to read only, the sound and the notification) and takes the lengths in `settings` (`Prefs::with_lengths`, which keeps every switch). All of these but `organize` are under the Tasks or the timer switch.
- **Folders** (`tools/organize_folders.rs`, `library/ai_folders.rs`). `organize` with `folders` in place of `notes` moves each folder whole into `move_to` (made if missing, as for notes), renames one (`rename`, a change of letter case too), or removes empty ones (`remove: true`), all or none. Only a folder shared with AI apps, itself or through a folder above it (`folder_shared`), is changed; one that only shows for a tagged note in it is refused without saying what else it holds, and a private one reads as missing. The home folder, its Preferences and Skills, and the folders its `## Places` names for projects, topics, and quick notes, and any folder holding one, are refused with a line saying the user does it in Flumen. Into itself, onto a name a folder there has (no merge; named only when AI apps see it), a name with a slash, and `AI` at the top level are refused, and a folder is removed only when it holds no folder and no note at all, in the Trash or private too. Sharing never changes: a folder that leaves the folder sharing it, for one that isn't shared, gets its own share (`Library::ai_move_folder` sets the flag only, so no note's tag changes), and the call is taken back when afterwards AI apps would see other notes or folders (a parent seen only through the moved folder, say). The folder's id stays, so notes, links, tabs, stars, and tags don't change. A folder holding a guarded note (a project's `Index`, a skill, Preferences) asks as moving that note does, since the trial sees the note's new path. The reply gives each folder's new path, `from`, and the notes AI apps see in it, and an `undo` call (for a removal, a line: the folder comes back with the next note saved in it). Each change is staged (`Changes::stage_folder`) and recorded when the call is kept as one row in Recent AI changes, with the `FolderEdit` (the folder's parent, name, and own share before and after) in `ai-changes.json`; the moved notes it took along get no rows of their own. Its Undo (`undo_ai_folder_edit`) puts the folder back, its own share as it was, or brings a removed one back, and refuses once the folder changed since.
- **Places** (`tools/places.rs`). The `## Places` section of the home's `Index`, lines of `- Name: value` whose values are paths inside the home (`/` first: from the top level), says where each kind of note goes and how decisions are named, from an example such as `Decisions, named D-0001 Title`. A project's own `Index` may hold one whose lines win in that project, and a missing line takes the default. `next_decision` is one more than the highest number among the visible pages in the decisions folder whose titles fit. `note`, `log`, `decide`, and `tick` place their notes from it: `log` makes the `Log` when there is none and writes after the last entry, or at the top when the dates run newest first; `decide` makes the next numbered page through `ai_ensure_folder`; `tick` finds a checklist item by its exact text, then ignoring case, then by a unique part, and ticks it and adds steps at its depth in one op.

**Automatic layout.** `flumen-model`'s `layout/` is a pure module: `lay_out(&LayoutRequest) -> LayoutResult` takes boxes with their sizes and the lines between them, and gives each box's corner and each line's sides.

- `layered.rs` lays out one connected part as layers (Sugiyama): cycles broken by a depth-first search in the order given, longest-path layers, placeholders for lines over several layers, up to 24 barycenter sweeps with swaps to cut crossings, and coordinates by isotonic regression, so no two boxes ever overlap. `mod.rs` turns the four directions into one frame, sets parts no line joins side by side, keeps pinned boxes exactly, and moves a box placed `below`, `rightOf`, `above`, or `leftOf` another (60 apart by default) as one unit with it. The same request always gives the same result.
- `routes.rs` checks the layout's own drawing: it draws every line as the editor does, with the ends spread along a shared side, the editor's curve (copied from `Curve::new` in `editor/connect.rs`, which it must follow), and the label at the middle, and counts what the editor's check reports. A line with a fault tries all 16 pairs of sides, a crowded label widens the gap between its layers (up to 5 rounds), and when a line still has no room the layers are ordered again from where the lines pass (`settle`, `reseat`); the drawing with less wrong wins. Line against line is checked up to 200 lines and 300 boxes, and a bigger drawing keeps lines clear of boxes only.
- In the tools, `mcp/tools/auto_layout.rs` applies a `create_canvas` or `edit_canvas` call to a scratch library holding a copy of the note, so every box is measured as the editor draws it (`editor::box_heights`), runs `lay_out` off the UI thread through `Host::offload`, and writes the places and sides into the parsed ops. The real note then changes once, so the call is one undo step and one version. `relayout` lays out only the items it names and `pinned` keeps its items; a frame and a locked item never move; above 600 boxes and shapes or 3,000 lines the call is refused. `render: true` adds the picture `view` gives.

**The `flumen` command.** `crates/flumen-cli` is a console program; the app stays a window program, so the command is its own file.

- It reads `tools/list` on every run and names no tool itself. `cli` reads the options, `args` builds the arguments from each tool's schema (a value without a name is the first required argument, `-` and `_` are the same, text stays text, `@file` reads a file and `@-` stdin), `help` writes the help from `tools/list` with `detail: "full"`, and `detect` finds the app from `--app`, then `AI_AGENT` and each app's own variables, then the names of the parent processes, else `terminal`.
- In text typed inline, `\n` is a line break, unless the text holds any other backslash or a drive path. A `.flumen-<letters and digits>.md` or `.json` file passed with `@` from the shell's folder is deleted once the call succeeds. A picture goes to `--out` or a new file in the temp folder, never to the output. The exit code is 0 when done, 1 when the tool said error, 2 for a usage error, and 3 when Flumen can't be reached, AI apps are off, or the folder holds no Flumen data.
- The data folder is `--data-dir`, else `FLUMEN_DATA_DIR`, else the build's default, from the same `FLUMEN_INSTALLER_BUILD` flag as the app. It reaches Flumen through `flumen_mcp::pipe`, as the bridge does, and starts Flumen in the tray the same way.
- On a Mac it finds the app around itself, `Contents/MacOS/Flumen` for `Contents/Helpers/flumen`, also when it is started by a link, or beside itself in a dev build. `scripts/build-mac-app.sh` puts it there. It isn't added to the PATH, which on a Mac is set in the person's own shell files, so AI apps get its whole path. A parent process counts by its program's name and by the app it is in, since an app's helpers often have names of their own.
- An AI app on a Mac can run commands in a sandbox that keeps them from every socket, and Codex's does unless it allows the network. macOS then refuses the connection with an error of its own, so the command says at once that the sandbox is in the way, and starts no second Flumen. With Flumen closed, macOS doesn't open it from there, and the command says to open Flumen.

**The skill.** `crates/flumen/skill/flumen/` holds `SKILL.md` and eight rulebooks (setup, preferences, skills, projects, pages, canvas, tidy, and tasks), compiled in with `include_str!`. They tell the app to talk in the user's language; Flumen's own texts reach it in English.

- They are templates: `{{t:..}}` names a tool, `{{call:..}}` writes a call, `{{cmd}}` the bare command, and lines between `<!-- only ... -->` and `<!-- end -->` are kept or dropped. `mcp::skill` renders them for one connection's `SkillFlavor` (command or MCP, whether it may write, and its tasks, timer, and Trash switches): calls as `flumen` commands or as tool calls, without the files and lines the connection can't use. A read-only connection gets no setup, skills, pages, canvas, or tidy rulebook.
- `SKILL.md` says what goes in the AI folder, that a folder the user names is used as named, that paths are from the top level, and to talk in the user's language; its examples, and the rulebooks', use paths such as `AI/Projects/Flumen/Roadmap`. The one-call jobs (`skill::JOBS`) are shared with the block and the bridge's instructions.
- The templates are written for Windows. On a Mac `skill::ON_A_MAC` lists each thing they say of Windows with what the skill says in its place, such as `/Users/me/Documents/` for a path and nothing for PowerShell's quotes, and a test fails on a template that names Windows some other way. The command's path is quoted for zsh and bash (`shell_word`), and a test runs every call the skill shows in both.
- `check_template` refuses a tool outside the 21 it may name, a block it doesn't know or that isn't closed, and any value a command line can't carry. A test checks every call the skill shows against its tool's schema, and the examples' tests run `SKILL.md`'s, the one-call jobs', and the tasks and diagram rulebooks' calls on a library whose project is `AI/Projects/Flumen`.

**Connect.** `mcp::clients` knows each app (Claude Code, the Claude app's Chat tab, Codex, Antigravity, Gemini CLI, OpenCode, Pi, Cursor, Windsurf, and VS Code Copilot): how to find it, its MCP config, its skills folder, and its instructions file. `mcp::publish` is the only writer into the apps.

- Each connected app has one way in, the command or MCP, in `mcp.json`'s `connected`, and Flumen writes only under the home folder they were set up in (`connected_home`). `publish_app` sets an app up for its way in and removes the other way's files, `disconnect_app` removes what Flumen wrote, and the two take one lock. An app that can use both ways gets the one picked in the small menu on its row in Settings (`connections.<app>.way`), else its default. Connecting an app by the command also adds `<app>\bin` to the user's PATH in an installed Flumen (see "The installer"). The next publish takes out the `FLUMEN_CONNECTION` variable and the `--connection` argument that older builds wrote, and `mcp.json`'s old `codes`, `adopted`, and per-app `project`, `strict`, and `asks` are read past and not written back.
- An older Focus wrote the same things under its own names: a `focus` MCP entry, a `focus` skill folder marked `.focus`, and a block between `<!-- focus:start -->` and `<!-- focus:end -->` (for Copilot, `focus.instructions.md`). `publish_app` and `disconnect_app` take out the entry only when it runs a `focus.exe` or `focus-mcp.exe`, the folder only when its mark says it is Focus's own skill, and the block only between Focus's markers. An app that still holds any of them shows as needing an update. A folder with the old `.focus` mark is still Flumen's to rewrite, and the mark becomes `.flumen`; `focus-image:` is still read as `flumen-image:`.
- The rendered skill goes to `<skills dir>/flumen/`, and each folder in the home's `Skills/` with an `Index` AI apps can see goes to `<skills dir>/<slug>/SKILL.md`, its `description` the `Index`'s first line (cut at 1,024 characters, the Agent Skills limit) and its other pages beside it as `<title>.md`. `skill_slug` makes the folder's name, which is the frontmatter's `name` too, the same for every app: `a-z`, `0-9` and hyphens, at most 64. `code-review` stays as it is and accents go; a name with letters that have no such form ends in a hash of it. Each folder Flumen writes holds a `.flumen` mark that lists its files, written before the files with the old and new names and again after them. Flumen rewrites or removes only marked folders and only the files their mark lists, a mark's paths can't reach outside its folder, and a folder of that name without the mark is the user's.
- A terminal app's instructions file gets a block from a `<!-- flumen:start -->` line to a `<!-- flumen:end -->` line (`mcp::block`): a line on Flumen and the skill, the first command, that what the user asks to make or keep goes into Flumen's `AI` folder or a folder they name, the Always lines (at most 10, each after `- ` and cut at 300 characters), and one line naming the topics, never a project's `Index`. Only the lines between the markers change, and the file keeps its line ends and BOM. A file whose markers are damaged, doubled, or out of order is refused and Settings says so. A file two apps read, `~/.gemini/GEMINI.md`, keeps its block until the last one disconnects.
- An app on MCP gets its config entry, `flumen.exe --mcp --app <key>`, written only when it is missing or differs, and no block, since the MCP instructions carry the preferences. A connection with notes Off gets no skill, and through the bridge only the Claude app's Chat tab (`--app claude-desktop`) gets `Skills/`, since the other apps get them as folders.
- `mcp::connect` finds the command (`flumen` when the first `flumen.exe` on PATH is this install's `bin\flumen.exe`, else the full path with forward slashes and the short 8.3 name when it holds a space), builds a snapshot of what AI apps see (the Always lines, the topics, and `Skills/`), and answers `instructions`. `McpBridge` publishes again about 3 seconds after the notes or the settings change, off the UI thread. Every file goes through `flumen_store::write_atomic`.
- On a Mac (`mcp::clients::mac`) an AI app with a window is asked of macOS by its id, so it is found in any folder and under any name. A terminal app is looked for on the PATH and in the folders its installers use, since an app opened from Finder gets the system's own folders as its PATH.
- On a Mac, Codex, Cursor and Antigravity get MCP unless the person picks the command. They run commands in a sandbox from the start, which keeps the command from Flumen, and what they start for MCP runs outside it.
- A Mac app is moved by dragging it, which leaves the AI apps with a path that runs nothing. When the Flumen they were connected from (`connected_exe`) is gone, the next packed Flumen that starts on the same data and home folder takes its place, and its first publish writes the new path into every connected app. While the old one is still there, the new one is a second copy and changes nothing. A Flumen that runs from a disk image, or from the read-only place macOS opens a downloaded app in, never takes over, and Connect says to move it first.
- On a Mac a config or instructions file Flumen changes keeps who may read it, its tags and the date it was made (`platform::take_over_details`), from before the new text is in it, since a config can hold keys. Until it has those rights only its owner may open it, and when they can't be passed on, the old file stays as it is.
- On a Mac a picture or a text file an AI app names by its path, and the folder it works in, are opened only when they are on the Mac's own disks. `platform::on_own_disks` looks at each folder on the way, and at where each link there leads, and refuses one that is on another computer, a device, or in a folder such as `/.vol`, whose names don't say where a file is. Windows refuses a network path and a network drive's letter for the same reason: to open a file there signs in to another computer. A picture's `file:` address is read as a Mac writes it, each byte of an accented letter as `%` and two digits.

**The bridge and MCP versions.** `flumen.exe --mcp` speaks JSON-RPC over stdin and stdout and forwards tool calls over the pipe with the `client` envelope, its `app` from `--app <key>` (which Connect writes) or else the name the app gives. A `--project <tag>` or a `--connection <code>` from configs older builds wrote is read and ignored.

- It speaks MCP 2026-07-28, which is stateless: `server/discover`, the version and client in each request's `_meta`, `resultType`, `ttlMs`, `cacheScope`, and `-32022` for a version it doesn't speak. It also speaks `initialize` with 2024-11-05, 2025-03-26, 2025-06-18, and 2025-11-25, and answers 2025-11-25 to any other. It offers no prompts.
- It serves the skill, rendered in the MCP form by a hook from the app (`flumen_mcp::run_with` with `Hooks`), as `skill://flumen/SKILL.md` and `skill://flumen/rulebooks/*.md` resources and through the Skills extension (`skills/list` with sha256 digests, and `skills/get`).
- Its instructions, at most 4,000 characters, say what Flumen is, that what the user asks to make or keep goes into Flumen's `AI` folder unless they name another, to talk in the user's language, the one-call jobs, when to call `context`, how `Index` and Preferences work, and that notes are named by their path from the top level. When Flumen is already running, the bridge asks it for `instructions` (the Always lines, the topics, and the project's `Index`, waiting at most 3 s), and cuts the `Index` first when room runs out.
- `initialize`, `server/discover`, and the skill never start Flumen. A tool call starts it in the tray (`flumen.exe --tray`) when AI apps are on in `mcp.json`, and never when it is off. The command waits out a busy pipe rather than take it for a closed Flumen. The started Flumen inherits no handle of the caller's but the NUL device (`CreateProcessW` with a handle list, in `crates/flumen-mcp/src/platform/windows.rs`), and the command never starts itself.
- On a Mac, macOS starts it for the bridge (`open -g -n`): in the background, so the app in front stays there, and as an app of its own, or macOS would name the AI app when Flumen asks to be allowed something. A build that isn't in an app is started directly, and gets no open file of the caller's either.

### The platform module

`crates/flumen/src/platform/windows/` holds the Windows calls, and `shared.rs`, `tray.rs` and `art.rs` sit beside it in `platform/`. The main ones:

| File | Function or type | What it does |
|---|---|---|
| `mod.rs` | `default_data_dir` | `%APPDATA%\Flumen` |
| `mod.rs` | `local_day`, `local_time` | Convert a `Timestamp` to the local date and time with `SystemTimeToTzSpecificLocalTime`, through two hand-declared `kernel32` calls |
| `mod.rs` | `open_link` | Opens a link's `WebUrl` with `ShellExecuteW`'s open verb, the address as the file to open, never a command line. Under a replay the editor prints `link-open url=` instead. A note link never comes here |
| `mod.rs` | `play_wav` | Plays the chime from memory with `PlaySoundW`, a hand-declared `winmm` call, asynchronously. `chime.rs` makes the samples in code: two tones, 0.8 s, 16-bit mono |
| `mod.rs` | `register_toasts`, `notify` | Register the app id `Flumen.App` under `HKCU\Software\Classes\AppUserModelId` and show a toast on its own thread. A failure prints once to stderr and never holds up the window. On Windows 11 the app id names no class, so a click on a toast has nothing to open |
| `toast_click.rs` | `serve_toast_click` | Before Windows 11, Action Center keeps a toast only when its app id names a COM class (`CustomActivator`). An installed Flumen on the default data folder then registers one whose server is `flumen.exe --notification-click`. COM starts that process for a click; it takes the one call, starts Flumen as the shortcut does, which opens it or brings it forward, and ends. Uninstall removes the class. On Windows 11 none of it is registered. Not yet tried on Windows 10 |
| `words.rs` | `restore_question`, `graphics_failure`, and others | The texts that name Windows or a part of it. `macos/` has the same ones in a Mac's words |
| `version.rs` | `windows_build` | The build number, read once with `RtlGetVersion`, and small pure functions of it: whether Windows blurs behind the companion, whether a window draws its top line, which icon font the caption buttons take (`Segoe MDL2 Assets` when `Segoe Fluent Icons` is missing before Windows 11), and whether the app id names a class. A replay can pretend a build with `--windows-build` |
| `backdrop.rs` | `shape`, `acrylic` | The blurred desktop behind the companion, on Windows 11 only. Without it `acrylic` is false and the glass takes its thicker tint |
| `shared.rs` | `PhysRect`, `Monitor`, `LocalTime`, `Effect`, `Cursor`, `SaveAsk` | The types with no Windows call in them, which `macos/` uses too: a rectangle in physical pixels on the virtual screen, a connected monitor with its bounds, work area, DPI, and `MonitorKey`, a local date and time, and what the companion, the cursors and the dialogs are asked for |
| `desk.rs` | `Hwnd` | A window handle |
| `desk.rs` | `monitors`, `monitor_of`, `window_rect`, `dpi_of`, `is_hidden`, `foreground`, `monitor_holding`, `pointer_monitor` | Reads that send no message to any window, so they are safe anywhere |
| `desk.rs` | `apply` | Runs the `Effects`, the window changes that send messages. No other function does (see "The floating companion") |
| `desk.rs` | `start_drag`, `watch_drag_end`, `request_close` | Start the system move loop, hear its end, and post `WM_CLOSE`. Each only posts or installs, so each is safe while the `App` is borrowed |
| `desk.rs` | `claim_instance` | The single-instance claim on a data folder, and the wake of the first instance |
| `cursors.rs` | `adopt_cursors`, `want_cursor` | Flumen's own cursors, drawn from Phosphor's icons at the pointer size Windows uses. A subclass on the main and float windows reads the cursor GPUI posts to each window (`WM_USER + 1`) and answers `WM_SETCURSOR` itself with ours, so Windows' cursor never shows in between; letting GPUI set its cursor first made the pointer flash and lag on every move. GPUI still decides while it hides the cursor as you type, and on the window's edges. `want_cursor` asks for the ones GPUI can't name (the hands, move, the pen, the highlighter), and sets one at once while a button holds the mouse. High contrast or a pointer colour other than white keeps Windows' cursors |
| `system.rs` | `file_identity`, `short_path`, `remote_drive`, `user_path`, `random_token`, `windows_dark` | Small questions that need no window: which file a path names, its short name, a drive's type, the user's PATH, random bytes, and whether Windows' own surfaces are dark |
| `path_env.rs` | `add_command_folder`, `with_entry` | Adds `<app>\bin` to the user's PATH (`HKCU\Environment\Path`) when an app is connected by the command, only in an installed Flumen run from its install folder (`FLUMEN_INSTALLER_BUILD`, `bin\flumen.exe` and the uninstaller beside it, the default data folder, no replay), on a thread of its own, then broadcasts `WM_SETTINGCHANGE`. One read and write of the Path runs at a time (`add_to`, through `PathStore`, a pretended store in tests), so two Connect clicks close together add it once. `with_entry` is the pure part, tested: it matches without case, quotes, or a trailing backslash, and an entry written with variables (`%LOCALAPPDATA%\Programs\Flumen\bin`) counts, expanded only to compare, keeps the order, keeps a `REG_SZ` Path a `REG_SZ`, writes a new Path as `REG_EXPAND_SZ`, and leaves a Path that isn't text alone |
| `pick.rs` | `pick_files`, `pick_folder`, `prompt_for_paths`, `prompt_for_new_path` | The system's open dialog with a list of file kinds, and its folder dialog, each on a thread of its own, and GPUI's own two dialogs |
| `save.rs` | `save_file` | The system's save dialog with a note's formats and, for PNG and SVG, a **Background** dropdown through `IFileDialogCustomize`, shown and hidden by an `IFileDialogEvents` object as the kind changes |
| `tray.rs` | `OsEvents::install` | Sets the hotkey, tray, and menu handlers, which only send, and starts the second-launch waiter. It runs once per process, and a second call panics |
| `tray.rs` | `Tray`, `Hotkeys` | The tray icon and its menu, and the one registered hotkey. Each has a pretended form that registers nothing with Windows |

The monitor key is made in one place, `monitor_key` in `desk.rs`, from the monitor's GDI device name, such as `\\.\DISPLAY1`. It stays the same across runs while Windows keeps its display numbering.

Most of the app crate's `unsafe` code is in this module. The rest is PDFium's calls (`pdf/mod.rs`, `pdf/annots.rs`) and one Windows call beside its one use: the display languages (`i18n/system.rs`). `mod.rs` hand-declares two `kernel32` calls and one `winmm` call, and `desk.rs` calls Win32 through the `windows` crate. The module also holds the font names and the caption glyph constants, which are the same in both icon fonts. Under a replay the chime and the toast are report lines and nothing plays, and the registry is left alone.

### The installer

`pwsh -File scripts/build-installer.ps1` builds the release exe and runs `iscc` from Inno Setup 6.3 or newer on `installer/flumen.iss`, which writes `target\installer\Flumen-<version>-setup.exe`. The version comes from `crates/flumen/Cargo.toml`. The script finds `iscc` on the PATH or through Inno Setup's uninstall entry, and names the `winget` command when it is missing. `.cargo/config.toml` links the C runtime statically, so the exe needs no VC++ redistributable, which a clean PC lacks. The setup is unsigned and per user, and refuses a Windows older than 10 version 1903 (`MinVersion`). It installs `flumen.exe` to `%LOCALAPPDATA%\Programs\Flumen` with no admin rights, adds a Start menu shortcut, offers a desktop shortcut unticked, and lists an uninstaller in Settings > Apps. The `flumen` command goes beside it as `bin\flumen.exe`, built from `flumen-cli` with the same `FLUMEN_INSTALLER_BUILD` flag as the app, in a folder of its own so only it goes on the PATH. Setup never changes the PATH: Flumen adds `<app>\bin` to the per-user PATH (`HKCU\Environment\Path`) when an app is connected by the command (`platform/windows/path_env.rs`), and an upgrade leaves an entry an older setup added. Uninstall removes only that entry, matched without case, quotes, or a trailing backslash, keeps every other entry and its order, and `ChangesEnvironment=yes` makes running programs read the PATH again. `scripts/check-installer.ps1` checks that setup leaves the user's PATH as it was. The data folder is `%APPDATA%\Flumen`, which nothing in the setup names, so an uninstall keeps it. Setup closes a running Flumen through Restart Manager. It keeps Focus's AppId, so it upgrades an installed Focus: it installs into `Programs\Flumen`, and `PrepareToInstall` closes the Focus in its old folder through Restart Manager (`focus.exe`, its command, and an old `focus-mcp.exe`), runs that install's uninstaller silently, and waits until the uninstaller's own file is gone, so its shortcuts, Open with entries, and PATH entry go with it. No Focus uninstaller ever named the data folder. `[Registry]` also deletes the `Focus.PDF` and `Focus.File` ProgIDs and their Open with values in case an older uninstaller left them; the check passes its own names for those. An installed Flumen is updated in the folder it is in, which the person may have chosen (`DefaultDir`), so nothing is uninstalled and its PATH entry stays. Uninstall does the same from its `[Code]`, a running `bin\flumen.exe` included, and gives up with a message when Flumen will not quit. Flumen quits on the `WM_ENDSESSION` this sends, even hidden to the tray, through GPUI's quit path, so the writer flushes first. `build.rs` compiles the four icons in `crates/flumen/assets` into the exe, and the setup exe uses `flumen.ico`.

### The Mac app

`sh scripts/build-mac-app.sh` builds the release program and the `flumen` command on a Mac with Apple silicon and packs both as `target/mac/Flumen.app`, and that into a disk image with a link to the Applications folder. It is for people who try Flumen on a Mac before its first release there: no release has it, and `.github/workflows/mac-app.yml` runs the script on GitHub's machines only when asked.

- `installer/mac/Info.plist` is what macOS reads about the app: its name and identifier, macOS 15 as the oldest system, its languages, and the sentences shown when macOS asks about the Documents folder and others. It also lets Flumen read an `http://` link, which a calendar can have and macOS would block. The languages make macOS put its own menu items and dialogs in Flumen in them. The version is the one of `crates/flumen/Cargo.toml`, and the number after it in the About panel counts the commits, which tells two test builds of one version apart.
- Finder offers Flumen under **Open With** for the kinds the Windows setup registers, with the rank `Alternate`, so it doesn't become the app a double-click opens them with. Rank alone doesn't do that: the app with the closest claim opens a file, so a claim on Markdown itself would take it from TextEdit on a Mac with no Markdown app. Flumen claims plain text instead, as TextEdit does with a higher rank. So Finder offers it for scripts and logs too, and it says that it doesn't open those.
- The script needs no Apple developer account. It signs the app "ad hoc", which every program for Apple silicon needs, and which says nothing about who made it. So macOS stops the app the first time it is opened, and `installer/mac/Read me first.txt`, in the disk image, says how to allow it.
- The build opens the person's own data folder, `~/Library/Application Support/Flumen`, as the Windows setup's does (`FLUMEN_INSTALLER_BUILD`).
- `cargo about` writes the notices with `installer/about.toml`, the list of licenses Windows has, and `installer/mac/about.hbs`, which names the Mac's changed crates. PDFium's licenses and the Phosphor icons' follow in the same file. It is in the app, and in the disk image's `Licenses` folder.
- The icon, `installer/mac/Flumen.icns`, is the white tile from `platform/art.rs`, in the size and on the shadow a Mac's icons have. `write_mac_icon` there draws it again.
- The program names no folder of the computer it was built on: the script gives Rust and C other names for them, and stops if a home folder or the user's name is anywhere in the disk image.

### Texts and languages

Every text a person sees or hears in Flumen's windows goes through `crates/flumen/src/i18n/`, with its English as the key. `tr("Close tab")` gives the text in the current language. `trc(ctx, …)` adds a context for one English text with two meanings. `trf!` fills a whole sentence's named `{places}`, and `trn!` (`trnc!` with a context) picks the plural form a language needs for a number. A const table marks its texts with `tx` and translates them where they are shown. Shared parts translate what they are given: `ui::tip`, `keys::tab_stop`'s screen-reader name, menu rows, and key-sheet tips. Their callers pass English.

The catalogs are gettext PO files in `crates/flumen/locales`, compiled in with `include_str!`. Each is parsed once, the first time its language is used, and kept for the process, so a look-up returns a `&'static str`. An empty translation falls back to English. Plural rules follow CLDR for whole numbers (`plural.rs`). Dates are built from whole patterns per language (`tasks/dates.rs`). `check.rs` rewrites the template from the code with `FLUMEN_I18N_UPDATE=1`. Its tests fail, naming the entry and the file, when the code and the template differ, when a translation's places differ from the English, when a plural lacks a form, when a catalog does not parse, or when a short or patterned entry has no translator's note. `locales/README.md` holds the format, the glossary and the translators' rules.

A text both systems show names neither, and doesn't call the computer a PC. One that must is in `platform/windows/words.rs` in Windows' words, and in `platform/macos/words.rs` in a Mac's. The AI apps' part has such a pair of its own, `mcp/words/windows.rs` and `mcp/words/macos.rs`, which also hold what the tools call the computer and the paths they give as examples. `a_text_a_mac_shows_names_no_windows` in `check.rs` fails when one a Mac shows names Windows, in any language. It passes over the files a Mac's Flumen never shows, which `is_windows_only` lists.

The choice is `"language"` in `appearance.json`: `system`, the default, or a code. `system` follows the system's display languages in order (`GetUserPreferredUILanguages` on Windows, `NSLocale.preferredLanguages` on a Mac) and maps regional codes (zh-TW and zh-HK to `zh-Hant`, other `pt-*` to `pt-BR`). Settings lists a language once its catalog is 95% filled (`LISTED_FROM`) and the language is ready (`Lang::ready`, true for every language now that right-to-left text draws). `--language <code>` applies for one launch without saving. `--language pseudo` lengthens and accents every text, to find texts the module misses and controls that clip. Replays and tests run in English unless `--language` says otherwise. `main.rs` reads the setting before the restore error boxes, so even those show in the chosen language. A change sets the `LanguageChanged` global and redraws every window. The tray menu and the timer's window title are rebuilt from it. Window roots add the font fallbacks the language needs (`font_fallbacks`): YaHei UI, JhengHei UI, Yu Gothic UI, Malgun Gothic or Nirmala UI. Arabic is translated words in a left-to-right layout: a line stays at the left edge, and it runs the way its paragraph's first letter does, so a sentence that starts in Arabic reads right to left with its full stop at the left, and one that starts in English runs left to right. A caret's arrow keys move in typing order.

Not translated: notes and every other user data, the name Flumen, key names, file names and formats, logs, the command line, the installer, and everything agents read (the `flumen` command, MCP tools and their answers, AI change summaries). Names Flumen stores in data stay English, such as a new folder's default name. A new board's first columns take the language of the interface as the board is made (`starting_columns` in `tasks/board.rs`), and are the person's own names from then on. Code that matches on a shown name accepts both the translation and the English.

## Invariants

A reviewer can check a change against this list.

1. State changes only through a `Library` verb, and each verb persists exactly one batch of full records, or none when nothing changed. A Markdown shortcut is the one case of a second batch, and it is a second undo step. `Library::open` persists each of its repairs as its own batch.
2. A document changes only through `Tx`. Every changed block, stroke, and box is in the batch and in the undo step.
3. `flumen-model` reads no clock, no time zone, and no file. Time and today's date are arguments. No `flumen-model` code calls `Timestamp::now`. Only the app's `Clock` and the store's examples and tests call it.
4. A Space's layout never changes. A block's Space and text box never change.
5. `ui.open_space` names an active Space or is `None`.
6. A Pages document always has at least one block. Only a `Code`, `Card`, `Callout`, or `Table` block's text contains `'\n'`, and a `Code` block has no marks.
7. On a canvas each box's blocks are one contiguous, non-empty run. In a Pages document no block has a box.
8. Every `Text` and `Margin` anchor names a block that exists. No edit path leaves a stroke on a removed block.
9. A `Margin` anchor appears only on Pages and a `Canvas` anchor only on a canvas.
10. At most one live task owns a checklist block. A joined task's title and done state equal its block's.
11. At most one session is open, and it is the one the timer's focus interval names.
12. The Inbox row, kept for old data, always exists as an active Pages Space, and nothing trashes, renames, or deletes it.
13. A capture in the Inbox is whatever `Document::capture_at` says. No other code decides it.
14. Only the storage thread touches the connection. No `rusqlite` type leaves `flumen-store`.
15. A shipped migration and its fixture are never edited. Schema changes are new numbered migrations.
16. A commit applies releases before claims, by the tiers above.
17. The app reads the time only through `Clock`. The one exception is the `unix-ms` of a report line or a replay step line, which `report.rs` reads from the system clock directly.
18. Every Windows API call that touches a window, the desktop, or the registry is in the platform module, `crates/flumen/src/platform/windows/`. "The platform module" above names the one other call.
19. Page geometry and the zoom formula stay inside `editor/surface.rs`. Window pixels and page units convert only through `ViewMap`.
20. Estimated or stale layout is never painted, and neither is ink whose text is not measured.
21. Frame-time work that can grow with the document has a per-frame budget and asks for another frame when it defers.
22. A check never passes by doing nothing. A replay step that cannot run fails the replay with exit code 3.
23. A Windows call that sends a message to a GPUI window runs only inside `platform::apply`, and only `Float`'s receiver task calls `apply`, with no GPUI `App` borrowed. Inside an `update`, a render, a GPUI callback, or `cx.defer`, a Windows call may only read, post a message, or install the drag-end subclass. Window changes leave as `Effect`s.
24. Only the end of a drag writes an icon place, either the user's move loop ending or a replay's `drag-icon`. The app's own placements of the icon write nothing.
25. The companion bar's text is never dropped. Every way it closes but `Esc`, quit included, saves the text to a note or a task.
26. Companion code never calls GPUI's `activate_window`. The foreground moves only through `Effect::Foreground`.
27. A companion window opens with explicit bounds and the `display_id` of its monitor, and its `Seat` sets its exact rectangle. Nothing calls `Window::resize` on it afterwards.
28. Nothing assumes the main window is visible. With the companion on it may be hidden, and the app quits only when no `Shell` window remains.
29. An image block holds no text and no marks. On a canvas it is the only block in its box and fills it, and on Pages it has its own width.
30. An image's file is written, synced, and in place before any edit names it. Only the clean-up at launch (`remove_unused_images`) deletes an image file, one no block names.
31. No image is decoded on the main thread, and at most `UPLOADS_PER_FRAME` images paint for the first time in one frame.

## Verification

Run every command from the repository root on Windows, in PowerShell 7.

### Unit and store tests

- `flumen-model` tests call `Library<Vec<Vec<Change>>>` and assert the state and the exact batches recorded.
- `flumen-store` tests use real SQLite files: round trips, coalescing, the deadline, batch atomicity, the commit tiers, failure and recovery, a second instance, the WAL checkpoints, and every migration against its fixture.
- `crates/flumen` tests cover layout, placement, the report line formats, the replay parser, the companion's geometry on both reference displays, the hotkey recorder and key map, and the single-instance claim.
- Some `crates/flumen` tests are `#[ignore]`. Four need the desktop: one shows a real toast, two open a real save dialog, and `companion_windows_seat_and_move_across_two_scales` seats and moves real windows on two displays at different scales. The rest are measurements or write files for a look.

### The replay format

`--replay <file>` feeds timed steps to the app's windows after the main window's first frame. Nothing goes through Windows, so a replay moves no real cursor and needs no foreground. While a replay runs, the real mouse reaches no handler in any window that draws `frame_start`, which the main window, the icon, and the bar all do. The file is a JSON list, and `at` is milliseconds after the replay starts. Steps that share an `at` run in one turn.

| Step | Runs in | Does |
|---|---|---|
| `key`, `text` | A window | A keystroke through GPUI's dispatch, or text through the input handler one character at a time |
| `hold`, `repeat`, `release` | A window | Press a key without releasing it, send it again as Windows does while a key is held, with GPUI's `is_held` set, and let it go |
| `action` | A window | Dispatch an action by name, such as `editor::SelectEraser` |
| `click`, `hover`, `scroll`, `wait` | A window | Act on a probe by name and `nth`. `click` takes `clicks`, and `scroll` takes `notches`. `wait` waits up to 2 s for the probe, and for its window to open and show |
| `blur` | A window | Take the focus from whatever has it |
| `advance` | App | Move the app's clock by a length such as `25m` or `-5m` |
| `stray` | Main window | Send a `move`, an `exit`, or a `bounds` change as the real pointer would, which the replay must ignore |
| `active` | Main window | `{"active": true}` tells the main window it came to the front, and `false` that it went behind another window, as switching windows does. Only its own state changes: it never takes the foreground. With `"by": "<probe>"` a click on that probe brings it there and lands before the window draws again |
| `close` | Main window | `{"close": "main"}` posts `WM_CLOSE` to the main window, as its Close button does, so the window's own close handler decides |
| `gone` | App | Wait up to 2 s until `main`, `icon`, or `popup` is destroyed or hidden |
| `os` | App | Stand for an event from Windows, which the app handles as the real source's event |
| `quit` | App | Quit the app |
| `down`, `move`, `up` | Editor | A pointer event at a page point, a character point, or a view point. `button` is `left` or `middle`, and `"ctrl": true` on a `down` holds `Ctrl`, as a `Ctrl+click` on a link does |
| `wheel`, `touchpad`, `pinch` | Editor | A wheel turn in notches with `shift`, `ctrl`, and `over`, a pan by exact pixels, or a pinch |
| `compose`, `commit` | Editor | Call the input handler as an IME does |
| `paste`, `drop`, `pick` | Editor | Offer images through the editor's one intake path, with no real clipboard or dialog. `paste` takes `image`, an encoded file pasted as an image of its format, `bitmap`, a BMP file handed over as GPUI hands a CF_DIB, or `files`, a list of paths as Explorer copies them. `drop` drops a list of files at `over`, a page, character, or view point. `pick` presses `bar-image` with the picker answered by its list of files |

- A window step goes to the window its `window` field names, `main`, `icon`, or `popup`, and to the main window without one. Each window registers its name when it opens. A step whose window is not open fails. So does a step whose window is open but hidden, because GPUI would dispatch to a hidden window and a check could pass by typing into a window nobody sees.
- A step that carries a key its kind does not read, such as a misspelt `windw`, is refused when the file is read, so it never runs somewhere the file did not mean. A script that keeps its own notes on a step leaves them out of the file it writes.
- `os` takes `hotkey`, `tray-click`, `tray-menu` with an `item` of `toggle`, `capture`, `open`, or `quit`, `click-away`, `drag-icon` with `by: [dx, dy]` in physical pixels, and `displays-changed`. `Float` installs the handler with `replay::on_os_step`. It asks the controller whether it would ignore the event, and sends the event when not. The step fails when the app ignored it, or, with `"expect": "ignored"`, when the app handled it. `drag-icon` moves the icon and then sends the `DragEnded` a real drag ends with, so it runs the same save path.
- `tray-menu` with `quit`, like `quit`, must be the last step.
- When the main window is destroyed, the replay ends at once and the app quits. A `gone main` among the steps left passes, and any other step left fails, so a replay that closes the app ends with `close`, then `gone main`. `gone` fails for a window that was never open in the run.
- Editor steps go to the editor that is open when they run. They wait up to 2 s for an editor and up to 10 s for its first measuring pass, and fail the replay when none appears. When the window opens on a Space, the replay starts once that editor's first measuring pass settles.
- The editor leaves its own mouse handlers out while a replay runs, so a window `click` reaches only elements with their own handlers. A click on document content uses the editor's `down` and `up` steps.
- An image step finishes once the add it started has stored its files and landed, or skipped them all, and fails the replay when that hasn't happened within 2 seconds or the model refused the add. Each add prints `image-intake added= landed= hashes= skipped= strip=`, the last being what the foot says.
- A step waits on a background timer, which Windows fires every 15.6 ms, so steps less than about 16 ms apart still run about 16 ms apart.
- Each step prints a line with the wall clock once it has run, so a script can time a kill. A failing step prints `replay step=<n> <kind> failed: <reason>` to stderr and the app exits with code 3. An unknown action fails the same way.

`crates/flumen/src/replay.rs` and `crates/flumen/src/editor/replay.rs` document every field.

### Probes

A probe is an element that registers where it painted under a name and an index, such as `task-check` 0, each frame while a replay runs. A probe belongs to the window that painted it, and so does the replay's pointer. A probe counts only where it is visible. A `click` or `hover` fails when something that blocks the mouse covers the probe's centre, and a `click` also fails when the probe's own listener did not hear the press. Probe names are string literals at each `probe(` and `register_probe(` call, or at the call that hands a name to one, such as `primary(`, `secondary(`, and `switch_row(`. `Control::probe` in `editor/line_control.rs`, and `Verb::probe` and `Setting::probes` in `focus_page.rs`, return the rest, and each toolbar button's probe is its `id` in the tables of `editor/toolbar.rs`, such as `bar-h1`. Search for those to list them.

### The Clock

`Clock` in `clock.rs` is the app's one reading of the time, the system clock plus an offset. `--clock-offset <ms>` sets the offset at launch, and a replay's `advance` step adds to it. The app prints `clock-offset=<ms>` on every quit, so a check that restarts passes the next launch that offset and both launches share one timeline. Lingers and the Undo button on the Tasks page run on real time, not on the `Clock`.

### Report flags

Each flag keeps values in memory and prints when the app quits. A snapshot is kept when it differs from the one before. A report can be larger than a pipe's buffer, so a script must read stdout while the app runs.

| Flag | Lines |
|---|---|
| `--report-pages` | `pages count= zoom= caret-page= view-page= anchor= head= starts=` per settled placement, then `shapes-after-settle=`. While the Space holds a card, also `cards snapshot= pieces=` and a `card-piece block= page= rows= top= bottom= divider= placeholder= letters=` line per card piece, each time they change. While it shows an image, `images snapshot= pieces=` and an `image-piece block= page= x= y= w= h= hash= paint=` line per image piece, each time they change, with `paint` one of `ready`, `waiting`, `missing`, or `undecodable`. From the first pick on, an `image-pick snapshot= block= w= h= resizing=` line each time the drawn pick changes. An `image-copied hash= format= bytes=` line per copy of an image, on either layout. A document never picked or copied prints neither, so `compare-pages.ps1`'s reports stay the same |
| `--report-ink` | `ink snapshot= strokes=`, an `ink-stroke seq= anchor= block= at= sheet= origin= bounds=` line per stroke, then `ink-paint frames= deferred= first= last=`. On a canvas also `canvas-paint` per run of frames drawn the same way |
| `--report-canvas` | `canvas snapshot= view= zoom= size= pointer= boxes= caret= picked= picked-strokes= ime= marked=`, with `canvas-box` and `canvas-stroke` lines when they change, and a `canvas-image box= block= w= h= hash= paint=` line under the snapshot each time an image's paint changes |
| `--report-focus` | One snapshot line per page that changed, each followed by its detail lines. `tasks` has `task-row` and `task-link`. `space-lines` has `line-mark`. `spaces-list` has `spaces-tag`, `spaces-row`, and `spaces-pick`. `space-tags` has `tag-pick`. `search` has `search-row` or `search-tag`, and a `search-latency-ms` line follows each answer. `inbox` has `capture`, `pick`, and `pick-more`. `linked` has `linked-task` and `linked-session`. `timer` has `timer-pick`. `focus-face` and `review` stand alone. `review` gives the open Space's card count and what the overlay shows: `closed`, `question`, `answer`, or `done`, with the question, the cards left, the Again count, and the total. `history` has `history-day`, `history-row`, and `history-link`. A `sound` or `toast` line is kept each time one would play. Snapshots carry `unix-ms` |
| `--report-float` | `float snapshot= main= icon= popup= tray= hotkey= hotkey-status=` after each event's effects ran, read from Windows, so a line cannot disagree with the screen. `float-icon snapshot= monitor= rect= dpi= offset=` for each place of the icon. `float-face snapshot= where= state= shown= ring=` for each change of what the icon or the bar drew. Then a `float-event kind=` line per handled event, a `float-capture outcome= text=` line per text the bar kept, with `saved`, `blank`, or `kept-as-draft`, a `float-foreground action= ok=` line per close of the bar before quit, with `returned`, `left`, or `none`, and a `float-ignored kind= why=` line per ignored event. Every line carries `unix-ms` |
| `--report-latency` | Stat lines of the form `<name> n= p50= p95= max=`: `edit-latency`, `editor-frame-ms`, `later-frame-ms`, `frame-gap-ms`, `scroll-frame-ms`, `scroll-gap-ms`, `zoom-frame-ms`, `zoom-gap-ms`, `prepare-ms`, `ink-ms`, `paint-ms`, `paint-ink-ms`, `paint-boxes-ms`, `fill-ms`, `highlight-ms`, `image-decode-ms`, `paint-images-ms`. Also `measure-all`, `zoom-steps`, `canvas-fill`, `canvas-unfilled`, `text-deferred`, and the `-worst` lines. Once an editor has shown an image, also `image-uploads frames= max-per-frame=`, the frames that painted an image for the first time and the most in one, and `image-decodes n= on-main=` |
| `--report-code` | `code snapshot= blocks=` each time the code blocks in view or their colours change, with a `code-block block= lang= classes=` line per block giving the bytes each class covers, and `code-picker block= query= rows=` while the language picker is open. Then `code-colored frames=`, the frames from opening the Space to every code block in view coloured |
| `--report-toolbar` | `toolbar snapshot= bar=`, `text` or `draw`, each time the editor toolbar draws differently, with a `toolbar-item id= lit= inert= tip=` line per button. A `toolbar-tip text= note=` line each time a tooltip's view draws a different tooltip than the last, with `note=-` unless the button is inert |

`edit-latency` runs from an input reaching the editor to the start of the frame after the one that drew it. `editor-frame-ms` is the editor's prepaint and paint, CPU only. The `-gap-ms` lines are intervals between consecutive frames, so they span scene submission, the GPU, and presentation. Frame-time rules are judged on the gap lines.

`--report-pdf` prints what the PDF pane drew and saved, which the PDF checks read.

Other launch flags are `--data-dir <path>`, `--exit-after-first-frame`, `--theme light|dark`, `--toolbar dock|ribbon`, `--language <code>`, `--tray`, `--clock-offset <ms>`, `--google-endpoint <link>`, `--google-task-calendar <name>`, `--no-activate`, `--no-companion`, `--hotkey-taken <hotkey>`, `--slow-loads <ms>`, `--windows-build <build>`, and `--window-size <w>x<h>`.

- `--window-size <w>x<h>`, such as `1040x716`, opens the main window at that size in logical pixels instead of 1040 by 680, so a check can give the editor the viewport an older build had. Each side must be a finite number at least the window's minimum, 640 by 420, and anything else makes the app print why and exit with code 2, as any bad flag does.

- `--no-activate` opens the window without taking the foreground, and no companion window takes it either. GPUI then draws the main window at about 30 frames a second, so timing runs must not use it.
- `--no-companion` runs with the companion off whatever the stored record says, and changes no setting. No icon appears, and closing the main window quits.
- `--hotkey-taken <hotkey>`, such as `Ctrl+Alt+N`, makes the pretended hotkey registration refuse that hotkey as taken, as Windows does when another app holds it. It can be given more than once.
- `--windows-build <build>`, such as `19045`, makes a replay look as it does on that build of Windows: the fonts, the line along the top, and the companion's tint. The app prints `window-look build= font= blur=` when it quits. Without `--replay` it is refused.
- When Direct3D can't start, the app shows a message box with the reason and exits with code 1. Under `--replay`, `--exit-after-first-frame`, `--tray`, or `--no-activate` it prints the reason to stderr and shows no box.
- Under `--replay` and `--exit-after-first-frame` the tray icon and the hotkey are recorded and never registered with Windows.

The examples in `crates/flumen-store/examples/` support the checks. `seed` fills a data folder with a generated document, canvas, tasks, or Inbox, and `seed --cards <n>` makes a Pages Space with n cards among paragraphs and one code block with real lines of each language. `dump` and the reports print a card as `card` and a code block as `code:<key>`. `seed --tasks` takes today's date in UTC, so near midnight its "today" can be a day off the app's local date. `dump` prints every document in a canonical form that compares with a plain diff. After the prefs it prints `companion on|off icon shown|hidden hotkey <hotkey>` when the record differs from a new file's, and one `icon-place "<monitor>" <x>,<y>` line per stored place, by monitor, the latest ending in `last`. Fresh data prints neither. `seed --images <n>` stores n generated files through `ImageStore::put` and adds them through `Edit::AddImages`, as the app would, to a Pages Space "Images", one per line after a paragraph each, and a canvas "Image board", a grid of five columns. The files cycle through seven kinds, from a 640 by 480 PNG to a 4,000 by 3,000 JPEG, a two-frame GIF, and a WebP. `seed --image-files <folder>` writes six sample images and a text file there and prints each image's path and SHA-256. `dump` prints an image as `image <first 12 hex digits> <w>x<h> own=<width>` on Pages and `box` on a canvas. `check_db` opens a folder read-only and prints `integrity=ok foreign-key-problems=0 task-problems=0`. When an image block's file is missing it adds ` missing-images=<n>`, names each hash on stderr, and exits with code 1. The field is absent otherwise, because every script compares the clean line exactly. `fixture <data-dir> <version>` writes a data folder at an older schema version from the shipped fixture, so a check can open data from before a migration. `stage_restore` readies a restore without starting the app, and `search_latency` times the search.

### The check scripts

| Script | Purpose | Input |
|---|---|---|
| `scripts/gates.ps1` | Runs the standing gates a change needs side by side, or every one with `-All`. See "Standing gates" | None |
| `scripts/check-gates.ps1` | Checks `gates.ps1` itself: which gates a change selects, and that every gate run gets a data folder of its own | Stand-in gates, no app |
| `scripts/check.ps1` | Fetches PDFium, then `cargo fmt --check`, clippy with `-D warnings`, every test except the kill tests, and the release build | None |
| `scripts/check-crash.ps1` | The kill tests of the crash suite, which `cargo test` skips | None |
| `scripts/check-kills.ps1` | Kills the running app at random points in a replay that keeps editing, then checks the folder opens clean, dumps whole, and reopens; every 10th run also kills a pending restore's swap | Replay |
| `scripts/check-save-fail.ps1` | Quitting, closing, restoring, and a Windows session end while saves fail ask first, and nothing typed is lost without a yes | Replay |
| `scripts/check-backup.ps1` | Backup and restore through Settings: the zip's contents, a cancelled restore, a restore and restart, the old data kept aside, and a zip from another app refused | Replay |
| `scripts/check-slice.ps1` | One path from an empty folder: write, draw, track a line, link a task, run a Pomodoro, restart | Replay |
| `scripts/check-notes.ps1` | The notes bar and scratch notes on the main path: a start on Home, names from the first line, sort and filters, `Ctrl+1`, rename, and an empty scratch note going when its tab closes | Replay |
| `scripts/check-tabs.ps1` | Tabs and the two panes: opening, moving, closing, and bringing back tabs, the new tab page, Home after the last tab and every way off it, Split, moving the keys between panes, tab drags, and a note page's zoom | Replay |
| `scripts/check-picks.ps1` | Picking several rows in the notes bar with `Ctrl` and `Shift` as a hand does, Delete and Undo of the picks, a folder deleted after its question, and rename in place. Not a gate | Replay |
| `scripts/check-tags.ps1` | Tags in the notes bar: the tag picker, the star, chips narrowing with AND, Starred and Clear, rename, merge, colour, delete, the Trash keeping tags, and a restart | Replay |
| `scripts/check-search.ps1` | The `Ctrl+K` search from a note, Tasks, and the editor, where each kind of hit lands, `#tag` queries, and the latency on 1,000 Spaces | Replay, plus a library `seed --library 1000` generates |
| `scripts/check-ink.ps1` | The pen on the seeded 20-page document: anchoring, erasers, lasso, undo, a reopen, and a kill | Replay |
| `scripts/check-canvas.ps1` | Moving around a canvas, placing and editing text on it, and drawing on it | Replay |
| `scripts/check-connections.ps1` | Boxes and connectors on the main path: a drag from a handle, the menu it opens, connections kept through moves and edits, keys, delete and undo, and a restart | Replay |
| `scripts/check-drawing.ps1` | The drawing tools on the main path: shapes, the settings panel, attached arrows, duplicate, group, delete, undo, a restart, the drawing export, and a shape on a note page | Replay |
| `scripts/check-cards.ps1` | Flashcards in the editor: `?? `, `Enter` between question and answer, the letters and placeholders, undo of the shortcut, a card across a page break, a card on a canvas, and a restart | Replay |
| `scripts/check-card-faces.ps1` | Card faces: the question with its Show answer band, flipping, writing in a card again, Study with every card, a face in a box on a note space, and a restart | Replay |
| `scripts/check-review.ps1` | Reviewing a note's cards to the end by keys and clicks, Again cards coming back, the end screen, Review again, and the keys while the review is open | Replay, plus `seed --cards 10` |
| `scripts/check-code.ps1` | Code blocks: each language's colours, picking a language by click and by typing, undo of a pick, a restart, and a code block on a canvas | Replay |
| `scripts/check-toolbar.ps1` | The editor's toolbar, by clicking every button: block and mark buttons, the draw tools, the keys staying with the editor, inert buttons, and every tooltip | Replay |
| `scripts/check-images.ps1` | Images: paste, drop, and pick on Pages and a canvas, how each file is stored, then each section in `scripts/images/` | Replay, plus `seed --image-files` and `seed --images 8`. `-Only <name>` runs the parts whose name holds it |
| `scripts/check-pdfs.ps1` | PDFs on the main path: a linked and a kept PDF, scroll, zoom, select and copy, find, search, tags and star, Locate after a move, the Trash, and a restart; then the page number, going to a page, the scrollbar and the number's label while the bar is away, in a 300-page PDF | Replay |
| `scripts/check-pdf-notes.ps1` | Annotating PDFs: pen, highlighter, shapes, erasing, text marks, a typed note, and Save writing each mark into the file as a standard annotation | Replay |
| `scripts/check-pdf-autoscroll.ps1` | The middle button on a PDF only autoscrolls, never pans. Not a gate | Replay |
| `scripts/check-export.ps1` | Exporting a note page and a note space as Markdown from a row's menu, every picture they link, and the app staying responsive during an export | Replay |
| `scripts/check-restart.ps1` | A long note, a note space and a PDF with marks: edited, undone and redone, exported, then stored and exported the same after a restart, with Vim mode off and on | Replay |
| `scripts/check-tasks.ps1` | The Tasks page: adding, completing, due dates and the three views, renaming, links, delete and Undo, promotion on both layouts, the mirror both ways, and a restart | Replay |
| `scripts/check-repeats.ps1` | Task estimates and repeats: time worked, the next date, skips, changes, refused repeats, and a restart | Replay |
| `scripts/check-focus.ps1` | The Focus page and the timer: every mode and transition, the title, the chime, the history, restarts, a clock moved back, a minimized window, and a frozen process | Replay, plus about a minute of real time |
| `scripts/check-sessions.ps1` | Focus sessions on the main path: a countdown on two tasks, the session's notes, a restart, the end bringing the earlier tabs back, and the time split between the tasks | Replay |
| `scripts/check-calendars.ps1` | `.ics` calendars from a local server: subscribing in Settings, events in Today, Upcoming, and the Focus page, refreshes, a server that is down, and a restart | Replay and a local server on 127.0.0.1 |
| `scripts/check-google.ps1` | The sync with the real Google Calendar. Opt-in, and never run by `gates.ps1` | A test sign-in in `FLUMEN_GOOGLE_TEST_REFRESH_TOKEN` |
| `scripts/check-float.ps1` | The floating companion, one section per file in `scripts/float/`: the icon, the tray, the bar and its keys, the settings, and places per monitor | Replay, plus one real second launch. `-Only <name>` runs one section. A check that needs a second monitor prints NOT RUN on a PC with one, and `-TwoMonitors` makes that a failure |
| `scripts/check-float-real.ps1` | The companion with everything real: the global hotkey, the tray icon, the foreground rules, and real clicks and a drag on the icon | Real keyboard and mouse |
| `scripts/check-keyboard.ps1` | Every page and every pointer action reachable from the keyboard, as listed in `scripts/keyboard/inventory.psd1` | Replay, key steps only |
| `scripts/check-a11y.ps1` | What a screen reader hears at each stop in `scripts/a11y/checks.psd1`, read from the running app's UI Automation tree | Replay and a UI Automation client |
| `scripts/check-replay.ps1` | The replay steps that reach past one window: `close` then `gone main`, steps after the window is gone, `os` with and without `expect`, hidden and missing windows, and a key a step does not read | Replay |
| `scripts/check-installer.ps1` | The setup exe: the update of a running earlier release, in the folder the person chose and with their note kept, a silent per-user install, the installed exe on empty data, a reinstall over a running app, and an uninstall that keeps the data | Replay, plus Inno Setup 6.3 or newer |
| `scripts/compare-pages.ps1` | Pages behaves as it did in the first public release, by identical reports and dumps | Replay |
| `scripts/check-pages.ps1` | Drives the Pages editor end to end on the seeded 20-page document: Markdown shortcuts, marks, cut and paste, undo and redo, a reopen compared by screenshot, and a kill while typing | Real keyboard and mouse |
| `scripts/check-paging.ps1` | Page breaks after a reopen, a resize, and a theme change, and the caret and selection across a break | Real keyboard, mouse, and wheel |
| `scripts/measure-typing.ps1` | Typing latency on the seeded document | Real keyboard and mouse |
| `scripts/measure-ink.ps1` | Frame time with ink, against a baseline build | Real wheel. `-DryRun` uses a replay and proves only that the cases run |
| `scripts/measure-canvas.ps1` | Panning and zooming a canvas | Real wheel. `-DryRun` as above |
| `scripts/measure-images.ps1` | Scrolling and panning a note of images, against the seeded 20-page document on the same build | Replay wheel turns in an active window. `-RealWheel` sends the real wheel. `-DryRun` proves only that each scroll reaches its far end and comes back |
| `scripts/measure-pdfs.ps1` | Opening and scrolling a 300-page PDF, and what linking 20 PDFs adds to the data folder | Replay, on a quiet PC |
| `scripts/measure-connections.ps1` | The editor's work per frame while dragging a box that holds 20 of 300 connections | Replay |
| `scripts/measure-drawing.ps1` | The editor's work per frame while panning a note space of 2,000 hand-drawn shapes | Replay |
| `scripts/measure-startup.ps1` | Launch to first frame, idle CPU, and memory of the executable given as `-Exe` | None. `-ExtraArgs` must hold `--data-dir`, and may hold `--no-activate` to leave the foreground alone |
| `scripts/build-installer.ps1` | Builds the release exe and the per-user setup exe, with its checksums and third-party notices | Inno Setup 6.3 or newer and `cargo-about` |
| `scripts/fetch-pdfium.ps1` | Fetches the pinned PDFium build into `target\pdfium` once, refusing a download whose SHA-256 differs | None |
| `scripts/fetch-pdfium.sh` | The same on a Mac, into the same folder | None |
| `scripts/build-mac-app.sh` | Builds `Flumen.app` and a disk image of it on a Mac, with its checksum and third-party notices | Xcode's command line tools and `cargo-about` |
| `scripts/third-party-notices.ps1` | Writes the license notices of the Rust libraries in `flumen.exe` and the `flumen` command with `cargo about` | `cargo-about` |
| `scripts/win.ps1` | Helpers, dot-sourced, to drive and capture one native window | None |
| `scripts/notes-bar.ps1` | Helpers, dot-sourced, to click notes bar rows by the note they must hold | None |

The folders hold what the scripts read: `scripts/float/` and `scripts/images/` are the sections of `check-float.ps1` and `check-images.ps1`, run in name order; `scripts/keyboard/inventory.psd1` and `scripts/a11y/checks.psd1` are the lists `check-keyboard.ps1` and `check-a11y.ps1` walk; `scripts/v1-data/` is a small Rust program that fills a Focus 1.0 data folder through 1.0's own code, for the upgrade test; and `scripts/release-data/` is one that fills a folder with every kind of content through a public release's own code, and backs it up. `crates/flumen-store/tests/release_data.rs` opens that folder and that backup and compares every table row by row, and every picture and PDF, with what the release left. Migrations change tables on purpose, so a migration that adds or changes one says so there.

- A replay script passes `--no-activate` and sends no input through Windows, so it can run while someone uses the PC.
- Every script that launches the app passes `--no-companion`, except `check-float.ps1`, `check-float-real.ps1`, and `check-installer.ps1`, which turns the icon off at once to hide the window to the tray, and the companion's walk in `check-a11y.ps1`. Seven scripts end the app with `WM_CLOSE` or `Alt+F4`, which would only hide the window with the companion on, and no other check should put an icon on the screen of a PC in use. `measure-startup.ps1 -BeforeCompanion` leaves it out, for a build older than the flag.
- `check-float.ps1` puts a real topmost icon on the screen and hides and shows a real main window. Every launch in it but one passes `--no-activate` and runs a replay, so it takes no foreground and registers no tray icon or hotkey. The other is a second process on a folder a replay already runs on, which only wakes the first and exits. Each run uses its own data folder, named after the process, because two runs on one folder would be each other's second launch.
- A real-input script takes the foreground and sends keys through `scripts/win.ps1`. Nobody may use the mouse or keyboard while it runs. Every input function in `win.ps1` refuses to send unless the Flumen window is the foreground window.
- The measure scripts in timing mode need a quiet PC and an active window.
- `scripts/win.ps1` holds the shared helpers: window lookup, `PrintWindow` captures, guarded input, `Resize-Window`, and the monitors as Windows describes them. `[FlumenWin]::WindowsOf` leaves out tool windows, such as the icon and the bar, so a lookup of the main window never returns one. `[FlumenWin]::ToolWindowsOf` and `Wait-Window -Tool` find them.

### The crash suite checks what the store committed

`crates/flumen-store/tests/crash.rs` runs six kill tests. Each spawns a child that works through `Library<Writer>`, kills it 100 times, and checks the file after each kill. The children write Spaces, typed text, canvas boxes and ink, tasks with a running timer, captures that are moved and deleted, and notes with text, tables, callouts, ink, and history. A child reports each verb with the value of `Writer::batches_sent` when the verb returned. A thread in the child reports each rise of `Writer::batches_committed`.

The parent kills by the child's progress, not by its own clock. For three kills in four it draws N, from 1 to 50 verbs (2 to 100 for captures, two verbs each), waits until the child reports that the store committed its Nth verb, and then waits up to 150 ms more, longer than one autosave cycle. The kill then lands anywhere in the cycle: between a verb and its commit, during a commit, or between a commit and the child's report of it. The fourth kill waits for no verb and up to 50 ms, so it lands before the child's first commit. A slow child is killed as far into its work as a fast one. A child that gets nowhere in 30 seconds fails its test with a message saying it made no progress. The draws come from a fixed seed per test.

After each kill, `integrity_check` must be `ok`, nothing may be half applied, and earlier commits must still be there. Every verb whose batch the store reported committed must be in the file. For every test but the captures, what is stored must be a prefix of what was reported. For captures, each must be whole, and a moved one must be in exactly one of the Inbox and its target. None of these rules reads a clock. Each test also requires its children to do a minimum of work, which the kills' draws reach without counting the extra wait.

The autosave window is checked as a statistic. The child's thread times each verb, on the child's own monotonic clock, from its return to the moment it sees the verb's batch committed. Over a test's 100 kills, the median wait must be within the window and the 95th percentile within twice the window. The capture test applies the same check to its captures alone, with bounds of 25 ms and 50 ms, and that is the test of `commit_now` under a kill. One late commit moves neither number. A deadline that steady typing moves, or a commit that never comes, leaves the children with no committed batches and fails the test.

The six kill tests take about 30 seconds side by side, so they are marked `#[ignore]`, and `cargo test` and `scripts/check.ps1` skip them. `scripts/check-crash.ps1` runs them, prints each test's median, 95th percentile, and worst wait, and how many of its kills cut off verbs the store had not yet committed and how many came before the first commit. It fails unless all six ran. It can run beside other work.

### Standing gates

Every change keeps the standing gates green.

`scripts/gates.ps1` runs them. The table at its top is the one list of standing gates, with each gate's script and arguments, the paths it covers, and how it runs.

- With no switch, it runs the gates a change needs. Those are the gates whose paths match a file that differs from the merge base with `origin/main`, committed or not.
- A path most of the app depends on selects every gate, and so does a path no gate lists. The model, the store, `main.rs`, `shell.rs`, `replay.rs`, the reports, and `scripts/win.ps1` are such paths.
- `check.ps1` runs for any change outside `docs/` and the Markdown files. A change to those alone runs no gate, because no check reads Markdown.
- Files only a Mac compiles, `platform/macos/` and `vendor/gpui-pre-apple`, and those that pack the app there, `installer/mac/`, `scripts/build-mac-app.sh` and its workflow, select `check.ps1` alone. A shared file changed with them still selects its own gates.
- `-List` prints the gates a change needs and the first path that picked each, and runs nothing. `-Only <names>` runs the named gates. `-All` runs every gate, for the lead's run at the end of a phase and after a change to the toolchain.

`check.ps1` runs first and alone, because it builds the binaries the others launch, and a failure stops the run. The gates marked `beside` then run at most `-Parallel` at a time, 6 by default, the longest first. A replay gate takes no foreground and sends no input, and the runner gives each gate a data folder of this run's own, so gates run beside each other and two checkouts can run the same gate at once. The crash suite runs beside them too. A gate marked `alone` runs last, with nothing beside it; `check-kills` and `check-installer`, which builds the installer's own exe in the place of the one the others run, are marked so. Every gate that builds uses the same `cargo build` selection, `-p flumen -p flumen-store --bins --examples`, because another selection relinks `flumen.exe` with other features and rewrites the executable the other gates run. Each gate's output goes to its own log in a temporary folder. For a failed gate the summary prints its `FAIL` lines and the path of its log.

A gate that fails beside others runs once more, alone, after them. If it passes alone, the run still passes, and the summary says `PASSED ALONE AFTER FAILING BESIDE OTHERS` with both logs. That gate is load-sensitive, and its check needs a fix or the gate needs `alone`. A gate that fails alone fails the run.

`flumen-v1.0.0` is the release Pages is compared against, and `compare-pages.ps1`'s default. The script builds it in a separate worktree, which it removes, and keeps the build in `target\compare-pages` for the next run. It runs the same replay on both builds and requires identical reports and dumps. `check-installer.ps1` updates from the setup of `flumen-v1.0.3`. A clone without the release tags can't run the two: `gates.ps1` says so before it starts any gate, and `git fetch --tags` gets them.

`check-pages.ps1`, `check-paging.ps1`, `check-float-real.ps1`, and the measure scripts are not standing gates, because they need the real mouse and keyboard, or for `measure-images.ps1` the foreground on a quiet PC. `scripts/gates.ps1` never runs them, and `-List` names each one whose paths a change touches as needing a session at the PC. Run them in a session at the PC after a change to the editor's input, layout, or painting, or for `check-float-real.ps1`, to the companion's input or foreground. `check-picks.ps1`, `check-pdf-autoscroll.ps1`, and `check-google.ps1` aren't in the gate table either; run them by hand.

## Performance baselines

These numbers are a record: they were measured from 11 to 16 November 2026 on the builds that became Focus 1.0, before tabs, the notes bar, and PDFs, on one PC with release builds. Later work can be compared against them, on the same PC, in alternating rounds. Where a row compares two builds, it names each by what it added.

**The reference PC.** AMD Ryzen 7 8845HS (8 cores, 16 threads), 31 GB RAM, Radeon 780M and GeForce RTX 4060 Laptop GPUs, Windows 11 Pro 10.0.26200 on the Balanced power plan, Rust 1.97.1 with the MSVC toolchain. Display A is 1920 by 1080 at 100% and 144 Hz, a 6.9 ms frame interval. Display B is the laptop panel, 1536 by 864 at 125%.

| What | Baseline | Display | How it was measured |
|---|---|---|---|
| Empty GPUI window, launch to first frame | Median 156 ms, range 152 to 792 ms | A | `measure-startup.ps1 -Exe target/release/a-window.exe -ExtraArgs @('--data-dir', <a scratch folder>)`, 9 runs |
| Empty GPUI window, idle CPU and memory | 6 to 10 ms of CPU a second, 58 MB working set | A | The same script, 20 s idle |
| App idle CPU | The budget is within 2x of the empty window's 6 to 10 ms of CPU a second, which is under 1% of one core | A | The empty window's idle measurement in the row above |
| App working set, main window shown and hidden | 89.1 to 89.2 MB with the window shown, and the same after 10 s hidden. An empty GPUI window measured 70.8 MB on 2026-11-12 | A | The seeded 20-page document open, the working set read shown and then hidden, 3 runs |
| App launch to first frame, empty data | Median 144.8 and 148.9 ms. The budget is 250 ms | A | `measure-startup.ps1`, 7 runs a round, 2 rounds |
| App launch to first frame, 20-page document open | Median 158.9 to 159.8 ms | A | `measure-startup.ps1`, 7 runs a round, 3 rounds |
| App `main` to first frame, fresh data | Median 162.5 to 181.8 ms | B | `measure-startup.ps1` with `--no-activate`, 9 launches a round, 5 rounds |
| Shaping the 20-page document cold, all 200 blocks | 81.0 to 84.8 ms | A | A one-off build that shaped every block on open, 6 runs |
| Keypress to next frame | The budget is 2 frames or less at p95. The text spike measured 13.0 ms at p95 at 144 Hz | A | `target/release/b-text.exe`, 262 edits. `Ctrl+Shift+P` prints the latency stats |
| Typing latency on the 20-page document | p50 2.00 to 2.24 ms, p95 4.93 to 5.20 ms | A | `measure-typing.ps1`, 300 inputs at 40 ms, 5 runs, `edit-latency` |
| Editor work per typing frame | p50 0.66 to 0.76 ms | A | The same runs, `editor-frame-ms` |
| One keystroke's commit | p50 21.3 µs, p99 109.8 µs. The budget is 1 ms at p99 | n/a | A store test timing 1,000 keystroke batches |
| An Inbox capture, from the call to committed | p50 54 to 78 µs, p99 171 to 459 µs | n/a | A store test making 200 captures, 5 runs |
| Newest text lost by a kill while typing | Median 101.8 ms, worst 137.9 ms | n/a | The typing crash test, 40 runs of 100 kills |
| Scrolling a page of ink | The budget is the refresh floor at p50 for 1,000 visible simplified strokes. The ink spike measured 6.90 ms at p50 for 1,000 strokes of 10 points | A | `target/release/c-ink.exe --bench`, one run of 120 to 600 frames |
| Scrolling a Pages document with 10,000 strokes | Frame interval p50 6.92 ms, p95 7.89 ms. The target is the ink spike's 6.93 and 9.30 ms | A | `measure-ink.ps1 -Runs 5`, `scroll-gap-ms` |
| Scrolling one sheet with 2,000 strokes | Worst frame interval 13.94 to 15.49 ms, always the first scroll frame. The rule is every frame after the opening one under 16 ms | A | `measure-ink.ps1 -Runs 5`, largest `scroll-gap-ms` |
| Panning a canvas of 200 boxes and 10,000 strokes | Frame interval p50 6.91 ms, p95 7.61 ms | A | `measure-canvas.ps1 -Runs 5`, sparse pan, `scroll-gap-ms` |
| Panning 2,000 strokes in one screen at 100% | p50 6.96 ms, p95 8.96 ms, worst 12.90 ms. The rule is under 16 ms | A | `measure-canvas.ps1 -Runs 5`, dense pan |
| Zooming fast from 400% to 10.5% and back | Worst frame interval 9.15 ms sparse, 14.10 ms dense. The rule is under 16 ms | A | `measure-canvas.ps1 -Runs 5`, largest `zoom-gap-ms` |
| A canvas view filling in after a zoom step | Slowest 57.31 ms sparse, 123.39 ms dense. The rule is 250 ms | A | `measure-canvas.ps1 -Runs 5`, `fill-ms` |
| Loading 10,000 tasks, 10,000 sessions, and 20,000 links | Median 20.6 to 23.8 ms, against 3.7 to 4.0 ms for an empty file. `Library::open` then takes 7.6 to 14.0 ms | n/a | A store test, 7 opens, 3 invocations |
| Loading an Inbox of 1,000 captures | Median 5.8 and 5.9 ms, against 3.4 and 3.5 ms empty | n/a | A temporary test timing `start(..).wait()`, 21 opens a folder |
| The first capture after the file opens, to committed | 0.12 to 0.30 ms, against 0.34 to 0.42 ms on the build before tags and search | n/a | A temporary store test, 5 fresh files |
| `Writer::search` on 1,000 Spaces, send to reply | p50 and p95: 1 character 0.94 and 1.76 ms, 2 characters 0.50 and 6.27 ms, 3 characters 2.86 and 6.14 ms, 5 or more 4.46 and 6.64 ms, two words 4.79 and 7.11 ms | n/a | `seed --library 1000`, then the `search_latency` example, 100 rounds |
| `Ctrl+K`, keystroke to the frame after its results are drawn, 1,000 Spaces | p50 39.9 to 45.3 ms, p95 42.8 to 54.8 ms, worst 57.5 ms across the query classes. The store's reply is 2.1 to 8.8 ms of it at p50. The rest is frame waits at the 30 frames a second a window without the foreground draws | A | `check-search.ps1`, `search-latency-ms`, with `--no-activate`, 24 to 36 queries a class |
| `#tag` search on 1,000 Spaces, send to reply | p50 and p95: one tag 0.18 and 0.35 ms (every carrier, 62 on average), a tag and a word 5.27 and 7.01 ms, two tags 0.18 and 0.36 ms | n/a | `search_latency`, 50 to 100 rounds |
| The Spaces page on 1,000 Spaces, one render | Median 344 µs | A | A temporary timer around `SpacesPage::render`, 96 frames, 5 runs |
| SQLite, 10,000 strokes in one transaction | Save 50.4 ms, load 10.7 ms, 6.7 MB | n/a | `target/release/f-storage.exe`, median of 5 rounds |
| App `main` to first frame, the build with cards and code blocks against the one with tags and search, same day | Empty data: medians 227, 223, and 260 ms against 242, 235, and 238 ms. The 20-page document: 273, 235, and 259 ms against 242, 265, and 256 ms. No difference beyond the order of the rounds. Both builds were slower than the rows above that day | A | `measure-startup.ps1` with `--no-activate`, 7 launches a build a round, 3 alternating rounds |
| The build that survives 1,000 kills against the one that first added backup and export, same day | No difference past the run-to-run spread on any metric. Medians, the earlier build then the later: `main` to first frame 171 and 155 ms on empty data, 160 and 170 ms on the 20-page document, one run past 430 ms on each side. Working set 94.4 and 94.4 MB, idle CPU 2.3 and 9.4 ms a second, each side's runs spread from about 1 to 25. Typing p50 2.51 and 2.46 ms, p95 5.46 and 5.54 ms. 10,000 strokes scrolled at p50 6.93 and 6.94 ms. Dense sheet worst 13.55 and 13.20 ms. Canvas pan p50 6.92 and 6.93 ms sparse, worst 13.48 and 13.16 ms dense. `Writer::search` p50 within 0.1 ms in every class. Quitting after the first frame took 7 ms longer on the later build, and as long for the earlier build's exe copied into the later build's folder, so the folder, not the code | A | The measure scripts' cases, each build launched in turn per case, 3 runs a side for typing, ink, canvas, and idle, 5 for startup, memory, and search. A run beside another agent's build was redone |
| Working set with code highlighted | 82.6 MB private with the seeded Space of 14 code blocks open, against 82.0 MB on empty data and 94.4 MB with the 20-page document | A | `measure-startup.ps1` after 15 s idle, 3 runs, the build with cards and code blocks |
| `flumen.exe` size | 44.5 MB, against 17.1 MB before the tree-sitter grammars | n/a | The release build |
| Scrolling 50 images on Pages top to bottom and back, replay-driven | Frame interval p50 14.06 to 14.15 ms, p95 21.11 to 21.17 ms, worst 577 to 898 ms. The editor's CPU in a scroll frame is p50 0.07 to 0.09 ms. The 20-page document the same day: worst 352 to 908 ms on the build with images and 666 to 1,021 ms on the build before it. The 16 ms rule is not judged by these runs | A | `measure-images.ps1 -Runs 3`, with CPU load 0 to 15% before each run of the build with images. The build before it had three runs that began at 8, 57, and 100%, and the one at 8% still had a 666 ms gap. See the notes below the table |
| Panning the 50-image canvas round its edge | Frame interval p50 14.12 to 14.21 ms, worst 460 to 1,140 ms, the editor's CPU p50 0.05 to 0.06 ms | A | The same runs |
| Image paint, decode, and upload | `paint-images-ms` p95 0.19 to 0.23 ms on Pages and 0.46 to 0.56 ms on the canvas. Worst 1.5 to 36 ms, and 871 ms once, inside GPUI's atlas upload. `image-decode-ms` p50 10.0 to 10.7 ms, p95 111 to 116 ms, worst 114 to 129 ms. At most 1 upload a frame and no decode on the main thread in every run | A | The same runs |
| Scrolling 50 images on Pages and panning them on a canvas, real wheel | Pages: frame interval p50 6.96 to 7.00 ms, p95 8.17 to 8.27 ms, worst 402 to 782 ms, one to three such gaps a run. Canvas: p50 7.00 to 7.11 ms, worst 8.89 to 9.39 ms, under the rule in every run. The 20-page document: worst 8.85 to 791 ms on the build with images, 471 ms on the build before it. Pages kept stalling with copies capped at 1,024 pixels (worst 679 ms) and with no eviction (250 and 554 ms), and the frame after each stall cost the editor under 1.2 ms | A | `measure-images.ps1 -RealWheel -Runs 3`, the PC idle for 10 minutes and CPU load 4 to 25% before each run, and single runs of the variants and of the build before images |
| Working set with 50 images | 90.5 to 96.5 MB once "Images" opens, 101.9 to 103.7 MB once "Image board" opens, against 90.6 to 93.2 MB for the 20-page document. 401 to 415 MB after scrolling past every image, and 366 to 368 MB after the canvas pan | A | The process's working set read during the same runs |
| Highlighting one code block | p50 0.24 ms, worst 0.43 ms, per seeded block warm. A block costs 0.55 to 0.7 ms per KiB, and Python, the slowest, crosses 8 ms at about 12.6 KiB, which sets the 12 KiB cap | n/a | `highlight-ms` under `--report-latency`, and a release timing of `highlight::spans` from 4 to 256 KB, median of 7 |

- The seeded 20-page document (`seed --document 20`, 200 blocks, about 61,000 characters) fills 32 A4 sheets.
- Typing latency and the frame intervals sit on the display's refresh. They show that frames kept up, and the `-frame-ms` lines show how much time was spare.
- Launch times vary from day to day on this PC by more than any change measured so far. Compare two builds in alternating rounds on the same day.
- The dense sheet's margin under 16 ms is thin.
- `measure-images.ps1` turns the wheel by replay, about 64 times a second because of the 15.6 ms timer, so at 144 Hz a frame that keeps up comes two or three vsyncs after the last. Its p50 of 14.1 ms is that pacing, not the app. Its worst gaps came in two kinds, in both builds and with or without images. Some frames spent 300 to 900 ms inside the editor's paint, in the GPUI calls that paint an image or text, which upload to GPUI's atlas. In other gaps the editor's own work was under 1 ms and the time went elsewhere, after the paint or before the next turn. Which of GPUI's draw, the present, or the replay's timer held them was not traced. The ink and canvas rows above, measured with the real wheel on earlier days, showed no such frames.

## Known limits

**Platform and input**

- GPUI on Windows reports a pen as a mouse, with no pressure or tilt. A pen draws only in draw mode. No real pen was tried.
- The Japanese IME was tried by hand. Chinese and Korean IMEs were not. An IME composition that crosses a page break has a bounding box that spans the gap.
- A real touchpad pan and pinch were not tried. Replays cover both.
- `` Ctrl+` `` maps to a key that is not backtick on every keyboard layout.
- GPUI shows a new cursor at the next mouse move, so a cursor that depends on a repaint lags while the pointer is still.
- Idle CPU does not drop while the window is minimized.
- Ink stays pointer-only.
- The Focus history builds lines only for the range in view, so `Tab` stops at the last session drawn.
- The companion's bar was not walked by `check-keyboard.ps1`, which runs with `--no-companion`. `check-float.ps1` covers the bar's captures, its timer, and its keys.

**Screen readers**

Every control a key or the pointer reaches has a role, a name, and its state, and UI Automation reports the control `Tab` reaches as focused. What a screen reader user can't hear or do:

- Text that isn't a control is silent, apart from the page names and the notices drawn with `ui::says`, such as a failed save, a finished backup, and Tasks' status line. GPUI gives a plain string no node, so the timer's face, the Focus history's day lines, and the restore dialog's details aren't read.
- Only those notices, and a few statuses such as the box `Ctrl+L` aims at, are announced on their own. The timer's face reaching zero and a review's next card wait to be found.
- The editor and the text fields give their text as one value: the field's text, or the block the caret is in. GPUI builds a text range only from text runs an element adds itself, and Flumen adds none yet, so a screen reader can't read by character or word at the caret, hear the selection, or read the blocks around the caret's.
- Moving through search results or a picker with the arrows isn't announced, because the keys stay in the field. GPUI reports a picked row as focused only when it sits inside the focused element, and the list sits beside the field. Each row reports whether it is picked.
- A canvas's boxes and ink have no nodes. Picking a box with `Tab` makes its text the editor's value, and a drawing has no text.
- Dialogs aren't modal to a screen reader: GPUI has no setter for it, so its browse mode can leave a popover.
- AccessKit reports focus only while the window is active, so `check-a11y.ps1` posts `WM_ACTIVATE` to the window rather than take the foreground. Narrator itself was not run.

**Editor**

- Text formatting is the block kinds and the five marks: bold, italic, code, highlight, and strike.
- The model works on char boundaries. A selection can split a grapheme, though the arrow keys and `Backspace` move by grapheme.
- One huge block is unbounded. It is cloned per undo step, reshaped per keystroke, and shaped in one go, which can take more than a frame.
- A big paste above the view pulls the view up to the first pasted block until it is measured.
- A frame that lands on text never painted before can run over 16 ms, because GPUI rasterizes each glyph the first time it is drawn at a size. The raster budget bounds this for rows, not for one row with many new glyphs.
- At the minimum window the Pages zoom is 0.45, which draws body text at 7.2 px.
- One editor per Space at a time. Two views that edit one Space are undefined.
- Undo history is lost on restart.

**Cards and code**

- Highlight and strike don't show on card faces, in Study, or in PNG and SVG export, and a Flashcards (TSV) export drops them.
- HTML's `<script>` and `<style>` contents are not highlighted, because no injections are loaded.
- The language label paints over the end of a code block's first line when that line reaches it.
- Rust's grammar calls numbers constants, so they take the constant colour.
- A code block over 12 KiB paints plain.
- The tree-sitter grammars add about 27 MiB to `flumen.exe`, mostly parse tables that load only when a language is used.

**Ink**

- A circled word that wraps onto two rows keeps the circle with the character nearest its centre.
- A stroke on Pages is clipped to the sheet it started on.
- Deleting text leaves its ink at the deletion point, where it can sit over other words.
- The colour and width keys set what the pen draws next. Picked ink is restyled in the settings panel.
- The vertex budget is an estimate with no hysteresis. While panning far out, strokes that enter the view can turn others from paths to dots.

**Canvas**

- A PDF note's payload keeps a box's border, but not its background or the look of its text.
- Text selection stays inside one box.
- A box out of view whose real height reaches into view can stay hidden for the first frames after opening.

**Images**

- Copying text copies its text only. The images in the span are left out.
- A copied image is always PNG, so a 3.3 MB JPEG goes to the clipboard as about 28 MB. There is no CF_DIB, so an app that reads only CF_DIB may not paste it.
- A file no block names is deleted on each launch, so the `images` folder holds no unused hash file once a launch's cleanup can run. Blocks in trashed Spaces count as users, a `.part` or other name that is not a hash is left alone, and a launch whose saves are unhealthy deletes nothing. A file that stops being used during a session stays until the next launch.
- Ink drawn on an image scales only with that image. A stroke a neighbour's deletion moved onto an image scales with it on a resize.
- A GIF shows its first frame. The file keeps the animation.
- A press on an image inside a group's outline picks the image alone.
- `CACHE_BYTES` bounds the decoded copies, not the process. After a scroll past all 50 seeded images, which decode to less than 160 MiB, the working set was about 410 MB, against about 95 MB once the Space opened. How much of it is the decoded copies and how much the atlas's textures was not measured.

**Export and backup**

- **Export...**'s dialog adds the extension of the kind picked. A path that still has none gets it only when neither `<name>.<ext>` nor `<name> files/` exists; otherwise the export refuses and writes nothing.
- Switching "Save as type" in the real dialog, and the Background dropdown showing and hiding with it, were checked only as far as a UI Automation script could go without the foreground: the dialog opens with the note's kinds, the first picked, and the dropdown shows for PNG and is hidden when the first kind is Markdown.
- **Export all notes...** writes no ink, drawings, or card schedules, and a note space's tags, since JSON Canvas has no place for them. A single **Export...** to Markdown still writes an alias as `[[alias]]`.
- A folder's import reads at most 5,000 files, 20,000 folders, and 1 GB, each text file up to 4 MB and image up to 25 MB. A PDF in the folder is named in the notice and left out; it opens alone with **Open**. A note page links to the notes Flumen held when the import began, so a note made while a big folder is read isn't linked to.
- An export writes its `.md` and files as `<name>.md.export-tmp` and `<name> files.export-tmp/`, then renames each file into place and the `.md` last. A failure while writing leaves the earlier export as it was, but a rename that fails partway leaves some new files beside the old `.md`. A re-export removes only `drawing-<n>.png` and `image-<12 hex>.<ext>` files the new `.md` doesn't link, so a file with one of those names that someone else put there goes too.

**Tasks and Focus**

- Changes on the Tasks page are not undoable, except the 8-second Undo after a delete and a joined task's check or rename, which are steps in its Space.
- The Tasks list goes by creation time, with no manual order; only the board's cards are placed by hand. The list draws every row, so ten thousand tasks would be slow to draw.
- A task's title is plain text. A tracked line's marks do not show on the Tasks page, and renaming a joined task drops the line's marks.
- Breaks are not recorded in the history.
- A deleted task stays in the timer's picks, shown struck through, until it is cleared.
- Loading every task, session, and link at startup grows with their count.

**Companion**

- The monitor key is the display's Windows name, such as `\\.\DISPLAY1`. Windows can renumber displays after a cable or port change, and then a stored place belongs to whichever monitor has that name.
- A real display unplug and a change of a display's scale were not tried. Replays send `displays-changed` with no change behind it.
- Windows 11 puts a new tray icon in the overflow area until a person pins it.
- Behaviour beside a full-screen app was not tried.
- Windows reads `AltGr` as `Ctrl+Alt`. On a keyboard layout where `AltGr+N` types a character, the default hotkey `Ctrl+Alt+N` takes that character from every app.
- A kill while the bar is open loses its text, which lives only in the bar until it closes.
- With the companion on, a `WM_CLOSE` from outside the app, such as `taskkill` without `/f` or an installer, hides the main window. Such a sender sends it to every window, and the one to the icon quits the app, saving as Quit does.
- When Windows refuses the bar the foreground, a click elsewhere does not close it, because only a bar that has had the foreground closes on losing it. `Enter`, `Escape`, and a click on the icon still close it.
- When `global-hotkey` cannot start, the run carries on with no hotkey, and Settings says Windows refused the shortcut.
- Flumen does not start at sign-in.
- Whether the icon and the bar stay out of Alt+Tab was not looked at. Both are tool windows.

**Storage**

- A build older than the one that added highlight and strikethrough can't open a note that holds a highlight or a strike (the `h` and `s` mark tokens): it reports `Corrupt` for that note. Data from older builds opens in this one.
- A writer that never idles waits for SQLite's automatic checkpoint inside a commit. In bursts of 500 captures with no idle second between them, the worst commit over five runs took 52 to 206 ms, against up to 145 ms before the search index, and the WAL reached 16.5 MB.

**Tags and search**

- `unicode61` keeps a run of Chinese or Japanese text as one token, so a word in the middle of such a sentence is not found.
- `TagKey` lowercases without full case folding or normalization, so "Straße" and "STRASSE" are two tags.
- Power loss was not tested.
- A note link's text follows its note's title only while it is still the old title. A linking note not in memory takes a new title when the shell loads it after the rename; a kill before that load leaves its links on the old title, which then read as aliases. `Ctrl+Z` in a linking note can take back a relabel, with the same result.
- **Export...** to Markdown writes a note link's text, so an alias goes out as `[[alias]]` and comes back linked to a note of that title, if one has it. **Export all notes...** writes `[[Name|text]]`, so an alias keeps its note. A `(` right after a note link is written `\(`, so `[[Title]](` doesn't read back as a web link.
- A link in a note AI apps can see to a note they can't shows that note's title, and follows its renames, so the AI tools give the title as they give the rest of the note. `read`'s `links` leaves it out, no tool can list, read, or open that note, and its id never leaves Flumen.
- `[[Title]]` resolves in note pages and in the text of an opened `.canvas` file or folder; the AI tools' canvas operations and flashcard text keep it as text.
