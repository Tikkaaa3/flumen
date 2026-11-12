# Drives the Spaces fold end to end.
#   pwsh -File scripts/check-fold.ps1
# Run `cargo build --release` first. Input goes only to the Focus window
# (see win.ps1). When another window holds the foreground, a step waits and
# retries; it never sends to that window.
#
# The list's rows sit in a band below the header. With a Space open that
# band is the open Space's empty surface, so it holds no ink. The check
# counts ink there in PrintWindow captures, at the window's own DPI.
param(
    [string]$Exe = 'target\release\focus.exe',
    [string]$Data = (Join-Path ([IO.Path]::GetTempPath()) 'focus-check-fold'),
    [string]$Out = (Join-Path ([IO.Path]::GetTempPath()) 'focus-check-fold-out')
)

$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)
. "$PSScriptRoot\win.ps1"

$exePath = (Resolve-Path $Exe).Path
$script:failures = 0
function Check([bool]$ok, [string]$what) {
    if ($ok) { "PASS $what" } else { "FAIL $what"; $script:failures++ }
}

function Retry([scriptblock]$send) {
    for ($try = 1; ; $try++) {
        try { & $send; return }
        catch {
            if ($try -ge 30 -or "$_" -notlike 'not sent*') { throw }
            Start-Sleep -Seconds 2
        }
    }
}

function Key($h, [string]$combo) { Retry { Send-Key $h $combo }; Start-Sleep -Milliseconds 150 }
function Write-Chars($h, [string]$text) {
    foreach ($ch in $text.ToCharArray()) { Retry { Send-Typed $h "$ch" 0 } }
    Start-Sleep -Milliseconds 150
}
# Logical pixels, as in the layout code.
function Click($h, [double]$x, [double]$y) {
    $s = [FocusWin]::Dpi($h) / 96.0
    Retry { Click-Client $h ([int]($x * $s)) ([int]($y * $s)) }
    Start-Sleep -Milliseconds 300
}

function Start-Focus {
    $p = Start-Process -FilePath $exePath -ArgumentList @('--no-companion', '--data-dir', "`"$Data`"") -PassThru
    $h = Wait-Window -ProcessId $p.Id
    Start-Sleep -Milliseconds 1500
    return $p, $h
}

function Stop-Focus($p, $h) {
    Key $h 'Alt+F4'
    if (-not $p.WaitForExit(10000)) { throw 'focus did not quit after Alt+F4' }
}

# Pixels in the row band that differ from the band's commonest colour by
# more than 48 in any channel.
function Get-RowInk($h, [string]$name) {
    $path = "$Out\$name.png"
    Save-WindowShot $h $path
    $s = [FocusWin]::Dpi($h) / 96.0
    $bmp = [Drawing.Bitmap]::new($path)
    try {
        $x0 = [int](200 * $s); $x1 = [int](360 * $s)
        $y0 = [int](250 * $s); $y1 = [int](520 * $s)
        $counts = @{}
        for ($y = $y0; $y -lt $y1; $y += 2) {
            for ($x = $x0; $x -lt $x1; $x += 2) {
                $c = $bmp.GetPixel($x, $y).ToArgb()
                $counts[$c] = 1 + [int]$counts[$c]
            }
        }
        $bg = [Drawing.Color]::FromArgb(($counts.GetEnumerator() | Sort-Object Value -Descending | Select-Object -First 1).Key)
        $ink = 0
        for ($y = $y0; $y -lt $y1; $y += 2) {
            for ($x = $x0; $x -lt $x1; $x += 2) {
                $c = $bmp.GetPixel($x, $y)
                if ([Math]::Abs($c.R - $bg.R) -gt 48 -or [Math]::Abs($c.G - $bg.G) -gt 48 -or [Math]::Abs($c.B - $bg.B) -gt 48) { $ink++ }
            }
        }
        return $ink
    } finally { $bmp.Dispose() }
}

function Get-Dump {
    $dump = cargo run --release -q -p focus-store --example dump -- $Data 2>$null
    if ($LASTEXITCODE -ne 0) { throw 'dump failed' }
    return @($dump)
}

$ListInk = 40
$newPages = @(263, 110)
$newCanvas = @(401, 110)
$firstRow = @(260, 168)
$back = @(226, 74)

Remove-Item -Recurse -Force $Data, $Out -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $Data, $Out | Out-Null
cargo run --release -q -p focus-store --example seed -- $Data 12
if ($LASTEXITCODE -ne 0) { throw 'seeding failed' }

$p, $h = Start-Focus
try {
    $ink = Get-RowInk $h '1-seeded-canvas'
    Check ($ink -eq 0) "the seeded open Canvas Space starts folded (row ink $ink)"
    Key $h 'Ctrl+2'
    $ink = Get-RowInk $h '2-list'
    Check ($ink -gt $ListInk) "Ctrl+2 on an open Space brings the list back (row ink $ink)"

    Click $h @newPages
    Write-Chars $h 'Fold check'
    Key $h 'Enter'
    Write-Chars $h 'abcdef'
    1..3 | ForEach-Object { Key $h 'Left' }
    $ink = Get-RowInk $h '3-pages-folded'
    Check ($ink -eq 0) "a new Pages Space folds the list away (row ink $ink)"

    Key $h 'Ctrl+2'
    $ink = Get-RowInk $h '4-list'
    Check ($ink -gt $ListInk) "Ctrl+2 brings the list back (row ink $ink)"
    Click $h @firstRow
    $ink = Get-RowInk $h '5-reopened'
    Check ($ink -eq 0) "opening the Space again folds the list (row ink $ink)"
    Write-Chars $h 'X'
    Stop-Focus $p $h
} finally {
    if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
}

$dump = Get-Dump
$at = [Array]::IndexOf($dump, 'space "Fold check"')
Check ($at -ge 0) 'Enter in the title field kept the typed title'
Check ($at -ge 0 -and $dump[$at + 1] -eq 'p [] "abcXdef"') "the caret survived Back: typing after reopening landed at abc|def (got $(if ($at -ge 0) { $dump[$at + 1] }))"

$p, $h = Start-Focus
try {
    $ink = Get-RowInk $h '6-relaunch-pages'
    Check ($ink -eq 0) "quitting with the Pages Space open reopens it folded (row ink $ink)"
    Key $h 'Ctrl+2'
    Click $h @newCanvas
    $ink = Get-RowInk $h '7-canvas-folded'
    Check ($ink -eq 0) "a new Canvas Space folds the list away (row ink $ink)"
    Click $h @back
    $ink = Get-RowInk $h '8-back-arrow'
    Check ($ink -gt $ListInk) "the back arrow brings the list back (row ink $ink)"
    Key $h 'Ctrl+1'
    $ink = Get-RowInk $h '9-home'
    Check ($ink -eq 0) "Ctrl+1 after Back shows Home (row ink $ink)"
    Key $h 'Ctrl+2'
    $ink = Get-RowInk $h '10-list-from-home'
    Check ($ink -gt $ListInk) "Ctrl+2 from Home returns to the list (row ink $ink)"
    Click $h @firstRow
    $ink = Get-RowInk $h '11-canvas-reopened'
    Check ($ink -eq 0) "opening the Canvas Space folds the list (row ink $ink)"
    Key $h 'Ctrl+3'
    Key $h 'Ctrl+2'
    $ink = Get-RowInk $h '12-canvas-from-focus'
    Check ($ink -eq 0) "Ctrl+2 from another page returns to the open Space (row ink $ink)"
    Stop-Focus $p $h
} finally {
    if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
}

$p, $h = Start-Focus
try {
    $ink = Get-RowInk $h '13-relaunch-canvas'
    Check ($ink -eq 0) "quitting with the Canvas Space open reopens it folded (row ink $ink)"
    Click $h @back
    Stop-Focus $p $h
} finally {
    if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
}

$p, $h = Start-Focus
try {
    $ink = Get-RowInk $h '14-relaunch-list'
    Check ($ink -gt $ListInk) "quitting from the list reopens on the list (row ink $ink)"
    Stop-Focus $p $h
} finally {
    if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
}

"screenshots in $Out"
if ($script:failures -gt 0) { "check-fold failed: $script:failures"; exit 1 }
'check-fold passed'
