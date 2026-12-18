# The bar's quick types, each landing where the bar said: ten cards typed
# one after another and four pasted in one go into a note picked from the
# destination chip, which Study then reviews as fourteen; a task for today
# and one for tomorrow on Tasks; a checklist in a new scratch note; a list
# at the end of a picked note; and code with its spacing. Then the `/`
# menu, Backspace on an empty type, and every size a multiple of 4.
#
# The paste puts the lecture lines on the clipboard first, as check-paging
# does, and gives the clipboard back after.

$primaryMon = [FlumenWin]::Monitors() | Where-Object Primary
function BarWaitIcon { @{ wait = 'float-icon'; window = 'icon' } }
function BarOpen { @{ click = 'float-icon'; window = 'icon' }; @{ wait = 'float-field'; window = 'popup' } }
function BarKey([string]$key) { @{ key = $key; window = 'popup' } }
function BarText([string]$text) { @{ text = $text; window = 'popup' } }
function BarClick([string]$probe, [int]$nth = 0) { @{ click = $probe; window = 'popup'; nth = $nth } }
function BarWait([string]$probe) { @{ wait = $probe; window = 'popup' } }
function BarGone { @{ gone = 'popup' } }
# A run that ended by itself, cleanly, after every step; pauses are no step.
function BarRan($report, [object[]]$steps) { $count = @($steps | Where-Object { -not $_.Contains('pause') }).Count; $report.Exited -and $report.ExitCode -eq 0 -and $report.Steps.Count -eq $count -and -not $report.Stderr }
function BarShow($report) { "exit $($report.ExitCode), $($report.Steps.Count) steps$(if ($report.Stderr) { ': ' + $report.Stderr })" }
function BarUnquote([string]$s) { $s -replace '\\n', "`n" -replace '\\"', '"' -replace '\\\\', '\' }
# Each note of the dump by name, with its blocks as "<kind> <text>".
function Read-Blocks([string[]]$dump) {
    $q = '"((?:[^"\\]|\\.)*)"'
    $notes = [ordered]@{}; $current = $null
    foreach ($line in $dump) {
        if ($line -match "^space $q") {
            $current = BarUnquote $Matches[1]
            $notes[$current] = [Collections.Generic.List[string]]::new()
        } elseif ($null -ne $current -and $line -match "^(\S+) \[[^\]]*\] $q") {
            if ($Matches[2]) { $notes[$current].Add("$($Matches[1]) $(BarUnquote $Matches[2])") }
        } elseif ($line -notmatch '^(box|view) ') {
            $current = $null
        }
    }
    $notes
}
function Review-Lines($report) {
    @($report.Lines | ForEach-Object {
            if ($_ -match '^review snapshot=\d+ space="((?:[^"\\]|\\.)*)" cards=(\d+) state=(\w+) .* total=(\d+) unix-ms=\d+$') {
                [pscustomobject]@{ Space = $Matches[1]; Cards = [int]$Matches[2]; State = $Matches[3]; Total = [int]$Matches[4] }
            } })
}

# Ten cards typed into Anatomy, picked from the chip, then four pasted.
$cards = New-Data 'bar-cards'
$steps = @((BarWaitIcon)) + (BarOpen) + @((BarText 'Anatomy'), (BarKey 'enter'), (BarGone)) + (BarOpen) + @(
    (BarText 'question 1 ?? '), (BarWait 'float-answer'), (BarClick 'float-dest'), (BarWait 'float-dest-field'), (BarClick 'float-dest-note'),
    (BarWait 'float-answer'), (BarText 'answer 1'), (BarKey 'enter'))
foreach ($n in 2..10) { $steps += @((BarText "question $n"), (BarKey 'enter'), (BarText "answer $n"), (BarKey 'enter')) }
$steps += @(@{ pause = 300 }, (BarKey 'escape'), (BarWait 'float-saved'), (BarGone))
$lecture = @(
    'Which artery usually supplies the SA node? ?? The right coronary artery',
    'A heading the paste brought along',
    'Normal adult resting heart rate? ?? 60 to 100 beats a minute',
    'First drug for anaphylaxis? ?? Intramuscular adrenaline',
    'What does the vagus nerve do to heart rate? ?? Slows it') -join "`r`n"
$steps += (BarOpen) + @((BarKey 'ctrl-v'), (BarWait 'float-cards'), @{ pause = 300 }, (BarKey 'enter'), (BarWait 'float-saved'),
    (BarClick 'float-confirm-open'), (BarGone), @{ wait = 'space-review' }, @{ click = 'space-review' }, @{ wait = 'review-card' }, @{ pause = 400 }, @{ quit = $true })
$userClipboard = Get-Clipboard -Raw -ErrorAction SilentlyContinue
try {
    Set-Clipboard -Value $lecture
    $report = Complete-Float (Start-Float $cards 'cards' $steps) 60000
} finally {
    if ($userClipboard) { Set-Clipboard -Value $userClipboard }
}
$notes = Read-Blocks (Get-Dump $cards)
$anatomy = @($notes['Anatomy'])
$typed = @($anatomy | Where-Object { $_ -like 'card question *' })
$pasted = @($anatomy | Where-Object { $_ -like 'card *' -and $_ -notlike 'card question *' })
$saved = Get-Saved $report
Check (BarRan $report $steps) "ten cards typed, four pasted, and Study run to the end ($(BarShow $report))"
Check ($typed.Count -eq 10 -and $typed[0] -ceq "card question 1`nanswer 1" -and $typed[9] -ceq "card question 10`nanswer 10") "the ten typed cards are in Anatomy, question and answer, in order ($($typed.Count): $($typed[0] -replace "`n", ' / ') .. $($typed[-1] -replace "`n", ' / '))"
Check ($pasted.Count -eq 4 -and $pasted[0] -ceq "card Which artery usually supplies the SA node?`nThe right coronary artery" -and -not ($anatomy -match 'heading the paste')) "the four pasted cards follow them, and the line without ?? was left out ($($pasted.Count))"
Check (@($saved | Where-Object { $_.Kind -eq 'cards' -and $_.To -eq 'note' -and $_.Name -eq 'Anatomy' }).Count -eq 11 -and @($notes.Keys | Where-Object { $_ -ne 'Anatomy' -and @($notes[$_] | Where-Object { $_ -like 'card *' }).Count -gt 0 }).Count -eq 0) "every save went to the picked note and no card landed anywhere else ($(@($saved | ForEach-Object Text) -join '; '))"
$counts = @(Get-Bars $report | Where-Object { $_.Kind -eq 'card' } | ForEach-Object Chip | Select-Object -Unique)
$pasteChip = @(Get-Bars $report | Where-Object { $_.Chip -like '4 cards*' } | ForEach-Object Chip | Select-Object -Unique)
Check ($counts -contains '9 in' -and $pasteChip.Count -eq 1 -and $pasteChip[0] -like '4 cards * 1 line left out') "the bar counted the cards in Anatomy as they went in, and the paste's chip said what Enter would leave out ($($counts -join ', '); $($pasteChip -join ', '))"
$review = Review-Lines $report | Where-Object { $_.State -eq 'question' } | Select-Object -First 1
Check ($review -and $review.Space -eq 'Anatomy' -and $review.Total -eq 14) "the confirmation's Open opened Anatomy, and Study reviews all fourteen ($(if ($review) { "$($review.Space): $($review.Total)" } else { 'no review' }))"
$confirmed = @($report.Lines | Where-Object { $_ -like 'float-bar * view=confirm *' })
Check ($confirmed.Count -ge 2) "each run of cards ended in the confirmation ($($confirmed.Count))"

# A click away from a paste with lines that aren't cards was never a
# "make cards" press: the whole paste is kept as a note, exactly as pasted.
$mixed = New-Data 'bar-mixed'
$steps = @((BarWaitIcon)) + (BarOpen) + @((BarKey 'ctrl-v'), (BarWait 'float-cards'), @{ pause = 300 }, @{ os = 'click-away' }, (BarGone), @{ pause = 300 }, @{ quit = $true })
$userClipboard = Get-Clipboard -Raw -ErrorAction SilentlyContinue
try {
    Set-Clipboard -Value $lecture
    $report = Complete-Float (Start-Float $mixed 'mixed' $steps)
} finally {
    if ($userClipboard) { Set-Clipboard -Value $userClipboard }
}
$notes = Read-Blocks (Get-Dump $mixed)
$kept = @($notes.Values | ForEach-Object { $_ })
$lines = @($lecture -split "`r`n")
Check ((BarRan $report $steps) -and $kept.Count -eq 5 -and (($kept | ForEach-Object { $_ -replace '^p ', '' }) -join '|') -ceq ($lines -join '|') -and -not ($kept -like 'card *')) "a click away from a paste with a line that isn't a card kept all five lines as a note, no card made ($($kept.Count) blocks; $(BarShow $report))"

# A task for today and one for tomorrow, a checklist, a list at the end of
# a picked note, and code, each where the bar said.
$types = New-Data 'bar-types'
$steps = @((BarWaitIcon)) + (BarOpen) + @((BarText 'Groceries'), (BarKey 'enter'), (BarGone)) + (BarOpen) + @(
    (BarText '/task '), (BarText 'Call Ann'), (BarKey 'enter'), (BarGone)) + (BarOpen) + @(
    (BarText '/ta'), (BarWait 'float-type-task'), (BarKey 'enter'), (BarWait 'float-due'), (BarText 'Book flights'), (BarClick 'float-due'), (BarKey 'enter'), (BarGone)) + (BarOpen) + @(
    (BarText '[ ] milk'), (BarKey 'enter'), (BarText 'eggs'), (BarKey 'enter'), (BarKey 'enter'), (BarGone)) + (BarOpen) + @(
    (BarText '- one'), (BarKey 'enter'), (BarText 'two'), (BarClick 'float-dest'), (BarWait 'float-dest-field'), (BarText 'groc'), @{ pause = 200 },
    (BarClick 'float-dest-note'), (BarWait 'float-field'), (BarKey 'ctrl-enter'), (BarGone)) + (BarOpen) + @(
    (BarText '```'), (BarText 'fn main() {'), (BarKey 'enter'), (BarText '    let x = 1;'), (BarKey 'enter'), (BarKey 'enter'), (BarText '}'), (BarKey 'ctrl-enter'), (BarGone), @{ pause = 300 }, @{ quit = $true })
$report = Complete-Float (Start-Float $types 'types' $steps) 60000
$dump = Get-Dump $types
$notes = Read-Blocks $dump
$today = [DateTime]::Now.ToString('yyyy-MM-dd'); $tomorrow = [DateTime]::Now.AddDays(1).ToString('yyyy-MM-dd')
$tasks = @($dump | Where-Object { $_ -like 'task *' })
Check (BarRan $report $steps) "the task, checklist, list, and code replay ran to the end ($(BarShow $report))"
Check (($tasks -match '^task open "Call Ann" due ' + [regex]::Escape($today) + ' ').Count -eq 1 -and ($tasks -match '^task open "Book flights" due ' + [regex]::Escape($tomorrow) + ' ').Count -eq 1) "/task  made a task for today, and the / menu's Task with the date chip clicked once one for tomorrow ($($tasks -join ' | '))"
$checklist = @($notes['milk'])
Check (($checklist -join '|') -ceq 'check milk|check eggs') "the checklist is a new scratch note of two unchecked items, and Enter on the empty third saved it ($($checklist -join '|'))"
$groceries = @($notes['Groceries'])
Check (($groceries -join '|') -ceq 'p Groceries|bullet one|bullet two') "the list went to the end of Groceries, picked by searching, after what it held ($($groceries -join '|'))"
$code = @($notes['fn main() {'])
Check (($code -join '|') -ceq "code:plain fn main() {`n    let x = 1;`n`n}") "the code is one code block with its indent and its blank line kept ($(($code -join '|') -replace "`n", '\n'))"
$kinds = @(Get-Saved $report | ForEach-Object { "$($_.Kind) $($_.To)" })
Check (($kinds -join ', ') -eq 'note new, task tasks, task tasks, checklist new, list note, code new') "each save reported its type and where it went ($($kinds -join ', '))"
$menus = @(Get-Bars $report | Where-Object Menu -eq 'types')
Check ($menus.Count -ge 1 -and (Get-Bars $report | Where-Object { $_.Kind -eq 'task' -and $_.Chip -eq 'tomorrow' }).Count -ge 1) "the / menu opened from the typed slash, and the date chip read tomorrow after one click ($($menus.Count) menu states)"

# Backspace on an empty type goes back to a plain note, and the type's chip
# opens the same list.
$back = New-Data 'bar-back'
$steps = @((BarWaitIcon)) + (BarOpen) + @((BarText '- '), (BarWait 'float-kind'), (BarKey 'backspace'), @{ pause = 200 }, (BarText '[ ] '), (BarClick 'float-kind'), (BarWait 'float-type-code'),
    (BarClick 'float-type-code'), (BarText 'x'), (BarKey 'ctrl-enter'), (BarGone), @{ pause = 300 }, @{ quit = $true })
$report = Complete-Float (Start-Float $back 'back' $steps)
$kindsSeen = @(Get-Bars $report | ForEach-Object Kind | Select-Object -Unique)
$notes = Read-Blocks (Get-Dump $back)
Check ((BarRan $report $steps) -and ($kindsSeen -join ',') -eq 'note,list,checklist,code' -and (@($notes['x']) -join '|') -ceq 'code:plain x') "Backspace on an empty list went back to a note, the checklist's chip opened the list, Code was picked from it, and Ctrl+Enter saved the code ($($kindsSeen -join ','); $(BarShow $report))"

# Every size the bar drew is a multiple of 4, and its window's shape is that
# size at the monitor's scale.
$all = @(Get-Bars $report) + @(Get-Bars (Complete-Float (Start-Float (New-Data 'bar-sizes') 'sizes' (@((BarWaitIcon)) + (BarOpen) + @((BarText 'q ?? '), @{ pause = 400 }, (BarKey 'escape'), (BarGone), @{ quit = $true })))))
$odd = @($all | Where-Object { $_.W % 4 -or $_.H % 4 })
$scale = $primaryMon.Dpi / 96.0
# The last state of each view and type, once its width has stopped moving.
$settled = @($all | Where-Object { $_.View -eq 'capture' -and $_.Menu -eq 'none' } | Group-Object { "$($_.View) $($_.Kind)" } | ForEach-Object { $_.Group[-1] })
$off = @($settled | Where-Object { [math]::Abs($_.Shape[2] - [math]::Round($_.W * $scale)) -gt 1 })
Check ($all.Count -ge 4 -and $odd.Count -eq 0 -and $off.Count -eq 0 -and ($all | Where-Object Kind -eq 'card' | Select-Object -First 1).W -eq 720) "every bar size is a multiple of 4 (widths $(@($all.W | Select-Object -Unique) -join ','), heights $(@($all.H | Select-Object -Unique) -join ',')), and its shape is that size at $([math]::Round($scale * 100))%"

# Tags on a quick note: a #word typed tags it, the tag chip's list makes a
# new tag from its field and picks an existing one by filtering, and the
# notes the captures land in carry them.
$tagsDir = New-Data 'bar-tags'
$steps = @((BarWaitIcon)) + (BarOpen) + @(
    (BarText 'Plan trip #travel'), (BarClick 'float-tags'), (BarWait 'float-tag-field'), (BarText 'Work'), (BarWait 'float-tag-new'), (BarKey 'enter'), @{ pause = 200 },
    (BarKey 'escape'), (BarWait 'float-field'), (BarKey 'enter'), (BarGone)) + (BarOpen) + @(
    (BarText 'Second thought'), (BarKey 'ctrl-t'), (BarWait 'float-tag-field'), (BarText 'wor'), @{ pause = 200 }, (BarClick 'float-tag'), @{ pause = 200 },
    (BarKey 'escape'), (BarWait 'float-field'), (BarKey 'enter'), (BarWait 'float-saved'), (BarClick 'float-confirm-open'), (BarGone), @{ pause = 400 }, @{ key = 'ctrl-2' }, @{ wait = 'tree-note' }, @{ pause = 400 }, @{ quit = $true })
$report = Complete-Float (Start-Float $tagsDir 'tags' $steps) 40000
$rows = @($report.Lines | Where-Object { $_ -match '^spaces-row ' } | Select-Object -Last 40)
$tripRow = $rows | Where-Object { $_ -match 'title="Plan trip #travel"' } | Select-Object -Last 1
$secondRow = $rows | Where-Object { $_ -match 'title="Second thought"' } | Select-Object -Last 1
$tagChips = @(Get-Bars $report | Where-Object Kind -eq 'note' | ForEach-Object Chip | Select-Object -Unique)
$tagMenus = @(Get-Bars $report | Where-Object Menu -eq 'tags')
Check (BarRan $report $steps) "the tags replay ran to the end ($(BarShow $report))"
Check ($tagMenus.Count -ge 1 -and $tagChips -contains '#travel' -and ($tagChips -contains '#Work #travel' -or $tagChips -contains '#travel #Work')) "the chip showed the typed #travel at once, then the new tag Work made from the list's field ($($tagChips -join ', '))"
Check ([bool]$tripRow -and ($tripRow -match 'tags=\["travel", "Work"\]' -or $tripRow -match 'tags=\["Work", "travel"\]')) "the first note carries travel and Work ($tripRow)"
Check ([bool]$secondRow -and $secondRow -match 'tags=\["Work"\]') "typing wor in the list found Work, and the second note carries only it ($secondRow)"
