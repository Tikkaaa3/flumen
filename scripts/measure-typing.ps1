# Measures typing latency on the seeded 20-page document.
#   pwsh -File scripts/measure-typing.ps1
# Seeds a fresh data folder, launches flumen.exe with --report-latency,
# clicks in the middle of the document, sends mixed characters, Enters, and
# Backspaces at a fixed interval, quits with Alt+F4, and prints the
# edit-latency line. Run `cargo build --release` first. Input goes only to
# the Flumen window (see win.ps1); the run stops if it loses the foreground.
param(
    [string]$Exe = 'target\release\flumen.exe',
    [string]$Data = (Join-Path ([IO.Path]::GetTempPath()) 'flumen-measure-typing'),
    [int]$Count = 300,
    [int]$IntervalMs = 40
)

$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)
. "$PSScriptRoot\win.ps1"

$exePath = (Resolve-Path $Exe).Path
Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $Data | Out-Null
cargo run --release -q -p flumen-store --example seed -- $Data --document 20
if ($LASTEXITCODE -ne 0) { throw 'seeding failed' }

$psi = [Diagnostics.ProcessStartInfo]::new($exePath)
foreach ($a in @('--no-companion', '--data-dir', $Data, '--report-latency')) { $psi.ArgumentList.Add($a) }
$psi.RedirectStandardOutput = $true
$psi.UseShellExecute = $false
$p = [Diagnostics.Process]::Start($psi)
try {
    $h = Wait-Window -ProcessId $p.Id
    Start-Sleep -Milliseconds 1500
    $client = [FlumenWin]::ClientRect($h)
    Click-Client $h ([int]($client[2] * 0.75)) ([int]($client[3] * 0.5))
    Start-Sleep -Milliseconds 300

    $letters = 'the quiet page holds notes and ideas '
    $sw = [Diagnostics.Stopwatch]::StartNew()
    for ($i = 0; $i -lt $Count; $i++) {
        $due = ($i + 1) * $IntervalMs
        if ($i % 25 -eq 24) { Send-Key $h 'Enter' }
        elseif ($i % 10 -eq 9) { Send-Key $h 'Backspace' }
        else { Send-Typed $h $letters[$i % $letters.Length] 0 }
        while ($sw.ElapsedMilliseconds -lt $due) { Start-Sleep -Milliseconds 1 }
    }
    $sent = $sw.Elapsed.TotalMilliseconds
    Start-Sleep -Milliseconds 500
    Send-Key $h 'Alt+F4'
    if (-not $p.WaitForExit(10000)) { throw 'flumen did not quit after Alt+F4' }
    $out = $p.StandardOutput.ReadToEnd()
    "inputs=$Count interval-ms=$IntervalMs sent-over-ms=$('{0:N0}' -f $sent)"
    $out.Trim()
} finally {
    if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
}
