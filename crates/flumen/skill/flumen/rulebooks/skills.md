# The user's own skills

The `AI/Skills/` folder holds the user's own skills. Flumen copies each one into every connected AI app as a real skill, so one written here works in all of them. Calls are written as `SKILL.md` says.

## How a skill is kept

- One folder per skill, directly in `AI/Skills/`: `AI/Skills/release`, `AI/Skills/Weekly review`.
- The folder's `Index` is the skill's main file. Its first line is the skill's description: what it does and when to use it. An app reads that line to decide when to load the skill.
- The folder's other notes are the skill's rulebooks, read only when the `Index` points to them: `AI/Skills/release/Installer`.
- A folder without an `Index` is not a skill yet.
- Every time you save to a skill, tell the user in one line what you saved.
- `AI/Skills/Index` itself only says what the folder is for. It is not a skill.

## Writing a new skill

Write one only when the user asks. A skill is instructions for every AI app the user has, so put in it only what the user said or agreed to.

1. Check it doesn't exist: `{{call:browse folder="Skills"}}`.
2. Pick a short folder name that says the job, best in lowercase letters, digits and hyphens: `release` or `code-review`, not `My release process skill`. The apps know the skill by that name. Flumen turns any other name into one: `Weekly review` is `weekly-review` there. Don't rename a folder the user has for this.
3. Write the `Index`:
   - Line 1: one or two sentences on what it does and when to use it, about 150 to 350 characters and never over 1,024, without `<` or `>`. Name the words and kinds of work that should bring the skill up. "Use when the user asks to release, ship or publish a new version, or whether one is ready: bump the version, build, tag, write the release notes, and test the installer."
   - Then the steps, short and numbered, in plain words that any model can follow. Give a concrete example where a step could be read two ways.
   - Aim for 100 to 150 lines, and never go over 500 lines or about 5,000 tokens. Move long detail into a rulebook note, and name it in the `Index` by its title and `.md`: "For the installer, read `Installer.md`."
4. Make it:
<!-- only command -->
   - Write the text to a `.flumen-<random>.md` file, as `SKILL.md` says, then run `{{call:create_page title="Index" folder="AI/Skills/release" markdown="@.flumen-<random>.md"}}`.
<!-- end -->
<!-- only mcp -->
   - `{{call:create_page title="Index" folder="AI/Skills/release" markdown="Use when the user asks to release, ship or publish a new version, or whether one is ready: bump the version, build, tag, write the release notes, and test the installer.\n\n1. Bump the version in Cargo.toml."}}`
<!-- end -->
5. Make each rulebook the same way, in the same folder, with its own title, such as `Installer` in `AI/Skills/release`.
6. Tell the user: "Saved the skill to AI/Skills/release. Flumen copies it into your connected AI apps; they load it from their next session."

## Changing a skill

- Change it in Flumen, with `{{t:edit_page}}` on `AI/Skills/<name>/Index` or a rulebook note. Flumen rewrites the copies.
- Never edit the copies in an app's skills folder. Flumen marks the folders it writes with a `.flumen` file and writes over them.
- When a skill gives wrong steps while you use it, tell the user what went wrong and offer the fix. Change it after they say yes.

## Bringing in a skill from one app

When the user asks to share a skill from one app's skills folder with all their apps:

1. Read its `SKILL.md`. Its `description` becomes the first line of the `Index`; the text after the frontmatter follows it.
2. Each other Markdown or text file in its folder becomes a rulebook note with the file's name as its title, without `.md`. Leave out scripts, other files, and any file that holds keys, tokens, or passwords.
3. Show the user the list of files you will copy, and copy them after they say yes. Make them in `AI/Skills/<name>` as above.
4. Tell the user to remove the old folder themselves once they've checked the new skill. Flumen never writes over a folder it didn't make, so the copy shows up only after the old one is gone. Don't delete it yourself.
