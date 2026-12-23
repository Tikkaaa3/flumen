# Tasks and the timer

Calls are written as `SKILL.md` says.

<!-- only tasks -->
Tasks and board cards have no folder or path.

## Looking at tasks

- Today's, or coming up: `{{call:tasks view="today"}}`, `{{call:tasks view="upcoming"}}`; board cards due then come under `board`
- The board, with its columns and labels: `{{call:tasks view="board"}}`; one column or label: `{{call:tasks view="board" column="Doing"}}`, `{{call:tasks label="work"}}`
- Done tasks only when asked: `{{call:tasks view="all" include_done=true}}`
- Each task gives its `id`, `title`, `done`, and what it has of `column`, `due`, `reminder`, `estimate`, `repeat`, `labels`, `cover`, and checklist count ("2/5"). `detail="full"` adds the description, the checklist, and the linked `notes`.

## Making a task

Make one when the user asks, or says yes to your offer. Don't turn your own work's steps into tasks.

`{{call:create_task title="Write the release notes" due="2026-11-28" reminder={"offset_days": -1, "time": "09:00"} estimate="30m" labels=["work"] checklist=["List the changes", "Thank the testers"]}}`

- `title`: a few words that start with a verb: "Write the release notes", not "Release notes".
- `due`: a date, `2026-11-28`. `estimate`: `30m`, `1h 15m`, or `2h`. `repeat`: as the tool says.
- `reminder`: `09:00` on the due day, `{"offset_days":-1,"time":"09:00"}`, or a date and time such as `2026-11-27 18:00`. A time on the due day needs `due`.
- A task with `column`, `description`, `checklist`, `labels`, or `cover` is a card on the board, in the first column unless `column` names one. Without them it goes on the list.
- `cover`: the card's colour: red, orange, yellow, green, teal, blue, purple, or pink.
- `notes`: notes to link, by path or `id`: `{{call:create_task title="Review the roadmap" notes=["AI/Projects/Flumen/Roadmap"]}}`. Link a note this way, not by its path in `description`. A link makes no card.

## Changing a task

Name it by its title, or by its `id` when two share a title. `null` clears a field.

- Done: `{{call:update_task task="Write the release notes" done=true}}`. A repeating task comes back on its next date.
- A reminder: `{{call:update_task task="Write the release notes" reminder="2026-11-27 18:00"}}`
- Tick a checklist item by its text: `{{call:update_task task="Write the release notes" tick="List the changes"}}`; `add_checklist` adds items.
- Move it on the board, or colour it: `{{call:update_task task="Write the release notes" column="Doing" cover="teal"}}`
- Link notes, or take links off: `{{call:update_task task="Review the roadmap" add_notes=["AI/Projects/Flumen/Log"] remove_notes=["AI/Projects/Flumen/Roadmap"]}}`. Its other links stay, and the reply's `notes` lists what is linked.
- Delete one, only when the user asks: `{{call:update_task task="Water the plants" delete=true}}`. Tell the user; the reply's `undo` brings it back.

## The board

Make columns or labels, and give a label its colour, in one call; one already there is kept:

`{{call:board column=["Waiting"] label="Urgent" color="red"}}`

- Rename one: `{{call:board label="Urgent" rename="Soon"}}`. A card's `labels` also makes a label it names.
- Only the user removes a column or a label, in Flumen.
<!-- end -->

<!-- only timer -->
## The timer

- See it: `{{call:timer}}` gives its state, mode, time left, its tasks, and its `settings`.
- Start it: `{{call:timer action="start"}}`; `minutes` makes a countdown that long: `{{call:timer action="start" minutes=25}}`
<!-- only tasks -->
- `task` is the task it runs for, so "focus on the release notes for 25 minutes" is one call: `{{call:timer action="start" minutes=25 task="Write the release notes"}}`
<!-- end -->
- Then `pause`, `resume`, `stop`, or `reset`; `start_next` starts the session's next part. `minutes` changes only a timer that isn't running.
- Its lengths, in minutes, and the focus intervals before a long break: `{{call:timer settings={"focus": 50, "short_break": 10, "long_break_every": 3}}}`. The sound and the notification are the user's to change.
- Start, stop, or change the timer only when the user asks.
<!-- end -->
