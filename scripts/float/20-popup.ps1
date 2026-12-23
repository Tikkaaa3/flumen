# The bar (the "popup" window): Esc throwing the text away, a scratch
# note saved by Enter, which shows the confirmation and closes, by a
# click away, and by the icon, a new line, an empty bar, the hotkey with
# the icon hidden, a kill right after Enter, quitting with the bar open, the timer in the bar against
# the Focus page, Open Flumen from a hidden main window, the bar's place and
# size on a monitor at another scale, a click beside the field, Ctrl+2 in
# the bar and the icon, four lines in the field, the tray's Quick capture,
# and the bar closed with text by the tray's Open, a second launch, and the
# companion switch.
#
# Under --no-activate no window takes the foreground, so these runs show
# what the popup asked of the foreground (`float-foreground action=`), never
# that Windows gave it back. That needs real input.

# Each call makes new steps: Save-Replay writes each step's time into it.
function WaitIcon { @{ wait = 'float-icon'; window = 'icon' } }
function OpenPopup { @{ click = 'float-icon'; window = 'icon' }; @{ wait = 'float-field'; window = 'popup' } }
function PopupKey([string]$key) { @{ key = $key; window = 'popup' } }
function PopupText([string]$text) { @{ text = $text; window = 'popup' } }
function PopupClick([string]$probe) { @{ click = $probe; window = 'popup' } }
function PopupWait([string]$probe) { @{ wait = $probe; window = 'popup' } }
function GonePopup { @{ gone = 'popup' } }
function QuitStep { @{ quit = $true } }
$primaryMon = [FlumenWin]::Monitors() | Where-Object Primary
function PopupScale([int]$logical, [int]$dpi) { [int][math]::Round($logical * $dpi / 96.0, [MidpointRounding]::AwayFromZero) }
# Where the bar's window opens on a monitor: 720 by 432 logical, centred,
# 40 below the top of the work area.
function Bar-Rect($mon) {
    $w = PopupScale 720 $mon.Dpi; $h = PopupScale 432 $mon.Dpi
    @(($mon.Work[0] + [int][math]::Floor(($mon.Work[2] - $w) / 2)), ($mon.Work[1] + (PopupScale 40 $mon.Dpi)), $w, $h)
}

function Unquote([string]$s) { $s -replace '\\n', "`n" -replace '\\"', '"' -replace '\\\\', '\' }
# Each note page with text as the dump prints it, oldest first, its lines
# joined by " / ": what the popup saved, each as a scratch note. A note
# with no text, as the one a start with no tabs opens, isn't one.
function Read-Notes([string[]]$dump) {
    $q = '"((?:[^"\\]|\\.)*)"'
    $notes = [Collections.Generic.List[object]]::new(); $current = $null
    foreach ($line in $dump) {
        if ($line -match "^space $q$" -and $Matches[1] -cne 'Inbox') {
            $current = [pscustomobject]@{ Title = Unquote $Matches[1]; Lines = [Collections.Generic.List[string]]::new() }
            $notes.Add($current)
        } elseif ($null -ne $current -and $line -match "^\w+ \[[^\]]*\] $q$") {
            $current.Lines.Add((Unquote $Matches[1]))
        } else {
            $current = $null
        }
    }
    , @($notes | Where-Object { @($_.Lines | Where-Object { $_ }).Count -gt 0 })
}
function Read-Captures([string[]]$dump) {
    $notes = Read-Notes $dump
    , @($notes | ForEach-Object { @($_.Lines | Where-Object { $_ }) -join ' / ' })
}
# What the popup did with its text, and with the foreground, in order.
function Get-Kept($report) { @($report.Lines | ForEach-Object { if ($_ -match '^float-capture outcome=(\S+) text="((?:[^"\\]|\\.)*)" unix-ms=\d+$') { "$($Matches[1]) $(Unquote $Matches[2])" } }) }
function Get-Returns($report) { @($report.Lines | ForEach-Object { if ($_ -match '^float-foreground action=(\S+) ok=(\S+) unix-ms=\d+$') { "$($Matches[1]) ok=$($Matches[2])" } }) }
function Last-Popup($report) { ($report.States | Select-Object -Last 1).Popup }
function Invoke-Popup([string]$dir, [string]$name, [object[]]$steps, [string[]]$Extra = @()) {
    Complete-Float (Start-Float $dir $name $steps $Extra)
}
function Ran($report, [int]$count) { $report.Exited -and $report.ExitCode -eq 0 -and $report.Steps.Count -eq $count -and -not $report.Stderr }
function Show-Run($report) { "exit $($report.ExitCode), $($report.Steps.Count) steps$(if ($report.Stderr) { ": $($report.Stderr)" })" }

# A click on the icon, typing, and Esc: the text is thrown away.
$capture = New-Data 'popup-capture'
$steps = @(@{ wait = 'note-name' }, @{ pause = 300 }) + (OpenPopup) + @(@{ pause = 300 }, (PopupText 'buy milk'), (PopupKey 'escape'), (GonePopup), @{ pause = 400 }, (QuitStep))
$run = Start-Float $capture 'escape' $steps
$opened = Wait-Step $run 3
$tools = Get-ToolWindows $run
$report = Complete-Float $run
$captures = Read-Captures (Get-Dump $capture)
$icon = $tools | Where-Object { $_.Rect[2] -eq $_.Rect[3] } | Select-Object -First 1
$popup = $tools | Where-Object { $_.Rect[2] -ne $_.Rect[3] } | Select-Object -First 1
$bars = Get-Bars $report
$first = $bars | Where-Object View -eq 'capture' | Select-Object -Last 1
Check (Ran $report 7) "click the icon, type, Esc runs to the end ($(Show-Run $report))"
Check ($captures.Count -eq 0) "Esc saves nothing ($($captures -join ' | '))"
Check ((Get-Kept $report) -join '|' -ceq 'discarded buy milk') "the report says discarded ($((Get-Kept $report) -join '|'))"
Check ((Last-Popup $report) -eq 'closed' -and $report.Events -contains 'dismiss-escape' -and @($report.States.Popup) -notcontains 'confirm') "after Esc the bar closes at once, with no confirmation (popup $(@($report.States.Popup) -join ' -> '))"
Check ((Get-Returns $report) -join '|' -eq 'none ok=-') "under --no-activate no foreground was recorded, so none is given back ($((Get-Returns $report) -join '|'))"
if ($opened -and $icon -and $popup) {
    $want = Bar-Rect $primaryMon
    Check ((Inside $popup.Rect $primaryMon.Work) -and ($popup.Rect -join ',') -eq ($want -join ',')) "the bar's window opens at the top centre of the icon's monitor, $($want -join ',') ($($popup.Rect -join ','))"
    Check (($popup.ExStyle -band $WS_EX_TOPMOST) -and ($popup.ExStyle -band $WS_EX_TOOLWINDOW) -and -not ($popup.ExStyle -band $WS_EX_NOACTIVATE) -and ($popup.Style -band $WS_POPUP)) ('the bar is a topmost popup tool window that can take the keyboard (style 0x{0:x} ex 0x{1:x})' -f $popup.Style, $popup.ExStyle)
    $bw = PopupScale 560 $primaryMon.Dpi; $bh = PopupScale 48 $primaryMon.Dpi
    # The first bars have the hint line under them, which is centred on the
    # bar and may be a little wider. A bar without it is measured below.
    Check ($first -and $first.W -eq 560 -and $first.H -eq 48 -and $first.Hints -and $first.Shape[2] -ge $bw -and [math]::Abs(2 * $first.Shape[0] + $first.Shape[2] - $want[2]) -le 2 -and $first.Shape[1] -eq (PopupScale 8 $primaryMon.Dpi)) "the bar is 560 by 48 logical, and the window's shape is at least its $bw px wide, centred, at its top ($(if ($first) { "$($first.W)x$($first.H), shape $($first.Shape -join ',')" }))"
} else {
    Check $false "the bar's window was found beside the icon ($($tools.Count) tool windows)"
}

# Enter saves a scratch note named after the thought, shows the
# confirmation with that line, and closes the bar, so two thoughts with
# Enter after each, the bar opened again between them, are two notes. The
# main window never opens.
$enter = New-Data 'popup-enter'
$report = Invoke-Popup $enter 'enter' (@((WaitIcon)) + (OpenPopup) + @((PopupText 'call Ann'), (PopupKey 'enter'), (PopupWait 'float-saved'), (GonePopup)) + (OpenPopup) + @((PopupText 'book the vet'), (PopupKey 'enter'), (GonePopup), @{ pause = 300 }, (QuitStep)))
$notes = Read-Notes (Get-Dump $enter)
$titles = @($notes | ForEach-Object Title) -join ' | '
Check ((Ran $report 13) -and ($titles -ceq 'call Ann | book the vet') -and (Get-Kept $report) -join '|' -ceq 'saved call Ann|saved book the vet') "two thoughts with Enter after each are two scratch notes named after them ($titles; $((Get-Kept $report) -join '|'), $(Show-Run $report))"
$confirms = @(Get-Bars $report | Where-Object View -eq 'confirm')
Check (@($report.Events | Where-Object { $_ -eq 'dismiss-saved' }).Count -eq 2 -and $confirms.Count -ge 1 -and @($confirms | Where-Object W -ne 400).Count -eq 0 -and (Get-Returns $report) -join '|' -eq 'none ok=-|none ok=-') "each Enter shrank the bar to the 400 px confirmation and gave the foreground back ($($confirms.Count) confirm states; $((Get-Returns $report) -join '|'); $($report.Events -join ' '))"
$bare = @(Get-Bars $report | Where-Object { $_.View -eq 'capture' -and -not $_.Hints })
$bw = PopupScale 560 $primaryMon.Dpi; $bh = PopupScale 48 $primaryMon.Dpi
Check ($bare.Count -ge 1 -and @($bare | Where-Object { $_.Shape[2] -ne $bw -or $_.Shape[3] -ne $bh }).Count -eq 0) "once a save took the hint line away, the window's shape is the bar alone, $bw by $bh px ($(@($bare | ForEach-Object { $_.Shape -join ',' } | Select-Object -Unique) -join '; '))"
$shown = @($report.States | Where-Object Popup -eq 'confirm')
$closedAt = @($report.Lines | ForEach-Object { if ($_ -match '^float-event kind=dismiss-done unix-ms=(\d+)$') { [long]$Matches[1] } })
$savedAt = @($report.Lines | ForEach-Object { if ($_ -match '^float-event kind=dismiss-saved unix-ms=(\d+)$') { [long]$Matches[1] } })
$lasted = if ($closedAt.Count -ge 1 -and $savedAt.Count -ge 1) { $closedAt[0] - $savedAt[0] } else { -1 }
Check ($shown.Count -ge 1 -and $lasted -ge 1000 -and $lasted -lt 2000) "the confirmation shows for under two seconds ($lasted ms)"

# Shift+Enter is a new line in the same capture, and the bar grows by it.
$report = Invoke-Popup $enter 'shift-enter' (@((WaitIcon)) + (OpenPopup) + @((PopupText 'line one'), (PopupKey 'shift-enter'), (PopupText 'line two'), @{ pause = 200 }, (PopupKey 'enter'), (PopupKey 'escape'), (GonePopup), @{ pause = 300 }, (QuitStep)))
$captures = Read-Captures (Get-Dump $enter)
$tall = @(Get-Bars $report | Where-Object { $_.View -eq 'capture' -and $_.H -eq 72 })
Check ((Ran $report 10) -and $captures.Count -eq 3 -and $captures[2] -ceq 'line one / line two' -and (Get-Kept $report) -join '|' -ceq "saved line one`nline two") "Shift+Enter gives one note of two lines ($($captures -join ' | '))"
Check ($tall.Count -ge 1) "the bar grew downward to 72 px for the second line ($(@(Get-Bars $report | ForEach-Object { $_.H }) -join ','))"

# An empty popup changes nothing.
$before = (Get-Dump $enter) -join "`n"
$report = Invoke-Popup $enter 'empty' (@((WaitIcon)) + (OpenPopup) + @(@{ pause = 200 }, (PopupKey 'escape'), (GonePopup), @{ pause = 300 }, (QuitStep)))
$after = (Get-Dump $enter) -join "`n"
Check ((Ran $report 6) -and $before -ceq $after -and (Get-Kept $report) -join '|' -ceq 'blank ' -and (Last-Popup $report) -eq 'closed') "an empty popup closes and changes nothing in the dump ($((Get-Kept $report) -join '|'))"

# A click away saves, and the foreground stays where the user went.
$away = New-Data 'popup-away'
$report = Invoke-Popup $away 'away' (@((WaitIcon)) + (OpenPopup) + @((PopupText 'away text'), @{ os = 'click-away' }, (GonePopup), @{ pause = 300 }, (QuitStep)))
$captures = Read-Captures (Get-Dump $away)
Check ((Ran $report 7) -and $captures.Count -eq 1 -and $captures[0] -ceq 'away text' -and (Get-Kept $report) -join '|' -ceq 'saved away text' -and @($report.States.Popup) -contains 'confirm') "a click away saves the text and shows the confirmation ($($captures -join ' | '), $(Show-Run $report))"
Check ((Get-Returns $report) -join '|' -eq 'left ok=-' -and $report.Events -contains 'dismiss-away') "and does not give the foreground back ($((Get-Returns $report) -join '|'))"

# A click on the icon closes an open bar and keeps its text. The hotkey
# with the bar on its timer goes back to the capture view with the caret in
# it, and Esc there throws the second text away.
$toggle = New-Data 'popup-toggle'
$report = Invoke-Popup $toggle 'toggle' (@((WaitIcon)) + (OpenPopup) + @((PopupText 'first'), @{ click = 'float-icon'; window = 'icon' }, (GonePopup)) + (OpenPopup) + @((PopupClick 'float-time'), (PopupWait 'float-start'), @{ os = 'hotkey' }, (PopupWait 'float-field'), (PopupText 'second'), (PopupKey 'escape'), (GonePopup), @{ pause = 300 }, (QuitStep)))
$captures = Read-Captures (Get-Dump $toggle)
Check ((Ran $report 16) -and ($captures -join ' | ') -ceq 'first') "a click on the icon closes the bar and saves, the hotkey brings back the capture view with the caret in the field, and Esc saves nothing ($($captures -join ' | '), $(Show-Run $report))"
Check (($report.Events -join ' ') -like '*icon-click icon-click dismiss-done icon-click hotkey dismiss-escape*' -and (Get-Returns $report) -join '|' -eq 'none ok=-|none ok=-') "the second click on the icon closed the bar as a toggle, which gives the foreground back like Esc; the controller handled: $($report.Events -join ' ')"

# The icon hidden, the hotkey opens the bar at the top centre of a monitor.
$hotkey = New-Data 'popup-hotkey'
$steps = @((WaitIcon), @{ os = 'tray-click' }, @{ gone = 'icon' }, @{ os = 'hotkey' }, (PopupWait 'float-field'), @{ pause = 300 }, (PopupText 'by hotkey'), (PopupKey 'enter'), (GonePopup), @{ pause = 300 }, (QuitStep))
$run = Start-Float $hotkey 'hotkey' $steps
$opened = Wait-Step $run 4
$tools = Get-ToolWindows $run
$report = Complete-Float $run
$captures = Read-Captures (Get-Dump $hotkey)
Check ((Ran $report 9) -and $captures.Count -eq 1 -and $captures[0] -ceq 'by hotkey') "with the icon hidden, the hotkey opens the bar and Enter saves ($($captures -join ' | '), $(Show-Run $report))"
$popup = $tools | Select-Object -First 1
if ($opened -and $tools.Count -eq 1) {
    $mon = [FlumenWin]::Monitors() | Where-Object Device -eq $popup.Monitor.Device
    $want = Bar-Rect $mon
    Check (($popup.Rect -join ',') -eq ($want -join ',') -and (Inside $popup.Rect $mon.Work)) "with no icon, it opens at the top centre of a monitor's work area, $($want -join ',') ($($popup.Rect -join ',') on $($mon.Device))"
} else {
    Check $false "with the icon hidden the bar is the one shown tool window ($($tools.Count) found)"
}

# A capture across a kill aimed at the Enter step's line, 20 times.
$steps = @((WaitIcon)) + (OpenPopup) + @((PopupText 'caught before the kill'), @{ pause = 300 }, (PopupKey 'enter'), @{ pause = 60000 }, @{ key = 'shift' })
$kills = [Collections.Generic.List[object]]::new()
foreach ($n in 1..20) {
    $dir = New-Data "popup-kill-$n"
    $run = Start-Float $dir 'kill' $steps
    $line = Read-Until $run '^replay step=4 ' 20000
    Stop-Process -Id $run.Process.Id -Force -ErrorAction SilentlyContinue
    $killedAt = [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds()
    $run.Process.WaitForExit(5000) | Out-Null
    $gap = if ($line -match 'unix-ms=(\d+)$') { $killedAt - [long]$Matches[1] } else { 99999 }
    $captures = Read-Captures (Get-Dump $dir)
    $kept = $captures.Count -eq 1 -and $captures[0] -ceq 'caught before the kill'
    "  kill ${n}: $gap ms after Enter, capture $(if ($kept) { 'kept' } else { 'lost' })"
    $kills.Add([pscustomobject]@{ Gap = $gap; Kept = $kept })
}
$inWindow = @($kills | Where-Object { $_.Gap -lt 100 })
$keptInWindow = @($inWindow | Where-Object Kept)
Check ($inWindow.Count -ge 18 -and $keptInWindow.Count -ge 18) "killed within 100 ms of Enter, the popup's capture is in the file at least 18 of 20 times ($($keptInWindow.Count) kept of $($inWindow.Count) kills under 100 ms)"

# Quitting with the popup open keeps its text.
$quitting = New-Data 'popup-quit'
$report = Invoke-Popup $quitting 'quit' (@((WaitIcon)) + (OpenPopup) + @((PopupText 'at quit'), @{ pause = 200 }, (QuitStep)))
$captures = Read-Captures (Get-Dump $quitting)
Check ((Ran $report 5) -and $captures.Count -eq 1 -and $captures[0] -ceq 'at quit') "quitting with the bar open saves its text ($($captures -join ' | '), $(Show-Run $report))"

# The timer in the bar: its buttons drive the one timer the Focus page
# shows, and it shows the same time. The Focus page turns a second about
# 10 ms after the clock does, so a bar drawn in between is rightly one second
# on. Each line says what the clock read for it, so a running time is
# held to that reading and the interval's end, not to the line before it.
function Get-Timer($report) { @($report.Lines | ForEach-Object { if ($_ -match '^timer snapshot=\d+ state=(\w+) mode=\S+ phase=\S+ shown=(\S+) .* ends=(\S+) clock=(\d+) unix-ms=(\d+)$') { [pscustomobject]@{ State = $Matches[1]; Shown = $Matches[2]; Ends = $Matches[3]; Clock = [long]$Matches[4]; At = [long]$Matches[5] } } }) }
function Get-Faces($report) { @($report.Lines | ForEach-Object { if ($_ -match '^float-face snapshot=\d+ where=popup state=(\w+) shown=(\S+) ring=\S+ clock=(\d+) unix-ms=(\d+)$') { [pscustomobject]@{ State = $Matches[1]; Shown = $Matches[2]; Clock = [long]$Matches[3]; At = [long]$Matches[4] } } }) }
# What a running interval that ends at $ends shows when the clock reads
# $clock: the time left, a started second counted whole.
function Time-Left([long]$ends, [long]$clock) { $s = [long][math]::Ceiling(($ends - $clock) / 1000); '{0:00}:{1:00}' -f [math]::Floor($s / 60), ($s % 60) }
# Whether a line was written with the clock just read, not with an old time.
function Is-Fresh($line) { $late = $line.At - $line.Clock; $late -ge 0 -and $late -lt 250 }
$timer = New-Data 'popup-timer'
$steps = @((WaitIcon)) + (OpenPopup) + @(
    (PopupClick 'float-time'), (PopupWait 'float-start'), (PopupClick 'float-start'), (PopupWait 'float-pause'), @{ pause = 2200 },
    (PopupClick 'float-pause'), (PopupWait 'float-resume'), @{ pause = 300 }, (PopupClick 'float-resume'), (PopupWait 'float-pause'), @{ pause = 1200 },
    (PopupClick 'float-stop'), (PopupWait 'float-start'), (PopupClick 'float-start'), (PopupWait 'float-pause'),
    @{ advance = '25m' }, (PopupWait 'float-next'), @{ pause = 300 }, (PopupKey 'escape'), (GonePopup), @{ pause = 300 }, (QuitStep))
$report = Invoke-Popup $timer 'timer' $steps
$timers = Get-Timer $report
$faces = Get-Faces $report
$states = (@($timers.State) | Where-Object { $_ } | ForEach-Object -Begin { $last = $null } -Process { if ($_ -ne $last) { $_ }; $last = $_ }) -join ' '
# `advance` moves the clock at once, and a frame drawn then shows the new
# time before the ticker has caught up, so the comparison stops there.
$advancedAt = @($report.Steps | ForEach-Object { if ($_ -match '^replay step=\d+ advance unix-ms=(\d+)$') { [long]$Matches[1] } })[0]
$compared = @($faces | Where-Object { $_.At -lt $advancedAt })
Check ((Ran $report 20)) "the bar's Start, Pause, Resume, Stop, and Start again run, and a Pomodoro run out shows Start break ($(Show-Run $report))"
Check ($states -like 'idle running paused running idle running waiting*') "they change the main window's timer: $states"
$mismatch = @(foreach ($face in $compared) {
        $seen = $timers | Where-Object { $_.At -le $face.At } | Select-Object -Last 1
        $want = if ($seen.State -eq 'running') { Time-Left $seen.Ends $face.Clock } else { $seen.Shown }
        if (-not $seen -or $want -ne $face.Shown -or $seen.State -ne $face.State -or -not (Is-Fresh $face)) { "$($face.State) $($face.Shown) read at $($face.Clock), drawn at $($face.At), vs $($seen.State) $want" }
    })
Check ($compared.Count -ge 5 -and $mismatch.Count -eq 0) "every time the bar drew before the clock was moved is the Focus page's timer at what the clock read then ($($compared.Count) faces$(if ($mismatch) { ': ' + ($mismatch -join '; ') }))"
$ticks = @($timers | Where-Object { $_.State -eq 'running' -and $_.At -lt $advancedAt })
$wrong = @($ticks | Where-Object { (Time-Left $_.Ends $_.Clock) -ne $_.Shown -or -not (Is-Fresh $_) } | ForEach-Object { "$($_.Shown) read at $($_.Clock), written at $($_.At), not $(Time-Left $_.Ends $_.Clock)" })
Check ($ticks.Count -ge 4 -and $wrong.Count -eq 0) "and so is every running second of the Focus page's ($($ticks.Count) ticks$(if ($wrong) { ': ' + ($wrong -join '; ') }))"
# The last tick may come just before the clock is moved, which draws over it.
$missed = @(foreach ($tick in $ticks | Where-Object { $_.At -lt $advancedAt - 500 }) {
        if (-not ($compared | Where-Object { $_.State -eq 'running' -and $_.Shown -eq $tick.Shown -and [math]::Abs($_.At - $tick.At) -le 500 })) { "$($tick.Shown) at $($tick.At)" }
    })
Check ($missed.Count -eq 0) "each second the Focus page turns to shows in the bar within half a second$(if ($missed) { ' (not ' + ($missed -join '; ') + ')' })"
$timerBars = @(Get-Bars $report | Where-Object View -eq 'timer')
Check ($timerBars.Count -ge 1 -and @($timerBars | Where-Object { $_.W -ne 560 -or $_.H -ne 48 }).Count -eq 0) "the timer swaps in at the bar's own size, 560 by 48 ($(@($timerBars | ForEach-Object { "$($_.W)x$($_.H)" } | Select-Object -Unique) -join ','))"

# With a session running, a click on the icon opens the bar on its timer.
$report = Invoke-Popup (New-Data 'popup-timer-page') 'timer-page' (@((WaitIcon), @{ key = 'ctrl-3' }, @{ wait = 'focus-start' }, @{ click = 'focus-start' }, @{ wait = 'focus-pause' }, @{ click = 'float-icon'; window = 'icon' }, (PopupWait 'float-pause'), @{ pause = 300 }, (PopupClick 'float-pause'), @{ wait = 'focus-resume' }, (QuitStep)))
$faces = Get-Faces $report
Check ((Ran $report 10) -and ($faces | Select-Object -First 1).State -eq 'running' -and (Get-Timer $report | Select-Object -Last 1).State -eq 'paused') "a timer started on the Focus page shows running when a click on the icon opens the bar, on its timer, and the bar's Pause pauses it there ($(Show-Run $report))"

# Open Flumen from the bar with the main window hidden.
$open = New-Data 'popup-open'
$run = Start-Float $open 'open' (@((WaitIcon), @{ close = 'main' }, @{ gone = 'main' }) + (OpenPopup) + @((PopupText 'from the tray'), (PopupClick 'float-open'), (GonePopup), @{ wait = 'rail' }, @{ pause = 300 }, (QuitStep)))
$hidden = Wait-Step $run 2
$mainsHidden = @(Get-MainWindows $run).Count
$shown = Wait-Step $run 8
$mainsShown = @(Get-MainWindows $run).Count
$report = Complete-Float $run
$captures = Read-Captures (Get-Dump $open)
Check ((Ran $report 10) -and $hidden -and $mainsHidden -eq 0 -and $shown -and $mainsShown -eq 1) "with the main window hidden, Open Flumen closes the bar and shows the main window ($mainsHidden then $mainsShown shown, $(Show-Run $report))"
Check (($report.Events -join ' ') -like '*open-main*' -and ($captures -join ' | ') -ceq 'from the tray' -and ($report.States | Select-Object -Last 1).Text -like 'main=shown icon=shown popup=closed*') "the bar's text was saved on the way ($($captures -join ' | '); $($report.Events -join ' '))"

# The bar by keys alone: Ctrl+Tab from the field swaps to the timer with the keys
# on its Start, Enter starts it, and Esc still closes once Start gives way
# to Pause. With the timer running a click on the icon would open the
# timer, so the hotkey opens the capture again, and Shift+Tab from the
# field reaches Open Flumen. GPUI presses a
# focused control when the key comes up, so Enter there is a press and a
# release.
function PopupRelease([string]$key) { @{ release = $key; window = 'popup' } }
$byKeys = New-Data 'popup-keys-only'
$report = Invoke-Popup $byKeys 'keys-only' (@((WaitIcon)) + (OpenPopup) + @(
        (PopupText 'by keys'), (PopupKey 'ctrl-tab'), (PopupWait 'float-start'), (PopupKey 'enter'), (PopupRelease 'enter'),
        (PopupWait 'float-pause'), @{ pause = 300 }, (PopupKey 'escape'), (GonePopup), @{ pause = 300 }, @{ os = 'hotkey' }, (PopupWait 'float-field'),
        (PopupKey 'shift-tab'), (PopupKey 'enter'), (PopupRelease 'enter'), (GonePopup), @{ pause = 300 }, (QuitStep)))
$captures = Read-Captures (Get-Dump $byKeys)
Check ((Ran $report 18) -and (Get-Faces $report).State -contains 'running' -and (Get-Faces $report | Select-Object -Last 1).State -eq 'running') "Ctrl+Tab swaps to the bar's timer and Enter starts it, and Esc closes it after Start gave way to Pause (faces $((Get-Faces $report).State -join ' '), $(Show-Run $report))"
Check ($captures.Count -eq 0 -and ($report.Events -join ' ') -like '*dismiss-escape*open-main*') "Esc from the timer threw the text away, and Shift+Tab then Enter pressed Open Flumen ($($captures -join ' | '); $($report.Events -join ' '))"

# On a monitor at another scale the bar opens at the top centre of the
# icon's monitor, at that scale.
$displays = @([FlumenWin]::Monitors())
$other = $displays | Where-Object { -not $_.Primary -and $_.Dpi -ne $primaryMon.Dpi } | Select-Object -First 1
$what = 'the bar on a monitor at another scale opens at the top centre of its work area, 720 by 432 logical'
if ($displays.Count -lt 2) {
    Skip-Check $what 'one monitor'
} elseif (-not $other) {
    Skip-Check $what 'every monitor has the primary''s scale'
} else {
    $iconSide = PopupScale 40 $primaryMon.Dpi
    $start = @(($primaryMon.Work[0] + $primaryMon.Work[2] - (PopupScale 12 $primaryMon.Dpi) - $iconSide), ($primaryMon.Work[1] + [int][math]::Floor(($primaryMon.Work[3] - $iconSide) / 2)))
    $target = @(($other.Work[0] + $other.Work[2] - 300), ($other.Work[1] + 200))
    $by = @(($target[0] - $start[0]), ($target[1] - $start[1]))
    $run = Start-Float (New-Data 'popup-scale') 'scale' (@((WaitIcon), @{ os = 'drag-icon'; by = $by }, @{ pause = 1000 }) + (OpenPopup) + @(@{ pause = 600 }, (PopupKey 'escape'), (GonePopup), (QuitStep)))
    $opened = Wait-Step $run 3
    Start-Sleep -Milliseconds 300
    $tools = Get-ToolWindows $run
    $report = Complete-Float $run
    $icon = $tools | Where-Object { $_.Rect[2] -eq $_.Rect[3] } | Select-Object -First 1
    $popup = $tools | Where-Object { $_.Rect[2] -ne $_.Rect[3] } | Select-Object -First 1
    $want = Bar-Rect $other
    $got = if ($popup) { "$($popup.Rect -join ',') at dpi $($popup.Dpi) on $($popup.Monitor.Device), icon $($icon.Rect -join ',')" } else { "$($tools.Count) tool windows" }
    Check ((Ran $report 7) -and $opened -and $popup -and $popup.Monitor.Device -eq $other.Device -and (Inside $popup.Rect $other.Work) -and ($popup.Rect -join ',') -eq ($want -join ',')) "$what`: $($want -join ',') ($got, $(Show-Run $report))"
}

# A click beside the field leaves the caret in it, and so does going to the
# timer and back.
$beside = New-Data 'popup-beside'
$report = Invoke-Popup $beside 'beside' (@((WaitIcon)) + (OpenPopup) + @(
        (PopupClick 'float-hint'), (PopupText 'one'), (PopupClick 'float-time'), (PopupWait 'float-start'),
        (PopupClick 'float-back'), (PopupWait 'float-field'), (PopupClick 'float-hint'), (PopupText ' two'), (PopupKey 'enter'), (PopupKey 'escape'), (GonePopup), @{ pause = 300 }, (QuitStep)))
$captures = Read-Captures (Get-Dump $beside)
Check ((Ran $report 15) -and ($captures -join ' | ') -ceq 'one two') "a click on the bar's hint, and the time then Back to capture, leave the caret in the field, so typing and Enter save a scratch note ($($captures -join ' | '), $(Show-Run $report))"

# Four lines typed: the bar grows to four rows, and the hint below it moves
# down with it and still takes a click.
$long = New-Data 'popup-long'
$report = Invoke-Popup $long 'long' (@((WaitIcon)) + (OpenPopup) + @(
        (PopupText 'one'), (PopupKey 'shift-enter'), (PopupText 'two'), (PopupKey 'shift-enter'), (PopupText 'three'), (PopupKey 'shift-enter'), (PopupText 'four'),
        @{ pause = 300 }, (PopupClick 'float-hint'), (PopupKey 'enter'), (PopupKey 'escape'), (GonePopup), @{ pause = 300 }, (QuitStep)))
$captures = Read-Captures (Get-Dump $long)
Check ((Ran $report 15) -and ($captures -join ' | ') -ceq 'one / two / three / four') "with four lines typed the hint below the field still shows under the bar, and Enter saves them ($($captures -join ' | '), $(Show-Run $report))"
$heights = @(Get-Bars $report | Where-Object View -eq 'capture' | ForEach-Object H | Select-Object -Unique)
Check (($heights -join ',') -eq '48,72,96,120') "the bar grew one 24 px line at a time, to four lines ($($heights -join ','))"

# Six lines: the bar stops at five and then scrolls.
$six = New-Data 'popup-six'
$sixSteps = @((WaitIcon)) + (OpenPopup) + @(1..6 | ForEach-Object { (PopupText "line $_"); if ($_ -lt 6) { (PopupKey 'shift-enter') } }) + @(@{ pause = 300 }, (PopupKey 'enter'), (GonePopup), @{ pause = 300 }, (QuitStep))
$report = Invoke-Popup $six 'six' $sixSteps
$captures = Read-Captures (Get-Dump $six)
$tallest = (Get-Bars $report | Where-Object View -eq 'capture' | Measure-Object H -Maximum).Maximum
Check ($tallest -eq 144 -and ($captures -join ' | ') -ceq 'line 1 / line 2 / line 3 / line 4 / line 5 / line 6') "six lines grow the bar to five, 144 px, and all six are saved ($tallest px; $($captures -join ' | '))"

# Ctrl+2 in the popup and in the icon leaves the main window's page alone.
$keys = New-Data 'popup-keys'
$report = Invoke-Popup $keys 'keys' (@((WaitIcon), @{ key = 'ctrl-3' }, @{ wait = 'focus-gear' }) + (OpenPopup) + @(
        (PopupKey 'ctrl-2'), @{ key = 'ctrl-2'; window = 'icon' }, @{ pause = 300 }, @{ hover = 'focus-gear' },
        (PopupText 'kept'), (PopupKey 'enter'), (PopupKey 'escape'), (GonePopup), @{ pause = 300 }, (QuitStep)))
$captures = Read-Captures (Get-Dump $keys)
Check ((Ran $report 13) -and ($captures -join ' | ') -ceq 'kept') "Ctrl+2 typed in the bar and in the icon leaves the main window on the Focus page and types nothing ($($captures -join ' | '), $(Show-Run $report))"

# The tray's Quick capture opens the bar.
$trayCapture = New-Data 'popup-tray-capture'
$report = Invoke-Popup $trayCapture 'tray-capture' @((WaitIcon), @{ os = 'tray-menu'; item = 'capture' }, (PopupWait 'float-field'), (PopupText 'from the menu'), (PopupKey 'enter'), (GonePopup), @{ pause = 300 }, (QuitStep))
$captures = Read-Captures (Get-Dump $trayCapture)
Check ((Ran $report 7) -and ($captures -join ' | ') -ceq 'from the menu' -and $report.Events -contains 'tray-menu-capture') "the tray's Quick capture opens the bar, and Enter saves ($($captures -join ' | '); $($report.Events -join ' '))"

# A bar holding text closed from outside keeps it, once: by the tray's
# Open, by a real second launch, and by the companion switch.
$byOpen = New-Data 'popup-by-open'
$report = Invoke-Popup $byOpen 'by-open' (@((WaitIcon)) + (OpenPopup) + @((PopupText 'by tray open'), @{ os = 'tray-menu'; item = 'open' }, (GonePopup), @{ pause = 300 }, (QuitStep)))
$captures = Read-Captures (Get-Dump $byOpen)
Check ((Ran $report 7) -and ($captures -join ' | ') -ceq 'by tray open' -and (Get-Kept $report) -join '|' -ceq 'saved by tray open' -and $report.Events -contains 'tray-menu-open') "the tray's Open closes the bar and saves its text once ($($captures -join ' | '); $((Get-Kept $report) -join '|'); $(Show-Run $report))"

$bySecond = New-Data 'popup-by-second'
$run = Start-Float $bySecond 'by-second' (@((WaitIcon)) + (OpenPopup) + @((PopupText 'by second launch'), @{ pause = 1500 }, (GonePopup), @{ pause = 300 }, (QuitStep)))
$typed = Wait-Step $run 3
$psi = [Diagnostics.ProcessStartInfo]::new($exePath)
foreach ($a in @('--data-dir', $bySecond, '--no-activate', '--no-companion')) { $psi.ArgumentList.Add($a) }
$psi.RedirectStandardOutput = $true
$psi.UseShellExecute = $false
$second = [Diagnostics.Process]::Start($psi)
$secondOut = $second.StandardOutput.ReadToEndAsync()
if (-not $second.WaitForExit(2000)) { Stop-Process -Id $second.Id -Force; $second.WaitForExit() }
$report = Complete-Float $run
$captures = Read-Captures (Get-Dump $bySecond)
Check ($typed -and $secondOut.Result.Trim() -eq 'flumen: second-launch woke=true' -and (Ran $report 6) -and ($captures -join ' | ') -ceq 'by second launch' -and (Get-Kept $report) -join '|' -ceq 'saved by second launch' -and $report.Events -contains 'second-launch') "a second launch closes the bar and saves its text once ($($secondOut.Result.Trim()); $($captures -join ' | '); $((Get-Kept $report) -join '|'); $(Show-Run $report))"

$bySwitch = New-Data 'popup-by-switch'
$report = Invoke-Popup $bySwitch 'by-switch' (@((WaitIcon)) + (OpenPopup) + @((PopupText 'by the switch'), @{ click = 'rail-gear' }, @{ wait = 'settings-companion' }, @{ click = 'settings-companion' }, (GonePopup), @{ gone = 'icon' }, @{ pause = 300 }, (QuitStep)))
$captures = Read-Captures (Get-Dump $bySwitch)
Check ((Ran $report 10) -and ($captures -join ' | ') -ceq 'by the switch' -and (Get-Kept $report) -join '|' -ceq 'saved by the switch' -and (Last-Popup $report) -eq 'closed' -and ($report.States | Select-Object -Last 1).Icon -eq 'off') "the companion switch turned off closes the bar and saves its text once ($($captures -join ' | '); $((Get-Kept $report) -join '|'); $(Show-Run $report))"
