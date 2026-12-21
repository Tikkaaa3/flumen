# Proves seeing and moving around a canvas, placing and editing text on it,
# and drawing on it, in the running app.
#   pwsh -File scripts/check-canvas.ps1 [-Shots <folder>]
# It sends no input through Windows and never takes the foreground, so it
# can run while someone else uses this PC. Every launch passes --no-activate
# and drives the editor with --replay, which feeds wheel, touchpad, pinch,
# key, and pointer events to the editor's own handlers. Pointer and wheel
# steps name points in window pixels from the editor view's top-left
# corner.
#
# Launches pass --report-canvas. When the app quits it prints each settled
# snapshot of the view (corner, zoom, size, pointer, caret, pick, and what
# the IME sees), of every box (origin, width, height, and each block's
# kind, rows, and widest row), and of every stroke (anchor, origin, and
# bounds). The checks read those, the dump, check_db,
# and the process's own exit. One check closes the window with WM_CLOSE, as
# its close button does, which is a message to that window and no input.
# With -Shots it also saves PrintWindow captures of the seeded canvas at
# 100%, 25%, and 400%, of a canvas of 5,000 strokes at 25% and 10.5%, of
# a box being typed, of a picked group, of a
# resize mid-drag, of ink on box text and on empty canvas, of a circled
# word after typing above it, of a pick of a box and strokes, and of a
# deleted box's ink left behind.
param(
    [string]$Exe = 'target\release\flumen.exe',
    [string]$Data = (Join-Path ([IO.Path]::GetTempPath()) 'flumen-check-canvas'),
    [string]$Shots,
    # The toolbar style to run in, dock or ribbon (--toolbar); the setting by default.
    [ValidateSet('', 'dock', 'ribbon')][string]$Toolbar = ''
)
$styleArgs = if ($Toolbar) { @('--toolbar', $Toolbar) } else { @() }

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
function Read-Number([string]$s) { [double]::Parse($s, $invariant) }
function Near([double]$a, [double]$b, [double]$by = 0.011) { [Math]::Abs($a - $b) -le $by + 1e-7 * [Math]::Abs($b) }

# Line height, space before, and code padding per kind, as layout.rs sets
# them, so heights are checked against the styles and not against the code
# that places boxes.
$styles = @{
    p = @(26, 8, 0); h1 = @(28, 22, 0); h2 = @(24, 18, 0); h3 = @(24, 14, 0)
    bullet = @(26, 4, 0); number = @(26, 4, 0); check = @(26, 4, 0); done = @(26, 4, 0); code = @(22, 8, 22); card = @(30, 12, 10)
    title = @(24, 8, 0); body = @(21, 4, 0)
}

function Get-Dump([string]$dir) {
    $dump = & "$examples\dump.exe" $dir 2>$null
    if ($LASTEXITCODE -ne 0) { throw "dump failed on $dir" }
    @($dump)
}

# Each box line of a dump with the number of blocks under it, and the saved
# view, if any.
function Read-DumpCanvas($dump) {
    $boxes = [Collections.Generic.List[object]]::new()
    $view = $null
    foreach ($line in $dump) {
        if ($line -match '^view (\S+),(\S+) (\S+)$') {
            $view = [pscustomobject]@{ X = Read-Number $Matches[1]; Y = Read-Number $Matches[2]; Zoom = Read-Number $Matches[3] }
        } elseif ($line -match '^box (\d+) (\S+),(\S+) (\S+)$') {
            $boxes.Add([pscustomobject]@{ Seq = [int]$Matches[1]; X = Read-Number $Matches[2]; Y = Read-Number $Matches[3]; Width = Read-Number $Matches[4]; Blocks = 0 })
        } elseif ($line -notmatch '^(space|stroke) ' -and $boxes.Count) {
            $boxes[$boxes.Count - 1].Blocks++
        }
    }
    [pscustomobject]@{ Boxes = $boxes.ToArray(); View = $view; Strokes = @($dump | Where-Object { $_ -like 'stroke *' }).Count }
}

# Each snapshot with the boxes it shows, which are the last ones printed,
# and each printed set of boxes.
function Read-Report([string[]]$lines) {
    $snapshots = [Collections.Generic.List[object]]::new()
    $sets = [Collections.Generic.List[object]]::new()
    $n = '(-?[\d.]+)'
    foreach ($line in $lines) {
        if ($line -match "^canvas snapshot=\d+ view=$n,$n zoom=$n size=([\d.]+),([\d.]+) pointer=(\w+) boxes=(\d+) caret=(\S+) picked=(\S+) picked-strokes=(\S+) ime=(\d+):(\S+) marked=(\S+)$") {
            $snapshots.Add([pscustomobject]@{
                    X = Read-Number $Matches[1]; Y = Read-Number $Matches[2]; Zoom = Read-Number $Matches[3]
                    W = Read-Number $Matches[4]; H = Read-Number $Matches[5]; Pointer = $Matches[6]; Count = [int]$Matches[7]
                    Caret = $Matches[8]; Picked = $Matches[9]; PickedStrokes = $Matches[10]
                    ImeLen = [int]$Matches[11]; ImeSelected = $Matches[12]; Marked = $Matches[13]
                    Line = $line; Boxes = $null; Strokes = $null
                })
        } elseif ($line -match "^canvas-box seq=(\d+) id=\S+ origin=$n,$n width=$n height=$n blocks=(\d+)\.\.(\d+) rows=(.*)$") {
            $s = $snapshots[$snapshots.Count - 1]
            if ($null -eq $s.Boxes) { $s.Boxes = [Collections.Generic.List[object]]::new(); $sets.Add($s.Boxes) }
            # A code row's kind holds its language, as in code:rust, so the
            # count and the width are read from the right.
            $rows = @($Matches[8] -split ',' | ForEach-Object { $f = $_ -split ':'; $last = $f.Count - 1; [pscustomobject]@{ Kind = $f[0..($last - 2)] -join ':'; Rows = [int]$f[$last - 1]; Widest = Read-Number $f[$last] } })
            $s.Boxes.Add([pscustomobject]@{
                    Seq = [int]$Matches[1]; X = Read-Number $Matches[2]; Y = Read-Number $Matches[3]
                    Width = Read-Number $Matches[4]; Height = Read-Number $Matches[5]
                    From = [int]$Matches[6]; To = [int]$Matches[7]; Rows = $rows
                })
        } elseif ($line -match "^canvas-stroke seq=(\d+) anchor=(?:text block=(\d+) at=(\d+)|canvas) origin=$n,$n bounds=$n,$n,$n,$n$") {
            $s = $snapshots[$snapshots.Count - 1]
            if ($null -eq $s.Strokes) { $s.Strokes = [Collections.Generic.List[object]]::new() }
            $s.Strokes.Add([pscustomobject]@{
                    Seq = [int]$Matches[1]; Block = $(if ($Matches[2]) { [int]$Matches[2] } else { -1 }); At = $(if ($Matches[3]) { [int]$Matches[3] } else { -1 })
                    X = Read-Number $Matches[4]; Y = Read-Number $Matches[5]
                    Left = Read-Number $Matches[6]; Top = Read-Number $Matches[7]; Right = Read-Number $Matches[8]; Bottom = Read-Number $Matches[9]
                })
        }
    }
    $shown = @()
    $inked = @()
    foreach ($s in $snapshots) {
        if ($null -eq $s.Boxes) { $s.Boxes = $shown } else { $s.Boxes = $s.Boxes.ToArray(); $shown = $s.Boxes }
        if ($null -eq $s.Strokes) { $s.Strokes = $inked } else { $s.Strokes = $s.Strokes.ToArray(); $inked = $s.Strokes }
    }
    [pscustomobject]@{
        Snapshots = $snapshots.ToArray()
        Sets = @(foreach ($set in $sets) { , $set.ToArray() })
        Steps = @($lines | Where-Object { $_ -like 'replay step=*' })
    }
}

function Save-Replay([string]$name, [object[]]$steps, [int]$gap = 150, [int]$quitAfter = 300) {
    $t = 0
    $timed = foreach ($s in $steps) { $s.at = $t; $t += $gap; $s }
    if ($quitAfter -ge 0) { $timed = @($timed) + @{ at = $t - $gap + $quitAfter; quit = $true } }
    $path = Join-Path $Data "$name.json"
    [IO.File]::WriteAllText($path, (ConvertTo-Json -InputObject @($timed) -Depth 6 -Compress), $utf8)
    $path
}

function Start-Flumen([string]$dir, [string]$replay, [switch]$Report, [string[]]$Extra = @()) {
    $psi = [Diagnostics.ProcessStartInfo]::new($exePath)
    foreach ($a in $styleArgs) { $psi.ArgumentList.Add($a) }
    $list = @('--no-companion', '--data-dir', $dir, '--no-activate', '--replay', $replay) + $Extra
    if ($Report) { $list += '--report-canvas' }
    foreach ($a in $list) { $psi.ArgumentList.Add($a) }
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.UseShellExecute = $false
    [Diagnostics.Process]::Start($psi)
}

# Launches with a replay that ends in quit and returns the parsed report.
function Invoke-Flumen([string]$dir, [string]$replay) {
    $p = Start-Flumen $dir $replay -Report
    $stdout = $p.StandardOutput.ReadToEndAsync()
    $stderr = $p.StandardError.ReadToEndAsync()
    try {
        if (-not $p.WaitForExit(90000)) { throw "flumen did not quit after $replay" }
    } finally {
        if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
    }
    if ($stderr.Result.Trim()) { throw "flumen complained: $($stderr.Result)" }
    Read-Report @($stdout.Result -split "`r?`n" | Where-Object { $_ })
}

# Runs a replay until its first step has run, waits, then ends the app:
# killed, or closed through WM_CLOSE.
function Invoke-Interrupted([string]$dir, [string]$replay, [int]$afterMs, [switch]$Close) {
    $p = Start-Flumen $dir $replay
    try {
        while ($true) {
            $read = $p.StandardOutput.ReadLineAsync()
            if (-not $read.Wait(60000) -or $null -eq $read.Result) { throw 'the replay stopped before its first step' }
            if ($read.Result -match '^replay step=0 ') { break }
        }
        Start-Sleep -Milliseconds $afterMs
        if ($Close) {
            if (-not $p.CloseMainWindow()) { throw 'flumen has no main window to close' }
            if (-not $p.WaitForExit(10000)) { throw 'flumen did not exit after WM_CLOSE' }
        } else {
            Stop-Process -Id $p.Id -Force
            $p.WaitForExit(5000) | Out-Null
        }
    } finally {
        if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
    }
}

function New-Data([string]$name, [string]$from = 'seed') {
    $dir = Join-Path $Data $name
    Copy-Item -Recurse (Join-Path $Data $from) $dir
    $dir
}

# The view as the app moves it, in double precision: what a step should do.
function Step-Zoom([double]$zoom, [int]$steps) {
    $k = [Math]::Round([Math]::Log($zoom, 2) * 8) + $steps
    [Math]::Pow(2, [Math]::Max(-26, [Math]::Min(16, $k)) / 8)
}
function Zoom-Around($v, [double]$zoom, [double]$x, [double]$y) {
    $px = $v.X + $x / $v.Zoom; $py = $v.Y + $y / $v.Zoom
    [pscustomobject]@{ X = $px - $x / $zoom; Y = $py - $y / $zoom; Zoom = $zoom; Pointer = $v.Pointer }
}
function Pan($v, [double]$dx, [double]$dy) {
    [pscustomobject]@{ X = $v.X - $dx / $v.Zoom; Y = $v.Y - $dy / $v.Zoom; Zoom = $v.Zoom; Pointer = $v.Pointer }
}
function With-Pointer($v, [string]$pointer) { [pscustomobject]@{ X = $v.X; Y = $v.Y; Zoom = $v.Zoom; Pointer = $pointer } }
function Same-View($a, $b) { (Near $a.X $b.X) -and (Near $a.Y $b.Y) -and (Near $a.Zoom $b.Zoom 0.00011) -and $a.Pointer -eq $b.Pointer }
function Show($v) { "$([Math]::Round($v.X, 2)),$([Math]::Round($v.Y, 2)) at $([Math]::Round($v.Zoom, 4)) $($v.Pointer)" }

Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $Data | Out-Null
$seeded = & "$examples\seed.exe" (Join-Path $Data 'seed') --canvas 200 --strokes 500
if ($LASTEXITCODE -ne 0) { throw 'seeding failed' }
"seed: $seeded"
$dumped = Read-DumpCanvas (Get-Dump (Join-Path $Data 'seed'))
# The seed gives each note space the view a new one opens at, so a note
# space with content isn't fitted, which `--never-viewed` checks below.
$seedView = $dumped.View
Check ($dumped.Boxes.Count -eq 200 -and $dumped.Strokes -eq 500 -and $seedView -and $seedView.X -eq -40 -and $seedView.Y -eq -40 -and $seedView.Zoom -eq 1) 'the seed is 200 boxes and 500 strokes, viewed where a new note space opens'

$moves = @(
    @{ wheel = 3 }
    @{ wheel = 2; shift = $true }
    @{ touchpad = @{ dx = -50; dy = -30 } }
    @{ down = @{ x = 400; y = 300 }; button = 'middle' }
    @{ move = @{ x = 350; y = 280 } }
    @{ up = @{ x = 300; y = 250 }; button = 'middle' }
    @{ hold = 'space' }
    @{ down = @{ x = 100; y = 100 } }
    @{ move = @{ x = 120; y = 140 } }
    @{ up = @{ x = 140; y = 160 } }
    @{ release = 'space' }
    @{ wheel = -1; ctrl = $true; over = @{ x = 200; y = 150 } }
    @{ wheel = 8; ctrl = $true; over = @{ x = 200; y = 150 } }
    @{ pinch = 0.1; over = @{ x = 300; y = 200 } }
    @{ pinch = 0.1; over = @{ x = 300; y = 200 } }
    @{ pinch = 'end'; over = @{ x = 300; y = 200 } }
)
$run = Invoke-Flumen (New-Data 'moves') (Save-Replay 'moves' $moves -quitAfter 200)
$snaps = $run.Snapshots
"snapshots:"; $snaps | ForEach-Object { "  $($_.Line)" }
Check ($run.Steps.Count -eq $moves.Count + 1) "the replay ran all $($moves.Count) steps and quit"
$first = $snaps[0]
Check ((Near $first.X -40) -and (Near $first.Y -40) -and $first.Zoom -eq 1 -and $first.Pointer -eq 'idle' -and $first.Count -eq 200) "a canvas viewed at 100% with its origin 40 px in from the corner opens there, no pan running ($($first.Line))"

$boxes = $run.Sets[0]
Check ($run.Sets.Count -eq 1) "the boxes printed once: panning and zooming never reshaped one ($($run.Sets.Count) sets)"
$bySeq = @{}; foreach ($b in $dumped.Boxes) { $bySeq[$b.Seq] = $b }
$placed = @($boxes | Where-Object { $d = $bySeq[$_.Seq]; $d -and $_.X -eq $d.X -and $_.Y -eq $d.Y -and $_.Width -eq $d.Width -and ($_.To - $_.From) -eq $d.Blocks })
Check ($boxes.Count -eq 200 -and $placed.Count -eq 200) "every box sits at its stored origin and width with its stored blocks ($($placed.Count) of $($boxes.Count))"
$runs = for ($i = 0; $i -lt $boxes.Count; $i++) { $boxes[$i].From -eq $(if ($i) { $boxes[$i - 1].To } else { 0 }) }
Check (-not ($runs -contains $false) -and $boxes[-1].To -eq 500) 'the boxes hold blocks 0 to 500 in contiguous runs'
$wrongHeight = @(foreach ($b in $boxes) {
        $h = 0; $i = 0
        foreach ($r in $b.Rows) {
            $s = $styles[($r.Kind -split ':')[0]]
            # In a card box a first paragraph is its title and the rest its body.
            if ($r.Kind -eq 'p') { $s = $(if ($i) { $styles['body'] } else { $styles['title'] }) }
            $h += $r.Rows * $s[0] + 2 * $s[2] + $(if ($i) { $s[1] } else { 0 }); $i++
        }
        if (-not (Near $b.Height $h)) { "seq $($b.Seq): $($b.Height), not $h" }
    })
Check ($wrongHeight.Count -eq 0) "each box is as tall as its rows, the space between its blocks, and its code padding ($($wrongHeight -join '; '))"
$blocks = @($boxes | ForEach-Object { $b = $_; $b.Rows | ForEach-Object { [pscustomobject]@{ Box = $b; Row = $_ } } })
$past = @($blocks | Where-Object { $_.Row.Widest -gt $_.Box.Width - $(if ($_.Row.Kind -like 'code:*') { 16 } elseif ($_.Row.Kind -eq 'card') { 16 } else { 0 }) + 0.005 })
Check ($past.Count -eq 0) "no row reaches past its box's width, or a code or card row past its right padding ($($past.Count) do)"
$wrapped = @($blocks | Where-Object { $_.Row.Rows -gt 1 })
$short = @($wrapped | Where-Object { $_.Row.Widest -lt 0.6 * $_.Box.Width })
Check ($wrapped.Count -ge 400 -and $short.Count -eq 0) "blocks wrap at their box's width: $($wrapped.Count) of $($blocks.Count) take more than one row, and each fills at least 60% of the width before wrapping"
$widths = @($boxes | ForEach-Object { $_.Width } | Sort-Object -Unique) -join ','
Check ($widths -eq '240,320,400,560') "boxes wrap at four widths ($widths)"
$seededInk = $run.Snapshots[0].Strokes
$onText = @($seededInk | Where-Object { $_.Block -ge 0 })
$astray = @($onText | Where-Object { $s = $_; $b = @($boxes | Where-Object { $_.From -le $s.Block -and $s.Block -lt $_.To })[0]; -not ($b -and $s.X -ge $b.X -and $s.X -le $b.X + $b.Width -and $s.Y -ge $b.Y -and $s.Y -lt $b.Y + $b.Height) })
Check (@($seededInk).Count -eq 500 -and $onText.Count -gt 0 -and $onText.Count -lt 500 -and $astray.Count -eq 0 -and @($seededInk | Where-Object { $_.Right -lt $_.Left -or $_.Bottom -lt $_.Top }).Count -eq 0) "the report prints all 500 seeded strokes with their anchors and bounds, and each of the $($onText.Count) on box text resolves inside the box that holds its block ($($astray.Count) don't)"

# Each step's effect, from the view before it.
$v = [pscustomobject]@{ X = -40; Y = -40; Zoom = 1; Pointer = 'idle' }
$expected = [Collections.Generic.List[object]]::new()
$expected.Add($v)
$expected.Add(($v = Pan $v 0 -234))
$expected.Add(($v = Pan $v -156 0))
$expected.Add(($v = Pan $v -50 -30))
$expected.Add(($v = With-Pointer $v 'panning'))
$expected.Add(($v = Pan $v -50 -20))
$expected.Add(($v = With-Pointer (Pan $v -50 -30) 'idle'))
$expected.Add(($v = With-Pointer $v 'panning'))
$expected.Add(($v = Pan $v 20 40))
$expected.Add(($v = Pan $v 20 20))
$expected.Add(($v = With-Pointer $v 'idle'))
$expected.Add(($v = Zoom-Around $v (Step-Zoom $v.Zoom 1) 200 150))
$expected.Add(($v = Zoom-Around $v (Step-Zoom $v.Zoom -8) 200 150))
$expected.Add(($v = Zoom-Around $v ($v.Zoom * 1.1) 300 200))
$expected.Add(($v = Zoom-Around $v ($v.Zoom * 1.1) 300 200))
$expected.Add(($v = Zoom-Around $v (Step-Zoom $v.Zoom 0) 300 200))
$steps = @('opening', 'wheel 3 notches down', 'Shift+wheel 2 notches', 'touchpad -50,-30', 'middle press', 'middle drag', 'middle release',
    'Space held', 'Space+drag', 'Space+drag release', 'Space released', 'Ctrl+wheel 1 notch up', 'Ctrl+wheel 8 notches down', 'pinch +10%', 'pinch +10%', 'pinch end')
$ok = $snaps.Count -eq $expected.Count
for ($i = 0; $i -lt $expected.Count; $i++) {
    $got = if ($i -lt $snaps.Count) { $snaps[$i] } else { $null }
    $same = $got -and (Same-View $got $expected[$i])
    $ok = $ok -and $same
    "  $($steps[$i]): expected $(Show $expected[$i]), got $(if ($got) { Show $got } else { 'nothing' })"
}
Check $ok "each step moved the view exactly as expected ($($snaps.Count) snapshots for $($expected.Count) states)"
function Under($s, [double]$x, [double]$y) { @(($s.X + $x / $s.Zoom), ($s.Y + $y / $s.Zoom)) }
foreach ($pair in @(@(10, 11, 200, 150, 'Ctrl+wheel in'), @(11, 12, 200, 150, 'Ctrl+wheel out'), @(12, 14, 300, 200, 'the pinch'), @(14, 15, 300, 200, 'the snap at its end'))) {
    $a = Under $snaps[$pair[0]] $pair[2] $pair[3]; $b = Under $snaps[$pair[1]] $pair[2] $pair[3]
    Check ((Near $a[0] $b[0] 0.02) -and (Near $a[1] $b[1] 0.02)) "$($pair[4]) keeps the canvas point under the pointer at $($pair[2]),$($pair[3]) in place ($([Math]::Round($a[0], 2)),$([Math]::Round($a[1], 2)) -> $([Math]::Round($b[0], 2)),$([Math]::Round($b[1], 2)))"
}
$mid = $snaps[14]
$k = [Math]::Log($mid.Zoom, 2) * 8
Check ([Math]::Abs($k - [Math]::Round($k)) -gt 0.1 -and [Math]::Abs([Math]::Log($snaps[15].Zoom, 2) * 8 - [Math]::Round([Math]::Log($snaps[15].Zoom, 2) * 8)) -lt 0.001) "a pinch zooms between steps ($($mid.Zoom), step $([Math]::Round($k, 2))) and its end lands on one ($($snaps[15].Zoom))"

$last = $snaps[-1]
$saved = (Read-DumpCanvas (Get-Dump (Join-Path $Data 'moves'))).View
Check ($saved -and (Near $saved.X $last.X) -and (Near $saved.Y $last.Y) -and (Near $saved.Zoom $last.Zoom 0.0001)) "quitting 200 ms after the last move saved the view ($($saved.X),$($saved.Y) at $($saved.Zoom))"
$again = Invoke-Flumen (Join-Path $Data 'moves') (Save-Replay 'reopen' @() -quitAfter 300)
$reopened = $again.Snapshots[0]
Check ((Near $reopened.X $last.X) -and (Near $reopened.Y $last.Y) -and (Near $reopened.Zoom $last.Zoom 0.0001) -and $reopened.Pointer -eq 'idle') "a reopen shows the same place at the same zoom ($($reopened.Line))"
Check ($again.Sets.Count -eq 1 -and (($again.Sets[0] | ForEach-Object { "$($_.Seq) $($_.X) $($_.Y) $($_.Width) $($_.Height)" }) -join ';') -eq (($boxes | ForEach-Object { "$($_.Seq) $($_.X) $($_.Y) $($_.Width) $($_.Height)" }) -join ';')) 'and every box at the same place and size'

$edge = @(
    @{ wheel = -40; ctrl = $true; over = @{ x = 0; y = 0 } }
    @{ wheel = 60; ctrl = $true; over = @{ x = 0; y = 0 } }
    @{ touchpad = @{ dx = -300000; dy = 300000 } }
    @{ touchpad = @{ dx = -300000; dy = 300000 } }
)
$edgeRun = Invoke-Flumen (New-Data 'edge') (Save-Replay 'edge' $edge)
$e = $edgeRun.Snapshots
"edge snapshots:"; $e | ForEach-Object { "  $($_.Line)" }
Check ($e[1].Zoom -eq 4) "forty Ctrl+wheel notches in stop at 400% ($($e[1].Zoom))"
Check (Near $e[2].Zoom ([Math]::Pow(2, -26 / 8)) 0.0001) "sixty out stop at the first step above 10%, 2^(-26/8) ($($e[2].Zoom))"
$right = 1000000 - $e[3].W / [Math]::Pow(2, -26 / 8)
Check ($e.Count -eq 4 -and (Near $e[3].X $right 0.1) -and $e[3].Y -eq -1000000) "panning stops at the 1,000,000-unit edge: the view's right edge at x 1e6 and its top at y -1e6 ($($e[-1].X),$($e[-1].Y)), and a second push moves nothing"

[IO.File]::WriteAllText((Join-Path $Data 'pan.json'), '[{"at": 0, "wheel": 2}, {"at": 9000, "wheel": 1}]', $utf8)
$pan = Join-Path $Data 'pan.json'
$still = New-Data 'still'; Invoke-Interrupted $still $pan 1200
$view = (Read-DumpCanvas (Get-Dump $still)).View
Check ($view -and $view.X -eq -40 -and $view.Y -eq 116 -and $view.Zoom -eq 1) "a view still for 500 ms is saved: killed 1200 ms after a pan, the file holds it ($($view.X),$($view.Y) at $($view.Zoom))"
$early = New-Data 'early'; Invoke-Interrupted $early $pan 150
$kept = (Read-DumpCanvas (Get-Dump $early)).View
Check ($kept -and $kept.X -eq -40 -and $kept.Y -eq -40) "a view moving less than 500 ms ago waits: killed 150 ms after a pan, the file holds the one before it ($($kept.X),$($kept.Y))"

# A note space never viewed opens fitted to what it holds, below 100% for
# the seed's 200 boxes, with every box in the view; an empty one keeps its
# inset at 100%.
$fresh = Join-Path $Data 'fresh'
& "$examples\seed.exe" $fresh --canvas 200 --never-viewed | Out-Null
$fit = Invoke-Flumen $fresh (Save-Replay 'fresh' @() -quitAfter 300)
$f = $fit.Snapshots[0]
$outside = @($fit.Sets[0] | Where-Object { $_.X -lt $f.X -or $_.Y -lt $f.Y -or ($_.X + $_.Width) -gt ($f.X + $f.W / $f.Zoom) -or ($_.Y + $_.Height) -gt ($f.Y + $f.H / $f.Zoom) })
Check ($f.Zoom -lt 1 -and $f.Count -eq 200 -and $outside.Count -eq 0) "a note space never viewed opens fitted to what it holds ($($f.Line); $($outside.Count) boxes outside)"
$blankFresh = Join-Path $Data 'blank-fresh'
& "$examples\seed.exe" $blankFresh --canvas 0 --never-viewed | Out-Null
$b0 = (Invoke-Flumen $blankFresh (Save-Replay 'blank-fresh' @() -quitAfter 300)).Snapshots[0]
Check ((Near $b0.X -40) -and (Near $b0.Y -40) -and $b0.Zoom -eq 1) "an empty note space never viewed keeps its inset at 100% ($($b0.Line))"
$closed = New-Data 'closed'; Invoke-Interrupted $closed $pan 150 -Close
$view = (Read-DumpCanvas (Get-Dump $closed)).View
Check ($view -and $view.X -eq -40 -and $view.Y -eq 116) "closing the window 150 ms after a pan saves the view at once ($($view.X),$($view.Y))"

& "$examples\seed.exe" (Join-Path $Data 'empty') 3 | Out-Null
# Letters a tool takes with no caret (a, r, d, o, l, n, k: M30 and M31e)
# pick that tool, so these are letters no tool takes.
$empty = Invoke-Flumen (Join-Path $Data 'empty') (Save-Replay 'empty' @(@{ text = 'wuz' }, @{ key = 'enter' }, @{ hold = 'space' }, @{ release = 'space' }))
$emptyDump = Get-Dump (Join-Path $Data 'empty')
Check ($empty.Snapshots[0].Count -eq 0 -and (Near $empty.Snapshots[0].X -40) -and $empty.Snapshots[0].Zoom -eq 1) "an empty canvas opens at 100% with no boxes ($($empty.Snapshots[0].Line))"
$canvasLines = @($emptyDump | Select-Object -Skip ([Array]::FindIndex([string[]]$emptyDump, [Predicate[string]] { param($l) $l -like 'space * canvas' }) + 1))
Check ($canvasLines.Count -le 1 -and @($canvasLines | Where-Object { $_ -notlike 'view *' }).Count -eq 0) "with no caret, typing and Enter change nothing on it ($($canvasLines -join '; '))"
Check ((@($empty.Snapshots | ForEach-Object { $_.Pointer }) -join ',') -eq 'idle,pending,panning,idle') "Enter with no caret readies a box, Space then readies a pan, and letting go ends it ($(@($empty.Snapshots | ForEach-Object { $_.Pointer }) -join ','))"

& "$examples\seed.exe" (Join-Path $Data 'dense') --canvas-dense 2000 | Out-Null
$dense = Invoke-Flumen (Join-Path $Data 'dense') (Save-Replay 'dense' @() -quitAfter 300)
Check ($dense.Snapshots.Count -eq 1 -and $dense.Snapshots[0].Count -eq 0 -and (Read-DumpCanvas (Get-Dump (Join-Path $Data 'dense'))).Strokes -eq 2000) 'a canvas of 2,000 canvas strokes and no boxes opens'

# Drawing far out. --report-ink prints a canvas-paint line for each run of
# frames that drew one zoom the same way: whether the ink was full paths
# or coarse ones and at what tolerance, whether text was glyphs or bars,
# what the last frame painted, and whether that was everything in view.
# --report-latency's canvas-fill counts the views that settled and those
# that filled in. The seed's strokes are 12-point rings about 26 units
# across, so their 66-vertex full paths pass the 60,000-vertex budget at
# about 900 in view, which 5,000 strokes reach out at 25%. Since M19a the
# canvas has more of the window, so this launch opens at 788 x 553: the
# 696 x 477 view the check was written for, about 2,000 strokes in view at
# 25%. In the default window's 948 x 604 view 3,450 are, the step of dot
# size that brings the paths under the budget takes every ring, and every
# stroke paints as a dot, as the painter means to, which leaves this check
# no paths to tell from the dots.
& "$examples\seed.exe" (Join-Path $Data 'far') --canvas 200 --strokes 5000 | Out-Null
$farSteps = [Collections.Generic.List[object]]::new()
$farAt = 0
foreach ($leg in @(@(16, 1), @(4, 1), @(6, 1), @(-26, 1))) {
    for ($k = 0; $k -lt [Math]::Abs($leg[0]); $k++) {
        $farSteps.Add(@{ at = $farAt; wheel = [Math]::Sign($leg[0]); ctrl = $true; over = @{ x = 40; y = 40 } })
        $farAt += 60
    }
    $farAt += 2500
}
$farSteps.Add(@{ at = $farAt; quit = $true })
$farReplay = Join-Path $Data 'far.json'
[IO.File]::WriteAllText($farReplay, (ConvertTo-Json -InputObject $farSteps.ToArray() -Depth 4 -Compress), $utf8)
$p = Start-Flumen (Join-Path $Data 'far') $farReplay -Extra @('--report-ink', '--report-latency', '--window-size', '788x553')
$farOut = $p.StandardOutput.ReadToEndAsync(); $farErr = $p.StandardError.ReadToEndAsync()
if (-not $p.WaitForExit(120000)) { Stop-Process -Id $p.Id -Force; throw 'flumen did not quit after the far zoom' }
if ($farErr.Result.Trim()) { throw "flumen complained: $($farErr.Result)" }
$farLines = @($farOut.Result -split "`r?`n" | Where-Object { $_ })
$paints = @(foreach ($line in $farLines) {
        if ($line -match '^canvas-paint zoom=([\d.]+) frames=(\d+) deferred=(\d+) ink=(\S+) text=(\w+) in-view=(\d+) painted=(\d+) dots=(\d+) full-vertices=(\d+) vertices=(\d+) filled=(\w+)(?: view=.*)?$') {
            [pscustomobject]@{
                Zoom = Read-Number $Matches[1]; Ink = $Matches[4]; Text = $Matches[5]; InView = [int]$Matches[6]; Painted = [int]$Matches[7]
                Dots = [int]$Matches[8]; Full = [int]$Matches[9]; Vertices = [int]$Matches[10]; Filled = $Matches[11] -eq 'yes'; Line = $line -replace '^canvas-paint ', ''
            }
        }
    })
"far zoom:"; $paints | ForEach-Object { "  $($_.Line)" }
function Paint-At([double]$zoom) { @($paints | Where-Object { [Math]::Abs($_.Zoom - $zoom) -lt 0.0005 }) }
$at100 = Paint-At 1
Check ($at100.Count -ge 2 -and @($at100 | Where-Object { $_.Ink -ne 'full' -or $_.Text -ne 'glyphs' -or -not $_.Filled -or $_.Full -gt 60000 }).Count -eq 0) "at 100%, opening and coming back, the strokes in view are under the vertex budget and paint as full paths over glyphs, and fill in ($(($at100 | ForEach-Object { $_.Line }) -join ' | '))"
# The zoom passes 25% and 17.7% again on its way back in, without pausing,
# so each view is checked by every run of frames at its zoom and by the
# one that filled in while the zoom paused there.
function Show-Paints($runs) { ($runs | ForEach-Object { $_.Line }) -join ' | ' }
$at25 = Paint-At 0.25
$filled25 = @($at25 | Where-Object { $_.Filled -and $_.Painted -eq $_.InView })
Check ($at25.Count -ge 1 -and @($at25 | Where-Object { $_.Full -le 60000 -or $_.Ink -ne 'coarse:1.60' -or $_.Text -ne 'bars' -or $_.Dots -lt 1 -or $_.Dots -ge $_.InView -or $_.Vertices + 6 * $_.Dots -gt 60000 }).Count -eq 0 -and $filled25.Count -ge 1) "at 25% the full paths in view are over the budget, so the ink paints as coarse paths simplified at 0.4 units over the zoom, 1.6, and the smallest strokes as dots, within 60,000 vertices with 6 a dot, over bars, and the paused view fills in ($(Show-Paints $at25))"
$at18 = Paint-At ([Math]::Pow(2, -20 / 8))
$filled18 = @($at18 | Where-Object { $_.Filled -and $_.Painted -eq $_.InView })
Check ($at18.Count -ge 1 -and @($at18 | Where-Object { $_.Ink -ne 'coarse:2.26' -or $_.Vertices + 6 * $_.Dots -gt 60000 }).Count -eq 0 -and $filled18.Count -ge 1) "at 17.7% the paths, simplified at 2.26 units, and the dots take no more than 60,000 vertices with 6 a dot, and the paused view fills in ($(Show-Paints $at18))"
$at10 = Paint-At ([Math]::Pow(2, -26 / 8))
Check ($at10.Count -ge 1 -and @($at10 | Where-Object { $_.InView -ne 5000 -or $_.Dots -ne 5000 -or $_.Vertices -ne 0 -or $_.Text -ne 'bars' -or -not $_.Filled }).Count -eq 0) "at 10.5% all 5,000 strokes are in view, each under 4 screen pixels, and paint as dots while their paths would pass the budget, over bars ($(Show-Paints $at10))"
$fill = @($farLines | Where-Object { $_ -like 'canvas-fill *' })[0]
Check ($fill -match 'views=(\d+) filled=(\d+)' -and [int]$Matches[1] -ge 4 -and $Matches[1] -eq $Matches[2]) "every view that settled filled in ($fill$(@($farLines | Where-Object { $_ -like 'canvas-unfilled *' }) -join ' '))"

# Placing and editing text. Each run starts from a canvas with no boxes,
# never viewed, so it opens at 100% with the canvas point (-40, -40) at the
# view's corner, and a view point (x, y) is the canvas point (x - 40,
# y - 40). A box made by typing puts its first row's middle at the click,
# 13 units below its origin.
& "$examples\seed.exe" (Join-Path $Data 'blank') --canvas 0 | Out-Null
function Click([double]$x, [double]$y, [int]$clicks = 1) {
    @{ down = @{ x = $x; y = $y }; clicks = $clicks }
    @{ up = @{ x = $x; y = $y } }
}
function Drag([double[]]$from, [double[]]$to, [int]$moves = 2) {
    @{ down = @{ x = $from[0]; y = $from[1] } }
    for ($i = 1; $i -le $moves; $i++) {
        $f = $i / $moves
        @{ move = @{ x = $from[0] + ($to[0] - $from[0]) * $f; y = $from[1] + ($to[1] - $from[1]) * $f } }
    }
    @{ up = @{ x = $to[0]; y = $to[1] } }
}
function At-Char([int]$block, [int]$offset) { @{ block = $block; offset = $offset; dx = 0; dy = 13 } }
# A click on a box picks it, and a double-click writes in it with the caret
# where it landed (M31e).
function Write-At([int]$block, [int]$offset) {
    @{ down = (At-Char $block $offset) }; @{ up = (At-Char $block $offset) }
    @{ down = (At-Char $block $offset); clicks = 2 }; @{ up = (At-Char $block $offset) }
}
function Key([string]$key) { @{ key = $key } }
function Text([string]$text) { @{ text = $text } }
function Box-Line($b) { "seq $($b.Seq) at $([Math]::Round($b.X, 2)),$([Math]::Round($b.Y, 2)) w $([Math]::Round($b.Width, 2)) h $([Math]::Round($b.Height, 2)) rows $(($b.Rows | ForEach-Object { "$($_.Kind):$($_.Rows)" }) -join ',')" }
# The snapshot at $at of those that match. The checks after it read its boxes
# and strokes, so a run that never got there stops here and says what it never
# showed, not at a null further on.
function Need([object[]]$snaps, [string]$what, [int]$at = 0) {
    if ($snaps.Count -le $at -or $null -eq $snaps[$at]) { throw "check-canvas stopped: no snapshot of $what ($($snaps.Count) of $($at + 1))" }
    $snaps[$at]
}
function Canvas-Blocks($dump) {
    $from = [Array]::FindIndex([string[]]$dump, [Predicate[string]] { param($l) $l -like 'space * canvas' })
    @($dump | Select-Object -Skip ($from + 1) | Where-Object { $_ -notlike 'view *' })
}
function Invoke-Text([string]$name, [object[]]$steps, [string]$from = 'blank') {
    $run = Invoke-Flumen (New-Data $name $from) (Save-Replay $name $steps)
    "${name}:"; $run.Snapshots | ForEach-Object { "  $($_.Pointer) boxes=$($_.Count) caret=$($_.Caret) picked=$($_.Picked) ime=$($_.ImeLen):$($_.ImeSelected) marked=$($_.Marked)$(if ($_.Boxes.Count) { ' | ' + (($_.Boxes | ForEach-Object { Box-Line $_ }) -join ' | ') })" }
    Check ($run.Steps.Count -eq $steps.Count + 1) "$name ran all $($steps.Count) steps and quit"
    $run
}

$typed = Invoke-Text 'type' @(
    Click 300 200; Text 'P'; Text 'lan'; Key 'enter'; Text '- one'; Key 'enter'; Text 'two'
    Click 600 400; Key 'escape'; Click 100 450
)
$s = $typed.Snapshots
$pending = @($s | Where-Object { $_.Pointer -eq 'pending' })
Check ($pending.Count -ge 1 -and $pending[0].Count -eq 0 -and $pending[0].Caret -eq '-' -and $pending[0].ImeLen -eq 0 -and $pending[0].ImeSelected -eq '0..0') "a click on empty canvas waits with no box and no caret, and the IME sees an empty string with its caret at 0 ($($pending[0].Line))"
$first = Need @($s | Where-Object { $_.Pointer -eq 'editing' }) 'the box being typed'
$box = $first.Boxes[0]
# Since the Orbit overhaul a new box starts at a fixed width taken once from
# the pane, clamp(146, 0.405 x pane width, 228) (fit.rs), and its text wraps
# inside it; Fit to text makes it as narrow as what it holds again. The
# design's width is the card frame's, so the text inside is 2 x 16 less.
$size = if ($first.Line -match 'size=([\d.]+),') { [double]$Matches[1] } else { 0 }
$fitted = [Math]::Min(228, [Math]::Max(146, 0.405 * $size)) - 32
Check ($first.Count -eq 1 -and $first.Caret -eq '0:1-0:1' -and (Near $box.X 260) -and (Near $box.Y 147) -and $box.Rows[0].Widest -gt 0 -and (Near $box.Width $fitted 1)) "the first character makes a box at the default width at the click, its first row centred on canvas 260,160, with the caret after the character ($(Box-Line $box), default $fitted, caret $($first.Caret))"
$listed = @($s | Where-Object { $_.Pointer -eq 'editing' })[-1].Boxes[0]
Check ((($listed.Rows | ForEach-Object { $_.Kind }) -join ',') -eq 'p,bullet,bullet' -and (Near $listed.Height (24 + 2 * 26 + 2 * 4))) "Enter and '- ' make a list in the same box ($(Box-Line $listed))"
$typedBlocks = Canvas-Blocks (Get-Dump (Join-Path $Data 'type'))
$typedWidth = if ($typedBlocks[0] -match '^box 0 \S+ (\S+)$') { Read-Number $Matches[1] } else { 0 }
Check ($typedBlocks[0] -like 'box 0 260,147 *' -and $typedWidth -gt $listed.Rows[0].Widest -and $typedWidth -lt 320 -and (($typedBlocks | Select-Object -Skip 1) -join '; ') -eq 'p [] "Plan"; bullet [] "one"; bullet [] "two"') "the dump holds that one box and its list ($($typedBlocks -join '; '))"
$tail = @($s | Select-Object -Last 5 | ForEach-Object { "$($_.Pointer):$($_.Count)" }) -join ','
Check ($tail -eq 'pressed:1,pending:1,idle:1,pressed:1,pending:1' -and @($typedBlocks | Where-Object { $_ -like 'box *' }).Count -eq 1) "a click away leaves the box, Esc drops the next click, and an abandoned click makes no box ($tail)"

$undone = Invoke-Text 'undo-box' @(Click 300 200; Text 'word'; Key 'ctrl-z'; Key 'ctrl-y')
$u = $undone.Snapshots
Check ("$($u[-2].Pointer) $($u[-2].Count) $($u[-2].Caret)" -eq 'idle 0 -' -and "$($u[-1].Pointer) $($u[-1].Count) $($u[-1].Caret)" -eq 'editing 1 0:4-0:4') "a box and its first word undo as one step, back to no caret, and redo brings both back ($($u[-2].Line); $($u[-1].Line))"

# Fit to text is a switch: on, the box narrows to its word; off, it goes back
# to the width it had; each is one undo step.
$fitPress = @{ click = 'box-fit-text'; nth = 0; clicks = 1 }
$fitSteps = @(Click 300 200; Text 'word'; $fitPress.Clone(); $fitPress.Clone(); $fitPress.Clone(); Key 'ctrl-z'; Key 'ctrl-y')
$fitRun = Invoke-Text 'fit' $fitSteps
$fitWidths = @($fitRun.Snapshots | Where-Object { $_.Boxes.Count -eq 1 } | ForEach-Object { [Math]::Round($_.Boxes[0].Width, 1) })
$fitRuns = @(for ($i = 0; $i -lt $fitWidths.Count; $i++) { if ($i -eq 0 -or $fitWidths[$i] -ne $fitWidths[$i - 1]) { $fitWidths[$i] } })
Check ($fitRuns.Count -eq 6 -and $fitRuns[1] -lt $fitRuns[0] - 50 -and $fitRuns[2] -eq $fitRuns[0] -and $fitRuns[3] -eq $fitRuns[1] -and $fitRuns[4] -eq $fitRuns[0] -and $fitRuns[5] -eq $fitRuns[1]) "Fit to text narrows the box to its word, a second press puts its width back, and Ctrl+Z and Ctrl+Y undo and redo the third press (widths $($fitRuns -join ','))"

# Ink and boxes share one paint order: a new stroke paints over the boxes
# there, a new box over the strokes there, and Send to back and Bring to
# front move strokes, those on a box's text too, as they move boxes. Each
# run shoots the window and counts the pixels that differ from a run with
# the box alone.
. "$PSScriptRoot\win.ps1"
Add-Type -ReferencedAssemblies System.Drawing.Common, System.Drawing.Primitives, System.Runtime.InteropServices, System.Private.Windows.GdiPlus, System.Private.Windows.Core, System.ComponentModel.Primitives -TypeDefinition @'
public static class FlumenPixels {
    // How many pixels of two shots of one size differ by more than 40 in a channel.
    public static int Differ(string a, string b) {
        using var x = new System.Drawing.Bitmap(a);
        using var y = new System.Drawing.Bitmap(b);
        if (x.Width != y.Width || x.Height != y.Height) return -1;
        var all = new System.Drawing.Rectangle(0, 0, x.Width, x.Height);
        var format = System.Drawing.Imaging.PixelFormat.Format32bppArgb;
        var lx = x.LockBits(all, System.Drawing.Imaging.ImageLockMode.ReadOnly, format);
        var ly = y.LockBits(all, System.Drawing.Imaging.ImageLockMode.ReadOnly, format);
        var bx = new byte[lx.Stride * x.Height];
        var by = new byte[ly.Stride * y.Height];
        System.Runtime.InteropServices.Marshal.Copy(lx.Scan0, bx, 0, bx.Length);
        System.Runtime.InteropServices.Marshal.Copy(ly.Scan0, by, 0, by.Length);
        x.UnlockBits(lx);
        y.UnlockBits(ly);
        int n = 0;
        for (int i = 0; i < bx.Length; i += 4) {
            if (System.Math.Abs(bx[i] - by[i]) > 40 || System.Math.Abs(bx[i + 1] - by[i + 1]) > 40 || System.Math.Abs(bx[i + 2] - by[i + 2]) > 40) n++;
        }
        return n;
    }
}
'@
function Invoke-Shot([string]$name, [object[]]$steps) {
    $dir = New-Data $name 'blank'
    # The pointer rests on empty canvas, so no hover shows.
    $all = @($steps) + @(@{ move = @{ x = 700; y = 520 } })
    $replay = Save-Replay $name $all -quitAfter 6000
    $p = Start-Flumen $dir $replay -Report
    $stdout = $p.StandardOutput.ReadToEndAsync(); $null = $p.StandardError.ReadToEndAsync()
    $png = Join-Path $Data "$name.png"
    try {
        $h = Wait-Window -ProcessId $p.Id
        Start-Sleep -Milliseconds (3000 + 150 * $all.Count)
        Save-WindowShot $h $png
        if (-not $p.WaitForExit(30000)) { throw "flumen did not quit after $name" }
    } finally {
        if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
    }
    $run = Read-Report @($stdout.Result -split "`r?`n" | Where-Object { $_ })
    [pscustomobject]@{ Png = $png; Last = $run.Snapshots[-1] }
}
function Pen-Line([double]$from, [double]$to, [double]$y) { Key 'ctrl-d'; Drag @($from, $y) @($to, $y) 4; Key 'ctrl-d' }
$zBox = @(Click 300 200; Text 'Alfama box words'; Key 'escape'; Key 'escape')
$zBase = Invoke-Shot 'z-base' $zBox
$zOver = Invoke-Shot 'z-over' ($zBox + @(Pen-Line 200 640 215))
$zBack = Invoke-Shot 'z-back' ($zBox + @(Pen-Line 200 640 215; Click 625 215; Key 'ctrl-shift-['; Key 'escape'))
$zText = Invoke-Shot 'z-text' ($zBox + @(Pen-Line 330 640 200))
$zTextBack = Invoke-Shot 'z-text-back' ($zBox + @(Pen-Line 330 640 200; Click 625 200; Key 'ctrl-shift-['; Key 'escape'))
$zBoxFront = Invoke-Shot 'z-box-front' ($zBox + @(Pen-Line 330 640 200; Click 400 228; Key 'ctrl-shift-]'; Key 'escape'; Key 'escape'))
$zUnder = Invoke-Shot 'z-under' ($zBox + @(Pen-Line 200 640 228))
$zNewBox = Invoke-Shot 'z-new-box' (@(Pen-Line 200 640 228) + $zBox)
$over = [FlumenPixels]::Differ($zOver.Png, $zBase.Png)
$back = [FlumenPixels]::Differ($zBack.Png, $zBase.Png)
Check ($over -gt 300 -and $back -gt 50 -and $back -lt 0.75 * $over) "a stroke drawn across a box paints over it, and Send to back puts it under the box, which hides the part over it ($over pixels over the box alone, $back after)"
$onText = @($zText.Last.Strokes)[0]
$text = [FlumenPixels]::Differ($zText.Png, $zBase.Png)
$textBack = [FlumenPixels]::Differ($zTextBack.Png, $zBase.Png)
Check ($onText.Block -eq 0 -and $text -gt 300 -and $textBack -gt 50 -and $textBack -lt 0.75 * $text) "a stroke drawn over a box's text rides its text and paints over the box, and Send to back puts it under the box too (block $($onText.Block) at $($onText.At); $text pixels, $textBack after)"
$fronted = [FlumenPixels]::Differ($zBoxFront.Png, $zText.Png)
Check ($fronted -ge 0 -and $fronted -lt 0.1 * $text) "Bring to front on the box takes the ink on its text along, so it still shows over the box ($fronted pixels differ)"
$under = [FlumenPixels]::Differ($zUnder.Png, $zBase.Png)
$newBox = [FlumenPixels]::Differ($zNewBox.Png, $zBase.Png)
Check ($under -gt 300 -and $newBox -gt 50 -and $newBox -lt 0.75 * $under) "a box made over a stroke paints over it ($under pixels with the stroke drawn last, $newBox with the box made last)"

$double = Invoke-Text 'double' @(Click 300 200 1; Click 300 200 2; Text 'x')
$d = $double.Snapshots[-1]
Check ($d.Count -eq 1 -and (Near $d.Boxes[0].X 260) -and (Near $d.Boxes[0].Y 147) -and (@($double.Snapshots | Where-Object { $_.Count -gt 1 }).Count -eq 0)) "a double-click on empty canvas starts one box at the click, as a single click does ($(Box-Line $d.Boxes[0]))"

$edges = Invoke-Text 'edges' @(
    Click 100 100; Text 'alpha beta'; Click 100 250; Text 'gamma'
    @{ compose = 'XY'; range = @(0, 99); selected = @(2, 2) }; @{ commit = 'Z' }
    Key 'ctrl-home'; Key 'left'; Key 'up'; Key 'ctrl-end'; Key 'right'; Key 'down'
    Key 'ctrl-a'; Key 'ctrl-a'; Key 'escape'; Write-At 0 2
    @{ down = (At-Char 0 2) }; @{ move = @{ x = 100; y = 200 } }; @{ move = @{ x = 100; y = 260 } }; @{ up = @{ x = 100; y = 260 } }
)
$e = $edges.Snapshots
$composed = @($e | Where-Object { $_.Marked -ne '-' })
Check ($composed.Count -eq 1 -and $composed[0].Marked -eq '0..2' -and $composed[0].ImeLen -eq 2 -and $composed[0].Caret -eq '1:2-1:2') "a composition whose range reaches past the second box's end replaces only that box's text, and the IME's offsets count from the box's start ($($composed[0].Line))"
$edgeBlocks = Canvas-Blocks (Get-Dump (Join-Path $Data 'edges'))
Check ((@($edgeBlocks | Where-Object { $_ -notlike 'box *' }) -join '; ') -eq 'p [] "alpha beta"; p [] "Z"') "the commit leaves the first box as it was ($($edgeBlocks -join '; '))"
$after = [Array]::IndexOf($e, $composed[0]) + 1
$carets = @($e[$after..($e.Count - 1)] | Where-Object { $_.Pointer -eq 'editing' } | Select-Object -First 4 | ForEach-Object { "$($_.Caret) ime=$($_.ImeLen):$($_.ImeSelected)" }) -join ', '
Check ($carets -eq '1:1-1:1 ime=1:1..1, 1:0-1:0 ime=1:0..0, 1:1-1:1 ime=1:1..1, 1:0-1:1 ime=1:0..1') "Ctrl+Home, Left, and Up stop at the box's start, Ctrl+End, Right, and Down at its end, and Ctrl+A selects the box's text, while the IME sees only the box ($carets)"
$all = @($e | Where-Object { $_.Pointer -eq 'selected' -and $_.Count -eq 2 -and $_.Picked -eq '0,1' })
Check ($all.Count -eq 1 -and $all[0].Picked -eq '0,1' -and $all[0].Caret -eq '-') "a second Ctrl+A picks every box, with no caret ($($all[0].Line))"
Check ($e[-1].Pointer -eq 'editing' -and $e[-1].Caret -eq '0:2-0:0') "a drag from the first box's text over the second box selects only in the first, to its row's start ($($e[-1].Caret))"

$long = 'The quick brown fox jumps over the lazy dog while the canvas keeps every box where you put it'
$moved = Invoke-Text 'move' @(
    Click 300 200; Text $long; Key 'escape'
    Drag @(400, 180) @(450, 230)
    # The right handle sits on the card's frame, 16 past its text, while the
    # box is picked.
    Drag @(562, 250) @(492, 250)
    Drag @(492, 250) @(62, 250); Key 'ctrl-z'
)
$m = $moved.Snapshots
$moving = @($m | Where-Object { $_.Pointer -eq 'moving' } | ForEach-Object { "$([Math]::Round($_.Boxes[0].X, 2)),$([Math]::Round($_.Boxes[0].Y, 2))" }) -join ' '
Check ($moving -eq '260,147 285,172 310,197') "a grip drag shows the box following the pointer, from 4 px on ($moving)"
$null = Need @($m | Where-Object { $_.Pointer -eq 'moving' }) 'the box being moved'
$grabbed = Need @($m[[Array]::FindIndex($m, [Predicate[object]] { param($x) $x.Pointer -eq 'moving' })..($m.Count - 1)] | Where-Object { $_.Pointer -eq 'selected' }) 'the box picked after its move'
Check ($grabbed.Picked -eq '0' -and (Near $grabbed.Boxes[0].X 310) -and (Near $grabbed.Boxes[0].Y 197)) "its release commits the move and leaves the box picked ($($grabbed.Line))"
$at196 = $grabbed.Boxes[0]
$resizing = @($m | Where-Object { $_.Pointer -eq 'resizing' } | ForEach-Object { $_.Boxes[0] })
$widths = @($resizing | ForEach-Object { [Math]::Round($_.Width, 2) }) -join ','
$rows = @($resizing | ForEach-Object { $_.Rows[0].Rows }) -join ','
Check ($widths -eq '196,161,126,126,80') "the handle drags the width live and clamps it at 80 ($widths)"
Check ($resizing.Count -ge 5 -and $resizing[2].Rows[0].Rows -gt $at196.Rows[0].Rows -and $resizing[4].Rows[0].Rows -gt $resizing[2].Rows[0].Rows -and @($resizing | Where-Object { -not (Near $_.Height ($_.Rows[0].Rows * 24)) -or $_.Rows[0].Widest -gt $_.Width + 0.005 }).Count -eq 0) "rows rewrap while the handle drags, and the box is as tall as its rows ($($at196.Rows[0].Rows) rows at 196, then $rows)"
$resized = $m[-1].Boxes[0]
$movedBlocks = Canvas-Blocks (Get-Dump (Join-Path $Data 'move'))
Check ((Near $resized.Width 126) -and $movedBlocks[0] -match '^box 0 (\S+),(\S+) 126$' -and (Near (Read-Number $Matches[1]) 310) -and (Near (Read-Number $Matches[2]) 197)) "undo takes back the clamped resize to 126, and the file holds the moved, resized box ($($movedBlocks[0]))"

$picks = Invoke-Text 'pick' @(
    Click 100 100; Text 'alpha beta'; Click 100 250; Text 'gamma delta'; Click 500 400; Text 'far away'; Key 'escape'
    Drag @(40, 40) @(480, 320)
    Drag @(200, 100) @(250, 150)
    Key 'ctrl-z'; Key 'ctrl-y'; Key 'delete'; Key 'ctrl-z'; Key 'ctrl-y'; Key 'ctrl-z'; Key 'home'
    Drag @(460, 360) @(560, 420)
)
$p = $picks.Snapshots
$marquee = @($p | Where-Object { $_.Pointer -eq 'marquee' })
$null = Need $marquee 'the rectangle being drawn'
$picked = Need @($p[[Array]::IndexOf($p, $marquee[0])..($p.Count - 1)] | Where-Object { $_.Pointer -eq 'selected' }) 'what the rectangle picked'
Check ($marquee.Count -ge 1 -and $picked.Picked -eq '0,1') "a rectangle from empty canvas picks the two boxes wholly inside it and not the third ($($picked.Line))"
function Origins($snap) { @($snap.Boxes | ForEach-Object { "$([Math]::Round($_.X, 1)),$([Math]::Round($_.Y, 1))" }) -join ' ' }
$firstMove = [Array]::FindIndex($p, [Predicate[object]] { param($x) $x.Pointer -eq 'moving' })
$states = @($p | Select-Object -Skip $firstMove | Where-Object { $_.Pointer -in 'selected', 'idle' } | ForEach-Object { "$($_.Pointer)[$($_.Picked)] $($_.Count): $(Origins $_)" })
"  after the pick: $($states -join ' / ')"
$expected = @(
    'selected[0,1] 3: 110,97 110,247 460,347'
    'selected[0,1] 3: 60,47 60,197 460,347'
    'selected[0,1] 3: 110,97 110,247 460,347'
    'idle[-] 1: 460,347'
    'selected[0,1] 3: 110,97 110,247 460,347'
    'idle[-] 1: 460,347'
    'selected[0,1] 3: 110,97 110,247 460,347'
    'idle[-] 3: 110,97 110,247 460,347'
)
Check ((($states | Select-Object -First $expected.Count) -join ' / ') -eq ($expected -join ' / ')) 'a drag inside the selection moves both boxes by 50,50 in one step, undo and redo of the move keep the pick, Delete removes both, undo brings them back picked, redo removes them again, and another key drops the pick'
Check ($p[-1].Pointer -eq 'idle' -and $p[-1].Picked -eq '-' -and @($p | Where-Object { $_.Pointer -eq 'marquee' }).Count -ge 2) "a rectangle that only partly covers a box picks nothing ($($p[-1].Line))"
$reopened = Invoke-Flumen (Join-Path $Data 'pick') (Save-Replay 'pick-reopen' @() -quitAfter 300)
Check ((($reopened.Snapshots[0].Boxes | ForEach-Object { Box-Line $_ }) -join '; ') -eq (($p[-1].Boxes | ForEach-Object { Box-Line $_ }) -join '; ') -and $reopened.Snapshots[0].Count -eq 3) "a reopen restores every box where it was, as wide and as tall ($(($reopened.Snapshots[0].Boxes | ForEach-Object { Box-Line $_ }) -join '; '))"

$emptied = Invoke-Text 'empty-box' @(
    Click 300 200; Text 'x'; Key 'backspace'; Text 'y'; Key 'backspace'
    Click 600 400; Key 'ctrl-z'; Key 'ctrl-y'; Key 'ctrl-z'
)
$q = $emptied.Snapshots
$kept = @($q | Where-Object { $_.Pointer -eq 'editing' -and $_.Caret -eq '0:0-0:0' })
Check ($kept.Count -ge 2 -and @($kept | Where-Object { $_.Count -ne 1 }).Count -eq 0) "an emptied box stays while it holds the caret, so typing again fills it ($($kept.Count) empty snapshots, each with the box)"
$left = @($q | Where-Object { $_.Pointer -eq 'pressed' })[-1]
$back = $q[-3]; $gone = $q[-2]; $again = $q[-1]
Check ($left.Count -eq 0) "leaving it for empty canvas removes it ($($left.Line))"
Check ("$($back.Pointer) $($back.Count) $($back.Caret)" -eq 'editing 1 0:1-0:1' -and "$($gone.Pointer) $($gone.Count)" -eq 'idle 0' -and "$($again.Pointer) $($again.Count) $($again.Caret)" -eq 'editing 1 0:1-0:1') "one undo brings the box back with its last character and the caret after it, since the removal joined the Backspace that emptied it, and redo removes it again ($($back.Line); $($gone.Line))"
$emptyBlocks = Canvas-Blocks (Get-Dump (Join-Path $Data 'empty-box'))
Check ($emptyBlocks.Count -eq 2 -and $emptyBlocks[0] -like 'box 0 *' -and $emptyBlocks[1] -eq 'p [] "y"') "the file holds the box with its y ($($emptyBlocks -join '; '))"

$allAfterEmpty = Invoke-Text 'empty-then-all' @(
    Click 100 100; Text 'keep'; Click 100 250; Text 'x'; Key 'backspace'
    Key 'ctrl-a'; Key 'delete'
)
$ae = $allAfterEmpty.Snapshots
$aePick = Need @($ae | Where-Object { $_.Pointer -eq 'selected' }) 'the pick of every box left'
Check ($aePick.Picked -eq '0' -and $aePick.Count -eq 1 -and $ae[-1].Count -eq 0) "Ctrl+A in an emptied box removes it and picks only what is left, so Delete removes the rest ($($aePick.Line); $($ae[-1].Line))"

$drawMidResize = Invoke-Text 'draw-mid-resize' @(
    Click 300 200; Text 'word'
    @{ down = @{ x = 512; y = 200 } }; @{ move = @{ x = 472; y = 200 } }; @{ move = @{ x = 432; y = 200 } }
    Key 'ctrl-d'; @{ up = @{ x = 432; y = 200 } }; Text 'z'
)
$dm = $drawMidResize.Snapshots
$dmBlocks = Canvas-Blocks (Get-Dump (Join-Path $Data 'draw-mid-resize'))
Check ($dm[-1].Caret -eq '-' -and $dmBlocks[0] -like 'box 0 * 196' -and $dmBlocks[1] -eq 'p [] "word"') "Ctrl+D during a resize ends it unapplied and drops the caret, so a typed key edits nothing ($($dm[-1].Line); $($dmBlocks -join '; '))"

# A box near the view's bottom: each Enter adds a row 34 units lower, and
# the view pans to keep the caret's row 24 px inside its bottom edge.
$revealed = Invoke-Text 'reveal' @(
    Click 100 470; Text 'a'; Key 'enter'; Key 'enter'; Key 'enter'; Key 'escape'; Key 'escape'
    Key 'pagedown'; Key 'pageup'; Key 'pagedown'
    @{ move = (At-Char 0 0) }; Write-At 0 0
)
$r = $revealed.Snapshots
$height = $r[0].H
$followed = @($r | Where-Object { $_.Pointer -eq 'editing' } | Select-Object -First 4 | ForEach-Object { [Math]::Round($_.Y, 2) }) -join ','
$wanted = @(0..3 | ForEach-Object { [Math]::Round([Math]::Max(-40.0, 417 + 34 * $_ + 26 + 24 - $height), 2) }) -join ','
Check ($followed -eq $wanted) "the view follows the caret down a box as Enter adds rows ($followed, expected $wanted)"
$idle = @($r | Where-Object { $_.Pointer -eq 'idle' -and $_.Count -eq 1 } | ForEach-Object { $_.Y })
$stepped = @(1..3 | ForEach-Object { [Math]::Round($idle[$_] - $idle[$_ - 1], 2) }) -join ','
$view = [Math]::Round($height, 2)
Check ($stepped -eq "$view,-$view,$view") "PageDown, PageUp, and PageDown with no caret move the view one view height ($stepped)"
Check ($idle.Count -eq 5 -and (Near $idle[4] 406)) "a replay's move to a character of a box out of view pans to show the point, at y 430, 24 px inside the view's top ($([Math]::Round($idle[4], 2)))"
Check ((Near $r[-1].Y 393) -and $r[-1].Caret -eq '0:0-0:0') "a press there places the caret, and the view keeps the caret's row, at y 417, 24 px inside its top ($($r[-1].Line))"

$blurred = Invoke-Text 'blur' @(@{ hold = 'space' }, @{ blur = $true })
Check ((@($blurred.Snapshots | ForEach-Object { $_.Pointer }) -join ',') -eq 'idle,panning,idle') "a Space pan ends when the editor loses focus, whose Space key-up never comes ($(@($blurred.Snapshots | ForEach-Object { $_.Pointer }) -join ','))"

# Ink on a canvas. 'ink' types two boxes, then in draw mode circles
# "circled" in the first and draws a line on empty canvas. The other runs
# start from what it saved: box 0 at 260,147 holding "some words before
# the circled one", box 1 at 60,347 holding "other box", stroke 2 the
# circle round byte 24, and stroke 3 the line, whose first point is the
# canvas point 560,60. Boxes and strokes share one paint order, so the
# strokes count on from the boxes.
function At-Ink([int]$block, [int]$offset, [double]$dx, [double]$dy) { @{ block = $block; offset = $offset; dx = $dx; dy = $dy } }
function Stroke-Of($snap, [int]$seq) { @($snap.Strokes | Where-Object { $_.Seq -eq $seq })[0] }
function Show-Stroke($s) {
    if ($null -eq $s) { return 'none' }
    $anchor = if ($s.Block -ge 0) { "text $($s.Block):$($s.At)" } else { 'canvas' }
    "seq $($s.Seq) $anchor at $([Math]::Round($s.X, 2)),$([Math]::Round($s.Y, 2)) bounds $([Math]::Round($s.Left, 2)),$([Math]::Round($s.Top, 2)),$([Math]::Round($s.Right, 2)),$([Math]::Round($s.Bottom, 2))"
}
function Same-Bounds($a, $b, [double]$dx = 0, [double]$dy = 0) {
    $a -and $b -and (Near $b.Left ($a.Left + $dx)) -and (Near $b.Top ($a.Top + $dy)) -and (Near $b.Right ($a.Right + $dx)) -and (Near $b.Bottom ($a.Bottom + $dy))
}
function Invoke-Ink([string]$name, [object[]]$steps, [string]$from) {
    $run = Invoke-Text $name $steps $from
    Write-Host "  strokes at the end: $(($run.Snapshots[-1].Strokes | ForEach-Object { Show-Stroke $_ }) -join ' | ')"
    $run
}
$circle = @(for ($k = 0; $k -le 16; $k++) {
        $a = 2 * [Math]::PI * $k / 16
        At-Ink 0 24 ([Math]::Round(28 * [Math]::Cos($a), 3)) ([Math]::Round(13 + 16 * [Math]::Sin($a), 3))
    })
$circleSteps = @(@{ down = $circle[0] }) + @($circle[1..15] | ForEach-Object { @{ move = $_ } }) + @(@{ up = $circle[16] })
# Keep C's resolved ink warm while earlier boxes disappear from the frame.
$reindexed = Invoke-Ink 'ink-reindex' @(
    Click 100 100; Text 'A'; Key 'escape'; Key 'escape'
    Click 100 200; Text 'B'; Key 'escape'; Key 'escape'
    Click 500 350; Text 'C ink'; Key 'escape'; Key 'escape'
    Key 'ctrl-d'; Drag @(500, 350) @(530, 350); Key 'ctrl-d'
    Drag @(40, 40) @(450, 250); Key 'delete'
) 'blank'
Check ($reindexed.Snapshots[-1].Count -eq 1 -and $reindexed.Snapshots[-1].Strokes.Count -eq 1 -and $reindexed.Snapshots[-1].Strokes[0].Block -eq 0) 'cached ink on C survives deleting A and B and resolves on the remaining box'

$inked = Invoke-Ink 'ink' @(
    Click 300 200; Text 'some words before the circled one'; Key 'escape'
    # As wide as its words, by the right handle, on the card's frame.
    Drag @(512, 200) @(636, 200); Key 'escape'
    Click 100 400; Text 'other box'; Key 'escape'; Key 'escape'
    Key 'ctrl-d'
    $circleSteps
    Drag @(600, 100) @(650, 130) 3
) 'blank'
$i0 = $inked.Snapshots[-1]
$circled = Stroke-Of $i0 2; $line = Stroke-Of $i0 3
Check ($circled.Block -eq 0 -and $circled.At -eq 24 -and $circled.Left -gt 260 -and $circled.Right -lt 580 -and $circled.Top -lt 147 -and $circled.Bottom -gt 173) "a circle drawn round a word of a box anchors to the character at its centre, byte 24 of the box's block ($(Show-Stroke $circled))"
Check ($line.Block -eq -1 -and (Near $line.X 560) -and (Near $line.Y 60) -and (Near $line.Left 560) -and (Near $line.Bottom 90)) "a line drawn on empty canvas anchors to the canvas at its first point, 560,60 ($(Show-Stroke $line))"
$inkDump = Canvas-Blocks (Get-Dump (Join-Path $Data 'ink'))
$dumped = @($inkDump | Where-Object { $_ -like 'stroke *' })
$lineOrigin = if ($dumped.Count -eq 2 -and $dumped[1] -match '^stroke 3 canvas (\S+),(\S+) medium #365bd1 2 0,0$') { @((Read-Number $Matches[1]), (Read-Number $Matches[2])) } else { @(0, 0) }
Check ($dumped.Count -eq 2 -and $dumped[0] -like 'stroke 2 text 0 24 medium #365bd1 *' -and (Near $lineOrigin[0] 560) -and (Near $lineOrigin[1] 60)) "the file holds the circle on the text and the line on the canvas ($($dumped -join '; '))"

$typedAbove = Invoke-Ink 'ink-type' @(Write-At 0 0; Text 'A line above'; Key 'enter') 'ink'
$after = Stroke-Of $typedAbove.Snapshots[-1] 2
# The line typed above becomes the card's title and the circled one its body,
# in smaller, lighter letters, so its 24th character sits nearer the start.
$dx = $after.X - $circled.X; $reach = ($after.X - 260) / ($circled.X - 260)
Check ($after.Block -eq 1 -and $after.At -eq 24 -and (Near $after.Y ($circled.Y + 28)) -and $reach -gt 0.8 -and $reach -lt 0.9 -and (Same-Bounds $circled $after $dx 28)) "typing a line above the circled word moves the circle with it, onto the new block on the same character, 28 units down, a title's row and the space before a body line, and $([Math]::Round(-$dx, 2)) to the left as the letters narrow ($(Show-Stroke $after))"

$boxMoved = Invoke-Ink 'ink-move' @(Drag @(400, 180) @(450, 230)) 'ink'
$m0 = $boxMoved.Snapshots[-1]
Check ((Same-Bounds $circled (Stroke-Of $m0 2) 50 50) -and (Stroke-Of $m0 2).At -eq 24 -and (Same-Bounds $line (Stroke-Of $m0 3))) "a grip drag of the box by 50,50 carries its circle by 50,50 on the same character, and the line on the canvas stays ($(Show-Stroke (Stroke-Of $m0 2)))"

$boxResized = Invoke-Ink 'ink-resize' @(Click 400 180; Drag @(636, 200) @(456, 200) 3) 'ink'
$r0 = $boxResized.Snapshots[-1]
$narrow = $r0.Boxes[0]; $wrapped = Stroke-Of $r0 2
Check ((Near $narrow.Width 140) -and $narrow.Rows[0].Rows -ge 2 -and $wrapped.At -eq 24 -and $wrapped.X -ge $narrow.X -and $wrapped.X -le $narrow.X + 140 -and $wrapped.Y -ge $narrow.Y + 24 -and $wrapped.Y -lt $narrow.Y + $narrow.Height) "resizing the box to 140 wraps 'circled' onto a lower row, and the circle follows it there ($(Box-Line $narrow); $(Show-Stroke $wrapped))"

$lassoRing = @(@(270, 160), @(660, 160), @(660, 240), @(170, 240), @(170, 425), @(90, 425), @(90, 375), @(150, 375), @(150, 162))
$lassoSteps = @(@{ down = @{ x = $lassoRing[0][0]; y = $lassoRing[0][1] } }) + @($lassoRing[1..7] | ForEach-Object { @{ move = @{ x = $_[0]; y = $_[1] } } }) + @(@{ up = @{ x = $lassoRing[8][0]; y = $lassoRing[8][1] } })
$otherSteps = @(@{ down = (At-Ink 1 0 5 10) }; @{ move = (At-Ink 1 0 25 12) }; @{ move = (At-Ink 1 0 45 14) }; @{ up = (At-Ink 1 0 60 16) })
$mixed = Invoke-Ink 'ink-mixed' (@(Key 'ctrl-d') + $otherSteps + @(@{ action = 'editor::SelectLasso' }) + $lassoSteps + @(Drag @(450, 200) @(450, 300); Key 'ctrl-z')) 'ink'
$x = $mixed.Snapshots
$other = Stroke-Of (Need @($x | Where-Object { @($_.Strokes).Count -eq 3 }) 'the third stroke') 4
Check ($other.Block -eq 1 -and $other.Left -gt 60) "a stroke over the second box's text anchors to it ($(Show-Stroke $other))"
$pick = Need @($x | Where-Object { $_.Pointer -eq 'selected' }) 'what the lasso picked'
Check ($pick.Picked -eq '0' -and $pick.PickedStrokes -eq '2,4') "a lasso round the first box and the second box's stroke picks that box and both strokes on text, and not the second box, only partly inside the loop, or the line outside it ($($pick.Line))"
$moved = Need @($x | Where-Object { $_.Pointer -eq 'selected' }) 'the pick after its move' 1
$riding = Stroke-Of $moved 2; $placed = Stroke-Of $moved 4
Check ((Near $moved.Boxes[0].Y 247) -and (Near $moved.Boxes[1].Y 347) -and $riding.Block -eq 0 -and (Same-Bounds $circled $riding 0 100)) "a drag inside the pick moves the first box by 0,100 and its picked circle with it exactly once, on the same character ($(Show-Stroke $riding))"
Check ($placed.Block -eq -1 -and (Same-Bounds $other $placed 0 100) -and (Same-Bounds $line (Stroke-Of $moved 3)) -and $moved.Picked -eq '0' -and $moved.PickedStrokes -eq '2,4') "the picked stroke on the second box, which stays, is anchored again where it lands, on empty canvas, 100 lower, and the move keeps the pick ($(Show-Stroke $placed))"
$undone = $x[-1]
Check ((Near $undone.Boxes[0].Y 147) -and (Stroke-Of $undone 4).Block -eq 1 -and (Same-Bounds $other (Stroke-Of $undone 4)) -and (Same-Bounds $circled (Stroke-Of $undone 2)) -and $undone.Picked -eq '0' -and $undone.PickedStrokes -eq '2,4') "one undo puts the box, the circle, and the stroke back on the second box's text, still picked ($($undone.Line))"

$deleted = Invoke-Ink 'ink-delete' @(Click 400 180; Key 'delete'; Key 'ctrl-z') 'ink'
$d = $deleted.Snapshots
$gone = Need @($d | Where-Object { $_.Count -eq 1 }) 'the canvas without the deleted box'
$kept = Stroke-Of $gone 2
Check ($gone.Boxes[0].Seq -eq 1 -and $kept.Block -eq -1 -and (Same-Bounds $circled $kept) -and (Near $kept.X $circled.X) -and (Near $kept.Y $circled.Y)) "deleting the box picked by its grip leaves its circle on the canvas exactly where it showed ($(Show-Stroke $kept))"
$back = $d[-1]
Check ($back.Count -eq 2 -and $back.Picked -eq '0' -and (Stroke-Of $back 2).Block -eq 0 -and (Stroke-Of $back 2).At -eq 24 -and (Same-Bounds $circled (Stroke-Of $back 2))) "undo brings the box back picked and puts the circle back on its character ($(Show-Stroke (Stroke-Of $back 2)))"

$tools = Invoke-Ink 'ink-tools' @(
    Key 'ctrl-d'; @{ action = 'editor::SelectStrokeEraser' }
    @{ down = (At-Ink 0 24 -28 0) }; @{ move = (At-Ink 0 24 -28 13) }; @{ up = (At-Ink 0 24 -28 26) }
    Key 'ctrl-z'
    @{ action = 'editor::SelectLasso' }
    @{ down = @{ x = 590; y = 90 } }; @{ move = @{ x = 660; y = 90 } }; @{ move = @{ x = 660; y = 140 } }; @{ up = @{ x = 590; y = 140 } }
    Key 'delete'; Key 'escape'; Key 'escape'
    Key 'ctrl-z'
    Drag @(580, 80) @(630, 150)
    Drag @(580, 80) @(670, 150)
) 'ink'
$t = $tools.Snapshots
$sets = @($t | ForEach-Object { @($_.Strokes | ForEach-Object { $_.Seq }) -join ',' }) | Get-Unique
Check (($sets -join ' ') -eq '2,3 3 2,3 2 2,3') "the stroke eraser across the circle removes it, undo brings it back, the lasso round the line and Delete remove the line, and undo brings it back ($($sets -join ' / '))"
$lassoed = @($t | Where-Object { $_.Pointer -eq 'selected' -and $_.PickedStrokes -eq '3' })
Check ($lassoed.Count -ge 1 -and $lassoed[0].Picked -eq '-') "the lasso round the line picks only it ($($lassoed[0].Line))"
Check (@($t | Where-Object { $_.Pointer -eq 'marquee' }).Count -ge 2 -and $t[-1].Pointer -eq 'selected' -and $t[-1].PickedStrokes -eq '3' -and $t[-1].Picked -eq '-') "after undo brings the line back, a rectangle over part of it picks nothing, and one wholly round it picks it ($($t[-1].Line))"

# Two lines 100 units long, seq 4 over the first box's text from byte 5
# and seq 5 on empty canvas, each cut by a drag down through its middle,
# then two undos, two redos, a drag that touches nothing, and one undo.
$cutSteps = @(
    Key 'ctrl-d'
    @{ down = (At-Ink 0 5 0 13) }; @{ move = (At-Ink 0 5 50 13) }; @{ up = (At-Ink 0 5 100 13) }
    Drag @(100, 100) @(200, 100)
    @{ action = 'editor::SelectEraser' }
    @{ down = (At-Ink 0 5 50 -10) }; @{ move = (At-Ink 0 5 50 13) }; @{ move = (At-Ink 0 5 50 36) }; @{ up = (At-Ink 0 5 50 36) }
    Drag @(150, 80) @(150, 120)
    Key 'ctrl-z'; Key 'ctrl-z'; Key 'ctrl-y'; Key 'ctrl-y'
    Drag @(150, 300) @(150, 330)
    Key 'ctrl-z'
)
$cutRun = Invoke-Ink 'ink-cut' $cutSteps 'ink'
$c = $cutRun.Snapshots
$cutSets = @($c | ForEach-Object { @($_.Strokes | ForEach-Object { $_.Seq }) -join ',' }) | Get-Unique
Check (($cutSets -join ' ') -eq '2,3 2,3,4 2,3,4,5 2,3,4,4,5 2,3,4,4,5,5 2,3,4,4,5 2,3,4,5 2,3,4,4,5 2,3,4,4,5,5 2,3,4,4,5') "the eraser cuts each line into two pieces with its seq, an undo per cut makes each one again, a redo per cut two again, and after a drag that touched nothing one undo takes back only the second cut ($($cutSets -join ' / '))"
$drawnBoth = Need @($c | Where-Object { (@($_.Strokes | ForEach-Object { $_.Seq }) -join ',') -eq '2,3,4,5' }) 'both lines drawn'
$cutBoth = Need @($c | Where-Object { (@($_.Strokes | ForEach-Object { $_.Seq }) -join ',') -eq '2,3,4,4,5,5' }) 'both lines cut'
foreach ($seq in 4, 5) {
    $where = if ($seq -eq 4) { 'on box text' } else { 'on empty canvas' }
    $whole = Stroke-Of $drawnBoth $seq
    $pieces = @($cutBoth.Strokes | Where-Object { $_.Seq -eq $seq } | Sort-Object Left)
    $same = @($pieces | Where-Object { $_.Block -eq $whole.Block -and $_.At -eq $whole.At -and (Near $_.X $whole.X) -and (Near $_.Y $whole.Y) }).Count -eq 2
    $ends = if ($pieces.Count -eq 2) { @(($pieces[0].Left - $whole.Left), ($pieces[0].Right - $whole.Left), ($pieces[1].Left - $whole.Left), ($pieces[1].Right - $whole.Left)) } else { @() }
    $cutAt = $ends.Count -eq 4 -and (Near $ends[0] 0 0.02) -and (Near $ends[1] 44 0.02) -and (Near $ends[2] 56 0.02) -and (Near $ends[3] 100 0.02)
    Check ($same -and $cutAt -and (Near $whole.Right ($whole.Left + 100) 0.02)) "the line $where ($(Show-Stroke $whole)) leaves two pieces on its anchor and origin, from its start to 6 before the drag at 50 and from 6 after it to its end ($(($pieces | ForEach-Object { Show-Stroke $_ }) -join ' | '))"
}
$cutReopen = Invoke-Flumen (Join-Path $Data 'ink-cut') (Save-Replay 'ink-cut-reopen' @() -quitAfter 300)
$want = ($c[-1].Strokes | Sort-Object Seq, Left | ForEach-Object { Show-Stroke $_ }) -join ' | '
$got = ($cutReopen.Snapshots[0].Strokes | Sort-Object Seq, Left | ForEach-Object { Show-Stroke $_ }) -join ' | '
Check ($got -eq $want -and @($cutReopen.Snapshots[0].Strokes).Count -eq 5) "a reopen restores the pieces on box text and the whole canvas line ($got)"

$reopened = Invoke-Flumen (Join-Path $Data 'ink-mixed') (Save-Replay 'ink-reopen' @() -quitAfter 300)
$want = ($undone.Strokes | ForEach-Object { Show-Stroke $_ }) -join ' | '
$got = ($reopened.Snapshots[0].Strokes | ForEach-Object { Show-Stroke $_ }) -join ' | '
Check ($got -eq $want -and @($reopened.Snapshots[0].Strokes).Count -eq 3) "a reopen restores every stroke on its anchor at the same place ($got)"


# The kill must land while the second move still waits in autosave, 100 ms,
# and the first move must be older than 150 ms by then. When this PC stalls
# past that, the scenario didn't happen, so it runs again.
$killSteps = @(Click 300 200; Text 'move me'; Key 'escape'; Drag @(400, 180) @(440, 180); Key 'escape'; Drag @(440, 180) @(440, 240))
$killReplay = Save-Replay 'kill-move' $killSteps -quitAfter 9000
$lastUp = $killSteps.Count - 1
function Invoke-KillMove([int]$attempt) {
    $dir = New-Data "kill-move-$attempt" 'blank'
    $p = Start-Flumen $dir $killReplay
    $upAt = $null; $killedAt = $null
    try {
        while ($null -eq $killedAt) {
            $read = $p.StandardOutput.ReadLineAsync()
            if (-not $read.Wait(60000) -or $null -eq $read.Result) { throw 'the replay stopped before its last move' }
            if ($read.Result -match "^replay step=$lastUp up unix-ms=(\d+)$") {
                $upAt = [long]$Matches[1]
                Stop-Process -Id $p.Id -Force
                $killedAt = [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds()
            }
        }
        $p.WaitForExit(5000) | Out-Null
    } finally {
        if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
    }
    @{ Dir = $dir; SinceLast = $killedAt - $upAt }
}
$kill = $null
for ($attempt = 1; $attempt -le 3; $attempt++) {
    $try = Invoke-KillMove $attempt
    "kill attempt ${attempt}: $($try.SinceLast) ms after the last move's release"
    if ($try.SinceLast -lt 100) { $kill = $try; break }
}
Check ($null -ne $kill) 'a kill landed inside the last move''s autosave window within three attempts'
if ($null -eq $kill) { $kill = $try }
$db = & "$examples\check_db.exe" $kill.Dir
Check ($LASTEXITCODE -eq 0 -and $db -eq 'integrity=ok foreign-key-problems=0 task-problems=0') "the killed app's database is clean ($db)"
$killBlocks = Canvas-Blocks (Get-Dump $kill.Dir)
$killedBox = if ($killBlocks.Count -ge 2 -and $killBlocks[0] -match '^box 0 (\S+),(\S+) 196$') { @((Read-Number $Matches[1]), (Read-Number $Matches[2])) } else { $null }
$atFirst = $killedBox -and (Near $killedBox[0] 300) -and (Near $killedBox[1] 147)
$atSecond = $killedBox -and (Near $killedBox[0] 300) -and (Near $killedBox[1] 207)
Check ($killBlocks[1] -eq 'p [] "move me"' -and ($atFirst -or $atSecond)) "it keeps the box's text and the first move, and the second at most the autosave window lost ($($killBlocks -join '; '), $(if ($atSecond) { 'second move kept' } else { 'second move lost' }))"

if ($Shots) {
    . "$PSScriptRoot\win.ps1"
    New-Item -ItemType Directory -Force $Shots | Out-Null
    foreach ($shot in @(@('100', $null), @('25', 16), @('400', -16), @('far-25', 16, 'far'), @('far-10', 26, 'far'))) {
        $dir = New-Data "shot-$($shot[0])" $(if ($shot[2]) { $shot[2] } else { 'seed' })
        $replay = Save-Replay "shot-$($shot[0])" $(if ($null -ne $shot[1]) { , @{ wheel = $shot[1]; ctrl = $true; over = @{ x = 160; y = 140 } } } else { @() }) -quitAfter 9000
        $p = Start-Flumen $dir $replay
        try {
            $h = Wait-Window -ProcessId $p.Id
            Start-Sleep -Milliseconds 3500
            Save-WindowShot $h (Join-Path $Shots "canvas-$($shot[0]).png")
        } finally {
            if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
        }
    }
    foreach ($shot in @(
            , @('typing', @(Click 300 200; Text 'Typing a new box'; Key 'enter'; Text '- a list item'), 'blank')
            , @('overlap', @(@{ wheel = 0 }), 'seed')
            , @('picked', @(Click 100 100; Text 'alpha beta'; Click 100 250; Text 'gamma delta'; Click 500 400; Text 'far away'; Key 'escape'; Drag @(40, 40) @(480, 320)), 'blank')
            , @('resizing', @(Click 300 200; Text $long; Key 'escape'; @{ down = @{ x = 620; y = 220 } }; @{ move = @{ x = 560; y = 220 } }; @{ move = @{ x = 480; y = 220 } }), 'blank')
            , @('ink', @(Key 'ctrl-d'; Key 'ctrl-d'), 'ink')
            , @('ink-typed', @(Write-At 0 0; Text 'A line above'; Key 'enter'), 'ink')
            , @('ink-picked', (@(Key 'ctrl-d') + $otherSteps + @(@{ action = 'editor::SelectLasso' }) + $lassoSteps), 'ink')
            , @('ink-deleted', @(Click 400 180; Key 'delete'), 'ink')
        )) {
        $dir = New-Data "shot-$($shot[0])" $shot[2]
        $replay = Save-Replay "shot-$($shot[0])" $shot[1] -gap 60 -quitAfter 9000
        $p = Start-Flumen $dir $replay
        try {
            $h = Wait-Window -ProcessId $p.Id
            Start-Sleep -Milliseconds (3500 + 60 * @($shot[1]).Count)
            Save-WindowShot $h (Join-Path $Shots "canvas-$($shot[0]).png")
        } finally {
            if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
        }
    }
    "screenshots: $Shots"
}

if ($script:failures -gt 0) { "check-canvas failed: $script:failures of $($script:passes + $script:failures) checks"; exit 1 }
"check-canvas passed: $script:passes checks"
