# Flumen

Flumen is a notes app for Windows, written in Rust on [GPUI](https://github.com/zed-industries/zed/tree/main/crates/gpui). A note is either a page of text laid out on A4 sheets or an open canvas of boxes, shapes and lines, and you can draw on both with a pen or the mouse. PDFs open in tabs beside your notes and take the same pens. Tasks, a focus timer, calendars and flashcards with spaced review share the window.

Everything stays on your PC in one SQLite file. There is no account, and Flumen goes online only for calendars you add. AI apps on the same PC can use it as shared notes through a built-in MCP server and a `flumen` command; both are off until you turn them on, and AI apps see only the notes you tag for them.

![A note page in Flumen with the notes bar open](docs/images/main-window.png)

## Notes

Each note is one of two kinds, chosen when you make it.

A note page is text that flows across A4 sheets. It holds headings, lists inside lists, checklists, quotes, callouts that fold, tables of up to 12 columns, dividers, images, and code blocks coloured by language. Markdown shortcuts work as you type (`## `, `- `, `[ ] `, `---`, three backticks), and `[[` links to another note, whose Linked from list then shows the link.

A note space is an infinite canvas. Its boxes hold the same text as a page, and lines and arrows stay attached to the boxes and shapes they join when you move them. Frames group a region, a line pulled into empty space offers a new box at its end, note cards show another note on the canvas, and link cards hold a web address.

Ink works on both kinds and on PDFs, with nothing to insert first. Ink drawn over text stays with that text when lines above it are added or removed. The draw row has a pen, a highlighter, two erasers and a lasso, and rectangles, diamonds, ellipses, lines and arrows with an optional hand-drawn look.

Open notes sit in tabs across the title bar, and Split shows two side by side. The notes bar on the left holds folders and tags, and neither is required: a scratch note takes its name from its first line and stays under Scratch until you name or tag it. Note history keeps earlier versions of each note for 30 days, fewer as they age, and **History...** in a note's menu restores one.

`Ctrl+K` finds a note by its title or text, `Ctrl+P` runs any command, and `Ctrl+/` lists every shortcut. Vim keys can be turned on for note pages and code blocks.

## PDFs

A PDF opens in a tab and stays the file on your disk: Flumen keeps its path and your marks, and copies the file in only if you ask it to. You can search it, draw, highlight and type on its pages, and Save writes those marks into the PDF so other viewers show them.

## Flashcards

`question ?? answer` on any line makes a card, and `{{c1::...}}` makes a cloze. Study reviews the cards in a note, or every card under a tag, on an FSRS schedule. Cards import from and export to tab-separated files that Anki reads.

## Tasks, the timer and calendars

The Tasks page holds tasks with dates, time estimates, repeats and optional reminders, as a list or on a board with columns you name. The Focus page runs a Pomodoro, a stopwatch or a countdown, on its own or for a task, and a session that names notes opens only those until it ends. Calendars from an `.ics` link or a Google account show beside your tasks, and tasks with a date can sync with Google Calendar.

## The companion

The companion is a small disc on the desktop. A click on it, or `Ctrl+Alt+N` from any app, opens a slim bar that saves a thought as a scratch note, or makes a card, a task, a checklist or a code block, and shows the running timer. The disc can be hidden while the hotkey keeps working, and closing the main window hides it to the tray. With the companion turned off in Settings, closing the window quits Flumen.

## Your data

Notes live in `%APPDATA%\Flumen`: one SQLite file, `flumen.db`, with images and any PDFs you asked Flumen to keep beside it. Every change is saved within 100 ms; there is no save button.

In Settings, **Your data** has three buttons:

- **Back up now...** writes everything into one `.zip`, ink, card schedules and tasks included.
- **Restore from backup...** brings a backup back, keeping the current folder beside it.
- **Export all notes...** writes readable files into a new folder: note pages as Markdown, note spaces as [JSON Canvas](https://jsoncanvas.org/), in subfolders that match your folders.

A single note's **Export...** saves it as Markdown, PNG, SVG, JSON Canvas, or a flashcard `.tsv`. **Open** brings in PDFs, images, Markdown and text files, `.canvas` files, and whole folders of Markdown with their subfolders, tags, `[[links]]` and images.

Uninstalling Flumen leaves the data folder in place.

## Connecting AI apps

Local AI is off by default. Turn on **Enable Local AI (MCP)** in Settings, Local AI, and Flumen lists the AI apps it finds on the PC, each with a **Connect** button. It knows Claude Code, the Claude desktop app, Codex, Antigravity, Gemini CLI, OpenCode, Pi, Cursor, Windsurf, and GitHub Copilot in VS Code.

What a connected app can reach:

- Only notes that carry the AI tag, `#ai` unless you pick another. **Share with AI** on a folder tags every note in it, and every note added to it later. A note without the tag is hidden from every tool, even by its id.
- Notes can be Read & Edit/Create, Read only, or Off, and tasks, the timer and the Trash each have their own switch. No tool deletes a note for good.
- Each connection has a project folder, `Projects/<repo folder name>` unless you set one, where its new notes go. With **Strict** on, the app sees nothing outside that folder.
- An AI app's change keeps a version of the note first, labelled with the app and model, so the note's history can undo it.

Apps with a terminal use the `flumen` command, and chat apps use the MCP server (`flumen.exe --mcp`); Settings can switch an app to the other. Both reach the running app over a named pipe that only your Windows user can open, and no network port is opened. When Flumen isn't running, a call starts it in the tray.

**Connect** writes these files and nothing else, and **Disconnect** removes them:

- the `flumen` skill in the app's skills folder, and one more skill for each shared folder under `Skills/` that has an `Index` note;
- for the command, a short block between `<!-- flumen:start -->` and `<!-- flumen:end -->` in the app's instructions file, such as `AGENTS.md` or `GEMINI.md`, holding up to 10 lines from your `Preferences/Index` note; the rest of the file is left as it was;
- for MCP, one `flumen` entry in the app's MCP config.

The `flumen` command is installed beside the app and set up from Settings, Local AI. `flumen help` lists every tool, read from the running app:

```powershell
flumen search "sync plan"
flumen read "Projects/Flumen/Index"
flumen note "Ask about conflict colours"
```

## Install

Flumen needs 64-bit Windows 11. Windows 10 is untested; it doesn't include the Segoe Fluent Icons font that Flumen draws some of its icons with. There are no macOS or Linux builds.

No release has been published yet, so the setup is built from source (see below):

```powershell
pwsh -File scripts/build-installer.ps1
```

This writes `target\installer\Flumen-<version>-setup.exe`. The setup installs for your Windows user only, with no admin rights, into `%LOCALAPPDATA%\Programs\Flumen`. It adds a Start menu entry, an optional desktop shortcut, and an Open with entry for PDFs, Markdown, text files and images, without making Flumen the default app for any of them. It is not code-signed, so SmartScreen may warn about a downloaded copy. Uninstall it from Settings, Apps.

Flumen was called Focus before November 2026. The setup upgrades an installed Focus in place, and the first start moves its notes from `%APPDATA%\Focus` to `%APPDATA%\Flumen`.

## First steps

- The rail on the left has Scratch (`Ctrl+1`), Notes (`Ctrl+2`), Focus (`Ctrl+3`) and Tasks (`Ctrl+4`). The gear at its foot opens Settings (`Ctrl+,`).
- `Ctrl+N` starts a scratch note. Type, and it saves as you go.
- The `+` at the top of the notes bar makes a note page or a note space, or opens a file or a folder. A file dropped on the window opens too.
- `Ctrl+D` switches the toolbar to the pens; `Esc` goes back to writing.
- `Ctrl+K` finds a note, and typing `>` in it lists commands. `Ctrl+/` shows every shortcut.

## Building from source

You need:

- Windows 11, x64.
- Rust stable with the MSVC toolchain. Development uses Rust 1.97, and the code needs 1.88 or newer.
- Visual Studio Build Tools with the C++ workload. SQLite and the syntax grammars are compiled from C, and the app's icons go in with `rc.exe` from the Windows SDK.
- PowerShell 7 (`pwsh`) for the scripts.
- Inno Setup 6.3 or newer, only for the setup: `winget install --id JRSoftware.InnoSetup -e --scope user`.

```powershell
git clone https://github.com/Tikkaaa3/Focus.git flumen
cd flumen
pwsh -File scripts/fetch-pdfium.ps1
cargo build --release -p flumen
.\target\release\flumen.exe --data-dir "$env:TEMP\flumen-test"
```

`fetch-pdfium.ps1` downloads a pinned PDFium build, refuses it unless its SHA-256 matches, and unpacks it into `target\pdfium`; the build then copies `pdfium.dll` next to `flumen.exe`. Without it, everything but PDFs works.

A build from source keeps its notes in `%APPDATA%\Flumen-dev`, so work in progress never opens the notes of an installed Flumen. Only `scripts/build-installer.ps1` makes a build that uses `%APPDATA%\Flumen`. `--data-dir` points any build at another folder, and the `seed` example fills one with sample notes, tags and tasks:

```powershell
cargo run --release -p flumen-store --example seed -- "$env:TEMP\flumen-test" --notes
```

Google Calendar sign-in needs an OAuth client of your own, compiled in from the `FLUMEN_GOOGLE_CLIENT_ID` and `FLUMEN_GOOGLE_CLIENT_SECRET` environment variables. Without them, `.ics` calendars still work.

### Tests and checks

```powershell
cargo test --workspace
pwsh -File scripts/check.ps1        # cargo fmt --check, clippy with -D warnings, the tests, the release build
pwsh -File scripts/check-crash.ps1  # the kill tests: each kills a writing child 100 times and checks the file
pwsh -File scripts/gates.ps1        # the gates a change needs; -List shows them, -All runs every gate
```

Most gates run the real app from `--replay` files. A replay hands keys, clicks and pointer events straight to the app's windows, so it moves no real cursor and never takes the foreground, and gates can run while the PC is in use. A few scripts, such as `check-pages.ps1`, `check-float-real.ps1` and the `measure-*.ps1` scripts, send real keyboard and mouse input instead; they are not gates, and nobody should use the PC while they run.

## Repository layout

| Path | What it holds |
|---|---|
| `crates/flumen` | The app: windows, the editor, note spaces, PDFs, the companion, the Local AI server and tools, replays |
| `crates/flumen-model` | Every record type, the edit rules, undo and the timer, with no GPUI and no SQLite |
| `crates/flumen-store` | The SQLite file: migrations, the one writer thread, search, note history, backups |
| `crates/flumen-mcp` | The MCP bridge behind `flumen.exe --mcp`, and the pipe client it shares with the command |
| `crates/flumen-cli` | The `flumen` command |
| `crates/flumen-calendar` | `.ics` calendars and Google Calendar |
| `installer/` | The Inno Setup script and third-party notices |
| `scripts/` | Checks, gates, the setup build and the PDFium fetch |
| `spikes/` | Small test apps that measured GPUI before the app was built |
| `docs/` | The architecture notes and decision records |

## Documentation

- [`ROADMAP.md`](ROADMAP.md): what Flumen is for, what it leaves out, and every milestone with its status and results.
- [`docs/architecture.md`](docs/architecture.md): how the code works now, from the data model and storage to the editor, Local AI, the checks, performance baselines and known limits.
- [`docs/decisions/`](docs/decisions/): short records of the choices that are costly to reverse, such as SQLite with a single writer thread and a block editor of its own.

## Licence

No licence has been chosen yet.

Flumen ships PDFium and draws its cursors from the Phosphor icons; their notices are in [`installer/notices`](installer/notices).
