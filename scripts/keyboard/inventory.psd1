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
                    Keys = 'wait:note-name', 'ctrl-,', 'wait:settings-keys' }
                # Settings opens on General: past the five sections and the three
                # appearances are the companion's switch and its shortcut's Change.
                @{ Page = 'Settings'; Action = 'Record a hotkey'; Pointer = 'settings-hotkey'
                    Keys = 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'enter', 'ctrl-alt-k'
                    Expect = '^float-event kind=companion-changed '; Dump = '^companion \w+ icon \w+ hotkey Ctrl\+Alt\+K$' }
                @{ Page = 'Settings'; Action = 'Turn the companion off'; Pointer = 'settings-companion'
                    Keys = 'shift-tab', 'enter'
                    Expect = '^float-event kind=companion-changed '; Dump = '^companion off ' }
                @{ Page = 'Settings'; Action = 'Close the settings'; Pointer = 'settings-closed'
                    Keys = 'escape', 'wait:settings-closed' }
            )
        }
        @{
            Name = 'tasks'
            Seed = '2'
            Actions = @(
                @{ Page = 'Tasks'; Action = 'Add a task'; Pointer = 'tasks-add'
                    Keys = 'wait:note-name', 'ctrl-2', 'ctrl-4', 'wait:tasks-add', 'tab', 'tab', 'tab', 'tab', 'tab', 'type:Call mom', 'enter'
                    Expect = '^task-row ix=0 heading=\S+ title="Call mom" done=false due=-' }
                @{ Page = 'Tasks'; Action = 'Check a task'; Pointer = 'task-check'
                    Keys = 'escape', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'space'
                    Expect = '^task-row ix=0 heading=\S+ title="Call mom" done=true' }
                # A row's buttons are Focus on this task and its menu, which holds Due date.
                @{ Page = 'Tasks'; Action = 'Set a due date'; Pointer = 'task-menu-due', 'date-tomorrow'
                    Keys = 'space', 'tab', 'tab', 'tab', 'enter', 'wait:task-menu-due', 'down', 'enter', 'wait:date-tomorrow', 'down', 'down', 'enter'
                    Expect = '^task-row ix=0 heading=\S+ title="Call mom" done=false due={tomorrow} ' }
                @{ Page = 'Tasks'; Action = 'Pick a day of next month'; Pointer = 'task-due', 'date-next', 'date-day'
                    Keys = 'escape', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'enter', 'wait:date-next', 'down', 'down', 'down', 'down', 'down', 'enter', 'down', 'enter'
                    Expect = '^task-row ix=0 heading=\S+ title="Call mom" done=false due=\d{4}-\d\d-01 ' }
                @{ Page = 'Tasks'; Action = 'Pick today'; Pointer = 'date-today'
                    Keys = 'escape', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'enter', 'wait:date-today', 'down', 'enter'
                    Expect = '^task-row ix=0 heading=\S+ title="Call mom" done=false due={today} overdue=false ' }
                @{ Page = 'Tasks'; Action = 'Pick next Monday'; Pointer = 'date-monday'
                    Keys = 'escape', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'enter', 'wait:date-monday', 'down', 'down', 'down', 'enter'
                    Expect = '^task-row ix=0 heading=\S+ title="Call mom" done=false due={monday} overdue=false ' }
                @{ Page = 'Tasks'; Action = 'Pick a day of last month'; Pointer = 'date-prev'
                    Keys = 'escape', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'enter', 'wait:date-prev', 'down', 'down', 'down', 'down', 'enter', 'down', 'down', 'enter'
                    Expect = '^task-row ix=0 heading=\S+ title="Call mom" done=false due=\d{4}-\d\d-01 overdue=true ' }
                @{ Page = 'Tasks'; Action = 'Clear the due date'; Pointer = 'date-clear'
                    Keys = 'escape', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'delete'
                    Expect = '^task-row ix=0 heading=\S+ title="Call mom" done=false due=- ' }
                @{ Page = 'Tasks'; Action = 'Rename a task'; Pointer = 'task-title', 'task-rename'
                    Keys = 'escape', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'enter', 'f2', 'wait:task-rename', 'ctrl-a', 'type:Call dad', 'enter'
                    Expect = '^task-row ix=0 heading=\S+ title="Call dad" ' }
                @{ Page = 'Tasks'; Action = 'Link a Space'; Pointer = 'task-menu-link', 'picker-field', 'picker-item'
                    Keys = 'escape', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'enter', 'wait:task-menu-link', 'down', 'down', 'enter', 'wait:picker-field', 'down', 'enter', 'escape'
                    Expect = '^task-row ix=0 heading=\S+ title="Call dad" .* links=1$' }
                @{ Page = 'Tasks'; Action = 'Open a linked Space'; Pointer = 'task-chip'
                    Keys = 'escape', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'enter'
                    Expect = '^space-tags snapshot=\d+ space="' }
                @{ Page = 'Tasks'; Action = 'Delete a task'; Pointer = 'task-menu-delete'
                    Keys = 'ctrl-4', 'wait:tasks-add', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'enter', 'wait:task-menu-delete', 'down', 'down', 'down', 'down', 'down', 'enter'
                    Expect = '^tasks snapshot=\d+ view=all rows=0 .* undo="Call dad" ' }
                @{ Page = 'Tasks'; Action = 'Undo the delete'; Pointer = 'tasks-undo'
                    Keys = 'shift-tab', 'enter'
                    Expect = '^tasks snapshot=\d+ view=all rows=1 .* undo=- ' }
                @{ Page = 'Tasks'; Action = 'Focus on a task'; Pointer = 'task-focus', 'task-row'
                    Keys = 'escape', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'enter'
                    Expect = '^timer snapshot=\d+ state=running .* task="Call dad"' }
                @{ Page = 'Tasks'; Action = 'Show the done tasks'; Pointer = 'tasks-done'
                    Keys = 'ctrl-4', 'wait:tasks-add', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'space', 'pause:3500', 'escape', 'shift-tab', 'enter'
                    Expect = '^tasks snapshot=\d+ view=all .* done-group=open:1 ' }
                @{ Page = 'Tasks'; Action = 'Switch the view'; Pointer = 'tasks-view'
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
                @{ Page = 'Focus'; Action = 'Lengthen the focus interval'; Pointer = 'focus-gear', 'pref-focus-more'
                    Keys = 'tab', 'enter', 'wait:pref-focus-more', 'down', 'down', 'enter'
                    Expect = '^timer snapshot=\d+ state=idle mode=pomodoro phase=- shown=30:00 ' }
                @{ Page = 'Focus'; Action = 'Lengthen the short break'; Pointer = 'pref-short-more'
                    Keys = 'down', 'down', 'enter'
                    Dump = '^prefs 30/6/' }
                @{ Page = 'Focus'; Action = 'Lengthen the long break'; Pointer = 'pref-long-more'
                    Keys = 'down', 'down', 'enter'
                    Dump = '^prefs 30/6/20 ' }
                @{ Page = 'Focus'; Action = 'Raise the long break count'; Pointer = 'pref-every-more'
                    Keys = 'down', 'down', 'enter'
                    Dump = '^prefs \S+ every 5 ' }
                @{ Page = 'Focus'; Action = 'Lengthen the countdown'; Pointer = 'pref-countdown-more'
                    Keys = 'down', 'down', 'enter'
                    Dump = '^prefs \S+ every \d+ countdown 15 ' }
                @{ Page = 'Focus'; Action = 'Turn the sound off'; Pointer = 'pref-sound'
                    Keys = 'down', 'enter'
                    Dump = ' sound off ' }
                @{ Page = 'Focus'; Action = 'Turn notifications on'; Pointer = 'pref-notify'
                    Keys = 'down', 'enter'
                    Dump = ' notify on$' }
                @{ Page = 'Focus'; Action = 'Switch the mode'; Pointer = 'focus-mode'
                    Keys = 'escape', 'tab', 'tab', 'tab', 'tab', 'enter'
                    Expect = '^timer snapshot=\d+ state=idle mode=countdown ' }
            )
        }
        @{
            Name = 'focus-down'
            Actions = @(
                @{ Page = 'Focus'; Action = 'Shorten the focus interval'; Pointer = 'pref-focus-less'
                    Keys = 'ctrl-3', 'wait:focus-start', 'tab', 'enter', 'wait:pref-focus-less', 'down', 'enter'
                    Expect = '^timer snapshot=\d+ state=idle mode=pomodoro phase=- shown=20:00 ' }
                @{ Page = 'Focus'; Action = 'Shorten the short break'; Pointer = 'pref-short-less'
                    Keys = 'down', 'down', 'enter'
                    Dump = '^prefs 20/4/' }
                @{ Page = 'Focus'; Action = 'Shorten the long break'; Pointer = 'pref-long-less'
                    Keys = 'down', 'down', 'enter'
                    Dump = '^prefs 20/4/10 ' }
                @{ Page = 'Focus'; Action = 'Lower the long break count'; Pointer = 'pref-every-less'
                    Keys = 'down', 'down', 'enter'
                    Dump = '^prefs \S+ every 3 ' }
                @{ Page = 'Focus'; Action = 'Shorten the countdown'; Pointer = 'pref-countdown-less'
                    Keys = 'down', 'down', 'enter'
                    Dump = '^prefs \S+ every \d+ countdown [1-9] ' }
            )
        }
        @{
            Name = 'timer'
            Seed = '--tasks', '10'
            Actions = @(
                @{ Page = 'Focus'; Action = 'Start the timer'; Pointer = 'focus-start'
                    Keys = 'wait:note-name', 'ctrl-2', 'ctrl-3', 'wait:focus-start', 'tab', 'tab', 'tab', 'tab', 'tab', 'enter'
                    Expect = '^timer snapshot=\d+ state=running ' }
                @{ Page = 'Focus'; Action = 'Pause the timer'; Pointer = 'focus-pause'
                    Keys = 'wait:focus-pause', 'tab', 'tab', 'tab', 'tab', 'tab', 'enter'
                    Expect = '^timer snapshot=\d+ state=paused ' }
                @{ Page = 'Focus'; Action = 'Resume the timer'; Pointer = 'focus-resume'
                    Keys = 'wait:focus-resume', 'tab', 'tab', 'tab', 'tab', 'tab', 'enter'
                    Expect = '^timer snapshot=\d+ state=running ' }
                @{ Page = 'Focus'; Action = 'Reset the interval'; Pointer = 'focus-reset'
                    Keys = 'wait:focus-pause', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'enter'
                    Expect = '^timer snapshot=\d+ state=idle ' }
                @{ Page = 'Focus'; Action = 'Stop the timer'; Pointer = 'focus-stop'
                    Keys = 'wait:focus-start', 'tab', 'tab', 'tab', 'tab', 'tab', 'enter', 'wait:focus-stop', 'advance:2m', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'enter'
                    Expect = '^history snapshot=\d+ days=\d+ rows=6 ' }
                @{ Page = 'Focus'; Action = 'Choose another task'; Pointer = 'focus-task', 'task-picker-field', 'task-picker-item'
                    Keys = 'wait:focus-start', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'enter', 'wait:task-picker-field', 'down', 'enter'
                    Expect = '^timer snapshot=\d+ state=idle .* task="(?!Seeded task 5")' }
                # The picker adds a task beside the one picked, so both are cleared.
                @{ Page = 'Focus'; Action = 'Clear the task'; Pointer = 'focus-task-clear'
                    Keys = 'escape', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'enter', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'enter'
                    Expect = '^timer snapshot=\d+ state=idle .* task=- ' }
                @{ Page = 'Focus'; Action = 'Pick a Space'; Pointer = 'focus-spaces'
                    Keys = 'escape', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'enter', 'wait:picker-field', 'down', 'enter', 'escape'
                    Expect = '^timer snapshot=\d+ state=idle .* spaces=1 ' }
                @{ Page = 'Focus'; Action = 'Open a picked Space'; Pointer = 'focus-space-chip'
                    Keys = 'escape', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'enter'
                    Expect = '^space-tags snapshot=\d+ space="' }
                @{ Page = 'Focus'; Action = 'Start the next interval'; Pointer = 'focus-next'
                    Keys = 'ctrl-3', 'wait:focus-start', 'tab', 'tab', 'tab', 'tab', 'tab', 'enter', 'advance:26m', 'ctrl-3', 'wait:focus-next', 'tab', 'tab', 'tab', 'tab', 'tab', 'enter'
                    Expect = '^timer snapshot=\d+ state=running mode=pomodoro phase=short ' }
                @{ Page = 'Focus'; Action = 'Open a Space from the history'; Pointer = 'history-chip'
                    # End session first: during it, another note offers Add to this session.
                    Keys = 'escape', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'enter', 'shift-tab', 'enter'
                    Expect = '^space-tags snapshot=\d+ space="' }
            )
        }
        @{
            Name = 'editor'
            Args = '--report-toolbar'
            Actions = @(
                @{ Page = 'Space'; Action = 'Name the new note by its first line'; Pointer = @()
                    Keys = 'wait:note-name', 'type:Notes', 'enter'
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
                # The image goes in at the column's 642, then narrows 50 and widens 10.
                @{ Page = 'Space'; Action = 'Resize a picked image'; Pointer = @()
                    Keys = 'up', 'alt-shift-left', 'alt-right'
                    Dump = '^image \w+ \d+x\d+ own=602 \[\] ""$' }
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
                @{ Page = 'Space'; Action = 'Add a table column and row from its strips'; Pointer = 'table-add-col', 'table-add-row', 'table-add-row-end'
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
                    Keys = 'tab', 'enter', 'wait:notes-search-field', 'type:Seeded Space 1'
                    Expect = '^spaces-list snapshot=\d+ view=spaces rows=1 .* query="Seeded Space 1" ' }
                @{ Page = 'Notes bar'; Action = 'Sort the notes'; Pointer = 'notes-sort', 'notes-sort-item'
                    Keys = 'escape', 'tab', 'enter', 'wait:notes-sort-item#3', 'tab', 'tab', 'tab', 'enter'
                    Expect = '^spaces-list snapshot=\d+ view=spaces .* sort=name ' }
                @{ Page = 'Notes bar'; Action = 'Open a note from the bar'; Pointer = 'space-row'
                    Keys = 'tab', 'tab', 'tab', 'enter', 'wait:note-name'
                    Expect = '^space-tags snapshot=\d+ space="Seeded Space 1" .* focus=editor ' }
                @{ Page = 'Space'; Action = 'Tag the open note from its menu'; Pointer = 'note-more', 'note-menu-tags', 'tag-picker-field', 'tag-picker-item'
                    Keys = 'shift-tab', 'enter', 'wait:note-menu-tags', 'tab', 'tab', 'tab', 'enter', 'wait:tag-picker-field', 'type:Work', 'wait:tag-picker-typed#4', 'enter', 'escape'
                    Expect = '^spaces-row ix=0 title="Seeded Space 1" .* tags=\["Work"\]' }
                @{ Page = 'Space'; Action = 'Star the open note from its menu'; Pointer = 'note-menu-star', 'row-star'
                    Keys = 'escape', 'shift-tab', 'enter', 'wait:note-menu-star', 'enter'
                    Expect = '^spaces-row ix=0 title="Seeded Space 1" kind=page star=true ' }
                @{ Page = 'Notes bar'; Action = 'Pick a filter tag'; Pointer = 'notes-filter', 'filter-tag'
                    Keys = 'ctrl-2', 'ctrl-2', 'wait:spaces-list-keys', 'tab', 'tab', 'tab', 'enter', 'wait:filter-toggle#5', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'enter'
                    Expect = '^spaces-tag ix=0 name="Work" picked=true ' }
                # Favorites is the Starred row at the top of the tree, after the tree's New folder and Sort.
                @{ Page = 'Notes bar'; Action = 'Show the Favorites'; Pointer = 'filter-toggle'
                    Keys = 'escape', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'enter'
                    Expect = '^spaces-list snapshot=\d+ view=spaces .* favorites=true ' }
                @{ Page = 'Notes bar'; Action = 'Rename a tag from the tag list'; Pointer = 'filter-manage', 'manage-rename', 'tag-rename-field'
                    Keys = 'enter', 'tab', 'tab', 'tab', 'tab', 'tab', 'enter', 'wait:manage-rename', 'enter', 'wait:tag-rename-field', 'ctrl-a', 'type:Job', 'enter'
                    Expect = '^spaces-tag ix=0 name="Job" ' }
                @{ Page = 'Notes bar'; Action = 'Ask to delete a tag'; Pointer = 'manage-delete'
                    Keys = 'tab', 'enter', 'wait:manage-delete', 'tab', 'enter', 'wait:delete-keep'
                    Expect = '^spaces-list snapshot=\d+ .* popover=delete:"Job":\d+ .*focus=confirm-keep ' }
                @{ Page = 'Notes bar'; Action = 'Keep the tag'; Pointer = 'delete-keep'
                    Keys = 'enter'
                    Expect = '^spaces-list snapshot=\d+ .* popover=- .*focus=(?!confirm)' }
                @{ Page = 'Notes bar'; Action = 'Delete a tag'; Pointer = 'delete-confirm'
                    Keys = 'tab', 'enter', 'wait:manage-delete', 'tab', 'enter', 'wait:delete-confirm', 'tab', 'enter'
                    Expect = '^spaces-list snapshot=\d+ .* notice="Deleted the tag' }
                @{ Page = 'Notes bar'; Action = 'Open a row''s menu'; Pointer = 'row-more'
                    Keys = 'wait:spaces-list-keys', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'enter', 'wait:row-menu-star'
                    Expect = '^spaces-list snapshot=\d+ .* popover=row-menu:' }
                @{ Page = 'Notes bar'; Action = 'Star or unstar from a row''s menu'; Pointer = 'row-menu-star'
                    Keys = 'tab', 'enter', 'wait:row-more-keys#0'
                    Expect = '^spaces-row ix=0 title="Seeded Space 1" kind=page star=false ' }
                @{ Page = 'Notes bar'; Action = 'Rename from a row''s menu'; Pointer = 'row-menu-rename', 'row-rename-field'
                    Keys = 'enter', 'wait:row-menu-rename', 'enter', 'wait:row-rename-field', 'ctrl-a', 'type:Renamed', 'enter', 'wait:row-more-keys#0'
                    Expect = '^spaces-row ix=0 title="Renamed" ' }
                @{ Page = 'Notes bar'; Action = 'Tag from a row''s menu'; Pointer = 'row-menu-tags'
                    Keys = 'enter', 'wait:row-menu-tags', 'tab', 'tab', 'enter', 'wait:tag-picker-field', 'type:Kbd', 'wait:tag-picker-typed#3', 'enter', 'escape', 'wait:row-more-keys#0'
                    Expect = '^spaces-row ix=0 title="Renamed" .* tags=\["Kbd"\]' }
                @{ Page = 'Notes bar'; Action = 'Export from a row''s menu'; Pointer = 'row-menu-export'
                    Keys = 'answer:Renamed.md', 'enter', 'wait:row-menu-export', 'tab', 'tab', 'tab', 'enter'
                    Expect = '^spaces-list snapshot=\d+ .* notice="[^"]+' }
                @{ Page = 'Notes bar'; Action = 'Dismiss an export''s notice'; Pointer = 'notice-dismiss'
                    Keys = 'shift-tab', 'shift-tab', 'enter'
                    Expect = '^spaces-list snapshot=\d+ .* notice="" .*focus=list ' }
                @{ Page = 'Notes bar'; Action = 'Move to the Trash from a row''s menu'; Pointer = 'row-menu-trash'
                    Keys = 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'enter', 'wait:row-menu-trash', 'tab', 'tab', 'tab', 'tab', 'enter'
                    Expect = '^spaces-list snapshot=\d+ view=spaces rows=\d+ trashed=1 ' }
                @{ Page = 'Notes bar'; Action = 'Make a note space'; Pointer = 'notes-new', 'new-canvas'
                    Keys = 'ctrl-2', 'ctrl-2', 'wait:spaces-list-keys', 'tab', 'tab', 'tab', 'tab', 'enter', 'wait:new-canvas', 'enter', 'wait:note-name'
                    Expect = '^space-tags snapshot=\d+ space="Untitled" ' }
            )
        }
        @{
            Name = 'backup'
            Seed = '1'
            Actions = @(
                # Backup is the fourth section down Settings' left side.
                @{ Page = 'Settings'; Action = 'Show a section of Settings'; Pointer = 'settings-section'
                    Keys = 'wait:note-name', 'ctrl-2', 'ctrl-,', 'wait:settings-hotkey', 'tab', 'tab', 'tab', 'tab', 'enter', 'wait:settings-backup' }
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
                @{ Page = 'Space'; Action = 'Study the cards'; Pointer = 'space-review'
                    Keys = 'ctrl-k', 'wait:search-field', 'type:Cards', 'wait:search-answer#5', 'enter', 'wait:space-review', 'shift-tab', 'shift-tab', 'enter', 'wait:review-card'
                    Expect = '^review snapshot=\d+ space="Cards" cards=2 state=question ' }
                @{ Page = 'Review'; Action = 'Show the answer'; Pointer = 'review-card'
                    Keys = 'space', 'wait:review-again'
                    Expect = '^review snapshot=\d+ space="Cards" cards=2 state=answer ' }
                @{ Page = 'Review'; Action = 'Again'; Pointer = 'review-again'
                    Keys = '1'
                    Expect = '^review snapshot=\d+ .* state=question .* again=1 ' }
                @{ Page = 'Review'; Action = 'Got it'; Pointer = 'review-got-it'
                    Keys = 'space', 'wait:review-got-it', '2', 'space', '2', 'space', '2', 'wait:review-restart'
                    Expect = '^review snapshot=\d+ .* state=done ' }
                @{ Page = 'Review'; Action = 'Review again'; Pointer = 'review-restart'
                    Keys = 'enter'
                    Expect = '^review snapshot=\d+ .* state=question .* again=0 ' }
                @{ Page = 'Review'; Action = 'Close the review'; Pointer = 'review-close'
                    Keys = 'escape'
                    Expect = '^review snapshot=\d+ .* state=closed ' }
            )
        }
        @{
            Name = 'linked'
            Seed = '--tasks', '10'
            Actions = @(
                @{ Page = 'Space'; Action = 'Open the Linked panel'; Pointer = 'space-linked'
                    Keys = 'wait:note-name', 'ctrl-2', 'ctrl-k', 'wait:search-field', 'type:Linked Space 3', 'wait:search-answer#14', 'enter', 'wait:space-linked', 'shift-tab', 'shift-tab', 'enter'
                    Expect = '^linked snapshot=\d+ space="Linked Space 3" count=\d+ open=true ' }
                @{ Page = 'Space'; Action = 'Check a linked task'; Pointer = 'linked-check'
                    Keys = 'escape', 'shift-tab', 'shift-tab', 'shift-tab', 'shift-tab', 'shift-tab', 'space'
                    Expect = '^linked-task ix=0 title="[^"]+" done=true$' }
                @{ Page = 'Space'; Action = 'Go to a linked task'; Pointer = 'linked-task'
                    Keys = 'tab', 'enter'
                    Expect = '^tasks snapshot=\d+ .* highlight=\d' }
                @{ Page = 'Space'; Action = 'Close the Linked panel'; Pointer = 'linked-close'
                    Keys = 'ctrl-2', 'wait:space-linked', 'ctrl-2', 'escape', 'shift-tab', 'shift-tab', 'shift-tab', 'shift-tab', 'shift-tab', 'shift-tab', 'enter'
                    Expect = '^linked snapshot=\d+ space="Linked Space 3" count=\d+ open=false ' }
            )
        }
        @{
            Name = 'search'
            Seed = '2'
            Actions = @(
                @{ Page = 'Search'; Action = 'Open the search'; Pointer = 'search-field', 'notes-search-cap'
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
                # M31g: one finder. `>` first lists the commands, Backspace on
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
                # Back from the note's text: the Dock's five tools, the `...`, the
                # head row's `+`, then the details text before it. Its panel opens
                # with the keys in Add a name; a detail is typed as `key: value`;
                # its value changes by a press, and each `x` removes.
                @{ Page = 'Space'; Action = 'Open the note''s details'; Pointer = 'note-details'
                    Keys = 'wait:note-name', 'shift-tab', 'shift-tab', 'shift-tab', 'shift-tab', 'shift-tab', 'shift-tab', 'shift-tab', 'shift-tab', 'enter', 'wait:note-details-panel'
                    Expect = '^space-tags snapshot=\d+ space="Seeded Space \d" .* focus=details-name ' }
                @{ Page = 'Space'; Action = 'Give the note another name'; Pointer = 'note-details-name-field'
                    Keys = 'type:Holiday', 'enter'
                    Expect = '^space-details snapshot=\d+ names=\["Holiday"\] details=\[\] ' }
                @{ Page = 'Space'; Action = 'Add a detail'; Pointer = 'note-details-add-field'
                    Keys = 'tab', 'type:status: draft', 'enter'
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
                @{ Page = 'Space'; Action = 'Remove another name'; Pointer = 'note-details-name-remove'
                    Keys = 'tab', 'enter'
                    Expect = '^space-tags snapshot=\d+ space="Seeded Space \d" .* focus=details-close ' }
                @{ Page = 'Space'; Action = 'Close the note''s details'; Pointer = 'note-details-close'
                    Keys = 'enter'
                    Expect = '^space-tags snapshot=\d+ space="Seeded Space \d" .* focus=details ' }
            )
        }
        @{
            Name = 'keys-sheet'
            Actions = @(
                # Ctrl+/ opens the keys sheet with the keys in its filter, the
                # page's group first; the note's `...` menu, Settings' Keys row,
                # and the palette's Keyboard shortcuts open it too.
                @{ Page = 'Keys sheet'; Action = 'Open the keyboard shortcuts'; Pointer = 'note-menu-keys'
                    Keys = 'wait:note-name', 'ctrl-/', 'wait:keys-sheet-field'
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
                    Keys = @('wait:note-name', 'ctrl-2', 'ctrl-2', 'wait:spaces-list-keys', 'tab', 'tab', 'tab', 'tab', 'tab',
                        'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down',
                        'up', 'up', 'up', 'up', 'up', 'up', 'up', 'up', 'up', 'up', 'up', 'up', 'up', 'up', 'up', 'up', 'up', 'up', 'up', 'up', 'up', 'up', 'up', 'up', 'up', 'up', 'up', 'up', 'up', 'up', 'enter')
                    Expect = '^space-tags snapshot=\d+ space="Seeded Space 16" ' }
            )
        }
        @{
            Name = 'canvas'
            Args = '--report-canvas'
            Actions = @(
                # A box made by Enter starts at the view's centre: the view's
                # corner plus half its 756 by 644 size, less half a row. Since
                # M19a the note takes the window but the rail and the bar.
                @{ Page = 'Canvas'; Action = 'Make a text box at the view''s centre'; Pointer = @()
                    Keys = 'wait:note-name', 'ctrl-2', 'ctrl-2', 'wait:spaces-list-keys', 'tab', 'tab', 'tab', 'tab', 'enter', 'wait:new-canvas', 'enter', 'wait:note-name', 'enter', 'type:One', 'escape'
                    Expect = '^canvas-box seq=0 .* origin=338\.00,269\.00 width=320\.00 '; After = '^canvas snapshot=\d+ .* boxes=0 '; Dump = '^p \[\] "One"$' }
                @{ Page = 'Canvas'; Action = 'Pan the view'; Pointer = @()
                    Keys = 'shift-right', 'down'
                    Expect = '^canvas snapshot=\d+ view=160\.00,0\.00 zoom=1\.000000 '; After = '^canvas snapshot=\d+ view=-40\.00,-40\.00 .* pointer=idle boxes=1 ' }
                @{ Page = 'Canvas'; Action = 'Pick the boxes in turn'; Pointer = @()
                    Keys = 'enter', 'type:Two', 'escape', 'tab', 'tab', 'shift-tab', 'shift-tab'
                    Expect = '^canvas snapshot=\d+ .* pointer=selected boxes=2 caret=- picked=0 '; After = '^canvas snapshot=\d+ .* pointer=editing boxes=2 ' }
                @{ Page = 'Canvas'; Action = 'Move a box'; Pointer = @()
                    Keys = 'right', 'shift-down'
                    Expect = '^canvas-box seq=1 .* origin=548\.00,359\.00 width=320\.00 '; After = '^canvas snapshot=\d+ .* pointer=selected boxes=2 caret=- picked=0 ' }
                @{ Page = 'Canvas'; Action = 'Resize a box'; Pointer = @()
                    Keys = 'alt-shift-left', 'alt-right'
                    Expect = '^canvas-box seq=1 .* origin=548\.00,359\.00 width=280\.00 '; After = '^canvas-box seq=1 .* origin=548\.00,359\.00 width=320\.00 ' }
                @{ Page = 'Canvas'; Action = 'Undo and redo a move or a resize by keys'; Pointer = @()
                    Keys = 'ctrl-z', 'ctrl-z', 'ctrl-z', 'ctrl-y'
                    Expect = '^canvas-box seq=1 .* origin=548\.00,309\.00 width=320\.00 '; After = '^canvas-box seq=1 .* width=280\.00 '; Dump = '^box 1 548,359 320$' }
                @{ Page = 'Canvas'; Action = 'Zoom the view'; Pointer = @()
                    Keys = 'ctrl--', 'ctrl--', 'ctrl-0', 'ctrl-='
                    Expect = '^canvas snapshot=\d+ .* zoom=0\.840896 '; After = '^canvas-box seq=1 .* width=280\.00 '; Dump = '^view \S+ 1\.0905077$' }
                # A click picks a box and a double-click writes in it; Enter is
                # the key for both, as Write is in the settings row.
                @{ Page = 'Canvas'; Action = 'Type in a picked box'; Pointer = 'panel-write'
                    Keys = 'enter', 'type: more', 'escape', 'pause:800'
                    Dump = '^p \[\] "Two more"$' }
                @{ Page = 'Canvas'; Action = 'Zoom to the pick'; Pointer = 'panel-zoom-to'
                    Keys = 'shift-2', 'pause:600'
                    Expect = '^canvas snapshot=\d+ view=\S+ zoom=1\.000000 size=\S+ pointer=selected boxes=2 ' }
                @{ Page = 'Canvas'; Action = 'Fit everything'; Pointer = @()
                    Keys = 'shift-1', 'pause:600'
                    Expect = '^canvas snapshot=\d+ view=\S+ zoom=(0\.\d+|1\.000000) size=\S+ pointer=selected boxes=2 ' }
                # Ctrl+L aims a line from the picked box, and N makes a box beside
                # it joined to it, as the menu a line let go on empty canvas opens
                # does; `?? ` in it makes it a flashcard.
                @{ Page = 'Canvas'; Action = 'Make a joined box beside the pick'; Pointer = @()
                    Keys = 'ctrl-l', 'n', 'type:Three', 'escape', 'pause:800'
                    Expect = '^canvas-wiring connections=1 '; Dump = '^p \[\] "Three"$' }
                @{ Page = 'Canvas'; Action = 'Delete a picked box'; Pointer = 'panel-delete'
                    Keys = 'delete', 'pause:400'
                    Expect = '^canvas snapshot=\d+ .* pointer=idle boxes=2 ' }
                # K opens Link card... from the empty canvas's menu at the view's
                # middle; a blank title shows the address.
                @{ Page = 'Canvas'; Action = 'Make a link card'; Pointer = 'menu-link-card', 'link-card-form', 'link-card-add'
                    Keys = 'escape', 'k', 'wait:link-card-form', 'type:example.com', 'enter', 'pause:400'
                    Dump = '^link-card \[\] "https://example.com" "https://example.com"$' }
                # N opens the Note card button's picker, as the line menu's Note
                # card does; its last row makes a page of the name typed.
                @{ Page = 'Canvas'; Action = 'Make a note card'; Pointer = 'bar-note-card', 'card-pick', 'card-pick-row', 'menu-join-note'
                    Keys = 'escape', 'n', 'wait:card-pick', 'type:Plan', 'enter', 'pause:400'
                    Dump = '^note-card \S+ \[\] "" "Plan"$' }
                @{ Page = 'Canvas'; Action = 'Open what a picked card shows'; Pointer = 'panel-open', 'menu-open-card'
                    Keys = 'enter', 'pause:400'
                    Expect = '^link-open note=' }
            )
        }
    )
    # Actions the keys reach whose press the check leaves to another script.
    Reached = @(
        @{ Page = 'Space'; Action = 'Cut, copy, paste, and select all from a table''s menu'; Pointer = 'menu-cut', 'menu-copy', 'menu-paste', 'menu-select-all'
            Reason = 'The table walk opens the menu by Shift+F10 and passes them; their keys are Ctrl+X, Ctrl+C, Ctrl+V, and Ctrl+A, which check-pages.ps1 drives.' }
        @{ Page = 'Tasks'; Action = 'Open a task''s row menu'; Pointer = 'task-more'
            Reason = 'The row shows it while the keys are in the row. check-repeats.ps1 presses it, and M19 adds 2.0''s new controls to these walks.' }
        @{ Page = 'Tasks'; Action = 'A task''s estimate and repeat from its row menu, and the search behind the icon'; Pointer = 'task-menu-estimate', 'task-menu-repeat', 'task-menu-repeat-off', 'tasks-search'
            Reason = 'The walks pass them in the row menu and the header; check-repeats.ps1 presses Estimate and Repeat, and the search walk drives Ctrl+K, which the icon opens.' }
        @{ Page = 'Focus'; Action = 'Show the history under the card'; Pointer = 'focus-history'
            Reason = 'A tab stop the walks pass, and the keys scroll the page to a session they reach; check-focus.ps1 presses it.' }
        @{ Page = 'Settings'; Action = 'Choose the appearance'; Pointer = 'settings-appearance'
            Reason = 'Tab stops on General the walks pass; their effect is the theme, which no report shows. M20 adds them to the walks.' }
        @{ Page = 'Settings'; Action = 'Restore and restart'; Pointer = 'settings-restore-yes'
            Reason = 'The walk to Cancel passes it; pressing it restarts Flumen, which check-backup.ps1 covers.' }
        @{ Page = 'Floating mode'; Action = 'The bar''s time, Open Flumen, chips, type list, and timer buttons'; Pointer = 'float-time', 'float-back', 'float-open', 'float-start', 'float-kind', 'float-dest', 'float-due'
            Reason = 'The walks run with --no-companion; check-float.ps1 walks the bar by Tab, Shift+Tab, Enter, and Esc.' }
        @{ Page = 'Settings'; Action = 'Show the keyboard shortcuts from Settings'; Pointer = 'settings-keys-sheet'
            Reason = 'A tab stop at the foot of General, below the rows the home walk reaches; Ctrl+/ and F1 are its keys, which the keys-sheet walk drives.' }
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
            Pointer = 'tab', 'tab-close', 'tab-new', 'tab-split', 'tab-menu-beside', 'tab-menu-other', 'tab-menu-close', 'pane', 'pane-divider', 'recent-note', 'recent-new',
            'drop-here', 'drop-beside', 'drop-left', 'drop-right',
            'new-tab-open', 'new-tab-space', 'new-tab-page', 'row-menu-beside', 'bar-select', 'bar-text-tool', 'bar-hand',
            'pane-undo', 'pane-redo', 'pane-zoom-in', 'pane-zoom-out', 'pane-fit', 'note-heading'
            Reason = 'Their keys are F2, which renames the note as a click on its heading does, Ctrl+T, Ctrl+W, Ctrl+Tab, Ctrl+Shift+Tab, Ctrl+Shift+T, Ctrl+Shift+Page Up and Down, Ctrl+\, F6, a tab''s menu''s Open beside and Move to the other pane, a row''s Open beside, Tab to the divider and its arrow keys, Ctrl+Z, Ctrl+Y, Ctrl+= and Ctrl+-, which check-tabs.ps1 drives; this inventory catches up with them in M19.' }
        @{ Page = 'Canvas'; Action = 'The floating bar over a picked box or connection'
            Pointer = 'box-border', 'box-border-none', 'box-delete', 'line-tint', 'line-heads', 'line-label', 'line-delete'
            Reason = 'Their keys are B on a picked box, and C, A, Enter, and Delete on a picked connection, which check-connections.ps1 drives; this inventory catches up with them in M19.' }
        @{ Page = 'Notes bar'; Action = 'The rail''s Scratch and Notes, the new note page, the note''s link and menu items, the tag colours, and the tab menu''s note items'
            Pointer = 'rail', 'new-pages', 'link-picker-field', 'link-picker-item', 'note-menu-export', 'note-menu-study', 'note-menu-rename', 'note-menu-link',
            'note-menu-beside', 'note-menu-close-pane', 'note-menu-trash', 'tag-swatch', 'tag-menu-rename', 'tag-menu-delete', 'row-restore', 'filter-clear',
            'tab-menu-star', 'tab-menu-export', 'tab-menu-study', 'tab-menu-trash', 'notes-new'
            Reason = 'Their keys are Ctrl+1, Ctrl+N, Ctrl+2, and Tab and Enter in the bar and the note''s floating controls and menu, and F2, which check-notes.ps1 and check-tags.ps1 drive; this inventory catches up with them in M19.' }
        @{ Page = 'PDF'; Action = 'Open a PDF, its pane''s buttons, Storage''s Remove, and Delete for good'
            Pointer = 'new-tab-pdf', 'new-pdf', 'storage-remove', 'row-menu-keep-copy', 'row-delete', 'pdf-zoom-in', 'pdf-zoom-out', 'pdf-fit',
            'pdf-keep-copy', 'pdf-locate', 'pdf-remove', 'pdf-confirm-use', 'pdf-confirm-cancel', 'pdf-find-close', 'pdf-app-notice-close', 'pdf-app-notice-show', 'pdf-app-notice-action'
            Reason = 'They are tab stops, and the PDF pane''s keys are Ctrl+F, Ctrl+C, Ctrl+A, Ctrl+= and Ctrl+-, and Ctrl+0. check-pdfs.ps1 drives them; this inventory catches up with them in M19.' }
        @{ Page = 'Focus'; Action = 'A session''s small timer, its message, and the buttons that change a countdown'
            Pointer = 'session-timer', 'session-add', 'session-dismiss', 'focus-time-less', 'focus-time-more'
            Reason = 'They are tab stops, and Ctrl+3 opens the Focus page. check-sessions.ps1 drives them; this inventory catches up with them in M19.' }
    )
    # Probes that mark a place or a state, which no pointer acts on.
    Shown = @(
        'settings-closed', 'settings-busy', 'history-row', 'focus-card', 'row-more-keys', 'spaces-list-keys', 'notes-bar', 'note-name', 'row-linked', 'tab-name',
        'spaces-tab-selected', 'row-title', 'spaces-empty', 'filter-notice', 'filter-chips', 'tag-picker-typed',
        'search-answer', 'search-empty', 'float-hint', 'check-line', 'linked-session', 'space-tag',
        'settings-backup-done', 'picker-more', 'settings-keys', 'pane-keyed', 'tab-shown', 'tab-drop-line', 'drop-lit', 'recent-notes', 'focus-task-chip', 'session-blocked', 'pane-mark',
        # M18's calendars. check-keyboard catches up with them in M19.
        'calendar-event', 'focus-next-event', 'calendar-row', 'calendar-refresh', 'calendar-remove', 'calendar-problem',
        'calendar-link', 'calendar-add', 'calendar-refused', 'google-sign-in', 'google-cancel', 'google-sync',
        'google-sign-out', 'google-calendar', 'google-problem',
        'storage-summary', 'storage-copy', 'pdf-view', 'pdf-ready', 'pdf-missing', 'pdf-message', 'pdf-confirm', 'pdf-notice',
        'pdf-find-count', 'pdf-app-notice', 'pdf-app-notice-details',
        # M31e: the details panel, which the walk opens by its line.
        'note-details-panel',
        # M31f: a table's outline, which a replay hovers to show its handles.
        'table-band',
        # M31g: the keys sheet's rows, and its line when nothing matches.
        'keys-sheet-row', 'keys-sheet-empty',
        # M31g: the finder's commands, which the palette was.
        'palette', 'palette-field', 'palette-row'

    )
}
