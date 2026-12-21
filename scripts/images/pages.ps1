# The Pages section of the images gate, on `seed --images 8`.
#   pwsh -File scripts/images/pages.ps1 [-NoBuild]
# It sends no input through Windows and never takes the foreground. Every
# launch passes --no-activate and --no-companion and drives the window with
# --replay. A replay leaves the clipboard alone, so the copies are read
# from the image-copied lines of --report-pages. The pick and the pieces
# come from --report-pages too, the strokes from --report-ink, and what was
# stored from the dump. It runs alone, or dot-sourced by a runner that
# sums its PASS and FAIL lines.
param(
    [string]$Exe = 'target\release\flumen.exe',
    [string]$Data = (Join-Path ([IO.Path]::GetTempPath()) "flumen-check-images-pages-$PID"),
    [switch]$NoBuild
)

$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
Push-Location (Split-Path (Split-Path $PSScriptRoot -Parent) -Parent)
try {

if (-not $NoBuild) {
    cargo build --release -q -p flumen -p flumen-store --bins --examples
    if ($LASTEXITCODE -ne 0) { throw 'build failed' }
}
$exePath = (Resolve-Path $Exe).Path
$examples = Join-Path (Split-Path $exePath -Parent) 'examples'
$utf8 = [Text.UTF8Encoding]::new($false)
$invariant = [Globalization.CultureInfo]::InvariantCulture

$script:failures = 0
$script:passes = 0
function Check([bool]$ok, [string]$what) {
    if ($ok) { "PASS $what"; $script:passes++ } else { "FAIL $what"; $script:failures++ }
}

function Get-Dump([string]$dir) {
    $dump = & "$examples\dump.exe" $dir 2>$null
    if ($LASTEXITCODE -ne 0) { throw "dump failed on $dir" }
    @($dump)
}
function Space-Lines($dump) {
    $in = $false
    foreach ($line in $dump) {
        if ($line -like 'space *') { $in = $line -eq 'space "Images"'; continue }
        if ($in) { $line }
    }
}
function Read-Number([string]$s) { [double]::Parse($s, $invariant) }
function Near([double]$a, [double]$b, [double]$by = 0.06) { [Math]::Abs($a - $b) -le $by }

function Read-Stroke([string]$line) {
    $n = '(-?[\d.]+)'
    if ($line -notmatch "^ink-stroke seq=(\d+) anchor=(text|margin) block=(\d+) at=(\d+) sheet=(\d+) origin=$n,$n bounds=$n,$n,$n,$n$") {
        throw "unreadable ink line: $line"
    }
    $m = $Matches
    $x = Read-Number $m[6]; $y = Read-Number $m[7]
    $l = Read-Number $m[8]; $t = Read-Number $m[9]; $r = Read-Number $m[10]; $b = Read-Number $m[11]
    [pscustomobject]@{
        Line = $line; Anchor = $m[2]; Block = [int]$m[3]; At = [int]$m[4]; Sheet = [int]$m[5]; X = $x; Y = $y
        # The bounds' centre from the anchor's origin, which a resize scales
        # while the pen's width stays.
        Centre = @((($l + $r) / 2 - $x), (($t + $b) / 2 - $y))
        Rel = @(($l - $x), ($t - $y), ($r - $x), ($b - $y))
    }
}

function Read-Report([string[]]$lines) {
    $images = [Collections.Generic.List[object]]::new()
    $ink = [Collections.Generic.List[object]]::new()
    foreach ($line in $lines) {
        if ($line -match '^images snapshot=\d+ pieces=\d+$') { $images.Add([Collections.Generic.List[object]]::new()) }
        elseif ($line -match '^image-piece block=(\d+) page=(\d+) x=([\d.]+) y=([\d.]+) w=([\d.]+) h=([\d.]+) hash=(\w+) paint=(\w+)') {
            $images[$images.Count - 1].Add([pscustomobject]@{
                    Block = [int]$Matches[1]; Page = [int]$Matches[2]; X = (Read-Number $Matches[3]); Y = (Read-Number $Matches[4]); W = (Read-Number $Matches[5]); H = (Read-Number $Matches[6]); Hash = $Matches[7]
                })
        }
        elseif ($line -match '^ink snapshot=\d+ strokes=\d+$') { $ink.Add([Collections.Generic.List[object]]::new()) }
        elseif ($line -like 'ink-stroke *') { $ink[$ink.Count - 1].Add((Read-Stroke $line)) }
    }
    $picks = @(foreach ($line in $lines) {
            if ($line -match '^image-pick snapshot=\d+ block=(\d+) w=([\d.]+) h=([\d.]+) resizing=(true|false)$') {
                [pscustomobject]@{ Block = [int]$Matches[1]; W = (Read-Number $Matches[2]); H = (Read-Number $Matches[3]); Resizing = $Matches[4] -eq 'true'; Text = "$($Matches[1]) $($Matches[2])x$($Matches[3])$(if ($Matches[4] -eq 'true') { ' resizing' })" }
            } elseif ($line -match '^image-pick snapshot=\d+ block=-$') {
                [pscustomobject]@{ Block = -1; W = 0; H = 0; Resizing = $false; Text = '-' }
            }
        })
    [pscustomobject]@{
        Heads = @($lines | ForEach-Object { if ($_ -match '^pages count=\d+ .* head=(\d+:\d+) starts=') { $Matches[1] } })
        Images = @(foreach ($s in $images) { , $s.ToArray() })
        Picks = $picks
        Copies = @($lines | ForEach-Object { if ($_ -match '^image-copied hash=(\w+) format=(\w+) bytes=(\d+)$') { [pscustomobject]@{ Hash = $Matches[1]; Format = $Matches[2]; Bytes = [long]$Matches[3] } } })
        Ink = @(foreach ($s in $ink) { , $s.ToArray() })
        # Each gap a dragged image's drop line went to, by the block after it.
        Drops = @($lines | ForEach-Object { if ($_ -match '^image-drops before=([\d,]+)$') { $Matches[1] -split ',' | ForEach-Object { [int]$_ } } })
        Steps = @($lines | Where-Object { $_ -like 'replay step=*' })
    }
}

function New-Replay {
    $script:steps = [Collections.Generic.List[object]]::new(); $script:t = 0
    # The seed opens its canvas last, so the Images Space is the notes bar's
    # second note.
    Add-Step @{ wait = 'tree-note'; nth = 1 } 120
    Add-Step @{ click = 'tree-note'; nth = 1; clicks = 1 } 120
    Add-Step @{ wait = 'note-name'; nth = 0 } 900
}
function Add-Step($step, [int]$then) { $step.at = $script:t; $script:steps.Add($step); $script:t += $then }
function At-Char([int]$block, [int]$offset, [double]$dx, [double]$dy) { [ordered]@{ block = $block; offset = $offset; dx = $dx; dy = $dy } }
function Send-Key([string]$key, [int]$then = 120) { Add-Step @{ key = $key } $then }
function Send-Text([string]$text) { Add-Step @{ text = $text } 150 }
function Send-Pause([int]$ms) { $script:t += $ms }
function Send-Pick([int]$block) {
    Add-Step @{ down = (At-Char $block 0 10 10); clicks = 1 } 30
    Add-Step @{ up = (At-Char $block 0 10 10) } 200
}
function Send-Corner([int]$block, [double]$w, [double]$h, [double[]]$to) {
    Add-Step @{ down = (At-Char $block 0 $w $h); clicks = 1 } 60
    foreach ($x in $to) { Add-Step @{ move = (At-Char $block 0 $x $h) } 60 }
    Add-Step @{ up = (At-Char $block 0 $to[-1] $h) } 300
}
function Send-Stroke($points) {
    Add-Step @{ down = $points[0] } 10
    foreach ($p in $points[1..($points.Count - 2)]) { Add-Step @{ move = $p } 10 }
    Add-Step @{ up = $points[-1] } 300
}

function Invoke-Run([string]$name, [string[]]$Extra = @()) {
    $script:t += 600
    Add-Step @{ quit = $true } 0
    $dir = Join-Path $Data $name
    Copy-Item -Recurse (Join-Path $Data 'seed') $dir
    $replay = Join-Path $Data "$name.json"
    [IO.File]::WriteAllText($replay, (ConvertTo-Json -InputObject $script:steps.ToArray() -Depth 6 -Compress), $utf8)
    $psi = [Diagnostics.ProcessStartInfo]::new($exePath)
    # The notes bar starts folded since M19a. These replays click its rows, so
    # each launch starts as someone who left it open, keeping the saved tabs.
    $barFile = Join-Path $dir 'tabs.json'
    & { New-Item -ItemType Directory -Force $dir | Out-Null
        $saved = if (Test-Path $barFile) { Get-Content -Raw $barFile | ConvertFrom-Json -AsHashtable } else { @{} }
        $saved['notes_bar'] = $true
        [IO.File]::WriteAllText($barFile, (ConvertTo-Json $saved -Depth 10 -Compress)) }
    foreach ($a in @('--no-companion', '--data-dir', $dir, '--no-activate', '--replay', $replay, '--report-pages') + $Extra) { $psi.ArgumentList.Add($a) }
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.StandardOutputEncoding = $utf8
    $psi.UseShellExecute = $false
    $p = [Diagnostics.Process]::Start($psi)
    $stdout = $p.StandardOutput.ReadToEndAsync()
    $stderr = $p.StandardError.ReadToEndAsync()
    try {
        if (-not $p.WaitForExit(120000)) { throw "flumen did not quit after $name" }
    } finally {
        if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
    }
    if ($p.ExitCode -ne 0 -or $stderr.Result.Trim()) { throw "flumen exited $($p.ExitCode) after ${name}: $($stderr.Result)" }
    $run = Read-Report @($stdout.Result -split "`r?`n" | Where-Object { $_ })
    $run | Add-Member -NotePropertyMembers @{ Dump = (Get-Dump $dir); Dir = $dir; Name = $name; Sent = $script:steps.Count }
    $run
}
function Ran($run) { Check ($run.Steps.Count -eq $run.Sent) "the $($run.Name) replay ran all its $($run.Sent) steps" }
function Hashes($snapshot) { @($snapshot | ForEach-Object { $_.Hash }) -join ',' }
function Picks-Text($run) { (@($run.Picks | ForEach-Object { $_.Text }) -join ' | ') }

Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $Data | Out-Null
$seed = Join-Path $Data 'seed'
$seeded = & "$examples\seed.exe" $seed --images 8
if ($LASTEXITCODE -ne 0) { throw 'seed --images failed' }
"seeded: $seeded"
$seedLines = @(Space-Lines (Get-Dump $seed))
# The seeded Space: "Image k of 8." before image k, at index 2k - 1, then
# a closing paragraph at 16. These are the ones the checks use.
$image = @{}
foreach ($line in $seedLines) { if ($line -match '^image (\w{12}) (\d+)x(\d+) own=(\d+)') { $image[$image.Count * 2 + 1] = [pscustomobject]@{ Hash = $Matches[1].Substring(0, 8); Own = [int]$Matches[4] } } }
Check ($seedLines.Count -eq 17 -and $image.Count -eq 8 -and $image[1].Own -eq 640 -and $image[11].Own -eq 320) "the seeded Space holds 8 images between 9 paragraphs, image 1 640 wide and image 6 320 ($($seedLines.Count) lines)"

# What the file holds after the Space opens and nothing is edited. Opening
# it moves the canvas the seed left open off the screen, which saves the
# canvas's view.
New-Replay
$opened = Invoke-Run 'open'
Ran $opened
$seedDump = $opened.Dump

New-Replay
Send-Pick 1
Send-Key 'ctrl-c' 500
Send-Pick 7
Send-Key 'ctrl-c' 700
$copy = Invoke-Run 'copy'
Ran $copy
$first = $copy.Picks | Select-Object -First 1
Check ($first.Block -eq 1 -and $first.W -eq 640 -and $first.H -eq 480 -and -not $first.Resizing -and $copy.Heads[-1] -eq '7:0') "a click on an image picks it: the editor draws its pick at 640x480 with the caret at its one position ($(Picks-Text $copy), heads $($copy.Heads -join ','))"
Check (@($copy.Images[0]).Count -eq 8 -and @($copy.Images[0] | Where-Object Page -lt 1).Count -eq 0) "the Space shows its 8 images on sheets ($(Hashes $copy.Images[0]))"
$files = Join-Path $copy.Dir 'images'
function File-Bytes([string]$prefix) { (Get-ChildItem $files -Filter "$prefix*" | Select-Object -First 1).Length }
$png = $copy.Copies | Select-Object -First 1
$jpg = $copy.Copies | Select-Object -Skip 1 -First 1
Check ($copy.Copies.Count -eq 2 -and $png.Hash -eq $image[1].Hash -and $png.Format -eq 'png' -and $png.Bytes -eq (File-Bytes $png.Hash)) "Ctrl+C on the picked PNG copies its stored file as png ($(@($copy.Copies | ForEach-Object { "$($_.Hash) $($_.Format) $($_.Bytes)" }) -join '; '))"
Check ($jpg.Hash -eq $image[7].Hash -and $jpg.Format -eq 'png' -and $jpg.Bytes -gt 0 -and $jpg.Bytes -ne (File-Bytes $jpg.Hash)) "Ctrl+C on the picked JPEG hands the clipboard a PNG made from it ($($jpg.Hash) $($jpg.Format) $($jpg.Bytes), file $(File-Bytes $jpg.Hash))"

New-Replay
foreach ($key in 'down', 'down', 'up', 'left', 'right', 'right') { Send-Key $key 200 }
$keys = Invoke-Run 'keys'
Ran $keys
$heads = @(for ($k = 0; $k -lt $keys.Heads.Count; $k++) { if ($k -eq 0 -or $keys.Heads[$k] -ne $keys.Heads[$k - 1]) { $keys.Heads[$k] } })
Check (($heads -join ',') -eq '0:0,1:0,2:0,1:0,0:13,1:0,2:0') "Down and Up stop on the image row, and Left and Right leave it to the line's end and the next line's start ($($heads -join ','))"
Check ((@($keys.Picks | ForEach-Object Block) -join ',') -eq '1,-1,1,-1,1,-1') "the pick shows each time the caret lands on the image and goes when it leaves ($(Picks-Text $keys))"

New-Replay
Send-Pick 11
Send-Corner 11 320 240 @(300, 260, 200)
Send-Pick 1
Send-Corner 1 640 480 @(700, 900)
$resized = Invoke-Run 'resize'
Ran $resized
$resizedLines = @(Space-Lines $resized.Dump)
$preview = $resized.Picks | Where-Object { $_.Block -eq 11 -and $_.Resizing -and $_.W -eq 260 }
Check ($null -ne $preview -and (Near $preview.H 195)) "dragging the corner previews the new size with the aspect kept before the release ($(Picks-Text $resized))"
Check ($resizedLines[11] -like "image $($image[11].Hash)* own=200 *") "the release stores the dragged width ($($resizedLines[11]))"
$small = @($resized.Images[-1] | Where-Object Block -eq 11)[0]
Check ($small.W -eq 200 -and $small.H -eq 150) "the resized image shows at 200x150 ($($small.W)x$($small.H))"
$wide = @($resized.Images[-1] | Where-Object Block -eq 1)[0]

New-Replay
Send-Pick 1
Send-Corner 1 640 480 @(500, 400)
Send-Key 'ctrl-z' 300
$undone = Invoke-Run 'resize-undo'
Ran $undone
Check ($null -eq (Compare-Object $seedDump $undone.Dump)) "undo of a resize brings back an identical dump"

New-Replay
Send-Key 'ctrl-d'
Send-Stroke @(foreach ($k in 0..8) { At-Char 1 0 (120 + 30 * $k) (100 + 10 * $k) })
Send-Key 'ctrl-d'
Send-Key 'ctrl-home'; Send-Key 'end'
foreach ($k in 1..16) { Send-Key 'enter' 60 }
Send-Pause 300
Send-Pick 17
Send-Corner 17 640 480 @(500, 320)
$ink = Invoke-Run 'ink' @('--report-ink')
Ran $ink
$drawn = @($ink.Ink | Where-Object { $_.Count -eq 1 })
$on = $drawn[0][0]; $moved = $drawn | ForEach-Object { $_[0] } | Where-Object { $_.Block -eq 17 } | Select-Object -First 1
$scaled = $drawn[-1][0]
# A note page is one flowing sheet: where image 1 and, after sixteen
# Enters, the same image as block 17 painted, at its stored 640 width.
$at1 = @($ink.Images | ForEach-Object { $_ } | Where-Object { $_.Block -eq 1 -and $_.W -eq 640 -and $image[1].Hash.StartsWith($_.Hash.Substring(0, 8)) })[0]
$at17 = @($ink.Images | ForEach-Object { $_ } | Where-Object { $_.Block -eq 17 -and $_.W -eq 640 -and $image[1].Hash.StartsWith($_.Hash.Substring(0, 8)) })[0]
Check ($on.Anchor -eq 'text' -and $on.Block -eq 1 -and $on.At -eq 0 -and $on.Sheet -eq 1 -and $at1 -and (Near $on.X $at1.X 0.1) -and (Near $on.Y $at1.Y 0.1)) "a stroke over an image anchors on it, at the image's top-left ($($on.Line); image at $($at1.X),$($at1.Y))"
Check ($null -ne $moved -and $at17 -and $moved.Y -gt $on.Y + 16 * 20 -and (Near $moved.X $at17.X 0.1) -and (Near $moved.Y $at17.Y 0.1) -and (@(0..3 | Where-Object { -not (Near $moved.Rel[$_] $on.Rel[$_]) }).Count -eq 0)) "pushed down the page by sixteen lines, the image takes its stroke along at the same offset ($($moved.Line); image at $($at17.X),$($at17.Y))"
# The column a flowing page centres, 6.5% of the sheet to each side: the
# stroke's origin is its left edge, so the sheet is that over 6.5%.
$column = $on.X / 0.065 - 2 * $on.X
Check ($resizedLines[1] -like "image $($image[1].Hash)* own=$($wide.W) *" -and $wide.W -lt 700 -and [Math]::Abs($wide.W - $column) -le 1 -and (Near $wide.H ($wide.W * 0.75) 0.1)) "a drag past the column stops at its $([Math]::Round($column, 1)) units with the aspect kept ($($resizedLines[1]), shown $($wide.W)x$($wide.H))"
Check ($scaled.Block -eq 17 -and (Near $scaled.Centre[0] ($on.Centre[0] / 2) 0.1) -and (Near $scaled.Centre[1] ($on.Centre[1] / 2) 0.1)) "halving the image's width halves the stroke's offsets on it ($($on.Centre -join ',') to $($scaled.Centre -join ','), $($scaled.Line))"

# A drag moves an image to the gap the drop line shows, and Alt+Down moves
# it one block further. Its ink goes with it, and every other block stays
# as it was. Paragraph k is block 2k - 2 and image k block 2k - 1.
function Send-Move {
    Add-Step @{ down = (At-Char 1 0 100 100); clicks = 1 } 40
    foreach ($to in (At-Char 1 0 104 106), (At-Char 2 0 40 8), (At-Char 3 0 40 60), (At-Char 4 0 40 3)) { Add-Step @{ move = $to } 60 }
    Add-Step @{ up = (At-Char 4 0 40 3) } 300
    Send-Key 'alt-down' 300
}
New-Replay
Send-Key 'ctrl-d'
Send-Stroke @(foreach ($k in 0..8) { At-Char 1 0 (120 + 30 * $k) (100 + 10 * $k) })
Send-Key 'ctrl-d'
Send-Move
$moved = Invoke-Run 'move' @('--report-ink')
Ran $moved
$movedLines = @(Space-Lines $moved.Dump | Where-Object { $_ -notlike 'stroke *' })
$storedStroke = @(Space-Lines $moved.Dump | Where-Object { $_ -like 'stroke *' })
Check ($storedStroke.Count -eq 1 -and $storedStroke[0] -like 'stroke 0 text 4 0 *') "the file keeps the stroke on the moved image, now block 4 ($storedStroke)"
$want = @($seedLines[0], $seedLines[2], $seedLines[3], $seedLines[4], $seedLines[1]) + @($seedLines[5..16])
$sameText = { param($a, $b) (@($a) -join "`n") -ceq (@($b) -join "`n") }
Check (& $sameText $movedLines $want) "a drag puts image 1 before paragraph 3, Alt+Down one block further, and every other block stays as it was ($(@($movedLines[0..5] | ForEach-Object { $_.Substring(0, [Math]::Min(18, $_.Length)) }) -join ' / '))"
Check ($moved.Drops.Count -ge 2 -and $moved.Drops[-1] -eq 4) "the drop line follows the pointer from gap to gap and ends before paragraph 3 ($($moved.Drops -join ','))"
$was = @($moved.Ink | Where-Object { $_.Count -eq 1 })[0][0]
$now = $moved.Ink[-1][0]
Check ($moved.Ink[-1].Count -eq 1 -and $now.Anchor -eq 'text' -and $now.Block -eq 4 -and $now.At -eq 0 -and (@(0..3 | Where-Object { -not (Near $now.Rel[$_] $was.Rel[$_]) }).Count -eq 0)) "the stroke on the image goes with it, at the same offset ($($was.Line) to $($now.Line))"
Check ($moved.Picks[-1].Block -eq 4) "the moved image stays picked ($(Picks-Text $moved))"
New-Replay
Send-Move
Send-Key 'ctrl-z' 300
Send-Key 'ctrl-z' 300
$unmoved = Invoke-Run 'move-undo'
Ran $unmoved
Check ($null -eq (Compare-Object $seedDump $unmoved.Dump)) "each move is one undo step, and two undos bring back an identical dump"

New-Replay
Send-Pick 3
Send-Key 'backspace' 300
Send-Key 'ctrl-z' 300
Send-Pick 5
Send-Key 'delete' 300
Send-Key 'ctrl-z' 300
Send-Key 'ctrl-end'; Send-Key 'shift-home'; Send-Key 'backspace'; Send-Key 'backspace'
Send-Key 'delete' 300
foreach ($k in 1..3) { Send-Key 'ctrl-z' 300 }
$deleted = Invoke-Run 'delete'
Ran $deleted
function Without($run, [string]$hash) { @($run.Images | Where-Object { $_.Count -eq 7 -and (Hashes $_) -notlike "*$hash*" }).Count -gt 0 }
Check ((Without $deleted $image[3].Hash) -and $deleted.Heads -contains '2:13') "Backspace on a pick removes the image and leaves the caret at the end of the line before"
Check (Without $deleted $image[5].Hash) "Delete on a pick removes the image"
Check ((Without $deleted $image[15].Hash) -and $deleted.Heads -contains '15:0' -and $deleted.Heads -contains '14:13') "Backspace on an empty last line picks the image above, and Delete removes it although nothing follows ($($deleted.Heads -join ','))"
Check ($null -eq (Compare-Object $seedDump $deleted.Dump)) "undo after each removal brings back an identical dump"

New-Replay
Send-Pick 3
Send-Key 'enter' 300
Send-Pick 1
Send-Text 'hi'
$typed = Invoke-Run 'type'
Ran $typed
$typedLines = @(Space-Lines $typed.Dump)
$want = @('p [] "Image 1 of 8."', "image $($image[1].Hash)", 'p [] "hi"', 'p [] "Image 2 of 8."', "image $($image[3].Hash)", 'p [] ""', 'p [] "Image 3 of 8."')
$got = @($typedLines[0..6] | ForEach-Object { if ($_ -like 'image *') { $_.Substring(0, 14) } else { $_ } })
Check (($got -join ' / ') -eq ($want -join ' / ') -and $typedLines.Count -eq 19) "Enter on a pick starts an empty paragraph after it, and typing on one starts a paragraph after it ($($got -join ' / '))"
Check ($typed.Heads -contains '4:0' -and $typed.Heads[-1] -eq '2:2') "the caret goes into each new paragraph ($($typed.Heads -join ','))"

New-Replay
Send-Pick 9
Send-Key 'ctrl-x' 600
$cut = Invoke-Run 'cut'
Ran $cut
Check ($cut.Copies.Count -eq 1 -and $cut.Copies[0].Hash -eq $image[9].Hash -and $cut.Copies[0].Format -eq 'png' -and (Without $cut $image[9].Hash)) "Ctrl+X copies the picked JPEG and removes it ($(@($cut.Copies | ForEach-Object { "$($_.Hash) $($_.Format)" }) -join '; '))"
Check (-not (@(Space-Lines $cut.Dump) -like "image $($image[9].Hash)*")) "the cut image is gone from the file"
New-Replay
Send-Pick 9
Send-Key 'ctrl-x' 600
Send-Key 'ctrl-z' 300
$uncut = Invoke-Run 'cut-undo'
Ran $uncut
Check ($null -eq (Compare-Object $seedDump $uncut.Dump)) "one undo after Ctrl+X brings back an identical dump"

New-Replay
Send-Pick 1
foreach ($k in 1..7) { Send-Key 'right' 80 }
Send-Key 'shift-down'; Send-Key 'shift-down'; Send-Key 'shift-end'
Send-Key 'backspace' 300
$across = Invoke-Run 'across'
Ran $across
$acrossLines = @(Space-Lines $across.Dump)
Check ($acrossLines[2] -eq 'p [] "Image "' -and $acrossLines[3] -like "image $($image[5].Hash)*" -and $acrossLines.Count -eq 15) "a selection from a line through an image into the next line deletes the image with the text ($($acrossLines[1..3] -join ' / '))"

New-Replay
Send-Pick 1
Add-Step @{ compose = 'かな'; selected = @(2, 2) } 150
Add-Step @{ commit = '仮名' } 300
Send-Key 'ctrl-home' 200
# "Image 1 of 8." is 13 UTF-16 units, then '\n', then the picked image at
# 14, then '\n', then block 4.
Add-Step @{ commit = 'Z'; range = @(14, 14) } 300
$ime = Invoke-Run 'ime'
Ran $ime
$imeLines = @(Space-Lines $ime.Dump)
Check ($imeLines[1] -like "image $($image[1].Hash)*" -and $imeLines[2] -eq 'p [] "Z"' -and $imeLines[3] -eq 'p [] "仮名"' -and $imeLines[4] -eq 'p [] "Image 2 of 8."' -and $imeLines.Count -eq 19) "a composition on a picked image lands in a paragraph after it, and a commit at the image's UTF-16 offset does too ($($imeLines[1..4] -join ' / '))"

New-Replay
Send-Key 'ctrl-end'; Send-Key 'shift-home'; Send-Key 'backspace'; Send-Key 'backspace'
Send-Key 'ctrl-a'
Send-Key 'delete' 300
$all = Invoke-Run 'select-all'
Ran $all
$allLines = @(Space-Lines $all.Dump)
Check ($all.Heads -contains '15:0' -and ($allLines -join ' / ') -eq 'p [] ""') "Ctrl+A then Delete with an image last leaves one empty paragraph ($($allLines -join ' / '))"

New-Replay
Send-Key 'ctrl-home'; Send-Key 'end'; Send-Key 'shift-right'
Add-Step @{ compose = 'かな'; selected = @(2, 2) } 150
Add-Step @{ compose = 'かなu'; selected = @(3, 3) } 150
Add-Step @{ commit = '仮名' } 300
Send-Key 'down'; Send-Key 'down'; Send-Key 'end'; Send-Key 'shift-right'
Send-Text 'x'
Send-Key 'down'; Send-Key 'down'; Send-Key 'end'; Send-Key 'shift-right'
Send-Key 'enter' 300
$ending = Invoke-Run 'onto-image'
Ran $ending
$endingLines = @(Space-Lines $ending.Dump)
$want = @('p [] "Image 1 of 8.仮名"', "image $($image[1].Hash)", 'p [] "Image 2 of 8.x"', "image $($image[3].Hash)", 'p [] "Image 3 of 8."', 'p [] ""', "image $($image[5].Hash)")
$got = @($endingLines[0..6] | ForEach-Object { if ($_ -like 'image *') { $_.Substring(0, 14) } else { $_ } })
Check (($got -join ' / ') -eq ($want -join ' / ') -and $endingLines.Count -eq 18) "a composition, typing, and Enter over a selection that ends on an image go where it began and keep the image ($($got -join ' / '), $($endingLines.Count) lines)"

"$script:passes passed, $script:failures failed"
if ($script:failures -eq 0) { Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue } else { "data kept in $Data" }
} finally {
    Pop-Location
}
if ($MyInvocation.InvocationName -ne '.') { exit [int]($script:failures -gt 0) }
