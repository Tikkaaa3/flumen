# Picking several rows in the notes bar, as a hand does it: Ctrl and Shift
# presses 300 ms apart, each held a moment and moved a few pixels, over a
# PDF, a note space, and a note page, with a heavy note space open. After
# every press the picks must be exactly what was clicked, and each pick must
# show on the next frame. Then Delete sends the picks to the Trash and Undo
# brings them back, and a folder with a note in it, picked by a click,
# goes with Backspace only once the question over the tree is answered.
# Last, a row's Rename turns its name into a field in place: Enter keeps
# the name typed and Esc the old one, and F2 on a picked folder renames it.
# Not a gate: run it by hand after changing the tree.
#
#   pwsh scripts/check-picks.ps1 [-Data <scratch folder>]
#
# Everything runs on a seeded scratch data folder with every home folder
# pointed at scratch, so no real note or setting is read or written.
param([string]$Data = (Join-Path ([IO.Path]::GetTempPath()) 'flumen-check-picks'))
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$exe = Join-Path $root 'target\release\flumen.exe'
$seed = Join-Path $root 'target\release\examples\seed.exe'
foreach ($bin in $exe, $seed) {
    if (-not (Test-Path $bin)) { throw "build it first: $bin (cargo build --release; cargo build --release -p flumen-store --example seed)" }
}

$dir = Join-Path $Data 'data'
$home2 = Join-Path $Data 'home'
Remove-Item -Recurse -Force $dir, $home2 -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $dir, "$home2\AppData\Roaming", "$home2\AppData\Local" | Out-Null
$env:USERPROFILE = $home2; $env:HOME = $home2
$env:APPDATA = "$home2\AppData\Roaming"; $env:LOCALAPPDATA = "$home2\AppData\Local"
foreach ($what in @(@('--notes'), @('--pdfs'), @('--canvas', '400', '--strokes', '400'))) {
    & $seed $dir @what | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "seed $what failed" }
}
[IO.File]::WriteAllText((Join-Path $dir 'tabs.json'), '{"notes_bar":true}')

# The bar lists these at the top level, newest first, with no folder over
# them, so a row's place in the tree is its place in the list.
$canvas = 0; $pdf = 3; $page = 5; $last = 7
function Press([int]$at, [string]$probe, [int]$nth, [string]$mods, [int[]]$by) {
    @{ at = $at; press = $probe; nth = $nth; mods = $mods; ms = 60; by = $by }
}
function Wait([int]$at, [int]$nth) { @{ at = $at; wait = 'tree-picked'; nth = $nth } }
$steps = @(
    @{ at = 0; wait = 'tree-note'; nth = $canvas }
    @{ at = 100; click = 'tree-note'; nth = $canvas }
    @{ at = 2500; wait = 'tree-note'; nth = $last }
    Press 3000 'tree-note' $pdf 'ctrl' @(3, 1); Wait 3001 $pdf
    Press 3300 'tree-note' $canvas 'ctrl' @(-2, 2); Wait 3301 $canvas
    Press 3600 'tree-note' $page 'ctrl' @(3, 0); Wait 3601 $page
    Press 3900 'tree-note' $canvas 'ctrl' @(2, 3); Wait 3901 $pdf; Wait 3902 $page
    Press 4200 'tree-note' $last 'shift' @(3, 0); Wait 4201 $last
    Press 4500 'tree-note' $pdf 'ctrl' @(0, 3); Wait 4501 $page
    # Delete sends the seven picks to the Trash; Undo brings them back.
    @{ at = 5000; key = 'delete' }
    @{ at = 5400; click = 'notice-undo' }
    # A folder with a note in it: a click picks it, Backspace asks, and
    # only Delete in the question sends it, with its note, to the Trash.
    @{ at = 5800; click = 'tree-new-folder' }
    @{ at = 6100; key = 'enter' }
    @{ at = 6400; click = 'folder-more' }
    @{ at = 6700; click = 'folder-new-page' }
    @{ at = 7300; click = 'tree-folder' }
    @{ at = 7600; wait = 'tree-picked' }
    @{ at = 7700; key = 'backspace' }
    @{ at = 7800; wait = 'delete-ask' }
    @{ at = 8100; click = 'share-cancel' }
    @{ at = 8400; click = 'tree-folder' }
    @{ at = 8700; key = 'delete' }
    @{ at = 8800; wait = 'delete-ask' }
    @{ at = 9100; click = 'share-confirm' }
    @{ at = 9600; click = 'tree-note'; nth = $page; button = 'right' }
    @{ at = 9900; click = 'row-menu-rename' }
    @{ at = 10000; wait = 'row-rename-field'; nth = $page }
    @{ at = 10100; key = 'ctrl-a' }
    @{ at = 10200; text = 'Renamed in place' }
    @{ at = 10400; key = 'enter' }
    @{ at = 10700; click = 'tree-note'; nth = $page; button = 'right' }
    @{ at = 11000; click = 'row-menu-rename' }
    @{ at = 11100; wait = 'row-rename-field'; nth = $page }
    @{ at = 11200; text = 'Not kept' }
    @{ at = 11400; key = 'escape' }
    @{ at = 11700; click = 'tree-new-folder' }
    @{ at = 12000; key = 'enter' }
    @{ at = 12300; click = 'tree-folder' }
    @{ at = 12600; key = 'f2' }
    @{ at = 12700; wait = 'folder-rename-field' }
    @{ at = 12800; key = 'escape' }
    @{ at = 13300; quit = $true }
)
$replay = Join-Path $Data 'picks.json'
[IO.File]::WriteAllText($replay, (ConvertTo-Json $steps -Depth 5))

$psi = [Diagnostics.ProcessStartInfo]::new($exe)
foreach ($a in @('--no-companion', '--data-dir', $dir, '--no-activate', '--window-size', '1200x800', '--report-focus', '--replay', $replay)) {
    $psi.ArgumentList.Add($a)
}
$psi.RedirectStandardOutput = $true
$psi.RedirectStandardError = $true
$psi.UseShellExecute = $false
$p = [Diagnostics.Process]::Start($psi)
$out = $p.StandardOutput.ReadToEndAsync()
$err = $p.StandardError.ReadToEndAsync()
if (-not $p.WaitForExit(120000)) { Stop-Process -Id $p.Id -Force; throw 'flumen did not quit' }
[IO.File]::WriteAllText((Join-Path $Data 'out.txt'), $out.Result)
$lines = $out.Result -split "`r?`n"
if ($p.ExitCode -ne 0) { throw "the replay failed: $($err.Result.Trim())" }

# The rows' titles and kinds from the first frame, and every change of the
# picks.
$titles = @{}
$kinds = @{}
foreach ($line in $lines) {
    if ($line -match '^spaces-list snapshot=2 ') { break }
    if ($line -match '^spaces-row ix=(\d+) title="([^"]*)" kind=(\w+)') {
        # The picks name a PDF without its `.pdf`, as its tab does.
        $titles[[int]$Matches[1]] = $Matches[2] -replace '\.pdf$', ''
        $kinds[[int]$Matches[1]] = $Matches[3]
    }
}
foreach ($want in @(@($canvas, 'space'), @($pdf, 'pdf'), @($page, 'page'))) {
    if ($kinds[$want[0]] -ne $want[1]) {
        throw "row $($want[0]) is a $($kinds[$want[0]]), not a $($want[1]): the seed changed, so update the rows at the top"
    }
}
$seen = @()
$notices = @()
foreach ($line in $lines) {
    if ($line -match 'tree-picks=\[([^\]]*)\]') {
        $now = $Matches[1]
        # The picks from the presses, before Delete takes them.
        if ($line -match 'notice="Moved') { break }
        if ($seen.Count -eq 0 -or $seen[-1] -ne $now) { $seen += $now }
    }
}
foreach ($line in $lines) {
    if ($line -match '^spaces-list .* trashed=(\d+) .* notice="([^"]*)"') {
        $now = "$($Matches[1]) $($Matches[2])"
        if ($notices.Count -eq 0 -or $notices[-1] -ne $now) { $notices += $now }
    }
}
$t = { param([int[]]$rows) ($rows | ForEach-Object { '"' + $titles[$_] + '"' }) -join ', ' }
$expected = @(
    ''
    (& $t @($pdf))
    (& $t @($pdf, $canvas))
    (& $t @($pdf, $canvas, $page))
    (& $t @($pdf, $page))
    (& $t @($canvas..$last))
    (& $t @(($canvas..$last) | Where-Object { $_ -ne $pdf }))
)
$failed = 0
for ($k = 0; $k -lt $expected.Count; $k++) {
    $got = if ($k -lt $seen.Count) { $seen[$k] } else { '(none)' }
    $ok = $got -eq $expected[$k]
    if (-not $ok) { $failed++ }
    "{0} step {1}: [{2}]" -f ($(if ($ok) { 'ok  ' } else { 'FAIL' }), $k, $got)
    if (-not $ok) { "     expected [$($expected[$k])]" }
}
if ($seen.Count -ne $expected.Count) { $failed++; "FAIL $($seen.Count) pick changes, expected $($expected.Count)" }
# The Trash's count and the notice line, as each changed.
$trashedAt = [int](($notices[0] -split ' ')[0])
$wants = @(
    ,@("$($trashedAt + 7) Moved 7 notes to the Trash.", 'Delete sends the seven picks to the Trash')
    ,@("$trashedAt *", 'Undo brings them back')
    ,@("$($trashedAt + 1) Moved 1 note and 1 folder to the Trash.", 'the folder goes with its note once Delete in the question is pressed')
)
$from = 0
foreach ($want in $wants) {
    $at = -1
    for ($k = $from; $k -lt $notices.Count; $k++) { if ($notices[$k] -like $want[0]) { $at = $k; break } }
    if ($at -lt 0) { $failed++; "FAIL $($want[1]): no [$($want[0])] after [$($notices[$from])]" } else { "ok   $($want[1])"; $from = $at + 1 }
}
# Until Delete in the question, Cancel included, the Trash keeps its count.
$went = [array]::FindIndex([string[]]$notices, [Predicate[string]] { param($n) $n -like '* Moved 1 note and 1 folder*' })
$back = [array]::FindLastIndex([string[]]$notices, $went, [Predicate[string]] { param($n) $n -like "$trashedAt *" })
if ($went -gt 0 -and $back -ge 0 -and $went -eq $back + 1) { 'ok   Cancel in the question keeps the folder' } else { $failed++; 'FAIL the folder went to the Trash before Delete in the question' }
# The rows' titles in the last list the report printed.
$last = @()
foreach ($line in $lines) {
    if ($line -like 'spaces-list *') { $last = @() }
    elseif ($line -match '^spaces-row ix=\d+ title="([^"]*)"') { $last += $Matches[1] }
}
if ($last -contains 'Renamed in place') { 'ok   a row renamed in place keeps the name Enter saved' } else { $failed++; "FAIL no row named 'Renamed in place': $($last -join ', ')" }
if ($last -contains 'Not kept') { $failed++; 'FAIL Esc in a row rename kept the name typed' } else { 'ok   Esc in a row rename keeps the old name' }
if ($lines -match 'popover=folder-rename:') { 'ok   F2 on a picked folder renames it in place' } else { $failed++; 'FAIL F2 on a picked folder opened no rename' }
$lines | Where-Object { $_ -like 'pick-timing*' }
if ($failed) { throw "$failed pick checks failed" }
'every press picked exactly what it clicked'
