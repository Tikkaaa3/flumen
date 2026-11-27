# Proves the sync with the real Google Calendar. Opt-in: it runs only when the
# user variable FLUMEN_GOOGLE_TEST_REFRESH_TOKEN holds a test sign-in, and
# gates.ps1 never runs it. It needs FLUMEN_GOOGLE_CLIENT_ID and
# FLUMEN_GOOGLE_CLIENT_SECRET too (or their FOCUS_ names from before the
# rename), which the build compiles in.
#   pwsh -File scripts/check-google.ps1
# First the sync engine, through google_live: a task's date changed in Flumen
# moves its event, and an event moved through the API moves its task, each
# within one sync, then the check on a done task, a deleted event, a repeating
# task, a deleted task, and signing out. Then the app: a test data folder gets
# the sign-in, Flumen adds a dated task, and the event shows in Google.
# Everything happens in calendars named "Flumen test" that the run creates and
# deletes. The account's own calendars are only read, and no title of theirs
# is printed. The test sign-in itself is left as it is.
param(
    [string]$Exe = 'target\release\flumen.exe',
    [string]$Data = (Join-Path ([IO.Path]::GetTempPath()) 'flumen-check-google')
)

$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)

foreach ($name in 'FLUMEN_GOOGLE_TEST_REFRESH_TOKEN', 'FLUMEN_GOOGLE_CLIENT_ID', 'FLUMEN_GOOGLE_CLIENT_SECRET') {
    $value = $null
    foreach ($try in $name, ($name -replace '^FLUMEN_', 'FOCUS_')) {
        foreach ($scope in 'Process', 'User') {
            if (-not $value) { $value = [Environment]::GetEnvironmentVariable($try, $scope) }
        }
    }
    if (-not $value) {
        "SKIP check-google: $name is not set"
        exit 0
    }
    Set-Item "env:$name" $value
}

cargo build --release -q -p flumen -p flumen-store -p flumen-calendar --bins --examples
if ($LASTEXITCODE -ne 0) { throw 'build failed' }
$exePath = (Resolve-Path $Exe).Path
$examples = Join-Path (Split-Path $exePath -Parent) 'examples'
$utf8 = [Text.UTF8Encoding]::new($false)
$script:failures = 0

# 1. The engine against Google.
& "$examples\google_live.exe"
if ($LASTEXITCODE -eq 4) {
    'FAIL Google refused the test sign-in: it may have expired or been revoked'
    exit 1
}
if ($LASTEXITCODE -ne 0) { $script:failures++ }

# 2. The app against Google, with a test folder's own sign-in.
Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $Data | Out-Null
$dir = Join-Path $Data 'work'
try {
    & "$examples\seed.exe" $dir 3 | Out-Null
    if ($LASTEXITCODE -ne 0) { throw 'seeding failed' }
    & "$examples\google_seed.exe" $dir | Out-Null
    if ($LASTEXITCODE -ne 0) { throw 'seeding the sign-in failed' }
    $title = "Flumen app check $([DateTime]::Now.ToString('HHmmss'))"
    $steps = @(
        @{ at = 0; key = 'ctrl-4' }, @{ at = 200; wait = 'tasks-view'; nth = 0 },
        @{ at = 400; click = 'tasks-view'; nth = 0; clicks = 1 }, @{ at = 700; click = 'tasks-add'; nth = 0; clicks = 1 },
        @{ at = 900; text = $title }, @{ at = 2500; key = 'enter' },
        @{ at = 16000; wait = 'rail-gear'; nth = 0 }, @{ at = 16200; click = 'rail-gear'; nth = 0; clicks = 1 },
        # Settings' Calendars section, where Google's status shows.
        @{ at = 16400; wait = 'settings-section'; nth = 2 }, @{ at = 16500; click = 'settings-section'; nth = 2; clicks = 1 },
        @{ at = 17000; quit = $true }
    )
    $replay = Join-Path $Data 'app.json'
    [IO.File]::WriteAllText($replay, (ConvertTo-Json -InputObject $steps -Compress), $utf8)
    $psi = [Diagnostics.ProcessStartInfo]::new($exePath)
    foreach ($a in @('--no-companion', '--data-dir', $dir, '--no-activate', '--replay', $replay, '--report-focus', '--google-task-calendar', 'Flumen test')) { $psi.ArgumentList.Add($a) }
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.UseShellExecute = $false
    $p = [Diagnostics.Process]::Start($psi)
    $stdout = $p.StandardOutput.ReadToEndAsync()
    $stderr = $p.StandardError.ReadToEndAsync()
    if (-not $p.WaitForExit(120000)) { Stop-Process -Id $p.Id -Force; throw 'flumen did not quit' }
    if ($p.ExitCode -ne 0) { "FAIL flumen exited $($p.ExitCode): $($stderr.Result)"; $script:failures++ }
    $out = @($stdout.Result -split "`r?`n")
    $google = @($out | Where-Object { "$_" -match '^calendar-settings google ' }) | Select-Object -Last 1
    if ("$google" -match 'signed-in=true .*problem=None') { 'PASS the app is signed in and synced with no problem' } else { "FAIL the app's Google state: $google"; $script:failures++ }
    & "$examples\google_live.exe" --expect $title
    if ($LASTEXITCODE -ne 0) { $script:failures++ }
} finally {
    & "$examples\google_seed.exe" $dir --remove | Out-Null
    & "$examples\google_live.exe" --clean | Out-Null
    Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
}

if ($script:failures) { "check-google failed"; exit 1 }
'check-google passed'
