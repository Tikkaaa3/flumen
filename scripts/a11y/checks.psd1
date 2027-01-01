# The stops scripts/check-a11y.ps1 reads the UI Automation tree at, by walk
# and in order. A walk is a launch of its own on data seed.exe makes with
# each of Seed's arguments; seeded with two Spaces it opens on Seeded Space
# 2, the one left open. Keys are as in scripts/keyboard/inventory.psd1, and
# tab*3 is Tab three times. Has lists elements as
# 'ControlType "Name" state...', where a state is on, off, selected,
# unselected, expanded, collapsed, disabled, value=<text>, or focused, and
# {month} in a name is the English name of the month it is now.
# Focus is the element UIA reports as focused once the keys have run, and
# Description that element's description.
# A Quick stop reads the focus alone. A stop with a Last is a round of a
# menu, a popover or a dialog, opened by its Keys with the focus on Focus:
# Shift+Tab goes to Last, Tab on round to First, and Escape gives the keys
# to Back.
# Settle is how long the app runs before the first stop, and Hold and Quick
# how long a stop and a Quick one stay for the check to read them, in ms.
@{
    Settle = 3000
    Hold   = 1500
    Quick  = 900
    Walks  = @(@{ Name = 'pages'; Seed = '2'; Stops = @(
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
            'Button "Last month"', 'Button "Next month"', 'Button "1 {month}"'
            Focus = 'Button "Due date: No date" expanded' }
        @{ Name = 'Tasks, due date menu item'; Keys = @('tab')
            Focus = 'Button "Today"' }
        @{ Name = 'Focus'; Keys = @('escape', 'ctrl-3', 'wait:focus-start')
            Has = 'TabItem "Focus (Ctrl+3)" selected', 'Button "Timer settings"', 'TabItem "Pomodoro" selected',
            'TabItem "Stopwatch" unselected', 'TabItem "Countdown" unselected', 'Button "Start"', 'Button "Choose task"',
            'Button "Add a note" collapsed' }
        @{ Name = 'Focus, timer settings'; Keys = @('tab', 'enter', 'wait:pref-focus-more')
            Has = 'Button "Settings" expanded', 'TabItem "Focus timer" selected', 'Spinner "Focus"', 'Button "Decrease Focus"',
            'Button "Increase Focus"', 'Button "Sound when an interval ends" on', 'Button "Notification when an interval ends" off',
            'Group "Look of the Focus page"', 'RadioButton "Plain" selected', 'RadioButton "Hills" unselected'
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
        @{ Name = 'Settings, Tab'; Keys = @('tab*14')
            Focus = 'Button "Floating companion" on' }
        @{ Name = 'Settings, the companion off'; Keys = @('enter')
            Has = 'Button "Shortcut, Ctrl+Alt+N" disabled'
            Focus = 'Button "Floating companion" off' }
        @{ Name = 'Settings, Backup'; Keys = @('shift-tab*15', 'enter', 'wait:settings-backup')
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
            Has = 'Button "End review"', 'Button "Show answer"'; HasNot = 'ToolBar "Editor toolbar"'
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
        # closes the picker and gives the keys back to the button that opened
        # it, so they keep their place in the sheet.
        @{ Name = 'Tasks, a note linked from the sheet'; Keys = @('ctrl-4', 'wait:tasks-add', 'escape', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'enter', 'wait:inspector-close', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'tab', 'enter', 'wait:picker-field', 'enter', 'escape')
            Has = 'Group "Task details"', 'Hyperlink "Seeded Space 2"', 'Button "Unlink note"'
            Focus = 'Button "Link a note"' }
        # Back through the sheet, whose edits stay: the linked note and its x,
        # the four facts, the title and the sheet's x.
        @{ Name = 'Tasks, Shift+Tab to the row''s Plan'; Keys = @('shift-tab*9')
            Focus = 'Button "Plan Call mom"' }
        # Tab from the row's Plan goes on into the open sheet, as it does
        # when Plan has just opened it, so its Save is in reach.
        @{ Name = 'Tasks, Tab into the open sheet'; Keys = @('tab')
            Focus = 'Button "Close task details"' }
    ) }
    # Each menu, popover and dialog of a note, its bar and its tab strip.
    @{ Name = 'popovers'; Seed = '2'; Stops = @(
        # What a press picks closes the menu or dialog with the item that had
        # the keys, and they go back to what had them before.
        @{ Name = 'A zoom step, pressed'; Keys = @('press:zoom-percent', 'wait:zoom-fit', 'press:zoom-step#3', 'pause:200'); Quick = $true
            Focus = 'Edit "Page"' }
        @{ Name = 'A sort order, by Enter'; Keys = @('press:notes-sort', 'wait:notes-sort-item', 'down*2', 'enter', 'pause:200'); Quick = $true
            Focus = 'Button "Sort notes" collapsed' }
        @{ Name = 'The note menu'; Keys = @('press:note-more', 'wait:note-menu-star')
            Focus = 'MenuItem "Star"'; Last = 'MenuItem "Move to Trash"'; First = 'MenuItem "Star"'; Back = 'Button "Note menu" collapsed' }
        @{ Name = 'The New menu'; Keys = @('press:notes-new', 'wait:new-pages')
            Focus = 'MenuItem "New note space"'; Last = 'MenuItem "Open a folder…"'; First = 'MenuItem "New note space"'; Back = 'Button "New note" collapsed' }
        @{ Name = 'The sort menu'; Keys = @('press:notes-sort', 'wait:notes-sort-item')
            Focus = 'MenuItem "Last opened"'; Last = 'MenuItem "Most linked"'; First = 'MenuItem "Last opened"'; Back = 'Button "Sort notes" collapsed' }
        @{ Name = 'Tab actions'; Keys = @('press:tab-actions', 'wait:tab-actions-new')
            Focus = 'Menu "Tab actions"'; Last = 'MenuItem "Keyboard shortcuts"'; First = 'MenuItem "New tab"'; Back = 'Button "Tab actions" collapsed' }
        @{ Name = 'Note details'; Keys = @('press:note-details', 'wait:note-details-panel')
            Focus = 'Window "Note details"'; Last = 'Button "Add detail"'; First = 'Button "Close"'; Back = 'Button "Note details" collapsed' }
        @{ Name = 'Zoom'; Keys = @('press:zoom-percent', 'wait:zoom-fit')
            Focus = 'Window "Zoom"'; Last = 'Button "Fit width"'; First = 'Button "Close"'; Back = 'Edit "Page"' }
        # The card of filters sits in the bar, so Tab goes on past it; Escape
        # closes it and gives its button the keys.
        @{ Name = 'The filter card'; Keys = @('press:notes-filter', 'wait:filter-toggle', 'tab*3'); Quick = $true
            Focus = 'Button "Close the filter"' }
        @{ Name = 'The filter card, its last stop'; Keys = @('tab*11')
            Has = 'CheckBox "All" on', 'RadioButton "Match all" selected', 'RadioButton "Match any" unselected', 'Button "Manage tags" collapsed'
            Focus = 'Button "Show 2 notes"' }
        @{ Name = 'The filter card, Escape'; Keys = @('escape'); Quick = $true
            Focus = 'Button "Filter & saved filters" collapsed' }
        @{ Name = 'Moving the note, Escape'; Keys = @('press:note-more', 'wait:note-menu-move', 'press:note-menu-move', 'wait:move-picker-field', 'tab*2', 'escape'); Quick = $true
            Focus = 'Edit "Page"' }
        # Ctrl+T's page has the keys, and Ctrl+2 hides the bar without taking
        # them.
        @{ Name = 'A new tab'; Keys = @('ctrl-t', 'wait:new-tab-page')
            Has = 'Button "Open"', 'Button "New note space"', 'Button "New note page"'
            Focus = 'Group "New tab"' }
        @{ Name = 'A new tab, Ctrl+2 from the notes bar'; Keys = @('ctrl-2', 'ctrl-2', 'wait:spaces-list-keys', 'ctrl-2', 'pause:300'); Quick = $true
            Focus = 'Group "New tab"' }
        # The last tab closed: Home has the keys, its options are the next
        # stops, and what needs a tab says it can't be used.
        @{ Name = 'Home'; Keys = @('ctrl-w', 'wait:note-name', 'pause:200', 'ctrl-w', 'wait:home-content')
            Has = 'Tab "Tabs"', 'Button "Open"', 'Button "New note space"', 'Button "New note page"', 'Button "Split*" disabled'
            HasNot = 'TabItem "New tab"', 'TabItem "Seeded Space 2"', 'Group "New tab"'
            Focus = 'Group "Home"' }
        @{ Name = 'Home, Tab to its first option'; Keys = @('tab'); Quick = $true; Focus = 'Button "Open"' }
        @{ Name = 'Home, its second'; Keys = @('tab'); Quick = $true; Focus = 'Button "New note space"' }
        @{ Name = 'Home, its third'; Keys = @('tab'); Quick = $true; Focus = 'Button "New note page"' }
        @{ Name = 'Tab actions on Home'; Keys = @('press:tab-actions', 'wait:tab-actions-new')
            Has = 'MenuItem "New tab"', 'MenuItem "Split" disabled', 'MenuItem "Close tab" disabled', 'MenuItem "Reopen closed tab"'
            HasNot = 'MenuItem "Seeded Space 2"', 'MenuItem "New tab" disabled', 'MenuItem "Reopen closed tab" disabled'
            Focus = 'Menu "Tab actions"' }
        @{ Name = 'Home''s Open, by Enter'; Keys = @('escape', 'ctrl-t', 'wait:new-tab-content', 'ctrl-w', 'wait:home-content', 'tab', 'enter', 'wait:search-field'); Quick = $true
            Focus = 'Edit "Type to search"' }
        @{ Name = 'Home again, Escape'; Keys = @('escape'); Quick = $true; Focus = 'Button "Open"' }
        @{ Name = 'Home''s New note page, by Enter'; Keys = @('tab', 'tab', 'enter', 'wait:note-name', 'pause:300'); Quick = $true
            Focus = 'Edit "Page"' }
    ) }
    # Settings, page by page.
    @{ Name = 'settings'; Seed = '2'; Stops = @(
        @{ Name = 'General'; Keys = @('ctrl-,', 'wait:settings-language')
            Has = 'Group "Appearance"', 'RadioButton "Light" unselected', 'RadioButton "Indigo" selected', 'RadioButton "Dock" selected', 'Group "Cursors"', 'RadioButton "Flumen" selected', 'Button "Vim mode" off',
            'Button "Keyboard shortcuts"'
            Focus = 'Group "Settings"' }
        @{ Name = 'Languages'; Keys = @('press:settings-language')
            Focus = 'Menu "Languages"'; Last = 'RadioButton "Tiếng Việt" unselected'; First = 'RadioButton "System" selected'; Back = 'Button "Language, System" collapsed' }
        @{ Name = 'Calendars'; Keys = @('shift-tab*14', 'enter', 'pause:300')
            Has = 'TabItem "Calendars" selected' }
        @{ Name = 'AI apps'; Keys = @('tab', 'enter', 'pause:300')
            Has = 'TabItem "AI apps" selected' }
        @{ Name = 'Your data'; Keys = @('tab', 'enter', 'wait:settings-backup')
            Has = 'TabItem "Your data" selected' }
        @{ Name = 'Storage'; Keys = @('tab', 'enter', 'pause:300')
            Has = 'TabItem "Storage" selected' }
    ) }
    # Tasks: the finder, a task's sheet and what its fields refuse, and a
    # column's menu.
    @{ Name = 'tasks'; Seed = '--tasks 10'; Start = 'home-content'; Stops = @(
        @{ Name = 'Find tasks'; Keys = @('ctrl-4', 'wait:tasks-add', 'press:tasks-search', 'pause:200')
            Focus = 'Edit "Filter tasks"'; Last = 'Button "Close"'; First = 'Edit "Filter tasks"'; Back = 'Group "Tasks"' }
        @{ Name = 'A reminder refused'; Keys = @('press:task-more#0', 'wait:inspector-prop-reminder', 'press:inspector-prop-reminder', 'wait:reminder-time', 'tab*6', 'ctrl-a', 'type:25:99', 'enter')
            Has = 'StatusBar "Use 24-hour time such as 09:30 or 18:00."'
            Focus = 'Edit "Time (24h)" value=25:99' }
        @{ Name = 'A reminder, Escape'; Keys = @('escape'); Quick = $true
            Focus = 'Button "Reminder: None" collapsed' }
        @{ Name = 'An estimate refused'; Keys = @('press:inspector-prop-estimate', 'wait:estimate-note', 'type:soon', 'enter')
            Has = 'StatusBar "Type a time such as 30m, 1h 15m, or 2h."'
            Focus = 'Edit "Estimate" value=soon' }
        @{ Name = 'An estimate, Escape'; Keys = @('escape'); Quick = $true
            Focus = 'Button "Estimate: None" collapsed' }
        @{ Name = 'Linking a note, Escape'; Keys = @('tab', 'enter', 'wait:picker-field', 'escape'); Quick = $true
            Focus = 'Button "Link a note"' }
        @{ Name = 'The board'; Keys = @('press:inspector-close', 'press:tasks-mode#1', 'wait:board')
            Has = 'Group "To do"', 'Button "Add a card to To do"', 'Button "Add a column"' }
        @{ Name = 'A column, by its button'; Keys = @('tab*2', 'enter', 'wait:board-menu-rename')
            Focus = 'Menu "Column actions"'; Last = 'MenuItem "Delete column"'; First = 'MenuItem "Rename"'; Back = 'Button "Column actions" collapsed' }
        @{ Name = 'A card''s sheet'; Keys = @('press:board-add-card#0', 'type:One', 'enter', 'escape', 'press:board-card#0', 'wait:inspector-close')
            Has = 'Button "Choose labels" collapsed', 'RadioButton "No colour" selected', 'RadioButton "Red" unselected', 'Edit "Add a description"', 'Edit "Add a step"' }
        @{ Name = 'The Focus page'; Keys = @('escape', 'ctrl-3', 'wait:focus-start', 'press:focus-history', 'pause:400')
            Has = 'Button "Back to timer"', 'TabItem "All" selected' }
    ) }
    # PDF notes: Tab goes from the page to its marks and on, and what is
    # wrong is said.
    @{ Name = 'pdfs'; Seed = '--pdfs'; Start = 'home-content'; Stops = @(
        @{ Name = 'A PDF that moved'; Keys = @('ctrl-2', 'pause:200', 'ctrl-2', 'wait:spaces-list-keys', 'tab*7', 'enter', 'wait:pdf-missing')
            Has = 'StatusBar "File not found*"', 'Button "Locate…"', 'Button "Remove"'
            Focus = 'Document "PDF"' }
        @{ Name = 'A PDF'; Keys = @('ctrl-2', 'pause:200', 'ctrl-2', 'wait:spaces-list-keys', 'tab*9', 'enter', 'wait:pdf-ready')
            Has = 'Edit "Marks on the PDF"', 'Button "Draw · Ctrl+D"', 'Button "Page 1 of *"'
            Focus = 'Document "PDF"' }
        @{ Name = 'A PDF, Tab to its marks'; Keys = @('tab'); Quick = $true; Focus = 'Edit "Marks on the PDF"' }
        @{ Name = 'A PDF, Tab past its marks'; Keys = @('tab'); Quick = $true; Focus = 'Button "Undo · Ctrl+Z"' }
        @{ Name = 'A PDF, Tab to its page number'; Keys = @('tab*2'); Quick = $true; Focus = 'Button "Page 1 of *"' }
        @{ Name = 'A PDF, the page to go to'; Keys = @('enter', 'wait:page-field'); Quick = $true; Focus = 'Edit "Go to page"' }
        @{ Name = 'A PDF, back from the page to go to'; Keys = @('escape'); Quick = $true; Focus = 'Document "PDF"' }
    ) }
    # AI apps: the page off and on, a tag it refuses, a folder's menu with
    # its Share with AI, and the question before AI apps see a note in it.
    @{ Name = 'ai'; Seed = '2'; Stops = @(
        @{ Name = 'AI apps, off'; Keys = @('ctrl-p', 'wait:palette-field', 'type:AI apps', 'pause:200', 'enter', 'wait:settings-mcp-enabled')
            Has = 'Button "Let AI apps use Flumen" off', 'Button "Shared notes, Read" disabled collapsed', 'Group "Claude Code"', 'Button "Connect all"', 'Button "Look for AI apps again"' }
        @{ Name = 'AI apps, on'; Keys = @('tab', 'enter', 'pause:900')
            Has = 'Button "Shared notes, Read" collapsed', 'Button "Let AI apps move notes to the Trash and back" off', 'Button "Allow Tasks access" off', 'Button "Allow Focus timer access" off'
            Focus = 'Button "Let AI apps use Flumen" on' }
        @{ Name = 'A sharing tag refused'; Keys = @('tab*4', 'ctrl-a', 'type:one tag name that is far longer than forty', 'enter', 'pause:200')
            Has = 'StatusBar "Enter a tag name of 1 to 40 characters."'
            Focus = 'Edit "Sharing tag"' }
        @{ Name = 'A new folder'; Keys = @('escape', 'escape', 'shift-tab*15', 'enter', 'wait:folder-rename-field', 'type:Work', 'enter', 'pause:300')
            Has = 'TreeItem "Work, 0 notes" collapsed'
            Focus = 'Button "Work folder options" collapsed' }
        @{ Name = 'A folder''s menu, by Shift+F10'; Keys = @('shift-f10', 'wait:folder-delete')
            Has = 'MenuItem "Share with AI"'
            Focus = 'MenuItem "New note page"'; Last = 'MenuItem "Delete folder…"'; First = 'MenuItem "New note page"'; Back = 'Button "Work folder options" collapsed' }
        # Past New note page, New drawing, New folder and Rename is Share with AI.
        @{ Name = 'AI apps, on again with a note shared'; Keys = @('enter', 'wait:folder-share', 'tab*4', 'enter', 'pause:300', 'shift-f10', 'wait:folder-new-page', 'enter', 'pause:300', 'ctrl-p', 'wait:palette-field', 'type:AI apps', 'pause:200', 'enter', 'wait:settings-mcp-enabled', 'tab', 'enter', 'pause:900', 'enter', 'wait:settings-mcp-on-ask')
            Has = 'Window "Share 1 note with AI apps? #ai is the tag*"', 'Button "Turn on and share"', 'Button "Let AI apps use Flumen" off'
            Focus = 'Button "Cancel"' }
        @{ Name = 'AI apps, still off after Escape'; Keys = @('escape'); Quick = $true; Focus = 'Button "Let AI apps use Flumen" off' }
        @{ Name = 'Shared notes, from Off'; Keys = @('enter', 'wait:settings-mcp-on-ask', 'tab', 'enter', 'pause:900', 'tab', 'enter', 'wait:settings-mcp-notes-off', 'tab', 'enter', 'pause:300', 'enter', 'wait:settings-mcp-notes-read', 'tab*2', 'enter', 'wait:settings-mcp-on-ask')
            Has = 'Window "Share 1 note with AI apps? #ai is the tag*"', 'Button "Turn on and share"', 'Button "Shared notes, Off" collapsed'
            Focus = 'Button "Cancel"' }
        @{ Name = 'Shared notes, still Off after Escape'; Keys = @('escape'); Quick = $true; Focus = 'Button "Shared notes, Off" collapsed' }
    ) }
    # A note's page: its details, its History, its cover's place, and Vim's
    # mode, which the page says as it changes.
    @{ Name = 'writing'; Seed = '2'; Images = $true; Stops = @(
        @{ Name = 'Note details, its names'; Keys = @('type:Early', 'shift-tab*7', 'enter', 'pause:300')
            Has = 'Window "Note details"', 'Button "Add detail"'
            Focus = 'Edit "Add a name"' }
        @{ Name = 'Note details, a name added'; Keys = @('type:Alias', 'enter', 'pause:300')
            Has = 'Button "Remove the name Alias"' }
        @{ Name = 'History'; Keys = @('escape', 'escape', 'shift-tab*6', 'enter', 'wait:note-menu-history', 'tab*6', 'enter', 'wait:history-row')
            Has = 'ListItem "Now" selected'
            Focus = 'ListItem "Now" selected' }
        @{ Name = 'A cover to move'; Keys = @('escape', 'answer:images\photo.jpg', 'shift-tab*6', 'enter', 'wait:note-menu-cover-add', 'tab*8', 'enter', 'wait:note-cover', 'enter', 'wait:note-menu-cover-reposition', 'tab*9', 'enter', 'wait:cover-save')
            Has = 'Button "Cancel"', 'Button "Save"'
            Focus = 'Slider "Reposition"' }
        @{ Name = 'Vim on'; Keys = @('escape', 'ctrl-,', 'wait:settings-language', 'tab*30', 'space', 'escape', 'pause:200')
            Has = 'StatusBar "NORMAL"' }
        @{ Name = 'Vim, writing'; Keys = @('i', 'pause:100')
            Has = 'StatusBar "INSERT"'
            Focus = 'Edit "Page"' }
        @{ Name = 'Vim, the finder'; Keys = @('escape', 'ctrl-k', 'wait:search-field'); Quick = $true; Focus = 'Edit "Type to search"' }
        @{ Name = 'Vim, Shift+Tab leaves the page'; Keys = @('escape', 'shift-tab'); Quick = $true; Focus = 'Button "Image: paste or drag one in · Ctrl+V"' }
    ) }
    # A note space with the Ribbon: its box's settings, the draw row, and the
    # width and opacity that are on.
    @{ Name = 'canvas'; Seed = '3'; Args = '--toolbar', 'ribbon'; Stops = @(
        @{ Name = 'A box'; Keys = @('enter', 'type:Box one', 'escape')
            Has = 'ToolBar "This box settings"', 'Button "Write · Enter"', 'Button "Delete · Delete"', 'Button "Hand · hold Space"'
            Focus = 'Edit "Canvas" value=Box one' }
        @{ Name = 'The draw row'; Keys = @('escape', 'ctrl-d')
            Has = 'ToolBar "Draw tools"', 'Button "Pen · P" on', 'Button "Lasso · S"', 'Button "Medium" on', 'Button "Opacity 100%" on', 'Button "Done · Esc"' }
        @{ Name = 'The note''s menu on the Ribbon'; Keys = @('escape', 'press:note-more')
            Has = 'MenuItem "History…"' }
    ) }
    # The narrowest window: what the keys reach on a page or in a menu
    # taller than it scrolls into view.
    @{ Name = 'small'; Seed = '2'; Args = '--window-size', '640x420'; InView = $true; Stops = @(
        @{ Name = 'Settings, far down'; Keys = @('ctrl-,', 'wait:settings-keys', 'tab*15'); Quick = $true; Focus = 'Button "Show floating icon" on' }
        @{ Name = 'Settings, back up'; Keys = @('shift-tab*14'); Quick = $true; Focus = 'RadioButton "System" selected' }
        @{ Name = 'A note''s menu, its last row'; Keys = @('escape', 'press:note-more', 'up'); Quick = $true; Focus = 'MenuItem "Move to Trash"' }
        @{ Name = 'A note''s menu, its first row'; Keys = @('down'); Quick = $true; Focus = 'MenuItem "Star"' }
    ) }
    # The companion's bar: its field, its chips, the types it lists, and
    # what it saved.
    @{ Name = 'companion'; Seed = '2'; Companion = $true; Stops = @(
        @{ Name = 'The bar'; Bar = $true; Keys = @(@{ press = 'float-icon'; window = 'icon'; by = @(1, 1); ms = 300 }, @{ wait = 'float-field'; window = 'popup' })
            Has = 'Window "Flumen companion"', 'Edit "Capture"', 'Button "Where it goes: New scratch note" collapsed', 'Button "Add a tag (Ctrl+T)" collapsed', 'Button "Timer 25:00"', 'Button "Open Flumen"' }
        @{ Name = 'The types'; Bar = $true; Keys = @(, @{ text = '/'; window = 'popup' })
            Has = 'Menu "Capture types"', 'MenuItem "Task"', 'MenuItem "Flashcard"' }
        @{ Name = 'What it saved'; Bar = $true; Keys = @(@{ key = 'backspace'; window = 'popup' }, @{ text = 'Call Ana'; window = 'popup' }, @{ key = 'enter'; window = 'popup' })
            Has = 'StatusBar "Saved*"' }
    ) }
    )
}
