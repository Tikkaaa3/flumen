# The smoke check of focus sessions, in the running app, on the main path. Two
# tasks estimated at 25 and 15 minutes, with 10 minutes worked on the first,
# start a Countdown at 30:00. Start hides the other tabs and shows the session's
# note. The notes bar, the search, and the new tab page each refuse another note
# and offer Add to this session, and a scratch note joins the session. A restart
# comes back to the session, the countdown reaches zero and waits, and ending it
# brings the earlier tabs back with the scratch note beside them. The session's
# time is split evenly between its two tasks, and a session with no notes leaves
# the tabs alone. A session whose only tab is closed shows Home.
#   pwsh -File scripts/check-sessions.ps1
# It sends no input through Windows and never takes the foreground. Every
# launch passes --no-activate and --no-companion, drives the window with
# --replay, and reads what happened from --report-focus and the dump.
param(
    [string]$Exe = 'target\release\flumen.exe',
    [string]$Data = (Join-Path ([IO.Path]::GetTempPath()) 'flumen-check-sessions')
)

$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)
. "$PSScriptRoot\notes-bar.ps1"

cargo build --release -q -p flumen -p flumen-store --bins --examples
if ($LASTEXITCODE -ne 0) { throw 'build failed' }
$exePath = (Resolve-Path $Exe).Path
$examples = Join-Path (Split-Path $exePath -Parent) 'examples'
$utf8 = [Text.UTF8Encoding]::new($false)
[Console]::OutputEncoding = $utf8

$script:failures = 0
$script:passes = 0
function Check([bool]$ok, [string]$what) {
    if ($ok) { "PASS $what"; $script:passes++ } else { "FAIL $what"; $script:failures++ }
}

$q = '"((?:[^"\\]|\\.)*)"'
function Unquote([string]$s) { $s -replace '\\"', '"' -replace '\\\\', '\' }
# The names in a list the report printed as "a","b".
function Names([string]$list) { @([regex]::Matches($list, $q) | ForEach-Object { Unquote $_.Groups[1].Value }) }

# What the report said, in order.
function Read-Report([string[]]$lines) {
    $timer = [Collections.Generic.List[object]]::new()
    $faces = [Collections.Generic.List[object]]::new()
    $tabs = [Collections.Generic.List[object]]::new()
    $sessions = [Collections.Generic.List[object]]::new()
    $sounds = 0
    foreach ($line in $lines) {
        if ($line -match "^timer snapshot=\d+ state=(\w+) mode=(\w+) phase=\S+ shown=(\S+) title=$q task=(?:-|$q) spaces=\d+ cycle=\d+ ends=\S+ clock=\d+ unix-ms=\d+$") {
            $timer.Add([pscustomobject]@{ State = $Matches[1]; Mode = $Matches[2]; Shown = $Matches[3]; Title = Unquote $Matches[4]; Task = Unquote $Matches[5]; Picks = [Collections.Generic.List[string]]::new() })
        } elseif ($line -match "^timer-pick space=$q$") {
            $timer[$timer.Count - 1].Picks.Add((Unquote $Matches[1]))
        } elseif ($line -match '^focus-face snapshot=\d+ state=(\w+) shown=(\S+) unix-ms=\d+$') {
            $faces.Add([pscustomobject]@{ State = $Matches[1]; Shown = $Matches[2] })
        } elseif ($line -match "^tabs snapshot=\d+ view=(\S+) tabs=\[(.*)\] active=(\d+) side=(?:-|$q) keys=\w+ bar=\w+ unix-ms=\d+$") {
            $tabs.Add([pscustomobject]@{ View = $Matches[1]; Tabs = @(Names $Matches[2]); Active = [int]$Matches[3]; Side = Unquote $Matches[4] })
        } elseif ($line -match "^session snapshot=\d+ run=(\w+) hidden=\[(.*)\] blocked=(?:-|$q) unix-ms=\d+$") {
            $sessions.Add([pscustomobject]@{ Run = $Matches[1]; Hidden = @(Names $Matches[2]); Blocked = Unquote $Matches[3] })
        } elseif ($line -like 'sound verb=*') {
            $sounds++
        }
    }
    $offset = @($lines | Where-Object { $_ -like 'clock-offset=*' }) -join '' -replace 'clock-offset=', ''
    [pscustomobject]@{ Timer = $timer.ToArray(); Faces = $faces.ToArray(); Tabs = $tabs.ToArray(); Sessions = $sessions.ToArray(); Sounds = $sounds; Offset = [long]$offset }
}

function Save-Replay([string]$name, [object[]]$steps) {
    $t = 0
    $timed = foreach ($s in $steps) {
        if ($s.Contains('pause')) { $t += $s.pause; continue }
        $s.at = $t; $t += 120; $s
    }
    $timed = @($timed) + @{ at = $t + 300; quit = $true }
    $path = Join-Path $Data "$name.json"
    [IO.File]::WriteAllText($path, (ConvertTo-Json -InputObject @($timed) -Depth 6 -Compress), $utf8)
    Save-NoteRows $path $timed
    $path
}

# Launches with a replay that ends in quit and returns the parsed report.
function Invoke-Flumen([string]$dir, [string]$replay, [string[]]$Extra = @()) {
    $psi = [Diagnostics.ProcessStartInfo]::new($exePath)
    # The notes bar starts folded. These replays click its rows, so
    # each launch starts as someone who left it open, keeping the saved tabs.
    $barFile = Join-Path $dir 'tabs.json'
    & { New-Item -ItemType Directory -Force $dir | Out-Null
        $saved = if (Test-Path $barFile) { Get-Content -Raw $barFile | ConvertFrom-Json -AsHashtable } else { @{} }
        $saved['notes_bar'] = $true
        [IO.File]::WriteAllText($barFile, (ConvertTo-Json $saved -Depth 10 -Compress)) }
    foreach ($a in @('--no-companion', '--data-dir', $dir, '--no-activate', '--replay', $replay, '--report-focus') + $Extra) { $psi.ArgumentList.Add($a) }
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.StandardOutputEncoding = $utf8
    $psi.UseShellExecute = $false
    $p = [Diagnostics.Process]::Start($psi)
    $stdout = $p.StandardOutput.ReadToEndAsync()
    $stderr = $p.StandardError.ReadToEndAsync()
    try {
        if (-not $p.WaitForExit(120000)) { throw "flumen did not quit after $replay" }
    } finally {
        if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
    }
    if ($p.ExitCode -ne 0 -or $stderr.Result.Trim()) { throw "flumen exited $($p.ExitCode) after ${replay}: $($stderr.Result)" }
    $lines = @($stdout.Result -split "`r?`n" | Where-Object { $_ })
    Assert-NoteRows $replay $lines
    Read-Report $lines
}

function Click([string]$probe, [int]$nth = 0) { @{ click = $probe; nth = $nth; clicks = 1 } }
function Hover([string]$probe, [int]$nth = 0) { @{ hover = $probe; nth = $nth } }
function Wait([string]$probe, [int]$nth = 0) { @{ wait = $probe; nth = $nth } }
function Key([string]$key) { @{ key = $key } }
function Text([string]$text) { @{ text = $text } }
function Pause([int]$ms) { @{ pause = $ms } }
function Advance([string]$by) { @{ advance = $by } }
function Add([string]$title) { (Click 'tasks-add'), (Text $title), (Key 'enter') }
function Estimate([int]$row, [string]$time) {
    (Wait 'task-title' $row), @{ click = 'task-title'; nth = $row; clicks = 1; button = 'right' }, (Wait 'task-menu-estimate'), (Click 'task-menu-estimate')
    (Wait 'estimate-field'), (Text $time), (Key 'enter'), (Wait 'task-estimate' $row)
}
# Searches for a note and tries to open the first answer.
function Search-Open([string]$text) { (Key 'ctrl-k'), (Wait 'search-field'), (Text $text), (Pause 600), (Key 'enter') }

Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $Data | Out-Null
$dir = Join-Path $Data 'work'
$seeded = & "$examples\seed.exe" $dir 3
if ($LASTEXITCODE -ne 0) { throw 'seeding failed' }
"seed: $seeded"

$steps = @(
    # Two tabs from before the session.
    Note-Row wait 'Seeded Space 1' 2; Note-Row click 'Seeded Space 3' 0; Wait 'note-name'; Note-Row click 'Seeded Space 1' 2; Pause 400

    # Two tasks, 10 minutes worked on the first, and a note linked to it.
    Key 'ctrl-4'; Wait 'tasks-add'; Click 'tasks-view' 2; Wait 'tasks-add'
    Add 'Alpha'; Add 'Beta'; Wait 'task-check' 1
    Estimate 0 '25m'; Estimate 1 '20m'
    Click 'task-title' 0; Wait 'task-focus'; Click 'task-focus'; Wait 'focus-stop'
    Advance '10m'; Click 'focus-stop'; Wait 'focus-start'
    Key 'ctrl-4'; Wait 'task-row' 0; Wait 'task-title' 0; @{ click = 'task-title'; nth = 0; clicks = 1; button = 'right' }; Wait 'task-menu-link'; Click 'task-menu-link'
    Wait 'picker-field'; Text 'space 1'; Key 'enter'; Key 'escape'; Pause 300

    # 1. Countdown starts from the time left on the picked task. The first is
    # still picked from the session that worked on it; choosing the second
    # takes its place, and the first is chosen again.
    Key 'ctrl-3'; Wait 'focus-gear'; Click 'focus-mode' 2; Pause 500
    Click 'focus-task'; Wait 'task-picker-field'; Text 'beta'; Key 'enter'; Wait 'focus-start'; Pause 500
    Click 'focus-task'; Wait 'task-picker-field'; Text 'alpha'; Key 'enter'; Wait 'focus-start'; Pause 500

    # 2. The time can still change before Start.
    Click 'focus-time-more'; Pause 300; Click 'focus-time-less'; Pause 300

    # 3. Start hides the other tabs. The picked task's note joins the session
    # and the Focus page stays.
    Click 'focus-start'; Wait 'focus-stop'; Pause 500

    # 4. Notes on the rail shows the session's note. The notes bar offers Add
    # to this session, which opens the note.
    Click 'rail' 1; Wait 'session-timer'; Pause 300; Note-Row wait 'Seeded Space 2' 1; Note-Row click 'Seeded Space 2' 1; Wait 'session-blocked'; Pause 300
    Click 'session-add'; Pause 500

    # 5. The search refuses another note too.
    Search-Open 'space 3'; Wait 'session-blocked'; Pause 300; Click 'session-dismiss'; Pause 300

    # 6. So does the new tab page.
    Key 'ctrl-t'; Wait 'new-tab-space'; Click 'new-tab-space'; Wait 'session-blocked'; Pause 300
    Click 'session-dismiss'; Pause 300

    # 7. Scratch still works, and the note joins the session.
    Key 'ctrl-n'; Pause 600; Text 'Session scratch'; Pause 900

    # 8. The small timer opens the Focus page.
    Click 'session-timer'; Wait 'focus-stop'; Pause 400
)
$run = Invoke-Flumen $dir (Save-Replay 'main' $steps)

$counted = @($run.Faces | Where-Object { $_.State -eq 'idle' -and $_.Shown -eq '15:00' })
Check ($counted.Count -ge 2) "Countdown starts at 15:00 from 25 minutes with 10 worked, each time the task is picked ($(@($run.Faces | Where-Object State -eq 'idle' | ForEach-Object Shown | Select-Object -Unique) -join ', '))"
Check (@($run.Faces | Where-Object { $_.State -eq 'idle' -and $_.Shown -eq '20:00' }).Count -ge 1) 'choosing another task takes the first one''s place and counts from its own time'
Check (@($run.Faces | Where-Object { $_.State -eq 'idle' -and $_.Shown -eq '16:00' }).Count -ge 1) 'the time can still be changed before Start'
$started = @($run.Timer | Where-Object { $_.State -eq 'running' -and $_.Mode -eq 'countdown' })[0]
Check ($started -and $started.Shown -eq '15:00') "the countdown runs from 15:00 ($($started.Shown))"
Check ($started -and $started.Picks -contains 'Seeded Space 1') "the note linked to the picked task joins the session ($($started.Picks -join ', '))"

$first = @($run.Sessions | Where-Object Run -eq 'restricted')[0]
Check ($first -and $first.Hidden.Count -ge 2) "Start hides the earlier tabs ($($first.Hidden -join ', '))"
$ix = [array]::IndexOf(@($run.Tabs | ForEach-Object { $_.Tabs.Count }), 2)
$stayed = @($run.Tabs[$ix..($run.Tabs.Count - 1)] | Where-Object { $_.Tabs.Count -eq 1 })[0]
Check ($stayed -and $stayed.View -eq 'focus') "a picked task's note joins without leaving the Focus page ($($stayed.View))"
$shown = @($run.Tabs | Where-Object { $_.View -eq 'note' -and $_.Tabs.Count -eq 1 -and $_.Tabs[0] -eq 'Seeded Space 1' })
Check ($shown.Count -ge 1) 'the session shows only its note, in a tab'

$blocked = @($run.Sessions | Where-Object Blocked | ForEach-Object Blocked | Select-Object -Unique)
Check ($blocked.Count -ge 1 -and $blocked[0] -ceq 'Focus: Seeded Space 1. End the session to open other notes.') "the message says what the session is on ($($blocked[0]))"
Check ($blocked.Count -ge 2 -and $blocked[1] -ceq 'Focus: Seeded Space 1, Seeded Space 2. End the session to open other notes.') "Add to this session adds the note, and the search and the new tab page are refused ($($blocked -join ' / '))"
$added = @($run.Tabs | Where-Object { $_.Tabs -contains 'Seeded Space 2' -and $_.Tabs -notcontains 'Seeded Space 3' })
Check ($added.Count -ge 1) 'Add to this session opens the note as a tab'
$during = @($run.Tabs[([array]::IndexOf($run.Tabs, $shown[0]))..($run.Tabs.Count - 1)])
Check (@($during | Where-Object { $_.Tabs -contains 'Seeded Space 3' }).Count -eq 0) 'the refused note never opens during the session'
$scratched = $run.Timer[-1]
Check ($scratched.Picks -contains 'Session scratch') "a scratch note made during the session joins it ($($scratched.Picks -join ', '))"
Check ($run.Tabs[-1].View -eq 'focus') 'a click on the small timer opens the Focus page'

# 9. Quitting and starting again comes back to the session, still restricted.
$earlier = $first.Hidden
$steps = @(
    Wait 'focus-stop'; Pause 400
    Search-Open 'space 3'; Wait 'session-blocked'; Pause 300; Click 'session-dismiss'; Pause 300
    Key 'ctrl-3'; Wait 'focus-stop'; Pause 300

    # 10. The countdown reaches zero and waits for the session to be ended.
    Advance '31m'; Pause 1500
    Search-Open 'space 3'; Wait 'session-blocked'; Pause 300; Click 'session-dismiss'; Pause 300
    Key 'ctrl-3'; Wait 'focus-stop'; Pause 300

    # 11. Ending it brings the earlier tabs back.
    Click 'focus-stop'; Wait 'focus-start'; Pause 800
)
$again = Invoke-Flumen $dir (Save-Replay 'again' $steps) -Extra @('--clock-offset', "$($run.Offset)")
Check ($again.Sessions[0].Run -eq 'restricted' -and ($again.Sessions[0].Hidden -join ',') -ceq ($earlier -join ',')) "after a restart the session is on and the earlier tabs are still hidden ($($again.Sessions[0].Hidden -join ', '))"
Check (@($again.Sessions | Where-Object Blocked).Count -ge 1) 'after a restart other notes are still refused'
$finished = @($again.Timer | Where-Object State -eq 'finished')
Check ($finished.Count -ge 1 -and $finished[0].Shown -eq '00:00' -and $finished[0].Title -ceq "Time$([char]0x2019)s up $([char]0xb7) Flumen") "the countdown reaches zero and waits ($($finished[0].Title))"
Check ($again.Sounds -eq 1) "the chime sounds once ($($again.Sounds))"
$waiting = @($again.Sessions | Where-Object { $_.Run -eq 'restricted' -and $_.Blocked })
Check ($waiting.Count -ge 2) 'the tabs stay restricted while it waits to be ended'
$ended = $again.Sessions[-1]
Check ($ended.Run -eq 'none' -and $ended.Hidden.Count -eq 0 -and -not $ended.Blocked) 'ending the session lifts the rule'
$back = $again.Tabs[-1]
$expected = @($earlier) + 'Session scratch'
Check (($back.Tabs -join ',') -ceq ($expected -join ',')) "the earlier tabs come back, with the scratch note beside them ($($back.Tabs -join ', '))"

$dump = @(& "$examples\dump.exe" $dir 2>$null)
if ($LASTEXITCODE -ne 0) { throw 'dump failed' }
$sessions = @($dump | Where-Object { $_ -like 'session *' })
"sessions:"; $sessions | ForEach-Object { "  $_" }
Check (@($sessions | Where-Object { $_ -match '^session countdown completed 900000ms task "Alpha" links \[' }).Count -eq 1) 'the 15-minute session adds its time to the picked task'
Check (@($sessions | Where-Object { $_ -match '^session pomodoro stopped \d+ms task "Alpha" links \[\]$' }).Count -eq 1) 'the earlier one-task session keeps its time'
$db = & "$examples\check_db.exe" $dir
Check ($db -eq 'integrity=ok foreign-key-problems=0 task-problems=0') "the database is clean ($db)"

# 12. A session with no notes and no mode hides nothing and refuses nothing.
$plainDir = Join-Path $Data 'plain'
$seeded = & "$examples\seed.exe" $plainDir 3
if ($LASTEXITCODE -ne 0) { throw 'seeding failed' }
$steps = @(
    Note-Row wait 'Seeded Space 1' 2; Key 'ctrl-4'; Wait 'tasks-add'; Add 'Gamma'; Pause 200
    Key 'ctrl-3'; Wait 'focus-gear'; Pause 200
    Click 'focus-task'; Wait 'task-picker-field'; Text 'gamma'; Key 'enter'; Pause 200; Key 'escape'; Pause 300
    Click 'focus-mode' 0; Pause 300
    Click 'focus-start'; Wait 'focus-stop'; Pause 400
    Search-Open 'space 3'; Wait 'session-timer'; Pause 600
    Click 'session-timer'; Wait 'focus-stop'; Click 'focus-stop'; Wait 'focus-start'; Pause 300
)
$plain = Invoke-Flumen $plainDir (Save-Replay 'plain' $steps)
Check (@($plain.Sessions | Where-Object Run -eq 'open').Count -ge 1 -and @($plain.Sessions | Where-Object Run -eq 'restricted').Count -eq 0) 'a session with no notes restricts nothing'
Check (@($plain.Sessions | Where-Object { $_.Hidden.Count -gt 0 -or $_.Blocked }).Count -eq 0) 'it hides no tab and refuses no note'
Check (@($plain.Tabs | Where-Object { $_.Tabs -contains 'Seeded Space 3' }).Count -ge 1) 'another note opens during it'
$noMode = @($plain.Timer | Where-Object { $_.State -eq 'running' })[0]
Check ($noMode -and $noMode.Mode -eq 'stopwatch' -and $noMode.Shown -eq '00:00') "with no mode picked the session counts up ($($noMode.Mode) $($noMode.Shown))"

# 13. A note picked on the Focus page opens as the session starts.
$pickedDir = Join-Path $Data 'picked'
$seeded = & "$examples\seed.exe" $pickedDir 3
if ($LASTEXITCODE -ne 0) { throw 'seeding failed' }
$steps = @(
    Note-Row wait 'Seeded Space 1' 2; Note-Row click 'Seeded Space 3' 0; Wait 'note-name'; Pause 300
    Key 'ctrl-3'; Wait 'focus-spaces'; Click 'focus-spaces'; Wait 'picker-field'; Text 'space 1'; Key 'enter'
    Wait 'focus-space-clear' 0; Pause 300
    Click 'focus-start'; Wait 'session-timer'; Pause 500
)
$picked = Invoke-Flumen $pickedDir (Save-Replay 'picked' $steps)
$first = @($picked.Sessions | Where-Object Run -eq 'restricted')[0]
Check ($first -and $first.Hidden.Count -ge 1) "a session on a picked note hides the other tabs ($($first.Hidden -join ', '))"
$last = $picked.Tabs[-1]
Check ($last.View -eq 'note' -and $last.Tabs.Count -eq 1 -and $last.Tabs[0] -eq 'Seeded Space 1') "Start opens the picked note, in its only tab ($($last.View): $($last.Tabs -join ', '))"

# 14. The session's only tab closed leaves Home, where its note opens again and
# another is still refused, and ending the session brings the earlier tab back.
$steps = @(
    Wait 'session-timer'; Pause 300; Key 'ctrl-w'; Wait 'home-content'; Pause 300
    Note-Row click 'Seeded Space 2' 1; Wait 'session-blocked'; Pause 300; Click 'session-dismiss'; Pause 200
    Note-Row click 'Seeded Space 1' 2; Wait 'note-name'; Pause 300; Click 'tab-close'; Wait 'home-content'; Pause 300
    Click 'session-timer'; Wait 'focus-stop'; Click 'focus-stop'; Wait 'focus-start'; Pause 300; Key 'ctrl-2'; Wait 'note-name'; Pause 400
)
$homeward = Invoke-Flumen $pickedDir (Save-Replay 'homeward' $steps) -Extra @('--clock-offset', "$($picked.Offset)")
$trail = [Collections.Generic.List[string]]::new()
foreach ($s in $homeward.Tabs) { $st = "$($s.View) [$($s.Tabs -join ', ')]"; if ($trail.Count -eq 0 -or $trail[-1] -cne $st) { $trail.Add($st) } }
$want = 'note [Seeded Space 1]', 'home []', 'note [Seeded Space 1]', 'home []', 'focus []', 'focus [Seeded Space 3]', 'note [Seeded Space 3]'
Check (($trail -join ' / ') -ceq ($want -join ' / ')) "a session whose tabs are all closed shows Home, and ending it brings the earlier tab back ($($trail -join ' / '))"
Check (@($homeward.Sessions | Where-Object Blocked).Count -ge 1) 'on Home a session still refuses another note'

if ($script:failures -gt 0) { "check-sessions failed: $script:failures of $($script:passes + $script:failures) checks"; exit 1 }
Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
"check-sessions passed: $script:passes checks"
