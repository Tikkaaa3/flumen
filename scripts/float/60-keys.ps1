# The bar with no mouse. Ctrl+Tab swaps the text and the timer and back,
# for every type, with the text, the caret or the selection, the picked
# note and the tags as they were, and the main window's tab never changes.
# Tab walks from the text to New scratch note, Tag, the timer, Open Flumen
# and around, Shift+Tab the other way, and Enter presses each. A note or a
# tag picked with the keys leaves the caret in the text. Tab still picks
# from the open list of types and indents code, and a card's Tab goes from
# the question to the answer and on. Then the tooltips, whose part of the
# window shows whole.

$primaryMon = [FlumenWin]::Monitors() | Where-Object Primary
# A button is pressed as the key comes up, so Enter there is a press and a
# release.
function KeysPress([int]$tabs, [string]$key = 'tab') { @(for ($i = 0; $i -lt $tabs; $i++) { BarKey $key }) + @((BarKey 'enter'), @{ release = 'enter'; window = 'popup' }) }
# To the timer and back with Ctrl+Tab.
function KeysSwap { @((BarKey 'ctrl-tab'), (BarWait 'float-start'), (BarKey 'ctrl-tab'), (BarWait 'float-open'), @{ pause = 200 }) }
function KeysNotes([string]$dir) { $notes = Read-Blocks (Get-Dump $dir); , @($notes.Keys | ForEach-Object { @($notes[$_]) } | Where-Object { $_ }) }
function KeysViews($report) { $last = ''; (@(Get-Bars $report | ForEach-Object View | Where-Object { if ($_ -ne $last) { $_ }; $last = $_ })) -join ' ' }

# Every replay first, and then what each one did. They share nothing, so
# they run side by side, three at the most.
$swap = New-Data 'keys-swap'
$swapSteps = @((BarWaitIcon))
$swapSteps += (BarOpen) + @((BarText 'nte'), (BarKey 'left'), (BarKey 'left')) + (KeysSwap) + @((BarText 'o'), (BarKey 'enter'), (BarGone))
$swapSteps += (BarOpen) + @((BarText 'pick XX me'), (BarKey 'left'), (BarKey 'left'), (BarKey 'left'), (BarKey 'shift-left'), (BarKey 'shift-left')) + (KeysSwap) + @((BarText 'only'), (BarKey 'enter'), (BarGone))
$swapSteps += (BarOpen) + @((BarText '/task '), (BarText 'tsk'), (BarKey 'left'), (BarKey 'left')) + (KeysSwap) + @((BarText 'a'), (BarKey 'enter'), (BarGone))
$swapSteps += (BarOpen) + @((BarText '[ ] chck'), (BarKey 'left'), (BarKey 'left')) + (KeysSwap) + @((BarText 'e'), (BarKey 'ctrl-enter'), (BarGone))
$swapSteps += (BarOpen) + @((BarText '- lst'), (BarKey 'left'), (BarKey 'left')) + (KeysSwap) + @((BarText 'i'), (BarKey 'ctrl-enter'), (BarGone))
$swapSteps += (BarOpen) + @((BarText '```'), (BarText 'cde'), (BarKey 'left'), (BarKey 'left')) + (KeysSwap) + @((BarText 'o'), (BarKey 'ctrl-enter'), (BarGone))
$swapSteps += (BarOpen) + @((BarText 'qstion ?? '), (BarWait 'float-answer'), (BarText 'answr'), (BarKey 'left')) + (KeysSwap) + @((BarText 'e'), (BarKey 'shift-tab'), (BarKey 'home'), (BarKey 'right')) + (KeysSwap) + @(
    (BarText 'ue'), (BarKey 'enter'), (BarKey 'enter'), (BarKey 'escape'), (BarGone), @{ pause = 300 }, @{ quit = $true })
$swapRun = Start-Float $swap 'swap' $swapSteps
$hold = New-Data 'keys-hold'
$holdSteps = @((BarWaitIcon)) + (BarOpen) + @((BarText 'Groceries'), (BarKey 'enter'), (BarGone), @{ key = 'ctrl-n' }, @{ pause = 300 }, @{ key = 'ctrl-t' }, @{ pause = 500 }) + (BarOpen) + @(
    (BarText 'milk'), (BarKey 'ctrl-o'), (BarWait 'float-dest-field'), (BarText 'groc'), @{ pause = 200 }, (BarKey 'down'), (BarKey 'enter'), @{ pause = 200 }, (BarText ' and'),
    (BarKey 'ctrl-t'), (BarWait 'float-tag-field'), (BarText 'Shop'), (BarWait 'float-tag-new'), (BarKey 'enter'), @{ pause = 200 }, (BarText ' eg'), @{ pause = 200 }) + (KeysSwap) + @(
    (BarText 'g'), (BarKey 'ctrl-t'), (BarWait 'float-tag-field'), (BarKey 'ctrl-tab'), (BarWait 'float-start'), (BarKey 'ctrl-shift-tab'), @{ pause = 200 }, (BarKey 'ctrl-tab'), (BarWait 'float-field'), (BarKey 'ctrl-shift-tab'), (BarText 's'), @{ pause = 300 },
    (BarKey 'enter'), (BarGone), @{ pause = 300 }, @{ quit = $true })
$holdRun = Start-Float $hold 'hold' $holdSteps
$walk = New-Data 'keys-walk'
$walkSteps = @((BarWaitIcon)) + (BarOpen) + @((BarText 'wa')) + (KeysPress 1) + @((BarWait 'float-dest-field'), @{ pause = 200 }, (BarKey 'escape'), @{ pause = 200 }) +
    (KeysPress 2) + @((BarWait 'float-tag-field'), @{ pause = 200 }, (BarKey 'escape'), @{ pause = 200 }) +
    (KeysPress 3) + @((BarWait 'float-start'), @{ pause = 200 }) +
    # In the timer: Start, the pen, Open Flumen, and around to Start.
    (KeysPress 1) + @((BarWait 'float-field'), @{ pause = 200 }, (BarText 'l')) +
    # Around the note both ways, and back in the text.
    @((BarKey 'tab'), (BarKey 'tab'), (BarKey 'tab'), (BarKey 'tab'), (BarKey 'tab'), (BarText 'k')) +
    @((BarKey 'shift-tab'), (BarKey 'shift-tab'), (BarKey 'shift-tab'), (BarKey 'shift-tab'), (BarKey 'shift-tab'), (BarText 's'), @{ pause = 200 }) +
    (KeysPress 4 'shift-tab') + @((BarWait 'float-dest-field'), @{ pause = 200 }, (BarKey 'escape'), @{ pause = 200 }) +
    (KeysPress 4) + @((BarGone), @{ pause = 300 }, @{ quit = $true })
$walkRun = Start-Float $walk 'walk' $walkSteps

# Every type there and back. The caret sits inside each text, where one
# letter is missing, so the letter typed after the swap shows where it
# came back to.
$steps = $swapSteps; $report = Complete-Float $swapRun 90000
$kept = KeysNotes $swap
$tasks = @(Get-Dump $swap | Where-Object { $_ -like 'task open "task"*' })
Check (BarRan $report $steps) "Ctrl+Tab to the timer and back in every type ran to the end ($(BarShow $report))"
Check ($kept -ccontains 'p note' -and $kept -ccontains 'check check' -and $kept -ccontains 'bullet list' -and $kept -ccontains 'code:plain code' -and $tasks.Count -eq 1) "a letter typed after Ctrl+Tab there and back went in where the caret was, in a note, task, checklist, list and code ($($kept -join ' | '); $($tasks.Count) task)"
Check ($kept -ccontains 'p pick only me') "and over the selection when there was one ($($kept -join ' | '))"
Check ($kept -ccontains "card question`nanswer") "a card's caret came back to the answer, and to the question when that had it ($(@($kept | Where-Object { $_ -like 'card *' }) -join ' | ' -replace "`n", ' / '))"

# The picked note and the tags outlast the swap, and with a list open
# Ctrl+Tab closes it. Two tabs are open in the main window, and neither
# Ctrl+Tab nor Ctrl+Shift+Tab in the bar changes which one shows.
$steps = $holdSteps; $report = Complete-Float $holdRun 60000
$groceries = @((Read-Blocks (Get-Dump $hold))['Groceries'])
$last = @(Get-Bars $report | Where-Object { $_.View -eq 'capture' -and $_.Dest -eq 'Groceries' } | Select-Object -Last 1)
Check (BarRan $report $steps) "a note and a tag picked by keys, then Ctrl+Tab, ran to the end ($(BarShow $report))"
Check (($groceries -join '|') -ceq 'p Groceries|p milk and eggs') "after a note, then a tag, picked with Enter, typing went on in the text, and the text went to the picked note ($($groceries -join '|'))"
Check ($last.Count -eq 1 -and $last[0].Chip -ceq '#Shop' -and $last[0].Menu -eq 'none') "the note and the tag stayed picked through Ctrl+Tab, which closed the open list ($(if ($last) { "$($last[0].Dest) $($last[0].Chip) $($last[0].Menu)" }))"
$views = KeysViews $report
Check ($views -like '*capture timer capture timer capture confirm*') "Ctrl+Shift+Tab in the bar does nothing, in the text or in the timer ($views)"
$swapped = @(Get-Bars $report | Where-Object View -eq 'timer' | Select-Object -First 1 | ForEach-Object At)
$tabs = @($report.Lines | ForEach-Object { if ($_ -match '^tabs snapshot=\d+ .*tabs=\[(.*?)\] active=(\S+) .* unix-ms=(\d+)$') { [pscustomobject]@{ Text = "[$($Matches[1])] active $($Matches[2])"; At = [long]$Matches[3] } } })
$after = @($tabs | Where-Object { $swapped.Count -eq 1 -and $_.At -ge $swapped[0] })
Check ($swapped.Count -eq 1 -and $tabs.Count -ge 2 -and $tabs[-1].Text -match ',' -and $after.Count -eq 0) "and the main window's two tabs never changed with the keys pressed in the bar ($($tabs | Select-Object -Last 1 -ExpandProperty Text), $($after.Count) changes)"

# The walk of a note, one press at a time: each button by its place.
$steps = $walkSteps; $report = Complete-Float $walkRun 60000
$order = ''; $prev = ''
foreach ($b in Get-Bars $report) { $now = if ($b.View -eq 'timer') { 'timer' } else { $b.Menu }; if ($now -ne $prev -and $now -ne 'none') { $order += "$now " }; $prev = $now }
$kept = KeysNotes $walk
Check (BarRan $report $steps) "Tab and Enter through a note's buttons ran to the end ($(BarShow $report))"
Check ($order.Trim() -eq 'dest tags timer dest') "the first Tab reaches New scratch note, the second Tag, the third the timer, and Shift+Tab gets back to New scratch note ($($order.Trim()))"
Check (($report.Events -join ' ') -like '*open-main*' -and $kept -ccontains 'p walks') "the fourth reaches Open Flumen, the fifth is back in the text, as five Shift+Tabs are, and the timer's pen goes back to it ($($kept -join ' | '); $($report.Events -join ' '))"

# The last two, now that those three are done.
$types = New-Data 'keys-types'
$typesSteps = @((BarWaitIcon)) + (BarOpen) + @((BarText '/co'), (BarWait 'float-type-code'), (BarKey 'tab'), @{ pause = 200 }, (BarKey 'tab'), (BarText 'x')) + (KeysPress 1 'shift-tab') + @((BarWait 'float-type-code'), (BarKey 'escape'), @{ pause = 200 }, (BarText 'y'), (BarKey 'ctrl-enter'), (BarGone)) +
    (BarOpen) + @((BarText '/fl'), (BarWait 'float-type-card'), (BarKey 'tab'), (BarWait 'float-question'), @{ pause = 200 }, (BarText 'front'), (BarKey 'tab'), (BarText 'back')) + (KeysPress 1) + @((BarWait 'float-dest-field'), (BarKey 'enter'), @{ pause = 200 }, (BarText ' side'), (BarKey 'enter'), (BarKey 'escape'), (BarGone), @{ pause = 300 }, @{ quit = $true })
$typesRun = Start-Float $types 'types' $typesSteps
$tips = New-Data 'keys-tips'
$tipsSteps = @((BarWaitIcon)) + (BarOpen) + @((BarText 'x'), (BarKey 'enter'), (BarGone)) + (BarOpen) + @(@{ pause = 300 })
# On the lower part of each button, where the tooltip hangs past the bar.
# The first save took the hint away, so nothing else shows under it.
foreach ($probe in 'float-dest', 'float-tags', 'float-time') { $tipsSteps += @(@{ hover = $probe; window = 'popup'; by = @(0, 10) }, @{ pause = 900 }, @{ hover = 'float-field'; window = 'popup' }, @{ pause = 400 }) }
$tipsSteps += @((BarKey 'ctrl-tab'), (BarWait 'float-back'), @{ hover = 'float-back'; window = 'popup'; by = @(0, 10) }, @{ pause = 900 })
# Then the timer as the keys reach it. Nothing moves the pointer after, and
# the bar stays for the picture, on a busy PC too.
$tipsSteps += @((BarKey 'ctrl-tab'), (BarWait 'float-field'), (BarKey 'ctrl-tab'), (BarWait 'float-back'))
# The number the replay prints for that step, which counts from 0.
$onStart = @($tipsSteps | Where-Object { -not $_.Contains('pause') }).Count - 1
$tipsSteps += @(@{ pause = 3000 }, (BarKey 'escape'), (BarGone), @{ quit = $true })
$tipsRun = Start-Float $tips 'tips' $tipsSteps
$ringShot = Join-Path $tips 'start.png'
if (Read-Until $tipsRun "^replay step=$onStart " 40000) {
    Start-Sleep -Milliseconds 400
    $bar = Get-ToolWindows $tipsRun | Where-Object { $_.Rect[2] -ne $_.Rect[3] } | Select-Object -First 1
    if ($bar) { Save-WindowShot $bar.Handle $ringShot }
}

# Tab in the list of types picks, in code it indents and Shift+Tab leaves,
# and from a card's question it goes to the answer, then where it goes.
$steps = $typesSteps; $report = Complete-Float $typesRun 60000
$kept = KeysNotes $types
Check ((BarRan $report $steps) -and $kept -ccontains 'code:plain     xy') "Tab picked Code from the open list and then indented, and Shift+Tab reached the type's chip ($($kept -join ' | ' -replace "`n", ' / '); $(BarShow $report))"
Check ($kept -ccontains "card front`nback side") "a card's Tab went from the question to the answer to where it goes, and the pick gave the answer the caret back ($($kept -join ' | ' -replace "`n", ' / '))"

# Start is filled with the accent, so its focus ring needs a line of another
# colour inside the fill's edge. Across the button's left edge, 527 logical
# pixels in, the row through its middle meets that line before the fill.
$line = 0
if (Test-Path $ringShot) {
    $k = $primaryMon.Dpi / 96.0
    $picture = [Drawing.Bitmap]::new($ringShot)
    $fill = $picture.GetPixel([int](527 * $k + 6 * $k), [int](32 * $k))
    foreach ($x in [int][math]::Ceiling(528 * $k)..[int](532 * $k)) {
        $at = $picture.GetPixel($x, [int](32 * $k))
        $line = [math]::Max($line, [math]::Max([math]::Abs($at.R - $fill.R), [math]::Max([math]::Abs($at.G - $fill.G), [math]::Abs($at.B - $fill.B))))
    }
    $picture.Dispose()
}
Check ($line -ge 60) "after Ctrl+Tab the timer's Start shows its focus ring on its own fill (a line $line of 255 from the fill)"

# A tooltip names its button's keys under the pointer, past the bar's edge,
# and the window's shape grows by it while it shows.
$steps = $tipsSteps; $report = Complete-Float $tipsRun 40000
$noted = @(Get-Bars $report | Where-Object { $_.View -ne 'confirm' -and -not $_.Hints })
$barH = [int][math]::Round(48 * $primaryMon.Dpi / 96.0)
$grown = @{}
foreach ($view in 'capture', 'timer') { $tall = $false; $grown[$view] = 0; foreach ($b in $noted | Where-Object View -eq $view) { $now = $b.Shape[3] -gt $barH + 2; if ($now -and -not $tall) { $grown[$view]++ }; $tall = $now } }
Check ((BarRan $report $steps) -and $grown['capture'] -eq 3 -and $grown['timer'] -eq 1) "the window's shape grows by the tooltip of the note, tag and timer buttons and the pen, each once, and shrinks back ($($grown['capture']) and $($grown['timer']); heights $(@($noted | ForEach-Object { $_.Shape[3] }) -join ','); $(BarShow $report))"
