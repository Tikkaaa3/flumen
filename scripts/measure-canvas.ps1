# Measures panning and zooming a canvas, on a quiet PC only.
#   pwsh -File scripts/measure-canvas.ps1 [-Runs 5]
#   pwsh -File scripts/measure-canvas.ps1 -DryRun
#
# Timing mode sends real wheel turns, Ctrl+wheel turns, and Alt+F4 through
# win.ps1, so nobody may use the mouse or keyboard while it runs. Each run
# launches with the window active, never --no-activate, which caps an
# inactive window at about 30 frames a second. Runs interleave six cases
# on two seeded canvases:
#   sparse  200 boxes and 10,000 strokes of 12 points over about 20 screens
#   dense   2,000 strokes in one screen at 100%
# and on each, three moves:
#   pan     the wheel at 100%, back and forth over the strokes
#   zoom-fast Ctrl+wheel notches -FastZoomGapMs (4 ms) apart for frame intervals
#   zoom    Ctrl+wheel a notch at a time, -ZoomGapMs (300 ms) apart for fill-in
#           Both sweep from 100% in to
#           400%, out to the first step above 10%, and in to 400% again
# Each launch prints its --report-latency and --report-ink lines when it
# quits. scroll-gap-ms is the frame interval while the wheel pans, which is
# what test app C measured, and scroll-frame-ms the editor's own work in
# those frames. later-frame-ms is CPU work after the opening frame;
# zoom-gap-ms on the fast sweep judges the 16 ms rule; zoom-frame-ms is CPU.
# fill-ms runs from each change of the view to the first frame that
# painted everything in view, over every view that settled, and
# canvas-fill counts those views and the ones that filled in. canvas-paint
# says which drawing each run of frames used.
#
# -DryRun sends no input. It seeds both canvases, then launches each case
# with --no-activate and a replay of the same pans and zooms, the zoom
# pausing at 400%, 100%, 25%, and 10% on the way out and back, and checks
# that every report line appears, that each paused view draws as
# docs/architecture.md says, and that every view that settled filled in. Its frame
# numbers are throttled by --no-activate and are not a measurement.
param(
    [int]$Runs = 5,
    [int]$GapMs = 4,
    [int]$ZoomGapMs = 300,
    [int]$FastZoomGapMs = 4,
    [switch]$DryRun,
    [string]$Data = (Join-Path ([IO.Path]::GetTempPath()) 'flumen-measure-canvas')
)

$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)
. "$PSScriptRoot\win.ps1"
$invariant = [Globalization.CultureInfo]::InvariantCulture
$utf8 = [Text.UTF8Encoding]::new($false)

cargo build --release -q -p flumen -p flumen-store --bins --examples
if ($LASTEXITCODE -ne 0) { throw 'build failed' }
$exe = (Resolve-Path 'target\release\flumen.exe').Path
$seedExe = (Resolve-Path 'target\release\examples\seed.exe').Path

Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $Data | Out-Null
$seeds = @{}
foreach ($seed in @(@('sparse', @('--canvas', '200', '--strokes', '10000')), @('dense', @('--canvas-dense', '2000')))) {
    $dir = Join-Path $Data "seed-$($seed[0])"
    $out = & $seedExe $dir @($seed[1])
    if ($LASTEXITCODE -ne 0) { throw "seeding $($seed[0]) failed" }
    "seed $($seed[0]): $out"
    $seeds[$seed[0]] = $dir
}

# The moves, as runs of wheel notches: positive pans or zooms out, and
# `pause` marks a view the dry run waits on. A pan stays over the strokes:
# the sparse canvas is about 3,000 units tall, 38 notches at 100%, and the
# dense one fits in one screen.
$pans = @{
    sparse = @(1..8 | ForEach-Object { @{ notches = 30 }, @{ notches = -30 } })
    dense  = @(1..20 | ForEach-Object { @{ notches = 2 }, @{ notches = -2 } })
}
$zoom = @(
    @{ notches = -16; pause = 4 }
    @{ notches = 16; pause = 1 }
    @{ notches = 16; pause = 0.25 }
    @{ notches = 10; pause = [Math]::Pow(2, -26 / 8) }
    @{ notches = -10; pause = 0.25 }
    @{ notches = -16; pause = 1 }
    @{ notches = -16; pause = 4 }
)
$zoomed = 0; $zoom | ForEach-Object { $zoomed += [Math]::Abs($_.notches) }

function Read-Lines([string]$text) {
    $lines = @($text -split "`r?`n" | Where-Object { $_ })
    $stats = @{}
    foreach ($line in $lines) {
        if ($line -match '^(\S+-ms) n=(\d+) p50=([\d.]+) p95=([\d.]+) max=([\d.]+)$') {
            $stats[$Matches[1]] = [pscustomobject]@{
                N = [int]$Matches[2]; P50 = [double]::Parse($Matches[3], $invariant)
                P95 = [double]::Parse($Matches[4], $invariant); Max = [double]::Parse($Matches[5], $invariant)
            }
        }
    }
    $paints = @(foreach ($line in $lines) {
            if ($line -match '^canvas-paint zoom=([\d.]+) frames=(\d+) deferred=(\d+) ink=(\S+) text=(\w+) in-view=(\d+) painted=(\d+) dots=(\d+) full-vertices=(\d+) vertices=(\d+) filled=(\w+) view=([-\d.]+),([-\d.]+),([-\d.]+),([-\d.]+)$') {
                [pscustomobject]@{
                    Zoom = [double]::Parse($Matches[1], $invariant); Frames = [int]$Matches[2]; Deferred = [int]$Matches[3]
                    Ink = $Matches[4]; Text = $Matches[5]; InView = [int]$Matches[6]; Painted = [int]$Matches[7]
                    View = @(12..15 | ForEach-Object { [double]::Parse($Matches[$_], $invariant) }); Dots = [int]$Matches[8]; Vertices = [int]$Matches[10]; Filled = $Matches[11] -eq 'yes'; Line = $line
                }
            }
        })
    $fill = @($lines | Where-Object { $_ -like 'canvas-fill *' })[0]
    [pscustomobject]@{
        Lines = $lines; Stats = $stats; Paints = $paints
        ZoomSteps = @($lines | Where-Object { $_ -match '^zoom-steps values=' } | ForEach-Object { ($_ -replace '^zoom-steps values=', '') -split ',' } | ForEach-Object { [double]::Parse($_, $invariant) })
        Views = if ($fill -match 'views=(\d+)') { [int]$Matches[1] } else { -1 }
        Filled = if ($fill -match 'filled=(\d+)') { [int]$Matches[1] } else { -1 }
        Steps = @($lines | Where-Object { $_ -like 'replay step=*' }).Count
    }
}

function Start-Flumen([string]$name, [string[]]$extra) {
    $dir = Join-Path $Data "run-$name"
    Remove-Item -Recurse -Force $dir -ErrorAction SilentlyContinue
    Copy-Item -Recurse $seeds[$name] $dir
    $psi = [Diagnostics.ProcessStartInfo]::new($exe)
    foreach ($a in @('--no-companion', '--data-dir', $dir, '--report-latency', '--report-ink') + $extra) { $psi.ArgumentList.Add($a) }
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.UseShellExecute = $false
    $p = [Diagnostics.Process]::Start($psi)
    [pscustomobject]@{ Process = $p; Out = $p.StandardOutput.ReadToEndAsync(); Err = $p.StandardError.ReadToEndAsync() }
}

function Stop-Flumen($run, [int]$timeoutMs) {
    try {
        if (-not $run.Process.WaitForExit($timeoutMs)) { throw 'flumen did not quit' }
    } finally {
        if (-not $run.Process.HasExited) { Stop-Process -Id $run.Process.Id -Force }
    }
    if ($run.Err.Result.Trim()) { throw "flumen complained: $($run.Err.Result)" }
    Read-Lines $run.Out.Result
}

$failures = 0
function Check([bool]$ok, [string]$what) {
    if ($ok) { "PASS $what" } else { "FAIL $what"; $script:failures++ }
}

# Resolve the seeded anchors once, outside the timed process. Count intersections
# independently of the culling/painting counters, using each reported viewport.
$fixture = @{}
foreach ($name in 'sparse', 'dense') {
    $path = Join-Path $Data "fixture-$name.json"
    [IO.File]::WriteAllText($path, '[{"at":2000,"quit":true}]', $utf8)
    $run = Start-Flumen $name @('--no-activate', '--report-canvas', '--replay', $path)
    $report = Stop-Flumen $run 30000
    $widths = @{}
    $dump = & (Join-Path (Split-Path $seedExe) 'dump.exe') $seeds[$name] 2>$null
    foreach ($line in $dump) {
        if ($line -match '^stroke (\d+) .* (fine|medium|bold) ') {
            $widths[[int]$Matches[1]] = @{ fine = 0.75; medium = 1.5; bold = 3.0 }[$Matches[2]]
        }
    }
    $bounds = @{}
    foreach ($line in $report.Lines) {
        if ($line -match '^canvas-stroke seq=(\d+) .* bounds=([-\d.]+),([-\d.]+),([-\d.]+),([-\d.]+)$') {
            $id = [int]$Matches[1]; $w = $widths[$id]
            if ($null -eq $w) { throw "missing fixture width for $name stroke $id" }
            $bounds[$id] = @(([double]::Parse($Matches[2], $invariant) - $w), ([double]::Parse($Matches[3], $invariant) - $w), ([double]::Parse($Matches[4], $invariant) + $w), ([double]::Parse($Matches[5], $invariant) + $w))
        }
    }
    $total = if ($name -eq 'sparse') { 10000 } else { 2000 }
    if ($bounds.Count -ne $total) { throw "missing fixture strokes for $name ($($bounds.Count) of $total)" }
    $fixture[$name] = @($bounds.Values)
}

function Assert-Report([string]$name, [string]$move, $report) {
    $required = @('editor-frame-ms', 'later-frame-ms', 'prepare-ms', 'ink-ms', 'paint-ms', 'fill-ms')
    $required += if ($move -eq 'pan') { @('scroll-frame-ms', 'scroll-gap-ms') } else { @('zoom-frame-ms', 'zoom-gap-ms') }
    foreach ($line in $required) {
        if (-not $report.Stats.ContainsKey($line) -or $report.Stats[$line].N -le 0) { throw "$name $move missing $line samples" }
    }
    if ($report.Views -lt 1 -or $report.Filled -lt 0 -or -not $report.Paints.Count) { throw "$name $move missing canvas-fill or canvas-paint" }
    foreach ($paint in $report.Paints) {
        $v = $paint.View
        $expected = 0
        foreach ($b in $fixture[$name]) { if ($b[0] -le $v[2] -and $b[2] -ge $v[0] -and $b[1] -le $v[3] -and $b[3] -ge $v[1]) { $expected++ } }
        if ($paint.InView -ne $expected -or ($paint.Filled -and $paint.Painted -ne $expected) -or $paint.Painted -gt $expected) {
            throw "$name $move expected $expected fixture strokes: $($paint.Line)"
        }
    }
    if ($move -eq 'zoom-fast' -and -not $DryRun) {
        # Real notches 4 ms apart reach the window merged: one wheel event
        # carries several, and at a turn the last notches out and the first
        # back in can cancel, so a turn can fall a few notches short. The
        # sweep must still come within four notches of 400% (280%), go
        # below 20%, and come within four notches of 400% again, in that
        # order, over at least a quarter as many events as notches.
        $legs = 0
        foreach ($z in $report.ZoomSteps) {
            $want = if ($legs % 2 -eq 0) { $z -ge 2.8 } else { $z -lt 0.2 }
            if ($legs -lt 3 -and $want) { $legs++ }
        }
        if ($legs -lt 3 -or $report.ZoomSteps.Count -lt $zoomed / 4) {
            throw "$name $move zoom never went near 400%, below 20%, and near 400% again ($($report.ZoomSteps.Count) events for $zoomed notches, $legs of 3 legs)"
        }
    } elseif ($move -ne 'pan') {
        if ($report.ZoomSteps.Count -lt $zoomed) { throw "$name $move missing zoom notch reports ($($report.ZoomSteps.Count) of $zoomed)" }
        if ($move -eq 'zoom' -and $report.Stats['zoom-frame-ms'].N -lt $zoomed / 2) { throw "$name slow zoom missing notch frames" }
        foreach ($at in ($zoom | ForEach-Object { $_.pause } | Sort-Object -Unique)) {
            if (-not @($report.ZoomSteps | Where-Object { [Math]::Abs($_ - $at) -lt 0.0005 }).Count) { throw "$name $move never painted required zoom $at" }
        }
    }
    "PASS $name $move report coverage and fixture-derived visible ink counts"
}

if ($DryRun) {
    # The replay's points are view pixels, over the strokes of both canvases
    # at 100%. Each notch is its own step, 60 ms apart, and a paused view
    # waits 2.5 s, long enough to fill in at 30 frames a second.
    $over = @{ x = 400; y = 300 }
    function Save-Replay([string]$name, [object[]]$moves, [bool]$ctrl, [switch]$Fast) {
        $t = 0
        $steps = [Collections.Generic.List[object]]::new()
        foreach ($run in $moves) {
            $one = [Math]::Sign($run.notches)
            for ($k = 0; $k -lt [Math]::Abs($run.notches); $k++) {
                $step = @{ at = $t; wheel = $one }
                if ($ctrl) { $step.ctrl = $true; $step.over = $over }
                $steps.Add($step)
                $t += if ($Fast) { $FastZoomGapMs } else { 60 }
            }
            if ($run.pause -and -not $Fast) { $t += 2500 }
        }
        $steps.Add(@{ at = $t + 1500; quit = $true })
        $path = Join-Path $Data "$name.json"
        [IO.File]::WriteAllText($path, (ConvertTo-Json -InputObject $steps.ToArray() -Depth 4 -Compress), $utf8)
        [pscustomobject]@{ Path = $path; Count = $steps.Count }
    }
    foreach ($name in 'sparse', 'dense') {
        $strokes = if ($name -eq 'sparse') { 10000 } else { 2000 }
        $replay = Save-Replay "pan-$name" $pans[$name] $false
        $report = Stop-Flumen (Start-Flumen $name @('--no-activate', '--replay', $replay.Path)) 300000
        Assert-Report $name pan $report
        $report.Lines | Where-Object { $_ -like '*-ms *' -or $_ -like 'canvas-*' } | ForEach-Object { "  $name pan $_" }
        Check ($report.Steps -eq $replay.Count) "$name pan ran all $($replay.Count) replay steps ($($report.Steps))"
        $missing = @('editor-frame-ms', 'later-frame-ms', 'scroll-frame-ms', 'scroll-gap-ms', 'prepare-ms', 'ink-ms', 'paint-ms' | Where-Object { -not $report.Stats.ContainsKey($_) })
        Check ($missing.Count -eq 0) "$name pan prints every frame line ($(if ($missing) { "missing $($missing -join ', ')" } else { 'none missing' }))"
        Check ($report.Stats['scroll-frame-ms'].N -ge $replay.Count / 2 -and -not $report.Stats.ContainsKey('zoom-frame-ms')) "$name pan's wheel frames count as pans, not zooms (scroll-frame-ms n=$($report.Stats['scroll-frame-ms'].N))"
        $last = $report.Paints[-1]
        Check ($last -and $last.Zoom -eq 1 -and $last.Filled) "$name pan ends filled in at 100% ($($last.Line))"
        $replay = Save-Replay "zoom-$name" $zoom $true
        $report = Stop-Flumen (Start-Flumen $name @('--no-activate', '--replay', $replay.Path)) 300000
        Assert-Report $name zoom $report
        $report.Lines | Where-Object { $_ -like '*-ms *' -or $_ -like 'canvas-fill *' } | ForEach-Object { "  $name zoom $_" }
        Check ($report.Steps -eq $replay.Count) "$name zoom ran all $($replay.Count) replay steps ($($report.Steps))"
        $missing = @('editor-frame-ms', 'later-frame-ms', 'zoom-frame-ms', 'zoom-gap-ms', 'fill-ms' | Where-Object { -not $report.Stats.ContainsKey($_) })
        Check ($missing.Count -eq 0) "$name zoom prints every frame line and fill-ms ($(if ($missing) { "missing $($missing -join ', ')" } else { 'none missing' }))"
        Check ($report.Stats['zoom-frame-ms'].N -ge $zoomed / 2) "$name zoom drew a frame for its notches (zoom-frame-ms n=$($report.Stats['zoom-frame-ms'].N) for $zoomed notches)"
        Check ($report.Views -ge $zoom.Count -and $report.Filled -eq $report.Views) "every $name view that settled filled in ($($report.Filled) of $($report.Views))"
        foreach ($at in ($zoom | ForEach-Object { $_.pause } | Sort-Object -Unique)) {
            $groups = @($report.Paints | Where-Object { [Math]::Abs($_.Zoom - $at) -lt 0.0005 })
            $want = if ($name -eq 'sparse') {
                switch ($at) {
                    4 { @{ Ink = 'full'; Text = 'glyphs'; Dots = 'none' } }
                    1 { @{ Ink = 'full'; Text = 'glyphs'; Dots = 'none' } }
                    0.25 { @{ Ink = 'coarse'; Text = 'bars'; Dots = 'some' } }
                    default { @{ Ink = 'coarse'; Text = 'bars'; Dots = 'all' } }
                }
            } else {
                switch ($at) {
                    4 { @{ Ink = 'full'; Text = 'glyphs'; Dots = 'none' } }
                    1 { @{ Ink = 'coarse'; Text = 'glyphs'; Dots = 'none' } }
                    0.25 { @{ Ink = 'coarse'; Text = 'bars'; Dots = 'all' } }
                    default { @{ Ink = 'coarse'; Text = 'bars'; Dots = 'all' } }
                }
            }
            $ok = $groups.Count -ge 1
            foreach ($r in $groups) {
                $dots = if ($r.Dots -eq 0) { 'none' } elseif ($r.Dots -eq $r.InView) { 'all' } else { 'some' }
                $ok = $ok -and $r.Ink -like "$($want.Ink)*" -and $r.Text -eq $want.Text -and $dots -eq $want.Dots -and ($at -ge 0.4 -or $r.Vertices + 6 * $r.Dots -le 60000)
            }
            # The zoom also passes through these views without pausing, and
            # leaves the opening view before it fills, so only the paused
            # runs of frames must fill in.
            $filled = @($groups | Where-Object { $_.Filled }).Count -ge 1
            $inView = if ($at -lt 0.2) { @($groups | Where-Object { $_.InView -lt $strokes / 2 }).Count -eq 0 } else { $true }
            Check ($ok -and $filled -and $inView) "$name at $([Math]::Round($at * 100, 1))% draws $($want.Ink) ink, $($want.Text), $($want.Dots) dots, within 60,000 vertices if below 40%, and fills in$(if ($at -lt 0.2) { ", with most of its $strokes strokes in view" }) ($(($groups | ForEach-Object { $_.Line -replace '^canvas-paint ', '' }) -join ' | '))"
        }
        $replay = Save-Replay "zoom-fast-$name" $zoom $true -Fast
        $report = Stop-Flumen (Start-Flumen $name @('--no-activate', '--replay', $replay.Path)) 300000
        $report.Lines | Where-Object { $_ -like 'zoom-*' -or $_ -like 'later-frame-ms *' } | ForEach-Object { "  $name fast $_" }
        Assert-Report $name zoom-fast $report
        Check ($report.Steps -eq $replay.Count) "$name fast zoom ran every replay step"
        Check ($report.Stats['zoom-gap-ms'].N -gt 0) "$name fast zoom prints whole-frame zoom-gap-ms samples"
        "$name zoom-frame verdict judges zoom-gap-ms max < 16 ms (dry run: not measured)"
        "$name fill-in verdict judges slow-sweep fill-ms max <= 250 ms and zero unfilled settled views (dry run: not measured)"
    }
    if ($failures) { "measure-canvas dry run failed: $failures"; exit 1 }
    'measure-canvas dry run passed (frame numbers above are throttled by --no-activate and are not a measurement)'
    exit 0
}

# The point the wheel turns over: inside the canvas, right of the sidebar
# and above the zoom strip, over the strokes of both canvases at 100%.
function Get-WheelPoint($h) {
    $client = [FlumenWin]::ClientRect($h)
    @([int]($client[2] * 0.5), [int]($client[3] * 0.45))
}

function Invoke-Case([string]$name, [string]$move) {
    $run = Start-Flumen $name @()
    try {
        $h = Wait-Window -ProcessId $run.Process.Id
        Start-Sleep -Milliseconds 2500
        $at = Get-WheelPoint $h
        if ($move -eq 'pan') {
            Send-WheelSweep $h $at[0] $at[1] @($pans[$name] | ForEach-Object { $_.notches }) $GapMs
        } elseif ($move -eq 'zoom-fast') {
            Send-WheelSweep $h $at[0] $at[1] @($zoom | ForEach-Object { $_.notches }) $FastZoomGapMs -Ctrl
        } else {
            foreach ($r in $zoom) {
                Send-WheelRun $h $at[0] $at[1] $r.notches $ZoomGapMs -Ctrl
            }
        }
        Start-Sleep -Milliseconds 500
        Send-Key $h 'Alt+F4'
    } catch {
        Stop-Process -Id $run.Process.Id -Force -ErrorAction SilentlyContinue
        throw
    }
    Stop-Flumen $run 15000
}

$cases = @('sparse pan', 'dense pan', 'sparse zoom-fast', 'dense zoom-fast', 'sparse zoom', 'dense zoom')
$results = @{}
foreach ($case in $cases) { $results[$case] = @() }
$show = { param($s) if ($s) { '{0:N2} / {1:N2} / {2:N2} (n={3})' -f $s.P50, $s.P95, $s.Max, $s.N } else { '-' } }
for ($r = 1; $r -le $Runs; $r++) {
    foreach ($case in $cases) {
        $name, $move = $case -split ' '
        $report = Invoke-Case $name $move
        Assert-Report $name $move $report
        $results[$case] += $report
        $s = $report.Stats
        if ($move -eq 'pan') {
            "run $r $case scroll-gap $(& $show $s['scroll-gap-ms']) | scroll-frame $(& $show $s['scroll-frame-ms']) | fill $(& $show $s['fill-ms'])"
        } else {
            "run $r $case zoom-gap $(& $show $s['zoom-gap-ms']) | later-frame CPU $(& $show $s['later-frame-ms']) | zoom-frame $(& $show $s['zoom-frame-ms']) | fill $(& $show $s['fill-ms']) | views filled $($report.Filled) of $($report.Views)"
        }
        # Where the worst intervals fell, and any view that never filled.
        $report.Lines | Where-Object { $_ -like '*-gap-worst *' -or $_ -like 'canvas-unfilled *' } | ForEach-Object { "  $_" }
    }
}

function Get-Median([double[]]$values) {
    $sorted = @($values | Sort-Object)
    $sorted[[int][Math]::Floor(($sorted.Count - 1) / 2)]
}
function Summarize([string]$case, [string]$line) {
    $stats = @($results[$case] | ForEach-Object { $_.Stats[$line] } | Where-Object { $_ })
    if (-not $stats.Count) { return $null }
    [pscustomobject]@{
        P50 = Get-Median ($stats | ForEach-Object { $_.P50 }); P95 = Get-Median ($stats | ForEach-Object { $_.P95 })
        Max = ($stats | Measure-Object -Property Max -Maximum).Maximum
        Range = '{0:N2} to {1:N2}' -f ($stats | Measure-Object -Property P50 -Minimum).Minimum, ($stats | Measure-Object -Property P50 -Maximum).Maximum
    }
}
''
"medians over $Runs runs (p50 / p95, max over all runs)"
foreach ($case in $cases) {
    foreach ($line in 'editor-frame-ms', 'later-frame-ms', 'scroll-frame-ms', 'scroll-gap-ms', 'zoom-frame-ms', 'zoom-gap-ms', 'prepare-ms', 'ink-ms', 'paint-ms', 'fill-ms') {
        $m = Summarize $case $line
        if ($m) { '{0,-12} {1,-16} p50 {2:N2} (runs {3})  p95 {4:N2}  max {5:N2}' -f $case, $line, $m.P50, $m.Range, $m.P95, $m.Max }
    }
}
''
'against the baselines in docs/architecture.md (test app C culled: frame interval 6.93 ms p50, 9.30 ms p95, for the sparse pan; the dense pan, and zoom: every frame after the opening one under 16 ms; every view fills in within 250 ms)'
foreach ($name in 'sparse', 'dense') {
    $pan = Summarize "$name pan" 'scroll-gap-ms'
    if ($name -eq 'dense') {
        # Agreed on 2026-11-09: 2,000 strokes in one screen at 100% keep
        # their shape, so the dense pan is held to the dense sheet's rule.
        "dense pan whole frames (scroll-gap-ms max over unbroken sweeps): $('{0:N2}' -f $pan.Max) ms $(if ($pan.Max -lt 16) { 'meets' } else { 'misses' }) 16; p50 $('{0:N2}' -f $pan.P50), p95 $('{0:N2}' -f $pan.P95) for the record"
    } else {
        "$name pan scroll-gap p50 $('{0:N2}' -f $pan.P50) ms $(if ($pan.P50 -le 6.93) { 'meets' } else { 'misses' }) 6.93 (a 144 Hz frame is 6.94); p95 $('{0:N2}' -f $pan.P95) ms $(if ($pan.P95 -le 9.30) { 'meets' } else { 'misses' }) 9.30"
    }
    $later = Summarize "$name zoom-fast" 'zoom-gap-ms'
    "$name zoom-frame verdict judges fast-sweep zoom-gap-ms max after the opening frame: $('{0:N2}' -f $later.Max) ms $(if ($later.Max -lt 16) { 'meets' } else { 'misses' }) 16"
    $fill = @("$name pan", "$name zoom" | ForEach-Object { $results[$_] } | ForEach-Object { $_.Stats['fill-ms'] } | Where-Object { $_ } | ForEach-Object { $_.Max } | Measure-Object -Maximum).Maximum
    $unfilled = 0; foreach ($rep in @("$name pan", "$name zoom" | ForEach-Object { $results[$_] })) { $unfilled += $rep.Views - $rep.Filled }
    "$name fill-in verdict judges slow-sweep fill-ms max (and pan): slowest view $('{0:N2}' -f $fill) ms, $unfilled settled views never filled $(if ($fill -le 250 -and $unfilled -eq 0) { 'meets' } else { 'misses' }) 250"
}
