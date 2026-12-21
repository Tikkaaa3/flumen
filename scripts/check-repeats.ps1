# Proves task estimates and repeats in the running app. It sets an estimate
# and sees the time worked on the row, adds a repeat, checks the task and sees
# the next date with the completion in Done, takes the check back, sees the
# faded times in Upcoming, skips, changes the repeat, ends it, sees a repeat
# refused on a task joined to a line and on one with no date, and compares
# everything after a restart.
#   pwsh -File scripts/check-repeats.ps1
# It sends no input through Windows and never takes the foreground. Every
# launch passes --no-activate and drives the window with --replay.
param(
    [string]$Exe = 'target\release\flumen.exe',
    [string]$Data = (Join-Path ([IO.Path]::GetTempPath()) 'flumen-check-repeats')
)

$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)
. "$PSScriptRoot\notes-bar.ps1"

cargo build --release -q -p flumen -p flumen-store --bins --examples
if ($LASTEXITCODE -ne 0) { throw 'build failed' }
$exePath = (Resolve-Path $Exe).Path
$examples = Join-Path (Split-Path $exePath -Parent) 'examples'
$invariant = [Globalization.CultureInfo]::InvariantCulture
$utf8 = [Text.UTF8Encoding]::new($false)

$script:failures = 0
$script:passes = 0
function Check([bool]$ok, [string]$what) {
    if ($ok) { "PASS $what"; $script:passes++ } else { "FAIL $what"; $script:failures++ }
}

$today = [DateTime]::Now.Date
function Day([int]$offset) { $today.AddDays($offset).ToString('yyyy-MM-dd', $invariant) }

function Unquote([string]$s) { $s -replace '\\"', '"' -replace '\\\\', '\' }

# Each snapshot of the Tasks page, with what the rows, faded times, and
# completions under it said.
function Read-Report([string[]]$lines) {
    $snapshots = [Collections.Generic.List[object]]::new()
    $q = '"((?:[^"\\]|\\.)*)"'
    foreach ($line in $lines) {
        if ($line -match '^tasks snapshot=\d+ view=(\w+) rows=(\d+) done-group=(\S+) undo=(\S.*?) highlight=') {
            $snapshots.Add([pscustomobject]@{
                    View = $Matches[1]; Group = $Matches[3]; Undo = $Matches[4]; Refused = $null
                    Rows = [Collections.Generic.List[object]]::new()
                    Faded = [Collections.Generic.List[object]]::new()
                    Completions = [Collections.Generic.List[object]]::new()
                })
        } elseif ($line -match "^task-row ix=\d+ heading=\S+ title=$q done=(\w+) due=(\S+) overdue=\w+ line=(\w+) ") {
            $snapshots[-1].Rows.Add([pscustomobject]@{
                    Title = Unquote $Matches[1]; Done = $Matches[2] -eq 'true'; Due = $Matches[3]
                    Line = $Matches[4] -eq 'true'; Estimate = $null; Repeat = $null
                })
        } elseif ($line -match "^task-plan row=(\d+) estimate=(?:-|$q) repeat=(?:-|$q)$") {
            $row = $snapshots[-1].Rows[[int]$Matches[1]]
            $row.Estimate = $Matches[2]; $row.Repeat = $Matches[3]
        } elseif ($line -match "^task-faded ix=\d+ heading=(?:-|$q) title=$q day=(\S+)$") {
            $snapshots[-1].Faded.Add([pscustomobject]@{ Title = Unquote $Matches[2]; Day = $Matches[3] })
        } elseif ($line -match "^task-completion ix=\d+ title=$q day=(\S+) undoable=(\w+)$") {
            $snapshots[-1].Completions.Add([pscustomobject]@{ Title = Unquote $Matches[1]; Day = $Matches[2]; Undoable = $Matches[3] -eq 'true' })
        } elseif ($line -match "^task-menu refused=$q$") {
            $snapshots[-1].Refused = Unquote $Matches[1]
        }
    }
    $snapshots.ToArray()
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
function Invoke-Flumen([string]$dir, [string]$replay) {
    $psi = [Diagnostics.ProcessStartInfo]::new($exePath)
    # The notes bar starts folded since M19a. These replays click its rows, so
    # each launch starts as someone who left it open, keeping the saved tabs.
    $barFile = Join-Path $dir 'tabs.json'
    & { New-Item -ItemType Directory -Force $dir | Out-Null
        $saved = if (Test-Path $barFile) { Get-Content -Raw $barFile | ConvertFrom-Json -AsHashtable } else { @{} }
        $saved['notes_bar'] = $true
        [IO.File]::WriteAllText($barFile, (ConvertTo-Json $saved -Depth 10 -Compress)) }
    foreach ($a in @('--no-companion', '--data-dir', $dir, '--no-activate', '--replay', $replay, '--report-focus')) { $psi.ArgumentList.Add($a) }
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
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

function Get-Dump([string]$dir) {
    $dump = & "$examples\dump.exe" $dir 2>$null
    if ($LASTEXITCODE -ne 0) { throw "dump failed on $dir" }
    @($dump | Where-Object { $_ -match '^(task|completion|session) ' })
}

function Click([string]$probe, [int]$nth = 0) { @{ click = $probe; nth = $nth; clicks = 1 } }
function Hover([string]$probe, [int]$nth = 0) { @{ hover = $probe; nth = $nth } }
function Wait([string]$probe, [int]$nth = 0) { @{ wait = $probe; nth = $nth } }
function Key([string]$key) { @{ key = $key } }
function Text([string]$text) { @{ text = $text } }
function Pause([int]$ms) { @{ pause = $ms } }
function Add([string]$title) { (Click 'tasks-add'), (Text $title), (Key 'enter') }
function All-View { (Click 'tasks-view' 2), (Wait 'task-check' 0) }
# Opens a row's menu.
function Menu([int]$row) { (Wait 'task-title' $row), @{ click = 'task-title'; nth = $row; clicks = 1; button = 'right' } }

Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $Data | Out-Null
$dir = Join-Path $Data 'work'
$seeded = & "$examples\seed.exe" $dir 3
if ($LASTEXITCODE -ne 0) { throw 'seeding failed' }
"seed: $seeded"

$steps = @(
    # A line joined to a task, for the refusal further on.
    Note-Row wait 'Seeded Space 1' 2; Note-Row click 'Seeded Space 1' 2; Wait 'note-name'
    Text '[] Buy bread'; Key 'ctrl-shift-enter'; Pause 200

    # Two tasks due today and one with no date.
    Key 'ctrl-4'; Wait 'tasks-add'; Click 'tasks-view' 0; Wait 'tasks-add'
    Add 'Water the plants'; Add 'Pay rent'
    All-View
    Add 'Someday'; Wait 'task-check' 3

    # 1. An estimate, refused when it isn't a time, then kept.
    Menu 1; Wait 'task-menu-estimate'; Click 'task-menu-estimate'; Wait 'estimate-field'
    Text 'soon'; Key 'enter'; Wait 'estimate-note' 1
    Click 'estimate-field'; Key 'ctrl-a'; Text '40m'; Key 'enter'; Wait 'task-estimate' 1

    # 2. Ten minutes of focus on it show beside the estimate.
    Click 'task-title' 1; Wait 'task-focus'; Click 'task-focus'; Wait 'focus-stop'
    @{ advance = '10m' }; Click 'focus-stop'; Wait 'focus-start'
    Key 'ctrl-4'; Wait 'task-estimate' 1; Pause 200

    # 3. A repeat from the row menu.
    Menu 1; Wait 'task-menu-repeat'; Click 'task-menu-repeat'; Wait 'repeat-preset' 0
    Click 'repeat-preset' 0; Pause 200

    # 4. A check moves the date and lists the completion in Done. The task's
    # sheet is closed first, as the line with Undo is under it (see below).
    Click 'inspector-close'; Pause 300
    Click 'task-check' 1; Wait 'tasks-undo'; Wait 'completion-check' 0; Pause 200

    # 5. Undo takes both back, and a double-click checks it once more.
    Click 'tasks-undo'; Pause 300
    @{ click = 'task-check'; nth = 1; clicks = 2 }; Wait 'completion-check' 0; Pause 200

    # 6. Upcoming shows the next three times, faded.
    Click 'tasks-view' 1; Wait 'task-faded' 2; Pause 200
    All-View

    # 7. Skip moves the date and records nothing.
    Menu 1; Wait 'task-menu-repeat'; Click 'task-menu-repeat'; Wait 'task-menu-skip'; Click 'task-menu-skip'; Pause 300

    # 8. A custom repeat: every 3 days, from when I finish.
    Menu 1; Wait 'task-menu-repeat'; Click 'task-menu-repeat'; Wait 'repeat-custom'
    Click 'repeat-custom'; Wait 'repeat-unit' 0; Click 'repeat-unit' 0
    Click 'repeat-every-more'; Click 'repeat-every-more'; Click 'repeat-from' 1; @{ scroll = 'repeat-preset'; nth = 1; notches = 5 }; Wait 'repeat-save'; Click 'repeat-save'; Pause 300

    # 9. End repeat keeps the task and its date.
    Menu 2; Wait 'task-menu-repeat'; Click 'task-menu-repeat'; Wait 'repeat-preset' 3
    Click 'repeat-preset' 3; Pause 300
    Wait 'task-menu-end'; Click 'task-menu-end'; Pause 300

    # 10. The repeat is refused on a joined line. On a task with no date it
    # sets the first one.
    Menu 0; Wait 'task-menu-repeat'; Click 'task-menu-repeat'; Wait 'task-menu-repeat-off'; Pause 200; Key 'escape'; Pause 200
    Menu 3; Wait 'task-menu-repeat'; Click 'task-menu-repeat'; Wait 'repeat-preset' 0; Click 'repeat-preset' 0; Pause 300
)
$run = Invoke-Flumen $dir (Save-Replay 'main' $steps)

$water = 'Water the plants'
function Row($snap, [string]$title) { @($snap.Rows | Where-Object Title -eq $title)[0] }
function Find([scriptblock]$where) { @($run | Where-Object $where)[0] }

$snap = Find { (Row $_ $water).Estimate -eq '0 of 40 min' }
Check ([bool]$snap) "an estimate typed as 40m shows on the row ($((Row $run[-1] $water).Estimate))"
Check (-not ($run | Where-Object { (Row $_ $water).Estimate -match 'soon' })) 'text that is not a time is refused'

$snap = Find { (Row $_ $water).Estimate -eq '10 of 40 min' }
Check ([bool]$snap) 'ten minutes of focus show as 10 of 40 min'

$snap = Find { (Row $_ $water).Repeat -eq 'Every day' }
Check ($snap -and (Row $snap $water).Due -eq (Day 0)) 'the preset makes the task repeat every day, still due today'

$checked = Find { $_.Completions.Count -eq 1 -and (Row $_ $water).Due -eq (Day 1) }
Check ([bool]$checked) "checking moves the due date to tomorrow and the completion shows in Done"
Check ($checked -and $checked.Completions[0].Title -eq $water -and $checked.Completions[0].Day -eq (Day 0) -and $checked.Completions[0].Undoable) 'the completion is dated today and can be taken back'
Check ($checked -and -not (Row $checked $water).Done) 'the task itself stays open'
Check ($checked -and (Row $checked $water).Estimate -eq '0 of 40 min') 'the time worked starts from zero for the next time'

$ix = [array]::IndexOf($run, $checked)
$undone = @($run[$ix..($run.Count - 1)] | Where-Object { $_.Completions.Count -eq 0 -and (Row $_ $water).Due -eq (Day 0) })[0]
Check ($undone -and (Row $undone $water).Estimate -eq '10 of 40 min') 'undo restores the due date, removes the completion, and brings the time worked back'

$faded = Find { $_.View -eq 'upcoming' -and $_.Faded.Count -ge 3 }
$days = @($faded.Faded | Where-Object Title -eq $water | ForEach-Object { $_.Day })
Check (($days -join ',') -eq "$(Day 2),$(Day 3),$(Day 4)") "Upcoming shows the next three times faded ($($days -join ', '))"
Check ($faded -and @($faded.Rows | Where-Object Title -eq $water).Count -eq 1) 'Upcoming makes no copies of the task'

$skipped = Find { (Row $_ $water).Due -eq (Day 2) }
Check ($skipped -and $skipped.Completions.Count -le 1) 'skip moves the date to the next time and records no completion'

$custom = Find { (Row $_ $water).Repeat -eq 'Every 3 days, from when you finish' }
Check ([bool]$custom) "the custom repeat is saved ($((Row $custom $water).Repeat))"

$monthly = Find { (Row $_ 'Pay rent').Repeat -like 'Every month on the *' }
Check ([bool]$monthly) 'the monthly preset makes the second task repeat'
$last = $run[-1]
$rent = Row $last 'Pay rent'
Check ($rent -and -not $rent.Repeat -and $rent.Due -eq (Day 0)) "End repeat keeps the task and its due date ($($rent.Due))"

$line = Find { $_.Refused -match 'uncheck itself' }
Check ([bool]$line) "a task joined to a line says why it can't repeat ($($line.Refused))"
$undated = Find { $row = Row $_ 'Someday'; $row -and $row.Due -eq '-' -and -not $row.Repeat }
$dated = Row $last 'Someday'
Check ($undated -and $dated.Repeat -eq 'Every day' -and $dated.Due -eq (Day 0)) "a schedule picked on a task with no date sets its first one ($($dated.Repeat), due $($dated.Due))"

# A refused estimate leaves the keys in its field, so it can be typed again
# without the mouse.
$refusedDir = Join-Path $Data 'refused'
$seeded = & "$examples\seed.exe" $refusedDir 1
if ($LASTEXITCODE -ne 0) { throw 'seeding failed' }
$refused = Invoke-Flumen $refusedDir (Save-Replay 'refused' @(
        Wait 'tree-note' 0; Key 'ctrl-4'; Wait 'tasks-add'; Click 'tasks-view' 2; Wait 'tasks-add'; Add $water; Wait 'task-check' 0
        Menu 0; Wait 'task-menu-estimate'; Click 'task-menu-estimate'; Wait 'estimate-field'
        Text 'soon'; Key 'enter'; Wait 'estimate-note' 1
        Key 'ctrl-a'; Text '40m'; Key 'enter'; Pause 500))
Check ((Row $refused[-1] $water).Estimate -eq '0 of 40 min') "a refused estimate can be typed again at once, without a click ($((Row $refused[-1] $water).Estimate))"

# Undo can be pressed while a task's sheet is open, as it is after its repeat
# was changed there.
$sheetDir = Join-Path $Data 'sheet'
$seeded = & "$examples\seed.exe" $sheetDir 1
if ($LASTEXITCODE -ne 0) { throw 'seeding failed' }
$undo = try {
    $sheet = Invoke-Flumen $sheetDir (Save-Replay 'sheet' @(
            Wait 'tree-note' 0; Key 'ctrl-4'; Wait 'tasks-add'; Click 'tasks-view' 2; Wait 'tasks-add'; Add $water; Wait 'task-check' 0
            Click 'task-title' 0; Wait 'inspector-close'; Pause 300
            Click 'task-check' 0; Wait 'tasks-undo'; Pause 200; Click 'tasks-undo'; Pause 500))
    if ((Row $sheet[-1] $water).Done -eq $false) { 'undone' } else { 'the task is still done' }
} catch { $_.Exception.Message -replace '(?s)^.*?: ' }
Check ($undo -ceq 'undone') "Undo works beside an open task sheet ($undo)"

# A restart shows the same tasks, completions, and sessions.
$before = Get-Dump $dir
"dump:"; $before | ForEach-Object { "  $_" }
Check (@($before | Where-Object { $_ -like 'completion *' }).Count -eq 1) 'the completion is in the file'
Check (@($before | Where-Object { $_ -match '^task open "Water the plants" .* estimate 40m repeat FREQ=DAILY;INTERVAL=3 from finish$' }).Count -eq 1) 'the file holds the estimate and the repeat as an RRULE'
Check (@($before | Where-Object { $_ -match '^session pomodoro stopped \d+ms task "Water the plants"' }).Count -eq 1) 'the file holds the linked session'

$again = Invoke-Flumen $dir (Save-Replay 'again' @(Key 'ctrl-4'; Wait 'tasks-add'; Click 'tasks-view' 2; Wait 'tasks-done'; Wait 'completion-check' 0; Pause 300))
$after = Get-Dump $dir
Check (($before -join "`n") -ceq ($after -join "`n")) 'after a restart the file holds the same tasks, completions, and sessions'
$shown = $again[-1]
Check ($shown.Completions.Count -eq 1 -and (Row $shown $water).Repeat -eq 'Every 3 days, from when you finish' -and (Row $shown $water).Estimate -eq '0 of 40 min') 'after a restart the row and the completion show as they did'
$db = & "$examples\check_db.exe" $dir
Check ($db -eq 'integrity=ok foreign-key-problems=0 task-problems=0') "the database is clean ($db)"

if ($script:failures -gt 0) { "check-repeats failed: $script:failures of $($script:passes + $script:failures) checks"; exit 1 }
Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
"check-repeats passed: $script:passes checks"
