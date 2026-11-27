# One quick measured run of panning a note space that shows 2,000 hand-drawn
# shapes at 100%. Prints the editor's own work per frame during the pan against
# the 16 ms limit. The first frame after the note opens does not count.
#   pwsh -File scripts/measure-drawing.ps1
# It sends no input through Windows. The launch passes --no-activate, which
# caps an inactive window's frame rate, so the number is the work a frame
# takes, not the time between frames.
param(
    [string]$Exe = 'target\release\flumen.exe',
    [string]$Data = (Join-Path ([IO.Path]::GetTempPath()) 'flumen-measure-drawing'),
    [int]$Shapes = 2000,
    [int]$Pans = 240
)

$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)

cargo build --release -q -p flumen -p flumen-store --bins --examples
if ($LASTEXITCODE -ne 0) { throw 'build failed' }
$exePath = (Resolve-Path $Exe).Path
$seedExe = Join-Path (Split-Path $exePath -Parent) 'examples\seed.exe'
$invariant = [Globalization.CultureInfo]::InvariantCulture
$utf8 = [Text.UTF8Encoding]::new($false)

Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $Data | Out-Null
$dir = Join-Path $Data 'space'
$seeded = & $seedExe $dir --shapes-dense $Shapes
if ($LASTEXITCODE -ne 0) { throw 'seeding failed' }
"seed: $seeded"

# Small pans back and forth, so every frame keeps all the shapes in view.
$steps = [Collections.Generic.List[object]]::new()
$t = 4000
for ($k = 1; $k -le $Pans; $k++) {
    $sign = if ($k % 40 -lt 20) { 1 } else { -1 }
    $steps.Add(@{ at = $t; touchpad = @{ dx = 3 * $sign; dy = 2 * $sign } })
    $t += 16
}
$steps.Add(@{ at = $t + 600; quit = $true })
$replay = Join-Path $Data 'pan.json'
[IO.File]::WriteAllText($replay, (ConvertTo-Json -InputObject $steps.ToArray() -Depth 5 -Compress), $utf8)

$psi = [Diagnostics.ProcessStartInfo]::new($exePath)
foreach ($a in @('--no-companion', '--data-dir', $dir, '--no-activate', '--replay', $replay, '--report-latency', '--report-canvas')) { $psi.ArgumentList.Add($a) }
$psi.RedirectStandardOutput = $true
$psi.RedirectStandardError = $true
$psi.UseShellExecute = $false
$p = [Diagnostics.Process]::Start($psi)
$out = $p.StandardOutput.ReadToEndAsync()
$err = $p.StandardError.ReadToEndAsync()
try {
    if (-not $p.WaitForExit(180000)) { throw 'flumen did not quit' }
} finally {
    if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
}
if ($err.Result.Trim()) { throw "flumen complained: $($err.Result)" }
$lines = @($out.Result -split "`r?`n" | Where-Object { $_ -match '^(editor-frame-ms|later-frame-ms|scroll-frame-ms|prepare-ms|paint-ms) ' })
$lines
$later = @($lines | Where-Object { $_ -like 'later-frame-ms *' })[0]
if ($later -notmatch 'max=([\d.]+)') { throw 'no later-frame-ms line' }
$worst = [double]::Parse($Matches[1], $invariant)
"worst frame after the first during the pan: $worst ms against the 16 ms limit: $(if ($worst -lt 16) { 'meets' } else { 'misses' })"
Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
