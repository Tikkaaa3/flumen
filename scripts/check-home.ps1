# Proves the Home page in the running app: fresh data opening on Home with
# the capture box focused, typing with no click, Enter saving a capture and
# keeping focus, a blank Enter, a multi-line capture and the box's row keys,
# Escape, the draft across a quit and across a kill, a capture across a
# kill, focus when Home is shown again, the recent Spaces and their order,
# a Today task checked from Home, Start Focus from Idle and from running,
# the Open Inbox link, a capture that has to load the Inbox first, and a
# damaged Inbox.
#   pwsh -File scripts/check-home.ps1 [-Shots <folder>]
# It sends no input through Windows and never takes the foreground, so it
# can run while someone else uses this PC. Every launch passes
# --no-activate and drives the window with --replay, whose click and wait
# steps name probes the page paints. A probe that hasn't painted fails the
# replay with exit code 3, so a click can't miss quietly.
#
# Launches pass --report-focus. When the app quits it prints each state of
# the Home page that differed from the one before: whether the box has the
# focus, how many characters it holds, how many rows tall it is, the status
# line, the Inbox's count,
# the recent Spaces, Today's tasks, and the Focus button's label. The
# checks read those, the dump, and check_db. A capture's text is read from
# the dump, under the Inbox, and after the kill also from the line the open
# Inbox reports for it.
#
# The kill check starts on empty data 20 times, types a capture with no
# click, waits 300 ms so the draft's own save has committed and can't carry
# the capture with it, presses Enter, and kills the process as soon as that
# step's line arrives. At least 18 of the 20 kills must land under the
# 100 ms autosave window after the line, and of those that did, all but 2
# at most must have kept the capture. So the check passes only if a capture
# commits ahead of the window.
#
# With -Shots it also saves PrintWindow captures of Home on fresh data, with
# a three-line draft, and with recent Spaces and Today's tasks, in light and
# in dark.
param(
    [string]$Exe = 'target\release\focus.exe',
    [string]$Data = (Join-Path ([IO.Path]::GetTempPath()) 'focus-check-home'),
    [string]$Shots
)

$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)

cargo build --release -q -p focus -p focus-store --bins --examples
if ($LASTEXITCODE -ne 0) { throw 'build failed' }
$exePath = (Resolve-Path $Exe).Path
$examples = Join-Path (Split-Path $exePath -Parent) 'examples'
$invariant = [Globalization.CultureInfo]::InvariantCulture
$utf8 = [Text.UTF8Encoding]::new($false)
[Console]::OutputEncoding = $utf8

$script:failures = 0
$script:passes = 0
function Check([bool]$ok, [string]$what) {
    if ($ok) { "PASS $what"; $script:passes++ } else { "FAIL $what"; $script:failures++ }
}

$today = [DateTime]::Now.Date
function Day([DateTime]$d) { $d.ToString('yyyy-MM-dd', $invariant) }

function Get-Dump([string]$dir) {
    $dump = & "$examples\dump.exe" $dir 2>$null
    if ($LASTEXITCODE -ne 0) { throw "dump failed on $dir" }
    @($dump)
}
function Get-Db([string]$dir) { & "$examples\check_db.exe" $dir }
function Unquote([string]$s) { $s -replace '\\"', '"' -replace '\\\\', '\' }

# The Inbox as the dump prints it: its capture count, and each capture as
# its lines joined by " / ", grouped by the time the lines share.
function Read-Inbox([string[]]$dump) {
    $q = '"((?:[^"\\]|\\.)*)"'
    $count = $null; $captures = [Collections.Generic.List[string]]::new(); $lastAt = $null; $inside = $false
    foreach ($line in $dump) {
        if ($line -match '^space "Inbox" inbox captures=(\d+)$') { $count = [int]$Matches[1]; $inside = $true; continue }
        if (-not $inside) { continue }
        if ($line -match "^\w+ \[[^\]]*\] $q captured (\d+)$") {
            $text = Unquote $Matches[1]
            if ($Matches[2] -eq $lastAt) { $captures[$captures.Count - 1] += " / $text" } else { $captures.Add($text) }
            $lastAt = $Matches[2]
        } elseif ($line -notmatch "^\w+ \[[^\]]*\] $q$") { $inside = $false }
    }
    [pscustomobject]@{ Count = $count; Captures = $captures.ToArray() }
}
function Show-Inbox($inbox) { "captures=$($inbox.Count): $($inbox.Captures -join ' | ')" }

# Each Home snapshot with its Spaces and tasks, and the other pages' lines
# the checks follow a click into.
function Read-Report([string[]]$lines) {
    $homes = [Collections.Generic.List[object]]::new()
    $q = '"((?:[^"\\]|\\.)*)"'
    foreach ($line in $lines) {
        if ($line -match "^home snapshot=\d+ focused=(\w+) draft=(\d+) rows=(\d+) status=$q inbox=(\S+) recent=(\d+) today=(\d+) focus-button=$q unix-ms=(\d+)$") {
            $homes.Add([pscustomobject]@{
                    Focused = $Matches[1] -eq 'true'; Draft = [int]$Matches[2]; Rows = [int]$Matches[3]; Status = Unquote $Matches[4]; Inbox = $Matches[5]
                    RecentCount = [int]$Matches[6]; TodayCount = [int]$Matches[7]; Button = Unquote $Matches[8]; Time = [long]$Matches[9]
                    Recent = [Collections.Generic.List[string]]::new(); Today = [Collections.Generic.List[string]]::new(); Line = $line
                })
        } elseif ($line -match "^home-recent ix=\d+ title=$q layout=(\w+) used=$q$") {
            $homes[$homes.Count - 1].Recent.Add("$(Unquote $Matches[1]) $($Matches[2]) $(Unquote $Matches[3])")
        } elseif ($line -match "^home-task ix=\d+ title=$q done=(\w+)$") {
            $homes[$homes.Count - 1].Today.Add("$(Unquote $Matches[1])$(if ($Matches[2] -eq 'true') { '+' })")
        }
    }
    $times = @{}
    foreach ($line in $lines) { if ($line -match '^replay step=(\d+) \S+ unix-ms=(\d+)$') { $times[[int]$Matches[1]] = [long]$Matches[2] } }
    [pscustomobject]@{
        Homes = $homes.ToArray()
        # The Spaces the Spaces page showed open, in order.
        Opened = @($lines | ForEach-Object { if ($_ -match "^linked snapshot=\d+ space=$q ") { Unquote $Matches[1] } })
        TaskViews = @($lines | ForEach-Object { if ($_ -match '^tasks snapshot=\d+ view=(\w+) ') { $Matches[1] } })
        Timer = @($lines | ForEach-Object { if ($_ -match '^timer snapshot=\d+ state=(\w+) ') { $Matches[1] } })
        # Each capture the open Inbox reported, as its blocks and its first line.
        Captures = @($lines | ForEach-Object { if ($_ -match "^capture ix=\d+ blocks=(\S+) at=\d+ text=$q$") { "$($Matches[1]) $(Unquote $Matches[2])" } })
        Steps = @($lines | Where-Object { $_ -like 'replay step=*' })
        StepTimes = $times
    }
}
# A Home snapshot as one line.
function Show-Home($h) {
    if (-not $h) { return '(none)' }
    "focused=$($h.Focused) draft=$($h.Draft) status=[$($h.Status)] inbox=$($h.Inbox) recent=[$($h.Recent -join ', ')] today=[$($h.Today -join ', ')] button=[$($h.Button)]"
}

function Save-Replay([string]$name, [object[]]$steps, [int]$gap = 120, [int]$quitAfter = 300) {
    $t = 0
    $timed = foreach ($s in $steps) {
        if ($s.Contains('pause')) { $t += $s.pause; continue }
        $s.at = $t; $t += $gap; $s
    }
    if ($quitAfter -ge 0) { $timed = @($timed) + @{ at = $t - $gap + $quitAfter; quit = $true } }
    $path = Join-Path $Data "$name.json"
    [IO.File]::WriteAllText($path, (ConvertTo-Json -InputObject @($timed) -Depth 6 -Compress), $utf8)
    $path
}

function Start-Focus([string]$dir, [string]$replay, [string[]]$Extra = @()) {
    $psi = [Diagnostics.ProcessStartInfo]::new($exePath)
    foreach ($a in @('--no-companion', '--data-dir', $dir, '--no-activate', '--replay', $replay, '--report-focus') + $Extra) { $psi.ArgumentList.Add($a) }
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.StandardOutputEncoding = $utf8
    $psi.UseShellExecute = $false
    [Diagnostics.Process]::Start($psi)
}

# Launches with a replay that ends in quit and returns the parsed report.
function Invoke-Focus([string]$dir, [string]$replay, [string[]]$Extra = @()) {
    $p = Start-Focus $dir $replay $Extra
    $stdout = $p.StandardOutput.ReadToEndAsync()
    $stderr = $p.StandardError.ReadToEndAsync()
    try {
        if (-not $p.WaitForExit(90000)) { throw "focus did not quit after $replay" }
    } finally {
        if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
    }
    if ($p.ExitCode -ne 0 -or $stderr.Result.Trim()) { throw "focus exited $($p.ExitCode) after ${replay}: $($stderr.Result)" }
    Read-Report @($stdout.Result -split "`r?`n" | Where-Object { $_ })
}

# Launches with a replay that never quits, and kills the process as soon
# as the line of step `$step` arrives. Returns how long after the step's
# own time the kill was sent.
function Invoke-Kill([string]$dir, [string]$replay, [int]$step) {
    $p = Start-Focus $dir $replay
    $stderr = $p.StandardError.ReadToEndAsync()
    $stepAt = $null; $killedAt = $null
    try {
        while ($null -eq $killedAt) {
            $read = $p.StandardOutput.ReadLineAsync()
            if (-not $read.Wait(60000) -or $null -eq $read.Result) { throw "the replay stopped before step ${step}: $($stderr.Result)" }
            if ($read.Result -match "^replay step=$step \S+ unix-ms=(\d+)$") {
                Stop-Process -Id $p.Id -Force
                $killedAt = [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds()
                $stepAt = [long]$Matches[1]
            }
        }
        $p.WaitForExit(5000) | Out-Null
    } finally {
        if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
    }
    $killedAt - $stepAt
}

function New-Data([string]$name, [string]$from) {
    $dir = Join-Path $Data $name
    if ($from) { Copy-Item -Recurse (Join-Path $Data $from) $dir } else { New-Item -ItemType Directory -Force $dir | Out-Null }
    $dir
}

function Click([string]$probe, [int]$nth = 0, [int]$clicks = 1) { @{ click = $probe; nth = $nth; clicks = $clicks } }
function Wait([string]$probe, [int]$nth = 0) { @{ wait = $probe; nth = $nth } }
function Hover([string]$probe, [int]$nth = 0) { @{ hover = $probe; nth = $nth } }
function Key([string]$key) { @{ key = $key } }
function Text([string]$text) { @{ text = $text } }
function Pause([int]$ms) { @{ pause = $ms } }
function Ran($run, [object[]]$steps) { $run.Steps.Count -eq @($steps | Where-Object { -not $_.Contains('pause') }).Count + 1 }

Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $Data | Out-Null

# Fresh data: Home, the box focused, typing with no click, Enter, a blank
# Enter, Escape, and the box's rows.
$fresh = New-Data 'fresh'
$steps = @(
    Wait 'home-capture'
    Text 'buy milk'; Key 'enter'
    Key 'enter'; Text '   '; Key 'enter'; Key 'ctrl-a'; Key 'backspace'
    Text 'line one'; Key 'shift-enter'; Text 'line two'; Key 'shift-enter'; Text 'line three'; Key 'enter'
    Text 'abc'; Key 'escape'; Text 'd'; Key 'enter'
    Text 'ab'; Key 'shift-enter'; Text 'cd'; Key 'up'; Text 'X'; Key 'down'; Key 'home'; Text 'Y'; Key 'end'; Text 'Z'
    Key 'up'; Key 'up'; Text 'W'; Key 'down'; Key 'down'; Text 'V'; Key 'enter'
)
$run = Invoke-Focus $fresh (Save-Replay 'fresh' $steps)
Check (Ran $run $steps) "the replay ran all its steps and quit ($($run.Steps.Count) step lines)"
$homes = $run.Homes
"  Home, change by change:"; $homes | ForEach-Object { "    $(Show-Home $_)" }
Check ((Show-Home $homes[0]) -eq 'focused=True draft=0 status=[] inbox=0 recent=[] today=[] button=[Start Focus]') "fresh data opens on Home with the capture box focused and nothing else on the page ($(Show-Home $homes[0]))"
$typed = @($homes | Where-Object { $_.Draft -eq 8 })[0]
Check ($typed -and $typed.Focused -and $typed.Inbox -eq '0') "text typed with no click lands in the box ($(Show-Home $typed))"
$saved = @($homes | Where-Object { $_.Inbox -eq '1' })[0]
Check ((Show-Home $saved) -eq 'focused=True draft=0 status=[Saved to Inbox] inbox=1 recent=[] today=[] button=[Start Focus]') "Enter saves the capture, empties the box, keeps its focus, and says so ($(Show-Home $saved))"
$blank = @($homes | Where-Object { $_.Draft -eq 3 -and $_.Inbox -eq '1' })[0]
$two = @($homes | Where-Object { $_.Inbox -eq '2' })[0]
Check ($blank -and $blank.Inbox -eq '1' -and [array]::IndexOf($homes, $two) -gt [array]::IndexOf($homes, $blank)) "Enter on an empty box and on a box of three spaces saves nothing ($(Show-Home $blank))"
$multi = $homes[[array]::IndexOf($homes, $two) - 1]
Check ($multi.Draft -eq 28 -and $two.Draft -eq 0) "Shift+Enter breaks the line twice and Enter sends all three lines ($($multi.Draft) characters before Enter)"
$inbox = Read-Inbox (Get-Dump $fresh)
"  $(Show-Inbox $inbox)"
Check ($inbox.Count -eq 4 -and $inbox.Captures[0] -ceq 'buy milk' -and $inbox.Captures[1] -ceq 'line one / line two / line three') 'the Inbox holds the one-line capture and the three lines as one capture with one time'
Check ($inbox.Captures[2] -ceq 'abcd') "Escape leaves the box as it was, still focused ($($inbox.Captures[2]))"
Check ($inbox.Captures[3] -ceq 'WabX / YcdZV') "Up and Down move by row keeping the column, Home and End act on the row, and Up on the first row and Down on the last go to the text's ends ($($inbox.Captures[3]))"
Check ((Get-Db $fresh) -eq 'integrity=ok foreign-key-problems=0 task-problems=0') "the database is clean ($(Get-Db $fresh))"

# The box's height: one row, more for a long line that wraps, a row per
# line up to six, and six from there on.
$grow = New-Data 'grow'
$lines = 1..8 | ForEach-Object { "line $_" }
$steps = @(Wait 'home-capture'; Text ('x' * 200); Pause 300; Key 'ctrl-a'; Key 'backspace'; Pause 300; Text $lines[0])
$steps += foreach ($line in $lines[1..5]) { (Key 'shift-enter'), (Text $line) }
$steps += @(Pause 300)
$steps += foreach ($line in $lines[6..7]) { (Key 'shift-enter'), (Text $line) }
$steps += @(Pause 300)
$run = Invoke-Focus $grow (Save-Replay 'grow' $steps)
$rowsAt = { param($draft) $h = @($run.Homes | Where-Object { $_.Draft -eq $draft }); if ($h) { $h[-1].Rows } else { 'no such draft' } }
Check ($run.Homes[0].Rows -eq 1 -and (& $rowsAt 0) -eq 1) "the empty box is one row tall ($($run.Homes[0].Rows), and $(& $rowsAt 0) once emptied again)"
$wrapped = & $rowsAt 200
Check ($wrapped -is [int] -and $wrapped -gt 1 -and $wrapped -le 6) "a line of 200 letters with no space wraps to more than one row ($wrapped rows)"
Check ((& $rowsAt 41) -eq 6) "six lines show six rows ($(& $rowsAt 41))"
Check ((& $rowsAt 55) -eq 6) "eight lines still show six rows ($(& $rowsAt 55))"

# The draft across a quit.
$draft = New-Data 'draft'
$null = Invoke-Focus $draft (Save-Replay 'draft-write' @(Wait 'home-capture'; Text 'unsent thought'; Key 'shift-enter'; Text 'second line'))
$run = Invoke-Focus $draft (Save-Replay 'draft-read' @(Wait 'home-capture'; Pause 200; Text '!'; Key 'enter'))
Check ((Show-Home $run.Homes[0]) -eq 'focused=True draft=26 status=[] inbox=0 recent=[] today=[] button=[Start Focus]') "text left in the box is there after a quit, with the box focused ($(Show-Home $run.Homes[0]))"
$inbox = Read-Inbox (Get-Dump $draft)
Check ($inbox.Count -eq 1 -and $inbox.Captures[0] -ceq 'unsent thought / second line!') "it is the text that was typed, with the caret at its end ($(Show-Inbox $inbox))"
$run = Invoke-Focus $draft (Save-Replay 'draft-gone' @(Wait 'home-capture'))
Check ($run.Homes[0].Draft -eq 0 -and $run.Homes[0].Inbox -eq '1') "a sent capture leaves no draft behind ($(Show-Home $run.Homes[0]))"

# The draft across a kill, sent well after the autosave window.
$killed = New-Data 'draft-kill'
$steps = @(Wait 'home-capture'; Text 'kill me not'; Pause 500; Key 'shift'; Pause 60000; Key 'shift')
$gap = Invoke-Kill $killed (Save-Replay 'draft-kill' $steps -quitAfter -1) 2
$run = Invoke-Focus $killed (Save-Replay 'draft-kill-read' @(Wait 'home-capture'; Pause 200; Key 'enter'))
$inbox = Read-Inbox (Get-Dump $killed)
Check ($run.Homes[0].Draft -eq 11 -and $run.Homes[0].Focused -and $inbox.Captures[0] -ceq 'kill me not') "text left in the box is there after a kill $gap ms past a step 500 ms after the typing ($(Show-Home $run.Homes[0]))"
Check ((Get-Db $killed) -eq 'integrity=ok foreign-key-problems=0 task-problems=0') "the killed app's database is clean ($(Get-Db $killed))"

# A capture across a kill aimed at the Enter step's line, 20 times.
$steps = @(Wait 'home-capture'; Text 'caught before the kill'; Pause 300; Key 'enter'; Pause 60000; Key 'shift')
$killReplay = Save-Replay 'kill' $steps -quitAfter -1
$kills = [Collections.Generic.List[object]]::new()
foreach ($n in 1..20) {
    $dir = New-Data "kill-$n"
    $gap = Invoke-Kill $dir $killReplay 2
    $inbox = Read-Inbox (Get-Dump $dir)
    $kept = $inbox.Count -eq 1 -and $inbox.Captures[0] -ceq 'caught before the kill'
    $db = Get-Db $dir
    "  kill ${n}: $gap ms after Enter, capture $(if ($kept) { 'kept' } else { 'lost' }), $db"
    $kills.Add([pscustomobject]@{ Dir = $dir; Gap = $gap; Kept = $kept; Clean = $db -eq 'integrity=ok foreign-key-problems=0 task-problems=0'; Blocks = $inbox.Captures.Count })
}
$inWindow = @($kills | Where-Object { $_.Gap -lt 100 })
$lostInWindow = @($inWindow | Where-Object { -not $_.Kept })
$lost = @($kills | Where-Object { -not $_.Kept })
$keptKills = @($kills | Where-Object { $_.Kept })
$gaps = $kills | Measure-Object Gap -Minimum -Maximum
"kills: $($inWindow.Count) of 20 under 100 ms, gaps $($gaps.Minimum) to $($gaps.Maximum) ms, $($keptKills.Count) kept the capture, $($lost.Count) lost it, $($lostInWindow.Count) of them under 100 ms"
Check ($inWindow.Count -ge 18) "at least 18 of the 20 kills landed inside the 100 ms autosave window ($($inWindow.Count))"
Check ($inWindow.Count -ge 18 -and $lostInWindow.Count -le 2) "every kill that landed inside the window kept the capture, except 2 at most, so a capture commits ahead of the window ($($lostInWindow.Count) of $($inWindow.Count) lost it)"
Check (@($kills | Where-Object { -not $_.Clean -or (-not $_.Kept -and $_.Blocks -ne 0) }).Count -eq 0) 'every killed database is clean, and a lost capture left no part of itself'
if ($keptKills) {
    $run = Invoke-Focus $keptKills[0].Dir (Save-Replay 'kill-read' @(Wait 'home-inbox'; Click 'home-inbox'; Wait 'inbox-title'))
    Check ($run.Homes[0].Inbox -eq '1' -and $run.Homes[0].Draft -eq 0 -and ($run.Opened -join ',') -eq 'Inbox') "after the kill Home counts the capture, holds no draft, and Open Inbox opens the Inbox ($(Show-Home $run.Homes[0]); opened $($run.Opened -join ','))"
    Check ((($run.Captures | Select-Object -Unique) -join ' | ') -ceq '0..1 caught before the kill') "and the open Inbox shows the capture, whole, as its one capture ($(($run.Captures | Select-Object -Unique) -join ' | '))"
}

# Recent Spaces: made from Home, listed newest use first, and opened.
$spaces = New-Data 'spaces'
$steps = @(
    Wait 'new-pages'; Click 'new-pages'; Wait 'space-trash'; Text 'Alpha'; Key 'ctrl-1'; Wait 'home-recent' 0
    Key 'ctrl-2'; Key 'ctrl-2'; Wait 'new-pages'; Click 'new-pages'; Wait 'space-trash'; Text 'Beta'; Key 'ctrl-1'; Wait 'home-recent' 1
    Click 'home-recent' 1; Wait 'space-trash'; Key 'ctrl-1'; Wait 'home-recent' 1
    Text 'back home'; Pause 200
    Click 'rail' 3; Wait 'tasks-add'; Click 'rail' 0; Wait 'home-capture'; Text '!'; Pause 200
    Click 'home-recent' 1; Wait 'space-trash'
)
$run = Invoke-Focus $spaces (Save-Replay 'spaces' $steps)
Check (Ran $run $steps) "the replay ran all its steps and quit ($($run.Steps.Count) step lines)"
$homes = $run.Homes
"  Home, change by change:"; $homes | ForEach-Object { "    $(Show-Home $_)" }
$one = @($homes | Where-Object { $_.RecentCount -eq 1 })[0]
Check ($one -and ($one.Recent -join ', ') -eq 'Alpha Pages Today' -and $one.Focused) "a Space made from Home's New button shows under Recent with its layout and day, and the box has the focus again ($(Show-Home $one))"
$twoSpaces = @($homes | Where-Object { $_.RecentCount -eq 2 })
Check ($twoSpaces.Count -ge 2 -and ($twoSpaces[0].Recent -join ', ') -eq 'Beta Pages Today, Alpha Pages Today') "the Space used last comes first ($($twoSpaces[0].Recent -join ', '))"
$opened = @($run.Opened | Where-Object { $_ -in 'Alpha', 'Beta' })
Check (($opened -join ',') -eq 'Alpha,Beta,Alpha,Beta' -and ($twoSpaces[-1].Recent -join ', ') -eq 'Alpha Pages Today, Beta Pages Today') "a click on a recent row opens that Space, which then comes first ($($opened -join ','); $($twoSpaces[-1].Recent -join ', '))"
$back = @($homes | Where-Object { $_.Draft -eq 9 })[0]
Check ($back -and $back.Focused) "after Ctrl+2 and Ctrl+1 the box has the focus and takes typing with no click ($(Show-Home $back))"
$rail = @($homes | Where-Object { $_.Draft -eq 10 })[0]
Check ($rail -and $rail.Focused) "after the rail went to Tasks and back the box has the focus and takes typing ($(Show-Home $rail))"
$draftRun = Invoke-Focus $spaces (Save-Replay 'spaces-again' @(Key 'ctrl-1'; Wait 'home-capture'))
Check ($draftRun.Homes[0].Draft -eq 10 -and ($draftRun.Homes[0].Recent -join ', ') -eq 'Beta Pages Today, Alpha Pages Today') "a restart keeps the draft and lists the Space opened last first ($(Show-Home $draftRun.Homes[0]))"

# The keys after a visit to Home: the open Space's editor, a field on Tasks,
# and the Focus page each have them again, with no click.
$keys = New-Data 'keys'
$steps = @(
    Wait 'new-pages'; Click 'new-pages'; Wait 'space-trash'; Text 'Notes'; Key 'enter'; Text 'before'
    Key 'ctrl-1'; Wait 'home-capture'; Key 'ctrl-2'; Wait 'space-trash'; Text ' and after'; Pause 200
    Key 'ctrl-4'; Wait 'tasks-add'; Click 'tasks-add'; Text 'Pay'
    Key 'ctrl-1'; Wait 'home-capture'; Key 'ctrl-4'; Wait 'tasks-add'; Text ' rent'; Key 'enter'
    Key 'ctrl-3'; Wait 'focus-gear'; Click 'focus-gear'
    Key 'ctrl-1'; Wait 'home-capture'; Key 'ctrl-3'; Wait 'focus-gear'; Text 'zz'
    Key 'ctrl-1'; Wait 'home-capture'; Pause 200
)
$run = Invoke-Focus $keys (Save-Replay 'keys' $steps)
Check (Ran $run $steps) "the replay ran all its steps and quit ($($run.Steps.Count) step lines)"
$dump = Get-Dump $keys
$typedLines = @($dump | Where-Object { $_ -like 'p `[*' })
Check (($typedLines -join ' / ') -ceq 'p [] "before and after"') "after Ctrl+1 and Ctrl+2 the open Space's editor takes typing with no click ($($typedLines -join ' / '))"
$taskLines = @($dump | Where-Object { $_ -like 'task *' })
Check ($taskLines.Count -eq 1 -and $taskLines[0] -clike 'task open "Pay rent" due *') "after Ctrl+1 and Ctrl+4 the Tasks field that had the focus takes typing with no click ($($taskLines -join ' / '))"
Check ($run.Homes.Count -ge 1 -and @($run.Homes | Where-Object { $_.Draft -ne 0 -or $_.Inbox -ne '0' }).Count -eq 0 -and $run.Homes[-1].Focused) "nothing typed on Spaces, Tasks, or Focus went to the hidden capture box ($(Show-Home $run.Homes[-1]))"

# Today's tasks checked from Home, and Start Focus.
$tasks = New-Data 'tasks' 'spaces'
$steps = @(
    Key 'ctrl-4'; Wait 'tasks-add'; Click 'tasks-view' 0; Wait 'tasks-add'
    Click 'tasks-add'; Text 'Pay rent'; Key 'enter'; Text 'Call mum'; Key 'enter'
    Key 'ctrl-1'; Wait 'home-task-check' 1; Click 'home-task-check' 0; Pause 300
    Key 'ctrl-4'; Wait 'tasks-add'; Key 'ctrl-1'; Wait 'home-task-check' 0; Pause 300
    @{ blur = $true }; Pause 200; Click 'home-task-check' 0; Pause 200; Click 'home-task-check' 0; Pause 300
    Click 'home-focus'; Wait 'focus-pause'; Key 'ctrl-1'; Wait 'home-focus'; Pause 300
    Click 'home-focus'; Wait 'focus-pause'
)
$run = Invoke-Focus $tasks (Save-Replay 'tasks' $steps)
Check (Ran $run $steps) "the replay ran all its steps and quit ($($run.Steps.Count) step lines)"
$homes = $run.Homes
"  Home, change by change:"; $homes | ForEach-Object { "    $(Show-Home $_)" }
$listed = @($homes | Where-Object { $_.TodayCount -eq 2 })
Check ($listed -and ($listed[0].Today -join ', ') -eq 'Pay rent, Call mum') "Today lists the tasks due today ($($listed[0].Today -join ', '))"
Check (($listed[-1].Today -join ', ') -eq 'Pay rent+, Call mum') "a task checked on Home stays in its place, done ($($listed[-1].Today -join ', '))"
$shownAgain = @($homes | Where-Object { $_.TodayCount -eq 1 })[0]
Check ($shownAgain -and ($shownAgain.Today -join ', ') -eq 'Call mum') "and is gone when Home is next shown ($(Show-Home $shownAgain))"
$blurred = @($homes | Where-Object { -not $_.Focused })
$refocused = if ($blurred) { $homes[[array]::IndexOf($homes, $blurred[-1]) + 1] } else { $null }
Check ($blurred.Count -eq 1 -and $refocused -and $refocused.Focused -and ($refocused.Today -join ', ') -eq 'Call mum+') "a press on a Home control that isn't a field gives the focus back to the box ($(Show-Home $blurred[0]) -> $(Show-Home $refocused))"
Check ($homes[0].Button -eq 'Start Focus' -and $homes[-1].Button -eq 'Go to Focus') "the button reads Start Focus while the timer is idle and Go to Focus once it runs ($($homes[0].Button) -> $($homes[-1].Button))"
$dump = Get-Dump $tasks
$taskLines = @($dump | Where-Object { $_ -like 'task *' })
Check (($taskLines -join "`n") -ceq (@("task done `"Pay rent`" due $(Day $today) line - links []", "task open `"Call mum`" due $(Day $today) line - links []") -join "`n")) "the file holds the check ($($taskLines -join ' / '))"
$sessions = @($dump | Where-Object { $_ -like 'session *' })
$timer = @($dump | Where-Object { $_ -like 'timer *' })
Check ($sessions.Count -eq 1 -and $sessions[0] -like 'session pomodoro open *' -and $timer[0] -like 'timer pomodoro running focus *') "Start Focus started one session and went to the Focus page, and Go to Focus only went there ($($sessions -join ' / '); $($timer -join ''))"
Check (@($run.Timer | Where-Object { $_ -eq 'running' }).Count -ge 1 -and @($run.Timer | Where-Object { $_ -notin 'idle', 'running' }).Count -eq 0) "the timer went from idle to running and stayed there ($(($run.Timer | Select-Object -Unique) -join ' -> '))"

# A tracked task whose Space isn't in memory, checked from Home. Its box
# shows the check that waits for the document, so a second click during the
# load unchecks it.
$tracked = New-Data 'tracked'
$steps = @(
    Wait 'new-pages'; Click 'new-pages'; Wait 'space-trash'; Text 'Chores'; Key 'enter'; Text '[] Water the plants'
    Hover 'check-line' 0; Wait 'line-button' 0; Click 'line-button' 0; Wait 'line-mark' 0
    Key 'ctrl-4'; Wait 'task-row' 0; Hover 'task-row' 0; Wait 'task-due' 0; Click 'task-due' 0; Wait 'date-today'; Click 'date-today'
    Key 'ctrl-2'; Key 'ctrl-2'; Wait 'new-pages'; Key 'ctrl-1'; Wait 'home-task-check' 0
)
$run = Invoke-Focus $tracked (Save-Replay 'tracked-make' $steps)
Check ((Ran $run $steps) -and ($run.Homes[-1].Today -join ', ') -eq 'Water the plants') "a tracked line due today is on Home's Today list ($(Show-Home $run.Homes[-1]))"
$once = New-Data 'tracked-once' 'tracked'
$steps = @(Wait 'home-task-check' 0; Pause 200; Click 'home-task-check' 0; Pause 150; Wait 'home-capture'; Pause 1200)
$run = Invoke-Focus $once (Save-Replay 'tracked-once' $steps) -Extra @('--slow-loads', '800')
$clickAt = $run.StepTimes[1]
$shownDone = @($run.Homes | Where-Object { ($_.Today -join ', ') -eq 'Water the plants+' })[0]
$after = if ($shownDone) { $shownDone.Time - $clickAt } else { 'never' }
Check ($shownDone -and $after -lt 400) "with the Space's document taking 800 ms to load, the box shows the check that waits for it ($after ms after the click)"
Check (@(Get-Dump $once | Where-Object { $_ -ceq 'done [] "Water the plants"' }).Count -eq 1) 'and once the document has loaded, the line in the Space is checked'
$twice = New-Data 'tracked-twice' 'tracked'
$steps = @(Wait 'home-task-check' 0; Pause 200; Click 'home-task-check' 0; Pause 150; Click 'home-task-check' 0; Pause 1200)
$run = Invoke-Focus $twice (Save-Replay 'tracked-twice' $steps) -Extra @('--slow-loads', '800')
$states = @($run.Homes | ForEach-Object { $_.Today -join ', ' } | Where-Object { $_ })
$deduped = @($states | Where-Object { $_ -ne $script:last; $script:last = $_ })
$twiceTasks = @(Get-Dump $twice | Where-Object { $_ -like 'task *' -or $_ -like 'check *' -or $_ -like 'done *' })
Check (($deduped -join ' -> ') -eq 'Water the plants -> Water the plants+ -> Water the plants' -and ($twiceTasks -join ' / ') -ceq ('check [] "Water the plants" / task open "Water the plants" due ' + (Day $today) + ' line joined "Chores" links ["Chores"]')) "two clicks 150 ms apart during the load check it and uncheck it, on Home and in the file ($($deduped -join ' -> '); $($twiceTasks -join ' / '))"

# More than eight tasks due: the rest are behind "n more".
$many = New-Data 'many' 'spaces'
$add = foreach ($n in 1..10) { (Text "Task $n"), (Key 'enter') }
$steps = @(Key 'ctrl-4'; Wait 'tasks-add'; Click 'tasks-view' 0; Wait 'tasks-add'; Click 'tasks-add') + $add + @(
    Click 'tasks-view' 2; Wait 'tasks-add'; Key 'ctrl-1'; Wait 'home-more'; Pause 200; Click 'home-more'; Wait 'tasks-add')
$run = Invoke-Focus $many (Save-Replay 'many' $steps)
$full = $run.Homes[-1]
Check ($full.TodayCount -eq 8 -and ($full.Today -join ',') -eq (1..8 | ForEach-Object { "Task $_" }) -join ',') "Home lists the first eight of ten tasks due ($($full.Today -join ','))"
Check ($run.TaskViews[-1] -eq 'today') "the more link goes to the Tasks page's Today view ($($run.TaskViews[-1]))"

# Start Focus with the lists full: six recent Spaces and eight tasks under
# the box, at the default window size. A click on a probe that isn't in
# view fails the replay.
$full = Join-Path $Data 'full'
$seededFull = & "$examples\seed.exe" $full --tasks 80
if ($LASTEXITCODE -ne 0) { throw 'seeding failed' }
"seed: $seededFull"
$steps = @(Key 'ctrl-1'; Wait 'home-recent' 5; Wait 'home-task-check' 0; Pause 300; Click 'home-focus'; Wait 'focus-pause')
$run = Invoke-Focus $full (Save-Replay 'full' $steps)
$fullHome = $run.Homes[-1]
Check ((Ran $run $steps) -and $fullHome.RecentCount -eq 6 -and $fullHome.TodayCount -eq 8 -and @($run.Timer | Where-Object { $_ -eq 'running' }).Count -ge 1) "with six recent Spaces and eight tasks listed, Start Focus is in view at the default window size and starts the timer (recent=$($fullHome.RecentCount) today=$($fullHome.TodayCount); timer $(($run.Timer | Select-Object -Unique) -join ' -> '))"

# A capture when the Inbox's document isn't in memory loads it first.
$forgot = New-Data 'forgot' 'fresh'
$steps = @(Wait 'home-capture'; Pause 200; Text 'after the load'; Key 'enter'; Wait 'home-inbox')
$run = Invoke-Focus $forgot (Save-Replay 'forgot' $steps) -Extra @('--forget-inbox')
$inbox = Read-Inbox (Get-Dump $forgot)
Check ($run.Homes[0].Inbox -eq '-' -and (Show-Home $run.Homes[-1]) -eq 'focused=True draft=0 status=[Saved to Inbox] inbox=5 recent=[] today=[] button=[Start Focus]') "with the Inbox's document not in memory, Enter loads it and then saves ($(Show-Home $run.Homes[0]) -> $(Show-Home $run.Homes[-1]))"
Check ($inbox.Count -eq 5 -and $inbox.Captures[4] -ceq 'after the load' -and $inbox.Captures[0] -ceq 'buy milk') "the capture is after the ones the file held ($(Show-Inbox $inbox))"

# A damaged Inbox: the text stays in the box with the reason.
$damaged = New-Data 'damaged' 'fresh'
$did = & "$examples\seed.exe" $damaged --damage-inbox
if ($LASTEXITCODE -ne 0) { throw 'damaging the Inbox failed' }
"seed: $did"
$steps = @(Wait 'home-capture'; Pause 200; Text 'keep me'; Key 'enter'; Pause 400; Text '!'; Pause 300)
$run = Invoke-Focus $damaged (Save-Replay 'damaged' $steps)
$said = @($run.Homes | Where-Object { $_.Status })[0]
Check ($run.Homes[0].Inbox -eq '-' -and $said -and $said.Status -like 'The Inbox couldn?t be read, so this wasn?t saved: *marks*' -and $said.Draft -eq 7 -and $said.Focused) "with a damaged Inbox, Enter keeps the text in the box and says why it wasn't saved ($(Show-Home $said))"
$run = Invoke-Focus $damaged (Save-Replay 'damaged-again' @(Wait 'home-capture'))
Check ($run.Homes[0].Draft -eq 8 -and $run.Homes[0].Inbox -eq '-') "the text is still there after a restart, as the draft ($(Show-Home $run.Homes[0]))"

if ($Shots) {
    . "$PSScriptRoot\win.ps1"
    New-Item -ItemType Directory -Force $Shots | Out-Null
    $seeded = & "$examples\seed.exe" (Join-Path $Data 'seeded') --tasks 40
    if ($LASTEXITCODE -ne 0) { throw 'seeding failed' }
    "seed: $seeded"
    $null = & "$examples\seed.exe" (Join-Path $Data 'seeded') --inbox 3
    function Save-Shot([string]$from, [string]$name, [string]$theme, [object[]]$shotSteps) {
        $dir = New-Data "shot-$theme-$name" $from
        $replay = Save-Replay "shot-$theme-$name" $shotSteps -gap 80 -quitAfter 6000
        $p = Start-Focus $dir $replay @('--theme', $theme)
        try {
            $h = Wait-Window -ProcessId $p.Id
            Start-Sleep -Milliseconds (2500 + 80 * @($shotSteps).Count)
            Save-WindowShot $h (Join-Path $Shots "$name-$theme.png")
        } finally {
            if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
        }
    }
    foreach ($theme in 'light', 'dark') {
        Save-Shot $null 'home-empty' $theme @(Wait 'home-capture')
        Save-Shot $null 'home-draft' $theme @(Wait 'home-capture'; Text 'Ask Dana about the offsite dates'; Key 'shift-enter'; Text 'and who books the room'; Key 'shift-enter'; Text 'before Friday')
        Save-Shot 'seeded' 'home-full' $theme @(Key 'ctrl-1'; Wait 'home-recent' 0; Text 'Renew the passport'; Key 'enter')
        Save-Shot 'tasks' 'home-running' $theme @(Key 'ctrl-1'; Wait 'home-focus')
    }
    "screenshots: $Shots"
}

if ($script:failures -gt 0) { "check-home failed: $script:failures of $($script:passes + $script:failures) checks"; exit 1 }
"check-home passed: $script:passes checks"
