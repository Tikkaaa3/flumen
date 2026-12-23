# The middle button on a PDF, in the running app: it only autoscrolls, never
# pans with the grab hand. A middle click starts autoscroll that keeps going
# after the button goes up; a middle press held and dragged scrolls by
# speed, not as far as the pointer moved, and stops when the button goes up.
#   pwsh -File scripts/check-pdf-autoscroll.ps1
# It sends no input through Windows and never takes the foreground. Each
# launch uses a scratch data folder and scratch profile folders, drives the
# window with --replay, and reads --report-pdf.
param(
    [string]$Exe = 'target\release\flumen.exe',
    [string]$Data = (Join-Path ([IO.Path]::GetTempPath()) 'flumen-check-pdf-autoscroll')
)
$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)

& "$PSScriptRoot\fetch-pdfium.ps1"
cargo build --release -q -p flumen --bins --examples
if ($LASTEXITCODE -ne 0) { throw 'build failed' }
$exePath = (Resolve-Path $Exe).Path
$examples = Join-Path (Split-Path $exePath -Parent) 'examples'
$utf8 = [Text.UTF8Encoding]::new($false)

$script:failures = 0
function Check([bool]$ok, [string]$what) {
    if ($ok) { "PASS $what" } else { "FAIL $what"; $script:failures++ }
}

Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $Data | Out-Null
$paper = Join-Path $Data 'paper.pdf'
& "$examples\make_pdf.exe" $paper 12 'zebra=3' | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'make_pdf failed' }

# Runs `steps` after the PDF has opened, and returns the last pdf-view line.
function Invoke-Run([string]$name, [object[]]$steps) {
    $dir = Join-Path $Data $name
    $userDir = Join-Path $dir 'profile'
    New-Item -ItemType Directory -Force (Join-Path $userDir 'AppData\Roaming'), (Join-Path $userDir 'AppData\Local') | Out-Null
    $open = @(
        @{ at = 0; wait = 'home-content' },
        @{ at = 50; pdf = 'open'; path = $paper },
        @{ at = 100; wait = 'pdf-ready' }
    )
    $replay = Join-Path $dir 'replay.json'
    [IO.File]::WriteAllText($replay, (ConvertTo-Json -InputObject @($open + $steps) -Depth 6 -Compress), $utf8)
    $psi = [Diagnostics.ProcessStartInfo]::new($exePath)
    foreach ($a in @('--no-companion', '--data-dir', (Join-Path $dir 'data'), '--no-activate', '--window-size', '1100x800', '--replay', $replay, '--report-pdf')) { $psi.ArgumentList.Add($a) }
    $psi.Environment['USERPROFILE'] = $userDir
    $psi.Environment['HOME'] = $userDir
    $psi.Environment['APPDATA'] = Join-Path $userDir 'AppData\Roaming'
    $psi.Environment['LOCALAPPDATA'] = Join-Path $userDir 'AppData\Local'
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.StandardOutputEncoding = $utf8
    $psi.UseShellExecute = $false
    $p = [Diagnostics.Process]::Start($psi)
    $stdout = $p.StandardOutput.ReadToEndAsync()
    $stderr = $p.StandardError.ReadToEndAsync()
    try {
        if (-not $p.WaitForExit(60000)) { throw "flumen did not quit after $name" }
    } finally {
        if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
    }
    $err = $stderr.Result.Trim()
    if ($p.ExitCode -ne 0 -or $err) { throw "flumen exited $($p.ExitCode) after ${name}: $err" }
    @($stdout.Result -split "`r?`n" | Where-Object { $_ -like 'pdf-view *' }) | Select-Object -Last 1
}

function Scroll([string]$line) { [double]([regex]::Match($line, ' scroll=(\S+) ').Groups[1].Value) }
function Running([string]$line) { [regex]::Match($line, ' autoscroll=(\S+) ').Groups[1].Value -eq 'true' }

# 1. A middle click, then the pointer 150 pixels below the mark for 0.8 s.
$click = Invoke-Run 'click' @(
    @{ at = 900; click = 'pdf-view'; button = 'middle' },
    @{ at = 1000; hover = 'pdf-view'; by = @(0, 150) },
    @{ at = 1800; hover = 'pdf-view'; by = @(0, 150) },
    @{ at = 1850; quit = $true }
)
Check ((Scroll $click) -gt 600) "a middle click autoscrolls toward the pointer (scroll $(Scroll $click))"
Check (Running $click) 'and keeps going after the button went up'

# 2. A middle press dragged 150 pixels down and held there 0.6 s, then let go.
$drag = Invoke-Run 'drag' @(
    @{ at = 900; press = 'pdf-view'; button = 'middle'; by = @(0, 150); after = 600 },
    @{ at = 2000; quit = $true }
)
$dragged = Scroll $drag
Check ($dragged -gt 450) "a middle drag scrolls by speed, past the 150 pixels a grab would move (scroll $dragged)"
Check (-not (Running $drag)) 'and stops when the button goes up'

# 3. The same, then the pointer stays 150 pixels down a second longer.
$after = Invoke-Run 'after' @(
    @{ at = 900; press = 'pdf-view'; button = 'middle'; by = @(0, 150); after = 600 },
    @{ at = 2000; hover = 'pdf-view'; by = @(0, 150) },
    @{ at = 3000; hover = 'pdf-view'; by = @(0, 150) },
    @{ at = 3050; quit = $true }
)
Check ([math]::Abs((Scroll $after) - $dragged) -lt 600) "nothing scrolls once it is let go ($(Scroll $after) against $dragged)"

if ($script:failures) { throw "$script:failures check(s) failed" }
'all PDF autoscroll checks passed'
