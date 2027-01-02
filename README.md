# Flumen

Flumen is a local notebook for **Windows** (64-bit). Write on a page, sketch a diagram on an infinite canvas, or open a PDF beside your notes. Turn a question into a flashcard where you wrote it, then review it without leaving the notebook.

A version for the **Mac** is in the works and has no download yet. [On a Mac](#on-a-mac) says what it leaves out.

Your notes live on your computer. You can write, draw, study and plan offline without an account. Calendars and connections to AI apps are optional.

[Install](#install) · [On a Mac](#on-a-mac) · [First steps](#first-steps) · [Notes and diagrams](#notes-and-diagrams) · [Study](#study) · [Tasks and focus](#tasks-and-focus) · [Your data](#your-data) · [AI apps](#ai-apps) · [Build from source](#build-from-source) · [Feedback](#feedback) · [License](#license)

![A light Flumen window showing a mountain journal with a landscape cover and a flashcard about larches](docs/images/main-window.png)

## Install

Download the installer from [flumennote.app](https://flumennote.app) or [GitHub Releases](https://github.com/Tikkaaa3/flumen/releases/latest).

1. Quit any running copy of Flumen from the system tray.
2. Run `Flumen-<version>-setup.exe`. It installs for your Windows user under `%LOCALAPPDATA%\Programs\Flumen` without administrator access.
3. Open **Flumen** from the Start menu. Setup offers a desktop shortcut and adds Flumen to **Open with** for PDFs, Markdown, text and images. Your default apps stay the same.

The installer isn't code-signed yet. Windows SmartScreen will likely show **Windows protected your PC**: choose **More info**, then **Run anyway**. If Smart App Control is on, Windows blocks unsigned apps and offers no way to run them. To check the file before you run it, compare the output of `Get-FileHash .\Flumen-<version>-setup.exe` with the SHA-256 in the release's `SHA256SUMS.txt`.

From 1.0.1, GitHub builds each installer from this repository's release tag ([Installer workflow](.github/workflows/installer.yml)) and signs a record of that build. To check that a download came from that build, run this with the [GitHub CLI](https://cli.github.com), with the version in place of `<version>`:

```powershell
gh attestation verify .\Flumen-<version>-setup.exe -R Tikkaaa3/flumen --signer-workflow Tikkaaa3/flumen/.github/workflows/installer.yml --source-ref refs/tags/flumen-v<version>
```

Flumen is made for Windows 11. It also works on Windows 10 (version 1903 or later), but is tested less there. There is no Mac download yet, and there are no Linux builds. To build the installer yourself, see [Build from source](#build-from-source).

## On a Mac

The Mac version isn't finished, so for now it runs only when you [build it from source](#build-from-source). It needs a Mac with Apple silicon and macOS 15 or later. Notes, spaces, ink, PDFs, flashcards, tasks, calendars, reminders and the focus timer are there. The companion, with its shortcut to capture from another app, is not, and the Mac version shows no buttons or settings for it. Shortcuts take **Command** in place of `Ctrl`, with a few exceptions, and Command+/ lists them all.

Your Google sign-in is kept in the Mac's Keychain. macOS lets only the version that saved it read it, so after an update you sign in to Google again. Until then your Google calendars stay hidden and tasks don't sync with Google. Nothing is lost.

Backups work on both systems. The Mac version leaves your companion settings as Windows saved them, so they are still there when you go back. The notes you share with AI apps stay shared, but AI apps see them only after you turn that on in Settings. A backup never holds your Google sign-in, so on another computer you sign in to Google Calendar again.

## First steps

Press **Ctrl+N**, or Command+N on a Mac, and start typing. Flumen saves as you write. A scratch note uses its first line as its name until you give it a title with **F2**. Open the notes bar with the panel button beside the tabs to browse your folders and tags.

| What you want to do | Shortcut |
| --- | --- |
| Capture a thought from another app | `Ctrl+Alt+N` |
| Start a scratch note | `Ctrl+N` or `Ctrl+1` |
| Return to Notes | `Ctrl+2` |
| Open Focus or Tasks | `Ctrl+3` or `Ctrl+4` |
| Find a note by title or content | `Ctrl+K` |
| Run a command | `Ctrl+P` |
| Toggle drawing tools | `Ctrl+D` |
| Open Settings | `Ctrl+,` |
| See the shortcut list | `Ctrl+/` |

### Capture without switching windows

Click the **companion**, the small disc on your desktop, or use the global shortcut. Type a thought and press Enter to save a scratch note. Use Shift+Enter for another line or Ctrl+O to choose an existing note. The companion also accepts tasks, checklists, code and flashcards, and shows the running timer.

With the companion enabled, closing the main window keeps Flumen in the tray. You can hide the disc and keep the shortcut, or turn the companion off to quit when you close the window.

### Make it yours

In **Settings → General**, choose a language, accent and appearance. Follow the system or choose light or dark. The light theme uses a standalone mark inside Flumen and a white tile for the Windows app icon. Dark mode uses the midnight tile. Choose **Dock** for floating tools or **Ribbon** for a toolbar along the top.

## Notes and diagrams

The **+** in the notes bar creates either kind of note. Open several notes in tabs or use **Split** to compare two side by side.

**Note pages** flow across A4 sheets. Add a cover, headings, nested lists, checklists, tables, images, quotes, folding callouts and syntax-highlighted code. Markdown shortcuts work as you type. Type `[[` to link another note, then use **Linked from** on the destination to find your way back. Optional Vim keys are available for pages and code blocks.

**Note spaces** give you an infinite canvas. Put text in boxes, group a region in a frame, and connect boxes and shapes with arrows. The ends stay attached as you move things. Pull a line into empty space to create a new box, or add a note card to display another note on the canvas.

![A route diagram in Flumen with two paths from the trailhead to a mountain hut and a return bus](docs/images/canvas.png)

### Ink and PDFs

Use a pen or mouse to write, highlight, erase or lasso ink on pages, canvases and PDFs. Marks over text move with it when you add or remove lines above. Shapes and connectors can also have a hand-drawn appearance.

Drop a PDF onto Flumen, then open a note beside it. Search, draw, highlight or type on the PDF. By default Flumen remembers the file path and keeps your annotations. You can ask Flumen to keep a copy. **Save** writes marks into the PDF itself so other readers can display them.

## Study

To make the card shown in the journal above, start a new line in a note page.

1. Type `??` followed by a space. The editor opens a flashcard.
2. Type “Which alpine conifer drops its needles?” and press Enter.
3. Type “European larch” in the answer and press Escape to return to the card face.
4. Choose **Study**. Click the card or press Space to reveal the answer. Rate it with **Again**, **Hard**, **Good** or **Easy** using keys 1–4.

![Study showing the answer European larch and four ratings with their next review intervals](docs/images/study.png)

Flumen uses FSRS spaced repetition to schedule reviews. Study one note or review cards under a tag. For a fill-in-the-blank card, hide part of a sentence with `{{c1::European larch}}`. Open a TSV or CSV file to import cards. Export flashcards as a TSV file for use with Anki.

## Tasks and focus

| Tasks | Focus |
| --- | --- |
| ![Dark task list with a linked note, time estimates and repeating tasks](docs/images/tasks.png) | ![Dark Focus screen with a 25-minute Pomodoro and options to choose a task and add a note](docs/images/focus.png) |

- **Tasks** has Today, Upcoming and All views. Switch between a list and a board with named columns. Give a task a due date, reminder, time estimate or repeat schedule. Link it to the note you need to do the work.
- **Focus** offers a Pomodoro timer, stopwatch and countdown. Choose a task to track time against its estimate. Add notes to a session to keep just those notes open while you work.
- **Calendars** can show events alongside tasks from an `.ics` feed or a connected Google account. Dated tasks can sync with Google Calendar. Google sign-in requires a [build with OAuth credentials](#build-from-source).

## Your data

The installed app stores its SQLite database at `%APPDATA%\Flumen\flumen.db`. Images and PDFs you ask Flumen to keep live alongside it. Uninstalling from Windows Settings leaves the data folder in place. On a Mac the folder is `~/Library/Application Support/Flumen`.

| Goal | Where to go |
| --- | --- |
| Recover an earlier edit | Open the note’s **History**. Flumen keeps fewer versions as they age, for up to 30 days subject to storage limits. |
| Move to another computer | In **Settings → Your data**, choose **Back up now**. Transfer the ZIP and use **Restore** on the other computer. Restore keeps the previous data folder beside the restored one. |
| Read notes in other apps | Under **Export all notes**, choose **Export Markdown**. Pages become Markdown and spaces become JSON Canvas files. Folder structure is preserved. |
| Bring existing notes into Flumen | Open Markdown, plain text, images, PDFs, `.canvas` files or a folder of Markdown notes. Folder import brings in subfolders, tags, links and images. |

For a single note, open **Export**. Depending on the note, you can choose Markdown, JSON Canvas, PNG, SVG or a flashcard TSV file.

**Keep a backup before moving your library.** A readable export leaves out ink, review schedules and tasks. Keep separate copies of PDFs that Flumen references by path.

## AI apps

AI access is off by default. Flumen can give compatible tools on your computer a shared set of notes, preferences and reusable skills. For example, share a route plan with an assistant and ask it to make a packing list while keeping your journal private.

### Connect and control access

1. Open **Settings → AI apps** and turn on **Let AI apps use Flumen**. If you already share notes, Flumen first says how many AI apps will see and by which tag, and you can cancel.
2. Choose **Connect** beside a detected app. Flumen detects Claude Code, the Claude app, Codex, Antigravity, Gemini CLI, OpenCode, Pi, Cursor, Windsurf and VS Code with Copilot. Choose the `flumen` command for terminal tools or the built-in Model Context Protocol (MCP) server for MCP clients. On a Mac, move Flumen to Applications first.
3. Share individual notes with the configured sharing tag or use **Share with AI** on a folder. Folder sharing also applies to new notes added there.
4. Set **Shared notes** to **Off**, **Read** or **Read and write**. From **Off**, Flumen asks first when this shares notes. Tasks, the focus timer and moving notes to the Trash have separate controls. AI tools cannot permanently delete notes.

The CLI and MCP bridge talk to Flumen through a named pipe on Windows and a local socket on a Mac, which only programs running as you can open. Flumen opens no network port for this connection. **An AI app may send what it reads to its own service.** Check the app’s settings before sharing sensitive material.

### Projects, preferences and skills

Ask a connected app to set up a Flumen workspace. Preview the proposed folders, writing language, date format and project structure before confirming. You can keep a project log, roadmap, decisions and diagrams together. The workspace layout and folder names are customizable.

- **Preferences** hold instructions that apply across apps or to a topic or project.
- **Skills** are reusable workflows. In the default layout, a folder such as `AI/Skills/PR review` becomes a skill when it has an `Index` note. Its first line describes when to use the skill. Other notes in that folder can supply detailed instructions.
- **Recent AI changes** lets you inspect and undo changes to instructions. Choose **Always ask** to require confirmation for changes to Preferences, Skills and project indexes. Note history also records earlier versions of edited notes.

### Command line

The Windows installer and the Mac app include the CLI. After enabling access, run each command separately in PowerShell or Terminal. Use your own shared note path in the final example.

```powershell
flumen help
flumen context
flumen search query="packing list"
flumen read note="AI/Projects/Dolomites/Index"
```

On a Mac the command is inside the app, and Flumen doesn't add it to your `PATH`. Use its whole path in Terminal, such as `/Applications/Flumen.app/Contents/Helpers/flumen help`.

Use `flumen help <tool>` for the available parameters. See the [bundled skill](crates/flumen/skill/flumen/SKILL.md) and its [rulebooks](crates/flumen/skill/flumen/rulebooks/) for the workflows a connected app can use.

## Build from source

### On Windows

Use Windows 11 x64, Git, stable Rust with the MSVC toolchain, Visual Studio Build Tools with the C++ workload and Windows SDK, and PowerShell 7. To package the installer, also install Inno Setup 6.3 or later.

```powershell
git clone https://github.com/Tikkaaa3/flumen.git
cd flumen
pwsh -File scripts/fetch-pdfium.ps1
cargo build --release --locked -p flumen
.\target\release\flumen.exe --data-dir "$env:TEMP\flumen-test"
```

The fetch script verifies the pinned PDFium download against its SHA-256 hash. The build copies the DLL beside the app. PDF features need that DLL.

A normal source build uses `%APPDATA%\Flumen-dev`. The installer build uses `%APPDATA%\Flumen`. The `--data-dir` argument overrides either location. To explore with sample notes, tags and tasks, seed a fresh folder before launching the app.

```powershell
cargo run --release -p flumen-store --example seed -- "$env:TEMP\flumen-sample" --notes
.\target\release\flumen.exe --data-dir "$env:TEMP\flumen-sample"
```

For Google Calendar sign-in, supply your own `FLUMEN_GOOGLE_CLIENT_ID` and `FLUMEN_GOOGLE_CLIENT_SECRET` environment variables at build time. Without them, `.ics` feeds still work.

#### Package the installer

Close any copy running from `target\release` first. The script rebuilds the app and CLI for installation and writes the setup file under `target\installer`.

```powershell
pwsh -File scripts/build-installer.ps1
```

### On macOS

Use a Mac with Apple silicon and macOS 15 or later, Git, stable Rust and Xcode's command line tools.

```sh
git clone https://github.com/Tikkaaa3/flumen.git
cd flumen
sh scripts/fetch-pdfium.sh
cargo build --release --locked -p flumen
./target/release/flumen --data-dir /tmp/flumen-test
```

A normal source build uses `~/Library/Application Support/Flumen-dev`. macOS only shows notifications from an app, so a Flumen started this way shows no reminders. Google Calendar sign-in needs the same two variables as on Windows, and you sign in again after each build.

### Tests and checks

```powershell
cargo test --workspace
pwsh -File scripts/check.ps1        # cargo fmt --check, clippy with -D warnings, the tests, the release build
pwsh -File scripts/check-crash.ps1  # the kill tests: each kills a writing child 100 times and checks the file
pwsh -File scripts/gates.ps1        # selected gates. Use -List to preview or -All for every gate
```

Most gates use `--replay` to send input directly to Flumen. Scripts such as `check-pages.ps1` and `check-float-real.ps1` use the real keyboard and mouse. Leave the desktop idle when running those checks.

## Repository layout

| Path | What it holds |
|---|---|
| `crates/flumen` | App windows, editor, note spaces, PDFs, companion, MCP server, tools and replays |
| `crates/flumen-model` | Every record type, the edit rules, undo and the timer, with no GPUI and no SQLite |
| `crates/flumen-store` | SQLite migrations, writer thread, search, note history and backups |
| `crates/flumen-mcp` | The MCP bridge behind `flumen.exe --mcp`, and the pipe client it shares with the command |
| `crates/flumen-cli` | The `flumen` command |
| `crates/flumen-calendar` | `.ics` calendars and Google Calendar |
| `vendor/` | Three GPUI crates with Flumen's patches for touchpad panning, right-to-left text and the Mac |
| `installer/` | The Inno Setup script, what the Mac app is packed with, the third-party notices and the notice generator's settings |
| `scripts/` | Checks, gates, the builds for both systems and the PDFium fetch |
| `spikes/` | Small test apps that measured GPUI before the app was built |
| `docs/` | The architecture notes and decision records |

## Documentation

- [Architecture](docs/architecture.md) covers storage, the editor, AI tools, performance and known limits.
- [Decision records](docs/decisions/) explain choices such as the single SQLite writer and the block editor.

## Feedback

Report bugs and ideas in [Issues](https://github.com/Tikkaaa3/flumen/issues). Flumen doesn't accept pull requests; [CONTRIBUTING.md](CONTRIBUTING.md) explains why. For a security problem, follow [SECURITY.md](SECURITY.md).

## License

Flumen is free to use and source-available. It is not open source.

- **The app.** Official releases from [flumennote.app](https://flumennote.app) or [GitHub Releases](https://github.com/Tikkaaa3/flumen/releases) are free for everyone, including at work and across an organization. See the [terms for official releases](LICENSE-BINARY.txt).
- **The source code** is licensed under the [PolyForm Noncommercial License 1.0.0](LICENSE.md). You may study, change and share it for noncommercial purposes. Commercial use of the source, including builds made from it, requires a separate license.
- **The Flumen skill** in [`crates/flumen/skill`](crates/flumen/skill), which Flumen copies into connected AI apps, is under the [MIT License](crates/flumen/skill/LICENSE).
- **The name and logo.** "Flumen" and the Flumen logo are not covered by any of these licenses. Forks must use a different name and logo.

For a commercial license, contact hello@flumennote.app.

Third-party material keeps its own license: the vendored GPUI crates and `crates/flumen/src/text_field.rs`, which is adapted from GPUI (Apache-2.0), the Phosphor cursor outlines (MIT), PDFium, and the Rust libraries Flumen builds on. The PDFium and Phosphor notices are in [`installer/notices`](installer/notices). Each release also publishes the notices of the Rust libraries in its build.
