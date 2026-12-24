# Flumen's interface texts

This folder holds every text a person sees or hears in Flumen's windows.
The texts are compiled into the app.

- `flumen.pot` is the English template. It is written from the code. Do not
  edit it by hand.
- Each language has a `<code>.po` catalog. Translators fill its `msgstr`
  lines, and nothing else.

| Code | Language | Code | Language |
| --- | --- | --- | --- |
| `es` | Español | `fr` | Français |
| `tr` | Türkçe | `pl` | Polski |
| `ko` | 한국어 | `ru` | Русский |
| `zh-Hans` | 简体中文 | `uk` | Українська |
| `zh-Hant` | 繁體中文 | `ar` | العربية |
| `ja` | 日本語 | `it` | Italiano |
| `pt-BR` | Português (Brasil) | `nl` | Nederlands |
| `de` | Deutsch | `hi` | हिन्दी |
| `id` | Bahasa Indonesia | `vi` | Tiếng Việt |

A language appears in Settings, Language, only when its catalog is at
least 95% filled. Below that, a person could pick a language that still
shows mostly English. A language the app can't draw well yet can be
held back whatever its catalog holds (`Lang::ready` in
`src/i18n/mod.rs`); none is now. Any entry left empty shows in English.

## An entry

```po
#. Shown in the notes bar. {count} is a number.
#: spaces/bar_tree.rs settings.rs
msgid "{count} note"
msgid_plural "{count} notes"
msgstr[0] "{count} notatka"
msgstr[1] "{count} notatki"
msgstr[2] "{count} notatek"
```

- `#.` is the translator's note. It says what the text is and where it
  shows. It also says what each `{place}` holds.
- `#:` lists the source files that use the entry.
- `msgctxt`, when present, separates two entries whose English is the
  same but whose meaning differs. For example, a month's name inside a
  date and the same name alone.
- A plural entry has one `msgstr[n]` for each plural form of the
  language. The comment at the top of each catalog says which numbers
  take which form. In Polish, for example, `msgstr[0]` takes 1,
  `msgstr[1]` takes 2–4, 22–24 and so on, and `msgstr[2]` takes 0, 5–21
  and so on. Languages with one form (Chinese, Japanese, Korean,
  Indonesian, Vietnamese) have only `msgstr[0]`.

## Rules for translators

1. **Keep every `{place}` exactly as written.** Do not translate,
   rename, drop or add a place. You may move a place anywhere in the
   sentence your grammar needs.
2. **Translate whole sentences.** Almost every entry is a whole sentence
   or a whole label. A few are pieces that fill another entry's place: a
   count such as "3 notes", a date, or a list joined with the "list
   separator" entry. The note of each piece names the entry it fills. If
   a sentence reads oddly with the values the note describes, reword the
   whole sentence.
3. **Keep the name Flumen**, key names (Ctrl, Shift, Alt, Enter, Esc,
   Tab, Space, ↵), file names and format names (Markdown, PDF, PNG, SVG,
   TSV, JSON Canvas, `.ics`), and the names of other apps.
   Keep the folder and note names AI apps look for in English, as AI,
   Index, Preferences and Skills: Flumen and the apps find them by name.
4. **Keep digits as they are.** Numbers reach the app as Western digits.
5. **Do not change letter case for effect.** Write each text in the case
   your language uses for that kind of label. The app never upper- or
   lower-cases a translation.
6. **Keep the length close.** Buttons, tabs, menu items and tooltips have
   limited room. When a note says "keep it short", aim for the English
   length or less.
7. **Punctuation:** use your language's quotation marks, commas and
   spacing. Keep a trailing `…` when the English has one; it means the
   item opens a dialog or a menu.
8. **Arabic:** the layout stays left to right; translate the words only.
9. **Name a system only where the English does.** Windows and Mac each have
   their own entry for a text about the system. An entry that names neither
   shows on both, so don't write Windows or PC there.
10. **Leave an entry empty** rather than guess. An empty entry shows in
    English, and a reviewer can fill it later.
11. Use the glossary below for every product term, the same way every
    time.

## Glossary

A **feature name** is Flumen's own name for one of its parts: choose one
translation and use it everywhere, as a name. An **ordinary word** is the
usual word of your language for that thing.

| Term | Kind | Meaning |
| --- | --- | --- |
| note | ordinary word | One item the person keeps in Flumen. A note is one of three kinds: a note page, a note space or a PDF. |
| note page | feature name | A note written top to bottom as text, like a document. Shown as a note's kind. |
| note space | feature name | A note that is a free canvas: boxes, lines, images and drawings placed anywhere on an endless surface. It is one note, not a notebook or a group of notes. "Note spaces" is the filter and the settings group for these notes. |
| Space | — | On screen, never short for "note space" alone. It is the Space key in key names (keep it as a key name), and disk room in "Space used". "Spaces" is the notes bar filter for note spaces. |
| page | ordinary word | A page of text in a note page, or a page of a PDF. The notes bar filter "Pages" shows note pages. "Page" can also mean one of the app's pages (Notes, Focus, Tasks; see rail) or a page card; the note says which. |
| canvas | ordinary word | The free surface of a note space. Screen readers read "Canvas" as its name. |
| box | ordinary word | One item placed on a note space: text, a shape, an image or a card. |
| frame | feature name | A named area on a note space that groups the boxes inside it. Also the edge of a box: Card (a padded panel with a border) or Plain (the text only). |
| page card | ordinary word | A small page placed on a note space, with a title line and text. |
| note card | feature name | A card on a note space that shows another note; opening it opens that note. |
| link card | feature name | A card on a note space that shows a web address and opens the page. |
| callout | feature name | A coloured box in the text that stands out, with a look: Note, Tip, Warning, Danger or Question. |
| checklist | ordinary word | Lines with checkboxes: a toolbar tool, a kind of quick note, and part of a task card. |
| list | ordinary word | A bulleted or numbered list. Also the Tasks page's list view, beside Board. |
| outline | ordinary word | The panel listing a note's headings, to jump to one. |
| layer | ordinary word | The front-to-back order of items on a note space. The Layer menu brings items forward, sends them back or locks them. |
| lasso | ordinary word | A drawing tool: draw a loop around strokes and items to select them. |
| zoom | ordinary word | How large a note space is shown: zoom in, zoom out, fit. |
| cover | feature name | The wide picture across the top of a note. |
| pick, picked | ordinary word | Select, selected: "3 picked" means three items are selected. "Pick a note in the bar" means choose one. |
| notes bar | feature name | The panel at the left that lists notes and folders, with Starred, Scratch and the filters. |
| rail | ordinary word | The column of buttons at the far left of the window that switches between the app's pages (Notes, Focus, Tasks). Not shown as a word; screen readers read it as "Pages". |
| folder | ordinary word | A folder in the notes bar that holds notes and other folders. |
| tab | ordinary word | One open note in the row of tabs at the top of the window. |
| pane | ordinary word | One side of the window when two notes are shown side by side. |
| Split, Split off | ordinary word | Split: show a second pane beside the first. Split off: turn the side-by-side view off ("off" as in switched off). Both verbs. |
| Dock | feature name | A toolbar style: every editing tool in one bar at the bottom of the note. |
| Ribbon | feature name | A toolbar style: the editing tools in rows under the tabs, with nothing over the note. |
| Scratch | feature name | Quick notes for passing thoughts, not filed in a folder yet. Also the notes bar row that lists them. |
| Starred | feature name | The group of notes the person marked with a star, at the top of the notes bar. |
| tag | ordinary word | A label on notes, written `#word` in a note and used to filter. Messages show a tag's name in quotation marks. |
| Links | feature name | A chip under a note's title: how many other notes link to this one ("Linked from 3 notes"). Clicking it lists them. |
| Linked | feature name | A chip and panel of a note: the tasks and focus sessions linked to this note. |
| History, earlier version | feature name | History is a note's list of its earlier versions; restoring one puts the note back as it was. In Focus, "History" is the list of past focus sessions; the note says which. |
| Trash | feature name | Where deleted notes and folders wait 30 days before they go for good. They can be restored until then. |
| backup | ordinary word | One file holding all of Flumen's data, made with Back up now and read back with Restore. |
| AI apps | feature name | Other programs on the PC that use AI, such as Claude Code or Cursor, which Flumen lets read and change the notes the person shares. Also the Settings section where they are turned on and connected ("Settings, AI apps"). |
| AI folder | feature name | The folder named AI where AI apps keep the notes they make: their layout (Index), Preferences, Skills, projects, topics and quick notes. The notes bar's AI row shows it. The folder's name stays AI. |
| sharing tag, shared notes | feature name | The sharing tag (`#ai` unless changed) shares a note with AI apps wherever it is; the notes that carry it, or sit in a shared folder, are the shared notes. |
| capture, quick capture | feature name | Quick capture saves a quick note, a task, a checklist, a list, code, or cards from anywhere, even outside Flumen, through the companion's bar. A capture is one such quick note. |
| Inbox | feature name | Where Focus 1.0, the app's first build, kept captures waiting to be moved into a note or made a task. Flumen keeps it only for old data, and a few of its strings remain. |
| companion | feature name | The small floating bar that stays on screen outside the main window, for quick capture and the timer. |
| task | ordinary word | A to-do item, with an optional due date, repeat, reminder and estimate. |
| due, due date | ordinary word | For a task: the day it should be done. For a flashcard: ready to be reviewed again. |
| repeat | ordinary word | How often a task comes back, such as every week. |
| reminder | ordinary word | A notice at a set time that reminds the person of a task. |
| estimate | ordinary word | How long a task should take, such as "1h 30m". |
| board, column | feature name, ordinary word | Board: the Tasks page's view of tasks as cards in columns, beside List. Column: one of its upright groups. |
| Today, Upcoming, All | feature name | The views of the Tasks page: tasks due today, tasks due after today by day, and every task. |
| Focus | feature name | The page with the focus timer, where the person runs focus sessions. |
| session, focus session | ordinary word | One timed stretch of work in Focus. |
| Pomodoro | feature name | A timer mode: focus periods with short breaks between them and a long break after several. Use your language's usual name for the method. |
| interval | ordinary word | One focus period of the Pomodoro timer, as in "Interval 2 of 4". |
| break | ordinary word | A rest between two focus periods: a short break or a long break. |
| Stopwatch | feature name | A timer mode that counts up from zero. |
| Countdown | feature name | A timer mode that counts down from a set time to zero. |
| flashcard, card | ordinary word | A question and an answer written in a note, reviewed in Study. "Card" can also mean a task card on the board, a page card or a box's Card frame; the note says which. |
| Study | feature name | The page where the person reviews flashcards that are due. |
| Again, Hard, Good, Easy | feature name | The four grades for a flashcard in Study, from forgotten to remembered at once. One short word each. |
| suspend | ordinary word | Leave a flashcard out of Study until the person resumes it. A verb. |

## For developers

- **Add a text.** Write its English in the code inside `tr("…")`. Use
  `trf!("… {name} …", name = value)` for a sentence with places, and
  `trn!("{count} file", "{count} files", n)` for one that depends on a
  number. `trc`, `trcf!` and `trnc!` take a context first, for an English
  text with two meanings. In a const table, mark the text with `tx("…")` and call
  `tr(label)` where it is shown.
- **Update the catalogs.** Run
  `FLUMEN_I18N_UPDATE=1 cargo test -p flumen i18n`. It rewrites
  `flumen.pot` from the code and keeps the existing `#.` notes. It then
  brings every `.po` in step with the template and keeps their
  translations.
- **Write the note.** Add a `#.` note to the new entry in `flumen.pot`.
  An entry shorter than three words, and every entry with a place, needs
  one. The tests fail until it has one.
- **Add a language.** Add it to `Lang` in `src/i18n/mod.rs`, with its
  code, its own name and its plural rule in `src/i18n/plural.rs`. Then
  run the update.
- **Pseudo-language.** `flumen --language pseudo` turns every text
  into a longer, accented one. Any text still shown in plain English has
  not gone through the module. A control that clips is too narrow for
  longer languages. Pseudo is never listed in Settings.
