# Proves the Focus page and the timer in the running app: each mode, pause
# and resume, stop and reset in focus, in a break, and in Waiting, a
# Pomodoro through a short break and a long break, an advance past the end
# with no tick between, the window title in each state, one chime per end,
# what a session works on through Working on and a task's Focus button, the
# history by day, a restart while running, while paused, and after an end
# passed while closed, and a clock moved back. Then, in real time, the
# window minimized for 30 seconds and the process frozen for 20. The
# playlist's link is checked too: a replay prints what it would open.
#   pwsh -File scripts/check-focus.ps1 [-Shots <folder>]
# It sends no input through Windows and never takes the foreground, so it
# can run while someone else uses this PC. Every launch passes
# --no-activate and drives the window with --replay, whose click, hover,
# and wait steps name probes the page paints. A probe that hasn't painted
# fails the replay with exit code 3. Minimizing is ShowWindow, a message to
# the window, and freezing is NtSuspendProcess, neither of them input.
#
# Launches pass --report-focus. When the app quits it prints each state of
# the timer the ticker showed (its state, mode, phase, shown time, window
# title, picks, and Pomodoro count) with the wall clock, the Focus page's
# history by day, and a sound line each time the chime would have played,
# naming the verb that found the end. A replay never plays the sound. The
# checks read those, the dump, and check_db. With -Shots it also saves
# PrintWindow captures of the Focus page idle, running, paused, waiting,
# with the settings menu and its switches, with the task picker, with a
# history, and with a session's +n chips open, and of a Space's Linked
# panel with its task and session, in light and in dark.
param(
    [string]$Exe = 'target\release\flumen.exe',
    [string]$Data = (Join-Path ([IO.Path]::GetTempPath()) 'flumen-check-focus'),
    [string]$Shots
)

$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
Set-Location (Split-Path $PSScriptRoot -Parent)

cargo build --release -q -p flumen -p flumen-store --bins --examples
if ($LASTEXITCODE -ne 0) { throw 'build failed' }
$exePath = (Resolve-Path $Exe).Path
$examples = Join-Path (Split-Path $exePath -Parent) 'examples'
$utf8 = [Text.UTF8Encoding]::new($false)
$dot = [char]0xb7

Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
using System.Text;
public static class FocusFreeze {
    [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int cmd);
    [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr h);
    [DllImport("ntdll.dll")] public static extern int NtSuspendProcess(IntPtr process);
    [DllImport("ntdll.dll")] public static extern int NtResumeProcess(IntPtr process);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowTextW(IntPtr h, StringBuilder s, int n);
    public static string Title(IntPtr h) { var s = new StringBuilder(256); GetWindowTextW(h, s, 256); return s.ToString(); }
}
'@

# The history counts by day, and the replays move the clock up to an hour on
# and five minutes back. Close to midnight a run would cross into another
# day, so there every launch starts ten minutes into the next one.
$now = Get-Date
$clockStart = if ($now.AddMinutes(-10).Date -eq $now.AddHours(2).Date) { 0 } else { [long]($now.AddHours(2).Date.AddMinutes(10) - $now).TotalMilliseconds }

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
function Get-Db([string]$dir) { & "$examples\check_db.exe" $dir }
function Sessions([string]$dir) { @(Get-Dump $dir | Where-Object { $_ -like 'session *' }) }

function Unquote([string]$s) { $s -replace '\\"', '"' -replace '\\\\', '\' }
# 24:13 or 1:02:03 as seconds.
function Seconds([string]$shown) {
    $parts = @($shown -split ':' | ForEach-Object { [int]$_ })
    $total = 0
    foreach ($part in $parts) { $total = $total * 60 + $part }
    $total
}

# The timer's snapshots, the history's, and the sounds, in order.
function Read-Report([string[]]$lines) {
    $timer = [Collections.Generic.List[object]]::new()
    $history = [Collections.Generic.List[object]]::new()
    $sounds = [Collections.Generic.List[object]]::new()
    $faces = [Collections.Generic.List[object]]::new()
    $toasts = [Collections.Generic.List[object]]::new()
    $linked = [Collections.Generic.List[object]]::new()
    $q = '"((?:[^"\\]|\\.)*)"'
    foreach ($line in $lines) {
        if ($line -match "^timer snapshot=\d+ state=(\w+) mode=(\w+) phase=(\S+) shown=(\S+) title=$q task=(?:-|$q) spaces=\d+ cycle=(\d+) ends=\S+ clock=\d+ unix-ms=(\d+)$") {
            $timer.Add([pscustomobject]@{
                    State = $Matches[1]; Mode = $Matches[2]; Phase = $Matches[3]; Shown = $Matches[4]; Seconds = Seconds $Matches[4]
                    Title = Unquote $Matches[5]; Task = $(if ($Matches[6]) { Unquote $Matches[6] } else { $null })
                    Cycle = [int]$Matches[7]; Time = [long]$Matches[8]; Spaces = [Collections.Generic.List[string]]::new(); Line = $line
                })
        } elseif ($line -match "^timer-pick space=$q$") {
            $timer[$timer.Count - 1].Spaces.Add((Unquote $Matches[1]))
        } elseif ($line -match '^history snapshot=\d+ days=(\d+) rows=(\d+) unix-ms=(\d+)$') {
            $history.Add([pscustomobject]@{ Days = [Collections.Generic.List[object]]::new(); Rows = [Collections.Generic.List[object]]::new(); Line = $line })
        } elseif ($line -match "^history-day ix=\d+ heading=$q total=$q total-ms=(\d+) rows=(\d+)$") {
            $history[$history.Count - 1].Days.Add([pscustomobject]@{ Heading = Unquote $Matches[1]; Total = Unquote $Matches[2]; TotalMs = [long]$Matches[3]; Count = [int]$Matches[4] })
        } elseif ($line -match "^history-row ix=\d+ day=(\d+) time=(\S+) focused=$q worked-ms=(\d+) mode=(\w+) ending=(\w+) task=(?:-|$q) links=\d+$") {
            $history[$history.Count - 1].Rows.Add([pscustomobject]@{
                    Day = [int]$Matches[1]; Time = $Matches[2]; Focused = Unquote $Matches[3]; WorkedMs = [long]$Matches[4]
                    Mode = $Matches[5]; Ending = $Matches[6]; Task = $(if ($Matches[7]) { Unquote $Matches[7] } else { $null })
                    Links = [Collections.Generic.List[object]]::new()
                })
        } elseif ($line -match "^history-link row=(\d+) space=$q trashed=(\w+)$") {
            $history[$history.Count - 1].Rows[[int]$Matches[1]].Links.Add([pscustomobject]@{ Space = Unquote $Matches[2]; Trashed = $Matches[3] -eq 'true' })
        } elseif ($line -match '^focus-face snapshot=\d+ state=(\w+) shown=(\S+) unix-ms=(\d+)$') {
            $faces.Add([pscustomobject]@{ State = $Matches[1]; Shown = $Matches[2]; Seconds = Seconds $Matches[2]; Time = [long]$Matches[3] })
        } elseif ($line -match "^linked snapshot=\d+ space=$q count=(\d+) open=(\w+) unix-ms=\d+$") {
            $linked.Add([pscustomobject]@{ Space = Unquote $Matches[1]; Count = [int]$Matches[2]; Open = $Matches[3] -eq 'true'; Tasks = [Collections.Generic.List[string]]::new(); Sessions = [Collections.Generic.List[string]]::new(); Line = $line })
        } elseif ($line -match "^linked-task ix=\d+ title=$q done=(\w+)$") {
            $linked[$linked.Count - 1].Tasks.Add("$(Unquote $Matches[1])$(if ($Matches[2] -eq 'true') { '+' })")
        } elseif ($line -match "^linked-session ix=\d+ when=$q focused=$q mode=(\w+) task=(?:-|$q)$") {
            $linked[$linked.Count - 1].Sessions.Add("$(Unquote $Matches[1]) $(Unquote $Matches[2]) $($Matches[3]) $(if ($Matches[4]) { Unquote $Matches[4] } else { '-' })")
        } elseif ($line -match "^toast verb=(\w+) title=$q body=$q unix-ms=(\d+)$") {
            $toasts.Add([pscustomobject]@{ Verb = $Matches[1]; Title = Unquote $Matches[2]; Body = Unquote $Matches[3]; Time = [long]$Matches[4] })
        } elseif ($line -match '^sound verb=(\w+) unix-ms=(\d+)$') {
            $sounds.Add([pscustomobject]@{ Verb = $Matches[1]; Time = [long]$Matches[2] })
        }
    }
    $times = @{}
    foreach ($line in $lines) { if ($line -match '^replay step=(\d+) \S+ unix-ms=(\d+)$') { $times[[int]$Matches[1]] = [long]$Matches[2] } }
    [pscustomobject]@{
        Timer = $timer.ToArray()
        History = $history.ToArray()
        Sounds = $sounds.ToArray()
        Faces = $faces.ToArray()
        Toasts = $toasts.ToArray()
        Linked = $linked.ToArray()
        Layout = @($lines | Where-Object { $_ -match '^focus-layout ' } | ForEach-Object {
                $n = '(-?\d+\.\d+)'
                if ($_ -match "^focus-layout page=${n}x$n card=${n}x$n line-top=$n line-bottom=$n scale=$n unix-ms=(\d+)$") {
                    $c = [Globalization.CultureInfo]::InvariantCulture
                    [pscustomobject]@{ PageW = [double]::Parse($Matches[1], $c); PageH = [double]::Parse($Matches[2], $c)
                        CardW = [double]::Parse($Matches[3], $c); CardH = [double]::Parse($Matches[4], $c)
                        LineTop = [double]::Parse($Matches[5], $c); LineBottom = [double]::Parse($Matches[6], $c)
                        Scale = [double]::Parse($Matches[7], $c); Time = [long]$Matches[8]; Line = $_ }
                } })
        Steps = @($lines | Where-Object { $_ -like 'replay step=*' })
        Opened = @($lines | Where-Object { $_ -like 'link-open *' })
        StepTimes = $times
        Offset = [long](@($lines | Where-Object { $_ -like 'clock-offset=*' }) -join '' -replace 'clock-offset=', '')
    }
}

# A timer snapshot as one line: state, phase, shown time, picks, and count.
function Show-Timer($t) {
    if (-not $t) { return '(none)' }
    $picks = @(if ($t.Task) { $t.Task }) + @($t.Spaces) -join ','
    "$($t.State)/$($t.Mode)/$($t.Phase) $($t.Shown) [$picks] cycle $($t.Cycle)"
}
function Show-History($h) {
    if (-not $h) { return '(none)' }
    $rows = @($h.Rows | ForEach-Object { "$($_.Focused) $($_.Mode) $($_.Ending) $(if ($_.Task) { $_.Task } else { '-' }) ($(@($_.Links | ForEach-Object { "$(if ($_.Trashed) { '~' })$($_.Space)" }) -join ','))" }) -join ' | '
    $days = @($h.Days | ForEach-Object { "$($_.Heading) $($_.Total)" }) -join ', '
    "${days}: $rows"
}
# The run of distinct states the timer went through.
function States($run) {
    $seen = [Collections.Generic.List[string]]::new()
    foreach ($t in $run.Timer) {
        $s = "$($t.State)/$($t.Phase)"
        if (-not $seen.Count -or $seen[$seen.Count - 1] -ne $s) { $seen.Add($s) }
    }
    $seen -join ' > '
}
function Titles($run) {
    $seen = [Collections.Generic.List[string]]::new()
    foreach ($t in $run.Timer) {
        $title = $t.Title -replace '\d+:\d\d(:\d\d)?', 'mm:ss'
        if (-not $seen.Count -or $seen[$seen.Count - 1] -ne $title) { $seen.Add($title) }
    }
    $seen -join ' | '
}

function Save-Replay([string]$name, [object[]]$steps, [int]$gap = 120, [int]$quitAfter = 300) {
    $t = 0
    $timed = foreach ($s in $steps) {
        if ($s.Contains('pause')) { $t += $s.pause; continue }
        # A step marked together runs in the same turn as the one before.
        if ($s.Contains('together')) { $t -= $gap }
        $s.at = $t; $t += $gap; $s
    }
    if ($quitAfter -ge 0) { $timed = @($timed) + @{ at = $t - $gap + $quitAfter; quit = $true } }
    # The parser refuses a key a step's kind does not read, so the script's
    # own notes on a step stay out of the file.
    $written = foreach ($s in $timed) {
        $step = @{}
        foreach ($key in $s.Keys) { if ($key -notin @('mark', 'together')) { $step[$key] = $s[$key] } }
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
    if ($Extra -notcontains '--clock-offset') { $Extra += '--clock-offset', "$clockStart" }
    foreach ($a in @('--no-companion', '--data-dir', $dir, '--no-activate', '--replay', $replay, '--report-focus') + $Extra) { $psi.ArgumentList.Add($a) }
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.StandardOutputEncoding = $utf8
    $psi.UseShellExecute = $false
    [Diagnostics.Process]::Start($psi)
}

# Waits for a launch's replay to quit, and returns the parsed report.
function Complete-Flumen($p, [string]$replay) {
    $stdout = $p.StandardOutput.ReadToEndAsync()
    $stderr = $p.StandardError.ReadToEndAsync()
    try {
        if (-not $p.WaitForExit(180000)) { throw "flumen did not quit after $replay" }
    } finally {
        if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
    }
    if ($p.ExitCode -ne 0 -or $stderr.Result.Trim()) { throw "flumen exited $($p.ExitCode) after ${replay}: $($stderr.Result)" }
    Read-Report @($stdout.Result -split "`r?`n" | Where-Object { $_ })
}

function Invoke-Flumen([string]$dir, [string]$replay, [string[]]$Extra = @()) {
    Complete-Flumen (Start-Flumen $dir $replay $Extra) $replay
}

function New-Data([string]$name, [string]$from) {
    $dir = Join-Path $Data $name
    Copy-Item -Recurse (Join-Path $Data $from) $dir
    $dir
}

function Click([string]$probe, [int]$nth = 0) { @{ click = $probe; nth = $nth; clicks = 1 } }
function RightClick([string]$probe, [int]$nth = 0) { @{ click = $probe; nth = $nth; button = 'right' } }
function Hover([string]$probe, [int]$nth = 0) { @{ hover = $probe; nth = $nth } }
function Wait([string]$probe, [int]$nth = 0) { @{ wait = $probe; nth = $nth } }
function Key([string]$key) { @{ key = $key } }
function Text([string]$text) { @{ text = $text } }
function Pause([int]$ms) { @{ pause = $ms } }
function Advance([string]$by) { @{ advance = $by } }
function Together([hashtable]$step) { $step.together = $true; $step }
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
# A step prints its time once it has run, in the same millisecond as the
# snapshots it made or a later one, so what a step made is what came after
# the step before it.
function Step-Start($run, [object[]]$steps, [string]$mark) {
    $ix = 0
    foreach ($s in $steps) {
        if ($s.Contains('pause')) { continue }
        if ($s.mark -eq $mark) { return $run.StepTimes[$ix - 1] }
        $ix++
    }
    throw "no step marked $mark"
}
# Clicks a probe n times.
function Clicks([string]$probe, [int]$n) { @(1..$n | ForEach-Object { Click $probe }) }
function Open-Focus { (Key 'ctrl-3'), (Wait 'focus-gear') }
# The history sits under the card, below the window's foot, until the page
# scrolls: a click on the History line brings it up under that line.
function To-History { (Wait 'focus-history'), (Click 'focus-history'), (Pause 200) }
function Add([string]$title) { (Click 'tasks-add'), (Text $title), (Key 'enter') }
# The snapshots taken between two step marks.
function Between($run, [object[]]$steps, [string]$from, [string]$to) {
    $a = Step-Start $run $steps $from
    $b = Step-Time $run $steps $to
    @($run.Timer | Where-Object { $_.Time -gt $a -and $_.Time -le $b })
}

Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $Data | Out-Null
$seeded = & "$examples\seed.exe" (Join-Path $Data 'spaces') 3
if ($LASTEXITCODE -ne 0) { throw 'seeding failed' }
"seed: $seeded"

# Each mode, pause and resume, stop and reset in focus, and a clock moved
# back.
$modes = New-Data 'modes' 'spaces'
$steps = @(
    Open-Focus
    (Mark 'start' (Click 'focus-start')); Pause 2300
    (Mark 'pause' (Click 'focus-pause')); Pause 2000
    (Mark 'resume' (Click 'focus-resume')); Pause 1500
    (Mark 'stop' (Click 'focus-stop'))
    Click 'focus-mode' 1; (Mark 'stopwatch' (Click 'focus-start')); Pause 2300
    (Mark 'back' (Advance '-5m')); Pause 2500
    (Mark 'forward' (Advance '5m')); Pause 1500
    (Mark 'stopwatch-stop' (Click 'focus-stop'))
    Click 'focus-mode' 2; (Mark 'countdown' (Click 'focus-start')); Pause 1200
    (Mark 'countdown-end' (Advance '10m')); Wait 'focus-stop'; Pause 1200; Click 'focus-stop'; Wait 'focus-start'; Pause 300
    Click 'focus-mode' 0; (Mark 'reset-start' (Click 'focus-start')); Pause 1500
    (Mark 'reset' (Click 'focus-reset')); Wait 'focus-start'
)
$run = Invoke-Flumen $modes (Save-Replay 'modes' $steps)
Check ($run.Steps.Count -eq @($steps | Where-Object { -not $_.Contains('pause') }).Count + 1) "the replay ran all its steps and quit ($($run.Steps.Count) step lines)"
$idle = $run.Timer[0]
Check ((Show-Timer $idle) -eq 'idle/pomodoro/- 25:00 [] cycle 0' -and $idle.Title -eq 'Flumen') "the page opens idle on a 25-minute Pomodoro, titled Flumen ($($idle.Line))"
$pomodoro = Between $run $steps 'start' 'pause'
$shown = @($pomodoro | Where-Object { $_.State -eq 'running' } | ForEach-Object { $_.Shown }) -join ','
Check ($shown -eq '25:00,24:59,24:58') "a Pomodoro counts down from 25:00 a second at a time ($shown)"
$ticks = @($pomodoro | Where-Object { $_.State -eq 'running' })
$gaps = @(for ($i = 1; $i -lt $ticks.Count; $i++) { $ticks[$i].Time - $ticks[$i - 1].Time })
Check ($gaps.Count -eq 2 -and @($gaps | Where-Object { $_ -lt 990 -or $_ -gt 1060 }).Count -eq 0) "each second turns about a second after the last ($($gaps -join ', ') ms)"
Check ($ticks[1].Title -ceq "24:59 $dot Flumen") "while it runs the title is the time left ($($ticks[1].Title))"
$paused = @(Between $run $steps 'pause' 'resume' | Where-Object { $_.State -eq 'paused' })
Check ($paused.Count -eq 1 -and $paused[0].Shown -eq '24:58' -and $paused[0].Title -ceq "Paused 24:58 $dot Flumen") "Pause holds the time for its 2 s, and the title says Paused ($(@($paused | ForEach-Object { $_.Line }) -join ' / '))"
$resumed = @(Between $run $steps 'resume' 'stop' | Where-Object { $_.State -eq 'running' } | ForEach-Object { $_.Shown }) -join ','
Check ($resumed -like '24:58,24:57,*') "Resume counts on from where it paused ($resumed)"
$stopped = @(Between $run $steps 'stop' 'stopwatch' | Where-Object { $_.State -ne 'running' })[0]
Check ((Show-Timer $stopped) -eq 'idle/pomodoro/- 25:00 [] cycle 0' -and $stopped.Title -eq 'Flumen') "Stop goes back to idle, titled Flumen ($($stopped.Line))"

$watch = @(Between $run $steps 'stopwatch' 'stopwatch-stop' | Where-Object { $_.Mode -eq 'stopwatch' -and $_.State -eq 'running' })
$watchShown = @($watch | ForEach-Object { $_.Shown }) -join ','
$decreasing = @(for ($i = 1; $i -lt $watch.Count; $i++) { if ($watch[$i].Seconds -lt $watch[$i - 1].Seconds) { $watch[$i].Shown } })
Check ($watch[0].Shown -eq '00:00' -and $watch[1].Shown -eq '00:01' -and $watch[1].Title -ceq "00:01 $dot Flumen" -and $decreasing.Count -eq 0) "a stopwatch counts up, titled with the time so far, and never counts down ($watchShown)"
$back = Step-Time $run $steps 'back'
$forward = Step-Time $run $steps 'forward'
$standing = @($watch | Where-Object { $_.Time -ge $back -and $_.Time -lt $forward })
$beforeBack = @($watch | Where-Object { $_.Time -lt $back })[-1]
Check ($standing.Count -eq 0 -and $beforeBack.Shown -eq '00:02') "with the clock moved back 5 minutes the time stands at $($beforeBack.Shown) for 2.5 s instead of running backward"
$countdown = @(Between $run $steps 'countdown' 'countdown-end' | Where-Object { $_.Mode -eq 'countdown' -and $_.State -eq 'running' })
Check ($countdown[0].Shown -eq '10:00' -and $countdown[1].Shown -eq '09:59') "a countdown runs down from its 10 minutes ($(@($countdown | ForEach-Object { $_.Shown }) -join ','))"
$afterCountdown = @($run.Timer | Where-Object { $_.Time -ge (Step-Time $run $steps 'countdown-end') })[0]
Check ((Show-Timer $afterCountdown) -eq 'finished/countdown/- 00:00 [] cycle 0' -and $run.Sounds.Count -eq 1 -and $run.Sounds[0].Verb -eq 'tick') "a countdown that runs out waits at zero for the session to be ended and the chime sounds once ($($afterCountdown.Line); $($run.Sounds.Count) sound lines)"
$soundAfter = $run.Sounds[0].Time - (Step-Time $run $steps 'countdown-end')
Check ($soundAfter -ge 0 -and $soundAfter -le 1100) "the chime came within a second of the end ($soundAfter ms)"
$history = $run.History[-1]
Check ((Show-History $history) -match '^Today 10 min: 10 min countdown completed - \(\) \| (<1 min|1 min) stopwatch stopped - \(\) \| (<1 min) pomodoro stopped - \(\)$') "the history lists the countdown, the stopwatch, and the stopped Pomodoro newest first under Today with its total, and Reset left none ($(Show-History $history))"
$sessions = @(Sessions $modes)
"  sessions: $($sessions -join ' / ')"
Check ($sessions.Count -eq 3 -and $sessions[0] -match '^session pomodoro stopped (\d+)ms task - links \[\]$' -and [int]$Matches[1] -ge 3500 -and [int]$Matches[1] -le 4500) "Stop records the Pomodoro's focused time without the pause ($($sessions[0]))"
Check ($sessions[2] -ceq 'session countdown completed 600000ms task - links []' -and $sessions[1] -match '^session stopwatch stopped (\d+)ms') "the countdown completed its 10 minutes and the stopwatch is recorded stopped ($($sessions[1]))"
Check ((Get-Db $modes) -eq 'integrity=ok foreign-key-problems=0 task-problems=0') "the database is clean ($(Get-Db $modes))"

# A Pomodoro through short and long breaks with small lengths, stop and
# reset in a break and in Waiting, an end found by Pause, and the sound off.
$cycle = New-Data 'cycle' 'spaces'
$steps = @(
    Open-Focus; Click 'focus-gear'; Wait 'pref-focus-less'
    Clicks 'pref-focus-less' 12; Clicks 'pref-short-less' 4; Clicks 'pref-long-less' 9; Clicks 'pref-every-less' 2; Click 'pref-notify'; Key 'escape'
    Click 'focus-start'; (Mark 'end1' (Advance '1m')); Wait 'focus-next'
    Click 'focus-next'; Wait 'focus-pause'; Advance '1m'; Wait 'focus-next'
    Click 'focus-next'; Wait 'focus-pause'; Advance '1m'; Wait 'focus-next'
    Click 'focus-next'; Wait 'focus-pause'; Advance '2m'; Wait 'focus-next'
    Click 'focus-next'; Wait 'focus-pause'; Pause 300; (Mark 'no-tick' (Advance '1m')); Together (Click 'focus-pause'); Wait 'focus-next'
    (Mark 'stop-waiting' (Click 'focus-stop')); Wait 'focus-start'
    Click 'focus-start'; Advance '1m'; Wait 'focus-next'; Click 'focus-next'; Wait 'focus-pause'; (Mark 'reset-break' (Click 'focus-reset')); Wait 'focus-start'
    Click 'focus-start'; Advance '1m'; Wait 'focus-next'; Click 'focus-next'; Wait 'focus-pause'; (Mark 'stop-break' (Click 'focus-stop')); Wait 'focus-start'
    Click 'focus-start'; Advance '1m'; Wait 'focus-next'; (Mark 'reset-waiting' (Click 'focus-reset')); Wait 'focus-start'
    Click 'focus-gear'; Wait 'pref-sound'; Click 'pref-sound'; Key 'escape'
    (Mark 'quiet' (Click 'focus-start')); Advance '1m'; Wait 'focus-next'; Pause 300
)
$run = Invoke-Flumen $cycle (Save-Replay 'cycle' $steps -gap 60)
Check ($run.Steps.Count -eq @($steps | Where-Object { -not $_.Contains('pause') }).Count + 1) "the cycle replay ran all its steps and quit ($($run.Steps.Count) step lines)"
$prefs = @(Get-Dump $cycle | Where-Object { $_ -like 'prefs *' })
"  $prefs"
$states = States $run
$expected = @(
    'idle/-', 'running/focus', 'waiting/short', 'running/short', 'waiting/focus', 'running/focus', 'waiting/long', 'running/long', 'waiting/focus'
    'running/focus', 'waiting/short', 'idle/-'
    'running/focus', 'waiting/short', 'running/short', 'idle/-'
    'running/focus', 'waiting/long', 'running/long', 'idle/-'
    'running/focus', 'waiting/short', 'idle/-'
    'running/focus', 'waiting/long')
Check ($states -eq ($expected -join ' > ')) "with 1-minute intervals and a long break every 2, the phases go focus, short break, focus, long break, and the count carries through Reset and starts again at Stop ($states)"
$waits = @($run.Timer | Where-Object { $_.State -eq 'waiting' } | ForEach-Object { "$($_.Phase) $($_.Shown) c$($_.Cycle)" } | Select-Object -Unique)
Check ((($waits | Select-Object -First 4) -join ', ') -eq 'short 01:00 c1, focus 01:00 c1, long 02:00 c0, focus 01:00 c0') "Waiting shows the next phase's length, and the long break comes on the second interval and starts the count again ($($waits -join ', '))"
$titles = Titles $run
$expectTitles = @($expected | ForEach-Object {
        switch -Wildcard ($_) { 'idle/*' { 'Flumen' } 'running/*' { "mm:ss $dot Flumen" } 'waiting/focus' { "Back to focus $dot Flumen" } default { "Break time $dot Flumen" } }
    }) -join ' | '
Check ($titles -ceq $expectTitles) "the title follows: the time while running, Break time and Back to focus while waiting, Flumen when idle ($titles)"
$noTick = $run.Sounds | Where-Object { $_.Time -ge (Step-Time $run $steps 'no-tick') } | Select-Object -First 1
Check ($noTick.Verb -eq 'pause' -and @($run.Timer | Where-Object { $_.Time -ge (Step-Time $run $steps 'no-tick') -and $_.State -eq 'paused' }).Count -eq 0) "Pause in the same turn as an advance past the end finds the interval ended, and doesn't pause it (sound by $($noTick.Verb))"
$quiet = Step-Time $run $steps 'quiet'
$verbs = @($run.Sounds | ForEach-Object { $_.Verb }) -join ','
Check ($verbs -eq 'tick,tick,tick,tick,pause,tick,tick,tick' -and @($run.Sounds | Where-Object { $_.Time -ge $quiet }).Count -eq 0) "the chime sounds once for each of the 8 ends, and not after the sound is turned off ($verbs)"
$toastLines = @($run.Toasts | ForEach-Object { "$($_.Verb): $($_.Title) / $($_.Body)" })
$short = 'Focus interval done / Time for a short break.'; $long = 'Focus interval done / Time for a long break.'; $again = 'Break over / Time to focus again.'
$expectToasts = @("tick: $short", "tick: $again", "tick: $long", "tick: $again", "pause: $short", "tick: $short", "tick: $long", "tick: $short", "tick: $long")
Check (($toastLines -join ' | ') -ceq ($expectToasts -join ' | ')) "with the notification switched on, each of the 9 ends notes one toast saying what comes next, the last with the sound off ($($toastLines -join ' | '))"
function After($mark) { @($run.Timer | Where-Object { $_.Time -gt (Step-Start $run $steps $mark) -and $_.State -ne 'running' })[0] }
Check ((After 'stop-waiting').State -eq 'idle' -and (After 'stop-waiting').Cycle -eq 0) "Stop in Waiting goes idle and starts the count again ($((After 'stop-waiting').Line))"
Check ((After 'reset-break').State -eq 'idle' -and (After 'reset-break').Cycle -eq 1) "Reset in a break goes idle and keeps the count ($((After 'reset-break').Line))"
Check ((After 'stop-break').State -eq 'idle' -and (After 'stop-break').Cycle -eq 0) "Stop in a break goes idle and starts the count again ($((After 'stop-break').Line))"
Check ((After 'reset-waiting').State -eq 'idle' -and (After 'reset-waiting').Cycle -eq 1) "Reset in Waiting goes idle and keeps the count ($((After 'reset-waiting').Line))"
$cycleSessions = @(Sessions $cycle)
$completed = @($cycleSessions | Where-Object { $_ -ceq 'session pomodoro completed 60000ms task - links []' }).Count
Check ($cycleSessions.Count -eq 7 -and $completed -eq 7) "each of the 7 focus intervals is one completed session of 1 minute, and no break, nor a stop or reset in a break or Waiting, removed one ($($cycleSessions.Count) sessions, $completed completed)"
$h = $run.History[-1]
Check ($h.Days.Count -eq 1 -and $h.Days[0].Heading -eq 'Today' -and $h.Days[0].Total -eq '7 min' -and $h.Days[0].TotalMs -eq 420000 -and $h.Rows.Count -eq 7) "the history shows the 7 sessions under Today with a total of 7 min ($($h.Line))"
Check ((Get-Db $cycle) -eq 'integrity=ok foreign-key-problems=0 task-problems=0') "the database is clean ($(Get-Db $cycle))"

# In a 1280 x 800 window the timer's card fills the Focus page, with
# History one line at its foot and nothing of the sessions in sight until
# the page scrolls, which a click on the line does. Then the gear and
# Settings' Focus timer change the same values: the gear lengthens focus to
# 30 min, the page reads that and shortens it twice to 20 and lengthens the
# short break to 6, and the gear reads that and takes the break back to 5.
$fill = New-Data 'fill' 'spaces'
$steps = @(
    Open-Focus; Click 'focus-start'; Pause 1500; Click 'focus-stop'; Wait 'focus-start'; Pause 300
    (Mark 'scroll' (Click 'focus-history')); Wait 'history-row' 0; Hover 'history-row' 0; Pause 300
    (Mark 'away' (Key 'ctrl-4')); Wait 'tasks-add'; Open-Focus; Pause 200
    Click 'focus-gear'; Wait 'pref-focus-more'; (Mark 'gear' (Click 'pref-focus-more')); Key 'escape'; Pause 200
    Key 'ctrl-,'; Wait 'settings-section' 1; Click 'settings-section' 1; Wait 'pref-focus-less'
    Click 'pref-focus-less'; Click 'pref-focus-less'; Click 'pref-short-more'; Pause 200
    Key 'escape'; Wait 'focus-gear'; Click 'focus-gear'; Wait 'pref-short-less'; Click 'pref-short-less'; Key 'escape'; Pause 200
)
$run = Invoke-Flumen $fill (Save-Replay 'fill' $steps) @('--window-size', '1280x800')
Check ($run.Steps.Count -eq @($steps | Where-Object { -not $_.Contains('pause') }).Count + 1) "the fill replay ran all its steps and quit ($($run.Steps.Count) step lines)"
# The page keeps its scroll, so every layout with the line below the top
# came before the click, and the last of them is the settled one.
$before = @($run.Layout | Where-Object { $_.LineTop -gt 0 }) | Select-Object -Last 1
# The click opens the history page in place of the card and the line,
# so no layout is reported while it shows.
$after = @($run.Layout | Where-Object { $_.Time -ge (Step-Start $run $steps 'scroll') -and $_.Time -lt (Step-Start $run $steps 'away') }) | Select-Object -First 1
# The card is measured inside its border, 16 px in from each side (a pixel
# either way for rounding) and 12 px down from the page's top; the line
# under its 1 px rule, so 43 of its 44 px. Layout puts edges on device
# pixels, so each length is within one device pixel, 1/scale, of the whole
# pixels asked for: exact at 100%, under 0.8 at 125%.
$devicePx = if ($before -and $before.Scale -gt 0) { 1 / $before.Scale } else { 0 }
function Within-DevicePx([double]$got, [double]$want) { [math]::Abs($got - $want) -lt $devicePx - 0.005 }
$fills = $before -and [math]::Abs($before.PageH - 755) -le 2 -and (Within-DevicePx $before.LineBottom $before.PageH) -and
    (Within-DevicePx ($before.LineBottom - $before.LineTop) 43) -and [math]::Abs($before.CardW - ($before.PageW - 32 - 2)) -le 1 -and
    (Within-DevicePx $before.CardH ($before.PageH - 44 - 12 - 2))
Check $fills "the card fills a 1280 x 800 window's Focus page, above a 44 px History line that ends at the page's foot ($(if ($before) { $before.Line } else { 'no layout line' }))"
Check (-not $after) "a click on the History line opens the history page in place of the card, whose first row then paints and takes the pointer ($(if ($after) { $after.Line } else { 'no layout while it shows' }))"
$shown = @($run.Faces | ForEach-Object { $_.Shown } | Where-Object { $_ -match '^\d\d:00$' } | Select-Object -Unique)
Check (($shown -join ',') -eq '25:00,30:00,20:00') "the gear lengthens focus to 30 min, Settings' Focus timer reads that and shortens it to 20, and the Focus page shows each ($($shown -join ', '))"
$fillPrefs = @(Get-Dump $fill | Where-Object { $_ -like 'prefs *' })
Check ($fillPrefs.Count -eq 1 -and $fillPrefs[0] -match '^prefs 20/5/15 ') "the gear takes back the short break the page lengthened, so both change the one record ($fillPrefs)"

# What a session works on: picks from Working on, then a task's Focus
# button, clicked twice, and the history's chips.
$links = New-Data 'links' 'spaces'
$steps = @(
    Key 'ctrl-4'; Wait 'tasks-add'; Add 'Write the report'; Add 'Plan the trip'
    Wait 'task-title' 0; @{ click = 'task-title'; nth = 0; clicks = 1; button = 'right' }; Wait 'task-menu-link'; Click 'task-menu-link'; Wait 'picker-field'; Text 'space 1'; Key 'enter'; Key 'escape'
    Open-Focus; Click 'focus-task'; Wait 'task-picker-field'; Text 'plan'; Key 'enter'
    Click 'focus-spaces'; Wait 'picker-field'; Text 'space 2'; Key 'enter'; Key 'escape'
    (Mark 'picked-start' (Click 'focus-start')); Pause 1500; Open-Focus; Click 'focus-stop'
    Key 'ctrl-4'; Wait 'tasks-add'; Click 'task-title' 0; Wait 'task-focus'; (Mark 'focus1' (Click 'task-focus')); Wait 'focus-pause'; Pause 1200
    Key 'ctrl-4'; Wait 'tasks-add'; Click 'task-title' 0; Wait 'task-focus'; (Mark 'focus2' (Click 'task-focus')); Wait 'focus-pause'; Pause 1200
    (Mark 'done' (Advance '25m')); Wait 'focus-next'; Pause 300
    To-History; Click 'history-chip' 0; Wait 'space-linked'; Click 'space-linked'; Wait 'linked-session' 0
    Click 'note-more'; Wait 'note-menu-trash'; Click 'note-menu-trash'; Open-Focus; To-History; Wait 'history-restore' 0; Pause 200
    (Mark 'restore' (Click 'history-restore' 0)); Wait 'history-chip' 0; Pause 200
)
$run = Invoke-Flumen $links (Save-Replay 'links' $steps)
$linksOffset = $run.Offset
Check ($run.Steps.Count -eq @($steps | Where-Object { -not $_.Contains('pause') }).Count + 1) "the links replay ran all its steps and quit ($($run.Steps.Count) step lines)"
$picked = @($run.Timer | Where-Object { $_.Time -gt (Step-Start $run $steps 'picked-start') })[0]
Check ((Show-Timer $picked) -eq 'running/pomodoro/focus 25:00 [Plan the trip,Seeded Space 2] cycle 0') "Working on picks a task by searching open tasks and a Space with the picker, and a session starts with them ($(Show-Timer $picked))"
$first = @($run.Timer | Where-Object { $_.Time -gt (Step-Start $run $steps 'focus1') })[0]
Check ((Show-Timer $first) -eq 'running/pomodoro/focus 25:00 [Write the report,Seeded Space 1] cycle 0') "a task's Focus button starts a session on it and its linked Space, and shows the Focus page ($(Show-Timer $first))"
$second = @($run.Timer | Where-Object { $_.Time -ge (Step-Time $run $steps 'focus2') -and $_.Time -lt (Step-Time $run $steps 'done') })
Check (@($second | Where-Object { $_.Shown -eq '25:00' }).Count -eq 0 -and ($second | ForEach-Object { $_.Task } | Select-Object -Unique) -eq 'Write the report') "clicking Focus again changes nothing, and the time runs on ($(@($second | ForEach-Object { $_.Shown }) -join ','))"
$linkSessions = @(Sessions $links)
"  sessions: $($linkSessions -join ' / ')"
Check ($linkSessions.Count -eq 2 -and $linkSessions[0] -match '^session pomodoro stopped \d+ms task "Plan the trip" links \["Seeded Space 2"\]$' -and $linkSessions[1] -ceq 'session pomodoro completed 1500000ms task "Write the report" links ["Seeded Space 1"]') 'the file holds one session per start, each with its task and Spaces, and the second Focus click opened none'
$h = @($run.History | Where-Object { $_.Rows.Count -eq 2 })[0]
Check ((Show-History $h) -ceq 'Today 25 min: 25 min pomodoro completed Write the report (Seeded Space 1) | <1 min pomodoro stopped Plan the trip (Seeded Space 2)') "the history lists both with their task and Space chips, and the day's total ($(Show-History $h))"
$trashedChip = @($run.History | Where-Object { $_.Rows.Count -eq 2 -and $_.Rows[0].Links[0].Trashed })[0]
$restoredChip = $run.History[-1]
$panel = @($run.Linked | Where-Object { $_.Open })[0]
$sessionWhen = "Today $($h.Rows[0].Time)"
Check ($panel -and $panel.Space -eq 'Seeded Space 1' -and $panel.Count -eq 2 -and ($panel.Tasks -join ' | ') -ceq 'Write the report' -and ($panel.Sessions -join ' | ') -ceq "$sessionWhen 25 min pomodoro Write the report") "the Space's Linked counts its task and its session, and lists the session with its day and time, minutes, mode, and task ($($panel.Line): $($panel.Tasks -join ' | ') / $($panel.Sessions -join ' | '))"
Check ($trashedChip -and -not $restoredChip.Rows[0].Links[0].Trashed) "a chip opens its Space, a trashed Space's chip says so, and its Restore brings the Space back ($(Show-History $trashedChip) -> $(Show-History $restoredChip))"
Check ((Get-Db $links) -eq 'integrity=ok foreign-key-problems=0 task-problems=0') "the database is clean ($(Get-Db $links))"

# A session with three Spaces: its line shows one chip and +2, whose popup
# lists all three, each opening its Space or, in the Trash, restoring it.
$chips = New-Data 'chips' 'spaces'
$steps = @(
    Open-Focus; Click 'focus-spaces'; Wait 'picker-field'
    Text 'space 1'; Key 'enter'; Click 'focus-spaces'; Wait 'picker-field'; Text 'space 2'; Key 'enter'; Click 'focus-spaces'; Wait 'picker-field'; Text 'space 3'; Key 'enter'; Key 'escape'
    Click 'focus-start'; Pause 1500; Open-Focus; Click 'focus-stop'; To-History; Wait 'history-more' 0
    Click 'history-more' 0; Wait 'history-more-chip' 2; Click 'history-more-chip' 2; Wait 'note-name'
    Click 'note-more'; Wait 'note-menu-trash'; Click 'note-menu-trash'
    Open-Focus; To-History; Click 'history-more' 0; Wait 'history-more-restore' 2; (Mark 'restore' (Click 'history-more-restore' 2)); Pause 200
)
$run = Invoke-Flumen $chips (Save-Replay 'chips' $steps)
Check ($run.Steps.Count -eq @($steps | Where-Object { -not $_.Contains('pause') }).Count + 1) "the chips replay ran all its steps and quit: +2 opened a popup whose third chip opened its Space, and after a trip away and back +2 opened it again with that chip's Restore ($($run.Steps.Count) step lines)"
$three = @($run.History | Where-Object { $_.Rows.Count -eq 1 -and $_.Rows[0].Links.Count -eq 3 })
$trashedThird = @($three | Where-Object { $_.Rows[0].Links[2].Trashed })[0]
Check ($three.Count -ge 2 -and $trashedThird -and -not $run.History[-1].Rows[0].Links[2].Trashed) "the session's three Spaces stay in the history, the third shown trashed and then restored from the popup ($(Show-History $trashedThird) -> $(Show-History $run.History[-1]))"

# A restart while running, while paused, and after the end passed while
# closed, on one timeline through --clock-offset.
$restart = New-Data 'restart' 'spaces'
$a = Invoke-Flumen $restart (Save-Replay 'restart-a' @(Open-Focus; Click 'focus-start'; Pause 2200))
$atQuit = $a.Timer[-1]
$b = Invoke-Flumen $restart (Save-Replay 'restart-b' @(Open-Focus; Pause 1500)) -Extra @('--clock-offset', "$($a.Offset)")
$atOpen = $b.Timer[0]
$moved = $atOpen.Seconds - $atQuit.Seconds
$real = ($atOpen.Time - $atQuit.Time) / 1000
Check ($atOpen.State -eq 'running' -and [Math]::Abs(($atQuit.Seconds - $atOpen.Seconds) - $real) -le 1) "after a restart while running it runs on, down by the $([Math]::Round($real, 1)) s the app was closed ($(Show-Timer $atQuit) -> $(Show-Timer $atOpen))"
$c = Invoke-Flumen $restart (Save-Replay 'restart-c' @(Open-Focus; Click 'focus-pause'; Pause 300)) -Extra @('--clock-offset', "$($b.Offset)")
$pausedAt = $c.Timer[-1]
Start-Sleep -Milliseconds 1500
$d = Invoke-Flumen $restart (Save-Replay 'restart-d' @(Open-Focus; Pause 1500)) -Extra @('--clock-offset', "$($c.Offset)")
Check ($pausedAt.State -eq 'paused' -and (Show-Timer $d.Timer[0]) -eq (Show-Timer $pausedAt) -and $d.Timer.Count -eq 1) "after a restart while paused it shows the same paused time and doesn't move ($(Show-Timer $d.Timer[0]))"
$e = Invoke-Flumen $restart (Save-Replay 'restart-e' @(Open-Focus; Click 'focus-resume'; Pause 300)) -Extra @('--clock-offset', "$($d.Offset)")
$closed = $e.Offset + 30 * 60000
$f = Invoke-Flumen $restart (Save-Replay 'restart-f' @(Open-Focus; Pause 1500)) -Extra @('--clock-offset', "$closed")
Check ((Show-Timer $f.Timer[0]) -eq 'waiting/pomodoro/short 05:00 [] cycle 1' -and $f.Timer[0].Title -ceq "Break time $dot Flumen" -and $f.Sounds.Count -eq 0) "after the end passed while closed it opens waiting for the short break, titled Break time, with no chime ($(Show-Timer $f.Timer[0]); $($f.Sounds.Count) sound lines)"
$restartSessions = @(Sessions $restart)
Check ($restartSessions.Count -eq 1 -and $restartSessions[0] -ceq 'session pomodoro completed 1500000ms task - links []' -and $f.History[-1].Rows[0].WorkedMs -eq 1500000) "the session ended at its planned time with its 25 minutes ($($restartSessions -join ' / '))"
Check ($f.Offset -eq $closed) "the last launch kept the timeline it was given ($($f.Offset))"

# Real time: the window minimized for 30 s, then the process frozen for 20.
$real = New-Data 'real' 'spaces'
$replay = Save-Replay 'real' @(Open-Focus; Click 'focus-mode' 1; Click 'focus-start'; Pause 75000) -quitAfter 0
$p = Start-Flumen $real $replay
. "$PSScriptRoot\win.ps1"
$ms = { [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds() }
try {
    $h = Wait-Window -ProcessId $p.Id
    Start-Sleep -Milliseconds 4000
    $minimized = & $ms
    [void][FocusFreeze]::ShowWindow($h, 7)
    Start-Sleep -Milliseconds 5000
    $iconic = [FocusFreeze]::IsIconic($h)
    $title5 = [FocusFreeze]::Title($h); $title5At = & $ms
    Start-Sleep -Milliseconds 20000
    $title25 = [FocusFreeze]::Title($h); $title25At = & $ms
    Start-Sleep -Milliseconds 5000
    [void][FocusFreeze]::ShowWindow($h, 4)
    $restored = & $ms
    Start-Sleep -Milliseconds 4000
    $suspended = & $ms
    [void][FocusFreeze]::NtSuspendProcess($p.Handle)
    Start-Sleep -Milliseconds 20000
    [void][FocusFreeze]::NtResumeProcess($p.Handle)
    $resumed = & $ms
} finally {
    if (-not $p.HasExited) { [void][FocusFreeze]::NtResumeProcess($p.Handle) }
}
$realRun = Complete-Flumen $p $replay
$watch = @($realRun.Timer | Where-Object { $_.State -eq 'running' })
function Last-Before([long]$t) { @($watch | Where-Object { $_.Time -lt $t })[-1] }
function First-After([long]$t) { @($watch | Where-Object { $_.Time -gt $t })[0] }
$s0 = Last-Before $minimized
$s1 = First-After ($restored + 1500)
$shownMoved = $s1.Seconds - $s0.Seconds
$realMoved = ($s1.Time - $s0.Time) / 1000
Check ($iconic -and [Math]::Abs($shownMoved - $realMoved) -le 1) "across 30 s minimized the shown time moved $shownMoved s in $([Math]::Round($realMoved, 2)) s of real time ($(Show-Timer $s0) -> $(Show-Timer $s1))"
$titleMoved = (Seconds ($title25 -replace " $dot Flumen$", '')) - (Seconds ($title5 -replace " $dot Flumen$", ''))
$titleReal = ($title25At - $title5At) / 1000
Check ($title5 -match "^\d\d:\d\d $dot Flumen$" -and [Math]::Abs($titleMoved - $titleReal) -le 1) "while minimized the title kept the time, $title5 then $title25 over $([Math]::Round($titleReal, 2)) s"
$f0 = Last-Before $suspended
$f1 = First-After $resumed
$frozenTicks = @($watch | Where-Object { $_.Time -gt ($suspended + 1100) -and $_.Time -lt $resumed }).Count
$shownJump = $f1.Seconds - $f0.Seconds
$realJump = ($f1.Time - $f0.Time) / 1000
Check ($frozenTicks -eq 0 -and $f1.Time - $resumed -lt 1000 -and [Math]::Abs($shownJump - $realJump) -le 1) "after 20 s frozen, with no tick in between, the shown time jumped $shownJump s in $([Math]::Round($realJump, 2)) s of real time ($(Show-Timer $f0) -> $(Show-Timer $f1))"
# The ticker's snapshots say what it computed. What the page drew changes
# only when the page redraws, so these read the page's own snapshots.
$drawn = @($realRun.Faces | Where-Object { $_.State -eq 'running' })
function Drawn-Before([long]$t) { @($drawn | Where-Object { $_.Time -lt $t })[-1] }
function Drawn-After([long]$t) { @($drawn | Where-Object { $_.Time -gt $t })[0] }
foreach ($pair in @(, @('minimized for 30 s', $minimized, $restored)) + @(, @('frozen for 20 s', $suspended, $resumed))) {
    $what, $from, $to = $pair
    $d0 = Drawn-Before $from
    $d1 = Drawn-After ($to + 1500)
    $drawnMoved = $d1.Seconds - $d0.Seconds
    $drawnReal = ($d1.Time - $d0.Time) / 1000
    Check ($d0 -and $d1 -and $d1.Time - ($to + 1500) -le 1100 -and [Math]::Abs($drawnMoved - $drawnReal) -le 1) "after $what the Focus page drew the time again each second, $drawnMoved s on in $([Math]::Round($drawnReal, 2)) s of real time ($($d0.Shown) -> $($d1.Shown), drawn $(if ($d1) { $d1.Time - $to } else { '-' }) ms after)"
}

# The playlist: the settings take a web address and nothing else, the Focus
# page's button opens it, and with the switch on so does Start, but neither
# a break, the next interval, nor a resumed one.
$playlist = New-Data 'playlist' 'spaces'
$link = 'https://example.com/study?list=1'
function To-Playlist { Open-Focus; Click 'focus-gear'; Wait 'pref-sound'; @{ scroll = 'pref-sound'; nth = 0; notches = -20 }; Pause 200; Wait 'playlist-link' }
$steps = @((To-Playlist); Click 'playlist-link'; Text 'study music'; Key 'enter'; Wait 'playlist-refused'
    Key 'ctrl-a'; Text 'example.com/study?list=1'; Key 'enter'; Wait 'playlist-with-sessions'; Key 'escape'; Key 'escape'; Wait 'settings-closed'
    Open-Focus; Click 'focus-playlist'; Pause 200; Click 'focus-start'; Wait 'focus-pause'; Click 'focus-stop'; Wait 'focus-start')
$run = Invoke-Flumen $playlist (Save-Replay 'playlist-link' $steps) @('--window-size', '1280x860')
$opened = $run.Opened
Check ($opened.Count -eq 1 -and $opened[0] -eq "link-open url=$link") "the playlist takes a web address, its button opens it, and Start opens nothing until that is on ($($opened -join ', '))"
$steps = @((To-Playlist); Click 'playlist-with-sessions'; Pause 200
    Open-Focus; Click 'focus-start'; Wait 'focus-pause'; Click 'focus-pause'; Wait 'focus-resume'; Click 'focus-resume'; Wait 'focus-pause'
    Advance '3h'; Wait 'focus-next'; Click 'focus-next'; Wait 'focus-pause'; Click 'focus-stop'; Wait 'focus-start')
$run = Invoke-Flumen $playlist (Save-Replay 'playlist-start' $steps) @('--window-size', '1280x860')
$opened = $run.Opened
Check ($opened.Count -eq 1 -and $opened[0] -eq "link-open url=$link") "after a restart the link is kept, and with the switch on a session opens it once ($($opened -join ', '))"

if ($Shots) {
    New-Item -ItemType Directory -Force $Shots | Out-Null
    function Save-Shot([string]$from, [string]$name, [string]$theme, [object[]]$shotSteps) {
        $dir = New-Data "shot-$theme-$name" $from
        $replay = Save-Replay "shot-$theme-$name" $shotSteps -gap 80 -quitAfter 6000
        $p = Start-Flumen $dir $replay @('--theme', $theme, '--clock-offset', "$linksOffset")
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
                , @('idle', @(Click 'focus-reset'; Wait 'focus-start'; Hover 'focus-gear'))
                , @('running', @(Click 'focus-reset'; Wait 'focus-start'; Click 'focus-start'; Wait 'focus-pause'; Hover 'focus-gear'))
                , @('paused', @(Click 'focus-reset'; Wait 'focus-start'; Click 'focus-start'; Wait 'focus-pause'; Pause 1200; Click 'focus-pause'; Wait 'focus-resume'; Hover 'focus-gear'))
                , @('waiting', @(Wait 'focus-next'; Hover 'focus-gear'))
                , @('settings', @(Click 'focus-gear'; Wait 'pref-sound'))
                , @('task-picker', @(Click 'focus-task'; Wait 'task-picker-field'))
                , @('space-linked-sessions', @(To-History; Wait 'history-chip' 0; Click 'history-chip' 0; Wait 'space-linked'; Click 'space-linked'; Wait 'linked-session' 0))
                , @('history-chips', @(Click 'focus-reset'; Wait 'focus-start'; Click 'focus-spaces'; Wait 'picker-field'; Text 'space 2'; Key 'enter'; Click 'focus-spaces'; Wait 'picker-field'; Text 'space 3'; Key 'enter'; Key 'escape'; Click 'focus-start'; Pause 1500; Open-Focus; Click 'focus-stop'; To-History; Wait 'history-more' 0; Click 'history-more' 0; Wait 'history-more-chip' 2))
                , @('history', @(Click 'focus-reset'; Wait 'focus-start'; Click 'focus-mode' 2; Click 'focus-start'; Advance '10m'; Wait 'focus-stop'; Click 'focus-stop'; Wait 'focus-start'; Click 'focus-mode' 1; Click 'focus-start'; Pause 1500; Click 'focus-stop'; To-History; Wait 'history-row' 3; Hover 'history-row' 0))
            )) {
            Save-Shot 'links' "focus-$($shot[0])" $theme (@(Open-Focus) + $shot[1])
        }
    }
    "screenshots: $Shots"
}

if ($script:failures -gt 0) { "check-focus failed: $script:failures of $($script:passes + $script:failures) checks"; exit 1 }
"check-focus passed: $script:passes checks"
