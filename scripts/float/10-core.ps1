# The companion's core: the icon window and its default place, the tray's
# show and hide, closing to the tray and coming back on a second launch,
# the tray's Open and Quit, --no-companion, data from before the companion,
# a launch for a check on a folder in use, a taken hotkey, the icon on a
# monitor at another scale, and a step into a hidden window.

$displays = @([FlumenWin]::Monitors())
$primary = $displays | Where-Object Primary
function Scale([int]$logical, [int]$dpi) { [int][math]::Round($logical * $dpi / 96.0, [MidpointRounding]::AwayFromZero) }
# Where the icon opens: the middle of the primary work area's right edge.
$side = Scale 40 $primary.Dpi
$defaultPlace = @(
    ($primary.Work[0] + $primary.Work[2] - (Scale 12 $primary.Dpi) - $side),
    ($primary.Work[1] + [int][math]::Floor(($primary.Work[3] - $side) / 2)), $side, $side)
$waitIcon = @{ wait = 'float-icon'; window = 'icon' }

# Fresh data: the icon window as Windows describes it.
$fresh = New-Data 'fresh'
$run = Start-Float $fresh 'icon' @($waitIcon, @{ pause = 1500 }, @{ quit = $true })
$seen = Wait-Step $run 0
$tools = Get-ToolWindows $run
$icon = $tools | Select-Object -First 1
$tookForeground = Test-OwnsForeground $run
$report = Complete-Float $run
Check ($seen -and $tools.Count -eq 1) "fresh data shows one tool window, the icon ($($tools.Count) found)"
if ($icon) {
    Check (($icon.ExStyle -band $WS_EX_TOPMOST) -and ($icon.ExStyle -band $WS_EX_TOOLWINDOW) -and ($icon.ExStyle -band $WS_EX_NOACTIVATE)) ('the icon is topmost, a tool window, and never activates (ex-style 0x{0:x})' -f $icon.ExStyle)
    Check (($icon.Style -band $WS_POPUP) -and -not ($icon.Style -band $WS_CAPTION)) ('the icon has the popup style and no caption (style 0x{0:x})' -f $icon.Style)
    Check ($icon.Dpi -eq $primary.Dpi -and $icon.Rect[2] -eq $side -and $icon.Rect[3] -eq $side) "the icon is $side px square at dpi $($primary.Dpi) ($($icon.Rect[2]) by $($icon.Rect[3]) at dpi $($icon.Dpi))"
    Check (($icon.Rect -join ',') -eq ($defaultPlace -join ',') -and (Inside $icon.Rect $primary.Work)) "the icon opens at the middle of the primary work area's right edge, $($defaultPlace -join ','), inside it ($($icon.Rect -join ','))"
    $reported = $report.Icons | Select-Object -Last 1
    Check ($reported -and ($reported.Rect -join ',') -eq ($icon.Rect -join ',') -and $reported.Dpi -eq $icon.Dpi -and $reported.Monitor -eq $primary.Device) "the report gives the icon's real rect, dpi, and monitor ($($reported.Rect -join ',') dpi $($reported.Dpi) on $($reported.Monitor))"
}
Check (-not $tookForeground) 'the launch left the foreground with whoever had it'
$last = $report.States | Select-Object -Last 1
Check ($report.ExitCode -eq 0 -and $last.Text -eq 'main=shown icon=shown popup=closed tray=pretend hotkey=Ctrl+Alt+N hotkey-status=pretend') "a replay pretends the tray and the hotkey, and the companion is on by default ($($last.Text))"
Check (@(Get-Dump $fresh | Where-Object { $_ -match '^(companion|icon-place)\b' }).Count -eq 0) "the app's own placement of the icon wrote no setting and no place"
$iconRect = if ($icon) { $icon.Rect -join ',' } else { '' }

# The tray's click hides the icon, a restart keeps it hidden, and a second
# click shows it where it was.
$run = Start-Float $fresh 'tray-hide' @($waitIcon, @{ os = 'tray-click' }, @{ gone = 'icon' }, @{ pause = 800 }, @{ quit = $true })
$seen = Wait-Step $run 2
$visible = @(Get-ToolWindows $run).Count
$report = Complete-Float $run
$last = $report.States | Select-Object -Last 1
Check ($seen -and $visible -eq 0 -and $last.Icon -eq 'hidden') "the tray's click hides the icon: no shown tool window, and the report says icon=$($last.Icon)"
Check ($report.Events -contains 'tray-click' -and @(Get-Dump $fresh | Where-Object { $_ -eq 'companion on icon hidden hotkey Ctrl+Alt+N' }).Count -eq 1) 'the hidden icon is stored: companion on icon hidden hotkey Ctrl+Alt+N'

$run = Start-Float $fresh 'tray-show' @(@{ pause = 700 }, @{ gone = 'icon' }, @{ pause = 500 }, @{ os = 'tray-click' }, $waitIcon, @{ pause = 800 }, @{ quit = $true })
$seen = Wait-Step $run 0
$visible = @(Get-ToolWindows $run).Count
$shown = Wait-Step $run 2
$tools = Get-ToolWindows $run
$report = Complete-Float $run
Check ($seen -and $visible -eq 0 -and $report.States[0].Icon -eq 'hidden') "a restart keeps the icon hidden (first state icon=$($report.States[0].Icon), $visible shown tool windows)"
$back = if ($tools) { $tools[0].Rect -join ',' } else { 'no window' }
Check ($shown -and $back -eq $iconRect -and ($report.States | Select-Object -Last 1).Icon -eq 'shown') "a second tray click shows the icon at the same rect ($back, was $iconRect)"
Check (@(Get-Dump $fresh | Where-Object { $_ -match '^(companion|icon-place)\b' }).Count -eq 0) 'the setting is back at its default, and still no place is stored'

# Close keeps Flumen running. A second launch, then the tray's Open, bring
# the window back, and the tray's Quit ends the app.
$tray = New-Data 'tray'
$run = Start-Float $tray 'close' @(
    $waitIcon, @{ close = 'main' }, @{ gone = 'main' }, @{ pause = 1500 }, @{ wait = 'rail' },
    @{ close = 'main' }, @{ gone = 'main' }, @{ pause = 600 }, @{ os = 'tray-menu'; item = 'open' }, @{ wait = 'rail' },
    @{ pause = 600 }, @{ os = 'tray-menu'; item = 'quit' })
$hidden = Wait-Step $run 2
$alive = -not $run.Process.HasExited
$mains = @(Get-MainWindows $run).Count
$icons = @(Get-ToolWindows $run).Count
Check ($hidden -and $alive -and $mains -eq 0 -and $icons -eq 1) "closing the main window with the companion on leaves the process running, no shown main window, and the icon ($mains main, $icons icon)"
# The one launch with no replay. The first process holds the data folder,
# so this one wakes it and exits before it opens a window, a tray icon, or
# a hotkey. Should it find the folder free after all, --no-companion and
# --no-activate keep it from registering a real tray icon and hotkey or
# taking the foreground.
$psi = [Diagnostics.ProcessStartInfo]::new($exePath)
foreach ($a in @('--data-dir', $tray, '--no-activate', '--no-companion')) { $psi.ArgumentList.Add($a) }
$psi.RedirectStandardOutput = $true
$psi.UseShellExecute = $false
$second = [Diagnostics.Process]::Start($psi)
$secondOut = $second.StandardOutput.ReadToEndAsync()
$secondExited = $second.WaitForExit(2000)
if (-not $secondExited) { Stop-Process -Id $second.Id -Force; $second.WaitForExit() }
$secondSaid = $secondOut.Result.Trim()
Check ($secondExited -and $second.ExitCode -eq 0 -and $secondSaid -eq 'flumen: second-launch woke=true') "a second launch on the same data folder exits 0 within 2 s and says it woke the first ($secondSaid)"
$back = Wait-Step $run 3
$mains = @(Get-MainWindows $run).Count
Check ($back -and $mains -eq 1) "the second launch shows the first one's main window again ($mains shown)"
$hiddenAgain = Wait-Step $run 5
$mainsHidden = @(Get-MainWindows $run).Count
$opened = Wait-Step $run 7
$mainsOpen = @(Get-MainWindows $run).Count
$foreground = Test-OwnsForeground $run
$report = Complete-Float $run
Check ($hiddenAgain -and $mainsHidden -eq 0 -and $opened -and $mainsOpen -eq 1) "the tray's Open brings a hidden main window back ($mainsHidden shown before, $mainsOpen after)"
Check (-not $foreground) 'under --no-activate none of it took the foreground'
Check ((Show-States $report) -eq 'main=shown icon=shown -> main=hidden icon=shown -> main=shown icon=shown -> main=hidden icon=shown -> main=shown icon=shown') "the report follows the window: $(Show-States $report)"
$wantEvents = 'companion-changed close-main second-launch close-main tray-menu-open tray-menu-quit'
Check (($report.Events -join ' ') -eq $wantEvents) "the controller handled: $($report.Events -join ' ')"
Check ($report.Exited -and $report.ExitCode -eq 0 -and $report.Steps.Count -eq 9) "the tray's Quit ends the app with exit code 0 ($($report.ExitCode), $($report.Steps.Count) of 9 steps)"

# A check's launch on a folder a running Flumen holds fails, and leaves the
# running one alone.
$busy = New-Data 'busy'
$run = Start-Float $busy 'held' @($waitIcon, @{ pause = 4000 }, @{ quit = $true })
$held = Wait-Step $run 0
$secondReplay = Save-Replay $busy 'second' @(@{ quit = $true })
foreach ($flags in @(@('--replay', $secondReplay), @('--exit-after-first-frame'))) {
    $psi = [Diagnostics.ProcessStartInfo]::new($exePath)
    foreach ($a in @('--data-dir', $busy, '--no-activate', '--no-companion') + $flags) { $psi.ArgumentList.Add($a) }
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.UseShellExecute = $false
    $second = [Diagnostics.Process]::Start($psi)
    $secondOut = $second.StandardOutput.ReadToEndAsync()
    $secondErr = $second.StandardError.ReadToEndAsync()
    $secondExited = $second.WaitForExit(5000)
    if (-not $secondExited) { Stop-Process -Id $second.Id -Force; $second.WaitForExit() }
    $said = "$($secondOut.Result.Trim()) $($secondErr.Result.Trim())".Trim()
    Check ($held -and $secondExited -and $second.ExitCode -eq 2 -and $said -like 'flumen: another Flumen has * open, so this run cannot start') "a launch with $($flags[0]) on a folder a running Flumen holds exits with code 2 and says why ($($second.ExitCode): $said)"
}
$report = Complete-Float $run
Check ($report.Exited -and $report.ExitCode -eq 0 -and $report.Steps.Count -eq 2 -and $report.Events -notcontains 'second-launch' -and (Show-States $report) -eq 'main=shown icon=shown') "the running one got no second-launch and ran to its end ($($report.Events -join ' '); $(Show-States $report); $($report.ExitCode), $($report.Steps.Count) of 2 steps)"

# --no-companion: no icon, no tray, an ignored hotkey, and Close quits.
$off = New-Data 'off'
$run = Start-Float $off 'off' @(@{ pause = 700 }, @{ os = 'hotkey'; expect = 'ignored' }, @{ pause = 600 }, @{ close = 'main' }, @{ gone = 'main' }) @('--no-companion')
$seen = Wait-Step $run 0
$tools = @(Get-ToolWindows $run).Count
$report = Complete-Float $run
$last = $report.States | Select-Object -Last 1
Check ($seen -and $tools -eq 0 -and $last.Text -eq 'main=shown icon=off popup=closed tray=off hotkey=off hotkey-status=off') "--no-companion shows no tool window and reports everything off ($($last.Text))"
Check ($report.Exited -and $report.ExitCode -eq 0 -and $report.Steps.Count -eq 3 -and -not $report.Stderr) "with it, a hotkey is ignored and closing the main window ends the app with exit code 0 ($($report.ExitCode), $($report.Steps.Count) of 3 steps) $($report.Stderr)"
Check (@(Get-Dump $off | Where-Object { $_ -match '^(companion|icon-place)\b' }).Count -eq 0) '--no-companion wrote no setting'

# Data from before the companion existed opens with it on.
$old = Join-Path $Data 'v6'
Remove-Item -Recurse -Force $old -ErrorAction SilentlyContinue
$made = & "$examples\fixture.exe" $old 6
Check ($LASTEXITCODE -eq 0) "a data folder at schema version 6 was made ($made)"
$run = Start-Float $old 'v6' @($waitIcon, @{ pause = 300 }, @{ quit = $true })
$seen = Wait-Step $run 0
$tools = @(Get-ToolWindows $run).Count
$report = Complete-Float $run
$last = $report.States | Select-Object -Last 1
Check ($seen -and $tools -eq 1 -and $last.Icon -eq 'shown' -and $last.Tray -eq 'pretend' -and $last.Hotkey -eq 'Ctrl+Alt+N' -and $report.ExitCode -eq 0) "data at schema version 6 opens with the companion on ($($last.Text))"

# A hotkey another app holds is kept in the setting and reported as taken.
$run = Start-Float (New-Data 'taken') 'taken' @($waitIcon, @{ pause = 200 }, @{ quit = $true }) @('--hotkey-taken', 'Ctrl+Alt+N')
$report = Complete-Float $run
$last = $report.States | Select-Object -Last 1
Check ($last.Hotkey -eq 'Ctrl+Alt+N' -and $last.HotkeyStatus -eq 'taken' -and $last.Icon -eq 'shown') "--hotkey-taken leaves the hotkey reported as taken and the companion on ($($last.Text))"

# The icon on a monitor at another scale keeps its logical size.
$other = $displays | Where-Object { -not $_.Primary -and $_.Dpi -ne $primary.Dpi } | Select-Object -First 1
$what = 'the icon moved to a monitor at another scale takes that monitor''s dpi, stays 40 logical px square, and stays where it was let go'
if ($displays.Count -lt 2) {
    Skip-Check $what 'one monitor'
} elseif (-not $other) {
    Skip-Check $what 'every monitor has the primary''s scale'
} else {
    $target = @(($other.Work[0] + 100), ($other.Work[1] + 100))
    $by = @(($target[0] - $defaultPlace[0]), ($target[1] - $defaultPlace[1]))
    $run = Start-Float (New-Data 'scale') 'scale' @($waitIcon, @{ os = 'drag-icon'; by = $by }, @{ pause = 1200 }, @{ quit = $true })
    $null = Wait-Step $run 1
    Start-Sleep -Milliseconds 600
    $tools = Get-ToolWindows $run
    $report = Complete-Float $run
    $moved = $tools | Select-Object -First 1
    $want = Scale 40 $other.Dpi
    $snapped = Settle-Rect @($target[0], $target[1], $want, $want) $other.Work
    $got = if ($moved) { "$($moved.Rect -join ',') at dpi $($moved.Dpi) on $($moved.Monitor.Device)" } else { 'no window' }
    Check ($moved -and $moved.Dpi -eq $other.Dpi -and ($moved.Rect -join ',') -eq ($snapped -join ',') -and $moved.Monitor.Device -eq $other.Device) "$what`: $($snapped -join ',') at dpi $($other.Dpi) on $($other.Device) ($got)"
    $reported = $report.Icons | Select-Object -Last 1
    Check ($reported -and $reported.Dpi -eq $other.Dpi -and $reported.Rect[2] -eq $want -and $reported.Monitor -eq $other.Device) "the report follows the icon there (dpi $($reported.Dpi), $($reported.Rect[2]) px, $($reported.Monitor))"
}

# A step into the hidden main window fails the replay.
$run = Start-Float (New-Data 'hidden') 'hidden' @($waitIcon, @{ close = 'main' }, @{ gone = 'main' }, @{ text = 'x' }, @{ quit = $true })
$report = Complete-Float $run
Check ($report.Exited -and $report.ExitCode -eq 3 -and $report.Stderr -like '*step=3 text failed: the main window is hidden*') "typing into the hidden main window fails the replay with exit code 3 ($($report.ExitCode): $($report.Stderr))"
