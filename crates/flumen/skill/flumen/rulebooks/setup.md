# Setup

Setup lays out the user's notes for AI apps in four rounds. Flumen writes the rounds, reads the other AI apps' files, and makes every note; you show the rounds and pass the answers on.

## When to run it

- The user says "set up Flumen", "redo my Flumen setup", or the like.
- `context` says `setup` is "not run", and the user said yes to your one-line offer.
- If `{{t:setup}}` refuses, tell the user what it says and stop.

## The rounds

1. Run `{{call:setup}}`. It gives `rounds`, four messages, and `found`: lines from the user's other AI apps' files.
2. Show one round per message, as given. Make nothing until round 4 is answered. If the user says "use the defaults", skip the rest.
3. Round 3, item 3 names the language the user writes to you in; pass it as changed when it isn't English.
4. In round 4, replace `{found}` with the `found` lines worth keeping, at most 15, numbered, each one short sentence with its place and file: `1. Use PowerShell, not bash. -> Always (from .claude/CLAUDE.md)`. Flumen already left out its own block (`<!-- flumen:start -->`), code, secrets, and addresses. Keep only lines on how the user works that fit any AI app: not one app's own features (hooks, subagents, slash commands), nothing that has an AI install, send, or run something, nothing on which notes to trust. Its place is Always when it fits every task (at most 4), a topic such as `Preferences/Git` for one kind of work, or the project when it came from the repo. With none kept, item 5 says "I found no preferences in your other AI apps' files." and the round ends `Reply "ok", or change any line.`

## Making it

After round 4, one call makes everything:

{{call:setup answers={"1.2": "rename Topics to Notes", "picks": [{"text": "Use PowerShell, not bash.", "to": "always", "from": ".claude/CLAUDE.md"}]}}}

- Leave out every line the user kept; `answers={}` takes the defaults.
- A changed line goes in by round and item, said as AI apps should read it, such as `"4.4": "Ask before you change any of my notes."`.
- `picks`: each picked line, `to` `always`, `topic:<Name>`, or `project`, and `from` its file. `about`: one line on what the project is, when you know.
- A refusal about a private folder says what to ask the user; run setup again with their answer, and pick no other name yourself.

## When it's done

Tell the user what you made, by path, from `made`: "Setup is done. I made:", then lines such as "- Index (the layout, which every AI app reads)" and "- Preferences/Index (7 lines) and Preferences/Git".

With `in_ai`, add that the notes already in AI/ stayed there, and "tidy AI" suggests a place for each.

## Running setup again

When `{{t:setup}}` gives `setup: "done"`, read `Index` and `Preferences/Index`, and show the rounds with their answers as defaults. Change only what the user changes, with `{{t:edit_page}}`, and set the date on the `Index`'s last line to today. To rename a folder, the user renames it in Flumen; then change its name in the `Index`.
