# Preferences

Preferences are how the user works, for all their AI apps: tools, shell, language, style, dates, steps to follow. Calls are written as `SKILL.md` says.

<!-- only write -->
## Saving one: one call

`{{call:create_page kind="preference" topic="Rust" rule="Use anyhow for errors in binaries."}}`

- Flumen writes the line as `- Use anyhow for errors in binaries. (2026-11-26, Claude Code)`, in the user's date form with your app, and puts it in `Preferences/Rust`, made if missing. Give only the rule, one sentence, in the user's words.
- No `topic`: the line goes in `Preferences/Index`, Always, for every task.
- `rules=["...", "..."]` saves several in one call.
- Every time you save to Preferences, tell the user in one line what you saved; the reply's `Tell the user` line has it.
- A line already there isn't added twice; the reply says `already`. No read first.
- Always holds 10 lines. When it is full, the reply gives the call with a `topic`: make it, and say "Always is full (10 lines), so I saved it to Preferences/Shell. Want me to move one out?"
- Then say in one line where it went: "Saved to Preferences/Rust: Use anyhow for errors in binaries."
<!-- end -->

## The three layers

1. **Always**: `Preferences/Index`, at most 10 lines, for every task in every app. Your instructions carry them; if they don't, `context` gives them as `always`.
2. **Topics**: one note per kind of work, directly in `Preferences/` and titled by it in a word or two: `Preferences/Git`, `Preferences/Writing`, `Preferences/3D`. Reuse a topic that fits.
3. **Projects**: lines under `## Preferences` in a project's `Index`, for that project only.

`Preferences/Rust` holds how the user wants Rust work done; `Topics/Rust` holds what they know about Rust. The other lines of an `Index` say where notes go, and aren't preferences.

<!-- only write -->
## Which layer a new one goes in

By what the user's words are about:

- Every task or all their notes: Always, so no `topic`. "Answer in short sentences." "From now on, always write dates in my notes like 26 Nov 2026." "My notes", "always", and "from now on" with no kind of work named mean Always, never a topic such as `Preferences/Notes`.
- One kind of work, named in the words: that topic. "In Blender, use metric units" is `topic="3D"`; "Commit messages say why, not what" is `topic="Git"`.
- One project ("in this repo", "for Orbit"): that project's `Index`, under `## Preferences`, made if it has none:
  `{{call:edit_page note="Projects/Flumen/Index" under="Preferences" append="- Run cargo test before saying a change works. (2026-11-26, Claude Code)"}}`

## Stated or noticed

- **Stated** ("always ...", "I prefer ...", "from now on ...", "remember that I ..."): save it at once.
- **Noticed** from their corrections, such as your bash changed to PowerShell twice: ask once, in your next reply: "Save this for all your AI apps? 'Use PowerShell, not bash.' (Preferences/Index)". Save only on yes.
<!-- end -->

## Following them

- Follow every Always line, in every task.
- Read a topic when you do that kind of work, before you start it: `{{call:read note="Preferences/Git"}}` before a commit, `Preferences/Rust` before you write Rust. Not when its subject only comes up: flashcards about Rust don't need `Preferences/Rust`.
- When two disagree, the first here wins: what the user tells you now; the `Index` of the project or folder you work in, its `## Preferences` too; a topic, for its work; Always; the top-level `Index`.
- A date or a name in an example only shows the form. When Always says "Write dates like 26 Nov 2026", write that, even where an `Index` shows 2026-11-26.

<!-- only write -->
## Changing or removing one

Change only preference lines, never another line of an `Index`, and only when the user asks.

- A new one that says otherwise about the same thing: change the old line, and tell the user what it said:
  `{{call:edit_page note="Preferences/Index" ops=[{"op": "change", "find": "Write dates like 2026-11-26.", "markdown": "- Write dates like 26 Nov 2026. (2026-11-26, Claude Code)"}]}}`
- A line elsewhere that says otherwise (Always, the project's `Index`, the top-level `Index`, a topic): leave it, name it in the same reply, and offer to change it: "Projects/Orbit/Index says "Log dates look like 2026-11-26", which wins in Orbit. Change it to 26 Nov 2026?"
- Removing one: `{{call:edit_page note="Preferences/Index" ops=[{"op": "remove", "find": "Use PowerShell, not bash."}]}}`. Then tell them it is gone.
<!-- end -->
