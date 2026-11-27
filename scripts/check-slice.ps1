# Proves M5's vertical slice in the running app, from an empty folder:
# create a Pages Space, type a checklist line and a paragraph, draw a
# stroke, track the checklist line, open Tasks, add a task, link it to the
# Space with the picker, start a Pomodoro on it from its row's Focus button,
# advance 25 minutes, and check the checklist line in the Space. Then quit,
# reopen on the same timeline through --clock-offset, and find the text,
# the stroke, both tasks, the link, and the 25-minute session in dump and
# in the reports, the tracked line done on Tasks, and the session in the
# Space's Linked panel.
#   pwsh -File scripts/check-slice.ps1
# It sends no input through Windows and never takes the foreground, so it
# can run while someone else uses this PC. Both launches pass --no-activate
# and drive the window with --replay. A probe that hasn't painted fails the
# replay with exit code 3.
param(
    [string]$Exe = 'target\release\flumen.exe',
    [string]$Data = (Join-Path ([IO.Path]::GetTempPath()) 'flumen-check-slice')
)

$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
Set-Location (Split-Path $PSScriptRoot -Parent)

cargo build --release -q -p flumen -p flumen-store --bins --examples
if ($LASTEXITCODE -ne 0) { throw 'build failed' }
$exePath = (Resolve-Path $Exe).Path
$examples = Join-Path (Split-Path $exePath -Parent) 'examples'
$utf8 = [Text.UTF8Encoding]::new($false)

$script:failures = 0
$script:passes = 0
function Check([bool]$ok, [string]$what) {
    if ($ok) { "PASS $what"; $script:passes++ } else { "FAIL $what"; $script:failures++ }
}

function Get-Dump([string]$dir) {
    $dump = & "$examples\dump.exe" $dir 2>$null
    if ($LASTEXITCODE -ne 0) { throw "dump failed on $dir" }
    @($dump)
}

function Unquote([string]$s) { $s -replace '\\"', '"' -replace '\\\\', '\' }

# The lines of the reports this check reads, grouped by snapshot.
function Read-Report([string[]]$lines) {
    $tasks = [Collections.Generic.List[object]]::new()
    $timer = [Collections.Generic.List[object]]::new()
    $history = [Collections.Generic.List[object]]::new()
    $linked = [Collections.Generic.List[object]]::new()
    $ink = [Collections.Generic.List[object]]::new()
    $sounds = [Collections.Generic.List[string]]::new()
    $q = '"((?:[^"\\]|\\.)*)"'
    foreach ($line in $lines) {
        if ($line -match "^tasks snapshot=\d+ view=(\w+) rows=\d+ done-group=(\S+) ") {
            $tasks.Add([pscustomobject]@{ View = $Matches[1]; Group = $Matches[2]; Rows = [Collections.Generic.List[string]]::new() })
        } elseif ($line -match "^task-row ix=\d+ heading=(?:-|$q) title=$q done=(\w+) due=\S+ overdue=\w+ line=(\w+) read-only=\w+ links=\d+$") {
            $flags = @(if ($Matches[3] -eq 'true') { 'done' }; if ($Matches[4] -eq 'true') { 'line' }) -join '+'
            $tasks[$tasks.Count - 1].Rows.Add("$(Unquote $Matches[2]) {$flags}")
        } elseif ($line -match "^task-link row=\d+ space=$q trashed=\w+$") {
            $rows = $tasks[$tasks.Count - 1].Rows
            $rows[$rows.Count - 1] += " ($(Unquote $Matches[1]))"
        } elseif ($line -match "^timer snapshot=\d+ state=(\w+) mode=(\w+) phase=(\S+) shown=(\S+) title=$q task=(?:-|$q) spaces=\d+ cycle=(\d+) unix-ms=\d+$") {
            $timer.Add("$($Matches[1])/$($Matches[3]) $($Matches[4]) [$(if ($Matches[6]) { Unquote $Matches[6] })]")
        } elseif ($line -match '^history snapshot=') {
            $history.Add([Collections.Generic.List[string]]::new())
        } elseif ($line -match "^history-row ix=\d+ day=\d+ time=\S+ focused=$q worked-ms=(\d+) mode=(\w+) ending=(\w+) task=(?:-|$q) links=\d+$") {
            $history[$history.Count - 1].Add("$(Unquote $Matches[1]) $($Matches[2])ms $($Matches[3]) $($Matches[4]) $(Unquote $Matches[5])")
        } elseif ($line -match "^history-link row=\d+ space=$q trashed=\w+$") {
            $rows = $history[$history.Count - 1]
            $rows[$rows.Count - 1] += " ($(Unquote $Matches[1]))"
        } elseif ($line -match "^linked snapshot=\d+ space=$q count=(\d+) open=(\w+) unix-ms=\d+$") {
            $linked.Add([pscustomobject]@{ Space = Unquote $Matches[1]; Count = [int]$Matches[2]; Open = $Matches[3] -eq 'true'; Rows = [Collections.Generic.List[string]]::new() })
        } elseif ($line -match "^linked-task ix=\d+ title=$q done=(\w+)$") {
            $linked[$linked.Count - 1].Rows.Add("task $(Unquote $Matches[1])$(if ($Matches[2] -eq 'true') { '+' })")
        } elseif ($line -match "^linked-session ix=\d+ when=$q focused=$q mode=(\w+) task=(?:-|$q)$") {
            $linked[$linked.Count - 1].Rows.Add("session $(Unquote $Matches[2]) $($Matches[3]) $(Unquote $Matches[4])")
        } elseif ($line -match '^ink snapshot=\d+ strokes=(\d+)$') {
            $ink.Add([int]$Matches[1])
        } elseif ($line -match '^sound verb=(\w+) ') {
            $sounds.Add($Matches[1])
        }
    }
    [pscustomobject]@{
        Tasks = $tasks.ToArray(); Timer = $timer.ToArray(); History = $history.ToArray(); Linked = $linked.ToArray()
        Ink = $ink.ToArray(); Sounds = $sounds.ToArray()
        Steps = @($lines | Where-Object { $_ -like 'replay step=*' })
        Offset = [long](@($lines | Where-Object { $_ -like 'clock-offset=*' }) -join '' -replace 'clock-offset=', '')
    }
}

function Save-Replay([string]$name, [object[]]$steps, [int]$gap = 120, [int]$quitAfter = 300) {
    $t = 0
    $timed = foreach ($s in $steps) {
        if ($s.Contains('pause')) { $t += $s.pause; continue }
        $s.at = $t; $t += $gap; $s
    }
    $timed = @($timed) + @{ at = $t - $gap + $quitAfter; quit = $true }
    $path = Join-Path $Data "$name.json"
    [IO.File]::WriteAllText($path, (ConvertTo-Json -InputObject @($timed) -Depth 6 -Compress), $utf8)
    $path
}

function Invoke-Flumen([string]$dir, [string]$replay, [string[]]$Extra = @()) {
    $psi = [Diagnostics.ProcessStartInfo]::new($exePath)
    # The notes bar starts folded since M19a. These replays click its rows, so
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
    Read-Report @($stdout.Result -split "`r?`n" | Where-Object { $_ })
}

function Click([string]$probe, [int]$nth = 0) { @{ click = $probe; nth = $nth; clicks = 1 } }
function Hover([string]$probe, [int]$nth = 0) { @{ hover = $probe; nth = $nth } }
function Wait([string]$probe, [int]$nth = 0) { @{ wait = $probe; nth = $nth } }
function Key([string]$key) { @{ key = $key } }
function Text([string]$text) { @{ text = $text } }
function Pause([int]$ms) { @{ pause = $ms } }
# The editor's own pointer steps at a character, 13 units down its first
# row; a checklist line's box sits 17 units left of its text.
function At-Char([int]$block, [int]$offset, [double]$dx = 0, [double]$dy = 13) { [ordered]@{ block = $block; offset = $offset; dx = $dx; dy = $dy } }
function Press([int]$block, [int]$offset, [double]$dx = 0) { @{ down = (At-Char $block $offset $dx) }, @{ up = (At-Char $block $offset $dx) } }

Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $Data | Out-Null
$dir = Join-Path $Data 'slice'

$steps = @(
    Click 'notes-new'; Wait 'new-pages'; Click 'new-pages'; Wait 'note-name'
    Key 'f2'; Text 'Trip'; Pause 300; Key 'enter'; Pause 300
    Text '[] Pack the tent'; Key 'enter'; Key 'backspace'; Text 'The lake is an hour from the station.'
    Key 'ctrl-d'
    @{ down = (At-Char 1 4 0 4) }; @{ move = (At-Char 1 8 0 22) }; @{ move = (At-Char 1 12 0 4) }; @{ move = (At-Char 1 16 0 22) }; @{ up = (At-Char 1 20 0 4) }
    Key 'escape'
    Press 0 4; Key 'ctrl-shift-enter'; Wait 'line-mark' 0
    Key 'ctrl-4'; Wait 'tasks-add'; Click 'tasks-add'; Text 'Book the campsite'; Key 'enter'; Wait 'task-row' 1
    Hover 'task-row' 1; Wait 'task-more' 1; Click 'task-more' 1; Wait 'task-menu-link'; Click 'task-menu-link'; Wait 'picker-field'; Text 'trip'; Key 'enter'; Key 'escape'
    Hover 'task-row' 1; Wait 'task-focus' 1; Click 'task-focus' 1; Wait 'focus-pause'; Pause 1200
    @{ advance = '25m' }; Wait 'focus-next'; Pause 300
    # The task links Trip, so its session hides the other tabs and Trip is tab 0.
    Click 'tab' 0; Wait 'note-name'; Press 0 0 -17; Pause 200
    Key 'ctrl-4'; Wait 'tasks-add'; Click 'tasks-view' 2; Wait 'tasks-done'; Click 'tasks-done'; Wait 'task-row' 1; Pause 200
)
$first = Invoke-Flumen $dir (Save-Replay 'first' $steps)
Check ($first.Steps.Count -eq @($steps | Where-Object { -not $_.Contains('pause') }).Count + 1) "the first replay ran all its steps and quit ($($first.Steps.Count) step lines)"
$started = @($first.Timer | Where-Object { $_ -like 'running/focus 25:00 *' })[0]
Check ($started -ceq 'running/focus 25:00 [Book the campsite]') "the row's Focus button starts a Pomodoro on its task ($started)"
Check ($first.Timer[-1] -ceq 'waiting/short 05:00 [Book the campsite]') "25 minutes later the interval has ended and waits for the short break ($($first.Timer[-1]))"
Check (($first.Sounds -join ',') -eq 'tick') "the end sounds the chime once ($($first.Sounds -join ','))"
$session = $first.History[-1]
Check (($session -join ' | ') -ceq '25 min 1500000ms pomodoro completed Book the campsite (Trip)') "the history shows the completed 25-minute session with its task and Space ($($session -join ' | '))"

$live = @($first.Tasks | Where-Object { $_.View -eq 'all' -and $_.Group -like 'open:*' })[-1]
Check ($live -and ($live.Rows -join ' | ') -ceq 'Book the campsite {} (Trip) | Pack the tent {done+line} (Trip)') "before any restart, the line checked in the Space shows its task done on Tasks ($(if ($live) { $live.Rows -join ' | ' }))"
$between = @(Get-Dump $dir | Where-Object { $_ -like 'task *"Pack the tent"*' })
Check (($between -join '') -ceq 'task done "Pack the tent" due - line joined "Trip" links ["Trip"]') "the first launch saved the tracked task done, before a second launch could repair it ($($between -join ''))"

$offset = $first.Offset
Check ($offset -ge 1500000) "the first launch printed its clock offset ($offset)"
$steps = @(
    Key 'ctrl-4'; Wait 'tasks-add'; Click 'tasks-view' 2; Wait 'tasks-done'; Click 'tasks-done'; Wait 'task-row' 1; Pause 200
    # The empty scratch note went as the first launch quit, so Trip is tab 0.
    Click 'tab' 0; Wait 'space-linked'; Click 'space-linked'; Wait 'linked-session' 0; Pause 200
    # The history sits under the card until the History line scrolls to it.
    Key 'ctrl-3'; Wait 'focus-history'; Click 'focus-history'; Wait 'history-row' 0; Pause 300
)
$again = Invoke-Flumen $dir (Save-Replay 'again' $steps) @('--clock-offset', "$offset", '--report-ink')
Check ($again.Steps.Count -eq @($steps | Where-Object { -not $_.Contains('pause') }).Count + 1) "the second launch, on the first one's timeline, ran all its steps and quit ($($again.Steps.Count) step lines)"
$all = @($again.Tasks | Where-Object { $_.View -eq 'all' -and $_.Group -like 'open:*' })[-1]
Check ($all -and ($all.Rows -join ' | ') -ceq 'Book the campsite {} (Trip) | Pack the tent {done+line} (Trip)') "after the restart Tasks lists the typed task linked to the Space, and the tracked line, checked in the Space, done in the Done group ($($all.Rows -join ' | '))"
$panel = @($again.Linked | Where-Object { $_.Open })[-1]
Check ($panel -and $panel.Space -eq 'Trip' -and $panel.Count -eq 3 -and ($panel.Rows -join ' | ') -ceq 'task Pack the tent+ | task Book the campsite | session 25 min pomodoro Book the campsite') "the Space's Linked panel counts and lists both tasks and the session ($(if ($panel) { "$($panel.Count): $($panel.Rows -join ' | ')" }))"
Check (($again.History[-1] -join ' | ') -ceq '25 min 1500000ms pomodoro completed Book the campsite (Trip)') "the Focus history still shows the 25-minute session ($($again.History[-1] -join ' | '))"
Check ($again.Timer[0] -ceq 'waiting/short 05:00 [Book the campsite]' -and $again.Sounds.Count -eq 0) "the timer reopens waiting for the break, with no chime ($($again.Timer[0]))"
Check ($again.Ink.Count -ge 1 -and $again.Ink[-1] -eq 1) "the Space reopens with its one stroke ($($again.Ink -join ','))"

$dump = Get-Dump $dir
"dump:"; $dump | ForEach-Object { "  $_" }
$expected = @(
    'space "Trip"'
    'done [] "Pack the tent"'
    'p [] "The lake is an hour from the station."'
)
Check ((@($dump | Where-Object { $_ -like 'space *' -or $_ -match '^(done|check|p) ' }) -join "`n") -ceq ($expected -join "`n")) 'the file holds the Space with its checked line and its paragraph'
$strokes = @($dump | Where-Object { $_ -like 'stroke *' })
Check ($strokes.Count -eq 1 -and $strokes[0] -match '^stroke \d+ text 1 \d+ ') "the file holds the stroke, anchored in the paragraph ($($strokes -join ' / '))"
Check ((@($dump | Where-Object { $_ -like 'task *' }) -join "`n") -ceq (@(
            'task done "Pack the tent" due - line joined "Trip" links ["Trip"]'
            'task open "Book the campsite" due - line - links ["Trip"]') -join "`n")) 'the file holds the tracked task done and the typed task, both linked to the Space'
Check ((@($dump | Where-Object { $_ -like 'session *' }) -join "`n") -ceq 'session pomodoro completed 1500000ms task "Book the campsite" links ["Trip"]') 'the file holds the completed 25-minute session with its task and Space'
$db = & "$examples\check_db.exe" $dir
Check ($db -eq 'integrity=ok foreign-key-problems=0 task-problems=0') "the database is clean ($db)"

if ($script:failures -gt 0) { "check-slice failed: $script:failures of $($script:passes + $script:failures) checks"; exit 1 }
"check-slice passed: $script:passes checks"
