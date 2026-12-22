# Proves Pages behaves as it did in the first public release.
#   pwsh -File scripts/compare-pages.ps1 [-Baseline <tag or commit>]
# It builds -Baseline in a separate worktree with its own target directory,
# seeds the same 20-page document with 200 strokes through each build's own
# seed, and runs the same replay on both: it scrolls, clicks, types, adds a
# paragraph, draws a loop around a word, and jumps to both ends. Each launch
# passes --no-activate, --replay, --report-pages, and --report-ink, so it
# sends no input through Windows and never takes the foreground. The two
# outputs and the two dumps must be identical once the parts that differ by
# nature are left out: the replay's wall-clock lines, block ids, which each
# seed draws at random, and the ink-paint and ink-landed lines, which count
# frames.
# A baseline once built is kept in target\compare-pages and used again, so
# only the first run waits for its build.
param(
    [string]$Baseline = 'flumen-v1.0.0',
    [string]$Data = (Join-Path ([IO.Path]::GetTempPath()) 'flumen-compare-pages')
)

$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)
$utf8 = [Text.UTF8Encoding]::new($false)

$commit = git rev-parse -q --verify "$Baseline^{commit}"
if ($LASTEXITCODE -ne 0) { throw "this clone has no $Baseline to compare with. Fetch the release tags with: git fetch --tags" }
cargo build --release -q -p flumen -p flumen-store --bins --examples
if ($LASTEXITCODE -ne 0) { throw 'build failed' }
Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
$homeDir = Join-Path $Data 'home'
New-Item -ItemType Directory -Force "$homeDir\Roaming", "$homeDir\Local" | Out-Null
$kept = 'target\compare-pages'
$builds = [ordered]@{ baseline = "$kept\release"; head = 'target\release' }
# Names the commit the kept build is of, written once it has built whole.
$stamp = "$kept\built-commit.txt"
$whole = 'flumen.exe', 'examples\seed.exe', 'examples\dump.exe' | ForEach-Object { Test-Path "$kept\release\$_" }
if ($whole -contains $false -or -not (Test-Path $stamp) -or (Get-Content -Raw $stamp).Trim() -ne $commit) {
    Remove-Item -Force $stamp -ErrorAction SilentlyContinue
    $source = Join-Path $Data 'baseline-src'
    git worktree prune
    try {
        git worktree add --detach $source $commit 2>&1 | Out-Null
        if ($LASTEXITCODE -ne 0) { throw "no worktree for $Baseline" }
        cargo build --release -q -p flumen -p flumen-store --bins --examples --manifest-path (Join-Path $source 'Cargo.toml') --target-dir $kept
        if ($LASTEXITCODE -ne 0) { throw "the baseline $Baseline did not build" }
        [IO.File]::WriteAllText((Join-Path $PWD $stamp), $commit, $utf8)
    } finally {
        git worktree remove --force $source 2>&1 | Out-Null
        git worktree prune
    }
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

function Invoke-Flumen([string]$exe, [string]$dir) {
    $psi = [Diagnostics.ProcessStartInfo]::new((Resolve-Path $exe).Path)
    foreach ($a in @('--no-companion', '--data-dir', $dir, '--no-activate', '--replay', $replay, '--report-pages', '--report-ink')) { $psi.ArgumentList.Add($a) }
    # What an app keeps outside its data folder goes to a folder of the check's.
    $psi.Environment['USERPROFILE'] = $psi.Environment['HOME'] = $homeDir
    $psi.Environment['APPDATA'] = "$homeDir\Roaming"
    $psi.Environment['LOCALAPPDATA'] = "$homeDir\Local"
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.UseShellExecute = $false
    $p = [Diagnostics.Process]::Start($psi)
    $stdout = $p.StandardOutput.ReadToEndAsync()
    $stderr = $p.StandardError.ReadToEndAsync()
    try {
        if (-not $p.WaitForExit(90000)) { throw "flumen at $exe did not quit" }
    } finally {
        if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
    }
    if ($stderr.Result.Trim()) { throw "flumen at $exe complained: $($stderr.Result)" }
    @($stdout.Result -split "`r?`n" | Where-Object { $_ })
}

function Get-Kept([string[]]$lines) {
    @($lines |
            Where-Object { $_ -notlike 'replay step=*' -and $_ -notlike 'ink-paint *' -and $_ -notlike 'ink-landed *' } |
            ForEach-Object { $_ -replace ':[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}', '' })
}

$runs = [ordered]@{}
foreach ($name in $builds.Keys) {
    $bin = $builds[$name]
    $dir = Join-Path $Data $name
    $seeded = & (Join-Path $bin 'examples\seed.exe') $dir --document 20 --strokes 200
    if ($LASTEXITCODE -ne 0) { throw "seeding with $name failed" }
    $lines = Invoke-Flumen (Join-Path $bin 'flumen.exe') $dir
    $dump = & (Join-Path $bin 'examples\dump.exe') $dir 2>$null
    if ($LASTEXITCODE -ne 0) { throw "dump with $name failed" }
    $runs[$name] = [pscustomobject]@{
        Seeded = $seeded; Steps = @($lines | Where-Object { $_ -like 'replay step=*' }).Count
        Report = Get-Kept $lines; Dump = @($dump)
    }
    "${name}: $seeded; $($runs[$name].Steps) replay steps, $($runs[$name].Report.Count) report lines, $($runs[$name].Dump.Count) dump lines"
}
"baseline: $Baseline, $(git log --oneline -1 $commit)"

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
