# Tasks and the timer

Calls are written as `SKILL.md` says.

<!-- only tasks -->
Flumen keeps the user's tasks, on a list and on a board with columns. Tasks are not notes: they have no folder and no path.

## Looking at tasks

- Today's: `{{call:tasks view="today"}}`
- Coming up: `{{call:tasks view="upcoming"}}`
- The board, by column: `{{call:tasks view="board"}}`
- One column, or one label: `{{call:tasks view="board" column="Doing"}}`, `{{call:tasks view="all" label="work"}}`
- Done tasks are left out unless you ask: `{{call:tasks view="all" include_done=true}}`
- Each task comes with its `id`, `title`, `column`, `due`, `estimate`, `repeat`, `labels`, `done`, and checklist count, such as "2/5". With `detail` set to `full`, each also gives its description and checklist items.

## Making a task

Make one when the user asks, or when they agree to your offer. Don't turn every step of your own work into a task.

`{{call:create_task title="Write the release notes" due="2026-11-28" estimate="30m" labels=["work"] checklist=["List the changes", "Thank the testers"]}}`

- `title`: a few words that start with a verb: "Write the release notes", not "Release notes".
- `due`: a date, `2026-11-28`.
- `estimate`: how long it takes, such as `30m`, `1h 15m`, or `2h`.
- `column`: the board column it starts in. A task with `column`, `description`, `checklist`, or `labels` is a card on the board, in the first column unless `column` names another. A task with none of them goes on the list.
- `description`: longer text, when the title isn't enough.
- `repeat`: see the tool's description for the forms it takes.

## Changing a task

Name the task by its title, or by the `id` that `{{t:tasks}}` gave when two share a title.

- Done: `{{call:update_task task="Write the release notes" done=true}}`
- Tick a checklist item, by its text: `{{call:update_task task="Write the release notes" tick="List the changes"}}`
- Move it on the board: `{{call:update_task task="Write the release notes" column="Doing"}}`
- A new date: `{{call:update_task task="Write the release notes" due="2026-11-30"}}`
- Add checklist items: `{{call:update_task task="Write the release notes" add_checklist=["Post the notes"]}}`

A task that repeats comes back on its next date when it is marked done.
<!-- end -->

<!-- only timer -->
## The timer

- See it: `{{call:timer}}` gives its state: running or not, the mode, the time left, and its tasks.
- Start it: `{{call:timer action="start"}}`. `minutes` makes it a countdown of that length: `{{call:timer action="start" minutes=25}}`
<!-- only tasks -->
- `task` (a title or id) is the task it runs for, so "focus on the release notes for 25 minutes" is one call: `{{call:timer action="start" minutes=25 task="Write the release notes"}}`
<!-- end -->
- Then `pause`, `resume`, `stop`, or `reset`; `start_next` starts the next part of the session. `minutes` changes only a timer that isn't running.
- Start or stop the timer only when the user asks.
<!-- end -->
