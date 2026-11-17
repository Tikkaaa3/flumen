# Proves Pages behaves as it did before M4's canvas editor.
#   pwsh -File scripts/compare-pages.ps1 [-Baseline m4-prep]
# It builds -Baseline in a separate worktree with its own target directory,
# seeds the same 20-page document with 200 strokes through each build's own
# seed, and runs the same replay on both: it scrolls, clicks, types, adds a
# paragraph, draws a loop around a word, and jumps to both ends. Each launch
# passes --no-activate, --replay, --report-pages, and --report-ink, so it
# sends no input through Windows and never takes the foreground. The two
# outputs and the two dumps must be identical once the parts that differ by
# nature are left out: the replay's wall-clock lines, block ids, which each
# seed draws at random, the ink-paint line, which counts frames, and the
# clock-offset line, which builds before M5 don't print. The head build's
# layout differs from the baseline's: the toolbar sits in a 48 px strip at
# the top of the main pane, and the note fills the pane with no padding.
# Its window opens at the size that gives its document area the baseline's
# size, 806 px wide.
param(
    [string]$Baseline = 'm4-prep',
    [string]$Data = (Join-Path ([IO.Path]::GetTempPath()) 'focus-compare-pages')
)

$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)
$utf8 = [Text.UTF8Encoding]::new($false)

cargo build --release -q -p focus -p focus-store --bins --examples
if ($LASTEXITCODE -ne 0) { throw 'build failed' }
$source = Join-Path $Data 'baseline-src'
git worktree remove --force $source 2>$null
git worktree prune
Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $Data | Out-Null
git worktree add --detach $source $Baseline 2>&1 | Out-Null
if ($LASTEXITCODE -ne 0) { throw "no worktree for $Baseline" }
$baselineCommit = (git -C $source log --oneline -1)
cargo build --release -q -p focus -p focus-store --bins --examples --manifest-path (Join-Path $source 'Cargo.toml') --target-dir 'target\compare-pages'
if ($LASTEXITCODE -ne 0) { throw "the baseline $Baseline did not build" }
git worktree remove --force $source
$builds = [ordered]@{
    baseline = 'target\compare-pages\release'
    head     = 'target\release'
}

$steps = [Collections.Generic.List[object]]::new()
$t = 0
function Add-Step($step, [int]$then = 150) { $step.at = $script:t; $script:steps.Add($step); $script:t += $then }
function At-Char([int]$block, [int]$offset, [double]$dx, [double]$dy) { [ordered]@{ block = $block; offset = $offset; dx = $dx; dy = $dy } }
Add-Step @{ wheel = 6 }
Add-Step @{ wheel = 6 }
Add-Step @{ down = (At-Char 31 12 0 13) } 30
Add-Step @{ up = (At-Char 31 12 0 13) }
Add-Step @{ text = 'Typed words ' }
Add-Step @{ key = 'enter' }
Add-Step @{ text = 'A new paragraph with enough words in it to wrap onto a second row of the sheet.' }
Add-Step @{ wheel = -4 }
Add-Step @{ key = 'ctrl-d' }
$loop = for ($k = 0; $k -le 16; $k++) {
    $a = 2 * [Math]::PI * $k / 16
    At-Char 2 4 ([Math]::Round(30 * [Math]::Cos($a), 3)) ([Math]::Round(13 + 16 * [Math]::Sin($a), 3))
}
Add-Step @{ down = $loop[0] } 40
foreach ($p in $loop[1..($loop.Count - 2)]) { Add-Step @{ move = $p } 40 }
Add-Step @{ up = $loop[-1] } 200
Add-Step @{ key = 'escape' }
Add-Step @{ key = 'ctrl-end' } 300
Add-Step @{ text = ' end' }
Add-Step @{ key = 'ctrl-home' } 300
Add-Step @{ wheel = 3 } 400
Add-Step @{ quit = $true } 0
$replay = Join-Path $Data 'replay.json'
[IO.File]::WriteAllText($replay, (ConvertTo-Json -InputObject $steps.ToArray() -Depth 6 -Compress), $utf8)

function Invoke-Focus([string]$exe, [string]$dir, [string[]]$Extra = @()) {
    $psi = [Diagnostics.ProcessStartInfo]::new((Resolve-Path $exe).Path)
    foreach ($a in @('--data-dir', $dir, '--no-activate', '--replay', $replay, '--report-pages', '--report-ink') + $Extra) { $psi.ArgumentList.Add($a) }
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.UseShellExecute = $false
    $p = [Diagnostics.Process]::Start($psi)
    $stdout = $p.StandardOutput.ReadToEndAsync()
    $stderr = $p.StandardError.ReadToEndAsync()
    try {
        if (-not $p.WaitForExit(90000)) { throw "focus at $exe did not quit" }
    } finally {
        if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
    }
    if ($stderr.Result.Trim()) { throw "focus at $exe complained: $($stderr.Result)" }
    @($stdout.Result -split "`r?`n" | Where-Object { $_ })
}

function Get-Kept([string[]]$lines) {
    @($lines |
            Where-Object { $_ -notlike 'replay step=*' -and $_ -notlike 'ink-paint *' -and $_ -notlike 'clock-offset=*' -and $_ -notlike 'probes-painted *' } |
            ForEach-Object { $_ -replace ':[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}', '' })
}

$runs = [ordered]@{}
foreach ($name in $builds.Keys) {
    $bin = $builds[$name]
    $dir = Join-Path $Data $name
    $seeded = & (Join-Path $bin 'examples\seed.exe') $dir --document 20 --strokes 200
    if ($LASTEXITCODE -ne 0) { throw "seeding with $name failed" }
    # The baseline build is from before --no-companion, --window-size, and
    # the toolbar. 1040 by 680 is the baseline's window, whose document area
    # 1110 by 667 gives the head build: 990 wide with the toolbar, then 120
    # more for 2.0's notes bar beside an icon rail narrower than 1.0's.
    [string[]]$flags = @()
    if ($name -eq 'head') { $flags = @('--no-companion', '--window-size', '1110x667') }
    $lines = Invoke-Focus (Join-Path $bin 'focus.exe') $dir $flags
    $dump = & (Join-Path $bin 'examples\dump.exe') $dir 2>$null
    if ($LASTEXITCODE -ne 0) { throw "dump with $name failed" }
    # The baseline is from before code languages, so it prints a plain code
    # block as `code`.
    if ($name -eq 'head') { $dump = @($dump | ForEach-Object { $_ -replace '^(\s*)code:plain ', '$1code ' }) }
    $runs[$name] = [pscustomobject]@{
        Seeded = $seeded; Steps = @($lines | Where-Object { $_ -like 'replay step=*' }).Count
        Report = Get-Kept $lines; Dump = @($dump)
    }
    "${name}: $seeded; $($runs[$name].Steps) replay steps, $($runs[$name].Report.Count) report lines, $($runs[$name].Dump.Count) dump lines"
}
"baseline: $baselineCommit"

$failures = 0
function Check([bool]$ok, [string]$what) { if ($ok) { "PASS $what" } else { "FAIL $what"; $script:failures++ } }
$a = $runs['baseline']; $b = $runs['head']
Check ($a.Steps -eq $steps.Count -and $b.Steps -eq $steps.Count) "both builds ran all $($steps.Count) replay steps"
Check (@($a.Report | Where-Object { $_ -like 'pages *' }).Count -ge 5 -and @($a.Report | Where-Object { $_ -like 'ink snapshot=*' }).Count -ge 3) 'the replay moved the caret and the ink through several settled snapshots'
$reportDiff = @(Compare-Object $a.Report $b.Report -SyncWindow 0)
Check ($reportDiff.Count -eq 0) "--report-pages and --report-ink print the same $($b.Report.Count) lines"
$reportDiff | Select-Object -First 10 | ForEach-Object { "  $($_.SideIndicator) $($_.InputObject)" }
$dumpDiff = @(Compare-Object $a.Dump $b.Dump -SyncWindow 0)
Check ($dumpDiff.Count -eq 0) "the dumps after the replay are the same $($b.Dump.Count) lines"
$dumpDiff | Select-Object -First 10 | ForEach-Object { "  $($_.SideIndicator) $($_.InputObject)" }
if ($failures -gt 0) { "compare-pages failed: $failures checks"; exit 1 }
'compare-pages passed: Pages is unchanged'
