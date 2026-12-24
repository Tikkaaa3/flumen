# Checks scripts/gates.ps1 itself: which gates a change selects, and that
# every gate run gets a data folder of its own.
#   pwsh -File scripts/check-gates.ps1
# The selection cases ask the real list with -List, which runs nothing. The
# run cases drive gates.ps1 over four stand-in gates it writes to a temp
# folder, two runs at once, so it builds and launches no app. The stand-ins,
# and the temp folder the runs make their logs in, have spaces in their
# paths, so every path a gate is handed must arrive whole.
param(
    [string]$Data = (Join-Path ([IO.Path]::GetTempPath()) "flumen-check-gates-$PID")
)

$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)
$runner = Join-Path $PSScriptRoot 'gates.ps1'
$pwsh = (Get-Process -Id $PID).Path

$script:failures = 0
$script:passes = 0
function Check([bool]$ok, [string]$what) {
    if ($ok) { "PASS $what"; $script:passes++ } else { "FAIL $what"; $script:failures++ }
}

Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $Data | Out-Null

# --- Selection ---

# Every Markdown file a crate embeds, read from its include_str! calls, so a
# newly embedded file that gates.ps1 would skip fails here.
$embedded = @(git grep -hoE 'include_(str|bytes)!\("[^"]+\.md"\)' -- 'crates/*.rs' |
        ForEach-Object { if ($_ -match '"(?:\.\./)+(.+)"') { "crates/flumen/$($Matches[1])" } } | Sort-Object -Unique)
Check ($embedded.Count -ge 2 -and -not @($embedded | Where-Object { -not (Test-Path $_) })) "the embedded Markdown files are found ($($embedded.Count))"

# `only` names the whole selection. `all` means every gate this script can
# run. `with` names gates that must be among the selection. `session` names
# every gate it says to run by hand.
$cases = @(
    @{ what = 'ordinary documentation'; files = 'README.md,CONTRIBUTING.md,docs/architecture.md,crates/flumen/locales/README.md'; only = @() }
    @{ what = 'the embedded skill'; files = 'crates/flumen/skill/flumen/SKILL.md'; only = @('check') }
    @{ what = 'documentation beside a rulebook'; files = 'README.md,crates/flumen/skill/flumen/rulebooks/canvas.md'; only = @('check') }
    @{ what = 'the CLI source'; files = 'crates/flumen-cli/src/args.rs'; all = $true }
    @{ what = 'the CLI tests'; files = 'crates/flumen-cli/tests/tools-list.json'; only = @('check') }
    @{ what = 'the MCP skill source'; files = 'crates/flumen/src/mcp/skill.rs'; only = @('check', 'check-gates', 'check-keyboard', 'check-a11y') }
    @{ what = 'the MCP bridge'; files = 'crates/flumen-mcp/src/lib.rs'; all = $true }
    @{ what = 'a translation catalog'; files = 'crates/flumen/locales/pl.po'; all = $true }
    @{ what = 'a migration'; files = 'crates/flumen-store/migrations/0044_cover.sql'; all = $true }
    @{ what = 'backup code'; files = 'crates/flumen-store/src/backup.rs'; with = @('check', 'check-backup', 'check-kills', 'check-save-fail') }
    @{ what = 'the quit question'; files = 'crates/flumen/src/quit_ask.rs'; with = @('check', 'check-save-fail') }
    @{ what = 'a Mac file'; files = 'crates/flumen/src/platform/macos/window.rs'; only = @('check'); session = @() }
    @{ what = 'a file of the UI framework''s Mac crate'; files = 'vendor/gpui-pre-apple/src/text_system.rs'; only = @('check'); session = @() }
    @{ what = 'what packs the Mac app'; files = 'installer/mac/Info.plist,scripts/build-mac-app.sh,.github/workflows/mac-app.yml'; only = @('check'); session = @() }
    @{ what = 'the notices both systems share'; files = 'installer/about.toml'; with = @('check', 'check-installer') }
    @{ what = 'Mac files beside a shared one'; files = 'crates/flumen/src/platform/macos/window.rs,crates/flumen/src/platform/session_end.rs,vendor/gpui-pre-apple/src/text_system.rs'
        only = @('check', 'check-save-fail', 'check-keyboard', 'check-a11y'); session = @('check-float-real') }
    @{ what = 'this check'; files = 'scripts/check-gates.ps1'; only = @('check', 'check-gates') }
) + @($embedded | ForEach-Object { @{ what = "embedded $(Split-Path $_ -Leaf)"; files = $_; only = @('check') } })
$listed = $cases | ForEach-Object -ThrottleLimit 8 -Parallel {
    $out = & $using:pwsh -NoProfile -File $using:runner -List -Changed $_.files 2>&1 | ForEach-Object { "$_" }
    [pscustomobject]@{ What = $_.what; Exit = $LASTEXITCODE; Out = @($out)
        Names = @($out | ForEach-Object { if ($_ -cmatch '^(\S+)\s+(first|beside|alone)\s') { $Matches[1] } })
        Session = @($out | ForEach-Object { if ($_ -cmatch '^(\S+)\s+needs a session') { $Matches[1] } }) }
}
$every = @(& $pwsh -NoProfile -File $runner -List -All | ForEach-Object { ($_ -split '\s+')[0] })
Check ($every.Count -ge 30 -and $every -contains 'check' -and $every -contains 'check-kills') "-All lists every gate ($($every.Count))"
foreach ($case in $cases) {
    $got = $listed | Where-Object What -eq $case.what
    $want = if ($case.all) { $every } elseif ($case.Contains('only')) { $case.only } else { $case.with }
    $missing = @($want | Where-Object { $got.Names -notcontains $_ })
    $extra = if ($case.with) { @() } else { @($got.Names | Where-Object { $want -notcontains $_ }) }
    Check ($got.Exit -eq 0 -and -not $missing -and -not $extra) "$($case.what) selects $(if ($case.all) { 'every gate' } elseif ($want) { $want -join ', ' } else { 'no gate' })$(if ($missing) { ", missing $($missing -join ', ')" })$(if ($extra) { ", extra $($extra -join ', ')" })$(if ($got.Exit) { ": $($got.Out -join ' ')" })"
    if ($case.Contains('session')) {
        $byHand = $got.Session -join ', '
        Check ($got.Exit -eq 0 -and $byHand -eq ($case.session -join ', ')) "$($case.what) lists $(if ($byHand) { $byHand } else { 'nothing' }) to run by hand"
    }
}

# --- Runs ---

# Each stand-in gate records the arguments it got in a file of its own.
$stand = Join-Path $Data 'stand in gates'
$record = Join-Path $Data 'record'
$spacedTemp = Join-Path $Data 'temp with spaces'
New-Item -ItemType Directory -Force $stand, $record, $spacedTemp | Out-Null
# An argument with a space, quotes, and a closing backslash, which a command
# line joined without quoting would split or eat.
$note = 'two words "quoted" ending\'
@'
@{ Gates = @(
    @{ Name = 'check'; Run = 'first'; Paths = @('never') }
    @{ Name = 'far-data'; Run = 'beside'; Paths = @('x'); Args = @('-Note', 'two words "quoted" ending\') }
    @{ Name = 'no-data'; Run = 'beside'; Paths = @('x') }
    @{ Name = 'flaky'; Run = 'beside'; Paths = @('x') }
    @{ Name = 'broken'; Run = 'beside'; Paths = @('x') }
) }
'@ | Set-Content (Join-Path $stand 'gates.psd1')
$say = {
    param($gate, $data, $count, $note = $null)
    @{ gate = $gate; data = $data; args = $count; note = $note; start = [DateTime]::UtcNow.Ticks } | ConvertTo-Json -Compress |
        Set-Content (Join-Path $env:FLUMEN_GATES_RECORD "$gate-$([guid]::NewGuid()).json")
}
$head = "`$say = { $say }`n"
'exit 0' | Set-Content (Join-Path $stand 'check.ps1')
# Its param block sits past line 60, where discovery once stopped reading.
(("# padding`n" * 80) + "param([int]`$Unused, [string]`$Data = 'shared-default', [string]`$Note)`n$head" + @'
& $say 'far-data' $Data $args.Count $Note
New-Item -ItemType Directory -Force $Data | Out-Null
Start-Sleep -Seconds 3
'@) | Set-Content (Join-Path $stand 'far-data.ps1')
# It names -Data in a comment and a string, and declares none.
($head + @'
# param(
#    [string]$Data
$text = @"
    [string]$Data
"@
& $say 'no-data' '' $args.Count
if ($args.Count) { exit 1 }
'@) | Set-Content (Join-Path $stand 'no-data.ps1')
# Passes only as a rerun, whose folder must not be the first run's.
("param([string]`$Data = 'shared-default')`n$head" + @'
& $say 'flaky' $Data $args.Count
New-Item -ItemType Directory -Force $Data | Out-Null
Start-Sleep -Seconds 1
if ($Data -notlike '*.alone') { exit 1 }
'@) | Set-Content (Join-Path $stand 'flaky.ps1')
("param([string]`$Data = 'shared-default')`n$head" + @'
& $say 'broken' $Data $args.Count
New-Item -ItemType Directory -Force $Data | Out-Null
'FAIL always'
exit 1
'@) | Set-Content (Join-Path $stand 'broken.ps1')

$env:FLUMEN_GATES_RECORD = $record
$runs = foreach ($only in 'check,far-data,no-data,flaky', 'check,far-data,no-data,flaky,broken') {
    $psi = [Diagnostics.ProcessStartInfo]::new($pwsh)
    foreach ($a in '-NoProfile', '-File', $runner, '-TestGates', $stand, '-Only', $only) { $psi.ArgumentList.Add($a) }
    $psi.Environment['TEMP'] = $spacedTemp
    $psi.Environment['TMP'] = $spacedTemp
    $psi.RedirectStandardOutput = $true
    $p = [Diagnostics.Process]::Start($psi)
    [pscustomobject]@{ Process = $p; Out = $p.StandardOutput.ReadToEndAsync(); Exit = $null; Text = ''; Logs = '' }
}
foreach ($run in $runs) {
    if (-not $run.Process.WaitForExit(60000)) { $run.Process.Kill($true); throw 'a stand-in run did not end' }
    $run.Exit = $run.Process.ExitCode
    $run.Text = $run.Out.Result
    if ($run.Text -match '(?m)^Logs in (.+?)\r?$') { $run.Logs = $Matches[1] }
}
$seen = @(Get-ChildItem $record -Filter *.json | ForEach-Object { Get-Content -Raw $_ | ConvertFrom-Json })
$of = { param($run, $gate) @($seen | Where-Object { $_.gate -eq $gate -and $_.data -like "$($run.Logs)\*" }) }
$far = @($seen | Where-Object gate -eq 'far-data')

Check ($runs[0].Exit -eq 0 -and $runs[1].Exit -eq 1) "a run passes when its failure passes alone, and fails when it does not (exit $($runs[0].Exit) and $($runs[1].Exit))"
Check ($far.Count -eq 2 -and [math]::Abs($far[0].start - $far[1].start) -lt [TimeSpan]::FromSeconds(3).Ticks) 'the two runs overlapped'
$folders = @($seen | Where-Object { $_.gate -ne 'no-data' } | ForEach-Object data)
Check ($folders.Count -eq 8 -and @($folders | Sort-Object -Unique).Count -eq 8 -and $folders -notcontains 'shared-default') "eight gate starts, reruns included, got eight data folders and no default ($(@($folders | Sort-Object -Unique).Count) of $($folders.Count))"
Check ((& $of $runs[0] 'far-data').Count -eq 1 -and (& $of $runs[1] 'far-data').Count -eq 1 -and $runs[0].Logs -ne $runs[1].Logs) "each run's folders are under its own logs, with a param block past line 60"
Check (@($runs | Where-Object { $_.Logs -like "$spacedTemp\*" }).Count -eq 2 -and @($folders | Where-Object { $_ -like "$spacedTemp\*" -and $_ -like '* *' }).Count -eq 8) "both runs' logs and all eight data folders are whole paths under the temp folder with spaces ($($runs[0].Logs))"
Check ($far.Count -eq 2 -and @($far | Where-Object { $_.note -cne $note }).Count -eq 0) "a gate's own argument with spaces, quotes, and a closing backslash arrives whole ($(@($far | ForEach-Object note) -join ' | '))"
Check ((& $of $runs[0] 'flaky').Count -eq 2 -and (& $of $runs[1] 'flaky').Count -eq 2 -and (& $of $runs[1] 'broken').Count -eq 2) 'a gate that fails beside others reruns once, in a new folder'
$bare = @($seen | Where-Object gate -eq 'no-data')
Check ($bare.Count -eq 2 -and -not @($bare | Where-Object { $_.args -ne 0 })) "a script without -Data got no extra argument ($($bare.args -join ', ')) and ran once per run"
Check (-not (Test-Path (Join-Path $runs[0].Logs 'data-far-data')) -and (Test-Path (Join-Path $runs[1].Logs 'data-broken')) -and (Test-Path (Join-Path $runs[1].Logs 'data-broken.alone'))) "a passed gate's folder is removed and a failed one's is kept"
Check ($runs[1].Text -match '(?m)^1 of 5 gates failed\.') 'the summary counts the gate that failed twice'

if ($script:failures) {
    "check-gates failed: $($script:failures) of $($script:passes + $script:failures) checks (data kept in $Data)"
    exit 1
}
foreach ($run in $runs) { if ($run.Logs) { Remove-Item -Recurse -Force $run.Logs } }
Remove-Item -Recurse -Force $Data
"check-gates passed: $($script:passes) checks"
