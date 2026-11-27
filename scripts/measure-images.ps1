# Measures a Space of images: scrolling it on Pages top to bottom and back,
# and panning its canvas round its edge (down the first column, across the
# last row, up the last column, and back along the first row), against the
# seeded 20-page document scrolled the same way on the same build.
#   pwsh -File scripts/measure-images.ps1 [-Runs 3] [-Images 50]
#   pwsh -File scripts/measure-images.ps1 -RealWheel [-Runs 3]
#   pwsh -File scripts/measure-images.ps1 -DryRun
#   pwsh -File scripts/measure-images.ps1 -Bin <folder> -Only document
#
# Two modes. The default replays the wheel; -RealWheel sends it for real.
# Judge the 16 ms rule only with -RealWheel.
#
# Default (replay) mode:
# The wheel turns come from --replay, one notch every -GapMs, so nothing
# goes through Windows and the real mouse reaches no handler. A replay step
# waits on a timer that Windows fires every 15.6 ms, so the turns come at
# most 64 a second whatever -GapMs says. At 144 Hz a frame that keeps up
# then follows each turn two or three vsyncs after the last, 13.9 or
# 20.8 ms, and scroll-gap-ms can't go below that. A gap well past 21 ms is
# a frame that did not keep up. Each launch
# still opens its window active, never with --no-activate, which caps an
# inactive window at about 30 frames a second, so a run takes the
# foreground. A click in another window during a run takes it back and
# spoils the numbers. The script reads the foreground before and after each
# scroll and says when the window did not have it.
#
# -RealWheel mode launches flumen.exe on the seeded folder with the Space
# already open, with no --replay and no --no-activate, and turns the real
# wheel through scripts/win.ps1 (Send-WheelSweep, one notch every -GapMs, 4
# by default as measure-ink.ps1 does, with no pause between the way down and
# the way back, so no frame interval spans one). It then closes with Alt+F4
# and reads the report. Windows timers don't pace it, so a frame can follow
# each turn at the display's own rate, which is what the 16 ms rule is
# about. It needs:
#   a quiet PC, with nobody touching the mouse or keyboard for about a
#   minute per run (a case launches, settles 4 s, scrolls, and quits, so
#   allow 3 cases x -Runs x about 20 s, plus the build);
#   an active window, so nothing else may take the foreground. win.ps1
#   moves the mouse and refuses to send a turn unless Flumen is foreground
#   and under the mouse. When it refuses, the run closes the window and
#   prints a partial report, flagged, and the script stops. A run that did
#   not keep the foreground never counts toward the verdict.
# Limits: win.ps1 can't hold Shift, so board is panned down and back only,
# not across; the replay mode still covers the horizontal pans. 4 ms is
# faster than a hand turns a wheel, so frames cover several turns each, and
# the verdict is about frames that keep up with a fast wheel. The "Images"
# Space opens by a replay in a separate --no-activate launch first, on the
# folder the real launch then reopens. The frame interval still depends on
# the display's refresh rate and on what else the PC is doing, so read the
# CPU load printed with each run.
#
# Cases, all from one build:
#   images    seed --images <n>, the "Images" Space on Pages
#   board     the same seed's "Image board" canvas
#   document  seed --document 20, 200 blocks of text on 32 sheets
# Each run of a case launches once and prints its --report-latency lines at
# quit. scroll-gap-ms is the interval between two frames in a row that each
# followed a wheel turn, so the opening frame is never in it, and the rule
# is its max under 16 ms. scroll-frame-ms is the editor's own CPU in those
# frames. paint-images-ms is the time a frame spent painting its images,
# image-decode-ms each decode on the background executor, and image-uploads
# max-per-frame the most images any frame painted for the first time. The
# working set is read from the process once the Space has opened and
# settled, and again after the scroll.
#
# Before the timed runs, one launch per case with --no-activate reads how
# tall the Space is, so each scroll reaches the end with few turns past it.
# -DryRun stops after those and one replay of each scroll with
# --no-activate, and checks that each scroll reached its far end and came
# back. Its frame numbers are throttled and mean nothing.
#
# -Bin runs another build instead of building this tree: a folder that
# holds flumen.exe and examples\seed.exe, such as an older commit's release
# folder. Its own seed writes the data, so that build can open it. -Only
# picks which cases run.
param(
    [int]$Runs = 3,
    [int]$Images = 50,
    [int]$GapMs = 4,
    [switch]$DryRun,
    [switch]$RealWheel,
    [string]$Bin,
    [string[]]$Only = @('images', 'board', 'document'),
    [string]$Data = (Join-Path ([IO.Path]::GetTempPath()) "flumen-measure-images-$PID")
)

$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)
. "$PSScriptRoot\win.ps1"
$invariant = [Globalization.CultureInfo]::InvariantCulture
$utf8 = [Text.UTF8Encoding]::new($false)

if (-not $Bin) {
    cargo build --release -q -p flumen -p flumen-store --bins --examples
    if ($LASTEXITCODE -ne 0) { throw 'build failed' }
    $Bin = 'target\release'
}
$exe = (Resolve-Path (Join-Path $Bin 'flumen.exe')).Path
$seedExe = (Resolve-Path (Join-Path $Bin 'examples\seed.exe')).Path
# pwsh -File passes `-Only a,b` as one string.
$Only = @($Only -split ',')

Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $Data | Out-Null
$imagesSeed = Join-Path $Data 'seed-images'
if ($Only -contains 'images' -or $Only -contains 'board') {
    "seed images: $(& $seedExe $imagesSeed --images $Images)"
    if ($LASTEXITCODE -ne 0) { throw 'seed --images failed' }
}
$documentSeed = Join-Path $Data 'seed-document'
"seed document: $(& $seedExe $documentSeed --document 20)"
if ($LASTEXITCODE -ne 0) { throw 'seed --document failed' }

# The seed leaves "Image board" open, so "Images" is the list's second row.
$openImages = @(
    @{ key = 'ctrl-2' }
    @{ wait = 'space-row'; nth = 1 }
    @{ click = 'space-row'; nth = 1; clicks = 1 }
    @{ wait = 'space-trash'; nth = 0 }
)
$cases = [ordered]@{
    images   = [pscustomobject]@{ Seed = $imagesSeed; Open = $openImages; Canvas = $false; Prep = $openImages }
    board    = [pscustomobject]@{ Seed = $imagesSeed; Open = @(@{ wait = 'space-trash'; nth = 0 }); Canvas = $true; Prep = @() }
    document = [pscustomobject]@{ Seed = $documentSeed; Open = @(@{ wait = 'space-trash'; nth = 0 }); Canvas = $false; Prep = @() }
}
foreach ($name in @($cases.Keys)) { if ($Only -notcontains $name) { $cases.Remove($name) } }
# A wheel notch is 3 lines of 26 px.
$notchPx = 78

function Read-Number([string]$s) { [double]::Parse($s, $invariant) }

function Read-Lines([string[]]$lines) {
    $stats = @{}
    foreach ($line in $lines) {
        if ($line -match '^(\S+-ms) n=(\d+) p50=([\d.]+) p95=([\d.]+) max=([\d.]+)$') {
            $stats[$Matches[1]] = [pscustomobject]@{ N = [int]$Matches[2]; P50 = Read-Number $Matches[3]; P95 = Read-Number $Matches[4]; Max = Read-Number $Matches[5] }
        }
    }
    $pages = @($lines | Where-Object { $_ -match '^pages count=' })
    $views = @($lines | ForEach-Object { if ($_ -match '^canvas snapshot=\d+ view=(-?[\d.]+),(-?[\d.]+) zoom=([\d.]+) size=([\d.]+),([\d.]+) ') { , @((Read-Number $Matches[1]), (Read-Number $Matches[2]), (Read-Number $Matches[4]), (Read-Number $Matches[5])) } })
    $boxes = @($lines | ForEach-Object { if ($_ -match '^canvas-box seq=\d+ id=\S+ origin=(-?[\d.]+),(-?[\d.]+) width=([\d.]+) height=([\d.]+) ') { , @((Read-Number $Matches[1]), (Read-Number $Matches[2]), (Read-Number $Matches[3]), (Read-Number $Matches[4])) } })
    $uploads = @($lines | Where-Object { $_ -match '^image-uploads ' })[0]
    $decodes = @($lines | Where-Object { $_ -match '^image-decodes ' })[0]
    [pscustomobject]@{
        Lines = $lines; Stats = $stats
        Count = if ($pages.Count -and $pages[-1] -match 'pages count=(\d+)') { [int]$Matches[1] } else { 0 }
        Zoom = if ($pages.Count -and $pages[-1] -match ' zoom=([\d.]+)') { Read-Number $Matches[1] } else { 0 }
        ViewPages = @($pages | ForEach-Object { if ($_ -match ' view-page=(\d+)') { [int]$Matches[1] } })
        Views = $views; Boxes = $boxes
        UploadFrames = if ($uploads -match 'frames=(\d+)') { [int]$Matches[1] } else { -1 }
        UploadsMost = if ($uploads -match 'max-per-frame=(\d+)') { [int]$Matches[1] } else { -1 }
        Decodes = if ($decodes -match 'n=(\d+)') { [int]$Matches[1] } else { -1 }
        OnMain = if ($decodes -match 'on-main=(\d+)') { [int]$Matches[1] } else { -1 }
        Worst = @($lines | Where-Object { $_ -like 'scroll-gap-worst *' })[0]
        Steps = @($lines | Where-Object { $_ -like 'replay step=*' }).Count
        StepMs = @($lines | ForEach-Object { if ($_ -match '^replay step=\d+ .*unix-ms=(\d+)') { [long]$Matches[1] } })
    }
}

# Steps $GapMs apart after the opening ones, with $pauseMs before the
# first turn and after the last.
function Save-Replay([string]$name, [object[]]$open, [object[]]$turns, [int]$pauseMs) {
    $t = 0
    $steps = foreach ($s in $open) { $c = $s.Clone(); $c.at = $t; $t += 150; $c }
    $t += $pauseMs
    $steps = @($steps) + @(foreach ($s in $turns) { $c = $s.Clone(); $c.at = $t; $t += $GapMs; $c })
    $steps += @{ at = $t + $pauseMs; quit = $true }
    $path = Join-Path $Data "$name.json"
    [IO.File]::WriteAllText($path, (ConvertTo-Json -InputObject @($steps) -Depth 6 -Compress), $utf8)
    $path
}

# Launches a case on a fresh copy of its seed and reads stdout as it comes.
# $at maps a count of replay step lines to a script block that runs once
# that many steps have run, while the app keeps going.
# -Keep launches on the folder as the last launch left it.
function Invoke-Case([string]$name, [string]$replay, [string[]]$extra, [hashtable]$at = @{}, [switch]$Keep) {
    $case = $cases[$name]
    $dir = Join-Path $Data "run-$name"
    if (-not $Keep) {
        Remove-Item -Recurse -Force $dir -ErrorAction SilentlyContinue
        Copy-Item -Recurse $case.Seed $dir
    }
    $psi = [Diagnostics.ProcessStartInfo]::new($exe)
    foreach ($a in @('--no-companion', '--data-dir', $dir, '--replay', $replay) + $extra) { $psi.ArgumentList.Add($a) }
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.StandardOutputEncoding = $utf8
    $psi.UseShellExecute = $false
    $p = [Diagnostics.Process]::Start($psi)
    $stderr = $p.StandardError.ReadToEndAsync()
    $lines = [Collections.Generic.List[string]]::new()
    $ran = 0
    $notes = @{}
    try {
        $sw = [Diagnostics.Stopwatch]::StartNew()
        while ($null -ne ($line = $p.StandardOutput.ReadLine())) {
            $lines.Add($line)
            if ($line -like 'replay step=*') {
                $ran++
                if ($at.ContainsKey($ran)) { $notes[$ran] = & $at[$ran] $p }
            }
            if ($sw.Elapsed.TotalSeconds -gt 300) { throw "$name ran past 300 s" }
        }
        if (-not $p.WaitForExit(15000)) { throw "$name did not quit" }
    } finally {
        if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
    }
    if ($p.ExitCode -ne 0 -or $stderr.Result.Trim()) { throw "$name exited $($p.ExitCode): $($stderr.Result)" }
    $report = Read-Lines $lines.ToArray()
    $report | Add-Member -NotePropertyMembers @{ Notes = $notes }
    $report
}

function Read-Process([int]$waitMs) {
    $wait = $waitMs
    { param($p) Start-Sleep -Milliseconds $wait; $p.Refresh(); [pscustomobject]@{
            WorkingMb = $p.WorkingSet64 / 1MB; PrivateMb = $p.PrivateMemorySize64 / 1MB
            Foreground = @([FlumenWin]::WindowsOf([uint32]$p.Id)) -contains [FlumenWin]::GetForegroundWindow()
        } }.GetNewClosure()
}

$plans = [ordered]@{}
foreach ($name in $cases.Keys) {
    $case = $cases[$name]
    $flag = if ($case.Canvas) { '--report-canvas' } else { '--report-pages' }
    $probe = Invoke-Case $name (Save-Replay "probe-$name" $case.Open @() 2500) @('--no-activate', $flag)
    if ($case.Canvas) {
        $view = $probe.Views[-1]
        $bottom = ($probe.Boxes | ForEach-Object { $_[1] + $_[3] } | Measure-Object -Maximum).Maximum
        $right = ($probe.Boxes | ForEach-Object { $_[0] + $_[2] } | Measure-Object -Maximum).Maximum
        $down = [int][Math]::Ceiling(($bottom + 40 - $view[1] - $view[3]) / $notchPx)
        $across = [int][Math]::Ceiling(($right + 40 - $view[0] - $view[2]) / $notchPx)
        $turns = @(1..$down | ForEach-Object { @{ wheel = 1 } }) + @(1..$across | ForEach-Object { @{ wheel = 1; shift = $true } }) +
            @(1..$down | ForEach-Object { @{ wheel = -1 } }) + @(1..$across | ForEach-Object { @{ wheel = -1; shift = $true } })
        $plans[$name] = [pscustomobject]@{ Turns = $turns; Down = $down; Text = "$($probe.Boxes.Count) boxes reaching $([Math]::Round($right)),$([Math]::Round($bottom)) in a $($view[2])x$($view[3]) view: $down notches down, $across across, and back round" }
    } else {
        # A sheet and its gap are 1,147 units, at the fit zoom.
        $down = [int][Math]::Floor(($probe.Count * 1147 * $probe.Zoom - 500) / $notchPx)
        $turns = @(1..$down | ForEach-Object { @{ wheel = 1 } }) + @(1..$down | ForEach-Object { @{ wheel = -1 } })
        $plans[$name] = [pscustomobject]@{ Turns = $turns; Down = $down; Count = $probe.Count; Text = "$($probe.Count) sheets at zoom $($probe.Zoom): $down notches down and back" }
    }
    "plan ${name}: $($plans[$name].Text)"
}

$show = { param($s) if ($s) { '{0:N2} / {1:N2} / {2:N2} (n={3})' -f $s.P50, $s.P95, $s.Max, $s.N } else { '-' } }
$failures = 0
function Check([bool]$ok, [string]$what) {
    if ($ok) { "PASS $what" } else { "FAIL $what"; $script:failures++ }
}

if ($DryRun) {
    foreach ($name in $cases.Keys) {
        $case = $cases[$name]
        $flag = if ($case.Canvas) { '--report-canvas' } else { '--report-pages' }
        $r = Invoke-Case $name (Save-Replay "dry-$name" $case.Open $plans[$name].Turns 1500) @('--no-activate', '--report-latency', $flag)
        Check ($r.Steps -eq $case.Open.Count + $plans[$name].Turns.Count + 1) "$name ran all $($case.Open.Count + $plans[$name].Turns.Count + 1) steps ($($r.Steps))"
        Check ($r.Stats.ContainsKey('scroll-gap-ms') -and $r.Stats.ContainsKey('later-frame-ms')) "$name prints scroll-gap-ms and later-frame-ms"
        if ($case.Canvas) {
            $ys = @($r.Views | ForEach-Object { $_[1] }); $xs = @($r.Views | ForEach-Object { $_[0] })
            $maxY = ($ys | Measure-Object -Maximum).Maximum; $maxX = ($xs | Measure-Object -Maximum).Maximum
            Check ($maxY + $r.Views[-1][3] -ge (($r.Boxes | ForEach-Object { $_[1] + $_[3] } | Measure-Object -Maximum).Maximum) -and $maxX + $r.Views[-1][2] -ge (($r.Boxes | ForEach-Object { $_[0] + $_[2] } | Measure-Object -Maximum).Maximum) -and $r.Views[-1][0] -eq $r.Views[0][0] -and $r.Views[-1][1] -eq $r.Views[0][1]) "$name pans to the last box down and across and back ($maxX,$maxY, back at $($r.Views[-1][0]),$($r.Views[-1][1]))"
            Check ($r.UploadsMost -ge 1 -and $r.OnMain -eq 0) "$name prints the image lines ($($r.UploadFrames) upload frames, max $($r.UploadsMost), $($r.Decodes) decodes, $($r.OnMain) on main)"
        } else {
            $deepest = ($r.ViewPages | Measure-Object -Maximum).Maximum
            Check ($deepest -ge $plans[$name].Count - 1) "$name scrolls to sheet $deepest of $($plans[$name].Count) (view-page in the settled placements: $(($r.ViewPages | Get-Unique) -join ','))"
        }
    }
    if ($failures) { "measure-images dry run failed: $failures"; exit 1 }
    Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
    'measure-images dry run passed (frame numbers are throttled by --no-activate and are not a measurement)'
    exit 0
}

function Get-WheelPoint($h) {
    $client = [FlumenWin]::ClientRect($h)
    @([int]($client[2] * 0.6), [int]($client[3] * 0.5))
}

# One launch with the real wheel. The Space is opened first by a replay in
# its own launch when the seed doesn't leave it open, since the open Space
# is saved. Returns the parsed report, whether the window kept the
# foreground before and after the scroll, and why the scroll stopped early.
function Invoke-RealCase([string]$name) {
    $case = $cases[$name]
    $plan = $plans[$name]
    $dir = Join-Path $Data "run-$name"
    Remove-Item -Recurse -Force $dir -ErrorAction SilentlyContinue
    Copy-Item -Recurse $case.Seed $dir
    if ($case.Prep.Count) {
        [void](Invoke-Case $name (Save-Replay "prep-$name" $case.Prep @() 500) @('--no-activate') -Keep)
    }
    $flag = if ($case.Canvas) { '--report-canvas' } else { '--report-pages' }
    $psi = [Diagnostics.ProcessStartInfo]::new($exe)
    foreach ($a in @('--no-companion', '--data-dir', $dir, '--report-latency', $flag)) { $psi.ArgumentList.Add($a) }
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.StandardOutputEncoding = $utf8
    $psi.UseShellExecute = $false
    $p = [Diagnostics.Process]::Start($psi)
    $stdout = $p.StandardOutput.ReadToEndAsync()
    $stderr = $p.StandardError.ReadToEndAsync()
    $held = [ordered]@{ Before = $false; After = $false }
    $stopped = $null
    try {
        $h = Wait-Window -ProcessId $p.Id
        Start-Sleep -Milliseconds 4000
        $at = Get-WheelPoint $h
        [FlumenWin]::Focus($h)
        $held.Before = [FlumenWin]::GetForegroundWindow() -eq $h
        Send-WheelSweep $h $at[0] $at[1] @($plan.Down, - $plan.Down) $GapMs
        $held.After = [FlumenWin]::GetForegroundWindow() -eq $h
        Start-Sleep -Milliseconds 500
        Send-Key $h 'Alt+F4'
    } catch {
        $stopped = $_.Exception.Message
        if (-not $p.HasExited) { [void]$p.CloseMainWindow() }
    }
    try {
        if (-not $p.WaitForExit(15000)) { $stopped = "$stopped; flumen did not quit, killed" }
    } finally {
        if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
    }
    $text = if ($stdout.Wait(5000)) { $stdout.Result } else { '' }
    $report = Read-Lines @($text -split "`r?`n" | Where-Object { $_ })
    $report | Add-Member -NotePropertyMembers @{ Held = $held; Stopped = $stopped; Error = $stderr.Result.Trim(); ExitCode = $p.ExitCode }
    $report
}

function Test-Reached([string]$name, $r) {
    if ($cases[$name].Canvas) {
        if (-not $r.Views.Count) { return $false }
        $maxY = ($r.Views | ForEach-Object { $_[1] } | Measure-Object -Maximum).Maximum
        $moved = $maxY - $r.Views[0][1]
        $moved -ge 0.9 * $plans[$name].Down * $notchPx -and [Math]::Abs($r.Views[-1][1] - $r.Views[0][1]) -lt 1
    } else {
        $deepest = ($r.ViewPages | Measure-Object -Maximum).Maximum
        $r.ViewPages.Count -gt 0 -and $deepest -ge $plans[$name].Count - 1 -and $r.ViewPages[-1] -le 1
    }
}

if ($RealWheel) {
    $results = @{}
    foreach ($name in $cases.Keys) { $results[$name] = @() }
    $aborted = $false
    :runs for ($run = 1; $run -le $Runs; $run++) {
        foreach ($name in $cases.Keys) {
            $load = (Get-CimInstance Win32_Processor | Measure-Object -Property LoadPercentage -Average).Average
            $r = Invoke-RealCase $name
            $s = $r.Stats
            $reached = Test-Reached $name $r
            $kept = $r.Held.Before -and $r.Held.After -and -not $r.Stopped
            "run $run $name (CPU load $load% before)"
            if ($s.ContainsKey('scroll-gap-ms')) {
                $g = $s['scroll-gap-ms']
                '  scroll-gap-ms p50 {0:N2} p95 {1:N2} max {2:N2} n={3}' -f $g.P50, $g.P95, $g.Max, $g.N
            } else {
                '  scroll-gap-ms not printed'
            }
            '  paint-images-ms {0}' -f (& $show $s['paint-images-ms'])
            '  image-uploads max-per-frame={0}  image-decodes on-main={1} (n={2})' -f $r.UploadsMost, $r.OnMain, $r.Decodes
            '  later-frame-ms {0} | scroll-frame-ms {1}' -f (& $show $s['later-frame-ms']), (& $show $s['scroll-frame-ms'])
            $r.Lines | Where-Object { $_ -like 'scroll-gap-worst *' -or $_ -like 'paint-boxes-worst *' } | ForEach-Object { "  $_" }
            '  foreground before {0}, after {1}; scroll {2}' -f $r.Held.Before, $r.Held.After, $(if ($reached) { 'reached its far end and came back' } else { 'did NOT reach its far end and back' })
            if ($r.Stopped) { "  STOPPED: $($r.Stopped)" }
            if ($r.Error -or $r.ExitCode -ne 0) { "  flumen exited $($r.ExitCode) $($r.Error)" }
            $valid = $kept -and $reached -and $s.ContainsKey('scroll-gap-ms')
            $max = if ($s.ContainsKey('scroll-gap-ms')) { $s['scroll-gap-ms'].Max } else { [double]::NaN }
            $verdict = if (-not $valid) { 'INVALID (see above), no verdict' } elseif ($max -lt 16) { 'meets (max under 16 ms)' } else { 'misses (max 16 ms or over)' }
            "  verdict: $verdict"
            $r | Add-Member -NotePropertyMembers @{ Valid = $valid }
            $results[$name] += $r
            if (-not $kept) { $aborted = $true; break runs }
        }
    }
    ''
    'every run, the rule: scroll-gap-ms max under 16 ms'
    foreach ($name in $cases.Keys) {
        $valid = @($results[$name] | Where-Object { $_.Valid })
        if (-not $valid.Count) { '{0,-9} no valid run' -f $name; continue }
        $maxes = @($valid | ForEach-Object { $_.Stats['scroll-gap-ms'].Max })
        $worst = ($maxes | Measure-Object -Maximum).Maximum
        '{0,-9} {1} valid of {2} run(s)  p50 {3}  p95 {4}  max {5}  {6}' -f $name, $valid.Count, $results[$name].Count,
            (($valid | ForEach-Object { '{0:N2}' -f $_.Stats['scroll-gap-ms'].P50 }) -join ', '),
            (($valid | ForEach-Object { '{0:N2}' -f $_.Stats['scroll-gap-ms'].P95 }) -join ', '),
            (($maxes | ForEach-Object { '{0:N2}' -f $_ }) -join ', '),
            $(if ($worst -lt 16) { 'meets' } else { 'misses' })
    }
    if ($aborted) { 'stopped early: the window lost the foreground, so the numbers above are partial'; exit 2 }
    Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
    exit 0
}

$results = @{}
foreach ($name in $cases.Keys) { $results[$name] = @() }
for ($run = 1; $run -le $Runs; $run++) {
    foreach ($name in $cases.Keys) {
        $case = $cases[$name]
        $turns = $plans[$name].Turns
        $opened = $case.Open.Count
        $load = (Get-CimInstance Win32_Processor | Measure-Object -Property LoadPercentage -Average).Average
        $r = Invoke-Case $name (Save-Replay "run-$name" $case.Open $turns 4000) @('--report-latency') @{
            $opened = (Read-Process 3000)
            ($opened + $turns.Count) = (Read-Process 1500)
        }
        $results[$name] += $r
        $s = $r.Stats
        $before = $r.Notes[$opened]; $after = $r.Notes[$opened + $turns.Count]
        "run $run $name (CPU load $load% before) scroll-gap $(& $show $s['scroll-gap-ms']) | scroll-frame $(& $show $s['scroll-frame-ms']) | later-frame $(& $show $s['later-frame-ms']) | frame-gap $(& $show $s['frame-gap-ms'])"
        $took = if ($r.StepMs.Count -gt $opened + $turns.Count) { ($r.StepMs[$opened + $turns.Count - 1] - $r.StepMs[$opened]) / 1000 } else { 0 }
        "  $($r.Worst); $($turns.Count) turns in $('{0:N2}' -f $took) s"
        if ($r.UploadsMost -ge 0) {
            "  paint-images $(& $show $s['paint-images-ms']) | image-decode $(& $show $s['image-decode-ms']) | image-uploads frames=$($r.UploadFrames) max-per-frame=$($r.UploadsMost) | image-decodes n=$($r.Decodes) on-main=$($r.OnMain)"
        }
        '  working set {0:N1} MB, private {1:N1} MB once open; {2:N1} MB and {3:N1} MB after the scroll; foreground {4} then {5}' -f $before.WorkingMb, $before.PrivateMb, $after.WorkingMb, $after.PrivateMb, $before.Foreground, $after.Foreground
        if (-not ($before.Foreground -and $after.Foreground)) { "  NOTE the window lacked the foreground, so this run's frames may be throttled" }
    }
}

''
"every run, the rule: scroll-gap-ms max under 16 ms"
foreach ($name in $cases.Keys) {
    $maxes = @($results[$name] | ForEach-Object { $_.Stats['scroll-gap-ms'].Max })
    $worst = ($maxes | Measure-Object -Maximum).Maximum
    '{0,-9} p50 {1}  p95 {2}  max {3}  {4}' -f $name,
        (($results[$name] | ForEach-Object { '{0:N2}' -f $_.Stats['scroll-gap-ms'].P50 }) -join ', '),
        (($results[$name] | ForEach-Object { '{0:N2}' -f $_.Stats['scroll-gap-ms'].P95 }) -join ', '),
        (($maxes | ForEach-Object { '{0:N2}' -f $_ }) -join ', '),
        $(if ($worst -lt 16) { 'meets' } else { 'misses' })
}
Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
