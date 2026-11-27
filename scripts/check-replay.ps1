# Proves the replay steps that reach beyond one window, on the app as it
# is: `close` then `gone main` ends the app with exit code 0 and every step
# line printed, a step left after the main window is destroyed fails, an
# `os` step fails when the app ignores it and passes when the step expects
# that, a step on a window that is not open fails, `gone` fails for a window
# that was never open and gives up after 2 seconds on one that stays, a
# step with a key its kind does not read is refused before the app starts,
# a step on a hidden window fails, and `wait` waits for a hidden window to
# show again. Every launch passes --no-companion, so no icon appears.
#   pwsh -File scripts/check-replay.ps1
# It sends no input through Windows and never takes the foreground. The
# hidden-window cases hide and show the main window with ShowWindow, which
# activates nothing.
param(
    [string]$Exe = 'target\release\flumen.exe',
    [string]$Data = (Join-Path ([IO.Path]::GetTempPath()) 'flumen-check-replay')
)

$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)
. "$PSScriptRoot\win.ps1"

cargo build --release -q -p flumen -p flumen-store --bins --examples
if ($LASTEXITCODE -ne 0) { throw 'build failed' }
$exePath = (Resolve-Path $Exe).Path
$utf8 = [Text.UTF8Encoding]::new($false)

if (-not ('ReplayShow' -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class ReplayShow {
    [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int cmd);
}
'@
}
$SW_HIDE = 0
$SW_SHOWNOACTIVATE = 4

$script:failures = 0
$script:passes = 0
function Check([bool]$ok, [string]$what) {
    if ($ok) { "PASS $what"; $script:passes++ } else { "FAIL $what"; $script:failures++ }
}

if (Test-Path $Data) { Remove-Item $Data -Recurse -Force }
New-Item -ItemType Directory $Data | Out-Null

function Save-Replay([string]$name, [object[]]$steps) {
    $path = Join-Path $Data "$name.json"
    [IO.File]::WriteAllText($path, (ConvertTo-Json -InputObject @($steps) -Depth 6 -Compress), $utf8)
    $path
}

function Start-Flumen([string]$name, [string]$replay, [string[]]$Extra = @()) {
    $dir = Join-Path $Data $name
    New-Item -ItemType Directory $dir -Force | Out-Null
    $psi = [Diagnostics.ProcessStartInfo]::new($exePath)
    foreach ($a in @('--no-companion', '--data-dir', $dir, '--no-activate', '--replay', $replay) + $Extra) { $psi.ArgumentList.Add($a) }
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.StandardOutputEncoding = $utf8
    $psi.StandardErrorEncoding = $utf8
    $psi.UseShellExecute = $false
    [Diagnostics.Process]::Start($psi)
}

# Runs a replay to its end and returns the exit code and both streams'
# lines. `$OnLine` sees each stdout line as it arrives, with the process.
function Invoke-Replay([string]$name, [object[]]$steps, [string[]]$Extra = @(), [scriptblock]$OnLine) {
    $p = Start-Flumen $name (Save-Replay $name $steps) $Extra
    $stderr = $p.StandardError.ReadToEndAsync()
    $out = [Collections.Generic.List[string]]::new()
    try {
        while ($true) {
            $read = $p.StandardOutput.ReadLineAsync()
            if (-not $read.Wait(30000)) { throw "$name did not end: $($out -join ' | ')" }
            if ($null -eq $read.Result) { break }
            $out.Add($read.Result)
            if ($OnLine) { & $OnLine $read.Result $p }
        }
        if (-not $p.WaitForExit(10000)) { throw "$name did not exit" }
    } finally {
        if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
    }
    [pscustomobject]@{
        Code = $p.ExitCode
        Out = @($out)
        Err = @($stderr.Result -split "`r?`n" | Where-Object { $_ })
    }
}

function Steps($run) { @($run.Out | Where-Object { $_ -match '^replay step=' } | ForEach-Object { ($_ -replace ' unix-ms=\d+$', '') }) }

$wait = @{ at = 0; wait = 'rail' }

$run = Invoke-Replay 'close' @($wait, @{ at = 100; close = 'main' }, @{ at = 110; gone = 'main' }) -Extra '--report-float'
Check ($run.Code -eq 0 -and -not $run.Err) "close then gone main exits 0 with nothing on stderr (exit $($run.Code), stderr [$($run.Err -join ' | ')])"
Check ((Steps $run) -join ',' -eq 'replay step=0 wait,replay step=1 close,replay step=2 gone') "close then gone main prints every step line ($((Steps $run) -join ', '))"
Check ($run.Out[-1] -like 'clock-offset=*') "the quit hook ran after the main window closed (last line $($run.Out[-1]))"
$float = @($run.Out | Where-Object { $_ -like 'float *' } | ForEach-Object { $_ -replace '^float snapshot=\d+ ' -replace ' unix-ms=\d+$' })
Check ($float.Count -eq 1 -and $float[0] -eq 'main=shown icon=off popup=closed tray=off hotkey=off hotkey-status=off') "--report-float under --no-companion prints one state with everything off ($($float -join ' | '))"

$run = Invoke-Replay 'after-close' @($wait, @{ at = 100; close = 'main' }, @{ at = 110; gone = 'main' }, @{ at = 120; key = 'a' })
Check ($run.Code -eq 3) "a step left after the main window is destroyed exits 3 (exit $($run.Code))"
Check ($run.Err -contains 'replay step=3 key failed: the main window was destroyed') "it names the step and the destroyed window ($($run.Err -join ' | '))"
Check ((Steps $run) -contains 'replay step=2 gone') 'the gone main before it still passed'

$run = Invoke-Replay 'os' @($wait, @{ at = 10; os = 'hotkey' })
Check ($run.Code -eq 3 -and $run.Err -contains 'replay step=1 os failed: the app ignored it: the companion is off') "an os step the app ignores fails and says why ($($run.Err -join ' | '))"
$run = Invoke-Replay 'os-expected' @($wait, @{ at = 10; os = 'hotkey'; expect = 'ignored' }, @{ at = 20; quit = $true })
Check ($run.Code -eq 0 -and (Steps $run) -contains 'replay step=1 os') "an os step that expects to be ignored passes when it is (exit $($run.Code), $($run.Err -join ' | '))"

$run = Invoke-Replay 'popup-click' @($wait, @{ at = 10; click = 'popup-field'; window = 'popup' })
Check ($run.Code -eq 3 -and $run.Err -contains 'replay step=1 click failed: the popup window is not open') "a click on a window not open fails and names it ($($run.Err -join ' | '))"

$run = Invoke-Replay 'icon-wait' @($wait, @{ at = 10; wait = 'icon'; window = 'icon' })
Check ($run.Code -eq 3 -and $run.Err -contains 'replay step=1 wait failed: the icon window is not open after 2 seconds') "a wait on a window not open gives up after 2 s and names it ($($run.Err -join ' | '))"

$run = Invoke-Replay 'gone-never' @($wait, @{ at = 10; gone = 'popup' })
Check ($run.Code -eq 3 -and $run.Err -contains 'replay step=1 gone failed: the popup window was never open in this run') "gone on a window that was never open fails ($($run.Err -join ' | '))"

$run = Invoke-Replay 'unknown-key' @($wait, @{ at = 10; text = 'x'; windw = 'popup' })
Check ($run.Code -eq 2 -and -not $run.Out -and ($run.Err -join ' ') -like '*step 1: text takes no windw') "a step with a key its kind does not read is refused before the app starts (exit $($run.Code): $($run.Err -join ' | '))"

$started = [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds()
$run = Invoke-Replay 'gone-shown' @($wait, @{ at = 10; gone = 'main' })
$took = [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds() - $started
Check ($run.Code -eq 3 -and $run.Err -contains 'replay step=1 gone failed: the main window still shows after 2 seconds') "gone on a window that stays fails ($($run.Err -join ' | '))"
Check ($took -ge 2000) "gone waited its 2 s first ($took ms)"

$hide = {
    param($line, $p)
    if ($line -match '^replay step=0 ') {
        $h = Wait-Window -ProcessId $p.Id
        [ReplayShow]::ShowWindow($h, $SW_HIDE) | Out-Null
    }
}
$run = Invoke-Replay 'hidden-key' @($wait, @{ at = 1000; key = 'a' }) -OnLine $hide
Check ($run.Code -eq 3 -and $run.Err -contains 'replay step=1 key failed: the main window is hidden') "a key on the hidden main window fails ($($run.Err -join ' | '))"

$script:shownAt = $null
$hideThenShow = {
    param($line, $p)
    if ($line -match '^replay step=0 ') {
        $h = Wait-Window -ProcessId $p.Id
        [ReplayShow]::ShowWindow($h, $SW_HIDE) | Out-Null
        Start-Sleep -Milliseconds 1500
        $script:shownAt = [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds()
        [ReplayShow]::ShowWindow($h, $SW_SHOWNOACTIVATE) | Out-Null
    }
}
$run = Invoke-Replay 'hidden-wait' @($wait, @{ at = 1000; wait = 'rail' }, @{ at = 1010; quit = $true }) -OnLine $hideThenShow
$waited = $run.Out | Where-Object { $_ -match '^replay step=1 wait unix-ms=(\d+)$' } | ForEach-Object { [long]$Matches[1] }
Check ($run.Code -eq 0 -and -not $run.Err) "a wait on the hidden main window passes once it shows (exit $($run.Code), stderr [$($run.Err -join ' | ')])"
Check ($waited -and $waited -ge $script:shownAt) "the wait ended after the window showed again (wait $waited, shown $script:shownAt)"

if ($script:failures) {
    "check-replay failed: $script:failures of $($script:failures + $script:passes) checks"
    exit 1
}
"check-replay passed: $script:passes checks"
