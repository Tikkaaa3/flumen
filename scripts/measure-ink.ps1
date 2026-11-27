# Measures frame time with ink, on a quiet PC only.
#   pwsh -File scripts/measure-ink.ps1 [-Runs 5] [-Baseline origin/main]
#   pwsh -File scripts/measure-ink.ps1 -DryRun
#
# Timing mode sends real wheel turns and Alt+F4 through win.ps1, so nobody
# may use the mouse or keyboard while it runs. Each run launches with the
# window active, never --no-activate, which caps an inactive window at
# about 30 frames a second. Runs interleave three cases:
#   main   the 20-page document without ink, on a build of -Baseline
#   ink    the 20-page document with 10,000 strokes, scrolled top to bottom
#   dense  2,000 strokes on the first sheet, scrolled six notches down and
#          up again in one unbroken sweep, ten times
# Each launch prints its --report-latency lines when it quits.
# editor-frame-ms is every editor frame's prepaint and paint, and is the
# only line both builds print. later-frame-ms leaves out the opening
# frame, which the dense sheet's 16 ms rule doesn't count. scroll-frame-ms is the same for the frames
# a wheel turn drew, and scroll-gap-ms the interval between two such
# frames in a row, which is what test app C measured.
#
# -DryRun sends no input. It builds both trees and seeds all three cases,
# then launches this build once per ink case with --no-activate and a
# replay that turns the wheel, and checks that the seeds load and every
# report line appears. Its frame numbers are throttled and mean nothing.
param(
    [int]$Runs = 5,
    [string]$Baseline = 'origin/main',
    [int]$Notches = 480,
    [int]$GapMs = 4,
    [switch]$DryRun,
    [string]$Data = (Join-Path ([IO.Path]::GetTempPath()) 'flumen-measure-ink')
)

$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)
. "$PSScriptRoot\win.ps1"
$invariant = [Globalization.CultureInfo]::InvariantCulture
$utf8 = [Text.UTF8Encoding]::new($false)

cargo build --release -q -p flumen -p flumen-store --bins --examples
if ($LASTEXITCODE -ne 0) { throw 'build failed' }
$inkExe = (Resolve-Path 'target\release\flumen.exe').Path
$inkSeed = (Resolve-Path 'target\release\examples\seed.exe').Path

$source = Join-Path $Data 'baseline-src'
git worktree remove --force $source 2>$null
git worktree prune
Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $Data | Out-Null
git worktree add --detach $source $Baseline 2>&1 | Out-Null
if ($LASTEXITCODE -ne 0) { throw "no worktree for $Baseline" }
$baselineCommit = (git -C $source log --oneline -1)
cargo build --release -q -p flumen -p flumen-store --bins --examples --manifest-path (Join-Path $source 'Cargo.toml') --target-dir 'target\baseline'
if ($LASTEXITCODE -ne 0) { throw "the baseline $Baseline did not build" }
git worktree remove --force $source
$mainExe = (Resolve-Path 'target\baseline\release\flumen.exe').Path
$mainSeed = (Resolve-Path 'target\baseline\release\examples\seed.exe').Path

function New-Seed([string]$seed, [string]$name, [string[]]$extra) {
    $dir = Join-Path $Data "seed-$name"
    $out = & $seed $dir --document 20 @extra
    if ($LASTEXITCODE -ne 0) { throw "seeding $name failed" }
    "seed ${name}: $out"
    $script:seeds[$name] = $dir
}
$script:seeds = @{}
New-Seed $mainSeed 'main' @()
New-Seed $inkSeed 'ink' @('--strokes', '10000')
New-Seed $inkSeed 'dense' @('--dense-sheet', '2000')
"baseline: $baselineCommit"

function Read-Lines([string]$text) {
    $lines = @($text -split "`r?`n" | Where-Object { $_ })
    $stats = @{}
    foreach ($line in $lines) {
        if ($line -match '^(\S+-ms|edit-latency) n=(\d+) p50=([\d.]+) p95=([\d.]+) max=([\d.]+)$') {
            $stats[$Matches[1]] = [pscustomobject]@{
                N = [int]$Matches[2]; P50 = [double]::Parse($Matches[3], $invariant)
                P95 = [double]::Parse($Matches[4], $invariant); Max = [double]::Parse($Matches[5], $invariant)
            }
        }
    }
    $pages = @($lines | Where-Object { $_ -like 'pages *' })
    $last = if ($pages.Count) { $pages[-1] } else { '' }
    [pscustomobject]@{
        Lines = $lines; Stats = $stats
        Measured = @($lines | Where-Object { $_ -like 'measure-all *' }).Count -eq 1
        Count = if ($last -match 'pages count=(\d+)') { [int]$Matches[1] } else { 0 }
        ViewPage = if ($last -match 'view-page=(\d+)') { [int]$Matches[1] } else { 0 }
        Ink = @($lines | Where-Object { $_ -like 'ink-stroke *' })
        InkHeader = @($lines | Where-Object { $_ -like 'ink snapshot=*' }) | Select-Object -First 1
        Paint = @($lines | Where-Object { $_ -like 'ink-paint *' }) | Select-Object -First 1
    }
}

function Start-Flumen([string]$exe, [string]$name, [string[]]$extra) {
    $dir = Join-Path $Data "run-$name"
    Remove-Item -Recurse -Force $dir -ErrorAction SilentlyContinue
    Copy-Item -Recurse $script:seeds[$name] $dir
    $psi = [Diagnostics.ProcessStartInfo]::new($exe)
    # The baseline build is from before --no-companion.
    [string[]]$companion = @()
    if ($exe -eq $inkExe) { $companion = @('--no-companion') }
    foreach ($a in $companion + @('--data-dir', $dir, '--report-latency', '--report-pages') + $extra) { $psi.ArgumentList.Add($a) }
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

if ($DryRun) {
    $wheel = Join-Path $Data 'wheel.json'
    $steps = @(0..5 | ForEach-Object { @{ at = 100 * $_; wheel = 2 } }) + @(0..5 | ForEach-Object { @{ at = 700 + 100 * $_; wheel = -2 } }) + @(@{ at = 1600; quit = $true })
    [IO.File]::WriteAllText($wheel, (ConvertTo-Json -InputObject $steps -Compress), $utf8)
    Check (Test-Path $mainExe) "the baseline built: $mainExe"
    foreach ($case in @(@{ Name = 'ink'; Strokes = 10000 }, @{ Name = 'dense'; Strokes = 2000 })) {
        $name = $case.Name
        $report = Stop-Flumen (Start-Flumen $inkExe $name @('--no-activate', '--report-ink', '--replay', $wheel)) 120000
        $report.Lines | Where-Object { $_ -notlike 'ink-stroke *' -and $_ -notlike 'replay *' -and $_ -notlike 'pages *' } | ForEach-Object { "  $name $_" }
        Check ($report.InkHeader -eq "ink snapshot=1 strokes=$($case.Strokes)") "$name loads: the first settled ink snapshot holds all $($case.Strokes) strokes ($($report.InkHeader))"
        if ($name -eq 'dense') {
            $onFirst = @($report.Ink | Where-Object { $_ -match ' sheet=1 ' }).Count
            Check ($onFirst -eq 2000) "dense puts every stroke on sheet 1 ($onFirst)"
            $paint = if ($report.Paint -match 'ink-paint frames=(\d+) deferred=(\d+) first=(\d+) last=(\d+)') { $Matches } else { @{} }
            Check ($paint[2] -and [int]$paint[2] -ge 1 -and [int]$paint[3] -lt 2000) "dense spreads its paths over frames: the first painted $($paint[3]) and $($paint[2]) frames left some for later ($($report.Paint))"
            Check ($paint[4] -and [int]$paint[4] -eq 2000) "dense fills in: the last frame, back on sheet 1, painted all 2000 ($($paint[4]))"
        }
        $missing = @('editor-frame-ms', 'later-frame-ms', 'frame-gap-ms', 'scroll-frame-ms', 'scroll-gap-ms' | Where-Object { -not $report.Stats.ContainsKey($_) })
        Check ($report.Measured -and $missing.Count -eq 0 -and $report.Count -eq 32) "$name prints measure-all, every frame line, and pages ($(if ($missing) { "missing $($missing -join ', ')" } else { 'none missing' }))"
        Check ($report.Stats['scroll-frame-ms'].N -ge 6) "$name drew a frame for the wheel turns (scroll-frame-ms n=$($report.Stats['scroll-frame-ms'].N))"
    }
    if ($failures) { "measure-ink dry run failed: $failures"; exit 1 }
    'measure-ink dry run passed (frame numbers above are throttled by --no-activate and are not a measurement)'
    exit 0
}

# The point the wheel turns over: inside the page area, right of the
# sidebar and above the page-number strip.
function Get-WheelPoint($h) {
    $client = [FlumenWin]::ClientRect($h)
    @([int]($client[2] * 0.6), [int]($client[3] * 0.5))
}

function Invoke-Scroll([string]$exe, [string]$name) {
    $run = Start-Flumen $exe $name @()
    try {
        $h = Wait-Window -ProcessId $run.Process.Id
        Start-Sleep -Milliseconds 2500
        $at = Get-WheelPoint $h
        if ($name -eq 'dense') {
            Send-WheelSweep $h $at[0] $at[1] @(1..10 | ForEach-Object { 6; -6 }) $GapMs
        } else {
            Send-WheelRun $h $at[0] $at[1] $Notches $GapMs
        }
        Start-Sleep -Milliseconds 500
        Send-Key $h 'Alt+F4'
    } catch {
        Stop-Process -Id $run.Process.Id -Force -ErrorAction SilentlyContinue
        throw
    }
    $report = Stop-Flumen $run 15000
    if ($name -ne 'dense' -and $report.ViewPage -ne $report.Count) { throw "$name stopped on page $($report.ViewPage) of $($report.Count); raise -Notches" }
    $report
}

$results = @{ main = @(); ink = @(); dense = @() }
$show = { param($s) if ($s) { '{0:N2} / {1:N2} / {2:N2} (n={3})' -f $s.P50, $s.P95, $s.Max, $s.N } else { '-' } }
for ($r = 1; $r -le $Runs; $r++) {
    foreach ($name in 'main', 'ink', 'dense') {
        $exe = if ($name -eq 'main') { $mainExe } else { $inkExe }
        $report = Invoke-Scroll $exe $name
        $results[$name] += $report
        $s = $report.Stats
        "run $r $name editor-frame $(& $show $s['editor-frame-ms']) | later-frame $(& $show $s['later-frame-ms']) | scroll-frame $(& $show $s['scroll-frame-ms']) | scroll-gap $(& $show $s['scroll-gap-ms'])"
        $report.Lines | Where-Object { $_ -like 'scroll-gap-worst *' } | ForEach-Object { "  $_" }
    }
}

function Get-Median([double[]]$values) {
    $sorted = @($values | Sort-Object)
    $sorted[[int][Math]::Floor(($sorted.Count - 1) / 2)]
}
function Summarize([string]$name, [string]$line) {
    $stats = @($results[$name] | ForEach-Object { $_.Stats[$line] } | Where-Object { $_ })
    if (-not $stats.Count) { return $null }
    [pscustomobject]@{
        P50 = Get-Median ($stats | ForEach-Object { $_.P50 }); P95 = Get-Median ($stats | ForEach-Object { $_.P95 })
        Max = ($stats | Measure-Object -Property Max -Maximum).Maximum
        Range = '{0:N2} to {1:N2}' -f ($stats | Measure-Object -Property P50 -Minimum).Minimum, ($stats | Measure-Object -Property P50 -Maximum).Maximum
    }
}
''
"medians over $Runs runs (p50 / p95, max over all runs)"
foreach ($name in 'main', 'ink', 'dense') {
    foreach ($line in 'editor-frame-ms', 'later-frame-ms', 'scroll-frame-ms', 'scroll-gap-ms') {
        $m = Summarize $name $line
        if ($m) { '{0,-6} {1,-16} p50 {2:N2} (runs {3})  p95 {4:N2}  max {5:N2}' -f $name, $line, $m.P50, $m.Range, $m.P95, $m.Max }
    }
}
$ink = Summarize 'ink' 'scroll-gap-ms'
$dense = Summarize 'dense' 'later-frame-ms'
$denseAll = Summarize 'dense' 'editor-frame-ms'
$denseScroll = Summarize 'dense' 'scroll-frame-ms'
$denseGap = Summarize 'dense' 'scroll-gap-ms'
''
'against the baselines in docs/architecture.md (test app C culled: frame interval 6.93 ms p50, 9.30 ms p95; dense sheet: every frame after the opening one under 16 ms)'
"ink scroll-gap p50 $('{0:N2}' -f $ink.P50) ms $(if ($ink.P50 -le 6.93) { 'meets' } else { 'misses' }) 6.93; p95 $('{0:N2}' -f $ink.P95) ms $(if ($ink.P95 -le 9.30) { 'meets' } else { 'misses' }) 9.30"
"dense every frame after the opening, whole frames (scroll-gap-ms max over an unbroken sweep): $('{0:N2}' -f $denseGap.Max) ms $(if ($denseGap.Max -lt 16) { 'meets' } else { 'misses' }) 16"
"dense editor CPU per frame after the opening (later-frame-ms max, for the record): $('{0:N2}' -f $dense.Max) ms; opening included: $('{0:N2}' -f $denseAll.Max) ms"
"dense frames the wheel drew: max $('{0:N2}' -f $denseScroll.Max) ms $(if ($denseScroll.Max -lt 16) { 'meets' } else { 'misses' }) 16"
