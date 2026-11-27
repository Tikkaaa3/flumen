# One quick measured run for M17a, on a quiet PC.
#   pwsh -File scripts/measure-pdfs.ps1
# 1. Opens a generated 300-page PDF and prints its opening time, from the
#    open to the first page painted, then scrolls through it with the wheel
#    and prints the worst frame's own work in the PDF pane (render and
#    paint) against M0's frame rule of 16 ms.
# 2. Links 20 generated PDFs and prints what the data folder grew by: only
#    flumen.db may grow, since a linked PDF is a database row and never a
#    copy.
# It sends no input through Windows and never takes the foreground: every
# launch passes --no-activate, which caps the window's frame rate, so the
# frames are timed by their own work and not by the gap between them.
param(
    [string]$Exe = 'target\release\flumen.exe',
    [string]$Data = (Join-Path ([IO.Path]::GetTempPath()) 'flumen-measure-pdfs'),
    [int]$Pages = 300
)

$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)

& "$PSScriptRoot\fetch-pdfium.ps1"
cargo build --release -q -p flumen -p flumen-store --bins --examples
if ($LASTEXITCODE -ne 0) { throw 'build failed' }
$exePath = (Resolve-Path $Exe).Path
$examples = Join-Path (Split-Path $exePath -Parent) 'examples'
$utf8 = [Text.UTF8Encoding]::new($false)
$invariant = [Globalization.CultureInfo]::InvariantCulture

function Save-Replay([string]$name, [object[]]$steps, [int]$gap = 120) {
    $t = 0
    $timed = foreach ($s in $steps) {
        if ($s.Contains('pause')) { $t += $s.pause; continue }
        $s.at = $t; $t += $gap; $s
    }
    $timed = @($timed) + @{ at = $t + 500; quit = $true }
    $path = Join-Path $Data "$name.json"
    [IO.File]::WriteAllText($path, (ConvertTo-Json -InputObject @($timed) -Depth 6 -Compress), $utf8)
    $path
}

function Invoke-Flumen([string]$dir, [string]$replay) {
    $psi = [Diagnostics.ProcessStartInfo]::new($exePath)
    foreach ($a in @('--no-companion', '--data-dir', $dir, '--no-activate', '--replay', $replay, '--report-pdf')) { $psi.ArgumentList.Add($a) }
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.StandardOutputEncoding = $utf8
    $psi.UseShellExecute = $false
    $p = [Diagnostics.Process]::Start($psi)
    $stdout = $p.StandardOutput.ReadToEndAsync()
    $stderr = $p.StandardError.ReadToEndAsync()
    if (-not $p.WaitForExit(180000)) { Stop-Process -Id $p.Id -Force; throw "flumen did not quit after $replay" }
    if ($p.ExitCode -ne 0) { throw "flumen exited $($p.ExitCode) after ${replay}: $($stderr.Result)" }
    @($stdout.Result -split "`r?`n" | Where-Object { $_ })
}

# Every file under the data folder with its size, by its path inside it.
function Get-Sizes([string]$dir) {
    $sizes = @{}
    foreach ($f in Get-ChildItem $dir -Recurse -File -ErrorAction SilentlyContinue) {
        $sizes[$f.FullName.Substring($dir.Length).TrimStart('\')] = $f.Length
    }
    $sizes
}

Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $Data | Out-Null
$files = Join-Path $Data 'files'
New-Item -ItemType Directory -Force $files | Out-Null

# 1. A 300-page PDF: opening time and the worst frame while scrolling.
$big = Join-Path $files 'big.pdf'
& "$examples\make_pdf.exe" $big $Pages 'needle=250' | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'make_pdf failed' }
"pdf $Pages pages, $('{0:N0}' -f (Get-Item $big).Length) bytes"
$steps = @(
    @{ wait = 'note-name' }
    @{ pdf = 'open'; path = $big }
    @{ wait = 'pdf-ready' }
    @{ pause = 500 }
    foreach ($k in 1..80) { @{ scroll = 'pdf-view'; notches = 6 } }
    foreach ($k in 1..20) { @{ key = 'pagedown' } }
    foreach ($k in 1..40) { @{ scroll = 'pdf-view'; notches = -6 } }
)
$lines = Invoke-Flumen (Join-Path $Data 'big') (Save-Replay 'big' $steps 40)
$open = @($lines | Where-Object { $_ -like 'pdf-first-page *' })[0]
$frames = @($lines | Where-Object { $_ -like 'pdf-frames *' })[0]
$renders = @($lines | Where-Object { $_ -like 'pdf-renders *' })[0]
$view = @($lines | Where-Object { $_ -like 'pdf-view *' })[0]
"open: $open"
"frames while scrolling: $frames"
"renders: $renders"
"pane at quit: $view"
if ($frames -match 'worst-ms=([\d.]+)') {
    $worst = [double]::Parse($Matches[1], $invariant)
    $verdict = if ($worst -lt 16) { 'within' } else { 'over' }
    "RESULT worst frame $worst ms, $verdict the 16 ms frame rule"
}
if ($open -match 'open-ms=([\d.]+)') { "RESULT opening time $($Matches[1]) ms from the open to the first page painted" }

# 2. Twenty linked PDFs grow only flumen.db.
$dir = Join-Path $Data 'linked'
$null = Invoke-Flumen $dir (Save-Replay 'empty' @(@{ wait = 'note-name' }, @{ pause = 300 }))
$before = Get-Sizes $dir
$steps = @(
    @{ wait = 'note-name' }
    foreach ($k in 1..20) {
        $path = Join-Path $files "linked-$k.pdf"
        & "$examples\make_pdf.exe" $path (2 + $k % 5) | Out-Null
        @{ pdf = 'open'; path = $path }
        @{ pause = 150 }
    }
    @{ pause = 1500 }
)
$lines = Invoke-Flumen $dir (Save-Replay 'linked' $steps)
$added = @($lines | Where-Object { $_ -like 'pdf-added kind=new *' }).Count
$after = Get-Sizes $dir
$grew = foreach ($name in @($after.Keys + $before.Keys | Sort-Object -Unique)) {
    $was = if ($before.ContainsKey($name)) { $before[$name] } else { 0 }
    $now = if ($after.ContainsKey($name)) { $after[$name] } else { 0 }
    if ($now -ne $was) { [pscustomobject]@{ Name = $name; By = $now - $was } }
}
"linked $added PDFs; files that changed size: $(@($grew | ForEach-Object { "$($_.Name) $('{0:+#;-#;0}' -f $_.By) bytes" }) -join ', ')"
$others = @($grew | Where-Object { $_.Name -notlike 'flumen.db*' -and $_.Name -ne 'tabs.json' })
$copies = Test-Path (Join-Path $dir 'pdfs')
"RESULT $added linked PDFs grew the data folder by $('{0:N0}' -f (($grew | Measure-Object By -Sum).Sum)) bytes; besides flumen.db and tabs.json $($others.Count) files changed, and the copies folder $(if ($copies) { 'exists' } else { 'was never made' })"
if ($added -ne 20 -or $others.Count -or $copies) { 'MEASURE FAILED: linking wrote more than database rows'; exit 1 }
Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
