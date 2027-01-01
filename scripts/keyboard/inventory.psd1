# Every page and every action a pointer can do there, with the keys that
# do it, for scripts/check-keyboard.ps1. Each walk is one launch on its
# own data folder, made by seed.exe with Seed's arguments or left fresh,
# and its actions run in order, each from where the one before left the
# keys. Pointer names the probes the action stands for. Expect is a
# regex one report line after the action's first step must match, with
# {today}, {tomorrow}, and {monday} read as those days' dates. After is
# a regex for a line the match must come later than in the report.
@{
    Walks = @(
        @{
            Name = 'home'
            Args = '--report-float'
            Actions = @(
                @{ Page = 'Settings'; Action = 'Open the settings'; Pointer = 'rail-gear'
                    Keys = 'wait:home-content', 'tab*3', 'enter', 'wait:note-name', 'ctrl-,', 'wait:settings-keys' }
                # Settings opens on General with the keys on its page: past the
                # Appearance, Accent and Toolbar choices, ten, Language and the two
                # Cursors choices are the companion's switch, Show floating icon, and the shortcut,
                # which records new keys.
                @{ Page = 'Settings'; Action = 'Record a hotkey'; Pointer = 'settings-hotkey'
                    Keys = 'tab*16', 'enter', 'ctrl-alt-k'
                    Expect = '^float-event kind=companion-changed '; Dump = '^companion \w+ icon \w+ hotkey Ctrl\+Alt\+K$' }
                @{ Page = 'Settings'; Action = 'Turn the companion off'; Pointer = 'settings-companion'
                    Keys = 'shift-tab', 'shift-tab', 'enter'
                    Expect = '^float-event kind=companion-changed '; Dump = '^companion off ' }
                @{ Page = 'Settings'; Action = 'Close the settings'; Pointer = 'settings-closed'
                    Keys = 'escape', 'wait:settings-closed' }
            )
        }
        @{
            Name = 'tasks'
            Seed = '2'
            Actions = @(
                # The page's stops: the three views, Find tasks, List and
                # Board, the add field and Add, then each row's box, name,
                # linked notes, date and Plan, then the open sheet's close,
                # title, facts, linked notes and their Unlink, Link a note,
                # Start Focus, Save and Delete.
                @{ Page = 'Tasks'; Action = 'Add a task'; Pointer = 'tasks-add', 'tasks-add-button'
                    Keys = 'wait:note-name', 'ctrl-2', 'ctrl-4', 'wait:tasks-add', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'type:Call mom', 'enter'
                    Expect = '^task-row ix=0 heading=\S+ title="Call mom" done=false due=-' }
                @{ Page = 'Tasks'; Action = 'Check a task'; Pointer = 'task-check'
                    Keys = 'escape', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'space'
                    Expect = '^task-row ix=0 heading=\S+ title="Call mom" done=true' }
                # The row's date, No date here, opens the sheet on its date,
                # with the keys still on the row.
                @{ Page = 'Tasks'; Action = 'Set a due date'; Pointer = 'task-due', 'date-tomorrow'
                    Keys = 'space', 'tab', 'tab', 'enter', 'wait:date-tomorrow', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'enter'
                    Expect = '^task-row ix=0 heading=\S+ title="Call mom" done=false due={tomorrow} ' }
                @{ Page = 'Tasks'; Action = 'Pick a day of next month'; Pointer = 'date-next', 'date-day'
                    Keys = 'tab', 'tab', 'tab', 'enter', 'tab', 'enter'
                    Expect = '^task-row ix=0 heading=\S+ title="Call mom" done=false due=\d{4}-\d\d-01 ' }
                @{ Page = 'Tasks'; Action = 'Pick today'; Pointer = 'date-today'
                    Keys = 'shift-tab', 'shift-tab', 'shift-tab', 'shift-tab', 'shift-tab', 'enter'
                    Expect = '^task-row ix=0 heading=\S+ title="Call mom" done=false due={today} overdue=false ' }
                @{ Page = 'Tasks'; Action = 'Pick next Monday'; Pointer = 'date-monday'
                    Keys = 'tab', 'tab', 'enter'
                    Expect = '^task-row ix=0 heading=\S+ title="Call mom" done=false due={monday} overdue=false ' }
                # The sheet still shows next month, so last month is two back.
                @{ Page = 'Tasks'; Action = 'Pick a day of last month'; Pointer = 'date-prev'
                    Keys = 'tab', 'enter', 'enter', 'tab', 'tab', 'enter'
                    Expect = '^task-row ix=0 heading=\S+ title="Call mom" done=false due=\d{4}-\d\d-01 overdue=true ' }
                # Esc would put the sheet back as it opened, so Enter in its
                # title, back past the month's buttons, the three days and Due,
                # saves it and gives the keys back to the row's date. Delete
                # there clears it, as the sheet's Clear date does.
                @{ Page = 'Tasks'; Action = 'Clear the due date'; Pointer = 'date-clear'
                    Keys = 'shift-tab', 'shift-tab', 'shift-tab', 'shift-tab', 'shift-tab', 'shift-tab', 'shift-tab', 'enter', 'delete'
                    Expect = '^task-row ix=0 heading=\S+ title="Call mom" done=false due=- ' }
                @{ Page = 'Tasks'; Action = 'Rename a task'; Pointer = 'task-title', 'task-rename'
                    Keys = 'enter', 'f2', 'wait:task-rename', 'ctrl-a', 'type:Call dad', 'enter'
                    Expect = '^task-row ix=0 heading=\S+ title="Call dad" ' }
                # Esc closes the sheet and gives the page the keys; past the
                # row's box, name and date, Plan opens the sheet, and past its
                # close, title, Due, Reminder, Repeat and Estimate is Link a note.
                # Esc closes the picker and gives the keys back to Link a note,
                # two stops before Save, which gives them back to the row's
                # Plan. The linked note is two stops before that.
                @{ Page = 'Tasks'; Action = 'Link a Space'; Pointer = 'inspector-link-note', 'picker-field', 'picker-item'
                    Keys = 'escape', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'enter', 'wait:inspector-close', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'enter', 'wait:picker-field', 'down', 'enter', 'escape', 'tab*2', 'enter'
                    Expect = '^task-row ix=0 heading=\S+ title="Call dad" .* links=1$' }
                @{ Page = 'Tasks'; Action = 'Open a linked Space'; Pointer = 'task-chip'
                    Keys = 'shift-tab*2', 'enter'
                    Expect = '^space-tags snapshot=\d+ space="' }
                # Enter on the name opens the task's sheet; Delete is its last button.
                @{ Page = 'Tasks'; Action = 'Delete a task'; Pointer = 'inspector-delete'
                    Keys = 'ctrl-4', 'wait:tasks-add', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'enter', 'wait:inspector-delete', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'enter'
                    Expect = '^tasks snapshot=\d+ view=all rows=0 .* undo="Call dad" ' }
                @{ Page = 'Tasks'; Action = 'Undo the delete'; Pointer = 'tasks-undo'
                    Keys = 'shift-tab', 'shift-tab', 'enter'
                    Expect = '^tasks snapshot=\d+ view=all rows=1 .* undo=- ' }
                @{ Page = 'Tasks'; Action = 'Focus on a task'; Pointer = 'task-focus', 'task-row', 'inspector-focus'
                    Keys = 'escape', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'enter', 'wait:inspector-close', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'wait:inspector-focus', 'enter'
                    Expect = '^timer snapshot=\d+ state=running .* task="Call dad"' }
                # Checking the task opens the done group; Enter on its heading,
                # the stop after Add, folds it, and Enter again shows it.
                @{ Page = 'Tasks'; Action = 'Show the done tasks'; Pointer = 'tasks-done'
                    Keys = 'ctrl-4', 'wait:tasks-add', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'space', 'pause:3500', 'escape', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'enter', 'enter'
                    Expect = '^tasks snapshot=\d+ view=all .* done-group=open:1 '; After = '^tasks snapshot=\d+ view=all .* done-group=closed:1 ' }
                @{ Page = 'Tasks'; Action = 'Switch the view'; Pointer = 'tasks-view', 'tasks-mode'
                    Keys = 'escape', 'tab', 'enter'
                    Expect = '^tasks snapshot=\d+ view=today ' }
            )
        }
        @{
            Name = 'focus-up'
            Actions = @(
                @{ Page = 'Focus'; Action = 'Go to the Focus page'; Pointer = 'rail'
                    Keys = 'ctrl-3', 'wait:focus-start'
                    Expect = '^focus-face snapshot=1 state=idle ' }
                # The gear opens the Settings page on Focus timer with the keys
                # on the page: Tab reaches each length's number box in turn, Up
                # and Down step a box, and Tab goes on to the two switches and
                # the six looks.
                @{ Page = 'Focus'; Action = 'Lengthen the focus interval'; Pointer = 'focus-gear', 'pref-focus-more'
                    Keys = 'tab', 'enter', 'wait:pref-focus-more', 'tab', 'up'
                    Expect = '^timer snapshot=\d+ state=idle mode=pomodoro phase=- shown=30:00 ' }
                @{ Page = 'Focus'; Action = 'Lengthen the short break'; Pointer = 'pref-short-more'
                    Keys = 'tab', 'up'
                    Dump = '^prefs 30/6/' }
                @{ Page = 'Focus'; Action = 'Lengthen the long break'; Pointer = 'pref-long-more'
                    Keys = 'tab', 'up'
                    Dump = '^prefs 30/6/20 ' }
                @{ Page = 'Focus'; Action = 'Raise the long break count'; Pointer = 'pref-every-more'
                    Keys = 'tab', 'up'
                    Dump = '^prefs \S+ every 5 ' }
                @{ Page = 'Focus'; Action = 'Lengthen the countdown'; Pointer = 'pref-countdown-more'
                    Keys = 'tab', 'up'
                    Dump = '^prefs \S+ every \d+ countdown 15 ' }
                @{ Page = 'Focus'; Action = 'Turn the sound off'; Pointer = 'pref-sound'
                    Keys = 'tab', 'enter'
                    Dump = ' sound off ' }
                @{ Page = 'Focus'; Action = 'Turn notifications on'; Pointer = 'pref-notify'
                    Keys = 'tab', 'enter'
                    Dump = ' notify on$' }
                @{ Page = 'Focus'; Action = 'Choose a look for the page'; Pointer = 'settings-look'
                    Keys = 'tab*3', 'enter', 'pause:200'
                    Dump = '^appearance.json .*"focus_look":"hills"' }
                # Past the gear and Quiet view, the modes: Pomodoro, Stopwatch, Countdown.
                @{ Page = 'Focus'; Action = 'Switch the mode'; Pointer = 'focus-mode'
                    Keys = 'escape', 'tab', 'tab', 'tab', 'tab', 'tab', 'enter'
                    Expect = '^timer snapshot=\d+ state=idle mode=countdown ' }
            )
        }
        @{
            Name = 'focus-down'
            Actions = @(
                @{ Page = 'Focus'; Action = 'Shorten the focus interval'; Pointer = 'pref-focus-less'
                    Keys = 'ctrl-3', 'wait:focus-start', 'tab', 'enter', 'wait:pref-focus-less', 'tab', 'down'
                    Expect = '^timer snapshot=\d+ state=idle mode=pomodoro phase=- shown=20:00 ' }
                @{ Page = 'Focus'; Action = 'Shorten the short break'; Pointer = 'pref-short-less'
                    Keys = 'tab', 'down'
                    Dump = '^prefs 20/4/' }
                @{ Page = 'Focus'; Action = 'Shorten the long break'; Pointer = 'pref-long-less'
                    Keys = 'tab', 'down'
                    Dump = '^prefs 20/4/10 ' }
                @{ Page = 'Focus'; Action = 'Lower the long break count'; Pointer = 'pref-every-less'
                    Keys = 'tab', 'down'
                    Dump = '^prefs \S+ every 3 ' }
                @{ Page = 'Focus'; Action = 'Shorten the countdown'; Pointer = 'pref-countdown-less'
                    Keys = 'tab', 'down'
                    Dump = '^prefs \S+ every \d+ countdown [1-9] ' }
            )
        }
        @{
            Name = 'timer'
            Seed = '--tasks', '10'
            Actions = @(
                # The card's stops: the gear, Quiet view, the three modes,
                # then while idle One minute less and One minute more beside
                # the time and Start under it, or while running End session,
                # the main button, and Reset;
                # then the picked tasks' x, Choose task, the picked notes and
                # their x, and Add note.
                @{ Page = 'Focus'; Action = 'Start the timer'; Pointer = 'focus-start'
                    Keys = 'wait:home-content', 'tab*3', 'enter', 'wait:note-name', 'ctrl-2', 'ctrl-3', 'wait:focus-start', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'enter'
                    Expect = '^timer snapshot=\d+ state=running ' }
                @{ Page = 'Focus'; Action = 'Pause the timer'; Pointer = 'focus-pause'
                    Keys = 'wait:focus-pause', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'enter'
                    Expect = '^timer snapshot=\d+ state=paused ' }
                @{ Page = 'Focus'; Action = 'Resume the timer'; Pointer = 'focus-resume'
                    Keys = 'wait:focus-resume', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'enter'
                    Expect = '^timer snapshot=\d+ state=running ' }
                @{ Page = 'Focus'; Action = 'Reset the interval'; Pointer = 'focus-reset'
                    Keys = 'wait:focus-pause', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'enter'
                    Expect = '^timer snapshot=\d+ state=idle ' }
                @{ Page = 'Focus'; Action = 'Stop the timer'; Pointer = 'focus-stop'
                    Keys = 'wait:focus-start', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'enter', 'wait:focus-stop', 'advance:2m', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'enter'
                    Expect = '^history snapshot=\d+ days=\d+ rows=6 ' }
                @{ Page = 'Focus'; Action = 'Choose another task'; Pointer = 'focus-task', 'task-picker-field', 'task-picker-item'
                    Keys = 'wait:focus-start', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'enter', 'wait:task-picker-field', 'down', 'enter'
                    Expect = '^timer snapshot=\d+ state=idle .* task="(?!Seeded task 5")' }
                # The picker adds a task beside the one picked, so both are cleared.
                @{ Page = 'Focus'; Action = 'Clear the task'; Pointer = 'focus-task-clear'
                    Keys = 'escape', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'enter', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'enter'
                    Expect = '^timer snapshot=\d+ state=idle .* task=- ' }
                @{ Page = 'Focus'; Action = 'Pick a Space'; Pointer = 'focus-spaces'
                    Keys = 'escape', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'enter', 'wait:picker-field', 'down', 'enter', 'escape'
                    Expect = '^timer snapshot=\d+ state=idle .* spaces=1 ' }
                @{ Page = 'Focus'; Action = 'Open a picked Space'; Pointer = 'focus-space-chip'
                    Keys = 'escape', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'enter'
                    Expect = '^space-tags snapshot=\d+ space="' }
                @{ Page = 'Focus'; Action = 'Start the next interval'; Pointer = 'focus-next'
                    Keys = 'ctrl-3', 'wait:focus-start', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'enter', 'advance:26m', 'ctrl-3', 'wait:focus-next', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'enter'
                    Expect = '^timer snapshot=\d+ state=running mode=pomodoro phase=short ' }
                @{ Page = 'Focus'; Action = 'Open a Space from the history'; Pointer = 'history-chip'
                    # End session first: during it, another note offers Add to this session.
                    # Esc gives the page the keys again, and back from it, past
                    # the strip's Tab actions, is the History line, the page's
                    # last stop, which opens the history with the keys on the
                    # page; back from that, past Tab actions, is its last chip.
                    Keys = 'escape', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'enter', 'escape', 'shift-tab', 'shift-tab', 'enter', 'wait:history-back', 'shift-tab', 'shift-tab', 'enter'
                    Expect = '^space-tags snapshot=\d+ space="' }
            )
        }
        @{
            Name = 'editor'
            Args = '--report-toolbar'
            Actions = @(
                @{ Page = 'Space'; Action = 'Name the new note by its first line'; Pointer = @()
                    Keys = 'wait:home-content', 'tab*3', 'enter', 'wait:note-name', 'type:Notes', 'enter'
                    Expect = '^space-tags snapshot=\d+ space="Notes" .* focus=editor ' }
                # The text row's buttons paint only once its Text tool is
                # picked, which is pointer-only, so each names no pointer.
                @{ Page = 'Space'; Action = 'Make a heading 1'; Pointer = @()
                    Keys = 'type:# Big', 'enter'
                    Dump = '^h1 \[\] "Big"$' }
                @{ Page = 'Space'; Action = 'Make a heading 2'; Pointer = @()
                    Keys = 'type:## Mid', 'enter'
                    Dump = '^h2 \[\] "Mid"$' }
                @{ Page = 'Space'; Action = 'Make a heading 3'; Pointer = @()
                    Keys = 'type:### Small', 'enter'
                    Dump = '^h3 \[\] "Small"$' }
                @{ Page = 'Space'; Action = 'Make a bulleted list'; Pointer = @()
                    Keys = 'type:- one', 'enter', 'enter'
                    Dump = '^bullet \[\] "one"$' }
                @{ Page = 'Space'; Action = 'Make a line plain text'; Pointer = @()
                    Keys = 'type:Plain', 'enter'
                    Dump = '^p \[\] "Plain"$' }
                @{ Page = 'Space'; Action = 'Make a numbered list'; Pointer = @()
                    Keys = 'type:1. first', 'enter', 'enter'
                    Dump = '^number \[\] "first"$' }
                @{ Page = 'Space'; Action = 'Make a flashcard'; Pointer = @()
                    Keys = 'type:?? Question', 'enter', 'enter'
                    Dump = '^card \[\] "Question"$' }
                # On a page a card's band shows its answer below it; Space on
                # the picked face is its key, and a second Space hides it.
                @{ Page = 'Space'; Action = 'Show a flashcard''s answer'; Pointer = 'card-band'
                    Keys = 'up', 'space', 'space', 'down', 'wait:card-band' }
                @{ Page = 'Space'; Action = 'Bold'; Pointer = @()
                    Keys = 'ctrl-b', 'type:strong', 'ctrl-b', 'enter'
                    Dump = '^p \[b0-6\] "strong"$' }
                @{ Page = 'Space'; Action = 'Italic'; Pointer = @()
                    Keys = 'ctrl-i', 'type:slanted', 'ctrl-i', 'enter'
                    Dump = '^p \[i0-7\] "slanted"$' }
                @{ Page = 'Space'; Action = 'Inline code'; Pointer = @()
                    Keys = 'ctrl-`', 'type:mono', 'ctrl-`', 'enter'
                    Dump = '^p \[c0-4\] "mono"$' }
                @{ Page = 'Space'; Action = 'Make a checklist line'; Pointer = @()
                    Keys = 'type:[ ] todo'
                    Dump = '^(check|done) \[\] "todo"$' }
                @{ Page = 'Space'; Action = 'Track a checklist line'; Pointer = 'line-button'
                    Keys = 'shift-f10'
                    Dump = '^task open "todo"' }
                @{ Page = 'Space'; Action = 'Go to a line''s task'; Pointer = 'line-mark'
                    Keys = 'shift-f10'
                    Expect = '^tasks snapshot=\d+ .* highlight=0 ' }
                @{ Page = 'Space'; Action = 'Draw mode'; Pointer = 'bar-draw'
                    Keys = 'ctrl-2', 'wait:note-name', 'ctrl-d'
                    Expect = '^toolbar snapshot=\d+ bar=draw$'; After = '^toolbar snapshot=\d+ bar=main$' }
                @{ Page = 'Space'; Action = 'Leave draw mode'; Pointer = 'bar-done'
                    Keys = 'escape'
                    Expect = '^toolbar snapshot=\d+ bar=main$'; After = '^toolbar snapshot=\d+ bar=draw$' }
                @{ Page = 'Space'; Action = 'Paste an image'; Pointer = 'bar-image'
                    Keys = 'ctrl-end', 'enter', 'paste-image:shot.png'
                    Dump = '^image ' }
                # The image goes in at the column's 646, a flowing page's in the default
                # window with the notes bar open, then narrows 50 and widens 10.
                @{ Page = 'Space'; Action = 'Resize a picked image'; Pointer = @()
                    Keys = 'up', 'alt-shift-left', 'alt-right'
                    Dump = '^image \w+ \d+x\d+ own=606 \[\] ""$' }
                @{ Page = 'Space'; Action = 'Make a code block'; Pointer = @()
                    Keys = 'ctrl-end', 'enter', 'type:```', 'type:let x = 1;'
                    Dump = '^code:\w+ \[\] "let x = 1;"$' }
                @{ Page = 'Space'; Action = 'Choose a code block''s language'; Pointer = 'code-label', 'code-picker-field', 'code-picker-item'
                    Keys = 'shift-f10', 'wait:code-picker-field', 'type:rust', 'enter'
                    Dump = '^code:rust \[\] "let x = 1;"$' }
                # The caret is in the block, so its Copy shows; the palette's
                # Copy code block is its key. A replay copies to its own
                # clipboard, which it prints.
                @{ Page = 'Space'; Action = 'Copy a code block'; Pointer = 'code-copy'
                    Keys = 'ctrl-p', 'wait:palette-field', 'type:Copy code block', 'enter'
                    Expect = '^clipboard-copy chars=10 text="let x = 1;"$' }
                @{ Page = 'Space'; Action = 'Make a callout'; Pointer = @()
                    Keys = 'ctrl-end', 'enter', 'enter', 'type:> [!tip] Mind', 'enter', 'type:the gap'
                    # The dump is read once the walk ends, by when the next
                    # actions have changed its look and folded it.
                    Dump = '^callout:\w+-? \[\] "Mind\\nthe gap"$' }
                # The icon before a callout's title opens its menu of looks, with
                # the keys on the look in use; Shift+F10 is its key.
                @{ Page = 'Space'; Action = 'Change a callout''s look'; Pointer = 'callout-icon', 'callout-menu', 'callout-look-note', 'callout-look-tip',
                    'callout-look-warning', 'callout-look-danger', 'callout-look-question'
                    Keys = 'shift-f10', 'wait:callout-menu', 'down', 'enter'
                    Dump = '^callout:warning-? \[\] "Mind\\nthe gap"$' }
                # The chevron at a callout's title folds it; the menu's Hide body is its key.
                @{ Page = 'Space'; Action = 'Fold a callout'; Pointer = 'callout-fold', 'callout-menu-fold'
                    Keys = 'shift-f10', 'wait:callout-menu-fold', 'down', 'down', 'down', 'enter'
                    Dump = '^callout:warning- \[\] "Mind\\nthe gap"$' }
                # `!! ` at a line's start makes a note callout, whose menu only
                # opens on a callout, and its Back to text, past the five looks,
                # makes it a line again.
                @{ Page = 'Space'; Action = 'Turn a callout back into text'; Pointer = 'callout-to-text'
                    Keys = 'ctrl-end', 'enter', 'type:!! Aside', 'shift-f10', 'wait:callout-to-text', 'down', 'down', 'down', 'down', 'down', 'enter'
                    Dump = '^p \[\] "Aside"$' }
                # `|a|b|` then Enter makes a table, and Tab moves a cell on.
                @{ Page = 'Space'; Action = 'Make a table'; Pointer = @()
                    Keys = 'ctrl-end', 'enter', 'type:|a|b|', 'enter', 'type:x', 'tab', 'type:y'
                    Dump = '^table:2h \[\] "a\\tb\\nx\\ty' }
                # A table's right-click menu adds and removes rows and columns;
                # the palette's commands are its keys.
                @{ Page = 'Space'; Action = 'Add a table row'; Pointer = 'menu-table-row-below'
                    Keys = 'ctrl-p', 'wait:palette-field', 'type:Insert table row below', 'enter'
                    Dump = '^table:2h \[\] "a\\tb\\nx\\ty\\n\\t"$' }
                # Shift+F10 in a table opens that menu at the caret.
                @{ Page = 'Space'; Action = 'Open a table''s menu'; Pointer = 'edit-menu', 'menu-table-row-above', 'menu-table-col-left', 'menu-table-col-right',
                    'menu-table-remove-row', 'menu-table-remove-col', 'menu-table-align', 'menu-table-header'
                    Keys = 'shift-f10', 'wait:menu-table-header', 'escape', 'wait:note-name' }
                # A table's handles show while the caret is in it: the strips
                # add a column and a row, and Ctrl+Alt and an arrow are their keys.
                @{ Page = 'Space'; Action = 'Add a table column and row from its strips'; Pointer = 'table-add-col', 'table-add-row'
                    Keys = 'ctrl-end', 'enter', 'type:|c|d|', 'enter', 'ctrl-alt-right', 'ctrl-alt-down', 'type:e', 'wait:table-add-row'
                    Dump = '^table:3h \[\] "\\tc\\td\\n\\te\\t\\n\\t\\t"$' }
                # A drag of a row's or a column's grip moves it; the palette's
                # moves are the keys, and its other rows' keys are the menu's.
                @{ Page = 'Space'; Action = 'Move a table row or column by its grip'; Pointer = 'table-row-grip', 'table-col-grip'
                    Keys = 'ctrl-p', 'wait:palette-field', 'type:Move table row up', 'enter', 'ctrl-p', 'wait:palette-field', 'type:Move table column right', 'enter', 'wait:table-col-grip#1'
                    Dump = '^table:3h \[\] "\\tc\\td\\n\\te\\t\\n\\t\\t"$' }
                # The corner grip picks the whole table, and its menu and the
                # right-click menu delete it; the palette's Delete table is the key.
                @{ Page = 'Space'; Action = 'Delete a table'; Pointer = 'table-grip', 'menu-table-delete'
                    Keys = 'ctrl-end', 'enter', 'type:|f|g|', 'enter', 'ctrl-p', 'wait:palette-field', 'type:Delete table', 'enter', 'type:gone'
                    Dump = '^p \[\] "gone"$' }
                # What isn't an address is refused with the keys still in the
                # field, so the right one is typed over it.
                @{ Page = 'Space'; Action = 'Link an address after one it can''t read'; Pointer = 'link-field'
                    Keys = 'ctrl-end', 'enter', 'ctrl-shift-k', 'wait:link-field', 'type:not an address', 'enter', 'ctrl-a', 'type:example', 'window:away', 'type:.com', 'enter'
                    Dump = '^p \[l0-11=https://example\.com/?\] "example\.com"$' }
            )
        }
        @{
            Name = 'spaces'
            Seed = '2'
            Actions = @(
                @{ Page = 'Notes bar'; Action = 'Give the notes bar the keys'; Pointer = @()
                    Keys = 'wait:note-name', 'ctrl-2', 'ctrl-2', 'wait:spaces-list-keys'
                    Expect = '^spaces-list snapshot=\d+ view=spaces .* focus=list ' }
                @{ Page = 'Notes bar'; Action = 'Find a note by name'; Pointer = 'notes-search', 'notes-search-field'
                    Keys = 'tab', 'tab', 'tab', 'wait:notes-search-field', 'type:Seeded Space 1'
                    Expect = '^spaces-list snapshot=\d+ view=spaces rows=1 .* query="Seeded Space 1" ' }
                @{ Page = 'Notes bar'; Action = 'Sort the notes'; Pointer = 'notes-sort', 'notes-sort-item'
                    Keys = 'escape', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'enter', 'wait:notes-sort-item#3', 'tab', 'tab', 'tab', 'enter'
                    Expect = '^spaces-list snapshot=\d+ view=spaces .* sort=name ' }
                @{ Page = 'Notes bar'; Action = 'Open a note from the bar'; Pointer = 'tree-note'
                    Keys = 'tab', 'enter', 'wait:note-name'
                    Expect = '^space-tags snapshot=\d+ space="Seeded Space 1" .* focus=editor ' }
                # Back from the note's text: the Dock's five tools, then the
                # `...`, whose menu opens on Star, then Rename and Tags.
                @{ Page = 'Space'; Action = 'Tag the open note from its menu'; Pointer = 'note-more', 'note-menu-tags', 'tag-picker-field', 'tag-picker-item'
                    Keys = 'shift-tab', 'shift-tab', 'shift-tab', 'shift-tab', 'shift-tab', 'shift-tab', 'enter', 'wait:note-menu-tags', 'tab', 'tab', 'enter', 'wait:tag-picker-field', 'type:Work', 'wait:tag-picker-typed#4', 'enter', 'escape'
                    Expect = '^spaces-row ix=0 title="Seeded Space 1" .* tags=\["Work"\]' }
                @{ Page = 'Space'; Action = 'Star the open note from its menu'; Pointer = 'note-menu-star'
                    Keys = 'escape', 'shift-tab', 'shift-tab', 'shift-tab', 'shift-tab', 'shift-tab', 'shift-tab', 'enter', 'wait:note-menu-star', 'enter'
                    Expect = '^spaces-row ix=0 title="Seeded Space 1" kind=page star=true ' }
                @{ Page = 'Notes bar'; Action = 'Pick a filter tag'; Pointer = 'notes-filter', 'filter-tag'
                    Keys = 'ctrl-2', 'ctrl-2', 'wait:spaces-list-keys', 'tab', 'enter', 'wait:filter-toggle#5', 'tab*14', 'enter'
                    Expect = '^spaces-tag ix=0 name="Work" picked=true ' }
                # The filter card's stops come after the search: its x, the seven
                # kinds, Manage tags, Match all and any, then each tag. Escape
                # closes it and gives the Filter button the keys. Favorites is
                # the Starred row at the top of the tree, past the search.
                @{ Page = 'Notes bar'; Action = 'Show the Favorites'; Pointer = 'filter-toggle'
                    Keys = 'escape', 'tab*3', 'enter'
                    Expect = '^spaces-list snapshot=\d+ view=spaces .* favorites=true ' }
                @{ Page = 'Notes bar'; Action = 'Rename a tag from the tag list'; Pointer = 'filter-manage', 'manage-rename', 'tag-rename-field'
                    Keys = 'enter', 'shift-tab*3', 'enter', 'wait:filter-toggle#5', 'tab*12', 'enter', 'wait:manage-rename', 'enter', 'wait:tag-rename-field', 'ctrl-a', 'type:Jo', 'window:away', 'type:b', 'enter'
                    Expect = '^spaces-tag ix=0 name="Job" ' }
                @{ Page = 'Notes bar'; Action = 'Ask to delete a tag'; Pointer = 'manage-delete'
                    Keys = 'shift-tab*3', 'enter', 'wait:manage-delete', 'tab', 'enter', 'wait:delete-keep'
                    Expect = '^spaces-list snapshot=\d+ .* popover=delete:"Job":\d+ .*focus=confirm-keep ' }
                @{ Page = 'Notes bar'; Action = 'Keep the tag'; Pointer = 'delete-keep'
                    Keys = 'enter'
                    Expect = '^spaces-list snapshot=\d+ .* popover=- .*focus=(?!confirm)' }
                @{ Page = 'Notes bar'; Action = 'Delete a tag'; Pointer = 'delete-confirm'
                    Keys = 'shift-tab*3', 'enter', 'wait:manage-delete', 'tab', 'enter', 'wait:delete-confirm', 'tab', 'enter'
                    Expect = '^spaces-list snapshot=\d+ .* notice="Deleted the tag' }
                @{ Page = 'Notes bar'; Action = 'Open a row''s menu'; Pointer = 'row-more'
                    Keys = 'wait:spaces-list-keys', 'tab*20', 'enter', 'wait:row-menu-star'
                    Expect = '^spaces-list snapshot=\d+ .* popover=row-menu:' }
                @{ Page = 'Notes bar'; Action = 'Star or unstar from a row''s menu'; Pointer = 'row-menu-star'
                    Keys = 'enter', 'wait:row-more-keys#0'
                    Expect = '^spaces-row ix=0 title="Seeded Space 1" kind=page star=false ' }
                @{ Page = 'Notes bar'; Action = 'Rename from a row''s menu'; Pointer = 'row-menu-rename', 'note-rename'
                    Keys = 'enter', 'wait:row-menu-rename', 'tab', 'enter', 'wait:note-rename', 'ctrl-a', 'type:Renamed', 'enter', 'wait:row-more-keys#0'
                    Expect = '^spaces-row ix=0 title="Renamed" ' }
                @{ Page = 'Notes bar'; Action = 'Tag from a row''s menu'; Pointer = 'row-menu-tags'
                    Keys = 'enter', 'wait:row-menu-tags', 'tab', 'tab', 'enter', 'wait:tag-picker-field', 'type:Kbd', 'wait:tag-picker-typed#3', 'enter', 'escape', 'wait:row-more-keys#0'
                    Expect = '^spaces-row ix=0 title="Renamed" .* tags=\["Kbd"\]' }
                @{ Page = 'Notes bar'; Action = 'Export from a row''s menu'; Pointer = 'row-menu-export'
                    Keys = 'answer:Renamed.md', 'enter', 'wait:row-menu-export', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'enter'
                    Expect = '^spaces-list snapshot=\d+ .* notice="[^"]+' }
                # The menu's Study, with no cards, is no stop, so Trash is 13 down, past
                # Add cover.
                @{ Page = 'Notes bar'; Action = 'Move to the Trash from a row''s menu'; Pointer = 'row-menu-trash'
                    Keys = 'enter', 'wait:row-menu-trash', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'enter'
                    Expect = '^spaces-list snapshot=\d+ view=spaces rows=\d+ trashed=1 ' }
                @{ Page = 'Notes bar'; Action = 'Make a note space'; Pointer = 'notes-new', 'new-canvas'
                    Keys = 'ctrl-2', 'ctrl-2', 'wait:spaces-list-keys', 'tab', 'tab', 'enter', 'wait:new-canvas', 'enter', 'wait:note-name'
                    Expect = '^space-tags snapshot=\d+ space="Untitled" ' }
            )
        }
        @{
            Name = 'backup'
            Seed = '1'
            Actions = @(
                # Settings opens with the keys on its page, after its sections
                # down the left side: back from it are Storage, then Your data.
                @{ Page = 'Settings'; Action = 'Show a section of Settings'; Pointer = 'settings-section'
                    Keys = 'wait:note-name', 'ctrl-2', 'ctrl-,', 'wait:settings-hotkey', 'shift-tab', 'shift-tab', 'enter', 'wait:settings-backup' }
                # Past Storage, the section's first control.
                @{ Page = 'Settings'; Action = 'Back up'; Pointer = 'settings-backup'
                    Keys = 'answer:backup.zip', 'tab', 'tab', 'enter', 'wait:settings-backup-done' }
                @{ Page = 'Settings'; Action = 'Restore from a backup'; Pointer = 'settings-restore', 'settings-restore-confirm'
                    Keys = 'answer:backup.zip', 'tab', 'enter', 'wait:settings-restore-confirm' }
                @{ Page = 'Settings'; Action = 'Cancel a restore'; Pointer = 'settings-restore-cancel'
                    Keys = 'tab', 'enter', 'wait:settings-restore' }
            )
        }
        @{
            Name = 'review'
            Seed = '--cards', '2'
            Actions = @(
                # Back from the note's text: the Dock's five tools, the `...`,
                # then Study.
                @{ Page = 'Space'; Action = 'Study the cards'; Pointer = 'space-review'
                    Keys = 'ctrl-k', 'wait:search-field', 'type:Cards', 'wait:search-answer#5', 'enter', 'wait:space-review', 'shift-tab', 'shift-tab', 'shift-tab', 'shift-tab', 'shift-tab', 'shift-tab', 'shift-tab', 'enter', 'wait:review-card'
                    Expect = '^review snapshot=\d+ space="Cards" cards=2 state=question ' }
                @{ Page = 'Review'; Action = 'Show the answer'; Pointer = 'review-card'
                    Keys = 'space', 'wait:review-again'
                    Expect = '^review snapshot=\d+ space="Cards" cards=2 state=answer ' }
                @{ Page = 'Review'; Action = 'Again'; Pointer = 'review-again'
                    Keys = '1'
                    Expect = '^review snapshot=\d+ .* state=question .* again=1 ' }
                # Got it is Good, 3; Hard, 2, shows a new card once more.
                @{ Page = 'Review'; Action = 'Got it'; Pointer = 'review-got-it', 'review-hard', 'review-easy'
                    Keys = 'space', 'wait:review-got-it', '3', 'space', 'wait:review-got-it', '3', 'wait:review-restart'
                    Expect = '^review snapshot=\d+ .* state=done ' }
                @{ Page = 'Review'; Action = 'Review again'; Pointer = 'review-restart'
                    Keys = 'enter'
                    Expect = '^review snapshot=\d+ .* state=question .* again=0 ' }
                # Past End review and the card are Undo, Edit, Skip and Suspend.
                @{ Page = 'Review'; Action = 'Skip a card'; Pointer = 'review-skip'
                    Keys = 'tab*5', 'enter', 'pause:200'
                    Expect = '^review snapshot=\d+ .* state=question .* left=1 again=0 total=1 ' }
                @{ Page = 'Review'; Action = 'Suspend a card'; Pointer = 'review-suspend'
                    Keys = 'tab', 'enter', 'pause:200'
                    Expect = '^review snapshot=\d+ .* state=done ' }
                @{ Page = 'Review'; Action = 'Undo'; Pointer = 'review-undo'
                    Keys = 'tab*3', 'enter', 'pause:200'
                    Expect = '^review snapshot=\d+ .* state=question .* left=1 ' }
                @{ Page = 'Review'; Action = 'Close the review'; Pointer = 'review-close', 'review-done'
                    Keys = 'escape'
                    Expect = '^review snapshot=\d+ .* state=closed ' }
            )
        }
        @{
            Name = 'linked'
            Seed = '--tasks', '10'
            Actions = @(
                @{ Page = 'Space'; Action = 'Open the Linked panel'; Pointer = 'space-linked'
                    Keys = 'wait:home-content', 'tab*3', 'enter', 'wait:note-name', 'ctrl-2', 'ctrl-k', 'wait:search-field', 'type:Linked Space 3', 'wait:search-answer#14', 'enter', 'wait:space-linked', 'shift-tab', 'shift-tab', 'shift-tab', 'shift-tab', 'shift-tab', 'shift-tab', 'shift-tab', 'enter'
                    Expect = '^linked snapshot=\d+ space="Linked Space 3" count=\d+ open=true ' }
                # Opened by the keys, the panel has them: its close, then
                # each task's box and name.
                @{ Page = 'Space'; Action = 'Check a linked task'; Pointer = 'linked-check'
                    Keys = 'tab', 'tab', 'space'
                    Expect = '^linked-task ix=0 title="[^"]+" done=true$' }
                @{ Page = 'Space'; Action = 'Go to a linked task'; Pointer = 'linked-task'
                    Keys = 'tab', 'enter'
                    Expect = '^tasks snapshot=\d+ .* highlight=\d' }
                # Back in the note, the Linked chip closes the panel as its x does.
                @{ Page = 'Space'; Action = 'Close the Linked panel'; Pointer = 'linked-close'
                    Keys = 'ctrl-2', 'wait:space-linked', 'ctrl-2', 'escape', 'shift-tab', 'shift-tab', 'shift-tab', 'shift-tab', 'shift-tab', 'shift-tab', 'shift-tab', 'enter'
                    Expect = '^linked snapshot=\d+ space="Linked Space 3" count=\d+ open=false ' }
            )
        }
        @{
            Name = 'search'
            Seed = '2'
            Actions = @(
                @{ Page = 'Search'; Action = 'Open the search'; Pointer = 'search-field', 'rail-find'
                    Keys = 'ctrl-k', 'wait:search-field'
                    Expect = '^search snapshot=\d+ open=true ' }
                @{ Page = 'Search'; Action = 'Open a result chosen with the arrows'; Pointer = 'search-row'
                    Keys = 'type:Seeded', 'wait:search-answer#6', 'down', 'up', 'enter'
                    Expect = '^space-tags snapshot=\d+ space="Seeded Space 1" ' }
                @{ Page = 'Search'; Action = 'Close the search'; Pointer = @()
                    Keys = 'ctrl-k', 'wait:search-field', 'escape'
                    Expect = '^search snapshot=\d+ open=false ' }
                @{ Page = 'Search'; Action = 'Keep the keys in the search on Tab'; Pointer = @()
                    Keys = 'ctrl-k', 'wait:search-field', 'tab', 'type:See', 'shift-tab', 'type:d'
                    Expect = '^search snapshot=\d+ open=true query="Seed" ' }
                # One finder. `>` first lists the commands, Backspace on
                # the bare `>` goes back to the notes, and Ctrl+P opens it with
                # the `>` typed; the commands are the palette's.
                @{ Page = 'Search'; Action = 'Switch the finder to commands'; Pointer = @()
                    Keys = 'escape', 'ctrl-k', 'wait:search-field', 'type:>', 'wait:palette-field'
                    Expect = '^search snapshot=\d+ open=true query=">" ' }
                @{ Page = 'Search'; Action = 'Go back to the notes by Backspace'; Pointer = @()
                    Keys = 'backspace'
                    Expect = '^search snapshot=\d+ open=true query="" ' }
                @{ Page = 'Search'; Action = 'Open the finder on the commands'; Pointer = @()
                    Keys = 'escape', 'ctrl-p', 'wait:palette-field', 'type:New tab', 'enter', 'wait:new-tab-page' }
            )
        }
        @{
            Name = 'details'
            Seed = '2'
            Actions = @(
                # Back from the note's text: the Dock's five tools, the note
                # menu, then Note details before it. Its panel opens
                # with the keys in Add a name; a detail is typed as `key: value`;
                # its value changes by a press, and each `x` removes.
                @{ Page = 'Space'; Action = 'Open the note''s details'; Pointer = 'note-details', 'note-details-toggle'
                    Keys = 'wait:note-name', 'shift-tab', 'shift-tab', 'shift-tab', 'shift-tab', 'shift-tab', 'shift-tab', 'shift-tab', 'enter', 'wait:note-details-panel'
                    Expect = '^space-tags snapshot=\d+ space="Seeded Space \d" .* focus=details-name ' }
                @{ Page = 'Space'; Action = 'Give the note another name'; Pointer = 'note-details-name-field'
                    Keys = 'type:Holiday', 'enter'
                    Expect = '^space-details snapshot=\d+ names=\["Holiday"\] details=\[\] ' }
                # The Note details dialog: past the name field, Add detail
                # shows its field.
                @{ Page = 'Space'; Action = 'Add a detail'; Pointer = 'note-details-add-detail', 'note-details-add-field'
                    Keys = 'tab', 'enter', 'wait:note-details-add-field', 'type:status: draft', 'enter'
                    Expect = '^space-details snapshot=\d+ names=\["Holiday"\] details=\["status: draft"\] ' }
                @{ Page = 'Space'; Action = 'Change a detail'; Pointer = 'note-details-edit'
                    Keys = 'shift-tab', 'shift-tab', 'enter', 'ctrl-a', 'type:done', 'enter'
                    Expect = '^space-details snapshot=\d+ names=\["Holiday"\] details=\["status: done"\] ' }
                # The key before the value renames the same way.
                @{ Page = 'Space'; Action = 'Rename a detail''s key'; Pointer = 'note-details-key'
                    Keys = 'shift-tab', 'enter', 'ctrl-a', 'type:state', 'enter'
                    Expect = '^space-details snapshot=\d+ names=\["Holiday"\] details=\["state: done"\] ' }
                @{ Page = 'Space'; Action = 'Remove a detail'; Pointer = 'note-details-remove'
                    Keys = 'tab', 'tab', 'enter'
                    Expect = '^space-details snapshot=\d+ names=\["Holiday"\] details=\[\] ' }
                # A removed `x` leaves the keys in Add detail's field; back
                # past Add name's field is the other name's `x`, and with it
                # gone the keys go on to Add name's field.
                @{ Page = 'Space'; Action = 'Remove another name'; Pointer = 'note-details-name-remove'
                    Keys = 'shift-tab', 'shift-tab', 'enter'
                    Expect = '^space-tags snapshot=\d+ space="Seeded Space \d" .* focus=details-name '; After = ' focus=details-name-remove:0 ' }
                # Esc in an empty field closes the dialog, and the keys go back
                # to the details line.
                @{ Page = 'Space'; Action = 'Close the note''s details'; Pointer = @()
                    Keys = 'escape'
                    Expect = '^space-tags snapshot=\d+ space="Seeded Space \d" .* focus=details ' }
            )
        }
        # A note page's menu, by the keys alone: its History, its cover and
        # its outline. Back from the text are the Dock's five tools, then the
        # `...`, whose menu opens on Star.
        @{
            Name = 'note-menu'
            Actions = @(
                @{ Page = 'Space'; Action = 'Add a cover from the note''s menu'; Pointer = 'note-menu-cover-add'
                    Keys = 'wait:home-content', 'tab*3', 'enter', 'wait:note-name', 'answer:images\photo.jpg', 'shift-tab*6', 'enter', 'wait:note-menu-cover-add', 'tab*8', 'enter', 'wait:note-cover' }
                # Up shows more of the picture's top, a twentieth a press.
                @{ Page = 'Space'; Action = 'Move the picture in its cover'; Pointer = 'note-menu-cover-reposition', 'cover-reposition', 'cover-save'
                    Keys = 'enter', 'wait:note-menu-cover-reposition', 'tab*9', 'enter', 'wait:cover-save', 'up', 'up', 'down', 'up', 'enter', 'wait:cover-reposition'
                    Dump = '^cover 600$' }
                @{ Page = 'Space'; Action = 'Leave the picture where it was'; Pointer = 'cover-cancel'
                    Keys = 'shift-tab*6', 'enter', 'wait:note-menu-cover-reposition', 'tab*9', 'enter', 'wait:cover-cancel', 'up*3', 'escape', 'wait:cover-reposition'
                    Dump = '^cover 600$' }
                # The slider's Cancel, past Tab, takes its own Enter.
                @{ Page = 'Space'; Action = 'Cancel by its button'; Pointer = 'cover-cancel'
                    Keys = 'shift-tab*6', 'enter', 'wait:note-menu-cover-reposition', 'tab*9', 'enter', 'wait:cover-cancel', 'up*2', 'tab', 'enter', 'wait:cover-reposition'
                    Dump = '^cover 600$' }
                @{ Page = 'Space'; Action = 'Open the outline from the note''s menu'; Pointer = 'note-menu-outline', 'outline-close', 'outline-row'
                    Keys = 'type:# First', 'enter', 'type:words', 'shift-tab*6', 'enter', 'wait:note-menu-outline', 'tab*7', 'enter', 'wait:outline-row' }
                # The outline has the keys: its x, then each heading, which
                # puts the caret at it.
                @{ Page = 'Space'; Action = 'Go to a heading from the outline'; Pointer = @()
                    Keys = 'tab*2', 'enter', 'type:The ', 'pause:300'
                    Dump = '^h1 \[\] "The First"$' }
            )
        }
        @{
            Name = 'history'
            Actions = @(
                # Opening History keeps the note as it stands, so the second
                # time its list has the note as it was the first.
                @{ Page = 'Space'; Action = 'Open a note''s History from its menu'; Pointer = 'note-menu-history'
                    Keys = 'wait:home-content', 'tab*3', 'enter', 'wait:note-name', 'type:Early', 'shift-tab*6', 'enter', 'wait:note-menu-history', 'tab*6', 'enter', 'wait:history-row#1', 'escape', 'type:Late',
                    'shift-tab*6', 'enter', 'wait:note-menu-history', 'tab*6', 'enter', 'wait:history-row#2' }
                # Its list opens on Now; the version picked shows in the note's
                # place, with Restore and Back above it.
                @{ Page = 'Space'; Action = 'Go back to the note as it is now'; Pointer = 'history-back'
                    Keys = 'down*2', 'enter', 'wait:history-back', 'shift-tab*3', 'enter', 'pause:300'
                    Expect = '^space-tags snapshot=\d+ space="' }
                @{ Page = 'Space'; Action = 'Restore a version'; Pointer = 'history-restore'
                    Keys = 'shift-tab*6', 'enter', 'wait:note-menu-history', 'tab*6', 'enter', 'wait:history-row#2', 'down*2', 'enter', 'wait:history-restore', 'shift-tab*4', 'enter', 'pause:500'
                    Dump = '^p \[\] "Early"$' }
            )
        }
        # A cover added, changed and taken off, from the menu of the note's
        # row, whose ... is one stop after it.
        @{
            Name = 'cover'
            Seed = '1'
            Actions = @(
                @{ Page = 'Space'; Action = 'Add a cover from a row''s menu'; Pointer = 'row-menu-cover-add', 'note-cover'
                    Keys = 'wait:note-name', 'answer:images\photo.jpg', 'shift-tab*10', 'enter', 'wait:row-menu-cover-add', 'tab*8', 'enter', 'wait:note-cover' }
                @{ Page = 'Space'; Action = 'Change the cover from a row''s menu'; Pointer = 'row-menu-cover-change'
                    Keys = 'answer:images\tall.png', 'tab', 'enter', 'wait:row-menu-cover-change', 'tab*8', 'enter', 'pause:600', 'tab', 'enter', 'wait:row-menu-cover-change', 'escape'
                    Dump = '^p \[\] ""$' }
                @{ Page = 'Space'; Action = 'Take the cover off from a row''s menu'; Pointer = 'row-menu-cover-remove'
                    Keys = 'enter', 'wait:row-menu-cover-remove', 'tab*10', 'enter', 'pause:300', 'tab', 'enter', 'wait:row-menu-cover-add' }
            )
        }
        # The page's Undo, Redo and Zoom: Tab goes on past them, and Enter
        # presses them, so the note's text stays as it was typed.
        @{
            Name = 'page-bar'
            Seed = '1'
            Actions = @(
                @{ Page = 'Space'; Action = 'Undo from the page''s bar'; Pointer = 'pane-undo'
                    Keys = 'wait:note-name', 'type:One', 'pause:1200', 'type: two', 'pause:1200', 'type: three', 'shift-tab*21', 'enter', 'pause:300', 'shift-tab*21', 'enter', 'pause:300'
                    Dump = '^p \[\] "One two"$' }
                @{ Page = 'Space'; Action = 'Redo from the page''s bar'; Pointer = 'pane-redo'
                    Keys = 'shift-tab*20', 'enter', 'pause:300'
                    Dump = '^p \[\] "One two"$' }
                @{ Page = 'Space'; Action = 'Tab past the page''s bar'; Pointer = 'zoom-percent', 'tab-actions'
                    Keys = 'shift-tab*21', 'tab*3', 'enter', 'wait:tab-actions-new' }
            )
        }
        # Folders, by a folder row's ... and its Shift+F10, with AI apps on.
        @{
            Name = 'folders'
            Seed = '2'
            Actions = @(
                @{ Page = 'Settings'; Action = 'Turn AI apps on'; Pointer = 'settings-mcp-enabled'
                    Keys = 'wait:note-name', 'ctrl-p', 'wait:palette-field', 'type:AI apps', 'pause:200', 'enter', 'wait:settings-mcp-enabled', 'tab', 'enter', 'pause:900'
                    Dump = '^mcp.json .*"enabled": true' }
                @{ Page = 'Settings'; Action = 'Choose what AI apps do with shared notes'; Pointer = 'settings-mcp-notes'
                    Keys = 'tab', 'enter', 'tab*3', 'enter', 'pause:300'
                    Dump = '^mcp.json .*"notes_access": "read_write"' }
                @{ Page = 'Settings'; Action = 'Let AI apps use the Trash'; Pointer = 'settings-mcp-trash'
                    Keys = 'tab*2', 'enter', 'pause:300'
                    Dump = '^mcp.json .*"allow_trash": true' }
                @{ Page = 'Settings'; Action = 'Change the sharing tag'; Pointer = 'settings-mcp-tag', 'settings-mcp-tag-apply'
                    Keys = 'tab', 'ctrl-a', 'type:helpers', 'tab', 'enter', 'pause:300'
                    Dump = '^mcp.json .*"allowlist_tag": "helpers"' }
                @{ Page = 'Settings'; Action = 'Let AI apps see the tasks and the timer'; Pointer = 'settings-mcp-tasks', 'settings-mcp-timer'
                    Keys = 'tab', 'enter', 'tab', 'enter', 'pause:300'
                    Dump = '^mcp.json .*"allow_tasks": true.*"allow_timer": true' }
                @{ Page = 'Notes bar'; Action = 'Make a folder and name it'; Pointer = 'tree-new-folder', 'folder-rename-field'
                    Keys = 'escape', 'shift-tab*15', 'enter', 'wait:folder-rename-field', 'type:Work', 'enter', 'pause:300'
                    Dump = '^folder "Work"' }
                # The new folder's ... has the keys.
                @{ Page = 'Notes bar'; Action = 'Share a folder with AI apps'; Pointer = 'folder-more', 'folder-share'
                    Keys = 'enter', 'wait:folder-share', 'tab*4', 'enter', 'pause:300'
                    Dump = '^folder "Work" shared$' }
                @{ Page = 'Notes bar'; Action = 'Make a folder inside'; Pointer = 'folder-new-folder'
                    Keys = 'shift-f10', 'wait:folder-new-folder', 'tab*2', 'enter', 'wait:folder-rename-field', 'type:Trips', 'enter', 'wait:tree-folder#1' }
                @{ Page = 'Notes bar'; Action = 'Rename a folder from its row'; Pointer = 'folder-rename'
                    Keys = 'shift-tab', 'shift-f10', 'wait:folder-rename', 'tab*3', 'enter', 'wait:folder-rename-field', 'type:Jour', 'window:away', 'type:neys', 'enter', 'pause:300'
                    Dump = '^folder "Work/Journeys"' }
                @{ Page = 'Notes bar'; Action = 'Make a note in a folder'; Pointer = 'folder-new-page'
                    Keys = 'enter', 'wait:folder-new-page', 'enter', 'pause:300'
                    Expect = '^space-tags snapshot=\d+ space="Untitled" ' }
                # The note's folder shares it, so AI apps, turned off, ask
                # before they are on again, with the keys on Cancel. Cancel
                # and Escape both give them back to the switch.
                @{ Page = 'Settings'; Action = 'Keep a shared note from AI apps'; Pointer = 'settings-mcp-on-cancel'
                    Keys = 'ctrl-p', 'wait:palette-field', 'type:AI apps', 'pause:200', 'enter', 'wait:settings-mcp-enabled', 'tab', 'enter', 'pause:900', 'enter', 'wait:settings-mcp-on-cancel', 'enter', 'pause:300', 'enter', 'wait:settings-mcp-on-ask', 'escape', 'pause:300', 'enter', 'wait:settings-mcp-on-ask' }
                @{ Page = 'Settings'; Action = 'Turn AI apps on and share it'; Pointer = 'settings-mcp-on-yes'
                    Keys = 'tab', 'enter', 'pause:900'
                    Dump = '^mcp.json .*"enabled": true' }
                # Shared notes asks the same from Off. It asks again after
                # Cancel and after Escape, so it was still Off.
                @{ Page = 'Settings'; Action = 'Keep shared notes Off'; Pointer = 'settings-mcp-on-cancel'
                    Keys = 'tab', 'enter', 'tab', 'enter', 'pause:300', 'enter', 'tab*2', 'enter', 'wait:settings-mcp-on-cancel', 'enter', 'pause:300', 'enter', 'tab*3', 'enter', 'wait:settings-mcp-on-ask', 'escape', 'pause:300', 'enter', 'tab*3', 'enter', 'wait:settings-mcp-on-ask' }
                @{ Page = 'Settings'; Action = 'Take shared notes from Off to Read and write'; Pointer = 'settings-mcp-on-yes'
                    Keys = 'tab', 'enter', 'pause:300'
                    Dump = '^mcp.json .*"notes_access": "read_write"' }
            )
        }
        # The Trash. A note moved there or back leaves the keys on the bar,
        # whose foot, the Trash itself, is the stop after the last row.
        @{
            Name = 'trash'
            Seed = '2'
            Actions = @(
                @{ Page = 'Notes bar'; Action = 'Put a note back from the Trash'; Pointer = 'notes-trash-toggle', 'row-restore'
                    Keys = 'wait:note-name', 'shift-tab*10', 'enter', 'wait:row-menu-trash', 'shift-tab', 'enter', 'pause:400', 'tab*9', 'enter', 'wait:row-restore', 'shift-tab*2', 'enter', 'wait:spaces-empty' }
                # Its first press asks, the second deletes.
                @{ Page = 'Notes bar'; Action = 'Delete a note for good'; Pointer = 'row-delete'
                    Keys = 'tab*6', 'enter', 'pause:300', 'shift-tab', 'enter', 'wait:row-menu-trash', 'shift-tab', 'enter', 'pause:400', 'tab*9', 'enter', 'wait:row-delete', 'shift-tab', 'enter*2', 'wait:spaces-empty' }
                @{ Page = 'Notes bar'; Action = 'Empty the Trash'; Pointer = 'trash-empty'
                    Keys = 'tab*6', 'enter', 'pause:300', 'shift-tab', 'enter', 'wait:row-menu-trash', 'shift-tab', 'enter', 'pause:400', 'tab*7', 'enter', 'wait:trash-empty', 'shift-tab*5', 'enter*2', 'wait:spaces-empty' }
            )
        }
        # A PDF note: from the bar, past the first, whose file has moved.
        @{
            Name = 'pdf'
            Seed = '--pdfs'
            Actions = @(
                @{ Page = 'PDF'; Action = 'Open a PDF note from the bar'; Pointer = @()
                    Keys = 'wait:home-content', 'ctrl-2', 'pause:200', 'ctrl-2', 'wait:spaces-list-keys', 'tab*7', 'enter', 'pause:300', 'ctrl-2', 'pause:200', 'ctrl-2', 'wait:spaces-list-keys', 'tab*9', 'enter', 'wait:pdf-ready' }
                # Past the marks, undo and redo.
                @{ Page = 'PDF'; Action = 'Go to a page from the PDF''s bar'; Pointer = 'page-number', 'page-field'
                    Keys = 'tab*4', 'enter', 'wait:page-field', 'escape', 'alt-g', 'wait:page-field', 'type:1', 'enter', 'wait:pdf-ready' }
                @{ Page = 'PDF'; Action = 'Zoom from the PDF''s bar'; Pointer = 'zoom-percent'
                    Keys = 'tab*5', 'enter', 'wait:zoom-step', 'escape' , 'wait:pdf-ready' }
                # Past the dialog's Close is 50%.
                @{ Page = 'PDF'; Action = 'Pick a step of the zoom'; Pointer = 'zoom-step', 'zoom-fit'
                    Keys = 'tab*5', 'enter', 'wait:zoom-step', 'tab*2', 'enter', 'pause:300'
                    Dump = '^tabs.json .*"zooms": ?\{[^}]*: ?0\.5' }
                @{ Page = 'PDF'; Action = 'Find in a PDF and close it'; Pointer = 'pdf-find-button', 'pdf-find-close'
                    Keys = 'ctrl-f', 'type:the', 'enter', 'wait:pdf-find-count', 'wait:pdf-find-close', 'escape', 'wait:pdf-ready' }
                @{ Page = 'PDF'; Action = 'Take a drawing tool on a PDF'; Pointer = 'bar-highlighter'
                    Keys = 'ctrl-d', 'wait:bar-highlighter', 'h', 'wait:bar-medium' }
            )
        }
        # The looks: what each choice writes is in its settings file.
        @{
            Name = 'looks'
            Seed = '1'
            Actions = @(
                @{ Page = 'Settings'; Action = 'Choose the appearance'; Pointer = 'settings-appearance'
                    Keys = 'wait:note-name', 'ctrl-,', 'wait:settings-language', 'tab*3', 'enter', 'pause:200'
                    Dump = '^appearance.json .*"appearance":"dark"' }
                @{ Page = 'Settings'; Action = 'Choose the accent'; Pointer = 'settings-accent'
                    Keys = 'tab*5', 'enter', 'pause:200'
                    Dump = '^appearance.json .*"accent":"teal"' }
                @{ Page = 'Settings'; Action = 'Choose the toolbar'; Pointer = 'settings-toolbar'
                    Keys = 'tab*2', 'enter', 'pause:200'
                    Dump = '^appearance.json .*"toolbar":"ribbon"' }
                @{ Page = 'Settings'; Action = 'Choose the language'; Pointer = 'settings-language'
                    Keys = 'tab', 'enter', 'pause:300', 'tab*2', 'enter', 'pause:300'
                    Dump = '^appearance.json .*"language":"' }
                @{ Page = 'Settings'; Action = 'Choose the cursors'; Pointer = 'settings-cursors'
                    Keys = 'tab*2', 'enter', 'pause:200'
                    Dump = '^appearance.json .*"cursors":"system"' }
                # Past Cursors are the companion's four, the reminders' ten,
                # then the dots, the grid and Vim.
                @{ Page = 'Settings'; Action = 'Hide the dots'; Pointer = 'settings-dots'
                    Keys = 'tab*15', 'enter', 'pause:200'
                    Dump = '^drawing.json .*"dots":false' }
                @{ Page = 'Settings'; Action = 'Snap to the grid'; Pointer = 'settings-snap'
                    Keys = 'tab', 'enter', 'pause:200'
                    Dump = '^drawing.json .*"snap":true' }
                @{ Page = 'Settings'; Action = 'Turn Vim keys on'; Pointer = 'settings-vim'
                    Keys = 'tab', 'enter', 'pause:200'
                    Dump = '^drawing.json .*"vim":true' }
            )
        }
        # Two panes: Split, the divider, a note of the new tab's list, and F6.
        @{
            Name = 'panes'
            Seed = '2'
            Actions = @(
                @{ Page = 'Window'; Action = 'Split the window'; Pointer = 'pane-divider'
                    Keys = 'wait:note-name', 'ctrl-\', 'wait:pane-divider', 'wait:recent-note' }
                @{ Page = 'Window'; Action = 'Widen a pane'; Pointer = 'pane-divider'
                    Keys = 'f6', 'shift-tab', 'left*2', 'pause:200'
                    Dump = '^tabs.json .*"share":0.4[56]' }
                @{ Page = 'Window'; Action = 'Open a recent note in the other pane'; Pointer = 'recent-note'
                    Keys = 'tab', 'down', 'enter', 'pause:300', 'type:Beside'
                    Dump = '^p \[\] "Beside"$' }
                @{ Page = 'Window'; Action = 'Give the first pane the keys'; Pointer = 'pane'
                    Keys = 'f6', 'type:First', 'pause:200'
                    Dump = '^p \[\] "First"$' }
            )
        }
        # The board: a card and its sheet, a column by its menu, and what
        # narrows the cards. Escape gives the keys back each time, so each
        # action starts where the one before it began.
        # A new board's columns are named in the interface's language.
        @{
            Name = 'board-german'
            Seed = '1'
            Args = '--language', 'de'
            Actions = @(
                @{ Page = 'Board'; Action = 'Show the board in German'; Pointer = @()
                    Keys = 'wait:note-name', 'ctrl-4', 'wait:tasks-add', 'escape', 'tab*6', 'enter', 'wait:board', 'tab*3', 'enter', 'wait:board-add-card-field', 'type:Miete', 'enter', 'escape'
                    Dump = '^card "Miete" in "Zu erledigen" ' }
            )
        }
        @{
            Name = 'board'
            Seed = '1'
            Actions = @(
                @{ Page = 'Board'; Action = 'Show the board'; Pointer = @()
                    Keys = 'wait:note-name', 'ctrl-4', 'wait:tasks-add', 'escape', 'tab*6', 'enter', 'wait:board' }
                @{ Page = 'Board'; Action = 'Add a card'; Pointer = 'board-add-card', 'board-add-card-field'
                    Keys = 'tab*3', 'enter', 'wait:board-add-card-field', 'type:Pay rent', 'enter', 'escape'
                    Dump = '^card "Pay rent" in "Doing" ' }
                # Past the header's four and the column's name and menu is the
                # card; past the rest of the board its sheet.
                @{ Page = 'Board'; Action = 'Give a card a colour in its sheet'; Pointer = 'board-card', 'card-cover'
                    Keys = 'tab*7', 'enter', 'wait:card-cover', 'tab*13', 'space'
                    Dump = '^card "Pay rent" .* colour Red ' }
                @{ Page = 'Board'; Action = 'Give a card a new label'; Pointer = 'card-labels-pick', 'card-label-new'
                    Keys = 'shift-tab*2', 'enter', 'wait:card-label-new', 'type:Home', 'enter', 'escape'
                    Dump = '^card "Pay rent" .* labels 1 ' }
                @{ Page = 'Board'; Action = 'Describe a card and add a step'; Pointer = 'card-description', 'card-step-add'
                    Keys = 'tab*10', 'type:Before noon', 'tab', 'type:Find the bill', 'enter', 'type:Sign it', 'enter'
                    Dump = '^card "Pay rent" .* labels 1 about "Before noon"$' }
                # Back from Add a step: the last step's x, words and box.
                @{ Page = 'Board'; Action = 'Take a step off a card, reword one and check it'; Pointer = 'card-step-remove', 'card-step-field', 'card-step-check'
                    Keys = 'shift-tab', 'enter', 'pause:200', 'shift-tab*2', 'enter', 'wait:card-step-field', 'ctrl-a', 'type:Pay it', 'enter', 'pause:200', 'shift-tab*3', 'space', 'pause:200', 'tab*3'
                    Dump = '^card "Pay rent" .* steps 1/1 ' }
                @{ Page = 'Board'; Action = 'Save a card''s sheet'; Pointer = 'inspector-save'
                    Keys = 'tab*8', 'enter', 'wait:board' }
                # The sheet closed, its card has the keys.
                @{ Page = 'Board'; Action = 'Move a card to the next column'; Pointer = @()
                    Keys = 'ctrl-shift-right', 'pause:300'
                    Dump = '^card "Pay rent" in "Doing" ' }
                @{ Page = 'Board'; Action = 'Rename a column from its menu'; Pointer = 'board-column-menu', 'board-menu-rename', 'board-rename'
                    Keys = 'shift-tab*4', 'enter', 'wait:board-menu-rename', 'tab', 'enter', 'wait:board-rename', 'window:away', 'ctrl-a', 'type:Next', 'enter'
                    Dump = '^column "Next"( done)?$' }
                @{ Page = 'Board'; Action = 'Make a column the done one'; Pointer = 'board-menu-done'
                    Keys = 'enter', 'wait:board-menu-done', 'tab*2', 'enter', 'pause:300'
                    Dump = '^column "Next" done$' }
                # The field is still there when the person comes back from another
                # window, and so is every other field a 'window:away' follows.
                @{ Page = 'Board'; Action = 'Add a column'; Pointer = 'board-add-column', 'board-add-column-field'
                    Keys = 'tab*10', 'enter', 'wait:board-add-column-field', 'window:away', 'type:Later', 'enter', 'pause:300', 'escape', 'pause:200'
                    Dump = '^column "Later"$' }
                @{ Page = 'Board'; Action = 'Show only the cards due today'; Pointer = 'board-filter-dues', 'board-filter-due'
                    Keys = 'tab', 'enter', 'wait:board-filter-due', 'tab*2', 'enter', 'wait:board-filter-clear' }
            )
        }
        @{
            Name = 'keys-sheet'
            Actions = @(
                # Ctrl+/ opens the keys sheet with the keys in its filter, the
                # page's group first; the note's `...` menu, Settings' Keys row,
                # and the palette's Keyboard shortcuts open it too.
                @{ Page = 'Keys sheet'; Action = 'Open the keyboard shortcuts'; Pointer = 'note-menu-keys'
                    Keys = 'wait:home-content', 'tab*3', 'enter', 'wait:note-name', 'ctrl-/', 'wait:keys-sheet-field'
                    Expect = '^keys-sheet open=true first="Page" rows=\d+ query="" ' }
                # Bold, and Vim mode's A screen up.
                @{ Page = 'Keys sheet'; Action = 'Find a shortcut by its keys'; Pointer = 'keys-sheet-field'
                    Keys = 'type:ctrl+b'
                    Expect = '^keys-sheet open=true .* rows=2 query="ctrl\+b" ' }
                @{ Page = 'Keys sheet'; Action = 'Walk the shortcuts'; Pointer = @()
                    Keys = 'ctrl-a', 'type:table', 'down', 'down', 'up', 'wait:keys-sheet-row#1' }
                @{ Page = 'Keys sheet'; Action = 'Close the keyboard shortcuts'; Pointer = @()
                    Keys = 'escape'
                    Expect = '^keys-sheet open=false ' }
                @{ Page = 'Keys sheet'; Action = 'Open and close them by F1'; Pointer = @()
                    Keys = 'f1', 'wait:keys-sheet-field', 'f1'
                    Expect = '^keys-sheet open=false ' }
                @{ Page = 'Keys sheet'; Action = 'Open them from the palette'; Pointer = @()
                    Keys = 'ctrl-p', 'wait:palette-field', 'type:Keyboard shortcuts', 'enter', 'wait:keys-sheet-field', 'escape'
                    Expect = '^keys-sheet open=false '; After = '^palette-run action=key_sheet::ToggleKeys$' }
            )
        }
        @{
            Name = 'long-list'
            Seed = '25'
            Actions = @(
                @{ Page = 'Notes bar'; Action = 'Walk the list past the rows in view'; Pointer = @()
                    Keys = @('wait:note-name', 'ctrl-2', 'ctrl-2', 'wait:spaces-list-keys', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab',
                        'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down',
                        'up', 'up', 'up', 'up', 'up', 'up', 'up', 'up', 'up', 'up', 'up', 'up', 'up', 'up', 'up', 'up', 'up', 'up', 'up', 'up', 'up', 'up', 'up', 'up', 'up', 'up', 'up', 'up', 'up', 'up', 'enter')
                    Expect = '^space-tags snapshot=\d+ space="Seeded Space 16" ' }
            )
        }
        @{
            Name = 'canvas'
            Args = '--report-canvas'
            Actions = @(
                # A box made by Enter starts at the view's centre, {cx} and
                # {cy}: the view's corner plus half its measured size, less
                # 13 units, 196 wide. Esc after typing leaves the box picked,
                # and a second Esc lets it go.
                @{ Page = 'Canvas'; Action = 'Make a text box at the view''s centre'; Pointer = @()
                    Keys = 'wait:home-content', 'tab*3', 'enter', 'wait:note-name', 'ctrl-2', 'ctrl-2', 'wait:spaces-list-keys', 'tab', 'tab', 'enter', 'wait:new-canvas', 'enter', 'wait:note-name', 'enter', 'type:One', 'escape'
                    Expect = '^canvas-box seq=0 .* origin={cx+0},{cy-13} width=196\.00 '; After = '^canvas snapshot=\d+ .* boxes=0 '; Dump = '^p \[\] "One(More)?"$' }
                @{ Page = 'Canvas'; Action = 'Pan the view'; Pointer = @()
                    Keys = 'escape', 'shift-right', 'down'
                    Expect = '^canvas snapshot=\d+ view=160\.00,0\.00 zoom=1\.000000 '; After = '^canvas snapshot=\d+ view=-40\.00,-40\.00 .* pointer=idle boxes=1 ' }
                @{ Page = 'Canvas'; Action = 'Pick the boxes in turn'; Pointer = @()
                    # Past the last box Tab goes on to the page's Undo and
                    # Redo, and Shift+Tab comes back to the canvas.
                    Keys = 'enter', 'type:Two', 'escape', 'tab*2', 'shift-tab*3'
                    Expect = '^canvas snapshot=\d+ .* pointer=selected boxes=2 caret=- picked=0 '; After = '^canvas snapshot=\d+ .* pointer=editing boxes=2 ' }
                # Tab and Shift+Tab end on the first box, which the next keys move.
                @{ Page = 'Canvas'; Action = 'Move a box'; Pointer = @()
                    Keys = 'right', 'shift-down'
                    Expect = '^canvas-box seq=0 .* origin={cx+10},{cy+37} width=196\.00 '; After = '^canvas snapshot=\d+ .* pointer=selected boxes=2 caret=- picked=0 ' }
                @{ Page = 'Canvas'; Action = 'Resize a box'; Pointer = @()
                    Keys = 'alt-shift-left', 'alt-right'
                    Expect = '^canvas-box seq=0 .* origin={cx+10},{cy+37} width=156\.00 '; After = '^canvas-box seq=0 .* origin={cx+10},{cy+37} width=196\.00 ' }
                @{ Page = 'Canvas'; Action = 'Undo and redo a move or a resize by keys'; Pointer = @()
                    Keys = 'ctrl-z', 'ctrl-z', 'ctrl-z', 'ctrl-y'
                    Expect = '^canvas-box seq=0 .* origin={cx+10},{cy-13} width=196\.00 '; After = '^canvas-box seq=0 .* width=156\.00 '; Dump = '^box 0 {cx+10},{cy+37} 196$' }
                @{ Page = 'Canvas'; Action = 'Zoom the view'; Pointer = @()
                    Keys = 'ctrl--', 'ctrl--', 'pause:800', 'ctrl-0', 'ctrl-='
                    Expect = '^canvas snapshot=\d+ .* zoom=0\.840896 '; After = '^canvas-box seq=0 .* width=156\.00 ' }
                # A click picks a box and a double-click writes in it; Enter is
                # the key for both, as Write is in the settings row. The canvas
                # lines carry no time, so each names the line it comes after.
                @{ Page = 'Canvas'; Action = 'Type in a picked box'; Pointer = 'panel-write'
                    Keys = 'pause:600', 'enter', 'type:More', 'escape', 'pause:800'
                    Dump = '^p \[\] "OneMore"$' }
                @{ Page = 'Canvas'; Action = 'Zoom to the pick'; Pointer = 'panel-zoom-to'
                    Keys = 'shift-2', 'pause:1500'
                    Expect = '^canvas snapshot=\d+ view=\S+ zoom=1\.000000 size=\S+ pointer=selected boxes=2 '; After = '^canvas snapshot=\d+ .* pointer=editing boxes=2 caret=0:3-0:3 ' }
                @{ Page = 'Canvas'; Action = 'Fit everything'; Pointer = @()
                    Keys = 'shift-1', 'pause:1500'
                    Expect = '^canvas snapshot=\d+ view=(?!68\.00,43\.00 )\S+ zoom=(0\.\d+|1\.000000) size=\S+ pointer=selected boxes=2 '; After = '^canvas snapshot=\d+ view=68\.00,43\.00 zoom=1\.000000 ' }
                # Ctrl+L aims a line from the picked box, and N makes a box beside
                # it joined to it, as the menu a line let go on empty canvas opens
                # does; `?? ` in it makes it a flashcard.
                @{ Page = 'Canvas'; Action = 'Make a joined box beside the pick'; Pointer = @()
                    Keys = 'ctrl-l', 'n', 'type:Three', 'escape', 'pause:800'
                    Expect = '^canvas-wiring connections=1 '; After = '^canvas snapshot=\d+ view=163\.00,38\.00 zoom=1\.000000 ' }
                @{ Page = 'Canvas'; Action = 'Delete a picked box'; Pointer = 'panel-delete'
                    Keys = 'delete', 'pause:400'
                    Expect = '^canvas-wiring connections=0 '; After = '^canvas-wiring connections=1 ' }
                # K opens Link card... from the empty canvas's menu at the view's
                # middle; a blank title shows the address.
                @{ Page = 'Canvas'; Action = 'Make a link card'; Pointer = 'link-card-form', 'link-card-add'
                    Keys = 'escape', 'k', 'wait:link-card-form', 'type:example.com', 'enter', 'pause:400'
                    Dump = '^link-card \[\] "https://example.com" "https://example.com"$' }
                # N opens the Note card button's picker, as the line menu's Note
                # card does; its last row makes a page of the name typed.
                @{ Page = 'Canvas'; Action = 'Make a note card'; Pointer = 'bar-note-card', 'card-pick', 'card-pick-row'
                    Keys = 'escape', 'n', 'wait:card-pick', 'type:Plan', 'enter', 'pause:400'
                    Dump = '^note-card \S+ \[\] "" "Plan"$' }
                @{ Page = 'Canvas'; Action = 'Open what a picked card shows'; Pointer = 'panel-open'
                    Keys = 'enter', 'pause:400'
                    Expect = '^tabs snapshot=\d+ .*tabs=\[.*"Plan"\] active=2 ' }
            )
        }
    )
    # Actions the keys reach whose press the check leaves to another script.
    Reached = @(
        @{ Page = 'Space'; Action = 'Cut, copy, paste, and select all from a table''s menu'; Pointer = 'menu-cut', 'menu-copy', 'menu-paste', 'menu-select-all'
            Reason = 'The table walk opens the menu by Shift+F10 and passes them; their keys are Ctrl+X, Ctrl+C, Ctrl+V, and Ctrl+A, which check-pages.ps1 drives.' }
        @{ Page = 'Tasks'; Action = 'Open a task''s details from its row'; Pointer = 'task-more'
            Reason = 'The walks pass the row''s ... , which opens the task''s details sheet as a click on its name does; the row menu opens by a right-click, which check-repeats.ps1 drives.' }
        @{ Page = 'Tasks'; Action = 'A task''s estimate and repeat from its row menu, and the search behind the icon'; Pointer = 'task-menu-estimate', 'task-menu-repeat', 'task-menu-repeat-off', 'tasks-search'
            Reason = 'The walks pass them in the row menu and the header; check-repeats.ps1 presses Estimate and Repeat, and the icon opens Filter tasks, whose field and Save filter the list.' }
        @{ Page = 'Focus'; Action = 'Show the history under the card'; Pointer = 'focus-history'
            Reason = 'A tab stop the walks pass, and the keys scroll the page to a session they reach; check-focus.ps1 presses it.' }
        @{ Page = 'Search'; Action = 'Browse files from the search field''s end'; Pointer = 'search-browse'
            Reason = 'Ctrl+O and the list''s last row, Browse files, open the same open dialog; check-search.ps1 walks the rows to it by the arrows.' }
        @{ Page = 'Notes bar'; Action = 'Dismiss a notice'; Pointer = 'notice-dismiss'
            Reason = 'The notice floats over the window, so its Undo and x are the last tab stops, past the bar''s rows; check-notes.ps1 and check-tags.ps1 press them.' }
        @{ Page = 'Settings'; Action = 'The reminders'' switches and their test'; Pointer = 'settings-reminder-test', 'settings-reminder-hold', 'settings-move-every', 'settings-move-sound'
            Reason = 'The looks walk passes them on its way to the drawing settings; Test would show a real Windows notification.' }
        @{ Page = 'Settings'; Action = 'Restore and restart'; Pointer = 'settings-restore-yes'
            Reason = 'The walk to Cancel passes it; pressing it restarts Flumen, which check-backup.ps1 covers.' }
        @{ Page = 'Floating mode'; Action = 'The bar''s time, Open Flumen, chips, type list, and timer buttons'; Pointer = 'float-time', 'float-back', 'float-open', 'float-start', 'float-kind', 'float-dest', 'float-due',
            'float-tags', 'float-tag-field', 'float-tag', 'float-tag-new'
            Reason = 'The walks run with --no-companion; check-float.ps1 walks the bar by Tab, Shift+Tab, Enter, and Esc.' }
        @{ Page = 'Settings'; Action = 'Show the keyboard shortcuts from Settings'; Pointer = 'settings-keys-sheet'
            Reason = 'A tab stop at the foot of General, below the rows the home walk reaches; Ctrl+/ and F1 are its keys, which the keys-sheet walk drives.' }
        @{ Page = 'Tasks'; Action = 'The task sheet''s x, Save, its linked note, and its due, reminder, repeat, and estimate rows'; Pointer = 'inspector-close', 'inspector-note', 'inspector-prop-due', 'inspector-prop-reminder', 'inspector-prop-repeat', 'inspector-prop-estimate'
            Reason = 'Tab stops of the task''s sheet the tasks walk passes on its way to Link, Delete, and Start Focus; Esc closes the sheet as its x does, check-tasks.ps1 presses the x, and check-tabs.ps1 the linked note.' }
        @{ Page = 'Focus'; Action = 'The Focus page''s study links, a picked note''s x, and the history''s filters and Back'; Pointer = 'focus-study-due', 'focus-study-cards', 'focus-space-clear', 'history-filter'
            Reason = 'Tab stops the timer walks pass; the history walk waits on Back. No walk presses them yet.' }
        @{ Page = 'Notes bar'; Action = 'The bar''s foot, its Scratch place, its new-folder button, the new menu''s items, saved filters, tag colours, and the note menu''s History, Outline, and Link'
            Pointer = 'notes-scratch', 'notes-study-due', 'new-folder', 'new-open', 'new-open-folder', 'filter-save', 'filter-study-tags', 'manage-colour', 'notice-undo',
            'picker-add', 'row-menu-history', 'row-menu-link', 'row-menu-outline', 'tags-dialog-manage'
            Reason = 'Tab stops and menu items the spaces and backup walks pass on the way to the controls they press. No walk presses them yet.' }
        @{ Page = 'Space'; Action = 'A note page''s cover: Add cover in the page''s bar, the note menu''s Add, Change, and Remove cover, and the cover''s Change, Reposition, Remove, Save, and Cancel'
            Pointer = 'cover-add', 'cover-change', 'cover-remove', 'note-menu-cover-change', 'note-menu-cover-remove'
            Reason = 'Tab stops on the page''s bar and over the cover, and items of the note menu the keys open; each opens a file picker or acts on a picked image, which no walk has. No walk presses them yet.' }
        @{ Page = 'Space'; Action = 'The note heading''s star, tags, and linked-from line, the details'' name and tags, the tab strip''s ..., and Export Markdown'
            Pointer = 'note-star', 'note-heading-add-tag', 'linked-from', 'note-details-tags', 'note-details-rename', 'settings-export-all'
            Reason = 'Tab stops the walks pass; the star and tags are also in the note''s menu, which the walks press. No walk presses them yet.' }
        @{ Page = 'Review'; Action = 'Undo, Edit, Skip, and Suspend in the review''s head'; Pointer = 'review-edit'
            Reason = 'Tab stops the review walk passes by Shift+Tab on the way to Study. No walk presses them yet.' }
        @{ Page = 'Space'; Action = 'The ribbon''s new card and zoom, an image''s alt text, a cloze''s button, Fit to text, and the shape and text chips'
            Pointer = 'bar-new-card', 'image-alt', 'card-cloze', 'box-fit-text', 'chip-color', 'chip-opacity', 'chip-size', 'chip-stroke', 'chip-text-align',
            'chip-text-color', 'chip-width'
            Reason = 'Tab stops on the toolbar and the floating panel the editor and canvas walks pass; check-toolbar.ps1, check-drawing.ps1, and check-canvas.ps1 press them.' }
        @{ Page = 'Board'; Action = 'A column''s name, Move left, Move right and Delete column in its menu, a card''s box, a label''s ... and Clear filters'
            Pointer = 'board-column-rename', 'board-card-check', 'board-filter-clear', 'board-menu-delete', 'board-menu-left', 'board-menu-right', 'card-label-more'
            Reason = 'Tab stops and menu items the board walk passes on the way to the ones it presses. No walk presses them yet.' }
        @{ Page = 'Notes bar'; Action = 'A folder menu''s other items, Collapse all, the AI view, and a row''s Reposition cover'
            Pointer = 'folder-delete', 'folder-new-space', 'folder-unshare', 'folder-shared-through', 'tree-collapse', 'notes-ai', 'row-menu-cover-reposition'
            Reason = 'Items of the menus the folders and cover walks open by the keys, and tab stops in the bar''s head; the note''s own menu''s Reposition is pressed.' }
        @{ Page = 'Settings'; Action = 'The other languages, the other choices for shared notes, and when AI apps ask'
            Pointer = 'settings-language-system', 'settings-language-en', 'settings-language-ar', 'settings-language-de', 'settings-language-es', 'settings-language-fr', 'settings-language-hi',
            'settings-language-id', 'settings-language-it', 'settings-language-ja', 'settings-language-ko', 'settings-language-nl', 'settings-language-pl', 'settings-language-pt-br',
            'settings-language-ru', 'settings-language-tr', 'settings-language-uk', 'settings-language-vi', 'settings-language-zh-hans', 'settings-language-zh-hant',
            'settings-mcp-notes-off', 'settings-mcp-notes-read', 'settings-mcp-notes-write', 'settings-mcp-ask'
            Reason = 'Rows of the lists the looks and folders walks pick one from.' }
    )
    # Actions that stay pointer-only, each with why.
    Exceptions = @(
        @{ Page = 'Space'; Action = 'Draw, erase, or lasso ink'; Pointer = @()
            Reason = 'An ink stroke is the path the pointer or pen takes.' }
        @{ Page = 'Space'; Action = 'Pick an ink tool, width, or colour'; Pointer = 'bar-pen', 'bar-highlighter', 'bar-eraser', 'bar-stroke-eraser', 'bar-lasso', 'bar-rectangle', 'bar-diamond', 'bar-ellipse', 'bar-line', 'bar-arrow',
            'bar-thin', 'bar-medium', 'bar-thick', 'bar-ink', 'bar-red', 'bar-blue', 'bar-green', 'panel-orange', 'panel-yellow', 'panel-teal', 'panel-purple', 'panel-pink',
            'panel-custom-color', 'panel-opacity', 'panel-speed'
            Reason = 'Each only changes what the next pointer stroke does.' }
        @{ Page = 'Floating mode'; Action = 'Drag the companion icon'; Pointer = 'float-icon'
            Reason = 'Moving the icon is a drag on the desktop; the global hotkey opens its popup from the keys.' }
        @{ Page = 'Window'; Action = 'Move or resize the window by its frame'; Pointer = @()
            Reason = 'Windows gives these to the keys itself, with Alt+Space and Win+arrows.' }
        @{ Page = 'Window'; Action = 'Minimize, maximize, or close the window by its caption buttons'; Pointer = 'caption-min', 'caption-max', 'caption-close'
            Reason = 'Windows answers these buttons itself, and gives them to the keys with Alt+Space, Win+Down, Win+Up, and Alt+F4.' }
        @{ Page = 'Window'; Action = 'Tabs, the two panes and their divider, dragging tabs and rows, the toolbar''s tools, and each pane''s column'
            Pointer = 'tab', 'tab-close', 'tab-new', 'tab-split', 'tab-menu-beside', 'tab-menu-other', 'tab-menu-close', 'recent-new', 'drop-here',
            'drop-beside', 'drop-left', 'drop-right', 'new-tab-open', 'new-tab-space', 'new-tab-page', 'row-menu-beside', 'bar-select', 'bar-text-tool',
            'bar-hand', 'pane-zoom-in', 'pane-zoom-out', 'pane-fit', 'note-heading'
            Reason = 'Their keys are F2, which renames the note as a click on its heading does, Ctrl+T, Ctrl+W, Ctrl+Tab, Ctrl+Shift+Tab, Ctrl+Shift+T, Ctrl+Shift+Page Up and Down, Ctrl+\, F6, a tab''s menu''s Open beside and Move to the other pane, a row''s Open beside, Tab to the divider and its arrow keys, Ctrl+Z, Ctrl+Y, Ctrl+= and Ctrl+-, which check-tabs.ps1 drives; this inventory catches up with them in M19.' }
        @{ Page = 'Canvas'; Action = 'The floating bar over a picked box or connection'
            Pointer = 'box-border', 'box-border-none', 'box-delete', 'line-tint', 'line-heads', 'line-label', 'line-delete'
            Reason = 'Their keys are B on a picked box, and C, A, Enter, and Delete on a picked connection, which check-connections.ps1 drives; this inventory catches up with them in M19.' }
        @{ Page = 'Notes bar'; Action = 'The rail''s Scratch and Notes, the title bar''s notes bar button, the new note page, the note''s link and menu items, the tag colours, and the tab menu''s note items'
            Pointer = 'new-pages', 'link-picker-field', 'link-picker-item', 'note-menu-export', 'note-menu-study', 'note-menu-rename', 'note-menu-link', 'note-menu-beside', 'note-menu-close-pane',
            'note-menu-trash', 'tag-swatch', 'tag-menu-rename', 'tag-menu-delete', 'filter-clear', 'tab-menu-star', 'tab-menu-export', 'tab-menu-study', 'tab-menu-trash',
            'notes-bar-toggle'
            Reason = 'Their keys are Ctrl+1, Ctrl+N, Ctrl+2, and Tab and Enter in the bar and the note''s floating controls and menu, and F2, which check-notes.ps1 and check-tags.ps1 drive; this inventory catches up with them in M19.' }
        @{ Page = 'Notes bar'; Action = 'The shared note menu''s new items, the tab menus'' new commands, the move picker, a folder''s ..., the hint line''s clear, and the filter''s Show'
            Pointer = 'row-menu-move', 'row-menu-details', 'row-menu-show-in-bar', 'row-menu-keys', 'row-menu-fit-all', 'row-menu-options', 'note-menu-move', 'note-menu-details', 'note-menu-show-in-bar',
            'note-menu-fit-all', 'note-menu-options', 'move-picker-field', 'move-picker-item', 'tab-actions-new', 'tab-actions-split', 'tab-actions-beside', 'tab-actions-other', 'tab-actions-options',
            'tab-actions-close', 'tab-actions-reopen', 'tab-actions-commands', 'tab-actions-keys', 'tab-actions-tab', 'tab-actions-tab-close', 'tab-menu-new', 'tab-menu-split', 'tab-menu-options',
            'tab-menu-reopen', 'tab-menu-commands', 'tab-menu-keys', 'filter-hint-clear', 'filter-show'
            Reason = 'Items of menus and cards the keys already open (the row''s ... and Shift+F10, the tab strip''s ..., the filter button); the walks stop at the tree''s rows before they reach them, so they are listed here until the walks get there.' }
        @{ Page = 'PDF'; Action = 'Open a PDF, its pane''s buttons, Storage''s Remove, and Delete for good'
            Pointer = 'new-tab-pdf', 'new-pdf', 'storage-remove', 'row-menu-keep-copy', 'pdf-zoom-in', 'pdf-zoom-out', 'pdf-fit', 'pdf-keep-copy', 'pdf-locate',
            'pdf-remove', 'pdf-confirm-use', 'pdf-confirm-cancel', 'pdf-find-close', 'pdf-app-notice-close', 'pdf-app-notice-show', 'pdf-app-notice-action'
            Reason = 'They are tab stops, and the PDF pane''s keys are Ctrl+F, Ctrl+C, Ctrl+A, Ctrl+= and Ctrl+-, and Ctrl+0. check-pdfs.ps1 drives them; this inventory catches up with them in M19.' }
        @{ Page = 'Focus'; Action = 'A session''s small timer, its message, and the buttons that change a countdown'
            Pointer = 'session-timer', 'session-add', 'session-dismiss', 'focus-time-less', 'focus-time-more'
            Reason = 'They are tab stops, and Ctrl+3 opens the Focus page. check-sessions.ps1 drives them; this inventory catches up with them in M19.' }
        @{ Page = 'Notes bar'; Action = 'Widen or narrow the bar by its edge'; Pointer = 'notes-bar-edge'
            Reason = 'A drag; the bar keeps its width without it, and Ctrl+\ folds it from the keys.' }
        @{ Page = 'Space'; Action = 'Add a row at a table''s end by the strip below it'; Pointer = 'table-add-row-end'
            Reason = 'The strip shows while the pointer is over the table; the table menu''s Add row below adds the same row from the keys.' }
    )
    # Probes that mark a place or a state, which no pointer acts on.
    Shown = @(
        # The dot on Focus in the rail while a session runs.
        'rail-running',
        'settings-closed', 'settings-busy', 'history-row', 'focus-card', 'row-more-keys', 'spaces-list-keys', 'notes-bar', 'note-name', 'home-content', 'new-tab-content', 'row-linked', 'tab-name',
        'spaces-tab-selected', 'row-title', 'spaces-empty', 'filter-notice', 'filter-chips', 'tag-picker-typed', 'filter-hint', 'manage-tags',
        'row-menu-count', 'note-menu-count', 'note-menu-count-selected',
        # The page's scrollbar, which the page's own keys scroll.
        'vscroll', 'vscroll-thumb',
        'search-answer', 'search-empty', 'float-hint', 'check-line', 'linked-session', 'space-tag',
        'settings-backup-done', 'picker-more', 'settings-keys', 'pane-keyed', 'tab-shown', 'tab-drop-line', 'drop-lit', 'recent-notes', 'focus-task-chip', 'session-blocked',
        # The calendars, which check-calendars.ps1 drives.
        'calendar-event', 'focus-next-event', 'calendar-row', 'calendar-refresh', 'calendar-remove', 'calendar-problem',
        'calendar-link', 'calendar-add', 'calendar-refused', 'google-sign-in', 'google-cancel', 'google-sync',
        'google-sign-out', 'google-privacy', 'google-calendar', 'google-problem',
        'storage-summary', 'storage-copy', 'pdf-view', 'pdf-ready', 'pdf-missing', 'pdf-message', 'pdf-confirm', 'pdf-notice',
        'pdf-find-count', 'page-label', 'pdf-app-notice', 'pdf-app-notice-details',
        # The details panel and the Zoom dialog, which the walks open.
        'note-details-panel', 'zoom-dialog',
        # A table's outline, which a replay hovers to show its handles.
        'table-band',
        # The keys sheet's rows, and its line when nothing matches.
        'keys-sheet-row', 'keys-sheet-empty',
        # The finder's commands, which the palette was.
        'palette', 'palette-field', 'palette-row',
        # The Find, Commands and Keyboard shortcuts dialogs, a note's ... in
        # Find, and Commands' Search notes; Settings' Look selects, the
        # companion's icon, the capture shortcut's Preview, and the
        # reminders' mode.
        'search-dialog', 'search-more', 'commands-back', 'key-sheet',
        'settings-accent', 'settings-toolbar', 'settings-companion-icon', 'settings-capture-preview',
        'settings-reminder-mode',
        # A board's parts, a card's labels and steps, and the filters' lists.
        'board', 'board-column', 'board-column-end', 'board-column-title', 'board-scrollbar', 'board-scrollbar-thumb', 'board-menu',
        'board-filter-labels', 'card-label', 'card-step', 'history-list', 'tab-actions-menu', 'settings-language-menu', 'settings-mcp-choice', 'settings-mcp-on-ask',
        'space-row', 'outline', 'outline-current', 'spaces-empty',
        # The Orbit overhaul's dialogs, tree rows and head, and marks: the
        # note details, rename, and tags dialogs, Timer settings and its
        # pickers, the heading's tags, a task sheet's title, the history's
        # days, and the quiet focus line.
        'note-details-dialog', 'tags-dialog', 'timer-settings', 'task-picker', 'space-picker',
        'tree-note', 'tree-head', 'tree-folder', 'note-heading-tag', 'note-heading-tags', 'inspector-title', 'focus-history-day', 'quiet-focus',
        # A row's name field while it is renamed in place, and the
        # card that asks before a folder is deleted.
        'row-rename-field', 'delete-ask'

    )
}
