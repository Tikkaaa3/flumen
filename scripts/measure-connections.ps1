# One quick measured run of dragging a connected box: 200 boxes, 300
# connections, and the box dragged holds 20 of them. Prints the editor's own
# work per frame during the drag against the 16 ms limit.
#   pwsh -File scripts/measure-connections.ps1
# It sends no input through Windows. The launch passes --no-activate, which
# caps an inactive window's frame rate, so the number is the work a frame
# takes, not the time between frames.
param(
    [string]$Exe = 'target\release\flumen.exe',
    [string]$Data = (Join-Path ([IO.Path]::GetTempPath()) 'flumen-measure-connections'),
    [int]$Moves = 240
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
$seeded = & $seedExe $dir --canvas-linked
if ($LASTEXITCODE -ne 0) { throw 'seeding failed' }
"seed: $seeded"
if ($seeded -notmatch 'hub seq=(\d+) at (-?[\d.]+),(-?[\d.]+) width=([\d.]+)') { throw "the seed named no hub: $seeded" }
$hubSeq = $Matches[1]
$hubX = [double]::Parse($Matches[2], $invariant); $hubY = [double]::Parse($Matches[3], $invariant); $hubW = [double]::Parse($Matches[4], $invariant)

# The seed gives the canvas the view a new one opens at: 100%, with its
# origin 40 px in from the view's corner. A touchpad pan brings the hub's
# text to 120 px down the view, wherever the seed put it, and its grip is
# the card's padding just above that, 12 units tall.
$panX = 200 - ($hubX + 40)
$panY = 120 - ($hubY + 40)
$grip = @((200 + $hubW / 2), (120 - 7))
$steps = [Collections.Generic.List[object]]::new()
$t = 2500
$steps.Add(@{ at = $t; touchpad = @{ dx = $panX; dy = $panY } }); $t += 700
$steps.Add(@{ at = $t; move = @{ x = $grip[0]; y = $grip[1] } }); $t += 100
$steps.Add(@{ at = $t; down = @{ x = $grip[0]; y = $grip[1] } }); $t += 100
for ($k = 1; $k -le $Moves; $k++) {
    $swing = 120 * [Math]::Sin($k / 12)
    $steps.Add(@{ at = $t; move = @{ x = [Math]::Round($grip[0] + 60 + $swing, 1); y = [Math]::Round($grip[1] + 40 + $swing / 2, 1) } })
    $t += 16
}
$steps.Add(@{ at = $t; up = @{ x = $grip[0] + 60; y = $grip[1] + 40 } }); $t += 600
$steps.Add(@{ at = $t; quit = $true })
$replay = Join-Path $Data 'drag.json'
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
    if (-not $p.WaitForExit(120000)) { throw 'flumen did not quit' }
} finally {
    if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
}
if ($err.Result.Trim()) { throw "flumen complained: $($err.Result)" }
# The run counts only if the drag really carried the hub.
$hubLines = @($out.Result -split "`r?`n" | Where-Object { $_ -match "^canvas-box seq=$hubSeq " })
if ($hubLines[-1] -notmatch 'origin=(-?[\d.]+),(-?[\d.]+) ') { throw 'the report names no hub' }
$movedX = [double]::Parse($Matches[1], $invariant) - $hubX; $movedY = [double]::Parse($Matches[2], $invariant) - $hubY
if ([Math]::Abs($movedX - 60) -gt 0.5 -or [Math]::Abs($movedY - 40) -gt 0.5) { throw "the drag did not carry the hub: it moved $movedX,$movedY" }
if (-not ($out.Result -match 'pointer=moving')) { throw 'no frame showed the hub moving' }
"the hub moved by $movedX,$movedY over $Moves pointer moves"
$lines = @($out.Result -split "`r?`n" | Where-Object { $_ -match '^(editor-frame-ms|later-frame-ms|prepare-ms|paint-ms) ' })
$lines
$later = @($lines | Where-Object { $_ -like 'later-frame-ms *' })[0]
if ($later -notmatch 'max=([\d.]+)') { throw 'no later-frame-ms line' }
$worst = [double]::Parse($Matches[1], $invariant)
"worst frame during the drag: $worst ms against the 16 ms limit: $(if ($worst -lt 16) { 'meets' } else { 'misses' })"
Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
