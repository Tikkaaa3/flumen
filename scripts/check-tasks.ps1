# Proves the Tasks page in the running app: adding, completing, due dates
# and the three views, renaming, links through the Space picker, opening a
# link, a trashed Space's chip and Restore, delete and Undo, the clock's
# offset, and a restart showing all of it again. Then, on a seeded folder,
# checking a tracked line from the Tasks page with its document not loaded,
# read back from the Space's block, and a tracked task in a trashed Space.
# Then promotion in the editor on Pages and on a canvas, checking a tracked
# line in its Space and on Tasks, opening a line from its chip, the Linked
# panel, a tracked line deleted, undone, and untracked, and a restart.
#   pwsh -File scripts/check-tasks.ps1 [-Shots <folder>]
# It sends no input through Windows and never takes the foreground, so it
# can run while someone else uses this PC. Every launch passes
# --no-activate and drives the window with --replay, whose click, hover,
# and wait steps name probes the page paints. A probe that hasn't painted
# fails the replay with exit code 3, so a click can't miss quietly.
#
# Launches pass --report-focus. When the app quits it prints each state of
# the Tasks page that differed from the one before: the view, the Done
# group, the title the status line can undo, and every visible row with its
# title, done state, due day, and Space chips, with the row it highlights.
# It does the same for the open editor's checklist lines, with the caret,
# the lines showing the task button, and each tracked line's mark and task,
# and for the open Space's Linked button and panel. The checks read those,
# the dump, and check_db. With -Shots it also saves PrintWindow captures of
# each view, the date menu, the Space picker, a trashed Space's chip, the
# task button and the marks on Pages, the marks on a canvas, and the Linked
# panel, in light and in dark.
param(
    [string]$Exe = 'target\release\flumen.exe',
    [string]$Data = (Join-Path ([IO.Path]::GetTempPath()) 'flumen-check-tasks'),
    [string]$Shots
)

$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)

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
function Day([DateTime]$d) { $d.ToString('yyyy-MM-dd', $invariant) }
function Heading([DateTime]$d) {
    if ($d -eq $today.AddDays(1)) { return 'Tomorrow' }
    $named = $d.ToString('dddd d MMMM', $invariant)
    if ($d.Year -ne $today.Year) { "$named $($d.Year)" } else { $named }
}
$daysToMonday = 1..7 | Where-Object { $today.AddDays($_).DayOfWeek -eq 'Monday' } | Select-Object -First 1
$nextMonday = $today.AddDays($daysToMonday)
$nextMonth15 = (Get-Date -Year $today.Year -Month $today.Month -Day 15).Date.AddMonths(1)
# Plan trip is due tomorrow, and its date menu opens on that day's month, which
# on the last day of a month is the next one.
$tomorrow = $today.AddDays(1)
$lastMonth1 = (Get-Date -Year $tomorrow.Year -Month $tomorrow.Month -Day 1).Date.AddMonths(-1)

function Get-Dump([string]$dir) {
    $dump = & "$examples\dump.exe" $dir 2>$null
    if ($LASTEXITCODE -ne 0) { throw "dump failed on $dir" }
    @($dump)
}
# Whether the dump's lines are the expected ones. A box's two coordinates
# are compared within 0.01, because a press at a display scale of 125% puts
# a box at 199.99998 where 100% puts it at 200. Every other part of every
# line is compared exactly.
function Test-DumpLines([string[]]$actual, [string[]]$expected) {
    if ($actual.Count -ne $expected.Count) { return $false }
    $box = '^(box \d+) (-?[\d.]+),(-?[\d.]+)( .*)$'
    for ($i = 0; $i -lt $actual.Count; $i++) {
        $a = [regex]::Match($actual[$i], $box); $e = [regex]::Match($expected[$i], $box)
        if (-not ($a.Success -and $e.Success)) {
            if ($actual[$i] -cne $expected[$i]) { return $false }
            continue
        }
        if ($a.Groups[1].Value -cne $e.Groups[1].Value -or $a.Groups[4].Value -cne $e.Groups[4].Value) { return $false }
        foreach ($g in 2, 3) {
            if ([Math]::Abs([double]::Parse($a.Groups[$g].Value, $invariant) - [double]::Parse($e.Groups[$g].Value, $invariant)) -gt 0.01) { return $false }
        }
    }
    $true
}
function Get-Db([string]$dir) { & "$examples\check_db.exe" $dir }

function Unquote([string]$s) { $s -replace '\\"', '"' -replace '\\\\', '\' }

# Each snapshot with its rows, and each row with its chips.
function Read-Report([string[]]$lines) {
    $snapshots = [Collections.Generic.List[object]]::new()
    $spaceLines = [Collections.Generic.List[object]]::new()
    $linked = [Collections.Generic.List[object]]::new()
    $q = '"((?:[^"\\]|\\.)*)"'
    foreach ($line in $lines) {
        if ($line -match "^tasks snapshot=\d+ view=(\w+) rows=(\d+) done-group=(\S+) undo=(?:-|$q) highlight=(\S+) unix-ms=(\d+)$") {
            $snapshots.Add([pscustomobject]@{
                    View = $Matches[1]; Count = [int]$Matches[2]; Group = $Matches[3]
                    Undo = $(if ($Matches[4]) { Unquote $Matches[4] } else { $null }); Highlight = $Matches[5]; Time = [long]$Matches[6]
                    Rows = [Collections.Generic.List[object]]::new(); Line = $line
                })
        } elseif ($line -match "^task-row ix=(\d+) heading=(?:-|$q) title=$q done=(\w+) due=(\S+) overdue=(\w+) line=(\w+) read-only=(\w+) links=(\d+)$") {
            $snapshots[$snapshots.Count - 1].Rows.Add([pscustomobject]@{
                    Heading = $(if ($Matches[2]) { Unquote $Matches[2] } else { $null })
                    Title = Unquote $Matches[3]; Done = $Matches[4] -eq 'true'; Due = $Matches[5]
                    Overdue = $Matches[6] -eq 'true'; Line = $Matches[7] -eq 'true'; ReadOnly = $Matches[8] -eq 'true'
                    Links = [Collections.Generic.List[object]]::new()
                })
        } elseif ($line -match "^task-link row=(\d+) space=$q trashed=(\w+)$") {
            $rows = $snapshots[$snapshots.Count - 1].Rows
            $rows[[int]$Matches[1]].Links.Add([pscustomobject]@{ Space = Unquote $Matches[2]; Trashed = $Matches[3] -eq 'true' })
        } elseif ($line -match "^space-lines snapshot=\d+ space=$q caret=(\S+) buttons=(\S+) marks=\d+ unix-ms=(\d+)$") {
            $spaceLines.Add([pscustomobject]@{
                    Space = Unquote $Matches[1]; Caret = $Matches[2]; Buttons = $Matches[3]; Time = [long]$Matches[4]
                    Marks = [Collections.Generic.List[object]]::new(); Line = $line
                })
        } elseif ($line -match "^line-mark block=(\d+) task=$q done=(\w+)$") {
            $spaceLines[$spaceLines.Count - 1].Marks.Add([pscustomobject]@{ Block = [int]$Matches[1]; Task = Unquote $Matches[2]; Done = $Matches[3] -eq 'true' })
        } elseif ($line -match "^linked snapshot=\d+ space=$q count=(\d+) open=(\w+) unix-ms=\d+$") {
            $linked.Add([pscustomobject]@{
                    Space = Unquote $Matches[1]; Count = [int]$Matches[2]; Open = $Matches[3] -eq 'true'
                    Tasks = [Collections.Generic.List[object]]::new(); Line = $line
                })
        } elseif ($line -match "^linked-task ix=\d+ title=$q done=(\w+)$") {
            $linked[$linked.Count - 1].Tasks.Add([pscustomobject]@{ Title = Unquote $Matches[1]; Done = $Matches[2] -eq 'true' })
        }
    }
    $times = @{}
    foreach ($line in $lines) { if ($line -match '^replay step=(\d+) \S+ unix-ms=(\d+)$') { $times[[int]$Matches[1]] = [long]$Matches[2] } }
    [pscustomobject]@{
        Snapshots = $snapshots.ToArray()
        Lines = $spaceLines.ToArray()
        Linked = $linked.ToArray()
        Steps = @($lines | Where-Object { $_ -like 'replay step=*' })
        StepTimes = $times
        Offset = @($lines | Where-Object { $_ -like 'clock-offset=*' }) -join ''
    }
}

# A row as one line: its heading, title, state, due day, and chips, a
# trashed chip marked with ~.
function Show-Row($r) {
    $chips = ($r.Links | ForEach-Object { "$(if ($_.Trashed) { '~' })$($_.Space)" }) -join ','
    $flags = @(if ($r.Done) { 'done' }; if ($r.Overdue) { 'overdue' }; if ($r.Line) { 'line' }; if ($r.ReadOnly) { 'read-only' }) -join '+'
    "$(if ($r.Heading) { "[$($r.Heading)] " })$($r.Title) {$flags} $($r.Due) ($chips)"
}
function Show-Rows($s) { if ($s) { @($s.Rows | ForEach-Object { Show-Row $_ }) -join ' | ' } else { '(none)' } }
function Last-View($run, [string]$view) { @($run.Snapshots | Where-Object { $_.View -eq $view })[-1] }

function Save-Replay([string]$name, [object[]]$steps, [int]$gap = 120, [int]$quitAfter = 300) {
    $t = 0
    $timed = foreach ($s in $steps) {
        if ($s.Contains('pause')) { $t += $s.pause; continue }
        $s.at = $t; $t += $gap; $s
    }
    if ($quitAfter -ge 0) { $timed = @($timed) + @{ at = $t - $gap + $quitAfter; quit = $true } }
    # The parser refuses a key a step's kind does not read, so the script's
    # own notes on a step stay out of the file.
    $written = foreach ($s in $timed) {
        $step = @{}
        foreach ($key in $s.Keys) { if ($key -notin @('mark')) { $step[$key] = $s[$key] } }
        $step
    }
    $path = Join-Path $Data "$name.json"
    [IO.File]::WriteAllText($path, (ConvertTo-Json -InputObject @($written) -Depth 6 -Compress), $utf8)
    $path
}

function Start-Flumen([string]$dir, [string]$replay, [string[]]$Extra = @()) {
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
    $psi.UseShellExecute = $false
    [Diagnostics.Process]::Start($psi)
}

# Launches with a replay that ends in quit and returns the parsed report.
function Invoke-Flumen([string]$dir, [string]$replay, [string[]]$Extra = @()) {
    $p = Start-Flumen $dir $replay $Extra
    $stdout = $p.StandardOutput.ReadToEndAsync()
    $stderr = $p.StandardError.ReadToEndAsync()
    try {
        if (-not $p.WaitForExit(90000)) { throw "flumen did not quit after $replay" }
    } finally {
        if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
    }
    if ($p.ExitCode -ne 0 -or $stderr.Result.Trim()) { throw "flumen exited $($p.ExitCode) after ${replay}: $($stderr.Result)" }
    Read-Report @($stdout.Result -split "`r?`n" | Where-Object { $_ })
}

# Launches with a replay that must fail, and returns its exit code and the
# reason it printed.
function Invoke-Failing([string]$dir, [string]$replay) {
    $p = Start-Flumen $dir $replay
    $stdout = $p.StandardOutput.ReadToEndAsync()
    $stderr = $p.StandardError.ReadToEndAsync()
    try {
        if (-not $p.WaitForExit(90000)) { throw "flumen did not quit after $replay" }
    } finally {
        if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
    }
    [void]$stdout.Result
    [pscustomobject]@{ Code = $p.ExitCode; Reason = $stderr.Result.Trim() }
}

function New-Data([string]$name, [string]$from) {
    $dir = Join-Path $Data $name
    Copy-Item -Recurse (Join-Path $Data $from) $dir
    $dir
}

function Click([string]$probe, [int]$nth = 0, [int]$clicks = 1) { @{ click = $probe; nth = $nth; clicks = $clicks } }
function Hover([string]$probe, [int]$nth = 0) { @{ hover = $probe; nth = $nth } }
function Wait([string]$probe, [int]$nth = 0) { @{ wait = $probe; nth = $nth } }
function Key([string]$key) { @{ key = $key } }
function Text([string]$text) { @{ text = $text } }
function Pause([int]$ms) { @{ pause = $ms } }
# A step a check finds again by name, to time what followed it.
function Mark([string]$name, [hashtable]$step) { $step.mark = $name; $step }
function Step-Time($run, [object[]]$steps, [string]$mark) {
    $ix = 0
    foreach ($s in $steps) {
        if ($s.Contains('pause')) { continue }
        if ($s.mark -eq $mark) { return $run.StepTimes[$ix] }
        $ix++
    }
    throw "no step marked $mark"
}
function Add([string]$title) { (Click 'tasks-add'), (Text $title), (Key 'enter') }
# The editor's own pointer steps: a press and release at a character, and
# on a checklist line's box, which sits 17 units left of its text.
function At-Char([int]$block, [int]$offset, [double]$dx, [double]$dy) { [ordered]@{ block = $block; offset = $offset; dx = $dx; dy = $dy } }
function Press([int]$block, [int]$offset, [double]$dx = 0, [double]$dy = 13) { @{ down = (At-Char $block $offset $dx $dy) }, @{ up = (At-Char $block $offset $dx $dy) } }
function Press-Box([int]$block) { Press $block 0 -17 13 }
function Press-View([double]$x, [double]$y) { @{ down = [ordered]@{ x = $x; y = $y } }, @{ up = [ordered]@{ x = $x; y = $y } } }
# A Space's tracked lines as one line: block:task, + for done.
function Show-Marks($l) { if ($l) { @($l.Marks | ForEach-Object { "$($_.Block):$($_.Task)$(if ($_.Done) { '+' })" }) -join ' | ' } else { '(none)' } }
function Show-Linked($l) { if ($l) { @($l.Tasks | ForEach-Object { "$($_.Title)$(if ($_.Done) { '+' })" }) -join ' | ' } else { '(none)' } }
function Open-Tasks { (Key 'ctrl-4'), (Wait 'tasks-add') }

Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $Data | Out-Null
$seeded = & "$examples\seed.exe" (Join-Path $Data 'spaces') 3
if ($LASTEXITCODE -ne 0) { throw 'seeding failed' }
"seed: $seeded"

# Adding, completing, dates, renaming, links, delete and undo.
$work = New-Data 'work' 'spaces'
$steps = @(
    Open-Tasks
    Add 'Buy milk'; Add 'Call mum'; Add 'Write report'
    Click 'tasks-view' 0; Wait 'tasks-add'; Add 'Pay rent'
    Click 'tasks-view' 1; Wait 'tasks-add'; Add 'Plan trip'
    Click 'tasks-view' 2; Wait 'task-check' 4
    (Mark 'checked' (Click 'task-check' 0)); @{ stray = 'move' }; @{ advance = '1ms' }; @{ stray = 'exit' }; Key 'shift'; @{ stray = 'bounds' }; Pause 3500
    (Mark 'left' (Hover 'task-row' 4)); Pause 3300
    Wait 'task-title' 0; @{ click = 'task-title'; nth = 0; clicks = 1; button = 'right' }; Wait 'task-menu-due'; Click 'task-menu-due'; Wait 'date-monday'; Click 'date-monday'; Click 'inspector-close'
    Wait 'task-title' 1; @{ click = 'task-title'; nth = 1; clicks = 1; button = 'right' }; Wait 'task-menu-due'; Click 'task-menu-due'; Wait 'date-next'; Click 'date-next'; Click 'date-day' 14; Click 'inspector-close'
    Click 'task-due' 2; Wait 'date-clear'; Click 'date-clear'; Click 'inspector-close'
    Click 'task-due' 3; Wait 'date-prev'; Click 'date-prev'; Click 'date-day' 0; Click 'inspector-close'
    Click 'tasks-view' 0; Wait 'tasks-add'; Click 'tasks-view' 1; Wait 'tasks-add'; Click 'tasks-view' 2; Wait 'task-title' 3
    Click 'task-title' 0 2; Wait 'task-rename'; Key 'ctrl-a'; Text 'Call mum and dad'; Key 'enter'
    Click 'task-title' 1; Key 'f2'; Wait 'task-rename'; Key 'ctrl-a'; Text 'Write the report'; Key 'enter'
    Click 'task-title' 2 2; Wait 'task-rename'; Key 'ctrl-a'; Text 'Nope'; Key 'escape'
    Click 'task-title' 2 2; Wait 'task-rename'; Key 'ctrl-a'; Text '   '; Key 'enter'
    Wait 'task-title' 0; @{ click = 'task-title'; nth = 0; clicks = 1; button = 'right' }; Wait 'task-menu-link'; Click 'task-menu-link'; Wait 'picker-field'
    Text 'space 1'; Key 'enter'; Key 'ctrl-a'; Text 'SPACE 3'; Wait 'picker-item' 0; Key 'enter'
    Key 'ctrl-a'; Text 'seeded'; Key 'down'; Key 'down'; Key 'up'; Key 'enter'
    Click 'picker-item' 1; Key 'escape'
    Wait 'task-title' 2; @{ click = 'task-title'; nth = 2; clicks = 1; button = 'right' }; Wait 'task-menu-delete'; Click 'task-menu-delete'; Wait 'tasks-undo'; Click 'tasks-undo'
    Wait 'task-title' 3; @{ click = 'task-title'; nth = 3; clicks = 1; button = 'right' }; Wait 'task-menu-delete'; (Mark 'deleted' (Click 'task-menu-delete')); Wait 'tasks-undo'; Pause 8500
    Wait 'task-check' 3; Click 'tasks-view' 1; Wait 'tasks-add'
)
$run = Invoke-Flumen $work (Save-Replay 'work' $steps)
Check ($run.Steps.Count -eq @($steps | Where-Object { -not $_.Contains('pause') }).Count + 1) "the replay ran all its steps and quit ($($run.Steps.Count) step lines)"
$snaps = $run.Snapshots
function Find-Snap([scriptblock]$where) { @($snaps | Where-Object $where)[0] }

$added = Find-Snap { $_.View -eq 'all' -and $_.Count -eq 3 }
Check ((Show-Rows $added) -eq 'Buy milk {} - () | Call mum {} - () | Write report {} - ()') "Enter adds each typed task at the end of All with no date ($(Show-Rows $added))"
$todayAdd = Find-Snap { $_.View -eq 'today' -and $_.Count -eq 1 }
Check ((Show-Rows $todayAdd) -eq "[Today] Pay rent {} $(Day $today) ()") "a task typed in Today is due today, under a Today heading ($(Show-Rows $todayAdd))"
$upAdd = Find-Snap { $_.View -eq 'upcoming' -and $_.Count -eq 1 }
Check ((Show-Rows $upAdd) -eq "[Tomorrow] Plan trip {} $(Day $today.AddDays(1)) ()") "a task typed in Upcoming is due tomorrow, under a Tomorrow heading ($(Show-Rows $upAdd))"
$allFive = Find-Snap { $_.View -eq 'all' -and $_.Count -eq 5 -and -not $_.Rows[0].Done }
Check ((Show-Rows $allFive) -eq "Buy milk {} - () | Call mum {} - () | Write report {} - () | Pay rent {} $(Day $today) () | Plan trip {} $(Day $today.AddDays(1)) ()") "All lists all five, oldest first ($(Show-Rows $allFive))"

$checked = Find-Snap { $_.View -eq 'all' -and $_.Count -eq 5 -and $_.Rows[0].Done }
Check ($checked -and $checked.Rows[0].Title -eq 'Buy milk' -and $checked.Group -eq 'open:0') "a checked task stays in its place, struck through, for its checkmark's beat ($(Show-Row $checked.Rows[0]); done group $($checked.Group))"
# Done shows its tasks, so the count holds the moved one under it.
$afterLinger = Find-Snap { $_.View -eq 'all' -and $_.Count -eq 5 -and $_.Group -eq 'open:1' -and $_.Rows[0].Title -eq 'Call mum' }
$lingerIx = [array]::IndexOf($snaps, $afterLinger)
Check ($afterLinger -and $lingerIx -eq [array]::IndexOf($snaps, $checked) + 1 -and $afterLinger.Rows[0].Title -eq 'Call mum') "then it moved into the Done group ($($afterLinger.Line))"
$sinceCheck = $afterLinger.Time - (Step-Time $run $steps 'checked')
# As in the design, a checked task goes to Done at once, after only the
# checkmark's short beat, whatever the pointer does: the real pointer
# moved and left the window, a key was pressed, and the window's bounds
# changed in that time.
Check ($sinceCheck -ge 400 -and $sinceCheck -le 1500) "it moved after the checkmark's short beat, whatever the pointer did ($sinceCheck ms from the click to the move)"

$dated = Find-Snap { $_.View -eq 'all' -and $_.Count -eq 5 -and $_.Rows[3].Overdue }
$expectDated = "Call mum {} $(Day $nextMonday) () | Write report {} $(Day $nextMonth15) () | Pay rent {} - () | Plan trip {overdue} $(Day $lastMonth1) () | [Done] Buy milk {done} - ()"
Check ((Show-Rows $dated) -eq $expectDated) "the date menu sets Next Monday, the 15th of next month from the grid, Clear, and the 1st of the month before its own, which shows overdue ($(Show-Rows $dated))"
$todayView = @($snaps | Where-Object { $_.View -eq 'today' })[-1]
Check ((Show-Rows $todayView) -eq "[$(Heading $lastMonth1)] Plan trip {overdue} $(Day $lastMonth1) ()") "Today lists what is due today or earlier, under its day's heading ($(Show-Rows $todayView))"
$upView = @($snaps | Where-Object { $_.View -eq 'upcoming' -and $_.Count -eq 2 })[0]
$expectUp = "[$(Heading $nextMonday)] Call mum {} $(Day $nextMonday) () | [$(Heading $nextMonth15)] Write report {} $(Day $nextMonth15) ()"
Check ((Show-Rows $upView) -eq $expectUp) "Upcoming lists later tasks by day under each day's heading ($(Show-Rows $upView))"

$titles = @($snaps | Where-Object { $_.View -eq 'all' } | ForEach-Object { ($_.Rows | ForEach-Object { $_.Title }) -join ',' }) | Select-Object -Unique
Check ($titles -contains 'Call mum and dad,Write report,Pay rent,Plan trip,Buy milk') 'a double-click renames a task'
Check ($titles -contains 'Call mum and dad,Write the report,Pay rent,Plan trip,Buy milk') 'F2 renames the selected task'
Check (-not ($titles | Where-Object { $_ -match 'Nope|Untitled' })) 'Escape leaves the title as it was, and a blank title is refused'

# Each change of the first row's chips, in order.
$linked = [Collections.Generic.List[string]]::new()
foreach ($s in $snaps | Where-Object { $_.View -eq 'all' -and $_.Rows.Count -and $_.Rows[0].Title -eq 'Call mum and dad' }) {
    $chips = ($s.Rows[0].Links | ForEach-Object { $_.Space }) -join ','
    if (-not $linked.Count -or $linked[$linked.Count - 1] -ne $chips) { $linked.Add($chips) }
}
"  the first row's chips, change by change: $($linked -join ' / ')"
Check ($linked.Count -ge 3 -and $linked[1] -eq 'Seeded Space 1' -and $linked[2] -eq 'Seeded Space 1,Seeded Space 3') 'typing in the picker filters active Spaces by title ignoring case, and Enter links the first'
Check ($linked.Count -eq 5 -and $linked[3] -eq 'Seeded Space 1,Seeded Space 3,Seeded Space 2' -and $linked[4] -eq 'Seeded Space 1,Seeded Space 3') 'the arrows move the pick, Enter links it, and clicking a linked Space unlinks it'
$final = @($snaps | Where-Object { $_.View -eq 'all' })[-1]

$deleted = Find-Snap { $_.Undo -eq 'Pay rent' }
$undone = $snaps[[array]::IndexOf($snaps, $deleted) + 1]
Check ($deleted -and $deleted.Count -eq 4 -and $undone.Undo -eq $null -and $undone.Count -eq 5 -and $undone.Rows[2].Title -eq 'Pay rent') "delete offers Undo in the status line, and Undo brings the task back in its place ($($deleted.Line) -> $($undone.Line))"
$gone = Find-Snap { $_.Undo -eq 'Plan trip' }
$expired = $snaps[[array]::IndexOf($snaps, $gone) + 1]
Check ($gone -and $expired.Undo -eq $null -and $expired.Count -eq 4) "the Undo leaves on its own ($($expired.Line))"
$undoFor = $expired.Time - (Step-Time $run $steps 'deleted')
Check ($undoFor -ge 8000 -and $undoFor -le 8500) "the Undo stayed 8 s and was gone by 8.5 s ($undoFor ms from the delete)"
$doneOpen = Find-Snap { $_.Group -eq 'open:1' }
Check ($doneOpen -and $doneOpen.Rows[-1].Heading -eq 'Done' -and $doneOpen.Rows[-1].Title -eq 'Buy milk' -and $doneOpen.Rows[-1].Done) "the Done group opens to show the completed task ($(Show-Row $doneOpen.Rows[-1]))"

$dump = Get-Dump $work
$tasks = @($dump | Where-Object { $_ -like 'task *' })
"dump:"; $tasks | ForEach-Object { "  $_" }
Check (($tasks -join "`n") -ceq (@(
            'task done "Buy milk" due - line - links []'
            "task open `"Call mum and dad`" due $(Day $nextMonday) line - links [`"Seeded Space 1`" `"Seeded Space 3`"]"
            "task open `"Write the report`" due $(Day $nextMonth15) line - links []"
            'task open "Pay rent" due - line - links []'
            "task deleted `"Plan trip`" due $(Day $lastMonth1) line - links []") -join "`n")) 'the file holds every change'
Check ((Get-Db $work) -eq 'integrity=ok foreign-key-problems=0 task-problems=0') "the database is clean ($(Get-Db $work))"

# A task added, checked, and unchecked in each view lands where
# Appendix A says. Typed in Today it is due today and listed under Today,
# in Upcoming due tomorrow under Tomorrow, and in All undated. Checked, it
# keeps its place while the pointer is on it, then goes into the view's own
# Done fold at the foot; unchecked there, it comes back to its place.
$lands = New-Data 'lands' 'spaces'
$steps = @(
    Open-Tasks
    Click 'tasks-view' 0; Wait 'tasks-add'; Add 'Land today'; Wait 'task-check' 0
    Click 'task-check' 0; Hover 'tasks-add'; Pause 3500; Wait 'tasks-done'; Wait 'task-check' 0
    (Mark 'today-uncheck' (Click 'task-check' 0)); Pause 300
    Click 'tasks-view' 1; Wait 'tasks-add'; Add 'Land upcoming'; Wait 'task-check' 0
    Click 'task-check' 0; Hover 'tasks-add'; Pause 3500; Wait 'task-check' 0
    (Mark 'upcoming-uncheck' (Click 'task-check' 0)); Pause 300
    Click 'tasks-view' 2; Wait 'tasks-add'; Add 'Land all'; Wait 'task-check' 2
    Click 'task-check' 2; Hover 'tasks-add'; Pause 3500; Wait 'task-check' 2
    (Mark 'all-uncheck' (Click 'task-check' 2)); Pause 300
)
$landRun = Invoke-Flumen $lands (Save-Replay 'lands' $steps)
Check ($landRun.Steps.Count -eq @($steps | Where-Object { -not $_.Contains('pause') }).Count + 1) "the lands replay ran all its steps and quit ($($landRun.Steps.Count) step lines)"
$ls = $landRun.Snapshots
function Land-Snaps([string]$view) { @($ls | Where-Object { $_.View -eq $view }) }
function Show-Land($s) { "$(Show-Rows $s) / done $($s.Group)" }
$tomorrowDay = Day $today.AddDays(1)
foreach ($case in @(
        @{ View = 'today'; Open = "[Today] Land today {} $(Day $today) ()"; Done = "[Done] Land today {done} $(Day $today) ()" }
        @{ View = 'upcoming'; Open = "[Tomorrow] Land upcoming {} $tomorrowDay ()"; Done = "[Done] Land upcoming {done} $tomorrowDay ()" }
        @{ View = 'all'; Open = "Land today {} $(Day $today) () | Land upcoming {} $tomorrowDay () | Land all {} - ()"
            Done = "Land today {} $(Day $today) () | Land upcoming {} $tomorrowDay () | [Done] Land all {done} - ()" })) {
    $snaps = Land-Snaps $case.View
    $added = @($snaps | Where-Object { (Show-Rows $_) -ceq $case.Open }) | Select-Object -First 1
    $folded = @($snaps | Where-Object { (Show-Rows $_) -ceq $case.Done -and $_.Group -eq 'open:1' }) | Select-Object -First 1
    $back = if ($folded) { @($snaps | Where-Object { $_.Time -gt $folded.Time -and (Show-Rows $_) -ceq $case.Open -and $_.Group -like '*:0' }) | Select-Object -First 1 }
    Check ($added -and $folded -and $back) "in $($case.View) a typed task lands at $($case.Open), checked it goes into the view's Done fold, and unchecked it comes back ($((@($snaps | ForEach-Object { Show-Land $_ }) | Select-Object -Unique) -join ' -> '))"
}
$landTasks = @(Get-Dump $lands | Where-Object { $_ -like 'task *' })
Check (($landTasks -join "`n") -ceq (@(
            "task open `"Land today`" due $(Day $today) line - links []"
            "task open `"Land upcoming`" due $tomorrowDay line - links []"
            'task open "Land all" due - line - links []') -join "`n")) "the file holds all three open, due today, tomorrow, and on no day ($($landTasks -join ' | '))"

# A restart shows the same lists and remembers the view.
$again = Invoke-Flumen $work (Save-Replay 'again' @(
        Key 'ctrl-4'; Wait 'tasks-add'; Click 'tasks-view' 2; Wait 'tasks-add'; Click 'tasks-view' 0; Wait 'tasks-add'; Click 'tasks-view' 1; Wait 'tasks-add'))
Check ($again.Snapshots[0].View -eq 'upcoming') "the page opens on the view it was left on ($($again.Snapshots[0].Line))"
$expected = @{
    # Done shows its tasks after a restart as before it.
    all      = Show-Rows (Last-View $run 'all')
    today    = ''
    upcoming = Show-Rows (Last-View $run 'upcoming')
}
foreach ($view in 'all', 'today', 'upcoming') {
    $after = Show-Rows (Last-View $again $view)
    Check ($after -eq $expected[$view]) "after a restart, $view shows the rows it had at quit ($(if ($after) { $after } else { 'none' }))"
}

# The clock: an offset at launch and an advance step move today.
$clock = Invoke-Flumen $work (Save-Replay 'clock' @(
        Key 'ctrl-4'; Wait 'tasks-add'; Click 'tasks-view' 0; Wait 'tasks-add'
        @{ advance = "$($daysToMonday)d" }; Wait 'tasks-add'; @{ advance = '1d' }; Wait 'tasks-add'))
$offset = ($daysToMonday + 1) * 86400000
$clockToday = @($clock.Snapshots | Where-Object { $_.View -eq 'today' })
Check ($clockToday.Count -eq 3 -and $clockToday[1].Rows[0].Title -eq 'Call mum and dad' -and -not $clockToday[1].Rows[0].Overdue -and $clockToday[2].Rows[0].Overdue) "advancing the clock to next Monday puts Call mum in Today, and a day more makes it overdue ($((Show-Rows $clockToday[1])) / $((Show-Rows $clockToday[2])))"
Check ($clock.Offset -eq "clock-offset=$offset") "the app prints the offset it quit with ($($clock.Offset))"
$later = Invoke-Flumen $work (Save-Replay 'later' @(Key 'ctrl-4'; Wait 'tasks-add')) -Extra @('--clock-offset', "$offset")
Check ((Show-Rows (Last-View $later 'today')) -eq (Show-Rows $clockToday[2]) -and $later.Offset -eq "clock-offset=$offset") "a launch with --clock-offset $offset continues on that timeline ($(Show-Rows (Last-View $later 'today')))"

$covered = Invoke-Failing $work (Save-Replay 'covered' @(
        Key 'ctrl-4'; Wait 'tasks-add'; Click 'tasks-view' 2; Wait 'task-title' 1
        @{ click = 'task-title'; nth = 0; clicks = 1; button = 'right' }; Wait 'task-menu-due'; Click 'task-title' 1))
Check ($covered.Code -eq 3 -and $covered.Reason -match 'step=\d+ click failed: task-title 1 is covered at its centre') "a click on a row under another row's open menu fails the replay with exit 3 (exit $($covered.Code): $($covered.Reason))"

# Opening a link, then trashing that Space, shows its chip struck through
# with Restore.
$trash = Invoke-Flumen $work (Save-Replay 'trash' @(
        Key 'ctrl-4'; Wait 'tasks-add'; Click 'tasks-view' 2; Wait 'task-chip' 0; Click 'task-chip' 0
        Wait 'note-more'; Click 'note-more'; Wait 'note-menu-trash'; Click 'note-menu-trash'; Key 'ctrl-4'; Wait 'task-chip-restore' 0; Pause 300; Click 'task-chip-restore' 0; Wait 'task-chip' 1))
$first = $final.Rows[0].Links[0].Space
$trashed = @($trash.Snapshots | Where-Object { $_.View -eq 'all' -and $_.Rows[0].Links[0].Trashed })[0]
$restored = $trash.Snapshots[-1]
Check ($trashed -and $trashed.Rows[0].Links[0].Space -eq $first) "clicking the chip opened $first, and after Move to Trash the chip shows it trashed ($(Show-Row $trashed.Rows[0]))"
Check (-not $restored.Rows[0].Links[0].Trashed -and @(Get-Dump $work | Where-Object { $_ -ceq "space `"$first`"" }).Count -eq 1) "Restore on the chip brings the Space back ($(Show-Row $restored.Rows[0]))"

# A rename keeps its title when the view changes under it, and a click on
# the add field keeps both the title and the field's focus.
$renames = New-Data 'renames' 'work'
$null = Invoke-Flumen $renames (Save-Replay 'renames' @(
        Key 'ctrl-4'; Wait 'tasks-add'; Click 'tasks-view' 2; Wait 'task-title' 2
        Click 'task-title' 2 2; Wait 'task-rename'; Key 'ctrl-a'; Text 'Pay the rent'; Click 'tasks-view' 0; Wait 'tasks-add'
        Click 'tasks-view' 2; Wait 'task-title' 1
        Click 'task-title' 1 2; Wait 'task-rename'; Key 'ctrl-a'; Text 'Write it'; Click 'tasks-add'; Text 'Water plants'; Key 'enter'; Wait 'task-title' 3))
$renamed = @(Get-Dump $renames | Where-Object { $_ -like 'task *' })
Check ($renamed -contains 'task open "Pay the rent" due - line - links []') "changing the view while renaming keeps the typed title ($($renamed -join ' / '))"
Check ($renamed -contains "task open `"Write it`" due $(Day $nextMonth15) line - links []" -and $renamed -contains 'task open "Water plants" due - line - links []') 'a click on the add field while renaming keeps the typed title, and the add field keeps the focus it took'

# A tracked line, checked from the Tasks page after a restart with its
# document not loaded, reads back done in the Space's block.
$seededTasks = & "$examples\seed.exe" (Join-Path $Data 'tracked') --tasks 10
if ($LASTEXITCODE -ne 0) { throw 'seeding tasks failed' }
"seed: $seededTasks"
$line = New-Data 'line' 'tracked'
Check (@(Get-Dump $line | Where-Object { $_ -ceq 'done [] "Tracked line 0"' }).Count -eq 1) 'the seed has a checked tracked line'
$look = Invoke-Flumen $line (Save-Replay 'look' @(Key 'ctrl-4'; Wait 'tasks-done'; Wait 'tasks-add'))
$opened = $look.Snapshots[-1]
$lineIx = [array]::IndexOf(@($opened.Rows | ForEach-Object { $_.Title }), 'Tracked line 0')
$openCount = @($opened.Rows | Where-Object { -not $_.Done }).Count
Check ($lineIx -ge 0 -and $opened.Rows[$lineIx].Line -and $opened.Rows[$lineIx].Done -and $opened.Rows[$lineIx].Links[0].Space -eq '10 tasks') "the tracked line shows done in the Done group, its Space chip first ($(Show-Row $opened.Rows[$lineIx]))"
$uncheck = Invoke-Flumen $line (Save-Replay 'uncheck' @(Key 'ctrl-4'; Wait 'tasks-done'; Wait 'task-check' $lineIx; Click 'task-check' $lineIx; Pause 500; Wait 'task-check' 0))
Check (@(Get-Dump $line | Where-Object { $_ -ceq 'check [] "Tracked line 0"' }).Count -eq 1 -and (Last-View $uncheck 'all').Rows[0].Title -eq 'Tracked line 0') 'unchecking it on the Tasks page, with its document not loaded, unchecks the line in the Space'
$twice = Invoke-Flumen $line (Save-Replay 'twice' @(Key 'ctrl-4'; Wait 'task-check' 0; Click 'task-check' 0 2; Pause 500; Wait 'task-check' 0))
$twiceRow = (Last-View $twice 'all').Rows[0]
Check (@(Get-Dump $line | Where-Object { $_ -ceq 'check [] "Tracked line 0"' }).Count -eq 1 -and $twiceRow.Title -eq 'Tracked line 0' -and -not $twiceRow.Done) "two clicks on its box while its document loads check it and uncheck it again ($(Show-Row $twiceRow))"
$check = Invoke-Flumen $line (Save-Replay 'check' @(
        Key 'ctrl-4'; Wait 'task-check' 0; Click 'task-check' 0; Pause 8500
        # After its checkmark's beat the line is first in Done; chips are
        # numbered ten per row. The check's Undo bar floats over the foot of
        # the list for 8 seconds, over the Done group's chips, so the click
        # waits it out.
        Wait 'task-chip' ($openCount * 10); Click 'task-chip' ($openCount * 10); Wait 'note-more'; Click 'note-more'; Wait 'note-menu-trash'; Click 'note-menu-trash'; Key 'ctrl-4'; Wait 'tasks-done'; Wait 'task-restore-space' $openCount))
$lineDump = Get-Dump $line
Check (@($lineDump | Where-Object { $_ -ceq 'done [] "Tracked line 0"' }).Count -eq 0) 'the trashed Space leaves the dump of active Spaces'
$readOnly = @($check.Snapshots | Where-Object { $_.Rows | Where-Object { $_.Title -eq 'Tracked line 0' -and $_.ReadOnly } })[0]
Check ($readOnly -and @($readOnly.Rows | Where-Object { $_.Title -eq 'Tracked line 0' })[0].Links[0].Trashed) "in a trashed Space the tracked task is read only, its chip in the Trash ($(Show-Rows $readOnly))"
$restore = Invoke-Flumen $line (Save-Replay 'restore' @(Key 'ctrl-4'; Wait 'tasks-done'; Wait 'task-restore-space' $openCount; Click 'task-restore-space' $openCount; Pause 300; Wait 'tasks-add'))
$back = @($restore.Snapshots[-1].Rows | Where-Object { $_.Title -eq 'Tracked line 0' })[0]
$lineDump = Get-Dump $line
Check ($back -and -not $back.ReadOnly -and $back.Done -and @($lineDump | Where-Object { $_ -ceq 'done [] "Tracked line 0"' }).Count -eq 1 -and @($lineDump | Where-Object { $_ -ceq 'task done "Tracked line 0" due - line joined "10 tasks" links ["10 tasks"]' }).Count -eq 1) "checking it after a restart wrote the line done, and Restore the Space brings it back editable ($(Show-Row $back))"
Check ((Get-Db $line) -eq 'integrity=ok foreign-key-problems=0 task-problems=0') "the database is clean ($(Get-Db $line))"

# Promotion on Pages: the hover button, Ctrl+Shift+Enter, both ways of
# checking, opening a line from its chip, the Linked panel, and a tracked
# line deleted, undone, turned into a paragraph, and untracked.
$promote = New-Data 'promote' 'spaces'
$enters = @(1..40 | ForEach-Object { Key 'enter' })
$steps = @(
    Wait 'tree-note' 2; Click 'tree-note' 2; Wait 'note-name'
    Text '[] Buy bread'; Key 'enter'; Text 'Call the bank'; Key 'enter'; Text 'Water the plants'
    Key 'enter'; Key 'backspace'; $enters; Text '[] Post the letter'; Key 'ctrl-shift-enter'; Key 'ctrl-home'
    Hover 'check-line' 1; Wait 'line-button' 1; Click 'line-button' 1
    Key 'ctrl-shift-enter'; Key 'down'; Key 'down'; Key 'ctrl-shift-enter'
    Press-Box 0
    Key 'ctrl-4'; Wait 'tasks-add'; Click 'tasks-view' 2; Wait 'task-check' 2
    Click 'task-check' 1; Hover 'tasks-add'; Pause 3300
    (Mark 'chip' (Click 'task-chip' 0)); Wait 'line-mark' 43
    # The page's bar slid away as the line scrolled into view; a little
    # scrolling up brings it back.
    @{ wheel = -1 }; Wait 'space-linked'; Click 'space-linked'; Wait 'linked-task' 3; Click 'linked-check' 0; Pause 200
    Click 'linked-task' 3; Wait 'tasks-add'; Pause 200
    Key 'ctrl-2'; Wait 'note-name'; Press 1 13; Wait 'line-mark' 1; Key 'shift-down'; Key 'shift-end'; Key 'delete'; Pause 200
    Key 'ctrl-4'; Wait 'tasks-add'; Pause 200
    Key 'ctrl-2'; Wait 'note-name'; Press 1 13; Key 'ctrl-z'; Wait 'line-mark' 2
    Key 'ctrl-4'; Wait 'tasks-add'; Pause 200
    Key 'ctrl-2'; Wait 'note-name'; Press 2 0; Key 'backspace'; Pause 200
    Key 'ctrl-4'; Wait 'tasks-add'; Pause 200
    Key 'ctrl-2'; Wait 'note-name'; Press 1 13; Key 'ctrl-z'; Wait 'line-mark' 2; Press 2 16; Key 'ctrl-shift-enter'; Pause 200
    Key 'ctrl-4'; Wait 'tasks-add'
)
$run = Invoke-Flumen $promote (Save-Replay 'promote' $steps)
Check ($run.Steps.Count -eq @($steps | Where-Object { -not $_.Contains('pause') }).Count + 1) "the promotion replay ran all its steps and quit ($($run.Steps.Count) step lines)"
$lines = @($run.Lines | Where-Object { $_.Space -eq 'Seeded Space 1' })
function Find-Lines([scriptblock]$where) { @($lines | Where-Object $where)[0] }
Check ([bool](Find-Lines { $_.Caret -eq '0:0' -and $_.Buttons -eq '0,1' -and $_.Marks.Count -eq 0 })) "the task button shows on the caret's line and on the line under the pointer, and nowhere else"
$byKey = Find-Lines { $_.Marks.Count -eq 1 }
Check ((Show-Marks $byKey) -eq '43:Post the letter') "Ctrl+Shift+Enter tracks the caret's line, which then shows the mark ($(Show-Marks $byKey))"
$byButton = Find-Lines { (Show-Marks $_) -eq '1:Call the bank' }
Check ($byButton -and $byButton.Buttons -eq '0') "a click on the hover button tracks its line, which shows the mark in place of the button ($($byButton.Line))"
$checkedHere = Find-Lines { $_.Marks.Count -eq 3 -and $_.Marks[0].Done }
Check ((Show-Marks $checkedHere) -eq '0:Buy bread+ | 1:Call the bank | 2:Water the plants') "Ctrl+Shift+Enter tracks two more, and a click on the first line's box checks its task ($(Show-Marks $checkedHere))"
$tasksFirst = @($run.Snapshots | Where-Object { $_.View -eq 'all' })[0]
Check ((Show-Rows $tasksFirst) -eq 'Post the letter {line} - (Seeded Space 1) | Call the bank {line} - (Seeded Space 1) | Water the plants {line} - (Seeded Space 1) | [Done] Buy bread {done+line} - (Seeded Space 1)' -and $tasksFirst.Group -eq 'open:1') "on Tasks the checked line's task is in the Done group, and the others list with their Space chip ($(Show-Rows $tasksFirst); done group $($tasksFirst.Group))"
$chipAt = Step-Time $run $steps 'chip'
$opened = @($lines | Where-Object { $_.Time -ge $chipAt })[0]
Check ($opened.Caret -eq '43:15' -and (Show-Marks $opened) -eq '43:Post the letter') "a click on a tracked task's chip opens its Space with the caret at the end of its line, scrolled into view ($($opened.Line))"
$back = @($lines | Where-Object { $_.Time -ge $chipAt -and $_.Marks.Count -ge 2 })[0]
Check ((Show-Marks $back) -match '^0:Buy bread\+ \| 1:Call the bank\+ \| 2:Water the plants$') "the line checked on Tasks shows its box checked in the Space ($(Show-Marks $back))"
$panel = @($run.Linked | Where-Object { $_.Space -eq 'Seeded Space 1' -and $_.Open })
Check ($panel.Count -ge 2 -and $panel[0].Count -eq 4 -and (Show-Linked $panel[0]) -eq 'Post the letter | Call the bank+ | Buy bread+ | Water the plants') "Linked counts the Space's 4 tasks and opens a panel of them, oldest first ($(Show-Linked $panel[0]))"
Check ((Show-Linked $panel[1]) -eq 'Post the letter+ | Call the bank+ | Buy bread+ | Water the plants') "a click on a box in the panel checks its task ($(Show-Linked $panel[1]))"
$shown = @($run.Snapshots | Where-Object { $_.Highlight -ne '-' })[0]
$shownIx = [array]::IndexOf($run.Snapshots, $shown)
Check ($shown -and $shown.View -eq 'all' -and $shown.Rows[[int]$shown.Highlight].Title -eq 'Water the plants' -and $run.Snapshots[$shownIx + 1].Highlight -eq '-') "a click on a task in the panel goes to it on Tasks, highlighted for a moment ($($shown.Line))"
$water = [Collections.Generic.List[string]]::new()
foreach ($snap in $run.Snapshots | Where-Object { $_.View -eq 'all' }) {
    $row = @($snap.Rows | Where-Object { $_.Title -eq 'Water the plants' })[0]
    $state = if (-not $row) { 'gone' } elseif ($row.Line) { 'line' } else { "left ($(($row.Links | ForEach-Object { $_.Space }) -join ','))" }
    if (-not $water.Count -or $water[$water.Count - 1] -ne $state) { $water.Add($state) }
}
Check (($water -join ' / ') -eq 'line / left (Seeded Space 1) / line / left (Seeded Space 1) / gone') "Water the plants on Tasks: tracked, kept with its link when its line is deleted, tracked again on undo, left by Backspace at the line's start, back on undo, and gone once Ctrl+Shift+Enter untracks it ($($water -join ' / '))"
$untracked = $lines[-1]
Check ((Show-Marks $untracked) -eq '0:Buy bread+ | 1:Call the bank+' -and $untracked.Buttons -eq '2') "after Ctrl+Shift+Enter the line shows the button again, not the mark ($($untracked.Line))"
$promoteDump = Get-Dump $promote
$promoteTasks = @($promoteDump | Where-Object { $_ -like 'task *' })
$promoteLines = @($promoteDump | Where-Object { $_ -match '^(check|done) ' })
"dump:"; ($promoteLines + $promoteTasks) | ForEach-Object { "  $_" }
Check (($promoteLines -join "`n") -ceq (@('done [] "Buy bread"', 'done [] "Call the bank"', 'check [] "Water the plants"', 'done [] "Post the letter"') -join "`n")) 'the Space holds each line checked where it was checked'
Check (($promoteTasks -join "`n") -ceq (@(
            'task done "Post the letter" due - line joined "Seeded Space 1" links ["Seeded Space 1"]'
            'task done "Call the bank" due - line joined "Seeded Space 1" links ["Seeded Space 1"]'
            'task done "Buy bread" due - line joined "Seeded Space 1" links ["Seeded Space 1"]'
            'task deleted "Water the plants" due - line left "Seeded Space 1" links ["Seeded Space 1"]') -join "`n")) 'the file holds the tracked tasks, and the untracked one deleted'
Check ((Get-Db $promote) -eq 'integrity=ok foreign-key-problems=0 task-problems=0') "the database is clean ($(Get-Db $promote))"

$again = Invoke-Flumen $promote (Save-Replay 'promote-again' @(
        Key 'ctrl-2'; Wait 'line-mark' 0; Wait 'space-linked'; Key 'ctrl-4'; Wait 'tasks-add'; Wait 'task-check' 2))
$againLines = @($again.Lines | Where-Object { $_.Space -eq 'Seeded Space 1' })[-1]
$againPanel = @($again.Linked | Where-Object { $_.Space -eq 'Seeded Space 1' })[-1]
Check ((Show-Marks $againLines) -eq '0:Buy bread+ | 1:Call the bank+' -and $againPanel.Count -eq 3 -and -not $againPanel.Open) "after a restart the Space shows its marks, and Linked counts 3 with its panel closed ($(Show-Marks $againLines); $($againPanel.Line))"
Check ((Show-Rows (Last-View $again 'all')) -eq '[Done] Post the letter {done+line} - (Seeded Space 1) | [Done] Call the bank {done+line} - (Seeded Space 1) | [Done] Buy bread {done+line} - (Seeded Space 1)') "after a restart Tasks shows the three tracked tasks done ($(Show-Rows (Last-View $again 'all')))"

$mark = Invoke-Flumen (New-Data 'mark' 'promote') (Save-Replay 'mark' @(Key 'ctrl-2'; Wait 'line-mark' 1; Click 'line-mark' 1; Wait 'tasks-view' 2; Pause 300))
$marked = @($mark.Snapshots | Where-Object { $_.Highlight -ne '-' })
$markedTitles = @($marked | ForEach-Object { $_.Rows[[int]$_.Highlight].Title }) | Select-Object -Unique
Check ($marked.Count -ge 1 -and $marked[0].View -eq 'all' -and $marked[0].Group -eq 'open:3' -and ($markedTitles -join ',') -ceq 'Call the bank') "a click on a tracked line's mark opens Tasks with exactly its task highlighted, in the opened Done group ($($marked[0].Line); highlighted $($markedTitles -join ','))"

$other = Invoke-Flumen (New-Data 'other' 'promote') (Save-Replay 'other' @(Wait 'tree-note' 1; Click 'tree-note' 1; Wait 'note-name'))
$otherPanel = @($other.Linked)[-1]
Check ($otherPanel.Space -eq 'Seeded Space 2' -and $otherPanel.Count -eq 0) "a Space nothing links to hides Linked ($($otherPanel.Line))"

# A press on the Linked panel's controls leaves the keys with the editor.
$panel = New-Data 'panel' 'promote'
$steps = @(Key 'ctrl-2'; Wait 'note-name'; Click 'space-linked'; Wait 'linked-check' 0; Click 'linked-check' 0; Pause 200; Text 'zq'; Click 'linked-close'; Pause 200; Text 'xy'; Pause 300)
$run = Invoke-Flumen $panel (Save-Replay 'panel' $steps)
$typed = @(Get-Dump $panel | Where-Object { $_ -cmatch '^(check|done) \[\] "zqxyBuy bread"$' })
Check ($run.Steps.Count -eq @($steps | Where-Object { -not $_.Contains('pause') }).Count + 1 -and $typed.Count -eq 1) "after a click on a Linked task's box, and after one on Close, what is typed goes into the Space ($($typed -join ' / '))"

# A Linked panel longer than the window scrolls to its last task, which the
# Space's sessions follow.
$null = & "$examples\seed.exe" (Join-Path $Data 'many') --tasks 200
if ($LASTEXITCODE -ne 0) { throw 'seeding 200 tasks failed' }
$manyLinked = @(Get-Dump (Join-Path $Data 'many') | Where-Object { $_ -match '^task (open|done) .*"Linked Space 5"\]$' }).Count
$lastRow = $manyLinked - 1
$manySessions = @(Get-Dump (Join-Path $Data 'many') | Where-Object { $_ -match '^session \w+ (completed|stopped) .*"Linked Space 5".*\]$' }).Count
# Find opens the note by name, as the tree's order follows what was opened.
$openPanel = @(Key 'ctrl-k'; Wait 'search-field'; Text 'Linked Space 5'; Pause 600; Click 'search-row' 0; Wait 'space-linked'; Click 'space-linked'; Wait 'linked-task' 0)
$unscrolled = Invoke-Failing (Join-Path $Data 'many') (Save-Replay 'linked-unscrolled' @($openPanel; Wait 'linked-task' $lastRow))
Check ($manyLinked -ge 15 -and $unscrolled.Code -eq 3 -and $unscrolled.Reason -match "wait failed: linked-task $lastRow did not paint") "the last of Linked Space 5's $manyLinked tasks is past the bottom of its panel (exit $($unscrolled.Code): $($unscrolled.Reason))"
$scrolled = Invoke-Flumen (Join-Path $Data 'many') (Save-Replay 'linked-scrolled' @($openPanel; @{ scroll = 'linked-task'; nth = 0; notches = 5 }; Wait 'linked-task' $lastRow; Click 'linked-task' $lastRow; Wait 'tasks-view' 2))
$scrolledPanel = @($scrolled.Linked | Where-Object { $_.Open })[-1]
$shownLast = @($scrolled.Snapshots | Where-Object { $_.Highlight -ne '-' })[0]
Check ($scrolledPanel.Space -eq 'Linked Space 5' -and $scrolledPanel.Count -eq $manyLinked + $manySessions -and $shownLast -and $shownLast.Rows[[int]$shownLast.Highlight].Title -eq $scrolledPanel.Tasks[$lastRow].Title) "a wheel turn over the panel scrolls its rows, and the last one, $($scrolledPanel.Tasks[$lastRow].Title), takes a click that goes to it on Tasks, and Linked counts the tasks and the $manySessions sessions ($($scrolledPanel.Line))"

# Promotion on a canvas, which opens at launch here.
$canvas = New-Data 'canvas' 'spaces'
$canvasSteps = @(
    Wait 'note-name'; Press-View 240 160; Text '[] Feed the cat'
    Hover 'check-line' 0; Wait 'line-button' 0; Click 'line-button' 0
    Key 'enter'; Text 'Fix the tap'; Key 'ctrl-shift-enter'; Press-Box 0; Pause 200
    Key 'ctrl-4'; Wait 'tasks-add'; Click 'tasks-view' 2; Wait 'task-check' 0; Click 'task-check' 0; Hover 'tasks-add'; Pause 3300
    Key 'ctrl-2'; Wait 'line-mark' 1
)
$canvasRun = Invoke-Flumen $canvas (Save-Replay 'canvas' $canvasSteps)
$canvasLines = @($canvasRun.Lines | Where-Object { $_.Space -eq 'Seeded Space 3' })
Check ([bool](@($canvasLines | Where-Object { (Show-Marks $_) -eq '0:Feed the cat' })[0])) 'on a canvas a click on the hover button tracks the line'
Check ((Show-Marks $canvasLines[-1]) -eq '0:Feed the cat+ | 1:Fix the tap+') "on a canvas Ctrl+Shift+Enter tracks the caret's line, its box checks its task, and a check on Tasks checks the line ($(Show-Marks $canvasLines[-1]))"
$canvasTasks = @($canvasRun.Snapshots | Where-Object { $_.View -eq 'all' })[0]
Check ((Show-Rows $canvasTasks) -eq 'Fix the tap {line} - (Seeded Space 3) | [Done] Feed the cat {done+line} - (Seeded Space 3)' -and $canvasTasks.Group -eq 'open:1') "on Tasks the canvas line checked in its box is done, and the other lists with its chip ($(Show-Rows $canvasTasks); done group $($canvasTasks.Group))"
$canvasDump = @(Get-Dump $canvas | Where-Object { $_ -match '^(done|check|task) ' })
Check (($canvasDump -join "`n") -ceq (@('done [] "Feed the cat"', 'done [] "Fix the tap"', 'task done "Feed the cat" due - line joined "Seeded Space 3" links ["Seeded Space 3"]', 'task done "Fix the tap" due - line joined "Seeded Space 3" links ["Seeded Space 3"]') -join "`n")) "the canvas's file holds both lines and their tasks done ($($canvasDump -join ' / '))"

# A line opened from Tasks takes the keys on a canvas, whatever the canvas
# was doing before: a box picked by a rectangle, which Delete would
# remove, and a click on empty canvas, where typing would start a box.
$reveal = New-Data 'canvas-reveal' 'canvas'
$null = Invoke-Flumen $reveal (Save-Replay 'canvas-reveal' @(
        Wait 'note-name'; Press-View 240 400; Text 'Box A'; Key 'escape'
        @{ down = [ordered]@{ x = 200; y = 370 } }; @{ move = [ordered]@{ x = 400; y = 405 } }; @{ move = [ordered]@{ x = 600; y = 440 } }; @{ up = [ordered]@{ x = 600; y = 440 } }
        Click 'rail' 3; Wait 'tasks-done'; Wait 'task-chip' 0; Click 'task-chip' 0; Wait 'line-mark' 1; Key 'delete'; Pause 200
        Press-View 700 560
        Open-Tasks; Wait 'task-chip' 0; Click 'task-chip' 0; Wait 'line-mark' 1; Text ' soon'; Pause 200))
$revealDump = @(Get-Dump $reveal | Where-Object { $_ -match '^(box|p|done|check) ' -and $_ -cne 'p [] ""' })
Check (Test-DumpLines $revealDump @('box 0 200,107 196', 'done [] "Feed the cat"', 'done [] "Fix the tap soon"', 'box 1 200,347 196', 'p [] "Box A"')) "opening a canvas line from Tasks after picking another box leaves that box to Delete, and after a click on empty canvas types at the line's end ($($revealDump -join ' / '))"

# The board's empty Add column field: still there when the window comes back
# from behind another one, and closed by a click elsewhere, also when that
# click is what brings the window back.
$left = New-Data 'left' 'spaces'
$leftSteps = @(
    Open-Tasks; Click 'tasks-mode' 1; Wait 'board'
    Click 'board-add-column'; Wait 'board-add-column-field'
    @{ active = $true }; @{ active = $false }; Wait 'board-add-column-field'
    @{ active = $true; by = 'board-filter-dues' }; Wait 'board-add-column')
[void](Invoke-Flumen $left (Save-Replay 'left' $leftSteps))
Check $true 'the Add column field waits while the window is behind another one, and a click elsewhere closes it'

if ($Shots) {
    . "$PSScriptRoot\win.ps1"
    New-Item -ItemType Directory -Force $Shots | Out-Null
    $shotData = New-Data 'shots' 'work'
    function Save-Shot([string]$from, [string]$name, [string]$theme, [object[]]$shotSteps) {
        $dir = New-Data "shot-$theme-$name" $from
        $replay = Save-Replay "shot-$theme-$name" $shotSteps -gap 80 -quitAfter 6000
        $p = Start-Flumen $dir $replay @('--theme', $theme, '--clock-offset', "$($daysToMonday * 86400000)")
        try {
            $h = Wait-Window -ProcessId $p.Id
            Start-Sleep -Milliseconds (2500 + 80 * @($shotSteps).Count)
            Save-WindowShot $h (Join-Path $Shots "$name-$theme.png")
        } finally {
            if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
        }
    }
    foreach ($theme in 'light', 'dark') {
        foreach ($shot in @(
                , @('all', @(Click 'tasks-view' 2; Wait 'tasks-add'))
                , @('today', @(Click 'tasks-view' 0; Wait 'tasks-add'))
                , @('upcoming', @(Click 'tasks-view' 1; Wait 'tasks-add'))
                , @('date-menu', @(Click 'tasks-view' 2; Wait 'task-due' 0; Click 'task-due' 0; Wait 'date-today'))
                , @('picker', @(Click 'tasks-view' 2; Wait 'task-title' 0; @{ click = 'task-title'; nth = 0; clicks = 1; button = 'right' }; Wait 'task-menu-link'; Click 'task-menu-link'; Wait 'picker-field'; Text 'seeded'))
                , @('trashed-chip', @(Click 'tasks-view' 2; Wait 'task-chip' 0; Click 'task-chip' 0; Wait 'note-more'; Click 'note-more'; Wait 'note-menu-trash'; Click 'note-menu-trash'; Key 'ctrl-4'; Wait 'task-chip-restore' 0; Hover 'tasks-add'))
            )) {
            Save-Shot 'shots' "tasks-$($shot[0])" $theme (@(Key 'ctrl-4'; Wait 'tasks-add') + $shot[1])
        }
        Save-Shot 'promote' 'space-button' $theme @(Key 'ctrl-2'; Wait 'line-mark' 0; Press 3 0; Hover 'check-line' 2; Wait 'line-button' 2)
        Save-Shot 'promote' 'space-linked' $theme @(Key 'ctrl-2'; Wait 'space-linked'; Press 3 0; Click 'space-linked'; Wait 'linked-task' 2; Hover 'note-name')
        Save-Shot 'canvas' 'canvas-marks' $theme @(Wait 'line-mark' 1; Hover 'note-name')
    }
    "screenshots: $Shots"
}

if ($script:failures -gt 0) { "check-tasks failed: $script:failures of $($script:passes + $script:failures) checks"; exit 1 }
"check-tasks passed: $script:passes checks"
