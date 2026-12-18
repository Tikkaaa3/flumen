# Drives the Pages editor end to end on the seeded 20-page document.
#   pwsh -File scripts/check-pages.ps1
# Run `cargo build --release` first. Input goes only to the Flumen window
# (see win.ps1); a step that can't get the foreground stops the run.
#
# 1. Types every Markdown shortcut, sets marks with Ctrl+B, Ctrl+I, and
#    Ctrl+`, cuts a Shift selection across blocks, pastes it, undoes the
#    paste, undoes and redoes every edit, and clicks a checkbox.
# 2. Screenshots three scroll positions, quits with Alt+F4, relaunches,
#    and checks the screenshots and the dump are unchanged.
# 3. Kills the process during typing and checks the stored text is a
#    prefix of what was typed that holds everything sent more than 150 ms
#    before the kill.
param(
    [string]$Exe = 'target\release\flumen.exe',
    [string]$Data = (Join-Path ([IO.Path]::GetTempPath()) 'flumen-check-pages'),
    [string]$Out = (Join-Path ([IO.Path]::GetTempPath()) 'flumen-check-pages-out')
)

$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)
. "$PSScriptRoot\win.ps1"

$exePath = (Resolve-Path $Exe).Path
$script:failures = 0
function Check([bool]$ok, [string]$what) {
    if ($ok) { "PASS $what" } else { "FAIL $what"; $script:failures++ }
}

function Start-Flumen {
    $p = Start-Process -FilePath $exePath -ArgumentList @('--no-companion', '--data-dir', "`"$Data`"") -PassThru
    $h = Wait-Window -ProcessId $p.Id
    Start-Sleep -Milliseconds 1500
    return $p, $h
}

function Stop-Flumen($p, $h) {
    Send-Key $h 'Alt+F4'
    if (-not $p.WaitForExit(10000)) { throw 'flumen did not quit after Alt+F4' }
}

function Get-Dump {
    $dump = cargo run --release -q -p flumen-store --example dump -- $Data 2>$null
    if ($LASTEXITCODE -ne 0) { throw 'dump failed' }
    return @($dump)
}

function Click-Middle($h) {
    $c = [FlumenWin]::ClientRect($h)
    Click-Client $h ([int]($c[2] * 0.75)) ([int]($c[3] * 0.5))
}

# The page's scrollbar shows while the page moves and fades out about
# 1.3 s after, so each shot waits for it to go.
function Save-Positions($h, [string]$prefix) {
    Send-Key $h 'Ctrl+Home'; Start-Sleep -Milliseconds 1600
    Save-WindowShot $h "$Out\$prefix-top.png"
    1..60 | ForEach-Object { Send-Key $h 'Down' }
    Start-Sleep -Milliseconds 1600
    Save-WindowShot $h "$Out\$prefix-middle.png"
    Send-Key $h 'Ctrl+End'; Start-Sleep -Milliseconds 1600
    Save-WindowShot $h "$Out\$prefix-end.png"
}

function Compare-Shots([string]$a, [string]$b) {
    $x = [Drawing.Bitmap]::new($a); $y = [Drawing.Bitmap]::new($b)
    try {
        if ($x.Width -ne $y.Width -or $x.Height -ne $y.Height) { return -1 }
        $diff = 0
        for ($j = 0; $j -lt $x.Height; $j++) {
            for ($i = 0; $i -lt $x.Width; $i++) {
                if ($x.GetPixel($i, $j).ToArgb() -ne $y.GetPixel($i, $j).ToArgb()) { $diff++ }
            }
        }
        return $diff
    } finally { $x.Dispose(); $y.Dispose() }
}

# A done checkbox's fill is the theme's accent colour, and the caret, the
# only other accent, is at most 2 pixels wide. The box shrinks with the
# page and its tick breaks the middle rows, so this takes the lowest row
# with a run of 3 accent pixels, walks up while the box's columns still
# hold accent, and returns the middle of that box in client pixels.
function Find-DoneCheckbox([string]$shot) {
    $accents = @(0xff6b6b, 0xd42f2f, 0xe8604c, 0xb8372a, 0x9db4ff, 0x365bd1, 0x3459c7, 0x9ab3ff, 0xbc3f32, 0xf78b7e)
    $bmp = [Drawing.Bitmap]::new($shot)
    $isAccent = { param($x, $y) $accents -contains ($bmp.GetPixel($x, $y).ToArgb() -band 0xffffff) }
    try {
        # The Dock's picked tool is accent too; the search starts above it.
        for ($y = $bmp.Height - 110; $y -ge 0; $y--) {
            $run = 0
            for ($x = 0; $x -le $bmp.Width; $x++) {
                if ($x -lt $bmp.Width -and (& $isAccent $x $y)) { $run++; continue }
                if ($run -ge 3) {
                    $left = $x - $run - 1; $right = $x
                    $top = $y
                    while ($top -gt 0 -and @(($left..$right) | Where-Object { & $isAccent $_ ($top - 1) }).Count -gt 0) { $top-- }
                    return @([int](($left + $right) / 2), [int](($top + $y) / 2))
                }
                $run = 0
            }
        }
    } finally { $bmp.Dispose() }
    throw "no done checkbox in $shot"
}

Remove-Item -Recurse -Force $Data, $Out -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $Data, $Out | Out-Null
cargo run --release -q -p flumen-store --example seed -- $Data --document 20
if ($LASTEXITCODE -ne 0) { throw 'seeding failed' }
$seeded = Get-Dump

$p, $h = Start-Flumen
try {
    Click-Middle $h
    Send-Key $h 'Ctrl+End'
    Start-Sleep -Milliseconds 400
    Save-WindowShot $h "$Out\seeded-end.png"
    Send-Key $h 'Enter'
    Send-Typed $h '# Heading one'; Send-Key $h 'Enter'
    Send-Typed $h '## Heading two'; Send-Key $h 'Enter'
    Send-Typed $h '### Heading three'; Send-Key $h 'Enter'
    Send-Typed $h '- bullet one'; Send-Key $h 'Enter'
    Send-Typed $h 'bullet two'; Send-Key $h 'Enter'; Send-Key $h 'Enter'
    Send-Typed $h '1. first'; Send-Key $h 'Enter'
    Send-Typed $h 'second'; Send-Key $h 'Enter'; Send-Key $h 'Enter'
    Send-Typed $h '[] task open'; Send-Key $h 'Enter'
    Send-Typed $h 'task done'; Send-Key $h 'Ctrl+Enter'; Send-Key $h 'Enter'; Send-Key $h 'Enter'
    Send-Typed $h '```let x = 1;'; Send-Key $h 'Enter'; Send-Key $h 'Enter'
    Send-Typed $h 'plain '; Send-Key $h 'Ctrl+B'; Send-Typed $h 'bold'; Send-Key $h 'Ctrl+B'
    Send-Typed $h ' '; Send-Key $h 'Ctrl+I'; Send-Typed $h 'italic'; Send-Key $h 'Ctrl+I'
    Send-Typed $h ' '; Send-Key $h 'Ctrl+Backtick'; Send-Typed $h 'code'; Send-Key $h 'Ctrl+Backtick'
    Send-Key $h 'Enter'; Send-Typed $h 'cut me'
    Send-Key $h 'Shift+Home'; Send-Key $h 'Shift+Left'
    Send-Key $h 'Ctrl+X'; Send-Key $h 'Ctrl+V'
    Start-Sleep -Milliseconds 400
    Save-WindowShot $h "$Out\pasted.png"
    1..200 | ForEach-Object { Send-Key $h 'Ctrl+Z' }
    # The last sheet outlives the undone blocks, so the view stays where
    # the typing left it. Ctrl+Home and Ctrl+End scroll as seeded-end did.
    Send-Key $h 'Ctrl+Home'; Send-Key $h 'Ctrl+End'
    Start-Sleep -Milliseconds 400
    Save-WindowShot $h "$Out\undone.png"
    1..200 | ForEach-Object { Send-Key $h 'Ctrl+Y' }
    Start-Sleep -Milliseconds 400
    Save-WindowShot $h "$Out\redone.png"
    Send-Key $h 'Ctrl+Z'
    Start-Sleep -Milliseconds 400
    Save-WindowShot $h "$Out\edited.png"
    $box = Find-DoneCheckbox "$Out\edited.png"
    Click-Client $h $box[0] $box[1]
    Start-Sleep -Milliseconds 300
    Save-WindowShot $h "$Out\checkbox-clicked.png"
    Click-Middle $h
    Save-Positions $h 'first'
    Stop-Flumen $p $h
} finally {
    if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
}

$diff = Compare-Shots "$Out\seeded-end.png" "$Out\undone.png"
Check ($diff -eq 0) "undoing every edit shows the seeded document again ($diff pixels differ)"
$diff = Compare-Shots "$Out\pasted.png" "$Out\redone.png"
Check ($diff -eq 0) "redoing every edit shows the edited document again ($diff pixels differ)"

$expected = @(
    'h1 [] "Heading one"',
    'h2 [] "Heading two"',
    'h3 [] "Heading three"',
    'bullet [] "bullet one"',
    'bullet [] "bullet two"',
    'number [] "first"',
    'number [] "second"',
    'check [] "task open"',
    'check [] "task done"',
    'code:plain [] "let x = 1;"',
    'p [b6-10 i11-17 c18-22] "plain bold italic code"'
)
$first = Get-Dump
$tail = $first[($first.Count - $expected.Count)..($first.Count - 1)]
Check (($first.Count - $seeded.Count) -eq $expected.Count) "the edits added $($expected.Count) blocks (added $($first.Count - $seeded.Count))"
Check ((Compare-Object $tail $expected -SyncWindow 0).Count -eq 0) 'the added blocks are the expected kinds, marks, and text'
if ((Compare-Object $tail $expected -SyncWindow 0).Count -ne 0) { $tail | ForEach-Object { "  got: $_" } }
Check ((Compare-Object $first[0..($seeded.Count - 1)] $seeded -SyncWindow 0).Count -eq 0) 'the seeded blocks are unchanged'

$p, $h = Start-Flumen
try {
    Click-Middle $h
    Save-Positions $h 'second'
    Stop-Flumen $p $h
} finally {
    if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
}
foreach ($at in 'top', 'middle', 'end') {
    $diff = Compare-Shots "$Out\first-$at.png" "$Out\second-$at.png"
    Check ($diff -eq 0) "the $at screenshot is identical after reopening ($diff pixels differ)"
}
$second = Get-Dump
Check ((Compare-Object $first $second -SyncWindow 0).Count -eq 0) 'the dump is identical after reopening'

# A thread job kills the process while this thread keeps typing. Both read
# the same QueryPerformanceCounter clock.
$typed = -join (1..400 | ForEach-Object { [char](97 + ($_ - 1) % 26) })
$ms = { param($ticks) $ticks * 1000.0 / [Diagnostics.Stopwatch]::Frequency }
$p, $h = Start-Flumen
$sentAt = @()
try {
    Click-Middle $h
    Send-Key $h 'Ctrl+End'; Send-Key $h 'Enter'
    $killer = Start-ThreadJob -ArgumentList $p.Id -ScriptBlock {
        param($id)
        Start-Sleep -Milliseconds 1500
        $at = [Diagnostics.Stopwatch]::GetTimestamp()
        Stop-Process -Id $id -Force
        $at
    }
    foreach ($ch in $typed.ToCharArray()) {
        if ($p.HasExited) { break }
        try { Send-Typed $h $ch 0 } catch { break }
        $sentAt += [Diagnostics.Stopwatch]::GetTimestamp()
        Start-Sleep -Milliseconds 5
    }
    $killedAt = Receive-Job $killer -Wait -AutoRemoveJob
    $p.WaitForExit(5000) | Out-Null
} finally {
    if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
}
$after = Get-Dump
$kept = if ($after[-1] -match '^p \[\] "([a-z]*)"$') { $Matches[1] } else { $null }
$safe = @($sentAt | Where-Object { (& $ms ($killedAt - $_)) -gt 150 }).Count
$sentBeforeKill = @($sentAt | Where-Object { $_ -lt $killedAt }).Count
"typed $sentBeforeKill characters before the kill"
Check ($sentBeforeKill -lt $typed.Length) 'the kill came while typing continued'
Check ($safe -ge 50) "at least 50 characters went in more than 150 ms before the kill ($safe)"
Check ($null -ne $kept -and $typed.StartsWith($kept)) "the stored text is a prefix of what was typed (kept $($kept.Length) of $($typed.Length))"
Check ($kept.Length -ge $safe) "it holds every character sent more than 150 ms before the kill ($safe)"
Check ((Compare-Object $after[0..($second.Count - 1)] $second -SyncWindow 0).Count -eq 0) 'the blocks before the typing are unchanged'

"screenshots in $Out"
if ($script:failures -gt 0) { "check-pages failed: $script:failures"; exit 1 }
'check-pages passed'
