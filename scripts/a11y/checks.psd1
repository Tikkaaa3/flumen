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
            'ListItem "Seeded Space 1, Note page"', 'TabItem "Seeded Space 2" selected',
            'Button "Link this note to a task" collapsed'
            Focus = 'Edit "Page"' }
        @{ Name = 'Tasks'; Keys = @('ctrl-4', 'wait:tasks-add', 'tab', 'tab', 'tab', 'tab', 'type:Call mom', 'enter', 'escape')
            Has = 'Group "Tasks"', 'TabItem "Today" unselected', 'TabItem "Upcoming" unselected', 'TabItem "All" selected',
            'Edit "Add a task"', 'CheckBox "Call mom" off', 'ListItem "Call mom"', 'Button "Set a due date"',
            'Button "Focus on this task"', 'Button "Link a Space"', 'Button "Delete the task"' }
        @{ Name = 'Tasks, Tab to the tabs'; Keys = @('tab')
            Focus = 'TabItem "Today" unselected' }
        @{ Name = 'Tasks, check a task'; Keys = @('tab', 'tab', 'tab', 'space')
            Focus = 'CheckBox "Call mom" on' }
        @{ Name = 'Tasks, due date menu'; Keys = @('space', 'tab', 'tab', 'enter', 'wait:date-tomorrow')
            Has = 'Menu "Due date"', 'MenuItem "Today"', 'MenuItem "Tomorrow"', 'MenuItem "Next Monday"',
            'Button "Last month"', 'Button "Next month"', 'MenuItem "Clear"' }
        @{ Name = 'Tasks, due date menu item'; Keys = @('down')
            Focus = 'MenuItem "Today"' }
        @{ Name = 'Focus'; Keys = @('escape', 'ctrl-3', 'wait:focus-start')
            Has = 'TabItem "Focus (Ctrl+3)" selected', 'Button "Timer settings" collapsed', 'TabItem "Pomodoro" selected',
            'TabItem "Stopwatch" unselected', 'TabItem "Countdown" unselected', 'Button "Start"', 'Button "Choose a task"',
            'Button "Add a note" collapsed' }
        @{ Name = 'Focus, timer settings'; Keys = @('tab', 'enter', 'wait:pref-focus-more')
            Has = 'Button "Timer settings" expanded', 'Window "Timer settings"', 'Button "Decrease Focus"', 'Button "Increase Focus"',
            'Button "Sound when an interval ends" on', 'Button "Notification when an interval ends" off'
            Focus = 'Window "Timer settings"' }
        @{ Name = 'Focus, a stepper'; Keys = @('down')
            Focus = 'Button "Decrease Focus"' }
        @{ Name = 'Settings'; Keys = @('escape', 'ctrl-,', 'wait:settings-keys')
            Has = 'Button "Settings" expanded', 'Button "Floating companion" on', 'Button "Shortcut, Ctrl+Alt+N"',
            'Button "Back up now…"', 'Button "Restore from backup…"'
            Focus = 'Window "Settings"' }
        @{ Name = 'Settings, Tab'; Keys = @('tab')
            Focus = 'Button "Floating companion" on' }
        @{ Name = 'Settings, the companion off'; Keys = @('enter')
            Has = 'Button "Shortcut, Ctrl+Alt+N" disabled'
            Focus = 'Button "Floating companion" off' }
        @{ Name = 'A note'; Keys = @('escape', 'wait:settings-closed', 'ctrl-2', 'wait:note-name')
            Has = 'Tab "Tabs"', 'TabItem "Seeded Space 2" selected',
            'Button "Link this note to a task" collapsed', 'Button "Note menu" collapsed', 'Button "Select" on',
            'Button "Text"', 'Button "Draw (Ctrl+D)"', 'Button "Undo (Ctrl+Z)"'
            Focus = 'Edit "Page"' }
        # Since M19a the name lives in the tab and, while renamed, in this field.
        @{ Name = 'A note, renamed'; Keys = @('f2', 'wait:note-rename')
            Focus = 'Edit "Note name" value=Seeded Space 2' }
        @{ Name = 'A note, typed'; Keys = @('escape', 'type:Hello there')
            Focus = 'Edit "Page" value=Hello there' }
        @{ Name = 'A note, a card'; Keys = @('enter', 'type:?? Two plus two?', 'enter', 'type:Four', 'wait:space-review')
            Has = 'Button "Study 1 card"' }
        @{ Name = 'Review'; Keys = @('shift-tab', 'shift-tab', 'enter', 'wait:review-card')
            Has = 'Button "Close"'
            Focus = 'Window "Review"'; Description = 'Two plus two?' }
        @{ Name = 'Review, the answer'; Keys = @('space', 'wait:review-got-it')
            Has = 'Button "Again"', 'Button "Got it"'
            Focus = 'Window "Review"'; Description = "Two plus two?`nAnswer: Four" }
        @{ Name = 'Notes bar'; Keys = @('escape', 'ctrl-2', 'ctrl-2', 'wait:spaces-list-keys')
            Has = 'ListItem "Seeded Space 1, Note page"', 'Button "Search notes"', 'Button "Sort notes"',
            'Button "Filter notes"', 'Button "New note"'
            Focus = 'Group "Notes"' }
        @{ Name = 'Notes bar, Tab to a row'; Keys = @('tab', 'tab', 'tab', 'tab', 'tab')
            Focus = 'ListItem "Seeded Space 2, Note page"' }
        @{ Name = 'Notes bar, an export'; Keys = @('tab', 'shift-f10', 'wait:row-menu-export', 'answer:export.md', 'down', 'down', 'down', 'enter', 'wait:notice-dismiss')
            Has = 'Button "Dismiss the export notice"' }
        @{ Name = 'Search'; Keys = @('ctrl-k', 'wait:search-field', 'type:Seeded', 'wait:search-answer#6')
            Has = 'List "Results"', 'ListItem "Seeded Space 1" selected', 'ListItem "Seeded Space 2" unselected'
            Focus = 'Edit "Search Spaces and tasks" value=Seeded' }
        @{ Name = 'Search, arrow down'; Keys = @('down')
            Has = 'ListItem "Seeded Space 1" unselected', 'ListItem "Seeded Space 2" selected' }
    )
}
