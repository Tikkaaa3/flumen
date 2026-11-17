# Proves the Inbox in the running app: its pinned row on Spaces and the
# count it shows, no trash button and no title field, the Inbox first in the
# task and session Space pickers, a capture's button on hover and on the
# caret, the menu with its time, Escape and a press outside, a one-line and
# a three-line capture each moved to a Pages Space and to a canvas, the
# canvas's old boxes and strokes unchanged and the new boxes clear of them,
# make a task, delete, undo of each, the line at the foot and its links, a
# move into a Space whose document isn't in memory, a capture with ink on
# it, a tracked line moved, and a restart. It also proves the load queue and
# the move picker: the keys after a press outside the move picker and
# while it is open, a move that waits while another Space is opened or its
# target is trashed, the last of two targets winning, ten untitled Spaces in
# the move picker, and the foot when Make it a task made none.
#   pwsh -File scripts/check-inbox.ps1 [-Shots <folder>]
# It sends no input through Windows and never takes the foreground, so it
# can run while someone else uses this PC. Every launch passes
# --no-activate and drives the window with --replay, whose click, hover,
# and wait steps name probes the app paints. A probe that hasn't painted
# fails the replay with exit code 3, so a click can't miss quietly.
#
# Launches pass --report-focus. When the app quits it prints each state of
# the open Inbox that differed from the one before: its captures, each with
# its blocks, its time, and its first line, the blocks whose capture shows
# its button, the block the open menu is pinned to with the time the menu
# says, the move picker's rows with how many more match, and the line at
# the foot. It prints the Spaces list the same way, with the count on the
# Inbox's row. The checks read those, the dump, and check_db.
#
# The canvas case seeds a canvas with boxes and strokes, records its box and
# stroke lines from the dump and its canvas-box and canvas-stroke lines from
# --report-canvas, moves a one-line and a three-line capture into it, and
# reads both again.
#
# With -Shots it also saves PrintWindow captures, in light and in dark, of
# the Spaces list, the Inbox with a capture's button, the open menu on a
# three-line capture, the move picker, the foot after a move, and the canvas
# after the move.
param(
    [string]$Exe = 'target\release\focus.exe',
    [string]$Data = (Join-Path ([IO.Path]::GetTempPath()) 'focus-check-inbox'),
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

function Get-Dump([string]$dir, [switch]$Times) {
    $dump = if ($Times) { & "$examples\dump.exe" $dir --times 2>$null } else { & "$examples\dump.exe" $dir 2>$null }
    if ($LASTEXITCODE -ne 0) { throw "dump failed on $dir" }
    @($dump)
}
function Get-Db([string]$dir) { & "$examples\check_db.exe" $dir }
$clean = 'integrity=ok foreign-key-problems=0 task-problems=0'
function Unquote([string]$s) { $s -replace '\\"', '"' -replace '\\\\', '\' }
function Read-Number([string]$s) { [double]::Parse($s, $invariant) }

# The lines the dump prints under one Space's header, up to the next
# Space's or the first line that isn't a document's.
function Get-Section([string[]]$dump, [string]$header) {
    $inside = $false
    foreach ($line in $dump) {
        if ($line -ceq $header) { $inside = $true; continue }
        if ($inside -and $line -match '^(space|task|session|timer|prefs) ') { break }
        if ($inside) { $line }
    }
}

# The time the capture menu says for a capture made at `$ms`.
function Get-MenuTime([long]$ms) {
    $at = [DateTimeOffset]::FromUnixTimeMilliseconds($ms).LocalDateTime
    $day = if ($at.Date -eq [DateTime]::Now.Date) { 'Today' } elseif ($at.Date -eq [DateTime]::Now.Date.AddDays(-1)) { 'Yesterday' } else { $at.ToString('dddd d MMMM', $invariant) }
    "$day $($at.ToString('HH:mm', $invariant))"
}

# Each state of the open Inbox with its captures, and the other pages'
# lines the checks follow a click into.
function Read-Report([string[]]$lines) {
    $script:lastList = $null
    $inbox = [Collections.Generic.List[object]]::new()
    $q = '"((?:[^"\\]|\\.)*)"'
    foreach ($line in $lines) {
        if ($line -match "^inbox snapshot=\d+ captures=(\d+) button=(\S+) menu=(\S+) time=$q picker=(\w+) status=$q unix-ms=(\d+)$") {
            $inbox.Add([pscustomobject]@{
                    Count = [int]$Matches[1]; Button = $Matches[2]; Menu = $Matches[3]; MenuTime = Unquote $Matches[4]
                    Picker = $Matches[5] -eq 'true'; Status = Unquote $Matches[6]; Time = [long]$Matches[7]
                    Captures = [Collections.Generic.List[object]]::new(); Line = $line
                    Picks = [Collections.Generic.List[object]]::new(); More = 0
                })
        } elseif ($line -match "^pick ix=\d+ title=$q detail=$q$") {
            $inbox[$inbox.Count - 1].Picks.Add([pscustomobject]@{ Title = Unquote $Matches[1]; Detail = Unquote $Matches[2] })
        } elseif ($line -match '^pick-more count=(\d+)$') {
            $inbox[$inbox.Count - 1].More = [int]$Matches[1]
        } elseif ($line -match "^capture ix=\d+ blocks=(\d+)\.\.(\d+) at=(\S+) text=$q$") {
            $inbox[$inbox.Count - 1].Captures.Add([pscustomobject]@{ First = [int]$Matches[1]; End = [int]$Matches[2]; At = $Matches[3]; Text = Unquote $Matches[4] })
        }
    }
    $times = @{}
    foreach ($line in $lines) { if ($line -match '^replay step=(\d+) \S+ unix-ms=(\d+)$') { $times[[int]$Matches[1]] = [long]$Matches[2] } }
    [pscustomobject]@{
        Inbox = $inbox.ToArray()
        # Each change of the list's view, Inbox count, and row count, so a
        # snapshot that changed only in a field these checks don't read,
        # such as the focus, doesn't repeat one.
        Lists = @($lines | ForEach-Object { if ($_ -match '^spaces-list snapshot=\d+ (view=\w+ inbox=\S+ rows=\d+) ') { $Matches[1] } } | Where-Object { $_ -ne $script:lastList; $script:lastList = $_ })
        HomeInbox = @($lines | ForEach-Object { if ($_ -match '^home snapshot=\d+ .* inbox=(\S+) recent=') { $Matches[1] } })
        Opened = @($lines | ForEach-Object { if ($_ -match "^linked snapshot=\d+ space=$q ") { Unquote $Matches[1] } })
        Highlights = @($lines | ForEach-Object { if ($_ -match '^tasks snapshot=\d+ view=(\w+) rows=\d+ done-group=\S+ undo=.* highlight=(\d+) unix-ms=\d+$') { "$($Matches[1]):$($Matches[2])" } })
        Marks = @($lines | ForEach-Object { if ($_ -match "^line-mark block=(\d+) task=$q done=(\w+)$") { "$($Matches[1]):$(Unquote $Matches[2])" } })
        CanvasBoxes = Get-LastRun $lines '^canvas-box '
        CanvasStrokes = Get-LastRun $lines '^canvas-stroke '
        Steps = @($lines | Where-Object { $_ -like 'replay step=*' })
        StepTimes = $times
        Lines = $lines
    }
}
# The last unbroken run of lines that match, which is the set a report
# printed last.
function Get-LastRun([string[]]$lines, [string]$pattern) {
    $run = [Collections.Generic.List[string]]::new(); $last = @()
    foreach ($line in $lines) {
        if ($line -match $pattern) { $run.Add($line) } elseif ($run.Count) { $last = $run.ToArray(); $run.Clear() }
    }
    if ($run.Count) { $last = $run.ToArray() }
    , @($last)
}
# A state of the Inbox as one line: each capture's first line with its
# number of blocks when it has more than one.
function Show-Inbox($s) {
    if (-not $s) { return '(none)' }
    $captures = $s.Captures | ForEach-Object { if ($_.End - $_.First -gt 1) { "$($_.Text) (+$($_.End - $_.First - 1))" } else { $_.Text } }
    "[$($captures -join ' | ')] button=$($s.Button) menu=$($s.Menu) status=[$($s.Status)]"
}
function Show-Captures($s) { ($s.Captures | ForEach-Object { "$($_.First)..$($_.End) $($_.Text)" }) -join ' | ' }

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

# Launches with a replay that ends in quit. Returns the parsed report, or
# with -Failing the exit code and what the app said.
function Invoke-Focus([string]$dir, [string]$replay, [string[]]$Extra = @(), [switch]$Failing) {
    $p = Start-Focus $dir $replay $Extra
    $stdout = $p.StandardOutput.ReadToEndAsync()
    $stderr = $p.StandardError.ReadToEndAsync()
    try {
        if (-not $p.WaitForExit(120000)) { throw "focus did not quit after $replay" }
    } finally {
        if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
    }
    if ($Failing) { return [pscustomobject]@{ Code = $p.ExitCode; Reason = $stderr.Result.Trim() } }
    if ($p.ExitCode -ne 0 -or $stderr.Result.Trim()) { throw "focus exited $($p.ExitCode) after ${replay}: $($stderr.Result)" }
    Read-Report @($stdout.Result -split "`r?`n" | Where-Object { $_ })
}

function New-Data([string]$name, [string]$from) {
    $dir = Join-Path $Data $name
    if ($from) { Copy-Item -Recurse (Join-Path $Data $from) $dir } else { New-Item -ItemType Directory -Force $dir | Out-Null }
    $dir
}

function Click([string]$probe, [int]$nth = 0) { @{ click = $probe; nth = $nth } }
function Wait([string]$probe, [int]$nth = 0) { @{ wait = $probe; nth = $nth } }
function Hover([string]$probe, [int]$nth = 0) { @{ hover = $probe; nth = $nth } }
function Key([string]$key) { @{ key = $key } }
function Text([string]$text) { @{ text = $text } }
function Pause([int]$ms) { @{ pause = $ms } }
function Advance([string]$by) { @{ advance = $by } }
function At-Char([int]$block, [int]$offset, [double]$dx = 0, [double]$dy = 13) { [ordered]@{ block = $block; offset = $offset; dx = $dx; dy = $dy } }
function Ran($run, [object[]]$steps) { $run.Steps.Count -eq @($steps | Where-Object { -not $_.Contains('pause') }).Count + 1 }
# A capture typed on Home, its lines broken by Shift+Enter.
function Capture([string[]]$lines) {
    Text $lines[0]
    foreach ($line in $lines | Select-Object -Skip 1) { Key 'shift-enter'; Text $line }
    Key 'enter'
}
function Open-Inbox { Wait 'home-inbox'; Click 'home-inbox'; Wait 'inbox-title'; Pause 300 }
# The pointer on a line of a capture, a press on the button on the
# capture's last block, and the menu open.
function Open-Menu([int]$line, [int]$last) { Hover 'capture-line' $line; Wait 'capture-button' $last; Click 'capture-button' $last; Wait 'capture-move' }
# The menu's Move to a Space, and the picker's row `$row`.
function Move-To([int]$line, [int]$last, [int]$row) { Open-Menu $line $last; Click 'capture-move'; Wait 'picker-item' $row; Click 'picker-item' $row; Pause 300 }

Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $Data | Out-Null

# The base every case starts from: a canvas with six boxes and six strokes,
# a Pages Space, and ten captures made on Home, the first three days ago.
$base = Join-Path $Data 'base'
$seeded = & "$examples\seed.exe" $base --canvas 6 --strokes 6
if ($LASTEXITCODE -ne 0) { throw 'seeding the canvas failed' }
"seed: $seeded"
$canvasTitle = @(Get-Dump $base | ForEach-Object { if ($_ -match '^space "(.*)" canvas$') { $Matches[1] } })[0]
$trip = 'trip ideas', 'book the ferry', 'pack the tent'
$room = 'room layout', 'desk by the window', 'shelf on the left'
$steps = @(
    Key 'ctrl-1'; Key 'ctrl-2'; Key 'ctrl-2'; Wait 'new-pages'; Click 'new-pages'; Wait 'space-trash'
    Text 'Plan'; Key 'enter'; Text 'First line of the plan'; Key 'ctrl-1'; Wait 'home-capture'
    Advance '-4320m'; Capture 'older thought'; Advance '4320m'
    Capture 'buy stamps'; Capture $trip; Capture 'sketch the logo'; Capture $room
    Capture 'renew the passport'; Capture 'old receipt'; Capture 'ink me'; Capture 'unloaded one'; Capture 'unloaded two'
)
$run = Invoke-Focus $base (Save-Replay 'base' $steps)
Check ((Ran $run $steps) -and $run.HomeInbox[-1] -eq '10') "the base holds a canvas, a Pages Space, and ten captures made on Home ($($run.HomeInbox[-1]) captures)"
$baseDump = Get-Dump $base -Times
$baseInbox = @(Get-Section $baseDump 'space "Inbox" inbox captures=10')
# Each Inbox block's time, by its text.
$madeAt = @{}
foreach ($line in $baseInbox) { if ($line -match '^p \[\] "(.*)" captured (\d+)$') { $madeAt[$Matches[1]] = [long]$Matches[2] } }
Check ($baseInbox.Count -eq 14 -and $madeAt.Count -eq 14 -and @($trip | ForEach-Object { $madeAt[$_] } | Select-Object -Unique).Count -eq 1 -and $madeAt['buy stamps'] - $madeAt['older thought'] -gt 259000000) "the Inbox holds them in 14 blocks, a time on each, one time for a capture's three lines, and the first three days older ($($baseInbox.Count) blocks)"

# The pinned row on Spaces, the Trash without it, and the open Inbox with
# its name where the title field is and no Move to Trash.
$rows = New-Data 'rows' 'base'
$steps = @(
    Key 'ctrl-2'; Key 'ctrl-2'; Wait 'inbox-row'; Pause 200; Click 'trash-toggle'; Pause 200; Click 'trash-toggle'; Wait 'inbox-row'
    Click 'inbox-row'; Wait 'inbox-title'; Pause 200; Text 'x'; Pause 300
)
$run = Invoke-Focus $rows (Save-Replay 'rows' $steps)
Check (Ran $run $steps) "the replay ran all its steps and quit ($($run.Steps.Count) step lines)"
Check (($run.Lists -join ' / ') -eq 'view=spaces inbox=10 rows=2 / view=trash inbox=none rows=0 / view=spaces inbox=10 rows=2') "the Inbox is a pinned row above the two Spaces with its ten captures counted, and the Trash has no such row ($($run.Lists -join ' / '))"
Check (($run.Opened | Select-Object -Last 1) -eq 'Inbox' -and $run.Inbox[-1].Captures[0].Text -ceq 'xolder thought') "a click on the row opens the Inbox, and typing goes to the page, since no title field takes it ($($run.Inbox[-1].Captures[0].Text))"
$failed = Invoke-Focus $rows (Save-Replay 'rows-trash' @(Wait 'inbox-title'; Click 'space-trash')) -Failing
Check ($failed.Code -eq 3 -and $failed.Reason -match 'click failed: space-trash 0 has not painted \(0 space-trash probes painted\)') "the open Inbox has no Move to Trash button to click (exit $($failed.Code): $($failed.Reason))"
$dump = Get-Dump $rows
Check (@($dump | Where-Object { $_ -ceq 'space "Inbox" inbox captures=10' }).Count -eq 1 -and @($dump | Where-Object { $_ -like 'space *' }).Count -eq 3) "the Inbox is still the Inbox, beside the two Spaces ($(@($dump | Where-Object { $_ -like 'space *' }) -join ' / '))"
$unread = New-Data 'unread' 'base'
$run = Invoke-Focus $unread (Save-Replay 'unread' @(Key 'ctrl-2'; Key 'ctrl-2'; Wait 'inbox-row'; Pause 200)) -Extra @('--forget-inbox')
Check (($run.Lists -join ' / ') -eq 'view=spaces inbox=- rows=2') "with the Inbox's document not in memory the row shows no count ($($run.Lists -join ' / '))"

# The task and the session Space pickers list the Inbox first.
$pickers = New-Data 'pickers' 'base'
$steps = @(
    Key 'ctrl-4'; Wait 'tasks-add'; Click 'tasks-add'; Text 'Sort the mail'; Key 'enter'
    Hover 'task-row' 0; Wait 'task-link' 0; Click 'task-link' 0; Wait 'picker-item' 0; Click 'picker-item' 0; Key 'escape'
    Key 'ctrl-3'; Wait 'focus-spaces'; Click 'focus-spaces'; Wait 'picker-item' 0; Click 'picker-item' 0; Pause 300
)
$run = Invoke-Focus $pickers (Save-Replay 'pickers' $steps)
$dump = Get-Dump $pickers
$linked = @($dump | Where-Object { $_ -like 'task *' })
$timer = @($dump | Where-Object { $_ -like 'timer *' })
Check ((Ran $run $steps) -and $linked.Count -eq 1 -and $linked[0] -clike 'task open "Sort the mail" due * line - links `["Inbox"`]') "the first row of a task's Space picker is the Inbox, and picking it links the task to it ($($linked -join ' / '))"
Check ($timer.Count -eq 1 -and $timer[0] -clike 'timer * picks - `["Inbox"`]') "the first row of the session's Space picker is the Inbox ($($timer -join ' / '))"

# A capture's button: on the caret's capture, on the one under the pointer,
# gone in draw mode, and alone while its menu is open. The menu's time, and
# what closes it.
$buttons = New-Data 'buttons' 'base'
$steps = @(
    Open-Inbox
    Hover 'capture-line' 3; Wait 'capture-button' 4; Pause 200
    Key 'down'; Key 'down'; Pause 200
    Hover 'capture-line' 9; Wait 'capture-button' 9; Pause 200
    Key 'ctrl-d'; Pause 200; Key 'ctrl-d'; Pause 200
    Click 'capture-button' 9; Wait 'capture-move'; Pause 200; Hover 'capture-line' 0; Pause 200; Key 'escape'; Pause 200
    Click 'capture-button' 0; Wait 'capture-task'; Pause 200; Click 'inbox-title'; Pause 200
    Open-Menu 3 4; Pause 200; Click 'capture-button' 4; Pause 200
    Open-Menu 3 4; Click 'capture-move'; Wait 'picker-item' 1; Pause 200; Text 'inbox'; Pause 200; Key 'enter'; Pause 200; Key 'escape'; Pause 200
    Text 'z'; Pause 300
)
$run = Invoke-Focus $buttons (Save-Replay 'buttons' $steps)
Check (Ran $run $steps) "the replay ran all its steps and quit ($($run.Steps.Count) step lines)"
$states = $run.Inbox
"  the Inbox, change by change:"; $states | ForEach-Object { "    button=$($_.Button) menu=$($_.Menu) time=[$($_.MenuTime)] picker=$($_.Picker) status=[$($_.Status)] captures=$($_.Count)" }
$seen = @($states | ForEach-Object { "$($_.Button)/$($_.Menu)" })
$deduped = @($seen | Where-Object { $_ -ne $script:lastSeen; $script:lastSeen = $_ })
Check ($states[0].Count -eq 10 -and (Show-Captures $states[0]) -ceq '0..1 older thought | 1..2 buy stamps | 2..5 trip ideas | 5..6 sketch the logo | 6..9 room layout | 9..10 renew the passport | 10..11 old receipt | 11..12 ink me | 12..13 unloaded one | 13..14 unloaded two') "the open Inbox reports its ten captures, each with its blocks and its first line ($(Show-Captures $states[0]))"
Check (@($states[0].Captures | Where-Object { [long]$_.At -ne $madeAt[$_.Text] }).Count -eq 0) 'and each with the time the dump holds for it'
Check ($deduped[0] -eq '0/-') "the caret's capture shows its button with no pointer near ($($deduped[0]))"
Check ($deduped[1] -eq '0,4/-') "the pointer on the second line of a three-line capture shows the button on its last line too ($($deduped[1]))"
Check ($deduped[2] -eq '1,4/-' -and $deduped[3] -eq '4/-') "the button follows the caret down, one capture and then the next, where the pointer already is ($($deduped[2..3] -join ' -> '))"
Check ($deduped[4] -eq '4,9/-' -and $deduped[5] -eq '-/-' -and $deduped[6] -eq '4,9/-') "draw mode shows no capture button, and leaving it shows them again ($($deduped[4..6] -join ' -> '))"
$open = @($states | Where-Object { $_.Menu -eq '9' })
Check ($open.Count -ge 1 -and @($open | Where-Object { $_.Button -ne '9' }).Count -eq 0 -and $open[0].MenuTime -ceq (Get-MenuTime $madeAt['renew the passport']) -and $open[0].MenuTime -like 'Today ??:??') "a press on the button opens the menu, pinned: only that button shows, wherever the pointer goes, and its first line is when the capture was made ($($open[0].MenuTime); buttons $(@($open | ForEach-Object { $_.Button }) -join ','))"
$afterEscape = $states[[array]::IndexOf($states, $open[-1]) + 1]
Check ($afterEscape.Menu -eq '-' -and $afterEscape.Count -eq 10) "Escape closes the menu and changes nothing ($(Show-Inbox $afterEscape))"
$older = @($states | Where-Object { $_.Menu -eq '0' })
$afterOutside = if ($older) { $states[[array]::IndexOf($states, $older[-1]) + 1] } else { $null }
Check ($older.Count -ge 1 -and $older[0].MenuTime -ceq (Get-MenuTime $madeAt['older thought']) -and $older[0].MenuTime -match '^\w+day \d+ \w+ \d\d:\d\d$') "a capture from three days ago says its day and its time ($($older[0].MenuTime))"
Check ($afterOutside -and $afterOutside.Menu -eq '-') "a press outside the menu closes it ($(Show-Inbox $afterOutside))"
$pinned4 = @($states | Where-Object { $_.Menu -eq '4' })
$toggled = if ($pinned4) { $states[[array]::IndexOf($states, $pinned4[0]) + 1] } else { $null }
Check ($pinned4.Count -ge 2 -and $toggled.Menu -eq '-' -and -not $pinned4[0].Picker) "a press on the button of an open menu closes it ($($pinned4[0].Menu) -> $($toggled.Menu))"
$picking = @($states | Where-Object { $_.Picker })
Check ($picking.Count -ge 1 -and @($picking | Where-Object { $_.Menu -ne '4' -or $_.Button -ne '4' }).Count -eq 0) "Move to a Space swaps the items for the picker, still pinned to the capture ($(@($picking | ForEach-Object { "$($_.Button)/$($_.Menu)" }) -join ' '))"
Check (@($states | Where-Object { $_.Status }).Count -eq 0 -and $states[-1].Menu -eq '-' -and $states[-1].Count -eq 10) "typing Inbox in the picker finds no Space to move to, Enter moves nothing, and Escape closes it ($(Show-Inbox $states[-1]))"
Check ($states[-1].Captures[1].Text -ceq 'zbuy stamps' -or @($states[-1].Captures | Where-Object { $_.Text -like '*z*' }).Count -eq 1) "after the picker closes the editor has the keys again ($(@($states[-1].Captures | Where-Object { $_.Text -like '*z*' } | ForEach-Object { $_.Text }) -join ', '))"

# A press outside the picker gives the keys back to the editor, with no
# click in it.
$outside = New-Data 'outside' 'base'
$steps = @(Open-Inbox; Open-Menu 3 4; Click 'capture-move'; Wait 'picker-item' 1; Pause 200; Click 'inbox-title'; Pause 200; Text 'q'; Pause 300)
$run = Invoke-Focus $outside (Save-Replay 'outside' $steps)
$typed = @(Get-Section (Get-Dump $outside) 'space "Inbox" inbox captures=10' | Where-Object { $_ -like '*q*' })
Check ((Ran $run $steps) -and $run.Inbox[-1].Menu -eq '-' -and ($typed -join ' / ') -cmatch '^p \[\] "qolder thought" captured \d+$') "a press outside the picker closes it, and a letter typed then, with no click in the page, is in the Inbox's file ($($typed -join ' / '))"

# Shift+F10 on the capture whose menu the mouse opened closes it, and the
# editor keeps the keys.
$toggle = New-Data 'toggle' 'base'
$steps = @(Open-Inbox; Click 'capture-button' 0; Wait 'capture-task'; Pause 200; Key 'shift-f10'; Pause 200; Text 'q'; Pause 300)
$run = Invoke-Focus $toggle (Save-Replay 'toggle' $steps)
$typed = @(Get-Section (Get-Dump $toggle) 'space "Inbox" inbox captures=10' | Where-Object { $_ -like '*q*' })
Check ((Ran $run $steps) -and $run.Inbox[-1].Menu -eq '-' -and $typed.Count -eq 1) "Shift+F10 closes a capture menu the mouse opened, and a letter typed then is in the Inbox's file (menu $($run.Inbox[-1].Menu): $($typed -join ' / '))"

# The picker has the keys: Ctrl+D, Ctrl+Enter, Ctrl+Shift+Enter, Ctrl+Z, and
# Ctrl+Backspace don't reach the checklist line the caret is on behind it,
# which was typed in this run, so a Ctrl+Z that reached it would undo it.
$keys = New-Data 'keys' 'base'
$steps = @(
    Open-Inbox; Key 'ctrl-end'; Key 'enter'; Text '[] call the bank'; Pause 200
    Open-Menu 14 14; Click 'capture-move'; Wait 'picker-item' 1; Pause 200
    Key 'ctrl-enter'; Key 'ctrl-shift-enter'; Key 'ctrl-z'; Key 'ctrl-backspace'; Pause 200; Key 'ctrl-d'; Pause 200; Key 'escape'; Pause 300
)
$run = Invoke-Focus $keys (Save-Replay 'keys' $steps)
$picking = @($run.Inbox | Where-Object { $_.Picker })
$after = if ($picking) { @($run.Inbox)[([array]::IndexOf($run.Inbox, $picking[0]))..($run.Inbox.Count - 1)] } else { @() }
$said = @($after | ForEach-Object { "$($_.Button)/$($_.Menu)/$($_.Picker)" } | Select-Object -Unique)
Check ((Ran $run $steps) -and $said.Count -eq 2 -and $said[0] -eq '14/14/True' -and $said[1] -like '*14/-/False') "Ctrl+D in the picker leaves it open and draw mode off, so the caret's capture shows its button once Escape closes the picker ($($said -join ' '))"
$dump = Get-Dump $keys
$line = @($dump | Where-Object { $_ -like '*call the bank*' })
Check (($line -join ' / ') -cmatch '^check \[\] "call the bank" captured \d+$') "Ctrl+Enter, Ctrl+Shift+Enter, Ctrl+Z, and Ctrl+Backspace in the picker leave the caret's line as typed, unchecked, and untracked ($($line -join ' / '))"

# A one-line and a three-line capture moved to a Pages Space. Undo in the
# Inbox brings one back and leaves the copy, and undo in the target does
# nothing.
$pages = New-Data 'pages' 'base'
$steps = @(
    Open-Inbox
    Move-To 1 1 0
    Move-To 2 3 0
    Key 'ctrl-z'; Pause 300
    Wait 'capture-status-link'; Click 'capture-status-link'; Wait 'space-trash'; Pause 300; Key 'ctrl-z'; Pause 300
)
$run = Invoke-Focus $pages (Save-Replay 'pages' $steps)
Check (Ran $run $steps) "the replay ran all its steps and quit ($($run.Steps.Count) step lines)"
$states = $run.Inbox
"  the Inbox, change by change:"; $states | ForEach-Object { "    $(Show-Inbox $_)" }
$moved = @($states | Where-Object { $_.Status -ceq 'Moved to Plan' })
Check ($moved.Count -ge 1 -and $moved[0].Count -eq 9 -and @($moved[0].Captures | Where-Object { $_.Text -ceq 'buy stamps' }).Count -eq 0) "moving a one-line capture takes it out of the Inbox and the foot says where it went ($(Show-Inbox $moved[0]))"
$eight = @($states | Where-Object { $_.Count -eq 8 })
Check ($eight.Count -ge 1 -and (Show-Captures $eight[-1]) -ceq '0..1 older thought | 1..2 sketch the logo | 2..5 room layout | 5..6 renew the passport | 6..7 old receipt | 7..8 ink me | 8..9 unloaded one | 9..10 unloaded two') "moving the three-line capture takes all three lines, and the captures around it keep their places ($(Show-Captures $eight[-1]))"
$undone = $states[-1]
Check ((Show-Captures $undone) -ceq '0..1 older thought | 1..4 trip ideas | 4..5 sketch the logo | 5..8 room layout | 8..9 renew the passport | 9..10 old receipt | 10..11 ink me | 11..12 unloaded one | 12..13 unloaded two' -and [long]$undone.Captures[1].At -eq $madeAt['trip ideas']) "Ctrl+Z in the Inbox brings the capture back where it was, with its time ($(Show-Captures $undone))"
Check (($run.Opened | Select-Object -Last 1) -eq 'Plan') "the foot's Open link opens the Space the capture went to ($(($run.Opened | Select-Object -Unique) -join ' -> '))"
$dump = Get-Dump $pages -Times
$plan = @(Get-Section $dump 'space "Plan"')
$expected = @('First line of the plan', 'buy stamps') + $trip
$planTexts = @($plan | ForEach-Object { if ($_ -match '^p \[\] "(.*)" captured (\d+)$') { $Matches[1] } })
Check (($planTexts -join ' / ') -ceq ($expected -join ' / ')) "both captures are at the end of the Pages Space, in order, their text as it was, and Ctrl+Z there took nothing back ($($planTexts -join ' / '))"
$kept = @($plan | ForEach-Object { if ($_ -match '^p \[\] "(.*)" captured (\d+)$' -and $madeAt.ContainsKey($Matches[1])) { [long]$Matches[2] -eq $madeAt[$Matches[1]] } })
Check ($kept.Count -eq 4 -and $kept -notcontains $false) "each moved line keeps the time it was captured at ($(@($plan | Select-Object -Skip 1) -join ' / '))"
Check (@(Get-Section $dump 'space "Inbox" inbox captures=9' | Where-Object { $_ -match '^p \[\] "(trip ideas|book the ferry|pack the tent)" captured ' + $madeAt['trip ideas'] + '$' }).Count -eq 3) 'the file holds the capture that came back, as one capture again'
Check ((Get-Db $pages) -eq $clean) "the database is clean ($(Get-Db $pages))"

# A restart shows the same Inbox. The foot says Deleted for 8 seconds, and
# Ctrl+Z brings the capture back.
$steps = @(Key 'ctrl-2'; Key 'ctrl-2'; Wait 'inbox-row'; Click 'inbox-row'; Wait 'inbox-title'; Pause 300; Open-Menu 9 9; Click 'capture-delete'; Pause 8700; Key 'ctrl-z'; Pause 300)
$run = Invoke-Focus $pages (Save-Replay 'restart' $steps)
$states = $run.Inbox
Check ((Show-Captures $states[0]) -ceq (Show-Captures $undone) -and (@($states[0].Captures | ForEach-Object { $_.At }) -join ',') -eq (@($undone.Captures | ForEach-Object { $_.At }) -join ',')) "after a restart the Inbox holds the same captures with the same times ($(Show-Captures $states[0]))"
$deleted = @($states | Where-Object { $_.Status -ceq 'Deleted' })
$quiet = if ($deleted) { $states[[array]::IndexOf($states, $deleted[-1]) + 1] } else { $null }
$shownFor = if ($quiet) { $quiet.Time - $deleted[0].Time } else { -1 }
Check ($deleted.Count -ge 1 -and $deleted[0].Count -eq 8 -and @($deleted[0].Captures | Where-Object { $_.Text -ceq 'old receipt' }).Count -eq 0) "Delete removes the capture and the foot says so ($(Show-Inbox $deleted[0]))"
Check ($quiet -and $quiet.Status -eq '' -and $shownFor -ge 7900 -and $shownFor -le 8600) "the foot says it for 8 seconds ($shownFor ms)"
Check ((Show-Captures $states[-1]) -ceq (Show-Captures $undone)) "Ctrl+Z brings the deleted capture back where it was ($(Show-Captures $states[-1]))"

# The canvas before any move: its lines in the dump and in --report-canvas.
$before = New-Data 'before' 'base'
$beforeRun = Invoke-Focus $before (Save-Replay 'before' @(Key 'ctrl-2'; Key 'ctrl-2'; Wait 'space-row' 1; Click 'space-row' 1; Wait 'space-trash'; Pause 800)) -Extra @('--report-canvas')
$canvasHeader = "space `"$canvasTitle`" canvas"
$beforeDump = @(Get-Section (Get-Dump $base) $canvasHeader)
Check (@($beforeDump | Where-Object { $_ -like 'box *' }).Count -eq 6 -and @($beforeDump | Where-Object { $_ -like 'stroke *' }).Count -eq 6 -and $beforeRun.CanvasBoxes.Count -eq 6 -and $beforeRun.CanvasStrokes.Count -eq 6) "the canvas holds six boxes and six strokes before the moves, in the dump and in the app ($($beforeDump.Count) dump lines, $($beforeRun.CanvasBoxes.Count) boxes and $($beforeRun.CanvasStrokes.Count) strokes reported)"

# A one-line and a three-line capture moved to the canvas.
$canvas = New-Data 'canvas' 'base'
$steps = @(
    Open-Inbox
    Move-To 5 5 1
    Move-To 6 7 0
    Wait 'capture-status-link'; Click 'capture-status-link'; Wait 'space-trash'; Pause 800; Key 'ctrl-z'; Pause 400
)
$run = Invoke-Focus $canvas (Save-Replay 'canvas' $steps) -Extra @('--report-canvas')
Check (Ran $run $steps) "the replay ran all its steps and quit ($($run.Steps.Count) step lines)"
$states = $run.Inbox
"  the Inbox, change by change:"; $states | ForEach-Object { "    $(Show-Inbox $_)" }
$said = @($states | Where-Object { $_.Status } | ForEach-Object { $_.Status } | Select-Object -Unique)
Check (($said -join ' / ') -ceq "Moved to $canvasTitle" -and (Show-Captures $states[-1]) -ceq '0..1 older thought | 1..2 buy stamps | 2..5 trip ideas | 5..6 renew the passport | 6..7 old receipt | 7..8 ink me | 8..9 unloaded one | 9..10 unloaded two') "both captures left the Inbox for the canvas, which the picker listed second and then, once used, first ($($said -join ' / '); $(Show-Captures $states[-1]))"
Check (($run.Opened | Select-Object -Last 1) -eq $canvasTitle) "the foot's Open link opens the canvas ($(($run.Opened | Select-Object -Unique) -join ' -> '))"
$afterDump = @(Get-Section (Get-Dump $canvas) $canvasHeader)
# The dump's lines without the boxes whose seq the canvas didn't hold
# before, and those boxes with their blocks.
$oldSeqs = @($beforeDump | ForEach-Object { if ($_ -match '^box (\d+) ') { $Matches[1] } })
$rest = [Collections.Generic.List[string]]::new(); $added = [Collections.Generic.List[string]]::new(); $inNew = $false
foreach ($line in $afterDump) {
    if ($line -match '^box (\d+) ') { $inNew = $oldSeqs -notcontains $Matches[1] } elseif ($line -match '^(stroke|view) ') { $inNew = $false }
    if ($inNew) { $added.Add($line) } else { $rest.Add($line) }
}
Check (($rest -join "`n") -ceq ($beforeDump -join "`n")) "every line the dump held for the canvas is identical after the moves: its view, six boxes, their blocks, and six strokes ($($rest.Count) of $($beforeDump.Count) lines)"
$addedBoxes = @($added | Where-Object { $_ -like 'box *' })
$addedText = @($added | Where-Object { $_ -notlike 'box *' })
Check ($addedBoxes.Count -eq 2 -and ($addedText -join ' / ') -ceq ((@('sketch the logo') + $room | ForEach-Object { "p [] `"$_`"" }) -join ' / ')) "exactly two boxes were added, one holding the one line and one the three, text as it was ($($added -join ' / '))"
$oldBoxLines = @($run.CanvasBoxes | Where-Object { $beforeRun.CanvasBoxes -ccontains $_ })
$newBoxLines = @($run.CanvasBoxes | Where-Object { $beforeRun.CanvasBoxes -cnotcontains $_ })
Check ($oldBoxLines.Count -eq 6 -and (($run.CanvasBoxes | Select-Object -First 6) -join "`n") -ceq ($beforeRun.CanvasBoxes -join "`n")) "in the app every old box reports the line it reported before: its id, origin, width, height, blocks, and rows ($($oldBoxLines.Count) of 6)"
Check (($run.CanvasStrokes -join "`n") -ceq ($beforeRun.CanvasStrokes -join "`n")) "and every old stroke the line it reported before ($($run.CanvasStrokes.Count) strokes)"
$n = '(-?[\d.]+)'
function Read-BoxRect([string]$line) {
    if ($line -notmatch "^canvas-box seq=(\d+) id=\S+ origin=$n,$n width=$n height=$n ") { throw "not a box line: $line" }
    $x = Read-Number $Matches[2]; $y = Read-Number $Matches[3]
    [pscustomobject]@{ Name = "box $($Matches[1])"; L = $x; T = $y; R = $x + (Read-Number $Matches[4]); B = $y + (Read-Number $Matches[5]) }
}
function Read-StrokeRect([string]$line) {
    if ($line -notmatch "^canvas-stroke seq=(\d+) .* bounds=$n,$n,$n,$n$") { throw "not a stroke line: $line" }
    [pscustomobject]@{ Name = "stroke $($Matches[1])"; L = Read-Number $Matches[2]; T = Read-Number $Matches[3]; R = Read-Number $Matches[4]; B = Read-Number $Matches[5] }
}
function Test-Meet($a, $b) { $a.L -le $b.R -and $b.L -le $a.R -and $a.T -le $b.B -and $b.T -le $a.B }
$old = @($beforeRun.CanvasBoxes | ForEach-Object { Read-BoxRect $_ }) + @($beforeRun.CanvasStrokes | ForEach-Object { Read-StrokeRect $_ })
$new = @($newBoxLines | ForEach-Object { Read-BoxRect $_ })
"  new boxes: $(@($new | ForEach-Object { "$($_.Name) $($_.L),$($_.T) to $($_.R),$($_.B)" }) -join ' / ')"
"  old right edge: $(($old | Measure-Object R -Maximum).Maximum), old top: $(($old | Measure-Object T -Minimum).Minimum)"
$meets = @(foreach ($box in $new) { foreach ($thing in $old) { if (Test-Meet $box $thing) { "$($box.Name) meets $($thing.Name)" } } })
Check ($new.Count -eq 2 -and $meets.Count -eq 0) "from the reported rectangles, neither new box meets any of the six old boxes or the bounds of any of the six old strokes ($(if ($meets) { $meets -join ', ' } else { 'none meet' }))"
Check ($new.Count -eq 2 -and -not (Test-Meet $new[0] $new[1])) 'and the two new boxes do not meet each other'
$oldRight = ($old | Measure-Object R -Maximum).Maximum; $oldTop = ($old | Measure-Object T -Minimum).Minimum
Check ($new.Count -eq 2 -and [Math]::Abs($new[0].L - ($oldRight + 48)) -lt 0.02 -and [Math]::Abs($new[0].T - $oldTop) -lt 0.02 -and [Math]::Abs($new[1].L - ($new[0].R + 48)) -lt 0.02 -and [Math]::Abs($new[1].T - $oldTop) -lt 0.02) "the first new box is 48 right of everything and level with the topmost thing, and the second 48 right of the first ($($new[0].L),$($new[0].T) and $($new[1].L),$($new[1].T))"
Check ((Get-Db $canvas) -eq $clean) "the database is clean ($(Get-Db $canvas))"

# Make it a task, Show, and undo, which brings the capture back and leaves
# the task.
$task = New-Data 'task' 'base'
$steps = @(
    Open-Inbox
    Hover 'capture-line' 3; Wait 'capture-button' 4; Click 'capture-button' 4; Wait 'capture-task'; Click 'capture-task'; Pause 300
    Key 'ctrl-z'; Pause 300
    Wait 'capture-status-link'; Click 'capture-status-link'; Wait 'tasks-add'; Pause 300
)
$run = Invoke-Focus $task (Save-Replay 'task' $steps)
Check (Ran $run $steps) "the replay ran all its steps and quit ($($run.Steps.Count) step lines)"
$states = $run.Inbox
$made = @($states | Where-Object { $_.Status -ceq 'Made a task' })
Check ($made.Count -ge 1 -and $made[0].Count -eq 9 -and @($made[0].Captures | Where-Object { $_.Text -ceq 'trip ideas' }).Count -eq 0) "Make it a task takes the three-line capture out of the Inbox and the foot says so ($(Show-Inbox $made[0]))"
$dump = Get-Dump $task
$tasks = @($dump | Where-Object { $_ -like 'task *' })
Check (($tasks -join ' / ') -ceq 'task open "trip ideas book the ferry pack the tent" due - line - links []') "the task's title is the capture's lines joined by spaces, with no due date and no link ($($tasks -join ' / '))"
Check ($states[-1].Count -eq 10 -and (Show-Captures $states[-1]) -ceq (Show-Captures $states[0])) "Ctrl+Z brings the capture back and leaves the task ($(Show-Captures $states[-1]))"
Check ($run.Highlights.Count -ge 1 -and $run.Highlights[-1] -match '^\w+:0$') "the foot's Show link goes to the task on the Tasks page and highlights it ($($run.Highlights -join ' '))"

# Ink on a capture stays in the Inbox when the capture is deleted.
$inked = New-Data 'inked' 'base'
$steps = @(
    Open-Inbox
    Key 'ctrl-d'; @{ down = (At-Char 11 0 2 13) }; @{ move = (At-Char 11 3 0 8) }; @{ move = (At-Char 11 5 0 16) }; @{ up = (At-Char 11 5 0 16) }; Key 'ctrl-d'; Pause 300
)
$run = Invoke-Focus $inked (Save-Replay 'inked-draw' $steps)
$strokeBefore = @(Get-Section (Get-Dump $inked) 'space "Inbox" inbox captures=10' | Where-Object { $_ -like 'stroke *' })
Check ((Ran $run $steps) -and $strokeBefore.Count -eq 1 -and $strokeBefore[0] -match '^stroke 0 text 11 \d+ ') "a stroke drawn on a capture's text is anchored to its block ($($strokeBefore -join ' / '))"
$steps = @(Key 'ctrl-2'; Key 'ctrl-2'; Wait 'inbox-row'; Click 'inbox-row'; Wait 'inbox-title'; Pause 300; Open-Menu 11 11; Click 'capture-delete'; Pause 300)
$run = Invoke-Focus $inked (Save-Replay 'inked-delete' $steps)
$dump = Get-Dump $inked
$strokeAfter = @(Get-Section $dump 'space "Inbox" inbox captures=9' | Where-Object { $_ -like 'stroke *' })
Check ((Ran $run $steps) -and $run.Inbox[-1].Count -eq 9 -and @($dump | Where-Object { $_ -like '*"ink me"*' }).Count -eq 0) "the inked capture is deleted ($(Show-Inbox $run.Inbox[-1]))"
Check ($strokeAfter.Count -eq 1 -and $strokeAfter[0] -match '^stroke 0 text 10 11 ' -and (Get-Db $inked) -eq $clean) "its ink stays in the Inbox, at the end of the block before, and the database is clean ($($strokeAfter -join ' / '); $(Get-Db $inked))"

# A move into a Space whose document isn't in memory. The canvas takes
# three seconds to load. During the load a second capture is moved there and
# then deleted.
$slow = New-Data 'slow' 'base'
$steps = @(
    Open-Inbox; Key 'ctrl-end'
    Open-Menu 12 12; Click 'capture-move'; Wait 'picker-item' 1; Click 'picker-item' 1; Pause 100
    Open-Menu 13 13; Click 'capture-move'; Wait 'picker-item' 1; Click 'picker-item' 1; Pause 100
    Open-Menu 13 13; Click 'capture-delete'; Pause 3500
)
$run = Invoke-Focus $slow (Save-Replay 'slow' $steps) -Extra @('--slow-loads', '3000')
Check (Ran $run $steps) "the replay ran all its steps and quit ($($run.Steps.Count) step lines)"
$states = $run.Inbox
"  the Inbox, change by change:"; $states | ForEach-Object { "    $(Show-Inbox $_)" }
$waiting = @($states | Where-Object { $_.Status -ceq 'Deleted' })
Check ($waiting.Count -ge 1 -and $waiting[0].Count -eq 9 -and $waiting[0].Captures[-1].Text -ceq 'unloaded one') "while the target loads the capture stays in the Inbox, and the other capture's Delete acts at once ($(Show-Inbox $waiting[0]))"
$statuses = @($states | ForEach-Object { $_.Status } | Where-Object { $_ } | Select-Object -Unique)
Check (($statuses -join ' / ') -ceq "Deleted / Moved to $canvasTitle" -and $states[-1].Count -eq 8 -and $states[-1].Captures[-1].Text -ceq 'ink me') "once it has loaded the capture moves and the foot says so ($($statuses -join ' / '); $(Show-Inbox $states[-1]))"
$dump = Get-Dump $slow
$slowCanvas = @(Get-Section $dump $canvasHeader)
Check (@($slowCanvas | Where-Object { $_ -ceq 'p [] "unloaded one"' }).Count -eq 1 -and @($slowCanvas | Where-Object { $_ -like 'box *' }).Count -eq 7) "the capture that waited is on the canvas once, in one new box ($(@($slowCanvas | Where-Object { $_ -like 'box *' }).Count) boxes)"
Check (@($dump | Where-Object { $_ -like '*"unloaded two"*' }).Count -eq 0 -and (Get-Db $slow) -eq $clean) "the capture moved and then deleted during the load is nowhere: the delete acted, and the move that waited did nothing ($(Get-Db $slow))"

# The last Space picked for a capture wins. Neither Space is in memory: the
# capture is moved to the canvas and then, while both load, to the Pages
# Space, whose load ends later.
$last = New-Data 'last' 'base'
$null = Invoke-Focus $last (Save-Replay 'last-close' @(Key 'ctrl-2'; Key 'ctrl-2'; Wait 'inbox-row'))
$steps = @(
    Wait 'inbox-row'; Click 'inbox-row'; Wait 'inbox-title'; Pause 300; Key 'ctrl-end'
    Open-Menu 12 12; Click 'capture-move'; Wait 'picker-item' 1; Click 'picker-item' 1; Pause 100
    Open-Menu 12 12; Click 'capture-move'; Wait 'picker-item' 0; Click 'picker-item' 0; Pause 3700
)
$run = Invoke-Focus $last (Save-Replay 'last' $steps) -Extra @('--slow-loads', '3000')
$statuses = @($run.Inbox | ForEach-Object { $_.Status } | Where-Object { $_ } | Select-Object -Unique)
$dump = Get-Dump $last
$inPlan = @(Get-Section $dump 'space "Plan"' | Where-Object { $_ -ceq 'p [] "unloaded one"' })
$boxes = @(Get-Section $dump $canvasHeader | Where-Object { $_ -like 'box *' })
Check ((Ran $run $steps) -and ($statuses -join ' / ') -ceq 'Moved to Plan' -and $inPlan.Count -eq 1 -and $boxes.Count -eq 6 -and @($dump | Where-Object { $_ -like '*"unloaded one"*' }).Count -eq 1 -and (Get-Db $last) -eq $clean) "a capture moved to the canvas and then to the Pages Space while both load ends in the Pages Space only ($($statuses -join ' / '); $($inPlan.Count) in Plan, $($boxes.Count) boxes on the canvas; $(Get-Db $last))"

# A move that waits for its target's document outlives the Inbox's editor:
# another Space is opened during the load, and the capture still moves.
$away = New-Data 'away' 'base'
$steps = @(
    Open-Inbox; Key 'ctrl-end'
    Open-Menu 12 12; Click 'capture-move'; Wait 'picker-item' 1; Click 'picker-item' 1; Pause 100
    Key 'ctrl-2'; Wait 'space-row' 0; Click 'space-row' 0; Wait 'space-trash'; Pause 3500
)
$run = Invoke-Focus $away (Save-Replay 'away' $steps) -Extra @('--slow-loads', '3000')
$dump = Get-Dump $away
$there = @(Get-Section $dump $canvasHeader | Where-Object { $_ -ceq 'p [] "unloaded one"' })
Check ((Ran $run $steps) -and ($run.Opened | Select-Object -Last 1) -eq 'Plan' -and $there.Count -eq 1 -and @($dump | Where-Object { $_ -like '*"unloaded one"*' }).Count -eq 1 -and (Get-Db $away) -eq $clean) "a capture moved to a Space that is still loading when another Space is opened is in its target once and gone from the Inbox ($($there.Count) on the canvas, $(@($dump | Where-Object { $_ -like '*"unloaded one"*' }).Count) in the file; $(Get-Db $away))"

# The target goes to the Trash during the load. The capture stays, and the
# foot of the Inbox says why.
$trashed = New-Data 'trashed' 'base'
$steps = @(
    Open-Inbox; Key 'ctrl-end'
    Open-Menu 12 12; Click 'capture-move'; Wait 'picker-item' 1; Click 'picker-item' 1; Pause 100
    Key 'ctrl-2'; Wait 'space-row' 1; Click 'space-row' 1; Wait 'space-trash'; Click 'space-trash'
    Wait 'inbox-row'; Click 'inbox-row'; Wait 'inbox-title'; Pause 3500
)
$run = Invoke-Focus $trashed (Save-Replay 'trashed' $steps) -Extra @('--slow-loads', '3000')
$dump = Get-Dump $trashed
$kept = @(Get-Section $dump 'space "Inbox" inbox captures=10' | Where-Object { $_ -like 'p `[`] "unloaded one" captured *' })
$statuses = @($run.Inbox | ForEach-Object { $_.Status } | Where-Object { $_ } | Select-Object -Unique)
Check ((Ran $run $steps) -and $kept.Count -eq 1 -and @($dump | Where-Object { $_ -like '*"unloaded one"*' }).Count -eq 1 -and (Get-Db $trashed) -eq $clean) "a capture whose target went to the Trash while it loaded is still in the Inbox and nowhere else ($($kept.Count) in the Inbox; $(Get-Db $trashed))"
Check (($statuses -join ' / ') -ceq "The Space couldn$([char]0x2019)t be opened, so nothing moved: it is in the Trash") "and the foot of the Inbox says why it didn't move ($($statuses -join ' / '))"

# A tracked checklist line in the Inbox: its mark sits beside the capture's
# button, and moving the capture leaves its task behind as an ordinary one.
$tracked = New-Data 'tracked' 'base'
$steps = @(
    Open-Inbox
    Key 'ctrl-end'; Key 'enter'; Text '[] call the bank'; Pause 200
    Hover 'check-line' 14; Wait 'line-button' 14; Wait 'capture-button' 14; Click 'line-button' 14; Wait 'line-mark' 14; Pause 200
    Move-To 14 14 0
)
$run = Invoke-Focus $tracked (Save-Replay 'tracked' $steps)
Check (Ran $run $steps) "the replay ran all its steps and quit ($($run.Steps.Count) step lines)"
$both = @($run.Inbox | Where-Object { $_.Button -eq '14' -and $_.Count -eq 11 })
Check ($both.Count -ge 1 -and ($run.Marks | Select-Object -Last 1) -ceq '14:call the bank') "a checklist line typed in the Inbox is a capture with its button, and tracking it shows its mark too, each on a probe of its own ($(Show-Inbox $both[-1]); mark $($run.Marks | Select-Object -Last 1))"
$dump = Get-Dump $tracked
$plan = @(Get-Section $dump 'space "Plan"')
$tasks = @($dump | Where-Object { $_ -like 'task *' })
Check (($plan -join ' / ') -ceq 'p [] "First line of the plan" / check [] "call the bank"' -and $run.Inbox[-1].Count -eq 10 -and $run.Inbox[-1].Status -ceq 'Moved to Plan') "the tracked line moves to the Pages Space as a checklist line ($($plan -join ' / '))"
Check (($tasks -join ' / ') -ceq 'task open "call the bank" due - line left "Inbox" links ["Inbox"]' -and (Get-Db $tracked) -eq $clean) "its task stays behind as a task with its title, no longer joined to a line ($($tasks -join ' / '); $(Get-Db $tracked))"

# Ten untitled Spaces, the first made three days ago and opened last. The
# move picker shows eight, tells that one from the rest by its day, and says
# how many more there are.
$untitled = New-Data 'untitled'
$steps = @(
    Key 'ctrl-2'; Wait 'new-pages'; Advance '-4320m'; Click 'new-pages'; Wait 'space-trash'; Key 'ctrl-2'; Advance '4320m'
    1..9 | ForEach-Object { Wait 'new-pages'; Click 'new-pages'; Wait 'space-trash'; Key 'ctrl-2' }
    Wait 'space-row' 0; @{ scroll = 'space-row'; nth = 0; notches = 10 }; Wait 'space-row' 9; Click 'space-row' 9; Wait 'space-trash'; Key 'ctrl-1'; Wait 'home-capture'; Capture 'where does this go'
    Open-Inbox; Open-Menu 0 0; Click 'capture-move'; Wait 'picker-item' 7; Pause 300
)
$run = Invoke-Focus $untitled (Save-Replay 'untitled' $steps)
$listed = @($run.Inbox | Where-Object { $_.Picker })[-1]
$details = @($listed.Picks | ForEach-Object { $_.Detail })
$today = "Pages $([char]0xB7) Today"
Check ((Ran $run $steps) -and $listed.Picks.Count -eq 8 -and @($listed.Picks | Where-Object { $_.Title -cne 'Untitled' }).Count -eq 0 -and $details[0] -clike "Pages $([char]0xB7) ?*" -and $details[0] -cne $today -and @($details | Select-Object -Skip 1 | Where-Object { $_ -cne $today }).Count -eq 0) "the move picker lists eight of ten untitled Spaces, each with its layout and the day it was made, so the one made three days ago reads apart ($($details | Select-Object -First 2 | Join-String -Separator ' / '))"
Check ($listed.More -eq 2) "and its last line says two more match ($($listed.More) more)"
$failed = Invoke-Focus $untitled (Save-Replay 'untitled-few' @(Key 'ctrl-2'; Key 'ctrl-2'; Wait 'inbox-row'; Click 'inbox-row'; Wait 'inbox-title'; Pause 300; Open-Menu 0 0; Click 'capture-move'; Wait 'picker-item' 0; Text 'zz'; Pause 200; Wait 'picker-more')) -Failing
Check ($failed.Code -eq 3 -and $failed.Reason -match 'wait failed: picker-more 0 did not paint') "with no Space left over the picker has no such line (exit $($failed.Code): $($failed.Reason))"

# Make it a task on a capture whose only line is tracked makes no task, and
# the foot says the task was kept.
$kept = New-Data 'kept' 'base'
$steps = @(
    Open-Inbox
    Key 'ctrl-end'; Key 'enter'; Text '[] call the bank'; Pause 200
    Hover 'check-line' 14; Wait 'line-button' 14; Click 'line-button' 14; Wait 'line-mark' 14; Pause 200
    Open-Menu 14 14; Click 'capture-task'; Pause 300
    Wait 'capture-status-link'; Click 'capture-status-link'; Wait 'tasks-add'; Pause 300
)
$run = Invoke-Focus $kept (Save-Replay 'kept' $steps)
$statuses = @($run.Inbox | ForEach-Object { $_.Status } | Where-Object { $_ } | Select-Object -Unique)
$tasks = @(Get-Dump $kept | Where-Object { $_ -like 'task *' })
Check ((Ran $run $steps) -and ($statuses -join ' / ') -ceq 'Kept its task' -and $run.Inbox[-1].Count -eq 10) "Make it a task on a capture whose line is tracked takes it out of the Inbox and the foot says its task was kept ($($statuses -join ' / '))"
Check (($tasks -join ' / ') -ceq 'task open "call the bank" due - line left "Inbox" links ["Inbox"]' -and $run.Highlights.Count -ge 1 -and $run.Highlights[-1] -match '^\w+:0$') "no second task is made, and the foot's Show link goes to the one it kept ($($tasks -join ' / '); $($run.Highlights -join ' '))"

# Blocks stored before blocks had a time: each is a capture of its own, and
# the menu says Earlier.
$earlier = New-Data 'earlier' 'base'
$forgot = & "$examples\seed.exe" $earlier --forget-times
if ($LASTEXITCODE -ne 0) { throw 'forgetting the times failed' }
"seed: $forgot"
$steps = @(Open-Inbox; Open-Menu 3 3; Pause 200)
$run = Invoke-Focus $earlier (Save-Replay 'earlier' $steps)
$open = @($run.Inbox | Where-Object { $_.Menu -eq '3' })
Check ((Ran $run $steps) -and $run.Inbox[0].Count -eq 14 -and $open.Count -ge 1 -and $open[0].MenuTime -ceq 'Earlier' -and $run.Inbox[0].Captures[3].At -eq '-') "a block with no time is a capture of its own, and its menu says Earlier ($($run.Inbox[0].Count) captures; $($open[0].MenuTime))"

if ($Shots) {
    . "$PSScriptRoot\win.ps1"
    New-Item -ItemType Directory -Force $Shots | Out-Null
    function Save-Shot([string]$name, [string]$theme, [object[]]$shotSteps, [int]$settle = 2500) {
        $dir = New-Data "shot-$theme-$name" 'base'
        $replay = Save-Replay "shot-$theme-$name" $shotSteps -gap 100 -quitAfter 9000
        $p = Start-Focus $dir $replay @('--theme', $theme)
        try {
            $h = Wait-Window -ProcessId $p.Id
            Start-Sleep -Milliseconds ($settle + 100 * @($shotSteps).Count)
            if ($p.HasExited) { throw "focus exited $($p.ExitCode) before the $name shot: $($p.StandardError.ReadToEnd())" }
            Save-WindowShot $h (Join-Path $Shots "$name-$theme.png")
        } finally {
            if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
        }
    }
    $long = 'A longer thought that runs well past the end of one row, so the capture wraps and its button has to sit on the last row of the last line, out in the margin, where it never covers a word of the text'
    foreach ($theme in 'light', 'dark') {
        Save-Shot 'spaces-list' $theme @(Key 'ctrl-2'; Key 'ctrl-2'; Wait 'inbox-row')
        Save-Shot 'inbox-button' $theme @(Open-Inbox; Hover 'capture-line' 6; Wait 'capture-button' 8; Hover 'capture-button' 8)
        Save-Shot 'inbox-menu' $theme @(Open-Inbox; Open-Menu 3 4)
        Save-Shot 'inbox-picker' $theme @(Open-Inbox; Open-Menu 3 4; Click 'capture-move'; Wait 'picker-item' 1)
        Save-Shot 'inbox-moved' $theme @(Open-Inbox; Move-To 2 4 0)
        Save-Shot 'inbox-tracked' $theme @(Open-Inbox; Key 'ctrl-end'; Key 'enter'; Text '[] call the bank'; Key 'enter'; Text $long; Hover 'check-line' 14; Wait 'line-button' 14; Click 'line-button' 14; Wait 'line-mark' 14; Hover 'capture-line' 15; Wait 'capture-button' 15)
        Save-Shot 'inbox-menu-low' $theme (@(Open-Inbox; Key 'ctrl-end') + @(1..9 | ForEach-Object { (Key 'enter'), (Text "Line $_ pushes the last capture down the page") }) + @(Open-Menu 22 22))
        Save-Shot 'canvas-after' $theme @(Open-Inbox; Move-To 5 5 1; Move-To 6 7 0; Wait 'capture-status-link'; Click 'capture-status-link'; Wait 'space-trash'; Pause 300; @{ move = (At-Char 14 0) }; @{ wheel = 4; ctrl = $true }) 3500
    }
    "screenshots: $Shots"
}

if ($script:failures -gt 0) { "check-inbox failed: $script:failures of $($script:passes + $script:failures) checks"; exit 1 }
"check-inbox passed: $script:passes checks"
