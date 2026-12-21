# The failed-save gate: quitting, closing, restoring and a Windows session
# end while saves fail ask first, and nothing typed is lost without a yes.
# Each case types into a new note, makes the writer fail its next saves as
# a failing drive would ({"fail_saves": N}), and then:
#   keep     closes twice and answers Keep trying each time, then saves work
#            again; the bar asked both times, and the words typed while saves
#            failed and an IME composition committed after it reach the disk.
#   lose     answers Quit and lose changes: the app quits once, the words
#            typed before the failure are kept and the later ones are gone.
#            Its negative control quits the same way with saves working and
#            keeps every word, and a relaunch asks nothing.
#   at-quit  starts failing at the moment of the close, before any save
#            fails on its own: the save the close makes first asks.
#   session  asks the window what Windows asks at a shutdown: allowed while
#            saves work, refused with the bar while they fail, refused again
#            after Keep trying, allowed once saves work again. It sends
#            WM_QUERYENDSESSION to Flumen's own window only, never
#            WM_ENDSESSION, so no session ends.
#   restore  confirms a restore while saves fail: the bar asks, Keep trying
#            restores nothing and the live data keeps its words; Restore and
#            lose changes then restores, with the saved part kept aside.
#   timeout  makes saves slow ({"slow_saves": ms}) so the save a close waits
#            for doesn't finish in time: the close asks, since nobody knows
#            whether the words reached the file. Once saves are quick again
#            the next close goes, with no save event in between, and the
#            words are on disk. A session end asked while the save is slow is
#            refused, and allowed once it has finished.
#   ime      closes while an IME composition is still open: its text is in
#            the note.
#   held     types into the companion bar, which keeps its text only when it
#            closes, and asks for a session end: refused while the bar holds
#            text; the app keeps it and saves, and the next query passes.
#   pwsh -File scripts/check-save-fail.ps1
# It sends no input through Windows and never takes the foreground. Each
# launch passes --no-activate and drives the window with --replay, and all
# but the held case pass --no-companion; under --replay the tray icon and
# the hotkey are recorded, never registered.
param(
    [string]$Exe = 'target\release\flumen.exe',
    [string]$Data = (Join-Path ([IO.Path]::GetTempPath()) 'flumen-check-save-fail')
)

$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
Set-Location (Split-Path $PSScriptRoot -Parent)

cargo build --release -q -p flumen -p flumen-store --bins --examples
if ($LASTEXITCODE -ne 0) { throw 'build failed' }
$exePath = (Resolve-Path $Exe).Path
$examples = Join-Path (Split-Path $exePath -Parent) 'examples'
$utf8 = [Text.UTF8Encoding]::new($false)

Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $Data | Out-Null

$script:failures = 0
$script:passes = 0
function Check([bool]$ok, [string]$what) {
    if ($ok) { "PASS $what"; $script:passes++ } else { "FAIL $what"; $script:failures++ }
}

function Key([string]$key) { @{ key = $key } }
function Text([string]$text) { @{ text = $text } }
function Wait([string]$probe) { @{ wait = $probe } }
function Click([string]$probe) { @{ click = $probe } }
function Pause([int]$ms) { @{ pause = $ms } }
function FailSaves([int]$count) { @{ fail_saves = $count } }
function New-Note([string]$name) {
    (Wait 'notes-new'), (Click 'notes-new'), (Wait 'new-pages'), (Click 'new-pages'), (Wait 'note-name'), (Key 'f2'), (Text $name), (Key 'enter')
}

# Writes a replay with one step every $gap ms; a pause step only adds time.
# Every replay here ends by closing the main window, so none quits by itself.
function Save-Replay([string]$name, [object[]]$steps, [int]$gap = 150) {
    $t = 0
    $timed = foreach ($s in $steps) {
        if ($s.Contains('pause')) { $t += $s.pause; continue }
        $s.at = $t; $t += $gap; $s
    }
    $path = Join-Path $Data "$name.json"
    [IO.File]::WriteAllText($path, (ConvertTo-Json -InputObject @($timed) -Depth 6 -Compress), $utf8)
    $path
}

function Stop-ChildFlumen([int]$parentId) {
    $children = @(Get-CimInstance Win32_Process -Filter "ParentProcessId = $parentId" -ErrorAction SilentlyContinue |
            Where-Object { $_.Name -eq 'flumen.exe' })
    foreach ($child in $children) {
        Stop-Process -Id $child.ProcessId -Force -ErrorAction SilentlyContinue
    }
}

function Wait-Restored([string]$dir, [int]$timeoutMs) {
    $parent = Split-Path $dir -Parent
    $leaf = Split-Path $dir -Leaf
    $deadline = [DateTime]::UtcNow.AddMilliseconds($timeoutMs)
    while ([DateTime]::UtcNow -lt $deadline) {
        $before = @(Get-ChildItem $parent -Directory -Filter "$leaf-before-restore-*" -ErrorAction SilentlyContinue |
                Where-Object {
                    (Test-Path (Join-Path $_.FullName 'flumen.db')) -and
                    -not (Test-Path (Join-Path $_.FullName 'restore-pending'))
                } |
                Sort-Object Name -Descending)
        if ($before.Count -ge 1 -and
            (Test-Path (Join-Path $dir 'flumen.db')) -and
            -not (Test-Path (Join-Path $dir 'restore-pending'))) {
            return $before[0].FullName
        }
        Start-Sleep -Milliseconds 100
    }
    $null
}

# Runs Flumen on $dir with the replay and returns its output lines. Lines on
# stderr that match $allowErr are expected (the failed last save at a quit
# says so there); any other stderr fails the run.
function Invoke-Flumen([string]$dir, [string]$replay, [string]$allowErr = '', [switch]$Restart, [switch]$Companion) {
    $psi = [Diagnostics.ProcessStartInfo]::new($exePath)
    # The notes bar starts folded; these replays use its + menu.
    $barFile = Join-Path $dir 'tabs.json'
    & { New-Item -ItemType Directory -Force $dir | Out-Null
        $saved = if (Test-Path $barFile) { Get-Content -Raw $barFile | ConvertFrom-Json -AsHashtable } else { @{} }
        $saved['notes_bar'] = $true
        [IO.File]::WriteAllText($barFile, (ConvertTo-Json $saved -Depth 10 -Compress)) }
    [string[]]$companionArgs = if ($Companion) { @() } else { @("--no-companion") }
    foreach ($a in $companionArgs + @('--data-dir', $dir, '--no-activate', '--window-size', '1280x800', '--replay', $replay)) {
        $psi.ArgumentList.Add($a)
    }
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.StandardOutputEncoding = $utf8
    $psi.StandardErrorEncoding = $utf8
    $psi.UseShellExecute = $false
    $p = [Diagnostics.Process]::Start($psi)
    $stdout = $p.StandardOutput.ReadToEndAsync()
    $stderr = $p.StandardError.ReadToEndAsync()
    try {
        if (-not $p.WaitForExit(120000)) { throw "flumen did not quit after $replay" }
        if ($Restart) {
            if (-not (Wait-Restored $dir 30000)) { throw 'the restarted Flumen never finished the restore' }
            Start-Sleep -Milliseconds 800
        }
        Stop-ChildFlumen $p.Id
        $errLines = @($stderr.Result -split "`r?`n" | Where-Object { $_.Trim() })
        $unexpected = @($errLines | Where-Object { -not $allowErr -or $_ -notmatch $allowErr })
        if ($p.ExitCode -ne 0 -or $unexpected) {
            throw "flumen exited $($p.ExitCode) after ${replay}: $($errLines -join ' | ')"
        }
    } finally {
        if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
        Stop-ChildFlumen $p.Id
    }
    $script:lastErr = $errLines
    @($stdout.Result -split "`r?`n" | Where-Object { $_ })
}

function Get-Dump([string]$dir) {
    $dump = & "$examples\dump.exe" $dir 2>$null
    if ($LASTEXITCODE -ne 0) { throw "dump failed on $dir" }
    ($dump -join "`n")
}

function Get-DbCheck([string]$dir) {
    $check = & "$examples\check_db.exe" $dir 2>$null
    if ($LASTEXITCODE -ne 0) { throw "check_db failed on $dir" }
    "$check"
}

# The comma keeps a single line an array, so [0] is the line, not its first letter.
function Lines-Like($lines, [string]$pattern) { , @($lines | Where-Object { $_ -cmatch $pattern }) }
function Step-Count($lines) { (Lines-Like $lines '^replay step=').Count }
function Count-Steps([object[]]$steps) { @($steps | Where-Object { -not $_.Contains('pause') }).Count }

$lastSaveFailed = 'the last save before quitting failed'

# --- keep: Keep trying twice, then saves work again ---
Write-Host '==> keep'
$dir = Join-Path $Data 'keep'
$steps = @(
    (New-Note 'Save fail keep')
    (Text 'Saved first.'), (Pause 1500)
    (FailSaves 1000)
    (Text ' Typed while failing.'), (Pause 2500)
    @{ compose = 'かな' }
    @{ close = 'main' }, (Wait 'quit-ask'), (Click 'quit-ask-keep'), (Pause 500)
    @{ close = 'main' }, (Wait 'quit-ask'), (Click 'quit-ask-keep'), (Pause 300)
    (FailSaves 0), (Pause 9000)
    @{ commit = '仮名' }, (Pause 1500)
    @{ close = 'main' }
)
$run = Invoke-Flumen $dir (Save-Replay 'keep' $steps)
$asked = Lines-Like $run '^quit-ask '
$answers = Lines-Like $run '^quit-answer '
Check ((Step-Count $run) -eq (Count-Steps $steps)) "keep: every step ran and the last close quit ($(Step-Count $run) of $(Count-Steps $steps))"
Check ($asked.Count -eq 2 -and @($asked | Where-Object { $_ -ceq 'quit-ask way=close' }).Count -eq 2) "keep: both closes while saves failed asked, and the close after they recovered did not ($($asked -join '; '))"
Check ($answers.Count -eq 2 -and @($answers | Where-Object { $_ -ceq 'quit-answer way=close quit=false' }).Count -eq 2) "keep: Keep trying kept the window open each time, so a Keep is not a yes for the next close ($($answers -join '; '))"
$dump = Get-Dump $dir
Check ($dump.Contains('Saved first.') -and $dump.Contains('Typed while failing.') -and $dump.Contains('仮名')) 'keep: the words typed while saves failed, and the IME text committed after, reached the disk once saves worked'
Check ((Get-DbCheck $dir) -like 'integrity=ok*') "keep: the database is clean ($(Get-DbCheck $dir))"

# --- lose: Quit and lose changes, and its negative control ---
Write-Host '==> lose'
$dir = Join-Path $Data 'lose'
$steps = @(
    (New-Note 'Save fail lose')
    (Text 'Kept words.'), (Pause 1500)
    (FailSaves 1000)
    (Text ' Lost words.'), (Pause 2500)
    @{ close = 'main' }, (Wait 'quit-ask'), (Click 'quit-ask-quit')
)
$run = Invoke-Flumen $dir (Save-Replay 'lose' $steps) -allowErr $lastSaveFailed
$asked = Lines-Like $run '^quit-ask '
$answers = Lines-Like $run '^quit-answer '
Check ((Step-Count $run) -eq (Count-Steps $steps) -and $asked.Count -eq 1 -and $answers.Count -eq 1 -and $answers[0] -ceq 'quit-answer way=close quit=true') "lose: the close asked once, and Quit and lose changes quit the app ($($asked -join '; '); $($answers -join '; '))"
$dump = Get-Dump $dir
Check ($dump.Contains('Kept words.') -and -not $dump.Contains('Lost words.')) 'lose: the words saved before the failure are kept, and only the words the person chose to lose are gone'
Check ((Get-DbCheck $dir) -like 'integrity=ok*') "lose: the database is clean after quitting with failed saves ($(Get-DbCheck $dir))"
# The yes was for that quit only: the next launch saves and closes as usual.
$steps = @((Wait 'notes-new'), (Pause 500), @{ close = 'main' })
$run = Invoke-Flumen $dir (Save-Replay 'lose-again' $steps)
Check ((Step-Count $run) -eq (Count-Steps $steps) -and (Lines-Like $run '^quit-ask ').Count -eq 0) 'lose: the relaunch opened and closed without asking'
Check ((Get-Dump $dir).Contains('Kept words.')) 'lose: the relaunch still has the kept words'

$dir = Join-Path $Data 'lose-control'
$steps = @(
    (New-Note 'Save fail lose')
    (Text 'Kept words.'), (Pause 1500)
    (Text ' Lost words.'), (Pause 2500)
    @{ close = 'main' }
)
$run = Invoke-Flumen $dir (Save-Replay 'lose-control' $steps)
Check ((Lines-Like $run '^quit-ask ').Count -eq 0 -and (Get-Dump $dir).Contains('Kept words. Lost words.')) 'lose control: with saves working the same close asks nothing and keeps every word, so the loss above is the failure, not the timing'

# --- at-quit: the save the close makes first fails ---
Write-Host '==> at-quit'
$dir = Join-Path $Data 'at-quit'
$steps = @(
    (New-Note 'Save fail at quit')
    (Text 'Saved early.'), (Pause 1500)
    (FailSaves 1000), (Text ' Pending at close.'), @{ close = 'main' }
    (Wait 'quit-ask'), (Click 'quit-ask-keep'), (Pause 300)
    (FailSaves 0), (Pause 9000)
    @{ close = 'main' }
)
$run = Invoke-Flumen $dir (Save-Replay 'at-quit' $steps -gap 0)
$asked = Lines-Like $run '^quit-ask '
Check ((Step-Count $run) -eq (Count-Steps $steps) -and $asked.Count -eq 1 -and $asked[0] -ceq 'quit-ask way=close') "at-quit: a close typed straight after the failure asked, and the close after recovery did not ($($asked -join '; '))"
Check ((Get-Dump $dir).Contains('Saved early. Pending at close.')) 'at-quit: the words still in the editor at the close reached the disk once saves worked'

# --- session: what Windows asks at a shutdown ---
Write-Host '==> session'
$dir = Join-Path $Data 'session'
$steps = @(
    (New-Note 'Save fail session')
    (Text 'Session words.'), (Pause 1500)
    @{ session_end = 'main' }
    (FailSaves 1000), (Text ' More words.'), (Pause 2500)
    @{ session_end = 'main' }, (Wait 'quit-ask'), (Click 'quit-ask-keep'), (Pause 300)
    @{ session_end = 'main' }, (Wait 'quit-ask'), (Click 'quit-ask-keep'), (Pause 300)
    (FailSaves 0), (Pause 9000)
    @{ session_end = 'main' }, (Pause 300)
    @{ close = 'main' }
)
$run = Invoke-Flumen $dir (Save-Replay 'session' $steps)
$answers = Lines-Like $run '^session-end '
$asked = Lines-Like $run '^quit-ask '
Check ((Step-Count $run) -eq (Count-Steps $steps)) "session: every step ran ($(Step-Count $run) of $(Count-Steps $steps))"
Check (($answers -join ',') -ceq 'session-end allowed=true,session-end allowed=false,session-end allowed=false,session-end allowed=true') "session: allowed while saves worked, refused twice while they failed, allowed once they worked again ($($answers -join ', '))"
Check ($asked.Count -eq 2 -and @($asked | Where-Object { $_ -ceq 'quit-ask way=quit' }).Count -eq 2) "session: each refusal showed the bar, as a Quit does ($($asked -join '; '))"
Check ((Get-Dump $dir).Contains('Session words. More words.')) 'session: the words typed while saves failed reached the disk once saves worked'

# --- restore: Keep trying, then Restore and lose changes ---
Write-Host '==> restore'
$dir = Join-Path $Data 'restore'
$zip = Join-Path $Data 'restore backup.zip'
$steps = @(
    (New-Note 'Save fail restore')
    (Text 'Before backup.'), (Pause 1500)
    @{ backup = $zip }, (Pause 500)
    @{ close = 'main' }
)
$run = Invoke-Flumen $dir (Save-Replay 'restore-backup' $steps)
Check ((Step-Count $run) -eq (Count-Steps $steps) -and (Lines-Like $run '^backup spaces=').Count -eq 1 -and (Test-Path $zip)) 'restore: the backup to restore was made while saves worked'
# Each later launch types into a new note, where the caret surely is.
$steps = @(
    (New-Note 'Save fail restore two')
    (Text 'After backup.'), (Pause 1500)
    (FailSaves 1000), (Text ' While failing.'), (Pause 2500)
    @{ restore = $zip }, (Wait 'settings-restore-confirm'), (Click 'settings-restore-yes')
    (Wait 'quit-ask'), (Click 'quit-ask-keep'), (Pause 500)
    @{ close = 'main' }, (Wait 'quit-ask'), (Click 'quit-ask-keep'), (Pause 300)
    (FailSaves 0), (Pause 9000)
    @{ close = 'main' }
)
$run = Invoke-Flumen $dir (Save-Replay 'restore-keep' $steps)
$asked = Lines-Like $run '^quit-ask '
$parent = Split-Path $dir -Parent
$aside = @(Get-ChildItem $parent -Directory -Filter 'restore-before-restore-*' -ErrorAction SilentlyContinue) + @(Get-ChildItem $parent -Directory -Filter 'restore.restore-*' -ErrorAction SilentlyContinue)
Check ((Step-Count $run) -eq (Count-Steps $steps) -and ($asked -join ',') -ceq 'quit-ask way=restore,quit-ask way=close') "restore: the confirmed restore asked first, and the close after Keep trying asked again ($($asked -join '; '))"
Check ((Lines-Like $run '^restored ').Count -eq 0 -and -not (Test-Path (Join-Path $dir 'restore-pending')) -and $aside.Count -eq 0) "restore: Keep trying restored nothing: no restart, marker, staging or kept-aside folder ($($aside.Name -join ', '))"
$dump = Get-Dump $dir
Check ($dump.Contains('Before backup.') -and $dump.Contains('After backup. While failing.')) 'restore: the live data kept every word, and the ones typed while saves failed reached the disk once they worked'

$steps = @(
    (FailSaves 1000)
    (New-Note 'Save fail restore three')
    (Text 'Lost to the restore.'), (Pause 2500)
    @{ restore = $zip }, (Wait 'settings-restore-confirm'), (Click 'settings-restore-yes')
    (Wait 'quit-ask'), (Click 'quit-ask-quit')
)
$run = Invoke-Flumen $dir (Save-Replay 'restore-lose' $steps) -allowErr $lastSaveFailed -Restart
$restored = Lines-Like $run '^restored before=.+$'
$before = if ($restored.Count -eq 1 -and $restored[0] -cmatch '^restored before=(.+)$') { $Matches[1] } else { '' }
$answers = Lines-Like $run '^quit-answer '
Check ($answers.Count -eq 1 -and $answers[0] -ceq 'quit-answer way=restore quit=true' -and $before -and (Test-Path $before)) "restore: Restore and lose changes went on with the restore and named the kept-aside folder ($($restored -join '; '))"
$dump = Get-Dump $dir
Check ($dump.Contains('Before backup.') -and -not $dump.Contains('After backup.')) 'restore: the app restarted into the backup'
$kept = if ($before) { Get-Dump $before } else { '' }
Check ($kept.Contains('Before backup.') -and $kept.Contains('After backup. While failing.') -and -not $kept.Contains('Lost to the restore.')) 'restore: the kept-aside folder holds everything saved, and only the words the person chose to lose are gone'

# --- timeout: a save that doesn't finish in time asks, and a later one clears it ---
Write-Host '==> timeout'
$dir = Join-Path $Data 'timeout'
$steps = @(
    (New-Note 'Save fail timeout')
    (Text 'Quick words.'), (Pause 1500)
    # The close waits 2 seconds for the save, and the window draws
    # nothing meanwhile, so the wait for the bar starts after that.
    @{ slow_saves = 3000 }, (Text ' Slow words.'), @{ close = 'main' }, (Pause 2500)
    (Wait 'quit-ask'), (Click 'quit-ask-keep'), (Pause 300)
    @{ slow_saves = 0 }, (Pause 5000)
    @{ close = 'main' }
)
$run = Invoke-Flumen $dir (Save-Replay 'timeout' $steps -gap 0)
$asked = Lines-Like $run '^quit-ask '
Check ((Step-Count $run) -eq (Count-Steps $steps) -and ($asked -join ',') -ceq 'quit-ask way=close') "timeout: a close whose save didn't finish in time asked, and the close after saves were quick again went with no save event in between ($($asked -join '; '))"
Check ((Get-Dump $dir).Contains('Quick words. Slow words.')) 'timeout: the slow save reached the disk, and the close after it quit'

$dir = Join-Path $Data 'session-timeout'
$steps = @(
    (New-Note 'Save fail session timeout')
    (Text 'Quick words.'), (Pause 1500)
    @{ slow_saves = 3000 }, (Text ' Slow words.'), (Pause 300)
    @{ session_end = 'main' }, (Pause 4000)
    @{ slow_saves = 0 }, (Pause 4000)
    @{ session_end = 'main' }, (Pause 300)
    @{ close = 'main' }
)
$run = Invoke-Flumen $dir (Save-Replay 'session-timeout' $steps)
$answers = Lines-Like $run '^session-end '
Check ((Step-Count $run) -eq (Count-Steps $steps) -and ($answers -join ',') -ceq 'session-end allowed=false,session-end allowed=true') "timeout: a session end asked while the save was slow was refused, and allowed once it finished, with no save event in between ($($answers -join ', '))"
Check ((Get-Dump $dir).Contains('Quick words. Slow words.')) 'timeout: the words typed before the slow session end reached the disk'

# --- ime: a composition still open at the close is in the note ---
Write-Host '==> ime'
$dir = Join-Path $Data 'ime'
$steps = @(
    (New-Note 'Save fail ime')
    (Text 'Typed first. '), @{ compose = 'かな' }, (Pause 1000)
    @{ close = 'main' }
)
$run = Invoke-Flumen $dir (Save-Replay 'ime' $steps)
Check ((Step-Count $run) -eq (Count-Steps $steps) -and (Lines-Like $run '^quit-ask ').Count -eq 0 -and (Get-Dump $dir).Contains('Typed first. かな')) 'ime: a close with saves working asked nothing, and the composition the IME had not committed is in the note'

# --- held: text in the companion bar at a session end ---
Write-Host '==> held'
$dir = Join-Path $Data 'held'
$steps = @(
    @{ wait = 'float-icon'; window = 'icon' }
    @{ click = 'float-icon'; window = 'icon' }, @{ wait = 'float-field'; window = 'popup' }
    @{ text = 'Held in the companion bar'; window = 'popup' }, (Pause 500)
    @{ session_end = 'main' }, (Pause 1500)
    @{ session_end = 'main' }, (Pause 300)
    @{ quit = $true }
)
$run = Invoke-Flumen $dir (Save-Replay 'held' $steps) -Companion
$answers = Lines-Like $run '^session-end '
Check ((Step-Count $run) -eq (Count-Steps $steps) -and ($answers -join ',') -ceq 'session-end allowed=false,session-end allowed=true' -and (Lines-Like $run '^quit-ask ').Count -eq 0) "held: a session end was refused while the companion bar held text, and allowed once the app kept it, with no bar since saves worked ($($answers -join ', '))"
Check ((Get-Dump $dir).Contains('Held in the companion bar')) 'held: the text the companion bar held is in a note'

if ($script:failures -gt 0) {
    "check-save-fail failed: $($script:failures) of $($script:passes + $script:failures) checks (data kept in $Data)"
    exit 1
}
Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
"check-save-fail passed: $($script:passes) checks"
