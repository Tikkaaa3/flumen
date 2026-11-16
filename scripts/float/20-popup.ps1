# The popup: a capture saved by Esc, Enter, a click away, and the icon,
# a new line, an empty popup, the hotkey with the icon hidden, Home's draft
# left alone, a kill right after Esc, an Inbox not in memory, a damaged
# Inbox, quitting with the popup open, the compact timer against the Focus
# page, Open Focus from a hidden main window, the popup's size on a
# monitor at another scale, a click beside the field, Ctrl+2 in the
# popup and the icon, four lines in the field, the tray's Quick capture, and
# the popup closed with text by the tray's Open, a second launch, and the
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
$primaryMon = [FocusWin]::Monitors() | Where-Object Primary
function PopupScale([int]$logical, [int]$dpi) { [int][math]::Round($logical * $dpi / 96.0, [MidpointRounding]::AwayFromZero) }

function Unquote([string]$s) { $s -replace '\\n', "`n" -replace '\\"', '"' -replace '\\\\', '\' }
# Each capture in the Inbox as the dump prints it, its lines joined by
# " / " when they share a time.
function Read-Captures([string[]]$dump) {
    $q = '"((?:[^"\\]|\\.)*)"'
    $captures = [Collections.Generic.List[string]]::new(); $lastAt = $null; $inside = $false
    foreach ($line in $dump) {
        if ($line -match '^space "Inbox" inbox captures=\d+$') { $inside = $true; continue }
        if (-not $inside) { continue }
        if ($line -match "^\w+ \[[^\]]*\] $q captured (\d+)$") {
            $text = Unquote $Matches[1]
            if ($Matches[2] -eq $lastAt) { $captures[$captures.Count - 1] += " / $text" } else { $captures.Add($text) }
            $lastAt = $Matches[2]
        } elseif ($line -notmatch "^\w+ \[[^\]]*\] $q$") { $inside = $false }
    }
    , $captures.ToArray()
}
# What the popup did with its text, and with the foreground, in order.
function Get-Kept($report) { @($report.Lines | ForEach-Object { if ($_ -match '^float-capture outcome=(\S+) text="((?:[^"\\]|\\.)*)" unix-ms=\d+$') { "$($Matches[1]) $(Unquote $Matches[2])" } }) }
function Get-Returns($report) { @($report.Lines | ForEach-Object { if ($_ -match '^float-foreground action=(\S+) ok=(\S+) unix-ms=\d+$') { "$($Matches[1]) ok=$($Matches[2])" } }) }
function Get-Drafts($report) { @($report.Lines | ForEach-Object { if ($_ -match '^home snapshot=\d+ focused=\w+ draft=(\d+) ') { [int]$Matches[1] } }) }
function Last-Popup($report) { ($report.States | Select-Object -Last 1).Popup }
function Invoke-Popup([string]$dir, [string]$name, [object[]]$steps, [string[]]$Extra = @()) {
    Complete-Float (Start-Float $dir $name $steps $Extra)
}
function Ran($report, [int]$count) { $report.Exited -and $report.ExitCode -eq 0 -and $report.Steps.Count -eq $count -and -not $report.Stderr }
function Show-Run($report) { "exit $($report.ExitCode), $($report.Steps.Count) steps$(if ($report.Stderr) { ": $($report.Stderr)" })" }

# A click on the icon, typing, and Esc: in the Inbox, and Home's own draft
# left as it was.
$capture = New-Data 'popup-capture'
$steps = @(@{ wait = 'home-capture' }, @{ text = 'half typed' }, @{ pause = 300 }) + (OpenPopup) + @(@{ pause = 300 }, (PopupText 'buy milk'), (PopupKey 'escape'), (GonePopup), @{ pause = 400 }, (QuitStep))
$run = Start-Float $capture 'escape' $steps
$opened = Wait-Step $run 4
$tools = Get-ToolWindows $run
$report = Complete-Float $run
$captures = Read-Captures (Get-Dump $capture)
$icon = $tools | Where-Object { $_.Rect[2] -eq $_.Rect[3] } | Select-Object -First 1
$popup = $tools | Where-Object { $_.Rect[2] -ne $_.Rect[3] } | Select-Object -First 1
Check (Ran $report 8) "click the icon, type, Esc runs to the end ($(Show-Run $report))"
Check ($captures.Count -eq 1 -and $captures[0] -ceq 'buy milk') "Esc saves the popup's text to the Inbox ($($captures -join ' | '))"
Check ((Get-Kept $report) -join '|' -ceq 'saved buy milk') "the report says saved ($((Get-Kept $report) -join '|'))"
Check ((Last-Popup $report) -eq 'closed' -and $report.Events -contains 'dismiss-escape') "the popup is closed after Esc (popup=$(Last-Popup $report))"
Check ((Get-Drafts $report | Select-Object -Last 1) -eq 10) "Home's draft is still the 10 characters typed there ($((Get-Drafts $report) -join ','))"
Check ((Get-Returns $report) -join '|' -eq 'none ok=-') "under --no-activate no foreground was recorded, so none is given back ($((Get-Returns $report) -join '|'))"
if ($opened -and $icon -and $popup) {
    Check ((Inside $popup.Rect $primaryMon.Work) -and $popup.Rect[0] + $popup.Rect[2] -le $icon.Rect[0] -and $popup.Rect[2] -eq (PopupScale 320 $primaryMon.Dpi) -and $popup.Rect[3] -eq (PopupScale 176 $primaryMon.Dpi)) "the popup opens left of the icon at the right edge, inside the work area, 320 by 176 logical ($($popup.Rect -join ',') beside $($icon.Rect -join ','))"
    Check (($popup.ExStyle -band $WS_EX_TOPMOST) -and ($popup.ExStyle -band $WS_EX_TOOLWINDOW) -and -not ($popup.ExStyle -band $WS_EX_NOACTIVATE) -and ($popup.Style -band $WS_POPUP)) ('the popup is a topmost popup tool window that can take the keyboard (style 0x{0:x} ex 0x{1:x})' -f $popup.Style, $popup.ExStyle)
} else {
    Check $false "the popup window was found beside the icon ($($tools.Count) tool windows)"
}

# Enter saves and closes.
$enter = New-Data 'popup-enter'
$report = Invoke-Popup $enter 'enter' (@((WaitIcon)) + (OpenPopup) + @((PopupText 'call Ann'), (PopupKey 'enter'), (GonePopup), @{ pause = 300 }, (QuitStep)))
$captures = Read-Captures (Get-Dump $enter)
Check ((Ran $report 7) -and $captures.Count -eq 1 -and $captures[0] -ceq 'call Ann' -and (Last-Popup $report) -eq 'closed') "Enter saves and closes ($($captures -join ' | '), popup=$(Last-Popup $report), $(Show-Run $report))"

# Shift+Enter is a new line in the same capture.
$report = Invoke-Popup $enter 'shift-enter' (@((WaitIcon)) + (OpenPopup) + @((PopupText 'line one'), (PopupKey 'shift-enter'), (PopupText 'line two'), (PopupKey 'enter'), (GonePopup), @{ pause = 300 }, (QuitStep)))
$captures = Read-Captures (Get-Dump $enter)
Check ((Ran $report 9) -and $captures.Count -eq 2 -and $captures[1] -ceq 'line one / line two' -and (Get-Kept $report) -join '|' -ceq "saved line one`nline two") "Shift+Enter gives one capture of two lines ($($captures -join ' | '))"

# An empty popup changes nothing.
$before = (Get-Dump $enter) -join "`n"
$report = Invoke-Popup $enter 'empty' (@((WaitIcon)) + (OpenPopup) + @(@{ pause = 200 }, (PopupKey 'escape'), (GonePopup), @{ pause = 300 }, (QuitStep)))
$after = (Get-Dump $enter) -join "`n"
Check ((Ran $report 6) -and $before -ceq $after -and (Get-Kept $report) -join '|' -ceq 'blank ' -and (Last-Popup $report) -eq 'closed') "an empty popup closes and changes nothing in the dump ($((Get-Kept $report) -join '|'))"

# A click away saves, and the foreground stays where the user went.
$away = New-Data 'popup-away'
$report = Invoke-Popup $away 'away' (@((WaitIcon)) + (OpenPopup) + @((PopupText 'away text'), @{ os = 'click-away' }, (GonePopup), @{ pause = 300 }, (QuitStep)))
$captures = Read-Captures (Get-Dump $away)
Check ((Ran $report 7) -and $captures.Count -eq 1 -and $captures[0] -ceq 'away text' -and (Get-Kept $report) -join '|' -ceq 'saved away text') "a click away saves the text ($($captures -join ' | '), $(Show-Run $report))"
Check ((Get-Returns $report) -join '|' -eq 'left ok=-' -and $report.Events -contains 'dismiss-away') "and does not give the foreground back ($((Get-Returns $report) -join '|'))"

# A click on the icon closes an open popup and keeps its text. The hotkey
# with the popup open goes back to the capture view with the caret in it.
$toggle = New-Data 'popup-toggle'
$report = Invoke-Popup $toggle 'toggle' (@((WaitIcon)) + (OpenPopup) + @((PopupText 'first'), @{ click = 'float-icon'; window = 'icon' }, (GonePopup)) + (OpenPopup) + @((PopupClick 'float-tab-timer'), (PopupWait 'float-start'), @{ os = 'hotkey' }, (PopupWait 'float-field'), (PopupText 'second'), (PopupKey 'escape'), (GonePopup), @{ pause = 300 }, (QuitStep)))
$captures = Read-Captures (Get-Dump $toggle)
Check ((Ran $report 16) -and ($captures -join ' | ') -ceq 'first | second') "a click on the icon closes the popup and saves, and the hotkey brings back the capture view with the caret in the field ($($captures -join ' | '), $(Show-Run $report))"
Check (($report.Events -join ' ') -like '*icon-click icon-click icon-click hotkey dismiss-escape*' -and (Get-Returns $report) -join '|' -eq 'none ok=-|none ok=-') "the second click on the icon closed the popup as a toggle, which gives the foreground back like Esc; the controller handled: $($report.Events -join ' ')"

# The icon hidden, the hotkey opens the popup in the middle of the monitor.
$hotkey = New-Data 'popup-hotkey'
$steps = @((WaitIcon), @{ os = 'tray-click' }, @{ gone = 'icon' }, @{ os = 'hotkey' }, (PopupWait 'float-field'), @{ pause = 300 }, (PopupText 'by hotkey'), (PopupKey 'escape'), (GonePopup), @{ pause = 300 }, (QuitStep))
$run = Start-Float $hotkey 'hotkey' $steps
$opened = Wait-Step $run 4
$tools = Get-ToolWindows $run
$report = Complete-Float $run
$captures = Read-Captures (Get-Dump $hotkey)
Check ((Ran $report 9) -and $captures.Count -eq 1 -and $captures[0] -ceq 'by hotkey') "with the icon hidden, the hotkey opens the popup and Esc saves ($($captures -join ' | '), $(Show-Run $report))"
$popup = $tools | Select-Object -First 1
if ($opened -and $tools.Count -eq 1) {
    $mon = $popup.Monitor
    $work = $mon.Work
    $centred = [math]::Abs(($popup.Rect[0] + $popup.Rect[2] / 2) - ($work[0] + $work[2] / 2)) -le 1 -and [math]::Abs(($popup.Rect[1] + $popup.Rect[3] / 2) - ($work[1] + $work[3] / 2)) -le 1
    Check ($centred -and (Inside $popup.Rect $work)) "with no icon to stand beside, it opens in the middle of a monitor's work area ($($popup.Rect -join ',') in $($work -join ',') on $($mon.Device))"
} else {
    Check $false "with the icon hidden the popup is the one shown tool window ($($tools.Count) found)"
}

# A capture across a kill aimed at the Esc step's line, 20 times.
$steps = @((WaitIcon)) + (OpenPopup) + @((PopupText 'caught before the kill'), @{ pause = 300 }, (PopupKey 'escape'), @{ pause = 60000 }, @{ key = 'shift' })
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
    "  kill ${n}: $gap ms after Esc, capture $(if ($kept) { 'kept' } else { 'lost' })"
    $kills.Add([pscustomobject]@{ Gap = $gap; Kept = $kept })
}
$inWindow = @($kills | Where-Object { $_.Gap -lt 100 })
$keptInWindow = @($inWindow | Where-Object Kept)
Check ($inWindow.Count -ge 18 -and $keptInWindow.Count -ge 18) "killed within 100 ms of Esc, the popup's capture is in the file at least 18 of 20 times ($($keptInWindow.Count) kept of $($inWindow.Count) kills under 100 ms)"

# An Inbox not in memory is loaded, and the capture still saved.
$report = Invoke-Popup $capture 'forgot' (@((WaitIcon)) + (OpenPopup) + @((PopupText 'after the load'), (PopupKey 'escape'), (GonePopup), @{ pause = 800 }, (QuitStep))) @('--forget-inbox')
$captures = Read-Captures (Get-Dump $capture)
Check ((Ran $report 7) -and ($captures -join ' | ') -ceq 'buy milk | after the load' -and (Get-Kept $report) -join '|' -ceq 'saved after the load') "with --forget-inbox the popup closes at once and its capture is saved after the load ($($captures -join ' | '); $((Get-Kept $report) -join '|'))"

# An Inbox that can't be read: the text goes to the end of Home's draft,
# and Home's box shows it.
$damaged = New-Data 'popup-damaged'
Copy-Item -Recurse -Force (Join-Path $enter '*') $damaged
$did = & "$examples\seed.exe" $damaged --damage-inbox
if ($LASTEXITCODE -ne 0) { throw 'damaging the Inbox failed' }
$report = Invoke-Popup $damaged 'damaged' (@(@{ wait = 'home-capture' }, @{ text = 'home' }, @{ pause = 300 }) + (OpenPopup) + @((PopupText 'keep me'), (PopupKey 'escape'), (GonePopup), @{ pause = 800 }, (QuitStep)))
$drafts = Get-Drafts $report
Check ((Ran $report 8) -and (Get-Kept $report) -join '|' -ceq 'kept-as-draft keep me' -and ($drafts | Select-Object -Last 1) -eq 12) "with a damaged Inbox the text is kept as Home's draft, after what Home held, and Home's box shows it (draft lengths $($drafts -join ','); $((Get-Kept $report) -join '|'))"
$report = Invoke-Popup $damaged 'damaged-again' @(@{ wait = 'home-capture' }, @{ pause = 300 }, (QuitStep))
Check ((Get-Drafts $report | Select-Object -First 1) -eq 12) "the kept text is still in the draft after a restart ($((Get-Drafts $report) -join ','))"

# Quitting with the popup open keeps its text.
$quitting = New-Data 'popup-quit'
$report = Invoke-Popup $quitting 'quit' (@((WaitIcon)) + (OpenPopup) + @((PopupText 'at quit'), @{ pause = 200 }, (QuitStep)))
$captures = Read-Captures (Get-Dump $quitting)
Check ((Ran $report 5) -and $captures.Count -eq 1 -and $captures[0] -ceq 'at quit') "quitting with the popup open saves its text ($($captures -join ' | '), $(Show-Run $report))"

# The compact timer: its buttons drive the one timer the Focus page shows,
# and it shows the same time.
function Get-Timer($report) { @($report.Lines | ForEach-Object { if ($_ -match '^timer snapshot=\d+ state=(\w+) mode=\S+ phase=\S+ shown=(\S+) .* unix-ms=(\d+)$') { [pscustomobject]@{ State = $Matches[1]; Shown = $Matches[2]; At = [long]$Matches[3] } } }) }
function Get-Faces($report) { @($report.Lines | ForEach-Object { if ($_ -match '^float-face snapshot=\d+ where=popup state=(\w+) shown=(\S+) ring=\S+ unix-ms=(\d+)$') { [pscustomobject]@{ State = $Matches[1]; Shown = $Matches[2]; At = [long]$Matches[3] } } }) }
$timer = New-Data 'popup-timer'
$steps = @((WaitIcon)) + (OpenPopup) + @(
    (PopupClick 'float-tab-timer'), (PopupWait 'float-start'), (PopupClick 'float-start'), (PopupWait 'float-pause'), @{ pause = 2200 },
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
Check ((Ran $report 20)) "the popup's Start, Pause, Resume, Stop, and Start again run, and a Pomodoro run out shows Start break ($(Show-Run $report))"
Check ($states -like 'idle running paused running idle running waiting*') "they change the main window's timer: $states"
$mismatch = @(foreach ($face in $compared) {
        $seen = $timers | Where-Object { $_.At -le $face.At } | Select-Object -Last 1
        if (-not $seen -or $seen.Shown -ne $face.Shown -or $seen.State -ne $face.State) { "$($face.State) $($face.Shown) vs $($seen.State) $($seen.Shown)" }
    })
Check ($compared.Count -ge 5 -and $mismatch.Count -eq 0) "every time the popup drew before the clock was moved equals the Focus page's timer line at that moment ($($compared.Count) faces$(if ($mismatch) { ': ' + ($mismatch -join '; ') }))"

$report = Invoke-Popup (New-Data 'popup-timer-page') 'timer-page' (@((WaitIcon), @{ click = 'home-focus' }, @{ wait = 'focus-pause' }) + (OpenPopup) + @((PopupClick 'float-tab-timer'), (PopupWait 'float-pause'), @{ pause = 300 }, (PopupClick 'float-pause'), @{ wait = 'focus-resume' }, (QuitStep)))
$faces = Get-Faces $report
Check ((Ran $report 10) -and ($faces | Select-Object -First 1).State -eq 'running' -and (Get-Timer $report | Select-Object -Last 1).State -eq 'paused') "a timer started on the Focus page shows running in the popup, and the popup's Pause pauses it there ($(Show-Run $report))"

# Open Focus from the popup with the main window hidden.
$open = New-Data 'popup-open'
$run = Start-Float $open 'open' (@((WaitIcon), @{ close = 'main' }, @{ gone = 'main' }) + (OpenPopup) + @((PopupText 'from the tray'), (PopupClick 'float-open'), (GonePopup), @{ wait = 'rail' }, @{ pause = 300 }, (QuitStep)))
$hidden = Wait-Step $run 2
$mainsHidden = @(Get-MainWindows $run).Count
$shown = Wait-Step $run 8
$mainsShown = @(Get-MainWindows $run).Count
$report = Complete-Float $run
$captures = Read-Captures (Get-Dump $open)
Check ((Ran $report 10) -and $hidden -and $mainsHidden -eq 0 -and $shown -and $mainsShown -eq 1) "with the main window hidden, Open Focus closes the popup and shows the main window ($mainsHidden then $mainsShown shown, $(Show-Run $report))"
Check (($report.Events -join ' ') -like '*open-main*' -and ($captures -join ' | ') -ceq 'from the tray' -and ($report.States | Select-Object -Last 1).Text -like 'main=shown icon=shown popup=closed*') "the popup's text was saved on the way ($($captures -join ' | '); $($report.Events -join ' '))"

# The popup by keys alone: Tab from the field reaches the Timer tab, Shift+Tab
# its Start, and Esc still closes once Start gives way to Pause. Shift+Tab
# from the field reaches Open Focus. GPUI presses a focused control when the
# key comes up, so Enter there is a press and a release.
function PopupRelease([string]$key) { @{ release = $key; window = 'popup' } }
$byKeys = New-Data 'popup-keys-only'
$report = Invoke-Popup $byKeys 'keys-only' (@((WaitIcon)) + (OpenPopup) + @(
        (PopupText 'by keys'), (PopupKey 'tab'), (PopupKey 'tab'), (PopupKey 'enter'), (PopupRelease 'enter'), (PopupWait 'float-start'),
        (PopupKey 'shift-tab'), (PopupKey 'enter'), (PopupRelease 'enter'), (PopupWait 'float-pause'), @{ pause = 300 }, (PopupKey 'escape'), (GonePopup), @{ pause = 300 }) + (OpenPopup) + @(
        (PopupKey 'shift-tab'), (PopupKey 'enter'), (PopupRelease 'enter'), (GonePopup), @{ pause = 300 }, (QuitStep)))
$captures = Read-Captures (Get-Dump $byKeys)
Check ((Ran $report 22) -and (Get-Faces $report).State -contains 'running' -and (Get-Faces $report | Select-Object -Last 1).State -eq 'running') "Tab and Enter open the popup's timer and start it, and Esc closes it after Start gave way to Pause (faces $((Get-Faces $report).State -join ' '), $(Show-Run $report))"
Check (($captures -join ' | ') -ceq 'by keys' -and ($report.Events -join ' ') -like '*dismiss-escape*open-main*') "Esc kept the text, and Shift+Tab then Enter pressed Open Focus ($($captures -join ' | '); $($report.Events -join ' '))"

# On a monitor at another scale the popup opens beside the icon there, at
# On a monitor at another scale the popup opens beside the icon there, at
# that scale.
$displays = @([FocusWin]::Monitors())
$other = $displays | Where-Object { -not $_.Primary -and $_.Dpi -ne $primaryMon.Dpi } | Select-Object -First 1
$what = 'the popup beside the icon on a monitor at another scale is inside its work area at 320 by 176 logical'
if ($displays.Count -lt 2) {
    Skip-Check $what 'one monitor'
} elseif (-not $other) {
    Skip-Check $what 'every monitor has the primary''s scale'
} else {
    $iconSide = PopupScale 56 $primaryMon.Dpi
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
    $w = PopupScale 320 $other.Dpi; $h = PopupScale 176 $other.Dpi
    $got = if ($popup) { "$($popup.Rect -join ',') at dpi $($popup.Dpi) on $($popup.Monitor.Device), icon $($icon.Rect -join ',')" } else { "$($tools.Count) tool windows" }
    Check ((Ran $report 7) -and $opened -and $popup -and $popup.Monitor.Device -eq $other.Device -and (Inside $popup.Rect $other.Work) -and $popup.Rect[2] -eq $w -and $popup.Rect[3] -eq $h) "$what`: $w by $h inside $($other.Work -join ',') ($got, $(Show-Run $report))"
}

# A click beside the field leaves the caret in it, and so does going to the
# timer and back.
$beside = New-Data 'popup-beside'
$report = Invoke-Popup $beside 'beside' (@((WaitIcon)) + (OpenPopup) + @(
        (PopupClick 'float-hint'), (PopupText 'one'), (PopupClick 'float-tab-timer'), (PopupWait 'float-start'),
        (PopupClick 'float-tab-capture'), (PopupWait 'float-field'), (PopupClick 'float-hint'), (PopupText ' two'), (PopupKey 'enter'), (GonePopup), @{ pause = 300 }, (QuitStep)))
$captures = Read-Captures (Get-Dump $beside)
Check ((Ran $report 14) -and ($captures -join ' | ') -ceq 'one two') "a click on the popup's hint, and the timer tab then the capture tab, leave the caret in the field, so typing and Enter save ($($captures -join ' | '), $(Show-Run $report))"

# Four lines typed: the field is two rows tall and scrolls, so the hint below
# it stays in the popup and still takes a click.
$long = New-Data 'popup-long'
$report = Invoke-Popup $long 'long' (@((WaitIcon)) + (OpenPopup) + @(
        (PopupText 'one'), (PopupKey 'shift-enter'), (PopupText 'two'), (PopupKey 'shift-enter'), (PopupText 'three'), (PopupKey 'shift-enter'), (PopupText 'four'),
        @{ pause = 300 }, (PopupClick 'float-hint'), (PopupKey 'enter'), (GonePopup), @{ pause = 300 }, (QuitStep)))
$captures = Read-Captures (Get-Dump $long)
Check ((Ran $report 14) -and ($captures -join ' | ') -ceq 'one / two / three / four') "with four lines typed the hint below the field still shows inside the popup, and Enter saves them ($($captures -join ' | '), $(Show-Run $report))"

# Ctrl+2 in the popup and in the icon leaves the main window's page alone.
$keys = New-Data 'popup-keys'
$report = Invoke-Popup $keys 'keys' (@((WaitIcon), @{ key = 'ctrl-3' }, @{ wait = 'focus-gear' }) + (OpenPopup) + @(
        (PopupKey 'ctrl-2'), @{ key = 'ctrl-2'; window = 'icon' }, @{ pause = 300 }, @{ hover = 'focus-gear' },
        (PopupText 'kept'), (PopupKey 'enter'), (GonePopup), @{ pause = 300 }, (QuitStep)))
$captures = Read-Captures (Get-Dump $keys)
Check ((Ran $report 12) -and ($captures -join ' | ') -ceq 'kept') "Ctrl+2 typed in the popup and in the icon leaves the main window on the Focus page and types nothing ($($captures -join ' | '), $(Show-Run $report))"

# The tray's Quick capture opens the popup.
$trayCapture = New-Data 'popup-tray-capture'
$report = Invoke-Popup $trayCapture 'tray-capture' @((WaitIcon), @{ os = 'tray-menu'; item = 'capture' }, (PopupWait 'float-field'), (PopupText 'from the menu'), (PopupKey 'escape'), (GonePopup), @{ pause = 300 }, (QuitStep))
$captures = Read-Captures (Get-Dump $trayCapture)
Check ((Ran $report 7) -and ($captures -join ' | ') -ceq 'from the menu' -and $report.Events -contains 'tray-menu-capture') "the tray's Quick capture opens the popup, and Esc saves ($($captures -join ' | '); $($report.Events -join ' '))"

# A popup holding text closed from outside keeps it, once: by the tray's
# Open, by a real second launch, and by the companion switch.
$byOpen = New-Data 'popup-by-open'
$report = Invoke-Popup $byOpen 'by-open' (@((WaitIcon)) + (OpenPopup) + @((PopupText 'by tray open'), @{ os = 'tray-menu'; item = 'open' }, (GonePopup), @{ pause = 300 }, (QuitStep)))
$captures = Read-Captures (Get-Dump $byOpen)
Check ((Ran $report 7) -and ($captures -join ' | ') -ceq 'by tray open' -and (Get-Kept $report) -join '|' -ceq 'saved by tray open' -and $report.Events -contains 'tray-menu-open') "the tray's Open closes the popup and saves its text once ($($captures -join ' | '); $((Get-Kept $report) -join '|'); $(Show-Run $report))"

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
Check ($typed -and $secondOut.Result.Trim() -eq 'focus: second-launch woke=true' -and (Ran $report 6) -and ($captures -join ' | ') -ceq 'by second launch' -and (Get-Kept $report) -join '|' -ceq 'saved by second launch' -and $report.Events -contains 'second-launch') "a second launch closes the popup and saves its text once ($($secondOut.Result.Trim()); $($captures -join ' | '); $((Get-Kept $report) -join '|'); $(Show-Run $report))"

$bySwitch = New-Data 'popup-by-switch'
$report = Invoke-Popup $bySwitch 'by-switch' (@((WaitIcon)) + (OpenPopup) + @((PopupText 'by the switch'), @{ click = 'rail-gear' }, @{ wait = 'settings-companion' }, @{ click = 'settings-companion' }, (GonePopup), @{ gone = 'icon' }, @{ pause = 300 }, (QuitStep)))
$captures = Read-Captures (Get-Dump $bySwitch)
Check ((Ran $report 10) -and ($captures -join ' | ') -ceq 'by the switch' -and (Get-Kept $report) -join '|' -ceq 'saved by the switch' -and (Last-Popup $report) -eq 'closed' -and ($report.States | Select-Object -Last 1).Icon -eq 'off') "the companion switch turned off closes the popup and saves its text once ($($captures -join ' | '); $((Get-Kept $report) -join '|'); $(Show-Run $report))"
