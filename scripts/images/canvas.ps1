# Proves images on a canvas in the running app.
#   pwsh -File scripts/images/canvas.ps1 [-NoBuild]
# It runs alone, and check-images.ps1 runs it as one section. Like every
# replay check it passes --no-activate and --no-companion and sends no input
# through Windows.
#
# The data is seed --images 8, opened on "Image board" once by Ctrl+K and
# then copied for each run. The board opens at 100% with the canvas point
# (-40, -40) at the view's corner, so a view point (x, y) is the canvas
# point (x - 40, y - 40). Image 0 is a 640x480 PNG at 40,40, 640 wide, so it
# shows from view 80,80 to 720,560 with its corner at 720,560. Image 1, a
# 1920x1080 PNG, is at 740,40, 640 wide and 360 tall.
param(
    [string]$Exe = 'target\release\flumen.exe',
    [string]$Data = (Join-Path ([IO.Path]::GetTempPath()) 'flumen-check-images-canvas'),
    [switch]$NoBuild
)

$ErrorActionPreference = 'Stop'
Set-Location (Split-Path (Split-Path $PSScriptRoot -Parent) -Parent)

if (-not $NoBuild) {
    cargo build --release -q -p flumen -p flumen-store --bins --examples
    if ($LASTEXITCODE -ne 0) { throw 'build failed' }
}
$exePath = (Resolve-Path $Exe).Path
$examples = Join-Path (Split-Path $exePath -Parent) 'examples'
$invariant = [Globalization.CultureInfo]::InvariantCulture
$utf8 = [Text.UTF8Encoding]::new($false)

$script:failures = 0
$script:passes = 0
function Check([bool]$ok, [string]$what) {
    if ($ok) { "PASS $what"; $script:passes++ } else { "FAIL $what"; $script:failures++ }
}
function Read-Number([string]$s) { [double]::Parse($s, $invariant) }
function Near([double]$a, [double]$b, [double]$by = 0.011) { [Math]::Abs($a - $b) -le $by + 1e-7 * [Math]::Abs($b) }

function Get-Dump([string]$dir) {
    $dump = & "$examples\dump.exe" $dir 2>$null
    if ($LASTEXITCODE -ne 0) { throw "dump failed on $dir" }
    @($dump)
}
function Board-Lines($dump) {
    $from = [Array]::FindIndex([string[]]$dump, [Predicate[string]] { param($l) $l -like 'space * canvas' })
    if ($from -lt 0) { return @() }
    $to = [Array]::FindIndex([string[]]$dump, $from + 1, [Predicate[string]] { param($l) $l -like 'space *' })
    $end = if ($to -lt 0) { $dump.Count } else { $to }
    @($dump[($from + 1)..($end - 1)] | Where-Object { $_ -notlike 'view *' })
}

function Read-Report([string[]]$lines) {
    $snapshots = [Collections.Generic.List[object]]::new()
    $n = '(-?[\d.]+)'
    foreach ($line in $lines) {
        if ($line -match "^canvas snapshot=\d+ view=$n,$n zoom=$n size=([\d.]+),([\d.]+) pointer=(\w+) boxes=(\d+) caret=(\S+) picked=(\S+) picked-strokes=(\S+) ime=\S+ marked=\S+$") {
            $snapshots.Add([pscustomobject]@{
                    X = Read-Number $Matches[1]; Y = Read-Number $Matches[2]; Zoom = Read-Number $Matches[3]
                    W = Read-Number $Matches[4]; H = Read-Number $Matches[5]; Pointer = $Matches[6]; Count = [int]$Matches[7]
                    Caret = $Matches[8]; Picked = $Matches[9]; PickedStrokes = $Matches[10]
                    Line = $line; Boxes = $null; Strokes = $null; Images = $null
                })
        } elseif ($line -match "^canvas-box seq=(\d+) id=\S+ origin=$n,$n width=$n height=$n blocks=(\d+)\.\.(\d+) rows=(.*)$") {
            $s = $snapshots[$snapshots.Count - 1]
            if ($null -eq $s.Boxes) { $s.Boxes = [Collections.Generic.List[object]]::new() }
            $s.Boxes.Add([pscustomobject]@{
                    Seq = [int]$Matches[1]; X = Read-Number $Matches[2]; Y = Read-Number $Matches[3]
                    Width = Read-Number $Matches[4]; Height = Read-Number $Matches[5]
                    From = [int]$Matches[6]; To = [int]$Matches[7]; Rows = $Matches[8]
                })
        } elseif ($line -match "^canvas-stroke seq=(\d+) anchor=(?:text block=(\d+) at=(\d+)|canvas) origin=$n,$n bounds=$n,$n,$n,$n$") {
            $s = $snapshots[$snapshots.Count - 1]
            if ($null -eq $s.Strokes) { $s.Strokes = [Collections.Generic.List[object]]::new() }
            $s.Strokes.Add([pscustomobject]@{
                    Seq = [int]$Matches[1]; Block = $(if ($Matches[2]) { [int]$Matches[2] } else { -1 }); At = $(if ($Matches[3]) { [int]$Matches[3] } else { -1 })
                    X = Read-Number $Matches[4]; Y = Read-Number $Matches[5]
                    Left = Read-Number $Matches[6]; Top = Read-Number $Matches[7]; Right = Read-Number $Matches[8]; Bottom = Read-Number $Matches[9]
                })
        } elseif ($line -match "^canvas-image box=(\d+) block=(\d+) w=$n h=$n hash=(\w+) paint=(\w+)$") {
            $s = $snapshots[$snapshots.Count - 1]
            # An image can print more than once under one snapshot, as it
            # finishes decoding. The last line is what that snapshot shows.
            if ($null -eq $s.Images) { $s.Images = [Collections.Generic.List[object]]::new() }
            $seq = [int]$Matches[1]
            $s.Images.RemoveAll([Predicate[object]] { param($i) $i.Seq -eq $seq }) | Out-Null
            $s.Images.Add([pscustomobject]@{ Seq = [int]$Matches[1]; Block = [int]$Matches[2]; W = Read-Number $Matches[3]; H = Read-Number $Matches[4]; Hash = $Matches[5]; Paint = $Matches[6] })
        }
    }
    $shown = @(); $inked = @(); $pictured = @()
    foreach ($s in $snapshots) {
        if ($null -eq $s.Boxes) { $s.Boxes = $shown } else { $s.Boxes = $s.Boxes.ToArray(); $shown = $s.Boxes }
        if ($null -eq $s.Strokes) { $s.Strokes = $inked } else { $s.Strokes = $s.Strokes.ToArray(); $inked = $s.Strokes }
        if ($null -eq $s.Images) { $s.Images = $pictured } else { $s.Images = $s.Images.ToArray(); $pictured = $s.Images }
    }
    [pscustomobject]@{
        Snapshots = $snapshots.ToArray()
        Steps = @($lines | Where-Object { $_ -like 'replay step=*' })
        Ink = @($lines | Where-Object { $_ -like 'canvas-paint *' })
        Copies = @($lines | ForEach-Object { if ($_ -match '^image-copied hash=(\w+) format=(\w+) bytes=(\d+)$') { [pscustomobject]@{ Hash = $Matches[1]; Format = $Matches[2]; Bytes = [long]$Matches[3] } } })
    }
}

function Save-Replay([string]$name, [object[]]$steps, [int]$gap = 150, [int]$quitAfter = 600) {
    $t = 0
    $timed = foreach ($s in $steps) {
        if ($s.Contains('pause')) { $t += $s.pause; continue }
        $s.at = $t; $t += $gap; $s
    }
    $timed = @($timed) + @{ at = [Math]::Max(0, $t - $gap) + $quitAfter; quit = $true }
    $path = Join-Path $Data "$name.json"
    [IO.File]::WriteAllText($path, (ConvertTo-Json -InputObject @($timed) -Depth 6 -Compress), $utf8)
    $path
}

function Invoke-Flumen([string]$dir, [string]$replay, [string[]]$Extra = @()) {
    $psi = [Diagnostics.ProcessStartInfo]::new($exePath)
    # The notes bar starts folded. These replays click its rows, so
    # each launch starts as someone who left it open, keeping the saved tabs.
    $barFile = Join-Path $dir 'tabs.json'
    & { New-Item -ItemType Directory -Force $dir | Out-Null
        $saved = if (Test-Path $barFile) { Get-Content -Raw $barFile | ConvertFrom-Json -AsHashtable } else { @{} }
        $saved['notes_bar'] = $true
        [IO.File]::WriteAllText($barFile, (ConvertTo-Json $saved -Depth 10 -Compress)) }
    foreach ($a in @('--no-companion', '--data-dir', $dir, '--no-activate', '--replay', $replay, '--report-canvas', '--report-ink', '--window-size', '1240x900') + $Extra) { $psi.ArgumentList.Add($a) }
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.UseShellExecute = $false
    $p = [Diagnostics.Process]::Start($psi)
    $stdout = $p.StandardOutput.ReadToEndAsync()
    $stderr = $p.StandardError.ReadToEndAsync()
    try {
        if (-not $p.WaitForExit(90000)) { throw "flumen did not quit after $replay" }
    } finally {
        if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
    }
    if ($stderr.Result.Trim()) { throw "flumen complained: $($stderr.Result)" }
    Read-Report @($stdout.Result -split "`r?`n" | Where-Object { $_ })
}

function New-Data([string]$name, [string]$from = 'board') {
    $dir = Join-Path $Data $name
    Copy-Item -Recurse (Join-Path $Data $from) $dir
    $dir
}

function Key([string]$key) { @{ key = $key } }
function Text([string]$text) { @{ text = $text } }
function Click([double]$x, [double]$y) {
    @{ down = @{ x = $x; y = $y } }
    @{ up = @{ x = $x; y = $y } }
}
function Drag([double[]]$from, [double[]]$to, [int]$moves = 3) {
    @{ down = @{ x = $from[0]; y = $from[1] } }
    for ($i = 1; $i -le $moves; $i++) {
        $f = $i / $moves
        @{ move = @{ x = $from[0] + ($to[0] - $from[0]) * $f; y = $from[1] + ($to[1] - $from[1]) * $f } }
    }
    @{ up = @{ x = $to[0]; y = $to[1] } }
}
function Box-Of($snap, [int]$seq) { @($snap.Boxes | Where-Object { $_.Seq -eq $seq })[0] }
# The note's nth stroke, in the order they were drawn. A stroke's seq counts
# on from the boxes', so the first stroke on the 8-image board is 8.
function Stroke-Of($snap, [int]$nth) { @($snap.Strokes | Sort-Object Seq)[$nth] }
function Show-Box($b) { if ($null -eq $b) { 'none' } else { "seq $($b.Seq) at $([Math]::Round($b.X, 2)),$([Math]::Round($b.Y, 2)) $([Math]::Round($b.Width, 2))x$([Math]::Round($b.Height, 2)) rows $($b.Rows)" } }
function Show-Stroke($s) {
    if ($null -eq $s) { return 'none' }
    $anchor = if ($s.Block -ge 0) { "text $($s.Block):$($s.At)" } else { 'canvas' }
    "seq $($s.Seq) $anchor at $([Math]::Round($s.X, 2)),$([Math]::Round($s.Y, 2)) bounds $([Math]::Round($s.Left, 2)),$([Math]::Round($s.Top, 2)),$([Math]::Round($s.Right, 2)),$([Math]::Round($s.Bottom, 2))"
}
function Same-Bounds($a, $b, [double]$dx = 0, [double]$dy = 0, [double]$by = 0.011) {
    $a -and $b -and (Near $b.Left ($a.Left + $dx) $by) -and (Near $b.Top ($a.Top + $dy) $by) -and (Near $b.Right ($a.Right + $dx) $by) -and (Near $b.Bottom ($a.Bottom + $dy) $by)
}
function Scaled-Bounds($a, $b, [double]$k, [double]$x, [double]$y) {
    $a -and $b -and (Near $b.Left ($x + ($a.Left - $x) * $k) 0.05) -and (Near $b.Top ($y + ($a.Top - $y) * $k) 0.05) -and
    (Near $b.Right ($x + ($a.Right - $x) * $k) 0.05) -and (Near $b.Bottom ($y + ($a.Bottom - $y) * $k) 0.05)
}
function Invoke-Board([string]$name, [object[]]$steps, [string]$from = 'board', [string[]]$Extra = @()) {
    $run = Invoke-Flumen (New-Data $name $from) (Save-Replay $name $steps) $Extra
    # Written to the host, since the caller keeps only the run.
    Write-Host "${name}:"
    $run.Snapshots | ForEach-Object { Write-Host "  $($_.Pointer) boxes=$($_.Count) caret=$($_.Caret) picked=$($_.Picked) strokes=$($_.PickedStrokes) | $(Show-Box (Box-Of $_ 0)) | $(($_.Strokes | ForEach-Object { Show-Stroke $_ }) -join ' | ')" }
    $sent = @($steps | Where-Object { -not $_.Contains('pause') }).Count
    Write-Host (Check ($run.Steps.Count -eq $sent + 1) "$name ran all $sent steps and quit")
    $run
}

Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $Data | Out-Null
$seed = Join-Path $Data 'seed'
$seeded = & "$examples\seed.exe" $seed --images 8
if ($LASTEXITCODE -ne 0) { throw 'seeding failed' }
"seed: $seeded"

$opened = Invoke-Flumen (New-Data 'board' 'seed') (Save-Replay 'open' @(
        Key 'ctrl-k'; @{ wait = 'search-field' }; Text 'Image board'; @{ pause = 600 }; Key 'enter'; @{ pause = 2500 }
    ) -quitAfter 300)
$first = $opened.Snapshots[0]
$last = $opened.Snapshots[-1]
Check ($first -and $first.Count -eq 8 -and (Near $first.X -40) -and (Near $first.Y -40) -and $first.Zoom -eq 1) "Ctrl+K opens Image board with its 8 image boxes, at 100% with the canvas point -40,-40 at the corner ($($first.Line))"
$box0 = Box-Of $last 0; $box1 = Box-Of $last 1
Check ((Near $box0.X 40) -and (Near $box0.Y 40) -and $box0.Width -eq 640 -and (Near $box0.Height 480) -and $box0.Rows -like 'image:1:*' -and (Near $box1.X 740) -and (Near $box1.Height 360)) "image 0 is a box at 40,40, 640 by 480, of one image row, and image 1 at 740,40 is 360 tall ($(Show-Box $box0); $(Show-Box $box1))"
$ready = @($last.Images | Where-Object { $_.Paint -eq 'ready' })
Check ($ready.Count -ge 2 -and @($last.Images | Where-Object { $_.Seq -eq 0 -and $_.Paint -eq 'ready' -and (Near $_.W 640) -and (Near $_.H 480) }).Count -eq 1) "the images in view paint ($(($last.Images | ForEach-Object { "$($_.Seq):$($_.Paint)" }) -join ','))"
$boardDump = Get-Dump (Join-Path $Data 'board')

$picked = Invoke-Board 'pick-move' @(
    Click 300 300; Text 'x'; Key 'enter'
    Click 600 500
    Drag @(400, 300) @(450, 330)
    Key 'ctrl-z'; Key 'ctrl-y'
)
$p = $picked.Snapshots
$sel = @($p | Where-Object { $_.Pointer -eq 'selected' })
Check ($sel.Count -ge 1 -and $sel[0].Picked -eq '0' -and $sel[0].Caret -eq '-' -and @($p | Where-Object { $_.Pointer -eq 'editing' -or $_.Caret -ne '-' }).Count -eq 0) "a click on image 0 picks it with no caret, and no step ever puts the pointer in Editing ($($sel[0].Line))"
Check (@($p | Where-Object { $_.Count -ne 8 }).Count -eq 0 -and @($p | Where-Object { (Box-Of $_ 0).Rows -notlike 'image:1:*' }).Count -eq 0) 'typing and Enter over the picked image add no box and no block'
$moved = @($p | Where-Object { $_.Pointer -ne 'moving' -and (Near (Box-Of $_ 0).X 90) -and (Near (Box-Of $_ 0).Y 70) })
Check ($moved.Count -ge 1 -and $moved[0].Pointer -eq 'selected' -and $moved[0].Picked -eq '0') "a drag of its body by 50,30 moves it to 90,70 and keeps it picked ($(Show-Box (Box-Of $moved[0] 0)))"
$tail = @($p | Select-Object -Last 2 | ForEach-Object { $b = Box-Of $_ 0; "$($b.X),$($b.Y)" }) -join ' '
Check ($tail -eq '40,40 90,70') "undo puts it back at 40,40 and redo moves it again ($tail)"
Check (@(Board-Lines (Get-Dump (Join-Path $Data 'pick-move')) | Where-Object { $_ -eq 'box 0 90,70 640' }).Count -eq 1 -and @(Board-Lines (Get-Dump (Join-Path $Data 'pick-move')) | Where-Object { $_ -like 'image *' }).Count -eq 8) 'the file holds the moved box and still exactly 8 images'

$resized = Invoke-Board 'resize' @(
    Click 300 300
    Drag @(720, 560) @(400, 400)
    Drag @(400, 320) @(-300, 320)
    Key 'ctrl-z'; Key 'ctrl-z'; Key 'ctrl-y'
)
$r = $resized.Snapshots
$sizes = @($r | Where-Object { $_.Pointer -ne 'resizing' } | ForEach-Object { $b = Box-Of $_ 0; "$([Math]::Round($b.Width, 2))x$([Math]::Round($b.Height, 2))" } | Get-Unique) -join ' '
Check ($sizes -eq '640x480 320x240 16x12 320x240 640x480 320x240') "the corner dragged 320 left makes it 320 by 240, dragged far past its left edge stops at 16 by 12, and two undos and a redo step back through them ($sizes)"
$during = @($r | Where-Object { $_.Pointer -eq 'resizing' })
Check ($during.Count -ge 2 -and @($during | Where-Object { -not (Near ((Box-Of $_ 0).Height) ((Box-Of $_ 0).Width * 0.75) 0.02) }).Count -eq 0) "while the corner drags, the height follows the width at 3:4 ($(($during | ForEach-Object { $b = Box-Of $_ 0; "$([Math]::Round($b.Width, 2))x$([Math]::Round($b.Height, 2))" }) -join ' '))"
Check (@($r | Where-Object { $_.Pointer -eq 'selected' -and $_.Picked -eq '0' }).Count -ge 3 -and @($r | Where-Object { (Box-Of $_ 0).X -ne 40 -or (Box-Of $_ 0).Y -ne 40 }).Count -eq 0) "the resize keeps the origin at 40,40 and the pick on the box"
Check (@(Board-Lines (Get-Dump (Join-Path $Data 'resize')) | Where-Object { $_ -eq 'box 0 40,40 320' }).Count -eq 1) 'the file holds the 320 width'

$marquee = Invoke-Board 'marquee' @(
    Drag @(60, 60) @(740, 580)
    Key 'escape'
    Drag @(60, 60) @(400, 580)
    Key 'escape'
    Key 'ctrl-a'
    Key 'escape'
    Key 'ctrl-d'; @{ action = 'editor::SelectLasso' }
    @{ down = @{ x = 400; y = 60 } }; @{ move = @{ x = 760; y = 60 } }; @{ move = @{ x = 760; y = 580 } }; @{ up = @{ x = 400; y = 580 } }
)
$m = @($marquee.Snapshots | Where-Object { $_.Pointer -notin 'marquee', 'pressed' })
$picks = @($m | ForEach-Object { "$($_.Pointer):$($_.Picked)" }) -join ' '
Check ($picks -match '^(idle:- )+selected:0 (idle:- ){2,}selected:0,1,2,3,4,5,6,7 (idle:- )+selected:0$') "a marquee wholly round image 0 picks it, one round its left half picks nothing, Ctrl+A with no caret picks all 8, and a lasso round its right half picks it ($picks)"

$ink = Invoke-Board 'ink' @(
    Key 'ctrl-d'
    Drag @(300, 300) @(400, 350) 4
    Key 'ctrl-d'
    Drag @(200, 200) @(250, 240)
    Drag @(770, 600) @(450, 400)
    Click 250 250; Key 'delete'
    Key 'ctrl-z'; Key 'ctrl-y'; Key 'ctrl-z'
    Key 'ctrl-z'; Key 'ctrl-z'
)
$k = $ink.Snapshots
$drawn = @($k | Where-Object { @($_.Strokes).Count -eq 1 })[0]
$s0 = Stroke-Of $drawn 0
Check ($s0.Block -eq (Box-Of $drawn 0).From -and $s0.At -eq 0 -and (Near $s0.X 40) -and (Near $s0.Y 40) -and (Near $s0.Left 260 0.5) -and (Near $s0.Right 360 0.5)) "a stroke drawn over image 0 anchors to its block at byte 0, resolving at the box's corner 40,40 ($(Show-Stroke $s0))"
$afterMove = @($k | Where-Object { $_.Pointer -ne 'moving' -and (Near (Box-Of $_ 0).X 90) -and (Near (Box-Of $_ 0).Y 80) })[0]
Check ((Same-Bounds $s0 (Stroke-Of $afterMove 0) 50 40) -and (Stroke-Of $afterMove 0).Block -eq $s0.Block) "a drag of the image by 50,40 carries the stroke by 50,40 ($(Show-Stroke (Stroke-Of $afterMove 0)))"
$afterResize = @($k | Where-Object { $_.Pointer -ne 'resizing' -and (Near (Box-Of $_ 0).Width 320) -and @($_.Strokes).Count -eq 1 })[0]
$scaled = Stroke-Of $afterResize 0
Check ((Near (Box-Of $afterResize 0).Height 240) -and (Scaled-Bounds (Stroke-Of $afterMove 0) $scaled 0.5 90 80)) "resizing it to 320 wide halves the stroke about the box's corner 90,80 ($(Show-Stroke $scaled))"
$gone = @($k | Where-Object { $_.Count -eq 7 })[0]
$pinned = Stroke-Of $gone 0
Check ($gone -and $pinned.Block -eq -1 -and (Same-Bounds $scaled $pinned)) "Delete on the picked image removes it and pins its stroke to the canvas where it showed ($(Show-Stroke $pinned))"
$counts = @($k | ForEach-Object { "$($_.Count)" } | Get-Unique) -join ' '
Check ($counts -eq '8 7 8 7 8') "undo brings the box back, redo removes it again, and undo brings it back ($counts)"
$deletedAt = [Array]::FindIndex([object[]]$k, [Predicate[object]] { param($x) $x.Count -eq 7 })
$lastPaint = @($ink.Ink)[-1]
Check ($lastPaint -match ' in-view=1 painted=1 .* filled=yes ') "--report-ink shows the stroke on the image painted once the frames settle ($lastPaint)"
$back = @($k | Select-Object -Skip $deletedAt | Where-Object { $_.Count -eq 8 })[0]
$end = $k[-1]
Check ((Stroke-Of $back 0).Block -eq $s0.Block -and (Same-Bounds $scaled (Stroke-Of $back 0))) "the undone delete puts the stroke back on the image ($(Show-Stroke (Stroke-Of $back 0)))"
Check ((Near (Box-Of $end 0).X 40) -and (Box-Of $end 0).Width -eq 640 -and (Same-Bounds $s0 (Stroke-Of $end 0))) "undoing the resize and the move puts the image and its stroke back as drawn ($(Show-Box (Box-Of $end 0)); $(Show-Stroke (Stroke-Of $end 0)))"

$group = Invoke-Board 'group' @(
    # Esc after typing leaves the box picked, and Ctrl+D with a pick
    # copies it, so a second Esc drops the pick first.
    Click 300 620; Text 'beside'; Key 'escape'; Key 'escape'
    Key 'ctrl-d'
    Drag @(300, 300) @(400, 350) 4
    Drag @(60, 600) @(60, 640) 2
    Key 'ctrl-d'
    Drag @(50, 50) @(730, 660)
    Drag @(500, 400) @(530, 380)
    Key 'ctrl-z'
)
$g = $group.Snapshots
# Esc after typing leaves the box picked, so the marquee's pick is
# the first that holds strokes.
$gp = @($g | Where-Object { $_.Pointer -eq 'selected' -and $_.PickedStrokes -ne '-' })[0]
$text = @($gp.Boxes | Where-Object { $_.Rows -like 'p:*' })[0]
Check ($gp.Count -eq 9 -and $gp.Picked -eq "0,$($text.Seq)" -and @($gp.PickedStrokes -split ',').Count -eq 2) "a marquee round image 0, the text box, and both strokes picks all four ($($gp.Line))"
$gm = @($g | Where-Object { $_.Pointer -eq 'selected' -and (Near (Box-Of $_ 0).X 70) })[0]
$tm = Box-Of $gm $text.Seq
Check ($gm -and (Near (Box-Of $gm 0).Y 20) -and (Near $tm.X ($text.X + 30)) -and (Near $tm.Y ($text.Y - 20)) -and (Same-Bounds (Stroke-Of $gp 0) (Stroke-Of $gm 0) 30 -20) -and (Same-Bounds (Stroke-Of $gp 1) (Stroke-Of $gm 1) 30 -20) -and (Stroke-Of $gm 0).Block -ge 0) "dragging the pick by 30,-20 moves the image, the text box, and both strokes by 30,-20, the image's stroke still on it ($(Show-Box (Box-Of $gm 0)); $(Show-Box $tm))"
$gu = $g[-1]
Check ((Near (Box-Of $gu 0).X 40) -and (Near (Box-Of $gu $text.Seq).X $text.X) -and (Same-Bounds (Stroke-Of $gp 1) (Stroke-Of $gu 1)) -and $gu.Picked -eq $gp.Picked) "one undo puts all four back, still picked ($($gu.Line))"

$far = Invoke-Board 'far' @(
    @{ wheel = 16; ctrl = $true; over = @{ x = 0; y = 0 } }
    @{ pause = 1500 }
    Click 100 80
    # Down, not right: 10 px right brings its right edge within snap reach
    # of image 1's left (snapping), which it then meets.
    Drag @(100, 80) @(100, 90)
)
$f = $far.Snapshots
$fs = @($f | Where-Object { $_.Pointer -eq 'selected' })
Check ($fs.Count -ge 1 -and $fs[0].Zoom -lt 0.4 -and $fs[0].Picked -eq '0') "at $([Math]::Round($fs[0].Zoom * 100))% a click on image 0 picks it ($($fs[0].Line))"
Check ((Near (Box-Of $f[-1] 0).X 40) -and (Near (Box-Of $f[-1] 0).Y (40 + 10 / $fs[0].Zoom) 0.05)) "and a drag moves it by 10 screen pixels ($(Show-Box (Box-Of $f[-1] 0)))"
$farImages = @($fs[0].Images | Where-Object { $_.Seq -eq 0 })
Check ($farImages.Count -eq 1 -and $farImages[0].Paint -eq 'ready' -and (Near $farImages[0].W 640) -and (Near $farImages[0].H 480)) "and its image paints there, at 640 by 480 canvas units, where text paints as bars ($(($fs[0].Images | ForEach-Object { "$($_.Seq):$($_.Paint)" }) -join ','))"

$cut = Invoke-Board 'copy-cut' @(
    @{ wheel = 8; ctrl = $true; over = @{ x = 0; y = 0 } }
    @{ pause = 600 }
    Drag @(10, 10) @(375, 300)
    @{ pause = 300 }
    Key 'ctrl-c'
    @{ pause = 500 }
    Key 'ctrl-x'
    @{ pause = 500 }
    Key 'ctrl-z'
) -Extra @('--report-pages')
$c = $cut.Snapshots
$cp = @($c | Where-Object { $_.Pointer -eq 'selected' })[0]
$hash0 = @($c[-1].Images | Where-Object { $_.Seq -eq 0 })[0].Hash
Check ($cp -and $cp.Zoom -lt 1 -and $cp.Picked -eq '0') "a marquee from view 10,10 to 375,300 at $([Math]::Round($cp.Zoom * 100))% picks image 0 alone ($($cp.Line))"
$copies = @($cut.Copies | ForEach-Object { "$($_.Hash) $($_.Format) $($_.Bytes)" }) -join '; '
Check ($cut.Copies.Count -eq 2 -and @($cut.Copies | Where-Object { $_.Hash -eq $hash0 -and $_.Format -eq 'png' -and $_.Bytes -gt 0 }).Count -eq 2) "Ctrl+C and then Ctrl+X each report image 0's stored PNG as copied ($copies, image 0 is $hash0)"
$cutCounts = @($c | ForEach-Object { "$($_.Count)" } | Get-Unique) -join ' '
Check ($cutCounts -eq '8 7 8' -and $c[-1].Picked -eq '0' -and (Near (Box-Of $c[-1] 0).X 40) -and (Box-Of $c[-1] 0).Width -eq 640) "Ctrl+X removes the box and one undo brings it back where it was, picked ($cutCounts; $(Show-Box (Box-Of $c[-1] 0)))"
Check ((@(Board-Lines (Get-Dump (Join-Path $Data 'copy-cut'))) -join "`n") -eq (@(Board-Lines $boardDump) -join "`n")) 'after the undo the file holds the board as it was'

# A copied picture pastes here as its box is, at the width it was given; many
# picked boxes copy as boxes, never as one picture; and once a cut has taken
# the box, what pastes is the picture itself.
$paste = Invoke-Board 'copy-paste' @(
    Click 300 300
    Drag @(720, 560) @(400, 400)
    Key 'ctrl-c'; @{ pause = 500 }; Key 'ctrl-v'; @{ pause = 300 }; Key 'ctrl-z'
    Key 'ctrl-a'; Key 'ctrl-c'; @{ pause = 500 }; Key 'ctrl-v'; @{ pause = 300 }; Key 'ctrl-z'
    Key 'escape'; Click 100 100
    Key 'ctrl-x'; @{ pause = 500 }; Key 'ctrl-v'; @{ pause = 900 }
) -Extra @('--report-pages')
$v = $paste.Snapshots
$counts = @($v | ForEach-Object { "$($_.Count)" } | Get-Unique) -join ' '
Check ($counts -eq '8 9 8 16 8 7 8') "one picture pastes as one box, eight as eight, and a cut one as one again ($counts)"
$one = @($v | Where-Object { $_.Count -eq 9 })[0]
$copied = @($one.Boxes | Where-Object { $_.Seq -ge 8 })
Check ($copied.Count -eq 1 -and $copied[0].Width -eq 320 -and (Near $copied[0].Height 240)) "the pasted box is 320 by 240, as its picture was made, not the 640 a new picture takes ($(Show-Box $copied[0]))"
Check ($paste.Copies.Count -eq 2 -and @($paste.Copies | Where-Object { $_.Hash -eq $hash0 }).Count -eq 2) "only the picture picked alone goes to the clipboard as a picture ($(@($paste.Copies | ForEach-Object Hash) -join ' '))"
$back = @($v[-1].Images | Where-Object { $_.Hash -eq $hash0 })
Check ($back.Count -eq 1 -and $back[0].Seq -ge 8) "the cut picture is back as a new box ($(@($back | ForEach-Object { "$($_.Seq):$($_.W)x$($_.H)" }) -join ' '))"

$saved = Join-Path $Data 'group'
$before = Get-Dump $saved
$reopen = Invoke-Flumen $saved (Save-Replay 'reopen' @() -quitAfter 1500)
$after = Get-Dump $saved
Check ((($before | Where-Object { $_ -notlike 'view *' }) -join "`n") -eq (($after | Where-Object { $_ -notlike 'view *' }) -join "`n")) 'a restart leaves the dump identical'
$showBefore = ($gu.Boxes | ForEach-Object { Show-Box $_ }) -join '; '
$showAfter = ($reopen.Snapshots[-1].Boxes | ForEach-Object { Show-Box $_ }) -join '; '
$inkBefore = ($gu.Strokes | ForEach-Object { Show-Stroke $_ }) -join '; '
$inkAfter = ($reopen.Snapshots[-1].Strokes | ForEach-Object { Show-Stroke $_ }) -join '; '
Check ($showAfter -eq $showBefore -and $inkAfter -eq $inkBefore) "and shows every box and stroke where the last run left them ($inkAfter)"
$db = & "$examples\check_db.exe" $saved
Check ($LASTEXITCODE -eq 0 -and $db -like 'integrity=ok foreign-key-problems=0 task-problems=0*' -and $db -notmatch 'missing') "the database is clean with no image file missing ($db)"
Check (@($boardDump | Where-Object { $_ -like 'image *' }).Count -ge 8) "the seeded board's dump lists its images ($(@($boardDump | Where-Object { $_ -like 'image *' }).Count) image lines)"

if ($script:failures -gt 0) { "images canvas failed: $script:failures of $($script:passes + $script:failures) checks"; exit 1 }
Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
"images canvas passed: $script:passes checks"
