param(
    [Parameter(Mandatory)] [string]$Exe,
    [int]$Runs = 9,
    [int]$IdleSeconds = 20,
    [string[]]$ExtraArgs = @(),
    # For a build from before --no-companion.
    [switch]$BeforeCompanion
)

$ErrorActionPreference = 'Stop'
if ($ExtraArgs -notcontains '--data-dir') {
    throw 'pass -ExtraArgs @(''--data-dir'', <scratch folder>) so the runs never open %APPDATA%\Flumen'
}
if (-not $BeforeCompanion) { $ExtraArgs = @('--no-companion') + $ExtraArgs }
$exePath = (Resolve-Path $Exe).Path

function Get-Median([double[]]$xs) {
    $s = $xs | Sort-Object
    $n = $s.Count
    if ($n % 2) { $s[[int][math]::Floor($n / 2)] } else { ($s[$n / 2 - 1] + $s[$n / 2]) / 2 }
}

$wall = @(); $inApp = @(); $failures = 0
for ($i = 0; $i -lt $Runs; $i++) {
    $psi = [Diagnostics.ProcessStartInfo]::new($exePath)
    foreach ($a in @('--exit-after-first-frame') + $ExtraArgs) { $psi.ArgumentList.Add($a) }
    $psi.RedirectStandardOutput = $true
    $psi.UseShellExecute = $false
    $sw = [Diagnostics.Stopwatch]::StartNew()
    $p = [Diagnostics.Process]::Start($psi)
    $line = $null
    while ($null -ne ($l = $p.StandardOutput.ReadLine())) {
        if ($l -match 'first-frame-ms=([\d.]+)') { $line = $l; $wall += $sw.Elapsed.TotalMilliseconds; $inApp += [double]$Matches[1] }
    }
    if (-not $p.WaitForExit(15000)) { $p.Kill(); $failures++ }
    if (-not $line) { $failures++ }
    Start-Sleep -Milliseconds 300
}

"runs=$Runs failures=$failures"
"launch-to-first-frame-ms median=$('{0:N1}' -f (Get-Median $wall)) min=$('{0:N1}' -f ($wall | Measure-Object -Minimum).Minimum) max=$('{0:N1}' -f ($wall | Measure-Object -Maximum).Maximum)"
"main-to-first-frame-ms   median=$('{0:N1}' -f (Get-Median $inApp)) min=$('{0:N1}' -f ($inApp | Measure-Object -Minimum).Minimum) max=$('{0:N1}' -f ($inApp | Measure-Object -Maximum).Maximum)"

if ($IdleSeconds -gt 0) {
    $p = Start-Process -FilePath $exePath -ArgumentList $ExtraArgs -PassThru
    Start-Sleep -Seconds 5
    $p.Refresh(); $cpu0 = $p.TotalProcessorTime.TotalMilliseconds
    Start-Sleep -Seconds $IdleSeconds
    $p.Refresh(); $cpu1 = $p.TotalProcessorTime.TotalMilliseconds
    $cores = [Environment]::ProcessorCount
    $pct = ($cpu1 - $cpu0) / ($IdleSeconds * 1000) * 100
    "idle-cpu-ms-over-${IdleSeconds}s=$('{0:N1}' -f ($cpu1 - $cpu0)) idle-cpu-percent-of-one-core=$('{0:N2}' -f $pct) cores=$cores"
    "working-set-mb=$('{0:N1}' -f ($p.WorkingSet64 / 1MB)) private-mb=$('{0:N1}' -f ($p.PrivateMemorySize64 / 1MB)) threads=$($p.Threads.Count)"
    Stop-Process -Id $p.Id
}
"exe-size-mb=$('{0:N1}' -f ((Get-Item $exePath).Length / 1MB))"
