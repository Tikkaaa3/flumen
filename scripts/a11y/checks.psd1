# The stops scripts/check-a11y.ps1 reads the UI Automation tree at, in
# order, from the note a start on data seeded with two Spaces opens on
# (Seeded Space 2, the one left open). Keys are as in
# scripts/keyboard/inventory.psd1. Has lists elements as
# 'ControlType "Name" state...', where a state is on, off, selected,
# unselected, expanded, collapsed, disabled, value=<text>, or focused.
# Focus is the element UIA reports as focused once the keys have run, and
# Description that element's description.
# Settle is how long the app runs before the first stop, and Hold how long
# each stop stays for the check to read it, in ms.
@{
    Settle = 3000
    Hold   = 1500
    Stops  = @(
        @{ Name = 'Start'; Keys = @()
            Has = 'Tab "Pages"', 'TabItem "Scratch (Ctrl+1)" unselected', 'TabItem "Notes (Ctrl+2)" selected',
            'TabItem "Focus (Ctrl+3)" unselected', 'TabItem "Tasks (Ctrl+4)" unselected', 'Button "Settings" collapsed',
            'TreeItem "Seeded Space 1, Note page" unselected collapsed', 'TabItem "Seeded Space 2" selected',
            'Button "Note menu" collapsed'
            Focus = 'Edit "Page"' }
        # Today, Upcoming, All, Find tasks, List, and Board, then the field.
        @{ Name = 'Tasks'; Keys = @('ctrl-4', 'wait:tasks-add', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'type:Call mom', 'enter', 'escape')
            Has = 'Group "Tasks"', 'TabItem "Today" unselected', 'TabItem "Upcoming" unselected', 'TabItem "All" selected',
            'Button "Find tasks"', 'Edit "Add a task and press Enter"', 'CheckBox "Call mom" off', 'ListItem "Call mom"',
            'Button "Plan Call mom"' }
        @{ Name = 'Tasks, Tab to the tabs'; Keys = @('tab')
            Focus = 'TabItem "Today" unselected' }
        # From Today: Upcoming, All, Find tasks, List, Board, the field, Add,
        # and the row's box.
        @{ Name = 'Tasks, check a task'; Keys = @('tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'space')
            Has = 'StatusBar "*Call mom*"', 'Button "Undo"'
            Focus = 'CheckBox "Call mom" on' }
        @{ Name = 'Tasks, plan a task'; Keys = @('space', 'tab', 'tab', 'tab', 'enter', 'wait:inspector-close')
            Has = 'Group "Task details"', 'Button "Close task details"', 'Edit "Task title" value=Call mom',
            'Button "Due date: No date" collapsed', 'Button "Start Focus"', 'Button "Save"', 'Button "Delete"'
            Focus = 'Button "Plan Call mom"' }
        @{ Name = 'Tasks, due date menu'; Keys = @('tab', 'tab', 'tab', 'enter', 'wait:date-tomorrow')
            Has = 'Button "Today"', 'Button "Tomorrow"', 'Button "Next Mon"',
            'Button "Last month"', 'Button "Next month"', 'Button "1 December"'
            Focus = 'Button "Due date: No date" expanded' }
        @{ Name = 'Tasks, due date menu item'; Keys = @('tab')
            Focus = 'Button "Today"' }
        @{ Name = 'Focus'; Keys = @('escape', 'ctrl-3', 'wait:focus-start')
            Has = 'TabItem "Focus (Ctrl+3)" selected', 'Button "Timer settings"', 'TabItem "Pomodoro" selected',
            'TabItem "Stopwatch" unselected', 'TabItem "Countdown" unselected', 'Button "Start"', 'Button "Choose task"',
            'Button "Add a note" collapsed' }
        @{ Name = 'Focus, timer settings'; Keys = @('tab', 'enter', 'wait:pref-focus-more')
            Has = 'Button "Settings" expanded', 'TabItem "Focus timer" selected', 'Spinner "Focus"', 'Button "Decrease Focus"',
            'Button "Increase Focus"', 'Button "Sound when an interval ends" on', 'Button "Notification when an interval ends" off'
            Focus = 'Group "Settings"' }
        @{ Name = 'Focus, a stepper'; Keys = @('tab')
            Focus = 'Spinner "Focus"' }
        # Settings is a page, opening on General, with its
        # sections down its left side.
        @{ Name = 'Settings'; Keys = @('escape', 'ctrl-,', 'wait:settings-keys')
            Has = 'Button "Settings" expanded', 'Tab "Settings sections"', 'TabItem "General" selected', 'TabItem "Focus timer" unselected',
            'TabItem "Calendars" unselected', 'TabItem "Your data" unselected', 'TabItem "Storage" unselected',
            'Button "Floating companion" on', 'Button "Shortcut, Ctrl+Alt+N"'
            Focus = 'Group "Settings"' }
        @{ Name = 'Settings, Tab'; Keys = @('tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab')
            Focus = 'Button "Floating companion" on' }
        @{ Name = 'Settings, the companion off'; Keys = @('enter')
            Has = 'Button "Shortcut, Ctrl+Alt+N" disabled'
            Focus = 'Button "Floating companion" off' }
        @{ Name = 'Settings, Backup'; Keys = @('shift-tab', 'shift-tab', 'shift-tab', 'shift-tab', 'shift-tab', 'shift-tab', 'shift-tab', 'shift-tab', 'shift-tab', 'shift-tab', 'shift-tab', 'shift-tab', 'shift-tab', 'enter', 'wait:settings-backup')
            Has = 'TabItem "Your data" selected', 'Button "Back up now…"', 'Button "Restore…"', 'Button "Export Markdown…"'
            Focus = 'TabItem "Your data" selected' }
        # Escape closes Settings from its section list too, where Tab and
        # the arrows leave the focus.
        @{ Name = 'Settings, Escape from its sections'; Keys = @('escape')
            Has = 'Button "Settings" collapsed' }
        @{ Name = 'A note'; Keys = @('wait:settings-closed', 'ctrl-2', 'wait:note-name')
            Has = 'Tab "Tabs"', 'TabItem "Seeded Space 2" selected',
            'Button "Note menu" collapsed', 'Button "Add tag" collapsed', 'Button "Select · Esc" on',
            'Button "Note details" collapsed',
            'Button "Text"', 'Button "Draw · Ctrl+D"', 'Button "Undo · Ctrl+Z"'
            Focus = 'Edit "Page"' }
        # The name lives in the tab and, while renamed, in this field.
        @{ Name = 'A note, renamed'; Keys = @('f2', 'wait:note-rename')
            Focus = 'Edit "Note name" value=Seeded Space 2' }
        @{ Name = 'A note, typed'; Keys = @('escape', 'type:Hello there')
            Focus = 'Edit "Page" value=Hello there' }
        @{ Name = 'A note, a card'; Keys = @('enter', 'type:?? Two plus two?', 'enter', 'type:Four', 'wait:space-review')
            Has = 'Button "Study · 1 new"', 'Button "Study due cards"' }
        @{ Name = 'Review'; Keys = @('shift-tab', 'shift-tab', 'shift-tab', 'shift-tab', 'shift-tab', 'shift-tab', 'shift-tab', 'enter', 'wait:review-card')
            Has = 'Button "End review"', 'Button "Show answer"'
            Focus = 'Window "Review"'; Description = 'Two plus two?' }
        @{ Name = 'Review, the answer'; Keys = @('space', 'wait:review-got-it')
            Has = 'Button "Again"', 'Button "Hard"', 'Button "Good"', 'Button "Easy"'
            Focus = 'Window "Review"'; Description = "Two plus two?`nAnswer: Four" }
        @{ Name = 'Notes bar'; Keys = @('escape', 'ctrl-2', 'ctrl-2', 'wait:spaces-list-keys')
            Has = 'TreeItem "Seeded Space 1, Note page"', 'Edit "Search notes or #tag"', 'Button "Sort notes"',
            'Button "Filter & saved filters"', 'Button "New note"'
            Focus = 'Group "Notes"' }
        @{ Name = 'Notes bar, Tab to a row'; Keys = @('tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab')
            Focus = 'TreeItem "Seeded Space 2, Note page"' }
        @{ Name = 'Notes bar, an export'; Keys = @('tab', 'shift-f10', 'wait:row-menu-export', 'answer:export.md', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'down', 'enter', 'wait:notice-dismiss')
            Has = 'StatusBar "Exported*export.md*"', 'Button "Dismiss the export notice"' }
        @{ Name = 'Search'; Keys = @('ctrl-k', 'wait:search-field', 'type:Seeded', 'wait:search-answer#6')
            Has = 'List "Results"', 'ListItem "Seeded Space 1" selected', 'ListItem "Seeded Space 2" unselected'
            Focus = 'Edit "Type to search" value=Seeded' }
        @{ Name = 'Search, arrow down'; Keys = @('down')
            Has = 'ListItem "Seeded Space 1" unselected', 'ListItem "Seeded Space 2" selected' }
        # While the caret is in a table its handles are buttons a
        # screen reader finds, each named with what it does.
        # Ctrl+2 hiding the notes bar while the focus is in it hands the focus
        # to the page, so the keys are never left with nowhere to go.
        @{ Name = 'Notes bar, hidden by its key'; Keys = @('escape', 'ctrl-2', 'wait:note-name')
            Focus = 'Edit "Page"' }
        # The bar back by its key, and Enter on the note's row gives the page
        # the keys.
        @{ Name = 'A table'; Keys = @('ctrl-2', 'wait:spaces-list-keys', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'enter', 'wait:note-name', 'ctrl-end', 'enter', 'enter', 'type:|a|b|', 'enter', 'wait:table-add-col')
            Has = 'Button "Add a column · Ctrl+Alt+Right"', 'Button "Add a row · Ctrl+Alt+Down"', 'Button "Pick the whole table · Shift+F10"',
            'Button "Pick column 1, or drag to move it · Shift+F10"', 'Button "Pick row 2, or drag to move it · Shift+F10"' }
        # A task's sheet, opened by Plan, links a note from its picker; Esc
        # closes the picker and gives the page the keys.
        @{ Name = 'Tasks, a note linked from the sheet'; Keys = @('ctrl-4', 'wait:tasks-add', 'escape', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'enter', 'wait:inspector-close', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'enter', 'wait:picker-field', 'enter', 'escape')
            Has = 'Group "Task details"', 'Hyperlink "Seeded Space 2"', 'Button "Unlink note"'
            Focus = 'Group "Tasks"' }
        # One stop more than before the sheet: the row now has the linked
        # note, as the sheet and its edits stay while the keys walk past the
        # field that adds a task.
        @{ Name = 'Tasks, Tab to the row''s Plan'; Keys = @('tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab')
            Focus = 'Button "Plan Call mom"' }
        # Tab from the row's Plan goes on into the open sheet, as it does
        # when Plan has just opened it, so its Save is in reach.
        @{ Name = 'Tasks, Tab into the open sheet'; Keys = @('tab')
            Focus = 'Button "Close task details"' }
    )
}
