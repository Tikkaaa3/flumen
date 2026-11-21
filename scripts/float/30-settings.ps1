# The Settings page behind the rail's gear: how it opens and closes, the
# hotkey recorder, a hotkey another app holds, and the companion switch
# turning the icon, the tray, the hotkey, and running in the tray off and
# on again.
#
# A page that closed is proved by a last step that clicks inside it: the
# replay fails there with exit code 3, saying the probe has not painted.
# Settings opens on General, where the companion's switch and hotkey are.

$iconUp = @{ wait = 'float-icon'; window = 'icon' }
function Open-Settings { @{ click = 'rail-gear' }, @{ wait = 'settings-companion' } }
function Test-Unpainted($report, [int]$step, [string]$probe) {
    $report.Exited -and $report.ExitCode -eq 3 -and $report.Steps.Count -eq $step -and
    $report.Stderr -like "*step=$step click failed: $probe 0 has not painted*"
}

# Opening and closing.
$gear = New-Data 'gear'
$run = Start-Float $gear 'gear-twice' (@($iconUp) + (Open-Settings) + @(@{ click = 'rail-gear' }, @{ pause = 300 }, @{ click = 'settings-companion' }))
$report = Complete-Float $run
Check (Test-Unpainted $report 4 'settings-companion') "rail-gear opens Settings and a second click on it closes it, without opening it again ($($report.ExitCode): $($report.Stderr))"

$run = Start-Float $gear 'gear-outside' (@($iconUp) + (Open-Settings) + @(@{ click = 'rail'; nth = 3 }, @{ pause = 300 }, @{ click = 'settings-companion' }))
$report = Complete-Float $run
Check (Test-Unpainted $report 4 'settings-companion') "a click on another page of the rail leaves Settings ($($report.ExitCode): $($report.Stderr))"

$run = Start-Float $gear 'gear-escape' (@($iconUp) + (Open-Settings) + @(@{ key = 'escape' }, @{ pause = 300 }, @{ click = 'settings-companion' }))
$report = Complete-Float $run
Check (Test-Unpainted $report 4 'settings-companion') "Escape closes Settings ($($report.ExitCode): $($report.Stderr))"

$run = Start-Float $gear 'gear-again' (@($iconUp) + (Open-Settings) + @(@{ click = 'rail-gear' }, @{ pause = 300 }) + (Open-Settings) + @(@{ hover = 'settings-hotkey' }, @{ quit = $true }))
$report = Complete-Float $run
Check ($report.ExitCode -eq 0 -and $report.Steps.Count -eq 8 -and -not $report.Stderr) "the gear opens Settings again after closing it ($($report.ExitCode), $($report.Steps.Count) of 8 steps) $($report.Stderr)"

# Recording a hotkey, on the Focus page so a page change would show.
$keys = New-Data 'hotkey'
$run = Start-Float $keys 'record' (@($iconUp, @{ key = 'ctrl-3' }, @{ wait = 'focus-gear' }) + (Open-Settings) + @(
        @{ click = 'settings-hotkey' }, @{ key = 'ctrl-shift-k' }, @{ pause = 300 }, @{ hover = 'settings-companion' },
        @{ key = 'escape' }, @{ pause = 300 }, @{ hover = 'focus-gear' }, @{ quit = $true }))
$report = Complete-Float $run
$last = $report.States | Select-Object -Last 1
Check ($report.ExitCode -eq 0 -and $report.Steps.Count -eq 11 -and -not $report.Stderr) "settings-hotkey then Ctrl+Shift+K leaves Settings showing, and Escape goes back to the Focus page ($($report.ExitCode), $($report.Steps.Count) of 11 steps) $($report.Stderr)"
Check ($last.Hotkey -eq 'Ctrl+Shift+K' -and $last.HotkeyStatus -eq 'pretend') "the report has the recorded hotkey ($($last.Text))"
Check (@(Get-Dump $keys | Where-Object { $_ -eq 'companion on icon shown hotkey Ctrl+Shift+K' }).Count -eq 1) "the dump has it: $(Get-Dump $keys | Where-Object { $_ -like 'companion *' })"

$run = Start-Float $keys 'record-again' (@($iconUp, @{ key = 'ctrl-3' }, @{ wait = 'focus-gear' }) + (Open-Settings) + @(
        @{ click = 'settings-hotkey' }, @{ key = 'ctrl-1' }, @{ pause = 300 }, @{ hover = 'settings-companion' },
        @{ click = 'settings-hotkey' }, @{ key = 'k' }, @{ wait = 'settings-hotkey-refused' },
        @{ key = 'escape' }, @{ pause = 300 }, @{ hover = 'settings-companion' },
        @{ key = 'escape' }, @{ pause = 300 }, @{ hover = 'focus-gear' }, @{ key = 'ctrl-1' }, @{ wait = 'note-name' }, @{ quit = $true }))
$report = Complete-Float $run
$first = $report.States | Select-Object -First 1
$last = $report.States | Select-Object -Last 1
Check ($first.Hotkey -eq 'Ctrl+Shift+K') "a restart keeps the recorded hotkey ($($first.Text))"
Check ($report.ExitCode -eq 0 -and $report.Steps.Count -eq 18 -and -not $report.Stderr) "while recording, Ctrl+1 starts no scratch note and Settings stays, K alone is refused, and Escape ends recording with Settings open; then Escape closes it onto the Focus page and Ctrl+1 starts a scratch note ($($report.ExitCode), $($report.Steps.Count) of 18 steps) $($report.Stderr)"
Check ($last.Hotkey -eq 'Ctrl+1' -and @(Get-Dump $keys | Where-Object { $_ -eq 'companion on icon shown hotkey Ctrl+1' }).Count -eq 1) "Ctrl+1 is the recorded hotkey and the refused K changed nothing ($($last.Text); $(Get-Dump $keys | Where-Object { $_ -like 'companion *' }))"

# A hotkey another app holds is kept, and Settings says so.
$taken = New-Data 'settings-taken'
$run = Start-Float $taken 'taken' (@($iconUp) + (Open-Settings) + @(
        @{ click = 'settings-hotkey' }, @{ key = 'ctrl-alt-m' }, @{ wait = 'settings-hotkey-problem' }, @{ pause = 300 }, @{ quit = $true })) @('--hotkey-taken', 'Ctrl+Alt+M')
$report = Complete-Float $run
$last = $report.States | Select-Object -Last 1
Check ($report.ExitCode -eq 0 -and $report.Steps.Count -eq 7 -and -not $report.Stderr) "recording a taken Ctrl+Alt+M paints settings-hotkey-problem ($($report.ExitCode), $($report.Steps.Count) of 7 steps) $($report.Stderr)"
Check ($last.Hotkey -eq 'Ctrl+Alt+M' -and $last.HotkeyStatus -eq 'taken' -and $last.Icon -eq 'shown') "the setting keeps it and the report says taken ($($last.Text))"
Check (@(Get-Dump $taken | Where-Object { $_ -eq 'companion on icon shown hotkey Ctrl+Alt+M' }).Count -eq 1) 'the dump keeps the taken hotkey'

# The companion switch off: nothing of the companion is left, and closing
# the main window quits.
$off = New-Data 'switch'
$run = Start-Float $off 'switch-off' (@($iconUp) + (Open-Settings) + @(
        @{ click = 'settings-companion' }, @{ gone = 'icon' }, @{ pause = 600 },
        @{ os = 'hotkey'; expect = 'ignored' }, @{ close = 'main' }, @{ gone = 'main' }))
$seen = Wait-Step $run 4
$tools = @(Get-ToolWindows $run).Count
$mains = @(Get-MainWindows $run).Count
$report = Complete-Float $run
$last = $report.States | Select-Object -Last 1
Check ($seen -and $tools -eq 0 -and $mains -eq 1) "settings-companion off leaves no tool window and the main window ($tools tool, $mains main)"
Check ($last.Text -eq 'main=shown icon=off popup=closed tray=off hotkey=off hotkey-status=off') "the report has the icon, the tray, and the hotkey off ($($last.Text))"
Check ($report.Exited -and $report.ExitCode -eq 0 -and $report.Steps.Count -eq 8 -and -not $report.Stderr) "a hotkey is ignored and closing the main window ends the app with exit code 0 ($($report.ExitCode), $($report.Steps.Count) of 8 steps) $($report.Stderr)"
Check (@(Get-Dump $off | Where-Object { $_ -eq 'companion off icon shown hotkey Ctrl+Alt+N' }).Count -eq 1) "the dump has the companion off: $(Get-Dump $off | Where-Object { $_ -like 'companion *' })"

# A restart keeps it off. On again, the icon is back and Close hides.
$run = Start-Float $off 'switch-on' (@(@{ wait = 'rail-gear' }, @{ pause = 700 }) + (Open-Settings) + @(
        @{ click = 'settings-companion' }, $iconUp, @{ close = 'main' }, @{ gone = 'main' }, @{ pause = 800 }, @{ os = 'tray-menu'; item = 'quit' }))
$started = Wait-Step $run 0
Start-Sleep -Milliseconds 500
$toolsOff = @(Get-ToolWindows $run).Count
$hidden = Wait-Step $run 6
$alive = -not $run.Process.HasExited
$tools = @(Get-ToolWindows $run).Count
$mains = @(Get-MainWindows $run).Count
$report = Complete-Float $run
Check ($started -and $toolsOff -eq 0 -and $report.States[0].Icon -eq 'off' -and $report.States[0].Tray -eq 'off') "a restart keeps the companion off with no icon window ($toolsOff tool windows; $($report.States[0].Text))"
Check ($hidden -and $alive -and $tools -eq 1 -and $mains -eq 0) "switched on again, the icon is back and closing the main window hides it with the process alive ($tools tool, $mains main)"
Check ($report.ExitCode -eq 0 -and $report.Steps.Count -eq 8 -and (Show-States $report) -eq 'main=shown icon=off -> main=shown icon=shown -> main=hidden icon=shown') "the report follows: $(Show-States $report) ($($report.ExitCode), $($report.Steps.Count) of 8 steps) $($report.Stderr)"
Check (@(Get-Dump $off | Where-Object { $_ -match '^companion\b' }).Count -eq 0) 'switched on again, the setting is back at its default'
